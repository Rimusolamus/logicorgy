use crate::logic::control_bar::panel_box;
use crate::logic::menu_bar::{press_bar_item_fresh, REALLY_DISABLED};
use crate::logic::{app, dialogs, tracks, windows};
use crate::macos::ax::Element;
use crate::macos::search::{is_on, is_selected};
use crate::macos::system::{pause, wait_for};

pub fn focused(app: &Element) -> Option<Element> {
    app.element("AXFocusedUIElement")
}

pub fn parent_description(e: &Element) -> String {
    e.parent().map(|p| p.description()).unwrap_or_default()
}

pub fn focus_now(app: &Element) -> Option<String> {
    let seen = focused(app)?;
    let [role, description] = seen.texts(["AXRole", "AXDescription"]);
    Some(format!(
        "{role} '{description}' in '{}'",
        parent_description(&seen)
    ))
}

/// Presses a menu item that must open a dialog. When none appears, gives the keyboard to the Tracks area and tries once
/// more. Returns the dialog, the panel hidden for that (to show again), and the reason of a failure.
pub fn open_dialog_by_menu(
    app: &Element,
    main: &Element,
    path: &[&str],
    appears: &dyn Fn() -> Option<Element>,
) -> (Option<Element>, Option<String>, Option<String>) {
    let mut why = press_bar_item_fresh(app, path, false);
    if why.is_none() {
        if let Some(d) = wait_for(40, 100, appears) {
            return (Some(d), None, None);
        }
    }
    if dialogs::alert(app).is_some() {
        return (None, None, None);
    }
    let mut hidden = None;
    if why.as_deref().is_none_or(|w| w == REALLY_DISABLED) {
        hidden = focus_tracks_area(app, main).1;
        if hidden.is_some() {
            why = press_bar_item_fresh(app, path, false);
            if why.is_none() {
                if let Some(d) = wait_for(40, 100, appears) {
                    return (Some(d), hidden, None);
                }
            }
        }
    }
    // A late dialog is never left open behind a failure: the caller fills it or closes it.
    if let Some(late) = wait_for(20, 100, appears) {
        return (Some(late), hidden, None);
    }
    if why.as_deref() == Some(REALLY_DISABLED) {
        why = Some(format!("'{}' is disabled, checked with its menu open (the command does not apply now, or the Tracks area could not get the keyboard focus)", path.join(" > ")));
    }
    (None, hidden, why)
}

/// The part of the main window that has the keyboard: "Tracks", "Session Player", "Mixer", "Piano Roll"… Several menu items
/// ("Rename Marker", "All Tracks as Audio Files…") are only active when it is Tracks, and AXFocused does not move it there.
pub fn key_focus_area(app: &Element) -> String {
    let mut node = app.element("AXFocusedUIElement");
    let mut area = String::new();
    for _ in 0..14 {
        let Some(e) = node else { break };
        let [role, description] = e.texts(["AXRole", "AXDescription"]);
        if role == "AXWindow" {
            break;
        }
        if role == "AXGroup" && !description.is_empty() {
            area = description;
        }
        node = e.parent();
    }
    area
}

fn focus_is_inside(app: &Element, levels: usize, wanted: &dyn Fn(&Element) -> bool) -> bool {
    let mut node = app.element("AXFocusedUIElement");
    for _ in 0..levels {
        let Some(e) = node else { return false };
        if wanted(&e) {
            return true;
        }
        node = e.parent();
    }
    false
}

/// Gives the keyboard to the track list, so that the Track menu and the track keys act on the selected track. The
/// keyboard sometimes stayed on a ruler marker or a Mixer name field, and Rename Track then opened no field. The headers'
/// group accepts it without effect, "Tracks contents" takes it. The selection does not change.
pub fn focus_track_headers(main: &Element) -> bool {
    let Some(app) = app::app() else {
        return false;
    };
    let in_track_list = || {
        focus_is_inside(&app, 6, &|e| {
            ["Tracks header", "Tracks contents"].contains(&e.description().as_str())
        })
    };
    if in_track_list() {
        return true;
    }
    let Some(contents) = windows::descendant_outside_sound_browser(main, 10, |e| {
        e.description() == "Tracks contents"
    }) else {
        return false;
    };
    for _ in 0..3 {
        contents.set_flag("AXFocused", true);
        pause(250);
        if in_track_list() {
            return true;
        }
    }
    in_track_list()
}

