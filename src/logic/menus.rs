//! Reading and walking Logic's menus: a reading presses nothing and closes what it opened, and a forbidden item is
//! never pressed.

use crate::logic::menu_risk::{
    is_destructive, joined_path, menu_risk, never_pressed, MenuOrigin, MenuRisk, DESTRUCTIVE_NOTE,
};
use crate::macos::ax::Element;
use crate::macos::input;
use crate::macos::presence::keyboard_busy;
use crate::macos::search::is_disabled;
use crate::macos::system::{pause, wait_for};
use crate::shared::reply::{fail, object, Object, Outcome};
use crate::shared::text::{canon, same};
use serde_json::json;
use std::borrow::Borrow;
use std::time::Instant;

pub fn titled(items: &[(String, Element)], title: &str) -> Option<usize> {
    items
        .iter()
        .position(|(t, _)| t == title)
        .or_else(|| items.iter().position(|(t, _)| same(t, title)))
}

/// A header or strip menu hangs inside the window, near its button, not at the app's root: the button's parents are
/// searched first, then the root.
pub fn visible_menu(button: &Element, app: &Element) -> Option<Element> {
    wait_for(15, 100, || {
        let mut node = Some(button.clone());
        for _ in 0..7 {
            let Some(current) = node else { break };
            if let Some(menu) = shown_menu(&current) {
                return Some(menu);
            }
            node = current.parent();
        }
        shown_menu(app)
    })
}

fn shown_menu(e: &Element) -> Option<Element> {
    e.children()
        .into_iter()
        .find(|c| c.role() == "AXMenu" && is_on_screen(c))
}

pub fn is_on_screen(e: &Element) -> bool {
    let (width, height) = e.size();
    width > 1.0 && height > 1.0
}

pub fn has_submenu(item: &Element) -> bool {
    item.child_with_role("AXMenu").is_some()
}

pub fn menu_item(menu: &Element, title: &str) -> Option<Element> {
    let mut items: Vec<(String, Element)> = menu
        .children()
        .into_iter()
        .filter_map(|e| {
            let [role, title] = e.texts(["AXRole", "AXTitle"]);
            (role == "AXMenuItem").then_some((title, e))
        })
        .collect();
    titled(&items, title).map(|i| items.swap_remove(i).1)
}

pub fn item_titles(menu: &Element) -> Vec<String> {
    menu.children()
        .iter()
        .map(|e| e.texts(["AXRole", "AXTitle"]))
        .filter(|[role, title]| role == "AXMenuItem" && !title.is_empty())
        .map(|[_, title]| title)
        .collect()
}

/// Only an item that CARRIES a submenu is pressed on the way down: a command (Delete, Reset Channel Strip…) has none.
pub fn open_submenu(item: &Element) -> Option<Element> {
    if let Some(menu) = shown_menu(item) {
        return Some(menu);
    }
    if !has_submenu(item) {
        return None;
    }
    item.press();
    wait_for(12, 100, || shown_menu(item))
}

const ESCAPE: u16 = 53;

pub fn is_checked(item: &Element) -> bool {
    !item.text("AXMenuItemMarkChar").is_empty()
}

pub fn find_titled(items: &[Element], title: &str) -> Option<Element> {
    let titles: Vec<String> = items.iter().map(Element::title).collect();
    let wanted = canon(title);
    titles
        .iter()
        .position(|t| t == title)
        .or_else(|| titles.iter().position(|t| canon(t) == wanted))
        .map(|i| items[i].clone())
}

pub fn menu_path_titles(item: &Element) -> Vec<String> {
    let mut titles = Vec::new();
    let mut current = Some(item.clone());
    for _ in 0..12 {
        let Some(e) = current else { break };
        let [role, title] = e.texts(["AXRole", "AXTitle"]);
        match role.as_str() {
            "AXMenuItem" | "AXMenuBarItem" => titles.insert(0, title),
            "AXMenuBar" | "AXApplication" => break,
            _ => {}
        }
        current = e.parent();
    }
    titles
}

pub fn submenu_of(item: &Element) -> Option<Element> {
    item.child_with_role("AXMenu")
}

pub fn menu_items(menu: &Element) -> Vec<Element> {
    menu.children()
        .into_iter()
        .filter(|e| ["AXMenuItem", "AXMenuBarItem"].contains(&e.role().as_str()))
        .collect()
}

pub fn titles_of(items: &[Element]) -> Vec<String> {
    items
        .iter()
        .map(Element::title)
        .filter(|t| !t.is_empty())
        .collect()
}

