use crate::commands::regions::{inspector13, select};
use crate::logic::region_inspector::{
    inspector_group, region_inspector, step_control, InspectorRow,
};
use crate::logic::{app, control_bar, menu_risk, menus};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::system::{pause, wait_for};
use crate::shared::reply::{fail, object, ok, unverified, with, Object, Outcome};
use crate::shared::{params, text};
use serde_json::{json, Value};

pub fn region_inspector_command(
    app: &Element,
    main: &Element,
    command: &str,
    params: &Object,
) -> Outcome {
    let setting = command == "region_set";
    if setting && !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "region_set changes the selected region's parameters: call again with confirmed: true",
        ));
    }
    let shown_by_us = show_inspector(main);
    let region_name = params::text(params, &["region"]);
    if !region_name.is_empty() {
        let mut selection = object(json!({"region": region_name}));
        if let Some(i) = params.get("index") {
            selection.insert("index".into(), i.clone());
        }
        let selected = select::select_command(app, main, &selection)?;
        if selected.is_error {
            return Ok(selected);
        }
        pause(300);
    }
    // Logic 13's inspector is flat, without a table.
    if app::is_version_13_or_later() {
        return inspector13::region_inspector13_command(
            app,
            main,
            command,
            params,
            shown_by_us,
            &region_name,
        );
    }
    let (title, rows, more) = region_inspector(main).ok_or_else(|| fail("inspector_not_found", "the Region inspector is not readable (Inspector panel hidden, or its Region block is collapsed)"))?;
    // The inspector writes to the WHOLE selection, regions out of view included: nothing is written unless its title is the
    // requested name alone.
    if setting && !region_name.is_empty() && title != region_name {
        return Err(fail("selection_not_exclusive", format!("the Region inspector shows '{title}', not '{region_name}' alone (other regions are still selected, perhaps outside the visible area): nothing written. Use select {{none: true}}, then try again.")));
    }
    let mut base = object(json!({"tool": "logic", "command": command, "inspected": title}));
    if shown_by_us {
        base.insert(
            "note".into(),
            "the Inspector panel was hidden: it is now shown".into(),
        );
    }
    let collapsed = more.filter(|m| m.value() == "0");
    if !setting {
        let listing: Vec<Value> = rows
            .iter()
            .map(|r| json!({"param": r.label, "kind": r.kind, "value": r.value}))
            .collect();
        base.insert("params".into(), listing.into());
        if collapsed.is_some() {
            base.insert(
                "more".into(),
                "collapsed (region_set opens it when the parameter is not in the list)".into(),
            );
        }
        return Ok(ok(base));
    }
    let row = find_row(main, rows, collapsed, params)?;
    base.insert("param".into(), row.label.as_str().into());
    base.insert("kind".into(), row.kind.as_str().into());
    base.insert("before".into(), row.value.as_str().into());
    let Written { after, good, hint } = match row.kind.as_str() {
        "checkbox" => set_checkbox(main, &row, params)?,
        "slider" => set_slider(main, &row, params)?,
        "popup" => match choose_option(app, main, &row, params)? {
            Choice::Made(written) => written,
            Choice::Listed(entries) => return Ok(ok(with(base, json!({"options": entries})))),
        },
        _ => write_field(main, &row, params)?,
    };
    base.insert("after".into(), after.into());
    if good {
        return Ok(ok(base));
    }
    base.insert("hint".into(), hint.into());
    Ok(unverified(base))
}

/// True when it was hidden.
fn show_inspector(main: &Element) -> bool {
    if inspector_group(main).is_some() {
        return false;
    }
    let Some(button) = control_bar::bar_control(main, "Inspector", &["AXCheckBox"]) else {
        return false;
    };
    button.press();
    wait_for(15, 100, || inspector_group(main));
    true
}

