//! What the server did lately: read by `trace`, joined to a request for help by `support`.

use crate::shared::clock::elapsed;
use crate::shared::places;
use crate::shared::reply::{Object, Reply};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

const CAPACITY: usize = 300;
const FILE_LIMIT: usize = 2_000_000;
pub static RECORDS: Mutex<VecDeque<Object>> = Mutex::new(VecDeque::new());

pub fn file() -> PathBuf {
    places::home().join("trace.jsonl")
}

pub fn add(at: String, command: &str, p: &Object, reply: &Reply, started: Instant) {
    let flag = |key: &str| reply.body.get(key) == Some(&Value::Bool(true));
    let mut text = Value::Object(p.clone()).to_string();
    if text.chars().count() > 300 {
        text = text.chars().take(300).chain(['…']).collect();
    }
    let mut row = Object::new();
    row.insert("at".into(), at.into());
    row.insert("command".into(), command.into());
    row.insert("params".into(), text.into());
    row.insert("success".into(), flag("success").into());
    row.insert("verified".into(), flag("verified").into());
    row.insert("seconds".into(), elapsed(started).into());
    if let Some(error) = reply.body.get("error") {
        row.insert("error".into(), error.clone());
    }
    // The journal is a convenience: a full disk must not fail a command.
    let _ = write(&row);
    let mut records = RECORDS.lock().unwrap();
    records.push_back(row);
    if records.len() > CAPACITY {
        records.pop_front();
    }
}

fn write(row: &Object) -> std::io::Result<()> {
    let path = file();
    fs::create_dir_all(places::home())?;
    if fs::metadata(&path).is_ok_and(|m| m.len() as usize > FILE_LIMIT) {
        let old = fs::read(&path)?;
        let half = &old[old.len() - FILE_LIMIT / 2..];
        if let Some(cut) = half.iter().position(|b| *b == b'\n') {
            let shorter = path.with_extension("jsonl.tmp");
            fs::write(&shorter, &half[cut + 1..])?;
            fs::rename(&shorter, &path)?;
        }
    }
    let line = format!("{}\n", Value::Object(row.clone()));
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

pub fn last(count: usize, failures: bool) -> Vec<Value> {
    let records = RECORDS.lock().unwrap();
    let failed = |r: &&Object| !failures || r["success"] != true || r["verified"] != true;
    let mut rows: Vec<Value> = records
        .iter()
        .rev()
        .filter(failed)
        .take(count)
        .map(|r| r.clone().into())
        .collect();
    rows.reverse();
    rows
}

pub fn debug(line: &str) {
    if let Some(path) = places::debug_log() {
        let _ = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| writeln!(f, "{line}"));
    }
}