/// From the character and the modifier bits Accessibility gives (bit 8 = without Command).
fn shortcut(character: &str, modifiers: i64) -> String {
    let mut scalars = character.chars();
    let key = match (scalars.next(), scalars.next()) {
        (Some(c), None) => match c as u32 {
            13 => "Return",
            3 => "Enter",
            8 | 127 => "Delete",
            9 => "Tab",
            27 => "Esc",
            32 => "Space",
            0xF700 => "Up",
            0xF701 => "Down",
            0xF702 => "Left",
            0xF703 => "Right",
            0xF728 => "Fwd-Delete",
            0xF729 => "Home",
            0xF72B => "End",
            0xF72C => "PageUp",
            0xF72D => "PageDown",
            0xF704 => "F1",
            0xF705 => "F2",
            0xF706 => "F3",
            0xF707 => "F4",
            0xF708 => "F5",
            0xF709 => "F6",
            0xF70A => "F7",
            0xF70B => "F8",
            0xF70C => "F9",
            0xF70D => "F10",
            0xF70E => "F11",
            0xF70F => "F12",
            0..=31 | 0xF700..=0xF8FF => "",
            _ => character,
        },
        _ => character,
    };
    if key.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = [(4, "Control"), (2, "Option"), (1, "Shift")]
        .iter()
        .filter(|(bit, _)| modifiers & bit != 0)
        .map(|(_, name)| name.to_string())
        .collect();
    if modifiers & 8 == 0 {
        parts.push("Command".into());
    }
    parts.push(if key.chars().count() == 1 {
        key.to_uppercase()
    } else {
        key.into()
    });
    parts.join("-")
}

pub fn item_info(e: &Element) -> Option<Object> {
    let [title, character, modifiers, enabled, mark] = e.texts([
        "AXTitle",
        "AXMenuItemCmdChar",
        "AXMenuItemCmdModifiers",
        "AXEnabled",
        "AXMenuItemMarkChar",
    ]);
    if title.is_empty() {
        return None;
    }
    let mut o = object(json!({"title": title}));
    let keys = shortcut(&character, modifiers.parse().unwrap_or(0));
    if !keys.is_empty() {
        o.insert("shortcut".into(), keys.into());
    }
    if enabled == "0" {
        o.insert("enabled".into(), false.into());
    }
    if !mark.is_empty() {
        o.insert("checked".into(), true.into());
    }
    if submenu_of(e).is_some() {
        o.insert("submenu".into(), true.into());
    }
    Some(o)
}

pub const BUSY_HINT: &str = "the user is typing: no Logic menu is opened while the keyboard is in use. Try again in a moment.";

pub fn refuse_if_typing() -> Outcome<()> {
    if keyboard_busy(45.0) {
        return Err(fail("user_busy", BUSY_HINT));
    }
    Ok(())
}

pub fn cancel_menu(root: Option<&Element>, app: &Element) {
    if let Some(root) = root {
        root.perform("AXCancel");
    }
    pause(200);
    // Local and plug-in menus hang in their window, the others under the app. Escape goes to Logic's process alone, and only
    // while a menu is still shown.
    let shown = root.is_some_and(is_on_screen)
        || app
            .children()
            .iter()
            .any(|e| e.role() == "AXMenu" && is_on_screen(e));
    if shown {
        if let Some(pid) = app.pid() {
            input::post_key(pid, ESCAPE, None);
        }
    }
}

/// Tried twice: a submenu that just opened can close when the user moves the mouse.
pub fn open_submenu_retry(item: &Element) -> Option<Element> {
    open_submenu(item).or_else(|| {
        pause(350);
        open_submenu(item)
    })
}

#[derive(Debug, Clone)]
pub enum OpenMenuOutcome {
    Listed(Vec<Object>),
    Pressed(Vec<String>),
    Failure(String, String),
}

