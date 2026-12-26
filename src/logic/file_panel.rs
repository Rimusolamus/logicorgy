use crate::logic::{dialogs, menus, windows};
use crate::macos::ax::Element;
use crate::macos::paths::composed;
use crate::macos::system::{pause, wait_for};
use crate::macos::{paths, search};
use crate::shared::places;
use objc2_foundation::NSString;
use std::collections::HashMap;

pub enum PanelOutcome {
    Success,
    Failure(String, String),
}

fn panel_steps(root: &str, dir: &str, file_name: &str) -> Vec<String> {
    // The panel can spell accents differently from the path: then only the length counts.
    let below = dir
        .strip_prefix(root)
        .map(String::from)
        .unwrap_or_else(|| dir.chars().skip(root.chars().count()).collect());
    below
        .split('/')
        .filter(|s| !s.is_empty())
        .chain([file_name])
        .map(String::from)
        .collect()
}

pub fn navigate_and_commit(app: &Element, panel: &Element, path: &str) -> PanelOutcome {
    let failure = |code: &str, hint: String| PanelOutcome::Failure(code.into(), hint);
    let file = paths::standardized(path);
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = file
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some((row, root)) = sidebar_root(panel, &dir) else {
        cancel_file_panel(app);
        return failure(
            "no_sidebar_root",
            format!("no sidebar place contains {dir}: panel closed"),
        );
    };
    row.set_flag("AXSelected", true);
    let previous_view = set_panel_view(panel, app, "Columns");
    let restore_view = || {
        if let Some(view) = &previous_view {
            set_panel_view(panel, app, view);
        }
    };
    let steps = panel_steps(&root, &dir, &name);
    for (column, step) in steps.iter().enumerate() {
        let Some((list, group)) = wait_column_item(panel, column as _, step) else {
            restore_view();
            cancel_file_panel(app);
            return failure(
                "item_not_found",
                format!(
                    "'{step}' did not appear in column {}: panel closed",
                    column + 1
                ),
            );
        };
        list.set_elements("AXSelectedChildren", &[group]);
    }
    let wanted = paths::composed(&name);
    let mut selected = false;
    for _ in 0..125 {
        selected = selected_filename(panel, (steps.len() - 1) as _)
            .is_some_and(|shown| same_filename(&shown, &wanted));
        if selected {
            break;
        }
        pause(40);
    }
    restore_view();
    let mut committed = false;
    if selected {
        for _ in 0..75 {
            let button = commit_button(panel).filter(|b| b.flag("AXEnabled") == Some(true));
            if let Some(button) = button {
                button.press();
                committed = true;
                break;
            }
            pause(40);
        }
    }
    if !committed {
        cancel_file_panel(app);
        return failure(
            "selection_not_confirmed",
            "the file was not shown as selected with an enabled button: panel closed".into(),
        );
    }
    wait_for(120, 50, || {
        (file_panel(app).is_none() || dialogs::alert(app).is_some()).then_some(())
    });
    PanelOutcome::Success
}