/// Opens the collapsed part of the inspector when the row is not in the visible one.
fn find_row(
    main: &Element,
    mut rows: Vec<InspectorRow>,
    collapsed: Option<Element>,
    params: &Object,
) -> Outcome<InspectorRow> {
    let wanted = params::text(params, &["param", "name"]);
    if wanted.is_empty() {
        return Err(fail(
            "invalid_params",
            "region_set requires param (see region_get) and value | on | option",
        ));
    }
    let key = text::canon(&wanted);
    let position = |rows: &[InspectorRow]| rows.iter().position(|r| text::canon(&r.label) == key);
    let mut at = position(&rows);
    if let (None, Some(more)) = (at, collapsed) {
        more.press();
        pause(450);
        if let Some((_, again, _)) = region_inspector(main) {
            rows = again;
            at = position(&rows);
        }
    }
    let Some(at) = at else {
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        return Err(fail(
            "param_not_found",
            format!(
                "no Region inspector parameter named '{wanted}'. Parameters: {}",
                labels.join(", ")
            ),
        ));
    };
    Ok(rows.swap_remove(at))
}

struct Written {
    after: String,
    good: bool,
    hint: String,
}

enum Choice {
    Made(Written),
    /// No option was given: those of the menu.
    Listed(Vec<Object>),
}

fn reread(main: &Element, row: &InspectorRow) -> String {
    region_inspector(main)
        .and_then(|(_, rows, _)| rows.into_iter().find(|r| r.label == row.label))
        .map_or_else(|| row.control.value(), |r| r.value)
}

fn set_checkbox(main: &Element, row: &InspectorRow, params: &Object) -> Outcome<Written> {
    let on = params::boolean(params, &["on", "value"]).ok_or_else(|| {
        fail(
            "invalid_params",
            format!("'{}' is a checkbox: give on: true | false", row.label),
        )
    })?;
    if (row.value == "1") != on {
        row.control.press();
        pause(350);
    }
    let after = reread(main, row);
    Ok(Written {
        good: (after == "1") == on,
        after,
        hint: "the checkbox did not read back the requested state".into(),
    })
}

fn set_slider(main: &Element, row: &InspectorRow, params: &Object) -> Outcome<Written> {
    let v = params::double(params, &["value"])
        .filter(|v| v.is_finite())
        .ok_or_else(|| {
            fail(
                "invalid_params",
                format!("'{}' needs value (number)", row.label),
            )
        })?;
    step_control(&row.control, v);
    let after = reread(main, row);
    Ok(Written {
        good: after.trim().parse() == Ok(v),
        after,
        hint: "the parameter stopped at another value (out of range, or a coarser step)".into(),
    })
}

fn choose_option(
    app: &Element,
    main: &Element,
    row: &InspectorRow,
    params: &Object,
) -> Outcome<Choice> {
    let option = text::segments(&params::text(params, &["option", "value"]));
    if presence::keyboard_busy(45.0) {
        return Err(fail("user_busy", menus::BUSY_HINT));
    }
    row.control.press();
    let root = menus::visible_menu(&row.control, app).ok_or_else(|| {
        fail(
            "menu_open_failed",
            format!("the '{}' menu did not open", row.label),
        )
    })?;
    let origin = menu_risk::MenuOrigin::Local {
        menu: row.label.clone(),
        window: "Region inspector".into(),
    };
    match menus::walk_open_menu(&root, app, &option, origin, true, option.is_empty()) {
        menus::OpenMenuOutcome::Failure(code, hint) => return Err(fail(&code, hint)),
        menus::OpenMenuOutcome::Listed(entries) => return Ok(Choice::Listed(entries)),
        menus::OpenMenuOutcome::Pressed(_) => {}
    }
    pause(400);
    let after = reread(main, row);
    let chosen = option.last().cloned().unwrap_or_default();
    let hint = if after == row.value {
        "the pop-up still shows the previous value".into()
    } else {
        format!("the pop-up reads '{after}', not '{chosen}'")
    };
    Ok(Choice::Made(Written {
        good: text::canon(&after) == text::canon(&chosen),
        after,
        hint,
    }))
}

fn write_field(main: &Element, row: &InspectorRow, params: &Object) -> Outcome<Written> {
    let value = params.get("value").and_then(Value::as_str).ok_or_else(|| {
        fail(
            "invalid_params",
            format!("'{}' needs value (text)", row.label),
        )
    })?;
    row.control.set_text("AXValue", value);
    pause(300);
    let after = reread(main, row);
    Ok(Written {
        good: after == value,
        after,
        hint: "this field does not accept a direct write: use the generic mouse or the Event Float instead".into(),
    })
}
