use crate::commands::audit::checks::AuditStep;
use crate::commands::audit::project::{project_audit, Audit};
use crate::commands::mixer::switches;
use crate::commands::tracks::single;
use crate::commands::transport::panel;
use crate::logic::track_report;
use crate::logic::{dialogs, strips, tracks};
use crate::macos::ax::Element;
use crate::macos::system;
use crate::shared::params;
use crate::shared::params::text_or;
use crate::shared::reply::{fail, object, ok, reply_of, unverified, Object, Outcome, Reply};
use serde_json::{json, Value};
use std::collections::HashSet;

pub fn project_cleanup_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let action = text_or(p, &["action"], "plan").to_lowercase();
    if action == "plan" {
        return Ok(cleanup_plan(app, main, p));
    }
    if action != "apply" {
        return Err(fail("invalid_params", "project_cleanup action: plan (default, read-only) | apply {step: '<id from the plan>', confirmed: true}"));
    }
    let step_id = params::text(p, &["step", "step_id"]).trim().to_string();
    if step_id.is_empty() {
        return Err(fail(
            "invalid_params",
            "project_cleanup apply needs step: an id from project_cleanup {action: 'plan'}",
        ));
    }
    if !params::confirmed(p) {
        return Err(fail(
            "confirmation_required",
            "project_cleanup apply changes the project: call again with confirmed: true",
        ));
    }
    if let Some(blocked) = dialogs::open_dialog_refusal(app, "project_cleanup") {
        return Err(blocked);
    }
    // The plan is made again at every call: only a step that the project justifies now is applied, never one described by
    // the caller.
    let audit = project_audit(app, main, false);
    let Some(step) = audit.steps.iter().find(|s| s.id == step_id) else {
        let ids: Vec<&str> = audit.steps.iter().map(|s| s.id.as_str()).collect();
        let ids = if ids.is_empty() {
            "none".into()
        } else {
            ids.join(", ")
        };
        return Err(fail(
            "unknown_step",
            format!("no step '{step_id}' in the plan of the project as it is now. Steps: {ids}"),
        ));
    };
    if !step.applies_itself {
        let by_hand = step.command.clone().unwrap_or_else(|| json!({}));
        return Err(fail(
            "step_not_automatic",
            format!(
                "'{}' is a decision, not a gesture: {} By hand: {by_hand}",
                step.id, step.what
            ),
        ));
    }
    let o = object(
        json!({"tool": "logic", "command": "project_cleanup", "action": "apply", "step": step.id, "what": step.what}),
    );
    match step.id.as_str() {
        "show_mixer" => show_mixer(app, main, o),
        "clear_solo" => clear_switch(app, main, &audit, step, ("solo", "solo"), o),
        "clear_arm" => clear_switch(app, main, &audit, step, ("arm", "record_enabled"), o),
        id if id.starts_with("rename_") => rename_tracks(app, main, &audit, step, p, o),
        id => Err(fail(
            "step_not_automatic",
            format!("'{id}' has no automatic gesture"),
        )),
    }
}

fn cleanup_plan(app: &Element, main: &Element, p: &Object) -> Reply {
    let with_markers = params::boolean(p, &["markers"]).unwrap_or(true);
    let audit = project_audit(app, main, with_markers);
    let note = if audit.steps.is_empty() {
        "nothing to clean up"
    } else {
        "nothing was changed. Apply one step at a time: project_cleanup {action: 'apply', step: '<id>', confirmed: true}"
    };
    ok(object(json!({
        "tool": "logic", "command": "project_cleanup", "action": "plan", "status": audit.report["status"],
        "steps": audit.steps.iter().map(AuditStep::json).collect::<Vec<_>>(), "count": audit.steps.len(), "note": note,
    })))
}

fn stopped(mut o: Object, done: Vec<Value>, hint: String) -> Outcome {
    o.insert("done".into(), done.into());
    o.insert("hint".into(), hint.into());
    Ok(unverified(o))
}

fn show_mixer(app: &Element, main: &Element, mut o: Object) -> Outcome {
    let shown = panel::panel_command(main, &object(json!({"name": "Mixer", "on": true})))?;
    if shown.is_error {
        return Ok(shown);
    }
    let count = strips::mixer_strips(app).len();
    o.insert("mixer_strips".into(), count.into());
    Ok(ok(o))
}