/// Lists the menu (or the submenu `path` ends on), or presses the command `path` ends on: only when `list_only` is
/// false and the risk, judged on the REAL titles walked through, allows it. The menu is closed on every way out that
/// presses nothing.
pub fn walk_open_menu(
    root: &Element,
    app: &Element,
    path: &[impl AsRef<str>],
    origin: impl Borrow<MenuOrigin>,
    confirmed: bool,
    list_only: bool,
) -> OpenMenuOutcome {
    let give_up = |code: &str, hint: String| {
        cancel_menu(Some(root), app);
        OpenMenuOutcome::Failure(code.into(), hint)
    };
    let mut menu = root.clone();
    let mut actual: Vec<String> = Vec::new();
    for (i, segment) in path.iter().enumerate() {
        let segment = segment.as_ref();
        let items = menu_items(&menu);
        let Some(item) = find_titled(&items, segment) else {
            // Read before closing: a closed menu gives no titles.
            let mut available = titles_of(&items);
            available.truncate(70);
            let under = if i > 0 {
                format!(" under '{}'", joined_path(&actual))
            } else {
                String::new()
            };
            return give_up(
                "menu_item_not_found",
                format!(
                    "'{segment}' not found{under}. Available: {}",
                    available.join(" | ")
                ),
            );
        };
        actual.push(item.title());
        let has_submenu = submenu_of(&item).is_some();
        if i == path.len() - 1 && !has_submenu {
            if list_only {
                return give_up(
                    "not_a_submenu",
                    format!("'{segment}' is a command, not a submenu"),
                );
            }
            match menu_risk(&actual, origin.borrow()) {
                MenuRisk::Forbidden(why) => {
                    return give_up("forbidden_item", never_pressed(&actual, &why))
                }
                MenuRisk::Confirm if !confirmed => {
                    return give_up(
                        "confirmation_required",
                        format!(
                            "'{}' acts on the project: call again with confirmed: true{}",
                            joined_path(&actual),
                            if is_destructive(&actual) {
                                DESTRUCTIVE_NOTE
                            } else {
                                ""
                            }
                        ),
                    );
                }
                _ => {}
            }
            if is_disabled(&item) {
                return give_up("item_disabled", format!("'{segment}' is greyed out"));
            }
            let code = item.perform("AXPress");
            pause(250);
            if code != 0 && is_on_screen(root) {
                return give_up("press_failed", format!("'{segment}' did not respond to the press (AX code {code}): menu closed, nothing done"));
            }
            return OpenMenuOutcome::Pressed(actual);
        }
        match has_submenu.then(|| open_submenu_retry(&item)).flatten() {
            Some(sub) => menu = sub,
            None => {
                return give_up(
                    "menu_walk_failed",
                    format!("the submenu '{segment}' did not open"),
                )
            }
        }
    }
    let entries = menu_items(&menu).iter().filter_map(item_info).collect();
    cancel_menu(Some(root), app);
    OpenMenuOutcome::Listed(entries)
}

/// A menu opened by a right click (AXShowMenu) is not always attached to its element: looked for among the parents, under the
/// app, then by scanning the screen around the element.
pub fn opened_menu(element: &Element, app: &Element) -> Option<Element> {
    fn top_menu(from: &Element) -> Option<Element> {
        let (mut current, mut top) = (Some(from.clone()), None);
        for _ in 0..12 {
            let Some(e) = current else { break };
            match e.role().as_str() {
                "AXMenu" => top = Some(e.clone()),
                "AXMenuItem" => {}
                _ => break,
            }
            current = e.parent();
        }
        top
    }
    let screen = Element::system_wide();
    // A frozen app under the point would otherwise hold each of the thousands of tests for a second or more.
    screen.set_timeout(0.1);
    let started = Instant::now();
    let logic_pid = app.pid();
    let ((x, y), (width, height)) = (element.position(), element.size());
    let (cx, cy) = (x + (width / 2.0).min(60.0), y + height / 2.0);
    for attempt in 0..4 {
        pause(if attempt == 0 { 350 } else { 200 });
        let mut node = Some(element.clone());
        for _ in 0..7 {
            let Some(current) = node else { break };
            if let Some(menu) = shown_menu(&current) {
                return Some(menu);
            }
            node = current.parent();
        }
        if let Some(menu) = shown_menu(app) {
            return Some(menu);
        }
        for dx in (-40..=480).step_by(40) {
            for dy in (-700..=700).step_by(9) {
                if started.elapsed().as_secs_f64() > 6.0 {
                    return None;
                }
                let Some(e) = screen.element_at(cx + f64::from(dx), cy + f64::from(dy)) else {
                    continue;
                };
                if ["AXMenuItem", "AXMenu"].contains(&e.role().as_str()) && e.pid() == logic_pid {
                    if let Some(top) = top_menu(&e) {
                        return Some(top);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_written_out() {
        assert_eq!(shortcut("s", 0), "Command-S");
        assert_eq!(shortcut("r", 4 | 8), "Control-R");
        assert_eq!(shortcut("\u{F700}", 2 | 1), "Option-Shift-Command-Up");
        assert_eq!(shortcut("\u{F8FF}", 0), "");
        assert_eq!(shortcut("", 0), "");
    }
}
