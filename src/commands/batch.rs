use crate::catalog::registry;
use crate::catalog::registry::Spec;
use crate::commands::call::Runner;
use crate::macos::system;
use crate::shared::clock::{elapsed, stamp};
use crate::shared::journal::add;
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome};
use serde_json::{json, Value};
use std::time::Instant;

/// Every step is checked BEFORE the first one runs: shape, known command, confirmation given.
fn read_steps(p: &Object) -> Outcome<Vec<(&'static Spec, Object)>> {
    let Some(raw) = p
        .get("steps")
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
    else {
        return Err(fail(
            "invalid_params",
            "batch needs steps: [{command: 'name', params: {…}}, …] (30 at most)",
        ));
    };
    if raw.len() > 30 {
        return Err(fail(
            "invalid_params",
            format!("batch takes 30 steps at most ({} given)", raw.len()),
        ));
    }
    raw.iter().enumerate().map(|(i, step)| {
        let n = i + 1;
        let Some(typed) = step["command"].as_str() else {
            return Err(fail("invalid_params", format!("step {n} must be an object {{command: 'name', params: {{…}}}}")));
        };
        let spec = registry::find(&typed.to_lowercase()).ok_or_else(|| registry::unknown_command(typed, &format!("step {n}: ")))?;
        if ["batch", "trace", "support"].contains(&spec.name.as_str()) {
            return Err(fail("invalid_params", format!("step {n}: '{}' cannot run inside a batch", spec.name)));
        }
        let given = params::given(step)?;
        spec.refuse_unconfirmed(&given).map_err(|_| {
            fail("confirmation_required", format!("step {n} ({}) changes the project: give confirmed: true in ITS params. Nothing was run", spec.name))
        })?;
        Ok((spec, given))
    }).collect()
}

pub fn batch_command(p: &Object, runner: Runner) -> Outcome {
    let steps = read_steps(p)?;
    let keep_going = params::boolean(p, &["continue_on_error"]) == Some(true);
    if params::boolean(p, &["dry_run"]) == Some(true) {
        let plan: Vec<Value> = steps.iter().enumerate()
            .map(|(i, (s, _))| json!({"step": i + 1, "command": s.name, "changes_project": s.changes, "summary": s.summary})).collect();
        return Ok(ok(object(json!({
            "tool": "logic", "command": "batch", "dry_run": true, "steps": plan,
            "note": "nothing was run: every step names a known command and carries the confirmation it needs. Commands that confirm inside themselves are only checked when they run",
        }))));
    }
    let mut done: Vec<Value> = Vec::new();
    let mut failed_at = None;
    for (i, (spec, given)) in steps.iter().enumerate() {
        if i > 0 {
            // Logic finishes taking or giving back the front.
            system::pause(350);
        }
        let (at, started) = (stamp(), Instant::now());
        let reply = (runner.checked)(&spec.name, given);
        add(
            at,
            &format!("batch › {}", spec.name),
            given,
            &reply,
            started,
        );
        let failed = reply.body["success"] != true
            || (spec.changes
                && reply.body["verified"] != true
                && !["menu", "mouse"].contains(&spec.name.as_str()));
        let mut row = reply.body;
        row.insert("step".into(), (i + 1).into());
        row.insert("command".into(), spec.name.as_str().into());
        row.insert("seconds".into(), elapsed(started).into());
        done.push(row.into());
        if failed {
            failed_at = Some(i + 1);
            if !keep_going {
                break;
            }
        }
    }
    let ran = done.len();
    let mut o = object(
        json!({"tool": "logic", "command": "batch", "requested": steps.len(), "ran": ran, "results": done, "stopped_at": failed_at}),
    );
    let Some(failed_at) = failed_at else {
        return Ok(ok(o));
    };
    o.insert("hint".into(), if keep_going {
        "at least one step did not succeed (continue_on_error was set)".into()
    } else {
        format!("step {failed_at} did not succeed: the {} step(s) after it were NOT run. Nothing is undone automatically: read the state, then decide", steps.len() - ran).into()
    });
    Ok(unverified(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(v: Value) -> Outcome {
        let nothing_runs = Runner {
            bare: |_, _| unreachable!(),
            checked: |_, _| unreachable!(),
        };
        batch_command(&object(v), nothing_runs)
    }

    #[test]
    fn a_batch_is_checked_before_it_runs() {
        let error = |v: Value| batch(v).unwrap_err().body["error"].clone();
        assert_eq!(error(json!({"steps": []})), "invalid_params");
        assert_eq!(
            error(json!({"steps": [{"command": "bounse"}]})),
            "unknown_command"
        );
        assert_eq!(
            error(json!({"steps": [{"command": "batch"}]})),
            "invalid_params"
        );
        assert_eq!(
            error(
                json!({"steps": [{"command": "help"}, {"command": "set", "params": {"track": 0}}]})
            ),
            "confirmation_required"
        );
        let plan = batch(
            json!({"dry_run": true, "steps": [{"command": "set", "params": {"confirmed": true}}]}),
        )
        .unwrap();
        assert_eq!(plan.body["steps"][0]["changes_project"], true);
    }
}
