use crate::logic::menu_risk::MenuOrigin;
use crate::logic::menus;
use crate::logic::menus::{walk_open_menu, OpenMenuOutcome, BUSY_HINT};
use crate::logic::region_inspector13::{
    collapse_region_sections13, expand_region_sections13, read_row, region_inspector13,
    shown_number, Inspector13Row,
};
use crate::macos::ax::Element;
use crate::macos::presence::keyboard_busy;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome};
use crate::shared::text::{canon, segments};
use serde_json::{json, Value};

pub fn region_inspector13_command(
    app: &Element,
    main: &Element,
    command: &str,
    params: &Object,
    shown_by_us: bool,
    region_name: &str,
) -> Outcome {
    let opened = expand_region_sections13(main);
    let outcome = run(app, main, command, params, shown_by_us, region_name);
    collapse_region_sections13(main, &opened);
    outcome
}

fn verdict(done: bool, mut base: Object, hint: impl Into<String>) -> Outcome {
    if done {
        return Ok(ok(base));
    }
    base.insert("hint".into(), hint.into().into());
    Err(unverified(base))
}

fn run(
    app: &Element,
    main: &Element,
    command: &str,
    params: &Object,
    shown_by_us: bool,
    region_name: &str,
) -> Outcome {
    let setting = command == "region_set";
    let Some((title, rows, _)) = region_inspector13(main) else {
        return Err(fail(
            "inspector_not_found",
            "the Region inspector is not readable (Inspector panel hidden, or no region selected)",
        ));
    };
    // The inspector writes into the WHOLE selection: only when it shows the wanted region, alone.
    if setting && !region_name.is_empty() && title != region_name {
        return Err(fail("selection_not_exclusive", format!("the Region inspector shows '{title}', not '{region_name}' alone (other regions are still selected, perhaps outside the visible area): nothing written. Use select {{none: true}}, then try again.")));
    }
    let mut base =
        object(json!({"tool": "logic", "command": command, "inspected": title, "logic": "13"}));
    if shown_by_us {
        base.insert(
            "note".into(),
            "the Inspector panel was hidden: it is now shown".into(),
        );
    }
    if !setting {
        let listed: Vec<Value> = rows
            .iter()
            .map(|r| {
                let kind = if r.kind == "button" {
                    "menu_or_number"
                } else {
                    &r.kind
                };
                json!({"param": r.label, "kind": kind, "value": r.value})
            })
            .collect();
        base.insert("params".into(), listed.into());
        base.insert("note13".into(), "checkboxes, steppers and menus can be set. On Logic 13.0.0 the number fields (Transpose, Velocity Offset, Delay, Q-Swing…) read as menu_or_number and cannot be set; since 13.0.1 they are steppers".into());
        return Ok(ok(base));
    }
    let wanted = params::text(params, &["param", "name"]);
    if wanted.is_empty() {
        return Err(fail(
            "invalid_params",
            "region_set requires param (see region_get) and value | on | option",
        ));
    }
    let Some(row) = rows.iter().find(|r| canon(&r.label) == canon(&wanted)) else {
        let known: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        return Err(fail(
            "param_not_found",
            format!(
                "no Region inspector parameter named '{wanted}'. Parameters: {}",
                known.join(", ")
            ),
        ));
    };
    base.insert("param".into(), row.label.as_str().into());
    base.insert("before".into(), row.value.as_str().into());
    let reread = || {
        read_row(main, &row.label)
            .map(|r| r.value)
            .unwrap_or_default()
    };
    match row.kind.as_str() {
        "checkbox" => {
            let on = params::boolean(params, &["on", "value"]).ok_or_else(|| {
                fail(
                    "invalid_params",
                    format!("'{}' is a checkbox: give on: true | false", row.label),
                )
            })?;
            base.insert("kind".into(), "checkbox".into());
            if (row.value == "1") != on {
                row.control.press();
                pause(350);
            }
            let after = reread();
            base.insert("after".into(), after.as_str().into());
            verdict(
                (after == "1") == on,
                base,
                "the checkbox did not read back the requested state",
            )
        }
        "stepper" => {
            let target = params::double(params, &["value"]).ok_or_else(|| {
                fail(
                    "invalid_params",
                    format!("'{}' needs value (a number)", row.label),
                )
            })?;
            base.insert("kind".into(), "stepper".into());
            let mut current = shown_number(&row.value);
            for _ in 0..400 {
                let Some(now) = current.filter(|v| (*v - target).abs() > 1e-6) else {
                    break;
                };
                let Some(fresh) = read_row(main, &row.label) else {
                    break;
                };
                fresh.control.perform(if target > now {
                    "AXIncrement"
                } else {
                    "AXDecrement"
                });
                pause(40);
                let next = shown_number(&reread());
                if next == current {
                    break; // at its limit
                }
                if next.is_some_and(|n| (n > target) == (target > now) && n != target) {
                    break; // the step is larger than what is left
                }
                current = next;
            }
            let after = reread();
            base.insert("after".into(), after.as_str().into());
            verdict(
                shown_number(&after).is_some_and(|n| (n - target).abs() < 1e-6),
                base,
                format!("the value stopped at {after} (limit reached, or Logic refused the step)"),
            )
        }
        "button" => set_by_menu(app, main, params, row, base),
        _ => Err(fail(
            "read_only",
            format!("'{}' is read only here ({})", row.label, row.value),
        )),
    }
}

