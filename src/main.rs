//! MCP server for Logic Pro.
//!
//! The layers, each using only those before it (`tests/architecture.rs` checks it): `shared`, `macos`, `formats`,
//! `catalog`, `logic`, `commands`, `server`.

mod catalog;
mod commands;
mod formats;
mod logic;
mod macos;
mod server;
mod shared;
#[cfg(test)]
mod testing;

const USAGE: &str = "\
Usage:
  logic-mcp-rs                  start the MCP server on standard input / output
  logic-mcp-rs --check          print what the server sees: permissions, Logic Pro, project window
  logic-mcp-rs --call JSON      run one call, e.g. '{\"command\":\"mixer\"}', and print its answer
  logic-mcp-rs --version";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => server::mcp::serve(),
        Some("--version" | "-V") => println!("{}", env!("CARGO_PKG_VERSION")),
        Some("--help" | "-h") => println!("{USAGE}"),
        Some("--check") => run_once(serde_json::json!({"command": "health"})),
        Some("--call") => match args.get(1).map(|a| serde_json::from_str(a)) {
            Some(Ok(call)) => run_once(call),
            _ => quit("--call needs one JSON object"),
        },
        Some(other) => quit(&format!("unknown option {other}\n{USAGE}")),
    }
}

fn run_once(call: serde_json::Value) {
    let result = server::router::call(&call).into_result();
    println!("{}", result["content"][0]["text"].as_str().unwrap_or("{}"));
    if result["isError"] == true {
        std::process::exit(1);
    }
}

fn quit(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(2)
}