/// A folder that Logic's file panel can reach: the home folder (not Library), a volume, Applications.
pub fn panel_reachable(directory: &str, home: &str) -> bool {
    let dir = directory.strip_suffix('/').unwrap_or(directory);
    let inside = |root: &str| {
        dir.strip_prefix(root)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    if inside(&format!("{home}/Library")) || dir.split('/').any(|part| part.starts_with('.')) {
        return false;
    }
    inside(home) || dir.starts_with("/Volumes/") || inside("/Applications")
}

const FILE_PANEL_COMMIT_TITLES: [&str; 6] =
    ["Import", "Open", "Add", "Choose", "Importer", "Ouvrir"];

pub fn child_titled(e: &Element, titles: &[&str]) -> Option<Element> {
    e.children()
        .into_iter()
        .find(|c| titles.contains(&c.title().as_str()))
}

/// A window of its own (never the project window nor the Mixer) or a sheet on a window, with an Import or Open button. The
/// project window itself is left out: its Browsers area has a button of the same title.
pub fn file_panel(app: &Element) -> Option<Element> {
    for w in app.windows() {
        let sheets = w.children_with_role("AXSheet");
        let ordinary = w.text("AXSubrole") == "AXStandardWindow";
        let found = (!ordinary)
            .then_some(w)
            .into_iter()
            .chain(sheets)
            .find(|c| windows::view_button(c).is_none() && commit_button(c).is_some());
        if found.is_some() {
            return found;
        }
    }
    None
}

pub fn commit_button(panel: &Element) -> Option<Element> {
    let titled = |e: &Element| FILE_PANEL_COMMIT_TITLES.contains(&e.title().as_str());
    panel
        .element("AXDefaultButton")
        .filter(titled)
        .or_else(|| search::descendant(panel, 5, |e| e.role() == "AXButton" && titled(e)))
}

fn user_name() -> String {
    #[link(name = "Foundation", kind = "framework")]
    extern "C" {
        fn NSUserName() -> *const NSString;
    }
    unsafe { NSUserName().as_ref() }
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// The sidebar row closest to this folder, among the places whose path is known, and that path.
pub fn sidebar_root(panel: &Element, dir: &str) -> Option<(Element, String)> {
    let sidebar = search::descendant(panel, 4, |e| e.is("AXOutline", "sidebar"))?;
    let home = places::user_home().to_string_lossy().into_owned();
    let mut known: HashMap<String, String> = HashMap::from([
        (composed(&user_name()), home.clone()),
        ("Applications".into(), "/Applications".into()),
    ]);
    for place in ["Desktop", "Downloads", "Documents", "Music"] {
        known.insert(place.into(), format!("{home}/{place}"));
    }
    for volume in std::fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = volume.file_name().to_string_lossy().into_owned();
        known.insert(composed(&name), format!("/Volumes/{name}"));
    }
    let dir = composed(dir);
    let mut best: Option<(Element, String)> = None;
    // Under "Media", "Music" is Apple's music library, not the folder ~/Music.
    let mut in_media = false;
    for row in sidebar.children_with_role("AXRow") {
        let Some(label) = search::descendant(&row, 3, |e| e.role() == "AXStaticText") else {
            continue;
        };
        let text = composed(&label.value());
        if text == "Media" && !known.contains_key("Media") {
            in_media = true;
            continue;
        }
        if [
            "Favorites",
            "Locations",
            "Tags",
            "Shared",
            "iCloud",
            "Recents",
        ]
        .contains(&text.as_str())
        {
            in_media = false;
        }
        if in_media && ["Music", "Photos", "Movies"].contains(&text.as_str()) {
            continue;
        }
        let Some(root) = known.get(&text) else {
            continue;
        };
        let inside = dir
            .strip_prefix(&composed(root))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        if inside && best.as_ref().is_none_or(|(_, b)| root.len() > b.len()) {
            best = Some((row, root.clone()));
        }
    }
    best
}

/// The list of files of a column (column view: AXBrowser > AXColumns > AXContents > AXList).
pub fn column_list(panel: &Element, column: usize) -> Option<Element> {
    let browser = search::descendant(panel, 5, |e| e.role() == "AXBrowser")?;
    let column = browser.elements("AXColumns").into_iter().nth(column)?;
    column
        .elements("AXContents")
        .into_iter()
        .find(|e| e.role() == "AXList")
}

/// The panel's "View Options" button and its view: Icons, List, Columns or Gallery. The button describes itself as "List" in
/// list view but "column view" in columns: the title of the menu item is returned, the only name that leads back to it.
fn panel_view(panel: &Element) -> Option<(Element, String)> {
    let button = search::descendant(panel, 6, |e| e.text("AXIdentifier") == "View Options")?;
    let described = button.description();
    let lower = described.to_lowercase();
    let current = [
        ("column", "Columns"),
        ("list", "List"),
        ("icon", "Icons"),
        ("gallery", "Gallery"),
    ]
    .iter()
    .find(|(word, _)| lower.contains(word))
    .map_or(described, |(_, title)| title.to_string());
    Some((button, current))
}

/// Puts the panel in this view, read back. Returns the view before, to put it back, or "None" when nothing changed.
/// Walking the columns fails in list view.
pub fn set_panel_view(panel: &Element, app: &Element, wanted: &str) -> Option<String> {
    let (button, before) = panel_view(panel).filter(|(_, current)| current != wanted)?;
    button.press();
    let menu = wait_for(10, 80, || {
        button
            .child_with_role("AXMenu")
            .or_else(|| search::descendant(panel, 8, |e| e.role() == "AXMenu"))
    });
    let Some(item) = menu.as_ref().and_then(|m| child_titled(m, &[wanted])) else {
        menus::cancel_menu(menu.as_ref(), app);
        return None;
    };
    item.press();
    let is_shown = || panel_view(panel).filter(|(_, current)| current == wanted);
    (wait_for(10, 80, is_shown).is_some() || is_shown().is_some()).then_some(before)
}

pub fn wait_column_item(
    panel: &Element,
    column: usize,
    filename: &str,
) -> Option<(Element, Element)> {
    let wanted = composed(filename);
    for _ in 0..150 {
        if let Some(list) = column_list(panel, column) {
            let group = list.children().into_iter().find(|group| {
                group
                    .children()
                    .iter()
                    .any(|e| same_filename(&composed(&e.text("AXFilename")), &wanted))
            });
            if let Some(group) = group {
                return Some((list, group));
            }
        }
        pause(40);
    }
    None
}

/// Logic's panel shows a project package without its extension ("Song" for Song.logicx).
pub fn same_filename(shown: &str, wanted: &str) -> bool {
    shown == wanted || !shown.is_empty() && wanted.strip_suffix(".logicx") == Some(shown)
}

pub fn selected_filename(panel: &Element, column: usize) -> Option<String> {
    let list = column_list(panel, column)?;
    let selected = list.elements("AXSelectedChildren").into_iter().next()?;
    selected
        .children()
        .iter()
        .map(|e| composed(&e.text("AXFilename")))
        .find(|n| !n.is_empty())
}

pub fn cancel_file_panel(app: &Element) {
    for _ in 0..3 {
        let Some(panel) = file_panel(app) else {
            return;
        };
        let cancel = search::descendant(&panel, 4, |e| {
            e.role() == "AXButton" && ["Cancel", "Annuler"].contains(&e.title().as_str())
        });
        if let Some(button) = cancel {
            button.press();
        }
        pause(400);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_steps_go_from_the_sidebar_place_to_the_file() {
        assert_eq!(
            panel_steps("/a/Desktop", "/a/Desktop/Songs/New", "x.mid"),
            ["Songs", "New", "x.mid"]
        );
        assert_eq!(panel_steps("/a/Desktop", "/a/Desktop", "x.mid"), ["x.mid"]);
        assert_eq!(panel_steps("/\u{e9}t", "/\u{e8}t/b", "x"), ["b", "x"]);
    }

    #[test]
    fn panel_reachable_folders() {
        let home = "/home/someone";
        assert!(panel_reachable("/home/someone/Music/Stems", home));
        assert!(panel_reachable("/Volumes/Disk/Stems", home));
        assert!(!panel_reachable("/home/someone/Library/Caches/x", home));
        assert!(!panel_reachable("/home/someone/.hidden/x", home));
        assert!(!panel_reachable("/private/tmp/x", home));
    }

    #[test]
    fn project_packages_lose_their_extension_in_the_panel() {
        assert!(same_filename("Song", "Song.logicx"));
        assert!(same_filename("a.wav", "a.wav"));
        assert!(!same_filename("a", "a.wav"));
        assert!(!same_filename("", ".logicx"));
    }
}
