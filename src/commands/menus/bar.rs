use crate::logic::dialogs::{sheets, ui_changes};
use crate::logic::menu_risk::{
    is_destructive, joined_path, menu_risk, never_pressed, MenuOrigin, MenuRisk, DESTRUCTIVE_NOTE,
};
use crate::logic::menus::{
    cancel_menu, find_titled, is_checked, item_info, menu_items, menu_path_titles,
    open_submenu_retry, refuse_if_typing, submenu_of, titles_of,
};
use crate::logic::windows::window_titles;
use crate::logic::{app, menus};
use crate::macos::ax::Element;
use crate::macos::presence::user_busy;
use crate::macos::search::is_disabled;
use crate::macos::system;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, Object, Outcome, TOOL};
use crate::shared::text::segments;
use serde_json::json;

pub const NOT_VERIFIED_NOTE: &str = "the item was pressed; what appeared is described here, but its effect on the project is not verified: read it with the matching command";

pub fn menu_bar_command(app: &Element, command: &str, params: &Object) -> Outcome {
    let path = segments(&params::text(params, &["path"]));
    let confirmed = params::confirmed(params);
    let listing = command == "menu_list";
    let bar = app
        .element("AXMenuBar")
        .ok_or_else(|| fail("menu_bar_not_found", "Logic's menu bar is not reachable"))?;
    let tops = menu_items(&bar);
    if path.is_empty() {
        if !listing {
            return Err(fail("invalid_params", "menu requires path: 'File > Bounce > Regions in Place…' (exact titles, see menu_list)"));
        }
        let entries: Vec<Object> = tops
            .iter()
            .filter_map(item_info)
            .filter(|o| o["title"] != "Apple")
            .collect();
        return Ok(ok(object(
            json!({"tool": TOOL, "command": command, "path": "", "entries": entries}),
        )));
    }
    let Some(top) = find_titled(&tops, &path[0]) else {
        let menus: Vec<String> = titles_of(&tops)
            .into_iter()
            .filter(|t| t != "Apple")
            .collect();
        return Err(fail(
            "menu_not_found",
            format!("no menu titled '{}'. Menus: {}", path[0], menus.join(", ")),
        ));
    };
    if !listing {
        refuse_by_risk(&path, confirmed)?;
    }
    // Logic comes to the front only after the risk check, and never while the user types or clicks.
    if params::boolean(params, &["activate"]) == Some(true) {
        if user_busy(45.0) {
            return Err(fail("user_busy", "the user is typing or clicking: Logic is not brought to the front now. Try again in a moment."));
        }
        app::focus(app);
        pause(400);
    }
    let found = find_item(app, &top, &path, listing)?;
    if listing {
        return list_submenu(app, &found, &joined_path(&path));
    }
    let checked = refuse_unless_command(&found.item, &path, confirmed);
    if let Err(refusal) = checked {
        found.close(app);
        return Err(refusal);
    }
    press_item(app, &bar, &path, &found)
}

fn refuse_by_risk(path: &[String], confirmed: bool) -> Outcome<()> {
    match menu_risk(path, MenuOrigin::Bar) {
        MenuRisk::Forbidden(why) => Err(fail("forbidden_item", never_pressed(path, &why))),
        MenuRisk::Confirm if !confirmed => Err(fail(
            "confirmation_required",
            format!(
                "'{}' changes the project or opens a dialog: call again with confirmed: true{}",
                joined_path(path),
                if is_destructive(path) {
                    DESTRUCTIVE_NOTE
                } else {
                    ""
                }
            ),
        )),
        _ => Ok(()),
    }
}

struct Walk {
    item: Element,
    /// The place of the first title not found, and the titles that were there.
    missing: Option<(usize, Vec<String>)>,
}

/// A closed menu can be read and its items pressed: the keyboard is never captured.
fn walk_closed(top: &Element, path: &[String]) -> Walk {
    let mut item = top.clone();
    for (i, segment) in path.iter().enumerate().skip(1) {
        let items = submenu_of(&item)
            .map(|m| menu_items(&m))
            .unwrap_or_default();
        let Some(next) = find_titled(&items, segment) else {
            let missing = Some((i, titles_of(&items)));
            return Walk { item, missing };
        };
        item = next;
    }
    Walk {
        item,
        missing: None,
    }
}

fn walk_open(root: &Element, top: &Element, path: &[String], listing: bool) -> Walk {
    let mut menu = root.clone();
    let mut item = top.clone();
    for (i, segment) in path.iter().enumerate().skip(1) {
        let items = menu_items(&menu);
        let Some(next) = find_titled(&items, segment) else {
            let missing = Some((i, titles_of(&items)));
            return Walk { item, missing };
        };
        item = next;
        let is_last = i == path.len() - 1;
        if is_last && !listing {
            break;
        }
        match open_submenu_retry(&item) {
            Some(sub) => menu = sub,
            None if is_last => {}
            None => {
                let missing = Some((i + 1, Vec::new()));
                return Walk { item, missing };
            }
        }
    }
    Walk {
        item,
        missing: None,
    }
}

