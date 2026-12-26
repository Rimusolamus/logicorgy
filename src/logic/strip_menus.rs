use crate::logic::menus::{menu_item, open_submenu, visible_menu};
use crate::logic::{app, menus, plugin_table};
use crate::macos::ax::Element;
use crate::macos::input;
use crate::macos::system::pause;
use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;

pub const SEND_MODES: [&str; 4] = ["Independent Pan", "Post Pan", "Post Fader", "Pre Fader"];
pub const PAN_MODES: [&str; 3] = ["Stereo Pan", "Balance", "Binaural Panner"];
pub const KEY_RETURN: u16 = 36;
pub const KEY_ESCAPE: u16 = 53;
pub const KEY_RIGHT: u16 = 124;
pub const KEY_DOWN: u16 = 125;

pub fn first_mode(checked: &[String], modes: &[&str]) -> Option<String> {
    checked
        .iter()
        .find(|t| modes.contains(&t.as_str()))
        .cloned()
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> CFArrayRef;
}

/// Logic's menu windows on screen (window level of menus and above).
pub fn logic_menu_window_count(pid: i32) -> usize {
    const ON_SCREEN: u32 = 1;
    const MENU_LEVEL: i32 = 101;
    let list = unsafe { CGWindowListCopyWindowInfo(ON_SCREEN, 0) };
    if list.is_null() {
        return 0;
    }
    let list: CFArray<CFDictionary<CFString, CFType>> =
        unsafe { CFArray::wrap_under_create_rule(list) };
    let int = |d: &CFDictionary<CFString, CFType>, key: &'static str| {
        d.find(CFString::from_static_string(key))
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_i32())
    };
    list.iter()
        .filter(|d| {
            int(d, "kCGWindowOwnerPID") == Some(pid)
                && int(d, "kCGWindowLayer").is_some_and(|l| l >= MENU_LEVEL)
        })
        .count()
}

pub fn logic_menu_window_open(pid: i32) -> bool {
    logic_menu_window_count(pid) > 0
}

/// The submenu that holds a bus above 32: "33 - 64".
pub fn range_title(n: i64) -> String {
    let low = (n - 1) / 32 * 32 + 1;
    format!("{low} - {}", low + 31)
}

