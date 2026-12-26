use crate::logic::dialogs::{
    current_dialog, describe_dialog, dialog_controls, dialog_refusal, sheets, ui_changes,
    DialogControl,
};
use crate::logic::menu_risk::{menu_risk, MenuOrigin, MenuRisk};
use crate::logic::menus;
use crate::logic::menus::{
    cancel_menu, find_titled, item_info, menu_items, refuse_if_typing, submenu_of, titles_of,
};
use crate::logic::windows::window_titles;
use crate::macos::ax::Element;
use crate::macos::search::is_disabled;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{
    fail, merged, object, ok, opt_number, unverified, Object, Outcome, TOOL,
};
use crate::shared::text::canon;
use serde_json::{json, Value};

pub fn dialog_command(app: &Element, params: &Object) -> Outcome {
    let mut action = params::text(params, &["action"]).to_lowercase();
    if !params
        .get("action")
        .is_some_and(|a| a.is_string() || a.is_number() || a.is_boolean())
    {
        action = "read".into();
    }
    let window_name = params::text(params, &["window"]);
    let confirmed = params::confirmed(params);
    let Some(dialog) = current_dialog(app, &window_name) else {
        let windows: Vec<String> = app.windows().iter().map(Element::title).collect();
        return Ok(ok(object(
            json!({"tool": TOOL, "command": "dialog", "open": false,
            "note": "no Logic dialog, sheet or alert is open", "windows": windows}),
        )));
    };
    let base = object(json!({"tool": TOOL, "command": "dialog", "action": action}));
    match action.as_str() {
        "read" => Ok(ok(merged(&base, describe_dialog(&dialog).into()))),
        "close" => dialog_close(app, &dialog, base, confirmed),
        "set" => dialog_set(app, &dialog, base, params, confirmed),
        "press" => dialog_press(app, &dialog, base, params, &window_name, confirmed),
        _ => Err(fail(
            "invalid_params",
            "dialog action must be read | set | press",
        )),
    }
}

/// A settings window has neither OK nor Cancel: its settings apply at once and its close button closes it. An alert or a sheet
/// asks a question: it is only answered by a named button.
fn dialog_close(app: &Element, dialog: &Element, mut base: Object, confirmed: bool) -> Outcome {
    let [title, role, description] = dialog.texts(["AXTitle", "AXRole", "AXDescription"]);
    if !confirmed {
        return Err(fail(
            "confirmation_required",
            format!("dialog close closes the window '{title}': call again with confirmed: true"),
        ));
    }
    let is_question = role == "AXSheet" || description == "alert";
    let button = dialog
        .element("AXCloseButton")
        .filter(|b| !is_question && !is_disabled(b));
    let Some(button) = button else {
        return Err(fail("not_closable", "this dialog asks a question (or has no close button): answer it with dialog {action: 'press', button}"));
    };
    button.press();
    let gone = wait_for(10, 100, || (!app.windows().contains(dialog)).then_some(())).is_some();
    base.insert("closed".into(), title.as_str().into());
    if gone {
        return Ok(ok(base));
    }
    Err(unverified(merged(
        &base,
        json!({"hint": format!("the window '{title}' is still open")}),
    )))
}

pub fn verdict(done: bool, base: Object, hint: &str) -> Outcome {
    if done {
        return Ok(ok(base));
    }
    Err(unverified(merged(&base, json!({"hint": hint}))))
}

