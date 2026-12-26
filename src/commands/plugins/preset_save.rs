use crate::commands::menus::dialog::verdict;
use crate::logic::dialogs::{describe_dialog, dialog_controls, sheets, DialogControl};
use crate::logic::menus::{cancel_menu, find_titled, menu_items, refuse_if_typing};
use crate::logic::windows::is_dialog_like;
use crate::logic::{app, dialogs, menus, plugin_window};
use crate::macos::ax::Element;
use crate::macos::search::is_disabled;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, object, Object, Outcome};
use crate::shared::text::canon;
use serde_json::json;

pub fn preset_save(
    window: &Element,
    app: &Element,
    target: &plugin_window::Target,
    params: &Object,
) -> Outcome {
    let name = params::text(params, &["name", "preset"]).trim().to_string();
    if name.is_empty()
        || name.chars().count() > 80
        || name.contains(['/', ':'])
        || name.starts_with('.')
    {
        return Err(fail(
            "invalid_params",
            "preset_save requires name (1 to 80 characters, no '/' or ':')",
        ));
    }
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "preset_save writes a setting file for this plug-in: call again with confirmed: true",
        ));
    }
    let Some(popup) = plugin_window::preset_popup(window) else {
        return Err(fail(
            "preset_menu_not_found",
            "the plug-in header has no settings pop-up",
        ));
    };
    refuse_if_typing()?;
    // A "Save As" of the project left open must never be taken for the setting's panel.
    let is_save_panel = |w: &Element| w.title().starts_with("Save Setting");
    let windows_before = app.windows();
    if windows_before.iter().any(is_save_panel) || !sheets(app).is_empty() {
        return Err(fail(
            "panel_already_open",
            "a save panel or a sheet is already open in Logic: close it first",
        ));
    }
    popup.press();
    let menu = menus::visible_menu(&popup, app).or_else(|| {
        app::focus(app);
        popup.press();
        menus::visible_menu(&popup, app)
    });
    let Some(menu) = menu else {
        return Err(fail(
            "menu_open_failed",
            "the settings menu of the plug-in did not open",
        ));
    };
    let Some(item) = find_titled(&menu_items(&menu), "Save As…").filter(|i| !is_disabled(i))
    else {
        cancel_menu(Some(&menu), app);
        return Err(fail(
            "menu_item_not_found",
            "'Save As…' is not available in the settings menu",
        ));
    };
    item.press();
    let panel = wait_for(40, 100, || {
        app.windows()
            .into_iter()
            .find(|w| is_save_panel(w) && !windows_before.contains(w))
    });
    let Some(panel) = panel else {
        return Err(fail(
            "save_panel_not_found",
            "the 'Save Setting as' panel did not appear",
        ));
    };
    let button = |title: &str| {
        dialog_controls(&panel)
            .into_iter()
            .find(|c| c.kind == "button" && c.label == title)
            .map(|c| c.element)
    };
    let cancel = || {
        if let Some(b) = button("Cancel") {
            b.press();
        }
    };
    let controls = dialog_controls(&panel);
    let fields: Vec<&DialogControl> = controls
        .iter()
        .filter(|c| {
            c.kind == "field"
                && c.element.text("AXSubrole") != "AXSearchField"
                && canon(&c.label).starts_with("save as")
        })
        .collect();
    let [field] = fields[..] else {
        cancel();
        return Err(fail(
            "name_field_not_found",
            format!(
                "the 'Save As:' field was not identified ({} candidates): panel cancelled",
                fields.len()
            ),
        ));
    };
    let folder = controls
        .iter()
        .find(|c| c.kind == "popup" && canon(&c.label).starts_with("where"))
        .map(|c| c.value.clone())
        .unwrap_or_default();
    field.element.set_text("AXValue", &name);
    pause(300);
    let save = (field.element.value() == name)
        .then(|| button("Save"))
        .flatten()
        .filter(|b| !is_disabled(b));
    let Some(save) = save else {
        cancel();
        return Err(fail(
            "name_not_written",
            "the name was not read back in the field, or Save is disabled: panel cancelled",
        ));
    };
    save.press();
    wait_for(30, 100, || {
        (!app.windows().iter().any(is_save_panel)).then_some(())
    });
    let mut o = plugin_window::base(target, Some(window));
    o.extend(object(
        json!({"command": "preset_save", "name": name, "folder": folder}),
    ));
    let question = dialogs::alert(app)
        .or_else(|| sheets(app).pop())
        .or_else(|| {
            app.windows()
                .into_iter()
                .find(|w| is_dialog_like(w) && !windows_before.contains(w))
        });
    if let Some(question) = question {
        o.insert("dialog".into(), describe_dialog(&question).into());
        return verdict(
            false,
            o,
            "Logic asks a question (a setting with that name may exist): answer it with `dialog`",
        );
    }
    pause(400);
    let shown = plugin_window::current_preset(window).unwrap_or_default();
    let done = shown == name;
    o.insert("preset".into(), shown.into());
    verdict(done, o, "the plug-in header does not show the saved name")
}