/// The switch: the command that turns it off, and its key in a row of the track list.
fn clear_switch(
    app: &Element,
    main: &Element,
    audit: &Audit,
    step: &AuditStep,
    (which, switch): (&str, &str),
    mut o: Object,
) -> Outcome {
    let mut done: Vec<Value> = Vec::new();
    for index in &step.tracks {
        // By its place in the track list: certain even with shared names or a hidden Mixer.
        let target = object(json!({"track_index": index, "on": false, "confirmed": true}));
        let result = reply_of(switches::mute_solo_command(app, main, which, &target));
        done.push(json!({"track_index": index, "name": audit.name_of(*index), "cleared": !result.is_error}));
        if result.is_error {
            return stopped(o, done, format!("{which} could not be turned off on track {index} '{}': stopped there. Call {which} on it to see why", audit.name_of(*index)));
        }
    }
    system::pause(250);
    let still: Vec<usize> = tracks::track_headers(main)
        .iter()
        .filter(|h| {
            track_report::track_row(&h.element, &[]).get(switch) == Some(&Value::Bool(true))
        })
        .map(|h| h.index)
        .collect();
    o.insert("done".into(), done.into());
    o.insert("still_on".into(), still.as_slice().into());
    if still.is_empty() {
        return Ok(ok(o));
    }
    o.insert(
        "hint".into(),
        format!("{} tracks still read {which} on", still.len()).into(),
    );
    Ok(unverified(o))
}

fn rename_tracks(
    app: &Element,
    main: &Element,
    audit: &Audit,
    step: &AuditStep,
    p: &Object,
    mut o: Object,
) -> Outcome {
    let kept: Vec<(usize, &str)> = audit
        .tracks
        .iter()
        .map(|t| (t.index, t.name.as_str()))
        .collect();
    let wanted = wanted_names(p, &step.id, &step.tracks, &kept)?;
    let mut done: Vec<Value> = Vec::new();
    for (index, to) in &wanted {
        let result = reply_of(single::track_command(
            app,
            main,
            "track_rename",
            &object(json!({"index": index, "to": to, "confirmed": true})),
        ));
        done.push(json!({"track_index": index, "before": audit.name_of(*index), "requested": to, "renamed": !result.is_error}));
        if result.is_error {
            return stopped(o, done, format!("track {index} could not be renamed: stopped there. Call track_rename on it to see why"));
        }
    }
    o.insert("done".into(), done.into());
    let headers = tracks::track_headers(main);
    let all_good = wanted
        .iter()
        .all(|(index, to)| headers.iter().any(|h| h.index == *index && h.name == *to));
    if all_good {
        return Ok(ok(o));
    }
    o.insert(
        "hint".into(),
        "the track list does not read back every requested name: see tracks {}".into(),
    );
    Ok(unverified(o))
}

/// All checked before the first renaming.
fn wanted_names(
    p: &Object,
    step: &str,
    allowed: &[usize],
    tracks: &[(usize, &str)],
) -> Outcome<Vec<(usize, String)>> {
    let refuse = |hint: String| Err(fail("invalid_params", hint));
    let Some(names) = p
        .get("names")
        .and_then(Value::as_object)
        .filter(|n| !n.is_empty())
    else {
        return refuse(format!("'{step}' needs names: {{\"<track index>\": \"new name\", …}} for tracks among {allowed:?}"));
    };
    let mut wanted: Vec<(usize, String)> = Vec::new();
    for (key, value) in names {
        let Some(index) = key.parse().ok().filter(|i| allowed.contains(i)) else {
            return refuse(format!(
                "names key '{key}' is not one of the tracks of this step: {allowed:?}"
            ));
        };
        let to = value.as_str().map(str::trim).unwrap_or_default();
        if to.is_empty() || to.chars().count() > 120 {
            return refuse(format!(
                "names['{key}'] must be a non-empty text of 120 characters at most"
            ));
        }
        wanted.push((index, to.into()));
    }
    if wanted.iter().map(|w| &w.1).collect::<HashSet<_>>().len() != wanted.len() {
        return refuse("the new names must differ from each other".into());
    }
    let clash = wanted.iter().find(|(_, to)| {
        tracks
            .iter()
            .any(|(index, name)| name == to && !wanted.iter().any(|w| w.0 == *index))
    });
    if let Some((_, to)) = clash {
        return refuse(format!(
            "'{to}' is already the name of another track: it would make a new duplicate"
        ));
    }
    wanted.sort_by_key(|w| w.0);
    Ok(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_names_are_checked_before_any_renaming() {
        let tracks = [(0, "Organ"), (1, "Organ"), (2, "Vox")];
        let names =
            |v: Value| wanted_names(&object(json!({"names": v})), "rename_x", &[0, 1], &tracks);
        assert_eq!(
            names(json!({"1": " B ", "0": "A"})).unwrap(),
            [(0, "A".to_string()), (1, "B".to_string())]
        );
        for wrong in [
            json!({}),
            json!({"2": "A"}),
            json!({"x": "A"}),
            json!({"0": " "}),
            json!({"0": 3}),
            json!({"0": "A", "1": "A"}),
            json!({"0": "Vox"}),
            json!({"0": "Organ"}),
            json!({"0": "a".repeat(121)}),
        ] {
            assert!(names(wrong.clone()).is_err(), "{wrong}");
        }
        let swap = [(0, "A"), (1, "B")];
        let p = object(json!({"names": {"0": "B", "1": "A"}}));
        assert!(wanted_names(&p, "rename_x", &[0, 1], &swap).is_ok());
    }
}
