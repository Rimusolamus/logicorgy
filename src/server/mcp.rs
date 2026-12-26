//! MCP over standard input / output. One thread reads (blocking: an idle server uses no CPU) and answers what needs no
//! Logic; another serves the calls one at a time, because two gestures in Logic would step on each other.

use crate::catalog::recipes;
use crate::server::router;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::{mpsc, Arc, Mutex};

const PROTOCOLS: [&str; 2] = ["2025-06-18", "2024-11-05"];

const INSTRUCTIONS: &str = "Drives Logic Pro on this Mac through macOS Accessibility. One tool, `logic`, takes a `command` and its `params`. \
Every command reads its result back and says `verified: true` only when Logic showed the expected state. Commands that change the \
project need `confirmed: true`. A Logic dialog is never answered on its own: its text is returned so the user can decide. Start with \
`health {}` to check permissions, then `project {}` and `tracks {}` to see the project; `help {}` lists every command. It does not \
listen to audio and it does not compose: the producer decides, the tool executes and reads back.";

struct Job {
    id: Value,
    method: String,
    params: Value,
}

/// Waiting calls by id, true once the client has cancelled them. A call that has started always runs to its end.
type Waiting = Arc<Mutex<HashMap<String, bool>>>;

fn send(message: Value) {
    let mut out = std::io::stdout().lock();
    // The client is gone when this fails; the reader will see the end of input.
    let _ = out
        .write_all(format!("{message}\n").as_bytes())
        .and_then(|()| out.flush());
}

fn answer(id: &Value, result: Value) {
    send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn refuse(id: &Value, code: i64, message: &str) {
    send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
}

fn asset(text: &str) -> Value {
    serde_json::from_str(text).expect("embedded JSON is valid")
}

pub fn serve() {
    let waiting = Waiting::default();
    let (jobs, queue) = mpsc::channel::<Job>();
    let worker = {
        let waiting = waiting.clone();
        std::thread::spawn(move || work(queue, waiting))
    };
    for line in std::io::stdin().lock().split(b'\n') {
        let Ok(line) = line else { break };
        if line.trim_ascii().is_empty() {
            continue;
        }
        match serde_json::from_slice::<Value>(&line) {
            Ok(message) => receive(message, &jobs, &waiting),
            Err(_) => refuse(&Value::Null, -32700, "parse error"),
        }
    }
    drop(jobs);
    let _ = worker.join();
}

fn receive(mut message: Value, jobs: &mpsc::Sender<Job>, waiting: &Waiting) {
    let Some(method) = message["method"].as_str().map(String::from) else {
        if message.get("result").is_none() && message.get("error").is_none() {
            refuse(&Value::Null, -32600, "invalid request");
        }
        return;
    };
    let params = message
        .get_mut("params")
        .map(Value::take)
        .unwrap_or_default();
    let Some(id) = message.get("id").cloned() else {
        if method == "notifications/cancelled" {
            if let Some(cancelled) = waiting
                .lock()
                .unwrap()
                .get_mut(&params["requestId"].to_string())
            {
                *cancelled = true;
            }
        }
        return;
    };
    match method.as_str() {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = PROTOCOLS
                .into_iter()
                .find(|v| *v == asked)
                .unwrap_or(PROTOCOLS[0]);
            answer(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}, "resources": {"listChanged": false, "subscribe": false}},
                    "serverInfo": {"name": env!("CARGO_PKG_NAME"), "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                }),
            );
        }
        "ping" => answer(&id, json!({})),
        "tools/list" => answer(
            &id,
            json!({"tools": [asset(include_str!("../../assets/tool.json"))]}),
        ),
        "resources/list" => answer(&id, json!({"resources": recipes::resources()})),
        "resources/templates/list" => answer(&id, json!({"resourceTemplates": []})),
        "tools/call" | "resources/read" => {
            waiting.lock().unwrap().insert(id.to_string(), false);
            if jobs
                .send(Job {
                    id: id.clone(),
                    method,
                    params,
                })
                .is_err()
            {
                refuse(
                    &id,
                    -32603,
                    "the server's worker has stopped: restart the server",
                );
            }
        }
        _ => refuse(&id, -32601, "method not found"),
    }
}

fn work(queue: mpsc::Receiver<Job>, waiting: Waiting) {
    for job in queue {
        if waiting.lock().unwrap().remove(&job.id.to_string()) == Some(true) {
            continue;
        }
        if job.method == "resources/read" {
            let uri = job.params["uri"].as_str().unwrap_or("");
            match recipes::resource_arguments(uri) {
                Some(arguments) => {
                    let text = Value::Object(router::call(&arguments).body).to_string();
                    answer(
                        &job.id,
                        json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": text}]}),
                    );
                }
                None => refuse(
                    &job.id,
                    -32002,
                    &format!("no resource at {uri}. Resources: {}", recipes::known_uris()),
                ),
            }
        } else if ["logic", "logic_fx"].contains(&job.params["name"].as_str().unwrap_or("")) {
            answer(
                &job.id,
                router::call(&job.params["arguments"]).into_result(),
            );
        } else {
            refuse(
                &job.id,
                -32602,
                "this server has one tool: logic {command, params}",
            );
        }
    }
}
