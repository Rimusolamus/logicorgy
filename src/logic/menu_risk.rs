use crate::shared::text::canon;
use std::borrow::Borrow;

#[derive(Debug, Clone, PartialEq)]
pub enum MenuRisk {
    Free,
    Confirm,
    Forbidden(String),
}

pub const FORBIDDEN_FRAGMENTS: &[(&str, &str)] = &[
    (
        "reset all settings",
        "resets Logic's settings, control bar and inspectors",
    ),
    (
        "initialize all key commands",
        "overwrites the key command set",
    ),
    ("initialize selection", "overwrites key commands"),
    ("initialize unused", "overwrites key commands"),
    ("import key commands", "overwrites key commands"),
    ("merge key commands", "changes the key command set"),
    ("quit logic pro", "quits Logic"),
    ("force quit", "quits an app"),
    ("manage subscriptions", "account action"),
    ("sound library", "downloads content: the user's decision"),
    ("download", "downloads content: the user's decision"),
    ("provide logic pro feedback", "sends data outside"),
    (
        "privacy & analytics",
        "privacy setting: the user's decision",
    ),
    ("mail…", "sends data outside"),
    ("airdrop…", "sends data outside"),
    ("song to ", "sends data outside"),
    ("project to garageband", "sends data outside"),
    ("clean up…", "deletes project files: to be done by the user"),
    ("delete undo history", "removes every undo step"),
    ("delete files", "deletes audio files"),
    ("optimize file", "rewrites audio files, irreversible"),
    ("revert to backup", "not undoable"),
    ("move file out of project", "moves audio files"),
    ("rebuild defaults", "resets control surface support"),
    ("reset all warnings", "resets notifications"),
    ("create support profile", "collects system data for Apple"),
    ("learn about", "opens a web page"),
    (
        "key commands > presets",
        "replaces the whole key command set",
    ),
    ("delete mixer undo history", "removes every mixer undo step"),
];

/// On top of the forbidden list: a dialog that speaks of these is left to the user.
pub const FORBIDDEN_DIALOG_PHRASES: &[&str] = &[
    "trash",
    "purchase",
    "subscription",
    "password",
    "sign in",
    "apple account",
    "icloud",
    "permanently",
];

const FREE_PREFIXES: &[&str] = &[
    "show ",
    "hide ",
    "select ",
    "deselect",
    "invert selection",
    "go to",
    "scroll",
    "zoom",
    "catch ",
];

const DESTRUCTIVE_WORDS: &[&str] = &[
    "delete",
    "remove",
    "replace",
    "revert",
    "reset",
    "close",
    "consolidate",
    "in place",
    "flatten",
    "unpack",
    "clear",
    "erase",
    "strip silence",
    "initialize",
    "discard",
];

#[derive(Debug, Clone, PartialEq)]
pub enum MenuOrigin {
    Bar,
    Local { menu: String, window: String },
    Context,
}

/// In a local View menu, these start an action, not a mere display ("Delete Selected Audio File Groups", "Create Group…").
const ACTION_PREFIXES: &[&str] = &[
    "create", "delete", "group", "new", "add", "remove", "import", "export", "save", "rename",
    "sort", "ungroup",
];

/// The only items allowed in the Key Commands window: the others overwrite or reset the shortcuts.
const KEY_COMMANDS_ALLOWED: &[&str] = &[
    "copy key commands to clipboard",
    "expand all",
    "collapse all",
    "scroll to selection",
];

