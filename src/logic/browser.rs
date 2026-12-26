//! Logic Pro 13: the "Browser" replaces the Library and the loop browser of Logic 12.
//!
//! - A group "Browser" of the main window, shown by the "Library" checkbox of the control bar.
//! - The search field is a text field that holds a "Search" button. Writing then confirming it makes a "Sounds like" filter
//!   (search by meaning, unrelated to the name), and every search ADDS a filter. The right way: write the text, wait for the
//!   "Suggestions window" popover, press its cell 'Name Contains "…"'.
//! - One table (over 4,000 rows for the instruments). With "Replace on selection" on, SELECTING a row loads its sound on the
//!   selected track; the row of the track's sound carries a "Focused" element.
//!
//! These walks never go down the rows further than what is read on purpose: the table holds about 33,000 elements.

use crate::logic::{control_bar, dialogs};
use crate::macos::ax::Element;
use crate::macos::search;
use crate::macos::system::pause;
use crate::shared::reply::{fail, object, Outcome};
use crate::shared::text::same;
use core_foundation::string::CFString;
use serde_json::json;

pub struct BrowserParts {
    pub search: Option<Element>,
    pub table: Option<Element>,
    pub status: Option<Element>,
    pub categories: Vec<(String, Element)>,
    pub replace_on_selection: Option<Element>,
    pub remove_all_filters: Option<Element>,
    /// The "More" (…) button under the table, and the group where its menu opens ("Save Patch for Selected Track…").
    pub more: Option<Element>,
    pub local_menu_bar: Option<Element>,
    pub filters: Vec<(String, Element)>,
}

impl BrowserParts {
    pub fn category(&self, name: &str) -> Option<&Element> {
        self.categories
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, e)| e)
    }

    fn has_filter(&self, text: &str) -> bool {
        self.filters.iter().any(|(t, _)| t == text)
    }

    fn rows(&self) -> Vec<Element> {
        self.table
            .as_ref()
            .map(|t| t.elements("AXRows"))
            .unwrap_or_default()
    }
}

/// Read without children(), which leaves the Browser out while other commands run.
fn browser13_zone(main: &Element) -> Option<Element> {
    main.elements("AXChildren")
        .into_iter()
        .find(|e| e.description() == "Browser")
}

/// The parts of the Browser, without entering the table.
pub fn browser13_parts(zone: &Element) -> BrowserParts {
    fn walk(e: &Element, depth: usize, parts: &mut BrowserParts) {
        let [role, description, value, help, id] = e.texts([
            "AXRole",
            "AXDescription",
            "AXValue",
            "AXHelp",
            "AXIdentifier",
        ]);
        let kids = if role == "AXTable" {
            Vec::new()
        } else {
            e.children()
        };
        let this = || Some(e.clone());
        match role.as_str() {
            "AXTable" => {
                if parts.table.is_none() {
                    parts.table = this();
                }
                return;
            }
            "AXTextField" if parts.search.is_none() => {
                if kids.iter().any(|k| k.description() == "Search") {
                    parts.search = this();
                }
            }
            "AXStaticText" if value.starts_with("Sorted by") => parts.status = this(),
            "AXGroup" if id == "soundLibrary/LocalMenuBar" => parts.local_menu_bar = this(),
            "AXButton" => {
                match description.as_str() {
                    "More" => parts.more = this(),
                    "Remove All Active Filters" => parts.remove_all_filters = this(),
                    _ => {}
                }
                if help == "Removes this filter" {
                    parts.filters.push((description, e.clone()));
                }
            }
            "AXCheckBox" => match description.as_str() {
                "All" | "Loops & One-Shots" | "Instruments" | "Effects" | "Plug-in Presets" => {
                    parts.categories.push((description, e.clone()))
                }
                "Replace on selection" => parts.replace_on_selection = this(),
                _ => {}
            },
            _ => {}
        }
        if depth < 10 {
            kids.iter().for_each(|k| walk(k, depth + 1, parts));
        }
    }
    let mut parts = BrowserParts {
        search: None,
        table: None,
        status: None,
        categories: Vec::new(),
        replace_on_selection: None,
        remove_all_filters: None,
        more: None,
        local_menu_bar: None,
        filters: Vec::new(),
    };
    walk(zone, 0, &mut parts);
    parts
}

