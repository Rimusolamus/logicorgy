use crate::shared::places;
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub struct CommandEntry {
    pub place: String,
    pub path: String,
    pub shortcut: String,
}

const KEY_COMMANDS: &str = "Key Commands";

impl CommandEntry {
    /// The shipped inventory has English keys, the workshop's one French keys: both are read.
    fn read(row: &Value) -> CommandEntry {
        let text = |keys: [&str; 2]| {
            keys.iter()
                .find_map(|k| row.get(k)?.as_str())
                .unwrap_or("")
                .to_string()
        };
        CommandEntry {
            place: text(["place", "lieu"]),
            path: text(["path", "chemin"]),
            shortcut: text(["shortcut", "raccourci"]),
        }
    }

    pub fn is_key_command(&self) -> bool {
        self.place.starts_with(KEY_COMMANDS)
    }

    pub fn group(&self) -> String {
        self.place.replace("Key Commands / ", "")
    }
}

/// Read once; tried again as long as the file is missing.
pub fn index() -> &'static [CommandEntry] {
    static INDEX: OnceLock<Vec<CommandEntry>> = OnceLock::new();
    if let Some(entries) = INDEX.get() {
        return entries;
    }
    let rows: Option<Vec<Value>> = std::fs::read(places::menus_index())
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok());
    match rows {
        Some(rows) => INDEX.get_or_init(|| rows.iter().map(CommandEntry::read).collect()),
        None => &[],
    }
}

pub fn command_index() -> Vec<CommandEntry> {
    index().to_vec()
}

/// Matches in the NAME come before those that only come from the place.
pub fn search<'a>(entries: &'a [CommandEntry], query: &str, kind: &str) -> Vec<&'a CommandEntry> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split(' ').filter(|w| !w.is_empty()).collect();
    let (mut in_name, mut in_place) = (Vec::new(), Vec::new());
    for e in entries {
        if kind == "menu" && e.is_key_command() || kind == "key_command" && !e.is_key_command() {
            continue;
        }
        let name = e.path.to_lowercase();
        if words.iter().all(|w| name.contains(w)) {
            in_name.push(e);
            continue;
        }
        let both = format!("{name} {}", e.place.to_lowercase());
        if words.iter().all(|w| both.contains(w)) {
            in_place.push(e);
        }
    }
    in_name.extend(in_place);
    in_name
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_sets_of_keys_are_read() {
        let shipped = CommandEntry::read(
            &json!({"path": "Bounce > Project or Section…", "place": "Logic Pro menu bar / Menu bar / File menu", "shortcut": "⌘B"}),
        );
        let workshop = CommandEntry::read(
            &json!({"chemin": "Bounce > Project or Section…", "lieu": "Barre de menus", "raccourci": "⌘B"}),
        );
        assert_eq!(shipped.path, "Bounce > Project or Section…");
        assert_eq!(shipped.place, "Logic Pro menu bar / Menu bar / File menu");
        assert_eq!(shipped.shortcut, "⌘B");
        assert_eq!(workshop.path, shipped.path);
        assert_eq!(workshop.place, "Barre de menus");
        assert_eq!(workshop.shortcut, "⌘B");
        assert_eq!(CommandEntry::read(&json!({})).path, "");
    }

    fn entry(group: &str, path: &str, shortcut: &str) -> CommandEntry {
        CommandEntry {
            place: format!("Key Commands / {group}"),
            path: path.into(),
            shortcut: shortcut.into(),
        }
    }

    #[test]
    fn names_come_before_places() {
        let entries = [
            entry("Marker", "Go to Next", ""),
            entry("Global Commands", "Create Marker", "⌥'"),
            CommandEntry {
                place: "Navigate menu".into(),
                path: "Marker List".into(),
                shortcut: String::new(),
            },
        ];
        let paths = |query: &str, kind: &str| {
            search(&entries, query, kind)
                .iter()
                .map(|e| e.path.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths("MARKER", ""),
            ["Create Marker", "Marker List", "Go to Next"]
        );
        assert_eq!(paths("marker", "menu"), ["Marker List"]);
        assert_eq!(
            paths("marker", "key_command"),
            ["Create Marker", "Go to Next"]
        );
        assert!(paths("marker zebra", "").is_empty());
    }
}