pub fn title_is_bus(title: &str, n: i64) -> bool {
    title
        .strip_prefix(&format!("Bus {n}"))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

pub fn bus_item(menu: &Element, n: i64) -> Option<Element> {
    menu.children_with_role("AXMenuItem")
        .into_iter()
        .find(|e| title_is_bus(&e.title(), n) && !menus::has_submenu(e))
}

pub struct MenuInfo {
    pub current: Option<String>,
    pub checked: Vec<String>,
}

fn open_menu(button: &Element, app: &Element) -> Option<Element> {
    // Another app may have come in front: one new try.
    (0..2).find_map(|_| {
        app::focus(app);
        button.press();
        visible_menu(button, app).or_else(|| {
            close_hidden_menu(app);
            None
        })
    })
}

/// Some menus of Logic open without being shown to Accessibility (an Output slot on "No Output", since 13.0.1). Left open,
/// they would capture the user's keys.
fn close_hidden_menu(app: &Element) {
    let Some(pid) = app.pid() else { return };
    for _ in 0..3 {
        if !logic_menu_window_open(pid) {
            return;
        }
        input::post_key(pid, KEY_ESCAPE, None);
        pause(300);
    }
}

pub fn output_label(button: &Element) -> Option<String> {
    Some(button.description()).filter(|d| !d.is_empty() && d != "output")
}

/// The checked items; the first that is neither a mode nor a category is the current destination.
pub fn read_menu(button: &Element, app: &Element) -> Option<MenuInfo> {
    let menu = open_menu(button, app)?;
    let checked: Vec<(String, Element)> = menu
        .children_with_role("AXMenuItem")
        .into_iter()
        .filter_map(|e| {
            let [mark, title] = e.texts(["AXMenuItemMarkChar", "AXTitle"]);
            (!mark.is_empty()).then_some((title, e))
        })
        .collect();
    let current = checked
        .iter()
        .find(|(t, e)| {
            !SEND_MODES.contains(&t.as_str())
                && !PAN_MODES.contains(&t.as_str())
                && !menus::has_submenu(e)
        })
        .map(|(t, _)| {
            if t == "No Send" {
                "none".into()
            } else {
                t.clone()
            }
        });
    pause(150);
    menu.perform("AXCancel");
    Some(MenuInfo {
        current,
        checked: checked.into_iter().map(|(t, _)| t).collect(),
    })
}

/// Never presses an item with a submenu. Returns the title pressed; the menu is closed on any failure.
pub fn pick_in_menu(
    button: &Element,
    app: &Element,
    path: &[String],
    leaf: impl Fn(&Element) -> Option<Element>,
) -> Option<String> {
    let root = open_menu(button, app)?;
    let item = path
        .iter()
        .try_fold(root.clone(), |menu, segment| {
            open_submenu(&menu_item(&menu, segment)?)
        })
        .and_then(|menu| leaf(&menu))
        .filter(|item| !menus::has_submenu(item) && item.text("AXEnabled") != "0");
    let Some(item) = item else {
        root.perform("AXCancel");
        return None;
    };
    let title = item.title();
    item.press();
    Some(title)
}

pub fn db_value(text: &str) -> Option<f64> {
    if text.contains('∞') {
        return Some(f64::NEG_INFINITY);
    }
    plugin_table::parse_number(text)
}

/// Turns the send knob, read back at every step: an increment is a BIG step (about 10 dB), a write a little above or below
/// the raw value a SMALL one (1 to 2 dB). Big steps while more than 9 dB away, then small ones; ends within 0.25 dB, after
/// 3 changes of direction, or when nothing moves. Returns the steps made and the size of the last one.
pub fn turn_knob(knob: &Element, target: f64) -> (usize, f64) {
    let read = || db_value(&knob.text("AXValueDescription"));
    let (mut steps, mut flips, mut stuck) = (0, 0, 0);
    let mut last_up = None;
    let mut last_step = 1.0;
    for _ in 0..250 {
        let Some(current) = read() else { break };
        if target.is_infinite() {
            if current.is_infinite() {
                break;
            }
            knob.perform("AXDecrement");
            steps += 1;
            pause(150);
            continue;
        }
        let diff = target
            - if current.is_infinite() {
                -200.0
            } else {
                current
            };
        if diff.abs() < 0.25 {
            break;
        }
        let up = diff > 0.0;
        if last_up.is_some_and(|last| last != up) {
            flips += 1;
            if flips >= 3 {
                break;
            }
        }
        last_up = Some(up);
        if diff.abs() > 9.0 {
            knob.perform(if up { "AXIncrement" } else { "AXDecrement" });
        } else {
            let raw = knob.number("AXValue").unwrap_or(0.0);
            knob.set_number(if up {
                (raw * 1.1).max(raw + 1_000_000.0)
            } else {
                raw * 0.9
            });
        }
        steps += 1;
        pause(150);
        if let Some(now) = read() {
            if now == current {
                stuck += 1;
                if stuck >= 3 {
                    break;
                }
            } else {
                stuck = 0;
            }
            if now.is_finite() && current.is_finite() && diff.abs() <= 9.0 {
                last_step = (now - current).abs();
            }
        }
    }
    (steps, last_step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buses_are_ranged_by_32() {
        assert_eq!(range_title(33), "33 - 64");
        assert_eq!(range_title(64), "33 - 64");
        assert_eq!(range_title(65), "65 - 96");
    }

    #[test]
    fn levels_are_read() {
        assert_eq!(db_value("-25,0"), Some(-25.0));
        assert_eq!(db_value("-∞"), Some(f64::NEG_INFINITY));
        assert_eq!(db_value(""), None);
    }

    #[test]
    fn a_bus_is_known_by_its_number() {
        assert!(title_is_bus("Bus 2 → Small Room/Studio A", 2));
        assert!(!title_is_bus("Bus 21", 2));
    }
}