/// A row's kind ("Instrument Patch"…) and whether it is the sound of the selected track.
pub fn browser13_row(row: &Element) -> (String, bool) {
    let (mut kind, mut focused) = (String::new(), false);
    for cell in row.children() {
        for e in std::iter::once(cell.clone()).chain(cell.children()) {
            let description = e.description();
            focused |= description == "Focused";
            if kind.is_empty() && description.ends_with("Play preview") {
                kind = description.replace(", Play preview", "");
            }
        }
    }
    (kind, focused)
}

fn browser13_button(main: &Element) -> Option<Element> {
    ["Library", "Browser"]
        .iter()
        .find_map(|name| control_bar::bar_control(main, name, &["AXCheckBox"]))
}

/// The zone, and whether this call opened it.
pub fn show_browser13(main: &Element) -> (Option<Element>, bool) {
    if let Some(zone) = browser13_zone(main) {
        return (Some(zone), false);
    }
    let Some(button) = browser13_button(main) else {
        return (None, false);
    };
    button.press();
    let zone = (0..25).find_map(|_| {
        pause(100);
        browser13_zone(main)
    });
    (zone, true)
}

pub fn hide_browser13(main: &Element) {
    if browser13_zone(main).is_some() {
        if let Some(button) = browser13_button(main) {
            button.press();
        }
    }
}

