use crate::commands::files::import_midi::ESCAPE;
use crate::logic::menu_risk::MenuOrigin;
use crate::logic::menus::OpenMenuOutcome;
use crate::logic::{app, menus, regions};
use crate::macos::ax::Element;
use crate::macos::search::descendants;
use crate::macos::system::pause;
use crate::macos::{input, presence};
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, Object, Outcome};
use serde_json::json;

/// Items of a region's context menu that may be pressed: nothing destructive. Sorted.
const REGION_MENU_ALLOWED: [&str; 3] = [
    "Mute Regions/Cells",
    "Stem Splitter…",
    "Unmute Regions/Cells",
];

pub fn region_items(main: &Element, name: &str) -> Vec<Element> {
    let mut hits: Vec<(f64, Element)> = descendants(main, 14, |e| {
        let [role, description, help] = e.texts(["AXRole", "AXDescription", "AXHelp"]);
        role == "AXLayoutItem" && description == name && help.to_lowercase().contains("region")
    })
    .into_iter()
    .map(|e| (e.position().1, e))
    .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    hits.into_iter().map(|(_, e)| e).collect()
}

/// Opens the region's context menu and presses `item`, its title checked. A menu without the item is closed again, so that
/// it does not capture what the user types.
pub fn press_region_menu_item(region: &Element, item: &str) -> bool {
    // Logic 13 moved "Stem Splitter…" into the "Processing" submenu, which the scan below does not see.
    if item == "Stem Splitter…" && app::is_version_13_or_later() {
        if let Some(app) = app::app() {
            if !presence::keyboard_is_quiet() {
                return false;
            }
            region.perform("AXShowMenu");
            let Some(root) = menus::opened_menu(region, &app) else {
                return false;
            };
            let path = ["Processing".to_string(), item.to_string()];
            return matches!(
                menus::walk_open_menu(&root, &app, &path, MenuOrigin::Context, true, false),
                OpenMenuOutcome::Pressed(..)
            );
        }
    }
    if !presence::keyboard_is_quiet() {
        return false;
    }
    // It answers with an error, but the menu opens.
    region.perform("AXShowMenu");
    let (x, _) = region.position();
    // A context menu opened by AXShowMenu is in no window's tree: it is looked for on the screen.
    let screen = Element::system_wide();
    screen.set_timeout(0.25);
    let mut saw_menu = false;
    for _ in 0..3 {
        for dx in [60.0, 120.0] {
            for y in (20..=1400).rev().step_by(8) {
                let Some(found) = screen.element_at(x + dx, f64::from(y)) else {
                    continue;
                };
                if found.role() != "AXMenuItem" {
                    continue;
                }
                saw_menu = true;
                if found.title() == item {
                    found.press();
                    return true;
                }
            }
        }
        pause(200);
    }
    if saw_menu {
        if let Some(pid) = app::app().and_then(|app| app.pid()) {
            input::post_key(pid, ESCAPE, None);
        }
    }
    false
}

fn is_muted(region: &Element) -> bool {
    region.description().contains(", muted")
}

pub fn region_menu_command(main: &Element, params: &Object) -> Outcome {
    let name = params::text(params, &["region", "name"]);
    let item = params::text(params, &["item"]);
    if name.is_empty() || !REGION_MENU_ALLOWED.contains(&item.as_str()) {
        return Err(fail(
            "invalid_params",
            format!(
                "region_menu requires region (exact region name as shown) and item, one of: {}",
                REGION_MENU_ALLOWED.join(", ")
            ),
        ));
    }
    let matches = region_items(main, &name);
    let index = params::int(params, &["index"]).unwrap_or(0);
    if matches.is_empty() {
        return Err(fail(
            "region_not_found",
            format!("no region named '{name}' in the visible arrangement"),
        ));
    }
    if matches.len() > 1 && !params.contains_key("index") {
        return Err(fail(
            "region_ambiguous",
            format!(
                "{} regions are named '{name}': add index (0 = highest on screen)",
                matches.len()
            ),
        ));
    }
    let region = usize::try_from(index)
        .ok()
        .and_then(|i| matches.get(i))
        .ok_or_else(|| {
            fail(
                "invalid_params",
                format!("index out of range (0..{})", matches.len() - 1),
            )
        })?;
    let key = regions::region_key(region);
    let muted_before = is_muted(region);
    if !press_region_menu_item(region, &item) {
        return Err(fail(
            "menu_item_not_found",
            format!("'{item}' was not found in the region's context menu (the menu was closed)"),
        ));
    }
    pause(500);
    let muted_now = region_items(main, &format!("{name}, muted")).len();
    let names = region_items(main, &name).len() + muted_now;
    // The state of THE region, found again by its identity: counting muted regions of that name passed when another was muted.
    let target_muted = regions::all_regions(main)
        .iter()
        .find(|r| regions::region_key(r) == key)
        .map(is_muted);
    let mut o = object(json!({
        "tool": "logic", "command": "region_menu", "region": name, "item": item,
        "muted_now": muted_now, "regions_with_that_name": names, "target_muted": target_muted, "muted_before": muted_before,
    }));
    // "Mute Regions/Cells" TOGGLES in Logic 12.3.1: a muted region's menu has no Unmute item.
    let verified = if item.starts_with("Mute") {
        target_muted == Some(!muted_before)
    } else if item.starts_with("Unmute") {
        target_muted == Some(false)
    } else {
        o.insert(
            "note".into(),
            "the item was pressed: read the sheet with dialog {}".into(),
        );
        false
    };
    o.insert("verified".into(), verified.into());
    Ok(ok(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_harmless_region_menu_items() {
        assert!(REGION_MENU_ALLOWED.is_sorted());
        assert!(!REGION_MENU_ALLOWED.contains(&"Delete"));
    }
}
