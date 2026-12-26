use crate::commands::call::{reach_logic, Blocked};
use crate::commands::plugins::preset::normalized_menu_title;
use crate::logic::menus::{has_submenu, item_titles, menu_item, open_submenu, visible_menu};
use crate::logic::{app, strips};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::search::descendant;
use crate::macos::system::wait_for;
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome};
use crate::shared::text::same;
use crate::shared::{params, text};
use serde_json::{json, Value};

/// Commands of the Setting menu that change or erase the strip: never pressed here.
const SETTING_MENU_COMMANDS: [&str; 15] = [
    "Next Channel Strip Setting",
    "Previous Channel Strip Setting",
    "Copy Channel Strip Setting",
    "Paste Channel Strip Setting",
    "Paste Plug-ins Only",
    "Paste Sends Only",
    "Bypass All Effect Plug-ins",
    "Remove Bypassed Plug-ins",
    "Remove Empty Insert Slots",
    "Remove All Effect Plug-ins",
    "Remove All Sends",
    "Reset Channel Strip",
    "Save Channel Strip Setting as…",
    "Save as Performance…",
    "Delete Channel Strip Setting",
];

fn is_setting_menu_command(title: &str) -> bool {
    let t = normalized_menu_title(title);
    SETTING_MENU_COMMANDS
        .iter()
        .any(|c| normalized_menu_title(c) == t)
}

pub fn strip_setting_command(command: &str, params: &Object) -> Outcome {
    let track = params::int(params, &["track", "strip", "index"])
        .filter(|t| *t >= 0)
        .ok_or_else(|| {
            fail(
                "invalid_params",
                format!("{command} requires `track` (mixer strip index, Int >= 0)"),
            )
        })?;
    let path = text::segments(&params::text(params, &["path", "name"]));
    let listing = command == "strip_menu";
    if !listing {
        check_setting(&path, track, params)?;
    }
    let app = &reach_logic(command, Blocked::Never, 1.5)?;
    let strips = strips::mixer_strips(app);
    if strips.is_empty() {
        return Err(fail(
            "mixer_not_visible",
            "the Mixer is not visible: call panel {name: 'Mixer', on: true} first",
        ));
    }
    let strip = strips.get(track as usize).ok_or_else(|| {
        fail(
            "track_out_of_range",
            format!("{} visible strips", strips.len()),
        )
    })?;
    let button = descendant(strip, 6, |e| {
        let [role, description, help] = e.texts(["AXRole", "AXDescription", "AXHelp"]);
        role == "AXButton" && (description == "setting" || help.starts_with("Setting button"))
    })
    .ok_or_else(|| {
        fail(
            "setting_button_missing",
            format!("no Setting button found on strip {track}"),
        )
    })?;
    let title = Some(button.title())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| button.value());
    let mut out = object(json!({
        "tool": "logic", "track": track, "strip_name": strips::strip_name(strip), "setting_before": title,
    }));
    let root = open_setting_menu(app, &button)?;
    if listing {
        let entries = walk(&root, &path).map(|menu| entries(&menu));
        root.perform("AXCancel");
        out.insert("path".into(), path.join(" > ").into());
        out.insert("entries".into(), entries?.into());
        return Ok(ok(out));
    }
    let leaf = &path[path.len() - 1];
    let item = setting_item(&root, &path).inspect_err(|_| {
        root.perform("AXCancel");
    })?;
    let inserts = |strip: &Element| -> Vec<String> {
        strips::insert_slots(strip)
            .into_iter()
            .filter_map(|s| s.name)
            .collect()
    };
    let before = inserts(strip);
    item.press();
    // Logic rebuilds the strip and names the track after the setting: read afresh, by index.
    let (mut name_after, mut after) = (None::<String>, before.clone());
    let is_renamed = |name: &Option<String>| name.as_ref().is_some_and(|n| same(n, leaf));
    wait_for(20, 250, || {
        let strips = strips::mixer_strips(app);
        let fresh = strips.get(track as usize)?;
        name_after = strips::strip_name(fresh);
        after = inserts(fresh);
        (is_renamed(&name_after) || after != before).then_some(())
    });
    let (renamed, changed) = (is_renamed(&name_after), after != before);
    let source = match (renamed, changed) {
        (true, _) => "strip_renamed_to_setting",
        (_, true) => "insert_chain_changed",
        _ => "no_change_observed",
    };
    out.insert("requested".into(), path.join(" > ").into());
    out.insert("inserts_before".into(), before.into());
    out.insert("inserts_after".into(), after.into());
    out.insert("strip_name_after".into(), name_after.into());
    out.insert("verify_source".into(), source.into());
    Ok(if renamed || changed {
        ok(out)
    } else {
        unverified(out)
    })
}