/// A row's name, read straight in its second cell: 1,000 rows in about 4 s, against 30 s when every cell is read.
fn browser13_quick_name(row: &Element) -> String {
    let cells = row.children();
    let Some(cell) = cells.get(1) else {
        return String::new();
    };
    // Only a real text: a checkbox has a value too.
    cell.children()
        .iter()
        .filter_map(|e| e.try_attr("AXValue").ok()?.downcast::<CFString>())
        .map(|s| s.to_string())
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

/// The status text and the first names: tells when the table has stopped changing.
fn browser13_signature(parts: &BrowserParts) -> String {
    let status = parts
        .status
        .as_ref()
        .map(Element::value)
        .unwrap_or_default();
    let names: Vec<String> = parts
        .rows()
        .iter()
        .take(4)
        .map(browser13_quick_name)
        .collect();
    format!("{status}|{}", names.join("|"))
}

/// The cell 'Name Contains "…"' of the suggestions, a popover of the application and not of the main window.
fn browser13_name_suggestion(app: &Element) -> Option<Element> {
    app.children_with_role("AXPopover").iter().find_map(|p| {
        let table = search::descendant(p, 4, |e: &Element| e.role() == "AXTable")?;
        let row = table
            .elements("AXRows")
            .into_iter()
            // Since 13.0.1 an icon with a description of its own comes before the text.
            .find(|r| {
                search::descendant(r, 3, |e: &Element| {
                    e.role() == "AXStaticText" && e.value().starts_with("Name Contains")
                })
                .is_some()
            })?;
        row.children().into_iter().next()
    })
}

pub fn browser13_name_filter(app: &Element, zone: &Element, text: &str) -> bool {
    let start = browser13_parts(zone);
    let Some(field) = &start.search else {
        return false;
    };
    let before = browser13_signature(&start);
    field.set_flag("AXFocused", true);
    field.set_text("AXValue", "");
    pause(150);
    field.set_text("AXValue", text);
    let suggestion = (0..30).find_map(|_| {
        pause(100);
        browser13_name_suggestion(app)
    });
    let Some(suggestion) = suggestion else {
        field.set_text("AXValue", "");
        return false;
    };
    suggestion.press(); // answers -25205 although the press is taken
    browser13_wait_filter(zone, text, &before)
}

pub fn browser13_remove_filter(zone: &Element, text: &str) {
    let parts = browser13_parts(zone);
    if let Some((_, button)) = parts.filters.iter().find(|(t, _)| t == text) {
        button.press();
        pause(300);
    }
}

/// The table updates late: read too soon, it gives the previous results.
fn browser13_wait_filter(zone: &Element, text: &str, before: &str) -> bool {
    let (mut last, mut stable) = (String::new(), 0);
    for _ in 0..40 {
        pause(150);
        let parts = browser13_parts(zone);
        if !parts.has_filter(text) {
            continue;
        }
        let now = browser13_signature(&parts);
        if now != before && now == last {
            stable += 1;
            if stable >= 2 {
                return true;
            }
        } else {
            stable = 0;
        }
        last = now;
    }
    browser13_parts(zone).has_filter(text)
}

/// "Sorted by: Relevance, 4 109 Items" gives 4109.
fn count_in_status(status: &str) -> Option<usize> {
    let tail = status.rsplit(',').find(|s| !s.is_empty())?;
    let digits: String = tail.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

pub fn browser13_count(parts: &BrowserParts) -> Option<usize> {
    count_in_status(&parts.status.as_ref()?.value())
}

/// In the order shown; the first row is empty.
pub fn browser13_names(zone: &Element, limit: usize) -> Vec<String> {
    browser13_parts(zone)
        .rows()
        .iter()
        .map(browser13_quick_name)
        .filter(|n| !n.is_empty())
        .take(limit)
        .collect()
}

pub const BROWSER13_GROUP_NAMES: [&str; 8] = [
    "Type",
    "Instruments",
    "Properties",
    "Genre",
    "Descriptors",
    "Sound Packs",
    "Effects",
    "Instrument Plug-ins",
];

pub struct Session {
    pub zone: Element,
    pub opened_by_us: bool,
    original_category: Option<String>,
    pub removed_filters: Vec<String>,
    /// Writing in the search field gives it the keyboard: without giving it back, the user's keystrokes went there and Logic
    /// disabled Edit > Undo.
    focus_before: Option<Element>,
}

/// Shows the Browser on "Instruments", without a filter. Filters already there would combine with ours and could hide a
/// sound: they are removed and named in the answer. A plain read keeps them (clear_filters false).
pub fn begin_browser13(
    app: &Element,
    main: &Element,
    need_replace_on_selection: bool,
    clear_filters: bool,
) -> Outcome<Session> {
    let focus_before = app.element("AXFocusedUIElement");
    let (zone, opened_by_us) = show_browser13(main);
    let Some(zone) = zone else {
        return Err(fail(
            "library_unavailable",
            "the Logic 13 Browser could not be shown (control bar button Library / Browser)",
        ));
    };
    let give_up = |code: &str, hint: &str| {
        if opened_by_us {
            hide_browser13(main);
        }
        Err(fail(code, hint))
    };
    let mut parts = browser13_parts(&zone);
    for _ in 0..30 {
        if parts.search.is_some() && parts.table.is_some() {
            break;
        }
        pause(100);
        parts = browser13_parts(&zone);
    }
    if parts.search.is_none() || parts.table.is_none() {
        return give_up(
            "library_unavailable",
            "the Browser search field or its result table was not found",
        );
    }
    let is_off = |e: &Element| e.flag("AXValue") != Some(true);
    if need_replace_on_selection && parts.replace_on_selection.as_ref().is_some_and(is_off) {
        return give_up("browser_setting", "the Browser's 'Replace on selection' is off: choosing a sound would not load it on the track. Turn it on in the Browser (it is the user's setting, left as it is)");
    }
    // A loop can carry the same name as a patch.
    let original_category = parts
        .categories
        .iter()
        .find(|(_, e)| !is_off(e))
        .map(|(n, _)| n.clone());
    if let Some(instruments) = parts.category("Instruments").filter(|e| is_off(e)) {
        instruments.press();
        pause(400);
        parts = browser13_parts(&zone);
    }
    let mut removed_filters = Vec::new();
    if clear_filters {
        removed_filters.extend(parts.filters.iter().map(|(t, _)| t.clone()));
    }
    if let Some(clear) = parts
        .remove_all_filters
        .as_ref()
        .filter(|_| !removed_filters.is_empty())
    {
        clear.press();
        pause(600);
    }
    Ok(Session {
        zone,
        opened_by_us,
        original_category,
        removed_filters,
        focus_before,
    })
}

pub fn end_browser13(app: &Element, main: &Element, session: &Session, our_filters: &[String]) {
    for text in our_filters.iter().rev() {
        browser13_remove_filter(&session.zone, text);
    }
    if let Some(original) = &session.original_category {
        let parts = browser13_parts(&session.zone);
        if let Some(b) = parts
            .category(original)
            .filter(|e| e.flag("AXValue") != Some(true))
        {
            b.press();
            pause(300);
        }
    }
    if session.opened_by_us {
        hide_browser13(main); // gives the keyboard back to the Tracks area
    } else {
        restore_focus13(app, main, session);
    }
}

fn browser13_focused_inside(app: &Element) -> Option<Element> {
    let now = app.element("AXFocusedUIElement")?;
    let mut node = now.parent();
    for _ in 0..10 {
        let current = node?;
        if current.is("AXGroup", "Browser") {
            return Some(now);
        }
        node = current.parent();
    }
    None
}

/// Takes the keyboard out of the Browser's SEARCH FIELD. Writing AXFocused elsewhere is accepted without effect, and so is
/// Escape: only hiding then showing the Browser does it. Never by a click on a track header, which also selects every region
/// of the track: a Delete from the user would erase them.
fn restore_focus13(app: &Element, main: &Element, session: &Session) {
    let Some(now) = browser13_focused_inside(app).filter(|e| e.role() == "AXTextField") else {
        return;
    };
    if session.focus_before.as_ref() == Some(&now) || browser13_zone(main).is_none() {
        return; // the user was in the field
    }
    let Some(button) = browser13_button(main) else {
        return;
    };
    let wait = |times: usize, shown: bool| {
        (0..times).any(|_| {
            pause(80);
            browser13_zone(main).is_some() == shown
        })
    };
    button.press();
    if wait(10, false) {
        button.press();
        wait(15, true);
    }
}

fn filter_popover(toggle: &Element) -> Option<Element> {
    search::descendant(toggle, 2, |e: &Element| e.role() == "AXPopover")
}

fn filter_groups(toggle: &Element) -> Vec<Element> {
    filter_popover(toggle)
        .and_then(|p| search::descendant(&p, 3, |e: &Element| e.role() == "AXScrollArea"))
        .map(|area| area.children_with_role("AXGroup"))
        .unwrap_or_default()
}

fn group_tags(group: &Element) -> Vec<(String, Element)> {
    group
        .children_with_role("AXButton")
        .into_iter()
        .map(|b| (b.description(), b))
        .filter(|(name, _)| !name.is_empty())
        .collect()
}

pub type TagGroup = (String, Vec<String>);

/// Reads the tags. A folded group shows only some of them (Genre: 12 of 54): unfolded to be read, then folded again. With
/// wanted, stops at this tag, presses it and gives its name as Logic writes it.
pub fn browser13_tags(
    zone: &Element,
    wanted: Option<&str>,
    wanted_group: Option<&str>,
) -> (Vec<TagGroup>, Option<String>) {
    let toggle = search::descendant(zone, 5, |e: &Element| {
        e.is("AXCheckBox", "Display all filters")
    });
    let Some(toggle) = toggle else {
        return (Vec::new(), None);
    };
    let is_on = |e: &Element| e.flag("AXValue") == Some(true);
    let was_open = is_on(&toggle);
    if !was_open {
        toggle.press();
        for _ in 0..15 {
            pause(100);
            if !filter_groups(&toggle).is_empty() {
                break;
            }
        }
    }
    let group = |name: &str| {
        filter_groups(&toggle)
            .into_iter()
            .find(|g| g.description() == name)
    };
    let press_wanted = |tags: &[(String, Element)]| {
        let (name, button) = tags
            .iter()
            .find(|(n, _)| wanted.is_some_and(|w| same(n, w)))?;
        button.press();
        Some(name.clone())
    };
    let names: Vec<String> = filter_groups(&toggle)
        .iter()
        .map(Element::description)
        .filter(|n| wanted_group.is_none_or(|w| same(n, w)))
        .collect();
    let mut read = Vec::new();
    let mut pressed = wanted.and_then(|_| {
        names
            .iter()
            .find_map(|n| press_wanted(&group_tags(&group(n)?)))
    });
    for name in &names {
        if pressed.is_some() {
            break;
        }
        let Some(g) = group(name) else { continue };
        let mut tags = group_tags(&g);
        let folded = g
            .child_with_role("AXDisclosureTriangle")
            .filter(|t| !is_on(t));
        if let Some(triangle) = &folded {
            triangle.press();
            pause(350);
            if let Some(again) = group(name) {
                tags = group_tags(&again);
            }
        }
        read.push((name.clone(), tags.iter().map(|(n, _)| n.clone()).collect()));
        pressed = press_wanted(&tags);
        if pressed.is_some() {
            pause(300);
        }
        if folded.is_some() {
            let triangle = group(name)
                .and_then(|g| g.child_with_role("AXDisclosureTriangle"))
                .filter(is_on);
            if let Some(triangle) = triangle {
                triangle.press();
                pause(150);
            }
        }
    }
    if !was_open && is_on(&toggle) {
        filter_popover(&toggle)
            .and_then(|p| search::descendant(&p, 3, |e: &Element| e.is("AXButton", "Close")))
            .unwrap_or(toggle)
            .press();
        pause(250);
    }
    (read, pressed)
}

/// The filter's text as Logic shows it: 'bass' presses "Bass", and "Bass" is what appears, and what must be removed.
pub fn browser13_apply_tag(zone: &Element, tag: &str, group: Option<&str>) -> Option<String> {
    let before = browser13_signature(&browser13_parts(zone));
    let shown = browser13_tags(zone, Some(tag), group).1?;
    if browser13_wait_filter(zone, &shown, &before) {
        return Some(shown);
    }
    browser13_remove_filter(zone, &shown);
    None
}

/// The row of the filtered table named exactly so (an instrument sound, not a loop), and the first names seen.
pub fn browser13_exact_row(zone: &Element, name: &str) -> (Option<Element>, Vec<String>) {
    let mut seen = Vec::new();
    for row in browser13_parts(zone).rows() {
        let quick = browser13_quick_name(&row);
        if quick.is_empty() {
            continue;
        }
        let hit = same(&quick, name);
        if seen.len() < 25 {
            seen.push(quick);
        }
        if hit {
            let kind = browser13_row(&row).0;
            if kind.is_empty() || kind.contains("Patch") {
                return (Some(row), seen);
            }
        }
    }
    (None, seen)
}

/// The words worth a search when nothing carries the whole name: the three longest.
fn search_words(name: &str) -> Vec<&str> {
    let mut words: Vec<&str> = name
        .split(' ')
        .filter(|w| w.chars().count() >= 3 && !same(w, name))
        .collect();
    words.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    words.truncate(3);
    words
}

pub fn browser13_close_names(app: &Element, zone: &Element, name: &str) -> Vec<String> {
    for word in search_words(name) {
        if !browser13_name_filter(app, zone, word) {
            continue;
        }
        let near = browser13_names(zone, 25);
        browser13_remove_filter(zone, word);
        if !near.is_empty() {
            return near;
        }
    }
    Vec::new()
}

/// Selects the row, which loads its sound, then reads its "Focused" mark. The row is read FRESH each time: the table is
/// redrawn soon after a filter, and a row kept from before no longer answers. A question of Logic is returned.
pub fn browser13_choose(app: &Element, zone: &Element, name: &str, command: &str) -> Outcome<bool> {
    let select = || {
        let table = browser13_parts(zone).table?;
        let row = browser13_exact_row(zone, name).0?;
        (table.set_elements("AXSelectedRows", &[row]) == 0).then_some(())
    };
    if select().is_none() {
        return Ok(false);
    }
    let extra = object(json!({"requested": name}));
    for i in 0..70 {
        pause(100);
        if let Some(report) = dialogs::alert_report(app, "after_sound_chosen", command, &extra) {
            return Err(report);
        }
        if browser13_exact_row(zone, name)
            .0
            .is_some_and(|r| browser13_row(&r).1)
        {
            return Ok(true);
        }
        if i == 15 {
            select();
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_gives_the_number_of_sounds() {
        assert_eq!(
            count_in_status("Sorted by: Relevance, 4\u{202f}109 Items"),
            Some(4109)
        );
        assert_eq!(count_in_status("Sorted by: Name"), None);
        assert_eq!(count_in_status(""), None);
    }

    #[test]
    fn close_names_are_searched_by_the_longest_words() {
        assert_eq!(
            search_words("Big Funky Lo-Fi Organ"),
            ["Funky", "Lo-Fi", "Organ"]
        );
        assert_eq!(search_words("a Pad"), ["Pad"]);
        assert!(search_words("Organ").is_empty());
    }
}