pub fn menu_risk(path: &[impl AsRef<str>], origin: impl Borrow<MenuOrigin>) -> MenuRisk {
    let forbidden = |why: &str| MenuRisk::Forbidden(why.into());
    let free_if = |free: bool| {
        if free {
            MenuRisk::Free
        } else {
            MenuRisk::Confirm
        }
    };
    let segs: Vec<String> = path.iter().map(|s| canon(s.as_ref())).collect();
    let Some(last) = segs.last().filter(|l| !l.is_empty()) else {
        return forbidden("empty path");
    };
    let origin = origin.borrow();
    let mut context: Vec<String> = Vec::new();
    match origin {
        MenuOrigin::Bar => {
            if segs[0].is_empty() || segs[0] == "apple" {
                return forbidden("the Apple menu is outside Logic");
            }
        }
        MenuOrigin::Local { menu, window } => {
            context = vec![canon(window), canon(menu)];
            if context[0].contains("key command") {
                return if KEY_COMMANDS_ALLOWED.contains(&last.as_str()) {
                    MenuRisk::Free
                } else {
                    forbidden("in the Key Commands window only Copy to Clipboard, Expand All, Collapse All and Scroll to Selection are allowed")
                };
            }
        }
        MenuOrigin::Context => context.push("context".into()),
    }
    if segs.iter().any(|s| s == "services") {
        return forbidden("the Services menu runs actions of other apps");
    }
    context.extend(segs.iter().cloned());
    let joined = context.join(" > ");
    if let Some((_, why)) = FORBIDDEN_FRAGMENTS.iter().find(|(f, _)| joined.contains(f)) {
        return forbidden(why);
    }
    if DESTRUCTIVE_WORDS.iter().any(|w| last.contains(w)) {
        return MenuRisk::Confirm;
    }
    let free_by_prefix = FREE_PREFIXES.iter().any(|x| last.starts_with(x));
    match origin {
        MenuOrigin::Bar => {
            let top = segs[0].as_str();
            free_if(
                top == "view"
                    || top == "window"
                    || free_by_prefix
                        && ["file", "edit", "track", "navigate", "record", "mix"].contains(&top),
            )
        }
        MenuOrigin::Local { menu, .. } if canon(menu) == "view" => {
            free_if(!ACTION_PREFIXES.iter().any(|x| last.starts_with(x)))
        }
        _ => free_if(free_by_prefix),
    }
}

pub fn is_destructive(path: &[impl AsRef<str>]) -> bool {
    let last = path.last().map(|l| canon(l.as_ref())).unwrap_or_default();
    DESTRUCTIVE_WORDS.iter().any(|w| last.contains(w))
}

pub const DESTRUCTIVE_NOTE: &str =
    " (DESTRUCTIVE: back up the project first unless it is a test project)";

pub fn never_pressed(path: &[impl AsRef<str>], why: &str) -> String {
    format!(
        "'{}' is never pressed by this tool ({why}).",
        joined_path(path)
    )
}

pub fn joined_path(path: &[impl AsRef<str>]) -> String {
    path.iter()
        .map(|s| s.as_ref())
        .collect::<Vec<_>>()
        .join(" > ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_forbidden(path: &[&str], origin: MenuOrigin) -> bool {
        matches!(menu_risk(path, origin), MenuRisk::Forbidden(_))
    }

    #[test]
    fn menu_bar_risks() {
        let bar = |path: &[&str]| menu_risk(path, MenuOrigin::Bar);
        assert_eq!(bar(&["View", "Show Mixer"]), MenuRisk::Free);
        assert_eq!(bar(&["Edit", "Select All Tracks"]), MenuRisk::Free);
        assert_eq!(bar(&["Edit", "Undo"]), MenuRisk::Confirm);
        assert_eq!(bar(&["Window", "Close Window"]), MenuRisk::Confirm);
        assert_eq!(bar(&["Logic Pro", "Hide Logic Pro"]), MenuRisk::Confirm);
        assert!(is_forbidden(&["Apple", "Sleep"], MenuOrigin::Bar));
        assert!(is_forbidden(&[], MenuOrigin::Bar));
        assert!(is_forbidden(
            &["Logic Pro", "Quit Logic Pro"],
            MenuOrigin::Bar
        ));
        assert!(is_forbidden(
            &["Logic Pro", "Services", "Anything"],
            MenuOrigin::Bar
        ));
        assert!(is_forbidden(
            &["Logic Pro", "Key Commands", "Presets", "U.S."],
            MenuOrigin::Bar
        ));
        assert!(is_forbidden(
            &["File", "Project Management", "Clean Up..."],
            MenuOrigin::Bar
        ));
    }

    fn local(menu: &str, window: &str) -> MenuOrigin {
        MenuOrigin::Local {
            menu: menu.into(),
            window: window.into(),
        }
    }

    #[test]
    fn local_and_context_menu_risks() {
        assert_eq!(
            menu_risk(&["Link"], local("View", "Song - Tracks")),
            MenuRisk::Free
        );
        assert_eq!(
            menu_risk(&["Create Group…"], local("View", "Project Audio")),
            MenuRisk::Confirm
        );
        assert_eq!(
            menu_risk(&["Select", "Deselect All"], local("Edit", "Song - Tracks")),
            MenuRisk::Free
        );
        assert_eq!(
            menu_risk(&["Expand All"], local("Options", "Key Commands")),
            MenuRisk::Free
        );
        assert!(is_forbidden(&["Paste"], local("Options", "Key Commands")));
        assert_eq!(
            menu_risk(&["Rename"], MenuOrigin::Context),
            MenuRisk::Confirm
        );
        assert!(is_destructive(&["Processing", "Bounce in Place…"]));
        assert!(!is_destructive(&["Select All"]));
    }
}
