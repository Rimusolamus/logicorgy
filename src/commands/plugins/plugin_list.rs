//! The plug-ins this Mac offers, read live from the plug-in menu.

use crate::logic::menus::{is_on_screen, item_titles, menu_item, open_submenu};
use crate::logic::{menus, strips};
use crate::macos::ax::Element;
use crate::macos::system::{pause, wait_for};
use crate::macos::{presence, search};
use crate::shared::reply::{fail, object, ok, Object, Outcome};
use crate::shared::{params, text};
use serde_json::{json, Value};
use std::time::Instant;

fn is_open_menu(e: &Element) -> bool {
    e.role() == "AXMenu" && is_on_screen(e)
}

/// The plug-in menu is the one that offers "Dynamics" or "No Plug-in": a submenu can open by itself under the mouse.
fn open_insert_menu(app: &Element, opener: &Element) -> Option<Element> {
    opener.press();
    wait_for(20, 100, || {
        std::iter::successors(Some(opener.clone()), Element::parent)
            .take(8)
            .map(|e| (e, 2))
            .chain([(app.clone(), 3)])
            .flat_map(|(e, depth)| search::descendants(&e, depth, is_open_menu))
            .find(|menu| {
                item_titles(menu)
                    .iter()
                    .any(|t| t == "Dynamics" || t == "No Plug-in")
            })
    })
}

pub fn plugin_list_command(app: &Element, params: &Object) -> Outcome {
    let path = text::segments(&params::text(params, &["path"]));
    let deep = params::boolean(params, &["deep"]) == Some(true);
    let strips = strips::mixer_strips(app);
    if strips.is_empty() {
        return Err(fail(
            "mixer_not_visible",
            "the Mixer is not visible: call panel {name: 'Mixer', on: true} first",
        ));
    }
    // Any EMPTY effect slot will do: the menu is the same everywhere, and nothing is chosen in it.
    let empty_slot = |strip: &Element| {
        strips::insert_slots(strip)
            .into_iter()
            .find(|s| s.name.is_none())
            .map(|s| s.element)
    };
    let track = params::int(params, &["track"])
        .and_then(|t| usize::try_from(t).ok())
        .and_then(|t| strips.get(t));
    let opener = match track {
        Some(strip) => empty_slot(strip),
        None => strips.iter().find_map(empty_slot),
    }
    .ok_or_else(|| {
        fail(
            "slot_not_found",
            "no empty audio effect slot was found to read the plug-in menu from",
        )
    })?;
    let Some(root) = open_insert_menu(app, &opener) else {
        // A menu that opens late would capture the user's keys: looked for once more, and closed.
        pause(600);
        for late in search::descendants(app, 3, is_open_menu) {
            menus::cancel_menu(Some(&late), app);
        }
        return Err(fail("menu_not_opened", "the plug-in menu did not open"));
    };
    let result = read_plugin_menu(&root, &path, deep);
    menus::cancel_menu(Some(&root), app);
    result
}

fn read_plugin_menu(root: &Element, path: &[String], deep: bool) -> Outcome {
    const FORMATS: [&str; 6] = [
        "Stereo",
        "Mono",
        "Dual Mono",
        "Mono->Stereo",
        "Mono→Stereo",
        "Multi Mono",
    ];
    let started = Instant::now();
    let mut current = root.clone();
    for segment in path {
        let item = menu_item(&current, segment).ok_or_else(|| {
            let mut offered = item_titles(&current);
            offered.truncate(60);
            fail(
                "path_not_found",
                format!(
                    "'{segment}' is not in this menu level. Offered: {}",
                    offered.join(", ")
                ),
            )
        })?;
        current = open_submenu(&item).ok_or_else(|| fail("not_a_category", format!("'{segment}' has no submenu: it is a plug-in (or a channel format), not a category")))?;
    }
    let mut entries: Vec<Value> = Vec::new();
    let mut read = 0;
    for item in current.children_with_role("AXMenuItem") {
        let title = item.title();
        if title.is_empty() || title == "No Plug-in" {
            continue;
        }
        if presence::key_pressed_since(started) {
            return Err(fail("user_busy", "a key was pressed while the plug-in menu was open: the menu was closed and the reading stopped"));
        }
        let has_submenu = menus::has_submenu(&item);
        let below = (has_submenu && deep && read < 40)
            .then(|| open_submenu(&item))
            .flatten()
            .map(|sub| item_titles(&sub));
        entries.push(match below {
            Some(below) => {
                read += 1;
                if below.iter().all(|t| FORMATS.contains(&t.as_str())) {
                    json!({"title": title, "kind": "plug-in", "formats": below})
                } else {
                    json!({"title": title, "kind": "category", "contains": below})
                }
            }
            None => {
                let kind = if has_submenu {
                    "category or plug-in"
                } else {
                    "plug-in"
                };
                json!({"title": title, "kind": kind})
            }
        });
    }
    let note = if path.is_empty() {
        "the root of the plug-in menu, read live on this Mac: Apple's categories, then 'Audio Units' (third-party, by maker). Give path: 'Dynamics' or 'Audio Units > <maker>' to go down; deep: true also reads one level below each entry. Use a full path with insert"
    } else {
        "read live. An entry whose only children are channel formats (Stereo, Mono…) is a plug-in: its path works with insert"
    };
    Ok(ok(object(json!({
        "tool": "logic", "command": "plugin_list", "path": path.join(" > "), "count": entries.len(), "entries": entries, "note": note,
    }))))
}