/// Gives the keyboard to one track's header: Rename, Delete and Duplicate act on the track that has the keyboard, not on
/// the one selected through Accessibility. The keyboard goes to a control of the header, whose value does not change.
pub fn focus_track_header(main: &Element, index: usize) -> bool {
    let Some(app) = app::app() else {
        return false;
    };
    let Some(header) = tracks::track_headers(main)
        .into_iter()
        .find(|h| h.index == index)
        .map(|h| h.element)
    else {
        return false;
    };
    let in_header = || focus_is_inside(&app, 4, &|e| *e == header);
    if in_header() {
        return true;
    }
    let controls: Vec<Element> = header
        .children()
        .into_iter()
        .filter(|e| ["AXSlider", "AXRadioButton", "AXTextField"].contains(&e.role().as_str()))
        .collect();
    // Three passes: Logic sometimes takes the keyboard back just after.
    for _ in 0..3 {
        for control in controls.iter().filter(|c| c.is_settable("AXFocused")) {
            control.set_flag("AXFocused", true);
            pause(200);
            if in_header() {
                return true;
            }
        }
        pause(300);
    }
    in_header()
}

/// Another window of Logic (separate Mixer, a list…) may hold the keyboard: the project window comes first.
fn raise_main(app: &Element, main: &Element) {
    let focused_window = || app.element("AXFocusedWindow");
    if focused_window().is_some_and(|focused| focused != *main) {
        main.perform("AXRaise");
        main.set_flag("AXMain", true);
        wait_for(8, 100, || {
            (focused_window().as_ref() == Some(main)).then_some(())
        });
    }
}

/// Gives the keyboard to the header of the selected track, or of the first one: the Tracks area has it then, without a
/// panel hidden. Logic must be in front: from behind, the focus reads well but the menu items stay inactive.
pub fn focus_selected_header(app: &Element, main: &Element) -> bool {
    raise_main(app, main);
    let headers = tracks::track_headers(main);
    headers
        .iter()
        .find(|h| is_selected(&h.element))
        .or(headers.first())
        .is_some_and(|h| focus_track_header(main, h.index))
}

/// Gives the keyboard to the Tracks area without the mouse: hiding the bottom panel that holds it (Editors or Mixer) does
/// it. Returns the panel hidden, to be shown again with `reshow_panel`.
pub fn focus_tracks_area(app: &Element, main: &Element) -> (bool, Option<String>) {
    raise_main(app, main);
    let area = key_focus_area(app);
    if area == "Tracks" {
        return (true, None);
    }
    let panels = if area == "Mixer" {
        ["Mixer", "Editors"]
    } else {
        ["Editors", "Mixer"]
    };
    for panel in panels {
        let Some(shown) = panel_box(main, panel).filter(is_on) else {
            continue;
        };
        shown.press();
        if wait_for(12, 100, || (key_focus_area(app) == "Tracks").then_some(())).is_some() {
            return (true, Some(panel.into()));
        }
        shown.press(); // no effect on the focus: the panel comes back
        pause(300);
    }
    (key_focus_area(app) == "Tracks", None)
}

/// Shows again a panel hidden by `focus_tracks_area`; pressed a second time if the first one did not take.
pub fn reshow_panel(name: Option<&str>, main: &Element) {
    let Some(name) = name else { return };
    for _ in 0..2 {
        let Some(hidden) = panel_box(main, name).filter(|b| !is_on(b)) else {
            return;
        };
        hidden.press();
        pause(350);
    }
}
