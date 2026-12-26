//! Any plug-in, Apple or third party, through the "Controls" view Logic gives every Audio Unit: a table of rows, each
//! with a label and a slider, a pop-up, a checkbox or radio buttons. Every write is read back.

use crate::logic::menus::titled;
use crate::logic::strips::Instrument;
use crate::logic::windows::{is_plugin_window, view_button};
use crate::logic::{app, strips};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::search::static_texts;
use crate::macos::system::wait_for;
use crate::shared::reply::{fail, Object, Outcome};

/// A window closed during a read gives an empty table: that is not a plug-in without parameters.
pub fn still_open(window: &Element) -> Outcome<()> {
    if in_controls(window) == Some(true) {
        return Ok(());
    }
    Err(fail(
        "window_lost",
        "the plug-in window closed or left the Controls view during the call: what was read is not reliable",
    ))
}

pub fn bring_forward(app: &Element) -> Outcome<()> {
    if presence::user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: Logic was not brought to the front, nothing done",
        ));
    }
    app::focus(app);
    Ok(())
}

pub struct Target {
    pub track: i64,
    /// -1 for the instrument, or for a window addressed by its title.
    pub slot: i64,
    pub strip_name: Option<String>,
    /// Empty when Logic hides the name (a slot scrolled out of view).
    pub plugin_name: String,
    pub slot_element: Option<Element>,
    pub window_title: Option<String>,
}

pub fn locate(app: &Element, track: i64, slot: i64, hint: &str) -> Outcome<Target> {
    let strip = strips::strip(app, track)?;
    let mut slots = strips::insert_slots(&strip);
    if slots.is_empty() {
        return Err(fail(
            "slots_unreadable",
            format!("the insert slots of strip {track} could not be read"),
        ));
    }
    if slot as usize >= slots.len() {
        return Err(fail(
            "slot_out_of_range",
            format!(
                "slot {slot} is out of range: {} visible slots on strip {track}",
                slots.len()
            ),
        ));
    }
    let Some(mut name) = slots[slot as usize].name.clone() else {
        let seen: Vec<String> = slots
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{i}:{}", s.name.as_deref().unwrap_or("-")))
            .collect();
        return Err(fail("slot_empty", format!("slot {slot} of strip {track} is empty. Slots seen: {}. If the mixer insert area has scrolled, Logic hides names; address an open window with `window` instead.", seen.join(" "))));
    };
    if ["audio plug-in", "audio plugin"].contains(&name.to_lowercase().as_str()) {
        name = hint.into();
    }
    Ok(Target {
        track,
        slot,
        strip_name: strips::strip_name(&strip),
        plugin_name: name,
        slot_element: Some(slots.swap_remove(slot as usize).element),
        window_title: None,
    })
}

pub fn locate_instrument(app: &Element, track: i64) -> Outcome<Target> {
    let strip = strips::strip(app, track)?;
    let slots = strips::insert_slots(&strip);
    match (strips::instrument(&strip, &slots), strips::instrument_element(&strip, &slots)) {
        (Instrument::Loaded(name), Some(element)) => Ok(Target {
            track, slot: -1, strip_name: strips::strip_name(&strip), plugin_name: name, slot_element: Some(element), window_title: None,
        }),
        _ => Err(fail("instrument_not_found", format!("strip {track} has no readable instrument (not an instrument track, an empty slot, or the slot is out of view: make the Mixer taller)"))),
    }
}

pub fn shown_name(w: &Element) -> Option<String> {
    let title = w.title();
    static_texts(w)
        .into_iter()
        .find(|t| !t.is_empty() && *t != title && !t.ends_with(':'))
}

fn title_belongs(title: &str, strip: &str) -> bool {
    title == strip
        || title.chars().count().min(strip.chars().count()) >= 20
            && (title.starts_with(strip) || strip.starts_with(title))
}

/// A strip shows a truncated ("ValhallaRo") or abbreviated ("St-Delay" for "Stereo Delay") plug-in name.
pub fn name_matches(window_text: &str, slot_name: &str) -> bool {
    let (t, n) = (
        window_text.trim().to_lowercase(),
        slot_name.trim().to_lowercase(),
    );
    if t.is_empty() || n.is_empty() {
        return false;
    }
    if t == n || n.chars().count() >= 4 && t.starts_with(&n) {
        return true;
    }
    let short: Vec<char> = n.chars().filter(|c| c.is_alphanumeric()).collect();
    let mut full = t.chars().filter(|c| c.is_alphanumeric()).peekable();
    short.len() >= 4 && full.peek() == short.first() && short.iter().all(|c| full.any(|f| f == *c))
}