fn dialog_set(
    app: &Element,
    dialog: &Element,
    mut base: Object,
    params: &Object,
    confirmed: bool,
) -> Outcome {
    let field = params::text(params, &["field", "label", "control"]);
    if field.is_empty() {
        return Err(fail("invalid_params", "dialog set requires field (label, or current value of an unlabeled text field) and value | on | option"));
    }
    let option = params::text(params, &["option"]);
    if params.contains_key("value") || params.contains_key("on") || !option.is_empty() {
        if !confirmed {
            return Err(fail("confirmation_required", "writing a control of a Logic dialog can act at once: call again with confirmed: true"));
        }
        if let Some(refusal) = dialog_refusal(dialog, &[&option, &field]) {
            return Err(refusal);
        }
    }
    let mut controls = dialog_controls(dialog);
    controls.retain(|c| c.kind != "button");
    let wanted = canon(&field);
    let mut hits: Vec<&DialogControl> = controls
        .iter()
        .filter(|c| canon(&c.label) == wanted)
        .collect();
    if hits.is_empty() {
        hits = controls
            .iter()
            .filter(|c| c.label.is_empty() && canon(&c.value) == wanted)
            .collect();
    }
    if hits.len() != 1 {
        let known: Vec<String> = controls
            .iter()
            .take(60)
            .map(|c| format!("{} '{}' = '{}'", c.kind, c.label, c.value))
            .collect();
        return Err(fail(
            if hits.is_empty() {
                "field_not_found"
            } else {
                "field_ambiguous"
            },
            format!(
                "{} controls match '{field}'. Controls: {}",
                hits.len(),
                known.join(" | ")
            ),
        ));
    }
    let c = hits[0];
    base.extend(object(
        json!({"field": c.label, "kind": c.kind, "before": c.value}),
    ));
    match c.kind.as_str() {
        "field" => {
            let value = params
                .get("value")
                .and_then(Value::as_str)
                .map(String::from)
                .or_else(|| params::double(params, &["value"]).map(|d| format!("{d:?}")))
                .ok_or_else(|| fail("invalid_params", "a text field needs value"))?;
            // No AXConfirm: on a field it is the Return key, hence the dialog's default button.
            let code = c.element.set_text("AXValue", &value);
            pause(300);
            let after = c.element.value();
            let done = after == value;
            base.extend(object(json!({"after": after, "ax_code": code})));
            verdict(done, base, "the field did not read back the written value")
        }
        "checkbox" | "radio" => {
            let on = params::boolean(params, &["on", "value"]).ok_or_else(|| {
                fail(
                    "invalid_params",
                    "a checkbox or radio needs on: true | false",
                )
            })?;
            let state = || c.element.value() == "1";
            if state() != on {
                c.element.press();
                pause(300);
            }
            let after = state();
            base.insert("after".into(), if after { "1" } else { "0" }.into());
            verdict(
                after == on,
                base,
                "the control did not read back the requested state",
            )
        }
        "popup" => dialog_set_popup(app, dialog, base, params, c),
        "slider" => {
            let wanted = params::double(params, &["value"])
                .ok_or_else(|| fail("invalid_params", "a slider needs value (number)"))?;
            let read = || c.element.number("AXValue");
            for _ in 0..300 {
                let Some(current) = read().filter(|v| (v - wanted).abs() > 0.0001) else {
                    break;
                };
                c.element.set_number(wanted);
                pause(25);
                if read() == Some(current) {
                    break;
                }
            }
            let after = read();
            base.insert("after".into(), opt_number(after));
            verdict(
                after.is_some_and(|v| (v - wanted).abs() < 0.0001),
                base,
                "the slider stopped short of the value",
            )
        }
        other => Err(fail("unsupported_control", other)),
    }
}

