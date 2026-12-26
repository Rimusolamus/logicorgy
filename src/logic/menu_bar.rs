use crate::logic::{app, front, menus};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::search::is_enabled;
use crate::macos::system::pause;

/// What `press_bar_item_fresh` answers for an item greyed out with its menu open: its true state, not a stale one.
pub const REALLY_DISABLED: &str = "disabled";

fn bar_menu(app: &Element, title: &str) -> Option<Element> {
    menus::find_titled(&menus::menu_items(&app.element("AXMenuBar")?), title)
}

/// A menu-bar item by its exact path, menus closed: the keyboard is not captured.
pub fn bar_item(app: &Element, path: &[&str]) -> Option<Element> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(bar_menu(app, first)?, |node, title| {
        menus::find_titled(&menus::menu_items(&menus::submenu_of(&node)?), title)
    })
}

/// `None` = pressed; otherwise the reason of the failure.
pub fn press_bar_item(app: &Element, path: &[&str]) -> Option<String> {
    let shown = path.join(" > ");
    let Some(item) = bar_item(app, path) else {
        return Some(format!("'{shown}' was not found in Logic's menu bar"));
    };
    if !is_enabled(&item) {
        return Some(format!("'{shown}' is disabled now"));
    }
    press_or_say(&item, &shown)
}

fn press_or_say(item: &Element, shown: &str) -> Option<String> {
    (item.perform("AXPress") != 0).then(|| format!("'{shown}' could not be pressed"))
}

fn press_through_menu(
    app: &Element,
    menu_title: &Element,
    path: &[&str],
    open_ms: u64,
) -> Option<String> {
    let shown = path.join(" > ");
    menu_title.press();
    pause(open_ms);
    let root = menus::submenu_of(menu_title);
    let Some(root) = root.as_ref().filter(|m| menus::is_on_screen(m)) else {
        menus::cancel_menu(root.as_ref(), app);
        return Some(format!("the '{}' menu did not open", path[0]));
    };
    let press = || -> Result<(), String> {
        let mut menu = root.clone();
        for (i, title) in path.iter().enumerate().skip(1) {
            let next = menus::find_titled(&menus::menu_items(&menu), title)
                .ok_or_else(|| format!("'{title}' was not found in the open menu"))?;
            if i == path.len() - 1 {
                if !is_enabled(&next) {
                    return Err(REALLY_DISABLED.into());
                }
                return press_or_say(&next, &shown).map_or(Ok(()), Err);
            }
            menu = menus::open_submenu_retry(&next)
                .ok_or_else(|| format!("the '{title}' submenu did not open"))?;
        }
        Err(format!("'{shown}' is not a command"))
    };
    let failure = press().err();
    if failure.is_some() {
        menus::cancel_menu(Some(root), app);
    }
    failure
}

/// Presses a menu item with Logic already in front, without activating it again: an activation gives the keyboard back to
/// the element Logic had chosen. `None` = pressed.
pub fn press_menu_path_without_refocus(app: &Element, path: &[&str]) -> Option<String> {
    let title = path
        .first()
        .filter(|_| path.len() >= 2)
        .and_then(|t| bar_menu(app, t));
    let Some(title) = title else {
        return Some(format!(
            "'{}' was not found in Logic's menu bar",
            path.join(" > ")
        ));
    };
    press_through_menu(app, &title, path, 400)
}

/// Presses a menu item by its true state. Read with the menu closed, the whole Export submenu says it is greyed out while
/// it is active once open, and pressing such an item does nothing: the menu is then opened for real, read again, and the
/// item pressed in it. `open_for_real` skips the direct press. `None` = pressed.
pub fn press_bar_item_fresh(app: &Element, path: &[&str], open_for_real: bool) -> Option<String> {
    let shown = path.join(" > ");
    let title = path
        .first()
        .filter(|_| path.len() >= 2)
        .and_then(|t| bar_menu(app, t));
    let Some(title) = title else {
        return Some(format!("'{shown}' was not found in Logic's menu bar"));
    };
    if !open_for_real {
        if let Some(item) = bar_item(app, path).filter(is_enabled) {
            return press_or_say(&item, &shown);
        }
    }
    let pid = app.pid().unwrap_or(0);
    // Logic already in front: no waiting for calm, the user's keystrokes would land in Logic meanwhile.
    let patience = if front::logic_is_active(app, pid) {
        0.0
    } else {
        20.0
    };
    if presence::user_busy(patience) {
        return Some("the user is typing or clicking: the menu was not opened".into());
    }
    let previous = front::active_pid(app, pid);
    let press = || {
        // Activating Logic again would undo the keyboard focus just given to a track header.
        if !front::logic_is_active(app, pid) {
            if !app::focus(app) {
                return Some("Logic could not be brought to the front".into());
            }
            pause(250);
        }
        let failure = press_through_menu(app, &title, path, 450);
        if failure.is_none() {
            pause(200);
        }
        failure
    };
    let failure = press();
    front::give_front_back(previous, pid);
    failure
}

pub fn disabled_or(why: String, item: &str) -> String {
    if why == REALLY_DISABLED {
        format!("'{item}' is disabled")
    } else {
        why
    }
}