fn check_setting(path: &[String], track: i64, params: &Object) -> Outcome<()> {
    if path.len() < 2 {
        return Err(fail(
            "invalid_params",
            "strip_setting needs `path` 'Category > Setting' (see strip_menu)",
        ));
    }
    if let Some(bad) = path.iter().find(|s| is_setting_menu_command(s)) {
        return Err(fail(
            "forbidden_menu_command",
            format!("'{bad}' is a Setting-menu command, not a channel strip setting: refused"),
        ));
    }
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", format!("strip_setting replaces the plug-ins of strip {track}: call again with confirmed: true")));
    }
    Ok(())
}

/// Another app can come in front and close the menu: one new try.
fn open_setting_menu(app: &Element, button: &Element) -> Outcome<Element> {
    for busy in [
        "the user is typing or clicking: Logic was not brought to the front, the Setting menu was not opened",
        "the user is typing or clicking: the Setting menu was not opened again",
    ] {
        if presence::user_is_busy() {
            return Err(fail("user_busy", busy));
        }
        app::focus(app);
        button.press();
        if let Some(root) = visible_menu(button, app) {
            return Ok(root);
        }
    }
    Err(fail(
        "menu_not_opened",
        "the Setting menu did not open (Logic was refocused once)",
    ))
}

fn walk(root: &Element, segments: &[String]) -> Outcome<Element> {
    let mut menu = root.clone();
    for segment in segments {
        let Some(item) = menu_item(&menu, segment) else {
            let offered = item_titles(&menu).join(", ");
            return Err(fail(
                "segment_not_found",
                format!("'{segment}' is not in this menu level. Offered: {offered}"),
            ));
        };
        menu = open_submenu(&item).ok_or_else(|| {
            fail(
                "submenu_not_opened",
                format!("the submenu '{segment}' did not open"),
            )
        })?;
    }
    Ok(menu)
}

fn setting_item(root: &Element, path: &[String]) -> Outcome<Element> {
    let (leaf, folders) = path.split_last().expect("checked: category and setting");
    let menu = walk(root, folders)?;
    menu_item(&menu, leaf).ok_or_else(|| {
        let offered = item_titles(&menu).join(", ");
        fail(
            "setting_not_found",
            format!("'{leaf}' is not in this menu level. Offered: {offered}"),
        )
    })
}

fn entries(menu: &Element) -> Vec<Value> {
    menu
        .children_with_role("AXMenuItem")
        .iter()
        .filter_map(|item| {
            let [title, mark, enabled] =
                item.texts(["AXTitle", "AXMenuItemMarkChar", "AXEnabled"]);
            (!title.is_empty()).then(|| {
                json!({"title": title, "enabled": enabled != "0", "submenu_hint": has_submenu(item) || !mark.is_empty()})
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::plugins::preset::is_preset_menu_command;

    #[test]
    fn preset_menu_commands_are_never_presets() {
        for title in [
            "Delete",
            "Save As…",
            "save as default",
            "Load...",
            "Save A Copy As…",
            "Delete Preset",
        ] {
            assert!(is_preset_menu_command(title), "{title}");
        }
        for title in ["Punchy Bass", "Project 13 Old Bass", "Saved Bass"] {
            assert!(!is_preset_menu_command(title), "{title}");
        }
        assert!(is_setting_menu_command("reset channel strip"));
        assert!(is_setting_menu_command("Save as Performance..."));
        assert!(!is_setting_menu_command("Bright Vocal"));
    }
}
