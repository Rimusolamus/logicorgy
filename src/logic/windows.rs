use crate::logic::app;
use crate::macos::ax::Element;
use crate::macos::screen;
use crate::shared::text::contains_ci;

pub fn is_visible(e: &Element) -> bool {
    let Some(w) = e.element("AXWindow") else {
        return false;
    };
    let ((wx, wy), (ww, wh), (x, y), (dx, dy)) = (w.position(), w.size(), e.position(), e.size());
    x >= wx
        && y >= wy
        && x + dx <= wx + ww
        && y + dy <= wy + wh
        && screen::is_on_a_display(x + dx / 2.0, y + dy / 2.0)
}

pub fn view_button(window: &Element) -> Option<Element> {
    window
        .children()
        .into_iter()
        .find(|e| e.is("AXMenuButton", "view"))
}

pub fn window_key(w: &Element) -> String {
    let [title, subrole] = w.texts(["AXTitle", "AXSubrole"]);
    format!("{title}|{subrole}")
}

/// "title|subrole" of every window.
pub fn window_titles(app: &Element) -> Vec<String> {
    app.windows().iter().map(window_key).collect()
}

/// Logic's palettes stay open while one works: never dialogs.
const TOOL_PALETTES: &[&str] = &[
    "Step Input Keyboard",
    "Musical Typing",
    "Transport",
    "Colors",
    "Key Commands",
    "Movie",
];

fn is_tool_palette(title: &str) -> bool {
    TOOL_PALETTES
        .iter()
        .any(|t| title == *t || title.ends_with(&format!(" - {t}")))
}

/// A dialog that is NOT a plug-in window (those are AXDialog too).
pub fn is_dialog_like(w: &Element) -> bool {
    let [subrole, role, title] = w.texts(["AXSubrole", "AXRole", "AXTitle"]);
    // "Go To Position" is an AXFloatingWindow with Cancel / OK.
    if !["AXDialog", "AXSystemDialog", "AXFloatingWindow"].contains(&subrole.as_str())
        && role != "AXSheet"
        || title == "Quick Help"
        || is_tool_palette(&title)
        || view_button(w).is_some()
        || is_plugin_header_window(w)
    {
        return false;
    }
    // A floating window counts only when it carries named buttons.
    subrole != "AXFloatingWindow"
        || w.children().iter().any(|e| {
            let [role, title] = e.texts(["AXRole", "AXTitle"]);
            role == "AXButton" && !title.is_empty()
        })
}

/// The header shared by plug-in windows. External Instrument, which Logic opens by itself with an external MIDI track, has no
/// view button.
fn is_plugin_header_window(w: &Element) -> bool {
    w.children().iter().any(|e| {
        let [role, description, help] = e.texts(["AXRole", "AXDescription", "AXHelp"]);
        role == "AXButton" && description == "close" && contains_ci(&help, "plug-in window")
            || role == "AXCheckBox" && description.to_lowercase() == "compare"
    })
}

pub fn is_plugin_window(w: &Element) -> bool {
    w.text("AXSubrole") == "AXDialog" && (view_button(w).is_some() || is_plugin_header_window(w))
}

/// The separate Mixer window of THIS project, never another project's.
pub fn is_own_mixer_window(w: &Element, main: &Element) -> bool {
    w.text("AXSubrole") == "AXStandardWindow"
        && w != main
        && w.title()
            .starts_with(&format!("{} - Mixer", app::project_name(main)))
}

/// The sound browser of the main window holds thousands of elements: crossing it took 45 to 110 s.
fn is_sound_browser_panel(role: &str, description: &str) -> bool {
    role == "AXGroup" && ["Browser", "Library", "Loop Browser"].contains(&description)
}

/// Like descendant, without entering the main window's sound browser.
pub fn descendant_outside_sound_browser(
    main: &Element,
    max_depth: usize,
    matches: impl Fn(&Element) -> bool,
) -> Option<Element> {
    fn walk(e: &Element, depth: usize, matches: &dyn Fn(&Element) -> bool) -> Option<Element> {
        if matches(e) {
            return Some(e.clone());
        }
        if depth == 0 {
            return None;
        }
        e.children()
            .iter()
            .find_map(|c| walk(c, depth - 1, matches))
    }
    if matches(main) {
        return Some(main.clone());
    }
    if max_depth == 0 {
        return None;
    }
    main.children()
        .iter()
        .filter(|c| {
            let [role, description] = c.texts(["AXRole", "AXDescription"]);
            !is_sound_browser_panel(&role, &description)
        })
        .find_map(|c| walk(c, max_depth - 1, &matches))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_stay_out_of_the_sound_browser() {
        assert!(is_sound_browser_panel("AXGroup", "Browser"));
        assert!(is_sound_browser_panel("AXGroup", "Library"));
        assert!(!is_sound_browser_panel("AXGroup", "Tracks"));
        assert!(!is_sound_browser_panel("AXGroup", "Inspector"));
        assert!(!is_sound_browser_panel("AXCheckBox", "Browser"));
    }

    #[test]
    fn palettes_are_not_dialogs() {
        assert!(is_tool_palette("Song - Step Input Keyboard"));
        assert!(is_tool_palette("Colors"));
        assert!(!is_tool_palette("Go To Position"));
    }
}
