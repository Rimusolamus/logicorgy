//! The server as a client sees it. Only what does not need Logic, and with a data folder of its own.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn talk(name: &str, messages: &[Value]) -> Vec<Value> {
    let home = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let mut child = Command::new(env!("CARGO_BIN_EXE_logic-mcp-rs"))
        .env("LOGICORGY_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for m in messages {
        writeln!(input, "{m}").unwrap();
    }
    drop(input);
    let lines = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect();
    assert!(child.wait().unwrap().success());
    lines
}

fn call(id: u64, command: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "logic", "arguments": {"command": command, "params": params}}})
}

fn by_id(answers: &[Value], id: u64) -> &Value {
    answers.iter().find(|a| a["id"] == id).unwrap()
}

fn body(answers: &[Value], id: u64) -> Value {
    let text = by_id(answers, id)["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    serde_json::from_str(text).unwrap()
}

#[test]
fn handshake_and_lists() {
    let answers = talk(
        "lists",
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "nope"}),
        ],
    );
    assert_eq!(answers.len(), 4);
    assert_eq!(
        by_id(&answers, 1)["result"]["protocolVersion"],
        "2025-06-18"
    );
    assert_eq!(by_id(&answers, 2)["result"]["tools"][0]["name"], "logic");
    let first = &by_id(&answers, 3)["result"]["resources"][0];
    assert_eq!(first["uri"], "logic://health");
    assert!(first.get("serve").is_none());
    assert_eq!(by_id(&answers, 4)["error"]["code"], -32601);
}

#[test]
fn calls_are_served_in_order_and_refused_with_a_reason() {
    let answers = talk(
        "calls",
        &[
            call(1, "help", json!({"command": "bounce"})),
            call(2, "bounse", json!({})),
            call(
                3,
                "set",
                json!({"track": 0, "slot": 0, "param": "Wet", "value": 1}),
            ),
            call(4, "batch", json!({"steps": [{"command": "nope"}]})),
        ],
    );
    assert_eq!(body(&answers, 1)["domain"], "files");
    assert!(body(&answers, 2)["hint"]
        .as_str()
        .unwrap()
        .contains("bounce"));
    assert_eq!(body(&answers, 3)["error"], "confirmation_required");
    assert_eq!(by_id(&answers, 3)["result"]["isError"], true);
    assert_eq!(body(&answers, 4)["error"], "unknown_command");
}

#[test]
fn resources_are_read() {
    let read = |id: u64, uri: &str| json!({"jsonrpc": "2.0", "id": id, "method": "resources/read", "params": {"uri": uri}});
    let answers = talk(
        "resources",
        &[read(1, "logic://commands"), read(2, "logic://nope")],
    );
    let text = by_id(&answers, 1)["result"]["contents"][0]["text"]
        .as_str()
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap()["count"], 91);
    assert_eq!(by_id(&answers, 2)["error"]["code"], -32002);
}
