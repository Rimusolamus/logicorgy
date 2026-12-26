//! The table of commands: what `help` tells, and the rules applied before a command runs.

use crate::macos::presence;
use crate::shared::params;
use crate::shared::reply::{fail, Object, Reply};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

pub struct Spec {
    pub name: String,
    pub domain: String,
    pub summary: String,
    pub usage: String,
    pub operations: Vec<String>,
    pub changes: bool,
    pub needs_confirmed: bool,
    /// It opens a Logic menu, which would capture the user's typing.
    pub quiet: bool,
    pub confirm: Confirm,
}

pub enum Confirm {
    /// It only reads, or it checks its own writes.
    InCommand,
    Always,
    /// When one of these parameters is given; without them it reads.
    WhenGiven(Vec<String>),
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

pub static COMMANDS: LazyLock<Vec<Spec>> = LazyLock::new(|| {
    let table: Vec<Value> = serde_json::from_str(include_str!("../../assets/commands.json"))
        .expect("embedded JSON is valid");
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    table
        .iter()
        .map(|c| Spec {
            name: text(&c["name"]),
            domain: text(&c["domain"]),
            summary: text(&c["summary"]),
            usage: text(&c["usage"]),
            operations: strings(&c["operations"]),
            changes: c["changes"] == true,
            needs_confirmed: c["needs_confirmed"] == true,
            quiet: c["quiet"] == true,
            confirm: match &c["confirm"] {
                Value::String(_) => Confirm::Always,
                keys @ Value::Array(_) => Confirm::WhenGiven(strings(keys)),
                _ => Confirm::InCommand,
            },
        })
        .collect()
});

/// `presets` is the former name of `preset_menu`.
pub fn find(name: &str) -> Option<&'static Spec> {
    let name = if name == "presets" {
        "preset_menu"
    } else {
        name
    };
    COMMANDS.iter().find(|c| c.name == name)
}

impl Spec {
    pub fn refuse_unconfirmed(&self, p: &Object) -> Result<(), Reply> {
        if params::confirmed(p) {
            return Ok(());
        }
        let given = match &self.confirm {
            Confirm::InCommand => return Ok(()),
            Confirm::Always => String::new(),
            Confirm::WhenGiven(keys) => {
                let given: Vec<&str> = keys
                    .iter()
                    .filter(|k| p.contains_key(*k))
                    .map(String::as_str)
                    .collect();
                if given.is_empty() {
                    return Ok(());
                }
                format!(" with {}", given.join(", "))
            }
        };
        Err(fail(
            "confirmation_required",
            format!(
                "{}{given} changes the project: call again with confirmed: true (a real JSON true)",
                self.name
            ),
        ))
    }

    pub fn wait_for_quiet_keyboard(&self) -> Result<(), Reply> {
        if !self.quiet || presence::keyboard_is_quiet() {
            return Ok(());
        }
        Err(fail("user_busy", format!("the user has been typing for 90 s: {} opens a Logic menu, which would capture the keyboard. Nothing was done.", self.name)))
    }
}

pub const DOMAINS: [(&str, &str); 7] = [
    ("start", "Start here"),
    ("transport", "Transport, time and view"),
    ("tracks", "Tracks and regions"),
    ("mixer", "Mixer and routing"),
    ("plugins", "Plug-ins"),
    ("files", "Import, bounce, export"),
    ("menus", "Any menu, dialog, key command, gesture"),
];

static SYNONYMS: LazyLock<HashMap<String, Vec<String>>> = LazyLock::new(|| {
    serde_json::from_str::<HashMap<String, Value>>(include_str!("../../assets/synonyms.json"))
        .expect("embedded JSON is valid")
        .into_iter()
        .map(|(k, v)| (k, strings(&v)))
        .collect()
});

pub fn suggestions(typed: &str) -> Vec<String> {
    let length = typed.chars().count();
    if length < 3 {
        return Vec::new();
    }
    let parts: Vec<&str> = typed.split('_').collect();
    let mut scored: HashMap<&str, usize> = HashMap::new();
    let mut propose = |name: &'static str, score: usize| {
        let best = scored.entry(name).or_insert(9);
        *best = score.min(*best);
    };
    for word in std::iter::once(&typed).chain(&parts) {
        for name in SYNONYMS
            .get(*word)
            .into_iter()
            .flatten()
            .filter_map(|n| find(n))
        {
            propose(&name.name, 0);
        }
    }
    for spec in COMMANDS.iter() {
        let distance = edit_distance(typed, &spec.name);
        if distance
            <= if length.min(spec.name.len()) >= 5 {
                2
            } else {
                1
            }
        {
            propose(&spec.name, distance);
        }
        if length >= 4 && spec.name.starts_with(typed) {
            propose(&spec.name, 1);
        }
        if parts
            .iter()
            .any(|p| p.chars().count() >= 5 && spec.name.split('_').any(|n| n == *p))
        {
            propose(&spec.name, 2);
        }
    }
    let mut ranked: Vec<(usize, &str)> = scored.into_iter().map(|(n, s)| (s, n)).collect();
    ranked.sort();
    ranked
        .into_iter()
        .take(5)
        .map(|(_, n)| n.to_string())
        .collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let keep = row[j + 1];
            row[j + 1] = if x == *y {
                previous
            } else {
                previous.min(keep).min(row[j]) + 1
            };
            previous = keep;
        }
    }
    row[b.len()]
}