/// A press opens a menu (Quantize…); on a number field nothing happens.
fn set_by_menu(
    app: &Element,
    main: &Element,
    params: &Object,
    row: &Inspector13Row,
    mut base: Object,
) -> Outcome {
    if keyboard_busy(45.0) {
        return Err(fail("user_busy", BUSY_HINT));
    }
    row.control.press();
    let Some(root) = menus::visible_menu(&row.control, app) else {
        return Err(fail("not_settable_on_logic13", format!("'{}' is a number field of the Logic 13 Region inspector: it does not accept Accessibility, clicks or keys from this server yet. Set it by hand in the inspector (nothing was changed)", row.label)));
    };
    base.insert("kind".into(), "menu".into());
    let option = segments(&params::text(params, &["option", "value"]));
    let origin = MenuOrigin::Local {
        menu: row.label.clone(),
        window: "Region inspector".into(),
    };
    match walk_open_menu(&root, app, &option, &origin, true, option.is_empty()) {
        OpenMenuOutcome::Failure(code, hint) => return Err(fail(&code, hint)),
        OpenMenuOutcome::Listed(entries) => {
            base.insert("options".into(), entries.into());
            return Ok(ok(base));
        }
        OpenMenuOutcome::Pressed(_) => {}
    }
    pause(400);
    let wanted = option.last().map(String::as_str).unwrap_or_default();
    let fresh = read_row(main, &row.label);
    let after = fresh.as_ref().map(|r| r.value.clone()).unwrap_or_default();
    base.insert("after".into(), after.as_str().into());
    if canon(&after) == canon(wanted) {
        return Ok(ok(base));
    }
    // Logic 13 shortens some values in the field ("Beats" for "On + Align Bars and Beats"): the entry checked in the reopened menu
    // decides.
    if after != row.value && !keyboard_busy(45.0) {
        if let Some(control) = fresh.map(|r| r.control) {
            control.press();
            let entries = menus::visible_menu(&control, app)
                .map(|root| walk_open_menu(&root, app, &[] as &[&str], &origin, true, true));
            if let Some(OpenMenuOutcome::Listed(entries)) = entries {
                let checked = entries
                    .iter()
                    .find(|e| e.get("checked") == Some(&Value::Bool(true)))
                    .and_then(|e| e["title"].as_str())
                    .filter(|t| canon(t) == canon(wanted));
                if let Some(checked) = checked {
                    base.insert("checked_in_menu".into(), checked.into());
                    return Ok(ok(base));
                }
            }
        }
    }
    let hint = if after == row.value {
        "the menu still shows the previous value".to_string()
    } else {
        format!("the menu reads '{after}', not '{wanted}'")
    };
    verdict(false, base, hint)
}