/// Never a window of another title when the strip is known: a setting would be written, then "verified", in the wrong place.
pub fn find_window(app: &Element, target: &Target) -> Option<Element> {
    if target.plugin_name.is_empty() && target.window_title.is_none() && target.strip_name.is_none()
    {
        return None;
    }
    let mut found: Vec<Element> = app
        .windows()
        .into_iter()
        .filter(|w| {
            target.window_title.as_ref().is_none_or(|t| w.title() == *t) && is_plugin_window(w)
        })
        .filter(|w| {
            target.plugin_name.is_empty()
                || static_texts(w)
                    .iter()
                    .any(|t| name_matches(t, &target.plugin_name))
        })
        .collect();
    if let Some(name) = &target.strip_name {
        found.retain(|w| title_belongs(&w.title(), name));
        if found.iter().any(|w| w.title() != *name) {
            // A truncated title counts only if it can belong to no other strip.
            let others: Vec<String> = strips::mixer_strips(app)
                .iter()
                .map(Element::description)
                .filter(|d| d != name)
                .collect();
            found.retain(|w| {
                w.title() == *name || !others.iter().any(|o| title_belongs(&w.title(), o))
            });
        }
    }
    (found.len() == 1).then(|| found.remove(0))
}

/// True when the Mixer is too short to show the slot's plug-in name: another plug-in of the strip could be taken for it.
pub fn is_unnamed(target: &Target) -> bool {
    target.plugin_name.is_empty() && target.window_title.is_none() && target.slot_element.is_some()
}

pub fn strip_windows(app: &Element, target: &Target) -> Vec<Element> {
    let strip = target.strip_name.as_deref().unwrap_or_default();
    app.windows()
        .into_iter()
        .filter(|w| is_plugin_window(w) && title_belongs(&w.title(), strip))
        .collect()
}

/// The window of a slot whose name is hidden: the one that appears when its own button is pressed. The button closes a
/// window already open, so it is then pressed once more.
pub fn window_by_its_button(app: &Element, target: &Target) -> Outcome<Element> {
    let button = target
        .slot_element
        .iter()
        .flat_map(Element::children)
        .find(|e| e.is("AXButton", "open"));
    let windows = || strip_windows(app, target);
    if let Some(button) = button {
        for tries in [50, 80] {
            let before = windows();
            button.press();
            let changed = wait_for(tries, 100, || {
                let now = windows();
                let fresh: Vec<Element> = now
                    .iter()
                    .filter(|w| !before.contains(w))
                    .cloned()
                    .collect();
                (!fresh.is_empty() || now.len() < before.len()).then_some(fresh)
            });
            match changed.as_deref() {
                Some([one]) => return Ok(one.clone()),
                Some([]) => {}
                _ => break,
            }
        }
    }
    Err(fail("plugin_not_identified", format!("the Mixer is too short to show the plug-in names, and the window of slot {} could not be told from the others of this strip: nothing was done. Make the Mixer taller, or give plugin: 'name'", target.slot)))
}

pub fn opened_since(app: &Element, before: &[Element], strip: &str, plugin: &str) -> bool {
    app.windows().iter().any(|w| {
        !before.contains(w)
            && is_plugin_window(w)
            && title_belongs(&w.title(), strip)
            && static_texts(w).iter().any(|t| name_matches(t, plugin))
    })
}

pub fn open_window(app: &Element, target: &Target) -> Outcome<Element> {
    if is_unnamed(target) {
        return window_by_its_button(app, target);
    }
    if let Some(w) = find_window(app, target) {
        w.perform("AXRaise");
        return Ok(w);
    }
    let Some(slot) = &target.slot_element else {
        return Err(fail(
            "window_not_found",
            "no open plug-in window matches, and no slot was given to open one",
        ));
    };
    let plugin_windows = || -> Vec<Element> {
        app.windows()
            .into_iter()
            .filter(|w| w.text("AXSubrole") == "AXDialog" && view_button(w).is_some())
            .collect()
    };
    let before = plugin_windows();
    let buttons = slot
        .children()
        .into_iter()
        .filter(|e| e.is("AXButton", "open"));
    // The first opening of a plug-in after Logic starts takes several seconds.
    for (rank, control) in buttons.chain([slot.clone()]).enumerate() {
        control.press();
        let opened = wait_for(if rank == 0 { 50 } else { 15 }, 100, || {
            find_window(app, target).or_else(|| {
                let mut fresh: Vec<Element> = plugin_windows()
                    .into_iter()
                    .filter(|w| !before.contains(w))
                    .collect();
                (fresh.len() == 1).then(|| fresh.remove(0))
            })
        });
        if let Some(w) = opened {
            return Ok(w);
        }
    }
    Err(fail(
        "window_not_opened",
        format!(
            "the plug-in window of '{}' did not open (or several windows match: close the others)",
            target.plugin_name
        ),
    ))
}