pub fn unknown_command(typed: &str, prefix: &str) -> Reply {
    let close = suggestions(&typed.to_lowercase());
    let hint = if close.is_empty() {
        String::new()
    } else {
        format!(" Did you mean: {}?", close.join(", "))
    };
    fail(
        "unknown_command",
        format!("{prefix}no command named '{typed}'.{hint}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::reply::object;
    use serde_json::json;

    #[test]
    fn the_table_is_whole() {
        assert_eq!(COMMANDS.len(), 91);
        assert!(COMMANDS
            .iter()
            .all(|c| !c.summary.is_empty() && !c.usage.is_empty()));
        assert_eq!(find("presets").unwrap().name, "preset_menu");
    }

    #[test]
    fn confirmations() {
        let p = |v: Value| v.as_object().unwrap().clone();
        assert!(find("set")
            .unwrap()
            .refuse_unconfirmed(&p(json!({})))
            .is_err());
        assert!(find("mute")
            .unwrap()
            .refuse_unconfirmed(&p(json!({"track": 1})))
            .is_ok());
        assert!(find("mute")
            .unwrap()
            .refuse_unconfirmed(&p(json!({"on": true})))
            .is_err());
        assert!(find("mute")
            .unwrap()
            .refuse_unconfirmed(&p(json!({"on": true, "confirmed": true})))
            .is_ok());
    }

    #[test]
    fn close_names_are_suggested() {
        assert_eq!(suggestions("bounse"), ["bounce", "mouse"]);
        assert_eq!(suggestions("volume"), ["fader"]);
        assert!(suggestions("xy").is_empty());
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn write_aliases_need_confirmation() {
        for (command, p) in [
            ("mute", json!({"strip": "X", "enabled": true})),
            ("arm", json!({"track": 0, "enabled": true})),
            ("solo", json!({"strip": "X", "enabled": false})),
            ("input_monitoring", json!({"track": 0, "enabled": true})),
            (
                "sidechain",
                json!({"track": 0, "slot": 0, "source": "Bus > Bus 3"}),
            ),
        ] {
            let refusal = find(command)
                .unwrap()
                .refuse_unconfirmed(&object(p))
                .unwrap_err();
            assert_eq!(refusal.body["error"], "confirmation_required", "{command}");
        }
    }

    #[test]
    fn operations_cover_every_action_the_usage_names() {
        let mut checked = 0;
        for c in COMMANDS.iter() {
            // action: 'a' | 'b' | 'c'
            let mut named: Vec<&str> = Vec::new();
            for after in c.usage.split("action").skip(1) {
                let after = after.strip_prefix('?').unwrap_or(after);
                let Some(mut list) = after.strip_prefix(':').map(str::trim_start) else {
                    continue;
                };
                while let Some((word, rest)) =
                    list.strip_prefix('\'').and_then(|l| l.split_once('\''))
                {
                    named.push(word);
                    list = rest.trim_start().trim_start_matches('|').trim_start();
                }
            }
            for word in &named {
                // A reading is declared under its name or counted with the writing.
                let declared = c.operations.iter().any(|o| o == word);
                let is_reading = ["list", "plan", "read"].contains(word);
                assert!(declared || is_reading, "{}: {word}", c.name);
            }
            checked += usize::from(!named.is_empty());
        }
        assert!(checked > 8);
    }

    #[test]
    fn the_usage_names_every_parameter() {
        let spec = find("import_stems").unwrap();
        assert!(spec.changes);
        for word in [
            "path",
            "paths",
            "into",
            "bar",
            "bpm",
            "tempo",
            "analysis",
            "beats",
            "sections",
            "markers",
            "time_signature",
            "key",
            "dry_run",
            "max_seconds",
        ] {
            let given = Object::from_iter([(word.to_string(), Value::Bool(true))]);
            assert!(params::unknown(&given, &spec.usage).is_empty(), "{word}");
        }
        assert_eq!(suggestions("suno")[0], "import_stems");
    }
}
