use crate::catalog::registry;
use crate::commands::health;
use crate::shared::clock::stamp;
use crate::shared::journal::{file, last, RECORDS};
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome};
use crate::shared::{params, places};
use serde_json::{json, Value};
use std::fs;

pub fn trace_command(p: &Object) -> Outcome {
    if params::boolean(p, &["clear"]) == Some(true) {
        if !params::confirmed(p) {
            return Err(fail("confirmation_required", "trace {clear: true} erases the journal of calls (memory and file): call again with confirmed: true"));
        }
        RECORDS.lock().unwrap().clear();
        let _ = fs::remove_file(file());
        return Ok(ok(object(
            json!({"tool": "logic", "command": "trace", "cleared": true}),
        )));
    }
    let limit = params::int(p, &["limit", "last"])
        .unwrap_or(20)
        .clamp(1, 300) as usize;
    let rows = last(limit, params::boolean(p, &["failures"]) == Some(true));
    let total = RECORDS.lock().unwrap().len();
    Ok(ok(object(json!({
        "tool": "logic", "command": "trace", "count": rows.len(), "calls": rows, "total_in_memory": total, "file": file().to_string_lossy(),
        "note": "newest last. failures: true keeps only the calls that failed or were not verified; limit: 1..300",
    }))))
}

pub fn support_command(p: &Object) -> Outcome {
    let save = params::boolean(p, &["save"]) == Some(true);
    if save && !params::confirmed(p) {
        return Err(fail(
            "confirmation_required",
            "support {save: true} writes a file on the Desktop: call again with confirmed: true",
        ));
    }
    let environment: Object = [
        "LOGIC_PRO_BUNDLE_ID",
        "LOGICORGY_HOME",
        "LOGICORGY_MENUS_INDEX",
        "LOGICORGY_TRANSIT",
        "LOGICORGY_DEBUG",
    ]
    .iter()
    .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v.into())))
    .collect();
    let mut o = object(json!({
        "tool": "logic", "command": "support", "generated": stamp(), "health": health::report().body, "commands": registry::COMMANDS.len(),
        "recent_calls": last(40, false), "recent_failures": last(20, true), "environment": environment, "trace_file": file().to_string_lossy(),
        "note": "read-only. Recent calls show parameters (file paths included): read the report before sharing it. save: true writes it to the Desktop",
    }));
    if save {
        let path = places::desktop().join(format!("{}.json", places::staging_name("support")));
        if let Err(e) = fs::write(&path, Value::Object(o.clone()).to_string()) {
            o.insert(
                "hint".into(),
                format!("the report could not be written to the Desktop: {e}").into(),
            );
            return Ok(unverified(o));
        }
        o.insert("saved_to".into(), path.to_string_lossy().into());
    }
    Ok(ok(o))
}