struct Found {
    item: Element,
    /// The menu we had to open to find it.
    opened: Option<Element>,
}

impl Found {
    fn close(&self, app: &Element) {
        cancel_menu(self.opened.as_ref(), app);
    }
}

fn find_item(app: &Element, top: &Element, path: &[String], listing: bool) -> Outcome<Found> {
    let mut walk = walk_closed(top, path);
    let mut opened = None;
    let is_empty = |item: &Element| submenu_of(item).is_none_or(|m| menu_items(&m).is_empty());
    if walk.missing.is_some() || listing && is_empty(&walk.item) {
        // Some submenus are only filled when opened (Key Commands, Revert to, Project Alternatives…).
        refuse_if_typing()?;
        top.press();
        pause(450);
        let Some(root) = submenu_of(top).filter(menus::is_on_screen) else {
            cancel_menu(submenu_of(top).as_ref(), app);
            return Err(fail(
                "menu_open_failed",
                format!("the '{}' menu did not open", path[0]),
            ));
        };
        walk = walk_open(&root, top, path, listing);
        opened = Some(root);
    }
    let found = Found {
        item: walk.item,
        opened,
    };
    let Some((at, mut available)) = walk.missing else {
        return Ok(found);
    };
    found.close(app);
    available.truncate(60);
    let front = system::front_pid()
        .and_then(system::running_app)
        .and_then(|a| a.localizedName())
        .map_or("?".into(), |n| n.to_string());
    let advice = if front.contains("Logic") {
        String::new()
    } else {
        format!(". Logic is not frontmost ({front}): some menus (Edit…) are only complete with activate: true")
    };
    Err(fail(
        "menu_item_not_found",
        format!(
            "'{}' not found under '{}'. Available: {}{advice}",
            path[at.min(path.len() - 1)],
            joined_path(&path[..at]),
            available.join(" | "),
        ),
    ))
}

fn list_submenu(app: &Element, found: &Found, shown_path: &str) -> Outcome {
    let entries: Option<Vec<Object>> = submenu_of(&found.item)
        .map(|listed| menu_items(&listed).iter().filter_map(item_info).collect());
    found.close(app);
    let entries = entries.ok_or_else(|| {
        fail(
            "not_a_submenu",
            format!("'{shown_path}' is a command, not a menu: nothing to list"),
        )
    })?;
    let count = entries.len();
    Ok(ok(object(
        json!({"tool": TOOL, "command": "menu_list", "path": shown_path, "entries": entries, "count": count}),
    )))
}

fn refuse_unless_command(item: &Element, path: &[String], confirmed: bool) -> Outcome<()> {
    let shown_path = joined_path(path);
    if submenu_of(item).is_some() {
        return Err(fail(
            "is_submenu",
            format!("'{shown_path}' is a submenu, not a command: list it with menu_list"),
        ));
    }
    if is_disabled(item) {
        return Err(fail("item_disabled", format!("'{shown_path}' is greyed out (nothing selected, wrong focus, or Logic not frontmost: try activate: true)")));
    }
    // The decision is taken again on the REAL titles of the item and its parent menus.
    let actual = menu_path_titles(item);
    refuse_by_risk(if actual.is_empty() { path } else { &actual }, confirmed)
}

fn press_item(app: &Element, bar: &Element, path: &[String], found: &Found) -> Outcome {
    let (before, sheets_before) = (window_titles(app), sheets(app).len());
    let mark_before = is_checked(&found.item);
    let code = found.item.perform("AXPress");
    pause(700);
    if found.opened.is_some() {
        cancel_menu(None, app);
    }
    // AXPress sometimes returns an error though the item acted: the code is reported, not interpreted.
    let mut o = object(
        json!({"tool": TOOL, "command": "menu", "pressed": joined_path(path), "ax_code": code}),
    );
    o.extend(ui_changes(app, &before, sheets_before));
    let again = find_titled(&menu_items(bar), &path[0])
        .map(|top| walk_closed(&top, path))
        .filter(|walk| walk.missing.is_none());
    // Only a check mark that flipped proves the effect of an unknown item.
    let mut flipped = false;
    if let Some(walk) = again {
        let mark_after = is_checked(&walk.item);
        flipped = mark_before != mark_after;
        if flipped || mark_after {
            o.insert("checked_before".into(), mark_before.into());
            o.insert("checked_after".into(), mark_after.into());
        }
    }
    if is_destructive(path) {
        o.insert("risk".into(), "destructive".into());
    }
    o.insert("verified".into(), flipped.into());
    if !flipped {
        o.insert("note".into(), NOT_VERIFIED_NOTE.into());
    }
    Ok(ok(o))
}