/// On a plug-in with a side chain, the "Side Chain" pop-up comes first in the header: it is not the preset menu.
pub fn preset_popup(window: &Element) -> Option<Element> {
    window.children().into_iter().find(|e| {
        let [role, help] = e.texts(["AXRole", "AXHelp"]);
        role == "AXPopUpButton" && !help.starts_with("Side Chain")
    })
}

pub fn current_preset(window: &Element) -> Option<String> {
    preset_popup(window).map(|e| e.value())
}

/// In Editor view the button shows the zoom, never "Editor".
fn in_controls(window: &Element) -> Option<bool> {
    view_button(window).map(|b| b.title() == "Controls")
}

pub fn base(target: &Target, window: Option<&Element>) -> Object {
    let mut o = Object::new();
    o.insert("tool".into(), "logic".into());
    o.insert("track".into(), target.track.into());
    o.insert("slot".into(), target.slot.into());
    o.insert("plugin".into(), target.plugin_name.as_str().into());
    o.insert("strip_name".into(), target.strip_name.clone().into());
    if let Some(w) = window {
        if let Some(name) = shown_name(w) {
            o.insert("plugin".into(), name.into());
        }
        o.insert("window".into(), w.title().into());
        o.insert(
            "view".into(),
            in_controls(w)
                .map(|c| if c { "controls" } else { "editor" })
                .into(),
        );
        o.insert("preset".into(), current_preset(w).into());
    }
    o
}

pub struct Menu(Element);

impl Menu {
    pub fn open(button: &Element) -> Option<Menu> {
        if !presence::keyboard_is_quiet() {
            return None;
        }
        button.press();
        wait_for(12, 100, || button.child_with_role("AXMenu")).map(Menu)
    }

    pub fn items(&self) -> Vec<(String, Element)> {
        self.0
            .children_with_role("AXMenuItem")
            .into_iter()
            .map(|e| (e.title(), e))
            .collect()
    }

    pub fn cancel(&self) {
        self.0.perform("AXCancel");
    }

    pub fn pick(self, choose: impl Fn(&[(String, Element)]) -> Option<usize>) -> bool {
        let items = self.items();
        match choose(&items) {
            Some(i) => items[i].1.press(),
            None => {
                self.cancel();
                return false;
            }
        }
        true
    }
}

/// A third-party plug-in names its editor after itself: the first entry that is neither "Controls" nor a zoom.
pub fn switch_view(window: &Element, controls: bool) -> bool {
    if in_controls(window) == Some(controls) {
        return true;
    }
    let Some(menu) = view_button(window).and_then(|b| Menu::open(&b)) else {
        return false;
    };
    let picked = menu.pick(|items| {
        if controls {
            return titled(items, "Controls");
        }
        titled(items, "Editor").or_else(|| {
            items
                .iter()
                .position(|(t, _)| !t.is_empty() && t != "Controls" && !t.ends_with('%'))
        })
    });
    picked
        && wait_for(15, 100, || {
            (in_controls(window) == Some(controls)).then_some(())
        })
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_names_as_logic_shortens_them() {
        assert!(name_matches("ValhallaDelay", "ValhallaDe"));
        assert!(name_matches("Channel EQ", "channel eq"));
        assert!(!name_matches("Tape Delay", "St-Delay"));
        assert!(!name_matches("Compressor", ""));
        assert!(!name_matches("Echo", "EQ"));
    }

    #[test]
    fn truncated_and_abbreviated_plugin_names() {
        assert!(name_matches("ValhallaRoom", "ValhallaRo"));
        assert!(name_matches("Stereo Delay", "St-Delay"));
        assert!(!name_matches("Channel EQ", "Compressor"));
        assert!(!name_matches("Compressor", "Com"));
        assert!(!name_matches("", "EQ"));
    }

    #[test]
    fn long_titles_may_be_cut() {
        assert!(title_belongs("Bass", "Bass"));
        assert!(!title_belongs("Bass", "Bass AmpliTube"));
        assert!(title_belongs(
            "A very long track name in",
            "A very long track name indeed"
        ));
    }
}