fn dialog_set_popup(
    app: &Element,
    dialog: &Element,
    mut base: Object,
    params: &Object,
    c: &DialogControl,
) -> Outcome {
    let option = params::text(params, &["option", "value"]);
    let origin = MenuOrigin::Local {
        menu: c.label.clone(),
        window: dialog.title(),
    };
    if !option.is_empty() {
        if let MenuRisk::Forbidden(why) = menu_risk(&[&option], &origin) {
            return Err(fail(
                "forbidden_item",
                format!("'{option}' is never chosen by this tool ({why})."),
            ));
        }
    }
    refuse_if_typing()?;
    c.element.press();
    let Some(menu) = menus::visible_menu(&c.element, app) else {
        return Err(fail("menu_open_failed", "the pop-up menu did not open"));
    };
    let items = menu_items(&menu);
    if option.is_empty() {
        let entries: Vec<Object> = items.iter().filter_map(item_info).collect();
        cancel_menu(Some(&menu), app);
        return Ok(ok(merged(&base, json!({"options": entries}))));
    }
    let item = find_titled(&items, &option).filter(|i| submenu_of(i).is_none() && !is_disabled(i));
    let Some(item) = item else {
        let mut titles = titles_of(&items);
        titles.truncate(60);
        cancel_menu(Some(&menu), app);
        return Err(fail(
            "option_not_found",
            format!(
                "'{option}' is not a selectable option of that pop-up. Options: {}",
                titles.join(" | ")
            ),
        ));
    };
    if let MenuRisk::Forbidden(why) = menu_risk(&[item.title()], &origin) {
        cancel_menu(Some(&menu), app);
        return Err(fail(
            "forbidden_item",
            format!("that option is never chosen by this tool ({why})."),
        ));
    }
    item.press();
    pause(400);
    let mut after = c.element.value();
    if after.is_empty() {
        // An empty pop-up proves nothing: read again in the refreshed dialog.
        let label = canon(&c.label);
        after = dialog_controls(dialog)
            .into_iter()
            .find(|f| f.kind == "popup" && canon(&f.label) == label)
            .map(|f| f.value)
            .unwrap_or_default();
    }
    base.insert("after".into(), after.as_str().into());
    if after.is_empty() {
        return verdict(
            false,
            base,
            "the pop-up reads nothing after the choice: check it with dialog {}",
        );
    }
    verdict(
        canon(&after) == canon(&option),
        base,
        "the pop-up did not read back the chosen option",
    )
}

fn dialog_press(
    app: &Element,
    dialog: &Element,
    mut base: Object,
    params: &Object,
    window_name: &str,
    confirmed: bool,
) -> Outcome {
    let title = params::text(params, &["button", "title"]);
    if title.is_empty() {
        return Err(fail(
            "invalid_params",
            "dialog press requires button (exact title, see dialog read)",
        ));
    }
    if !confirmed {
        return Err(fail("confirmation_required", "pressing a dialog button answers Logic on the user's behalf: call again with confirmed: true"));
    }
    if let Some(refusal) = dialog_refusal(dialog, &[&title]) {
        return Err(refusal);
    }
    let mut buttons = dialog_controls(dialog);
    buttons.retain(|c| c.kind == "button");
    let wanted = canon(&title);
    let hits: Vec<&DialogControl> = buttons
        .iter()
        .filter(|c| canon(&c.label) == wanted)
        .collect();
    if hits.len() != 1 {
        let known: Vec<&str> = buttons.iter().map(|b| b.label.as_str()).collect();
        return Err(fail(
            if hits.is_empty() {
                "button_not_found"
            } else {
                "button_ambiguous"
            },
            format!(
                "{} buttons titled '{title}'. Buttons: {}",
                hits.len(),
                known.join(" | ")
            ),
        ));
    }
    let button = hits[0];
    if is_disabled(&button.element) {
        return Err(fail("button_disabled", format!("'{title}' is greyed out")));
    }
    let (before, sheets_before) = (window_titles(app), sheets(app).len());
    let title_before = dialog.title();
    button.element.press();
    pause(800);
    let still = current_dialog(app, window_name);
    let closed = still.as_ref() != Some(dialog);
    base.extend(object(
        json!({"pressed": button.label, "dialog_was": title_before, "dialog_closed": closed}),
    ));
    base.extend(ui_changes(app, &before, sheets_before));
    if let Some(other) = still.filter(|_| closed && !base.contains_key("dialog")) {
        base.insert("dialog".into(), describe_dialog(&other).into());
    }
    let hint = format!("the dialog is still open after pressing '{}'", button.label);
    verdict(closed, base, &hint)
}
