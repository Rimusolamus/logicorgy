use crate::logic::app;
use crate::logic::app::open_projects;
use crate::logic::dialogs::open_question;
use crate::logic::installation::{bundle_identifiers, hand_to_logic, installed_app};
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use objc2_app_kit::NSRunningApplication;
use serde_json::{json, Value};

fn describe_process(process: Option<&NSRunningApplication>) -> Value {
    let Some(process) = process else {
        return json!({"running": false});
    };
    let mut d = json!({
        "running": true, "active": process.isActive(), "hidden": process.isHidden(),
        "bundle_id": process.bundleIdentifier().map(|s| s.to_string()).unwrap_or_default(),
    });
    if let Some(url) = process.bundleURL() {
        d["version"] = app::version().unwrap_or_default().into();
        d["app"] = url
            .lastPathComponent()
            .map(|s| s.to_string())
            .unwrap_or_default()
            .into();
    }
    d
}

pub fn app_command(params: &Object) -> Outcome {
    let action = params::text(params, &["action"]).to_lowercase();
    let mut o = object(
        json!({"tool": "logic", "command": "app", "action": if action.is_empty() { "read" } else { &action }}),
    );
    match action.as_str() {
        "" => {
            o.extend(object(describe_process(app::process().as_deref())));
            Ok(ok(merged(&o, json!({"open_projects": open_projects()}))))
        }
        "launch" => {
            if let Some(process) = app::process() {
                o.extend(object(describe_process(Some(&process))));
                return Ok(ok(merged(
                    &o,
                    json!({"note": "Logic Pro is already running"}),
                )));
            }
            let path = installed_app().ok_or_else(|| {
                fail(
                    "logic_not_installed",
                    format!(
                        "no Logic Pro was found on this Mac (looked for: {})",
                        bundle_identifiers().join(", ")
                    ),
                )
            })?;
            hand_to_logic(&path, None).map_err(|e| {
                fail(
                    "launch_failed",
                    format!("macOS could not launch Logic Pro: {e}"),
                )
            })?;
            for _ in 0..160 {
                pause(500);
                if app::app().is_some_and(|a| a.element("AXMenuBar").is_some()) {
                    break;
                }
            }
            let (Some(process), Some(app)) = (app::process(), app::app()) else {
                return Ok(unverified(merged(
                    &o,
                    json!({"hint": "Logic Pro was asked to launch but is not reachable after 80 s"}),
                )));
            };
            o.extend(object(describe_process(Some(&process))));
            if let Some(question) = open_question(&app) {
                o.insert("dialog".into(), question.into());
            }
            o.insert("open_projects".into(), open_projects().into());
            Ok(ok(o))
        }
        "quit" => {
            if !params::confirmed(params) {
                return Err(fail("confirmation_required", "app quit closes Logic Pro and every open project: call again with confirmed: true"));
            }
            let Some(process) = app::process() else {
                return Ok(ok(merged(
                    &o,
                    json!({"running": false, "note": "Logic Pro is not running"}),
                )));
            };
            o.insert("open_projects_before".into(), open_projects().into());
            // A polite request: with unsaved changes Logic asks its question, returned as it is.
            if !process.terminate() {
                return Err(fail(
                    "quit_refused",
                    "Logic Pro did not accept the request to quit",
                ));
            }
            for _ in 0..60 {
                pause(250);
                if process.isTerminated() || app::process().is_none() {
                    break;
                }
                if let Some(question) = app::app().and_then(|a| open_question(&a)) {
                    return Ok(unverified(merged(
                        &o,
                        json!({"dialog": question, "running": true, "error": "logic_dialog_open",
                            "hint": "Logic asks something before quitting (unsaved changes): read it and answer with dialog. Nothing was answered"}),
                    )));
                }
            }
            let gone = app::process().is_none();
            o.insert("running".into(), (!gone).into());
            Ok(if gone {
                ok(o)
            } else {
                unverified(merged(
                    &o,
                    json!({"hint": "Logic Pro is still running 15 s after the request to quit"}),
                ))
            })
        }
        _ => Err(fail(
            "invalid_params",
            "app takes action: launch | quit (nothing = read whether Logic Pro is running)",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_need_a_real_true() {
        let p = object(json!({"action": "quit", "confirmed": "true"}));
        assert_eq!(
            app_command(&p).unwrap_err().body["error"],
            "confirmation_required"
        );
    }
}
