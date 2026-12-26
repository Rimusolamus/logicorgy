//! key_command: a shortcut sent to the Logic process ONLY.

use crate::logic::focus::key_focus_area;
use crate::logic::menu_inventory::{index, CommandEntry};
use crate::logic::menu_risk::{MenuOrigin, MenuRisk};
use crate::logic::{app, dialogs, front, menu_risk, windows};
use crate::macos::ax::Element;
use crate::macos::keyboard::{layout_characters, post_shortcut};
use crate::macos::presence;
use crate::macos::system::pause;
use crate::shared::reply::{base, fail, ok, put, Object, Outcome};
use crate::shared::{params, text};
use std::collections::BTreeSet;

/// Sent by our OWN commands although their name would refuse them to a free `key_command`: the dedicated command reads the
/// result back, and has given the keyboard to the Tracks area first (the same key means something else elsewhere).
const INTERNAL: [&str; 2] = ["toggle track record enable", "toggle autopunch mode"];

const ALLOWED_STARTS: &[&str] = &[
    "show",
    "hide",
    "toggle",
    "open",
    "zoom",
    "go to",
    "scroll",
    "select",
    "deselect",
    "next",
    "previous",
    "play",
    "stop",
    "pause",
    "rewind",
    "forward",
    "fast",
    "set locators",
    "set rounded locators",
    "move locators",
    "swap",
    "catch",
    "cycle",
    "page",
    "unsolo",
    "solo",
    "mute",
];

const BANNED: &[&str] = &[
    "screenset",
    "quit",
    "close",
    "delete",
    "record",
    "save",
    "bounce",
    "export",
    "import",
    "revert",
    "new ",
    "print",
    "purchase",
    "share",
    "clear",
    "remove",
    "discard",
    "erase",
    "reset",
    "cut",
    "merge",
    "trim",
    "flatten",
    "replace",
    "initialize",
    "power",
    "capture",
    "silence",
    "normalize",
    "crop",
    "store",
    "punch",
    "paste",
    "insert",
    "create",
    "convert",
    "split",
    "join",
    "quantize",
    "transpose",
    "nudge",
    "repeat",
    "duplicate",
    "copy",
    "rename",
    "lock",
    "freeze",
    "tool",
];

/// Their keys only count while their own window is open.
const OWN_WINDOW: [&str; 2] = ["tool menu", "step input keyboard"];

/// Logic chooses a key's command by the area that has the focus, so a name is not enough: only display, navigation,
/// selection and transport commands pass, without any word of action.
fn refusal(e: &CommandEntry, trusted: bool) -> Option<String> {
    let name = e.path.to_lowercase();
    if trusted && INTERNAL.contains(&name.as_str()) {
        return None;
    }
    let group = e.group().to_lowercase();
    if group.contains("tool menu") || group.contains("step input") {
        return Some("its group only applies while its own window is open".into());
    }
    if let Some(word) = BANNED.iter().find(|w| name.contains(**w)) {
        return Some(format!("its name contains '{}'", word.trim()));
    }
    if let MenuRisk::Forbidden(why) = menu_risk::menu_risk(&[e.path.as_str()], MenuOrigin::Bar) {
        return Some(why.to_string());
    }
    if !ALLOWED_STARTS.iter().any(|s| name.starts_with(s)) {
        return Some(
            "only display, navigation, selection and transport commands are sent as keys".into(),
        );
    }
    None
}

fn named_key(key: &str) -> Option<u16> {
    Some(match key {
        "˽" => 49,
        "↩" => 36,
        "⌅" => 76,
        "⌫" => 51,
        "⌦" => 117,
        "⇥" => 48,
        "←" => 123,
        "→" => 124,
        "↓" => 125,
        "↑" => 126,
        "⇞" => 116,
        "⇟" => 121,
        "⤒" => 115,
        "⤓" => 119,
        "⎋" => 53,
        _ => return None,
    })
}

/// Digits shown as they are belong to the numeric keypad: the top row shows its keyboard's character ("&" for the key 1 of
/// a French keyboard).
fn keypad_key(key: &str) -> Option<u16> {
    Some(match key {
        "0" => 82,
        "1" => 83,
        "2" => 84,
        "3" => 85,
        "4" => 86,
        "5" => 87,
        "6" => 88,
        "7" => 89,
        "8" => 91,
        "9" => 92,
        "*" => 67,
        "+" => 69,
        "/" => 75,
        "-" => 78,
        "=" => 81,
        _ => return None,
    })
}

const CONTROL: u64 = 0x4_0000;
const OPTION: u64 = 0x8_0000;
const SHIFT: u64 = 0x2_0000;
const COMMAND: u64 = 0x10_0000;

fn parse_shortcut(shortcut: &str) -> (u64, String) {
    let (mut flags, mut key) = (0, String::new());
    for c in shortcut.chars() {
        match c {
            '⌃' => flags |= CONTROL,
            '⌥' => flags |= OPTION,
            '⇧' => flags |= SHIFT,
            '⌘' => flags |= COMMAND,
            _ => key.push(c),
        }
    }
    (flags, key)
}

/// The key code and where it was found. Logic binds its shortcuts to the POSITION of the key and shows the character that
/// key gives with the current layout ("!" = the US "/" key on a French keyboard).
fn key_code(key: &str, shortcut: &str, layout: &[(u16, String)]) -> Outcome<(u16, &'static str)> {
    if let Some(code) = named_key(key) {
        return Ok((code, "named key"));
    }
    if key.chars().count() == 1 {
        let wanted = key.to_lowercase();
        let codes: Vec<u16> = layout
            .iter()
            .filter(|(_, c)| c.to_lowercase() == wanted)
            .map(|(code, _)| *code)
            .collect();
        match (&codes[..], keypad_key(key)) {
            ([_], Some(_)) => return Err(fail("key_ambiguous", format!("the character '{key}' is printed both by a main-block key and by the numeric keypad with this keyboard layout: the key cannot be told apart, nothing sent. Use the menu item instead."))),
            ([code], None) => return Ok((*code, "keyboard layout")),
            ([], Some(pad)) => return Ok((pad, "numeric keypad")),
            _ => {}
        }
    }
    Err(fail("key_not_mapped", format!("the key '{key}' of shortcut '{shortcut}' could not be mapped to a key code with the current keyboard layout: use the menu item instead")))
}

pub fn choose<'a>(
    entries: &'a [CommandEntry],
    name: &str,
    group: &str,
    trusted: bool,
) -> Outcome<(&'a CommandEntry, Vec<&'a CommandEntry>)> {
    let keys = || entries.iter().filter(|e| e.is_key_command());
    let matches: Vec<&CommandEntry> = keys()
        .filter(|e| {
            text::canon(&e.path) == text::canon(name)
                && e.place.to_lowercase().contains(&group.to_lowercase())
        })
        .collect();
    if matches.is_empty() {
        let place = if group.is_empty() {
            String::new()
        } else {
            format!(" in group '{group}'")
        };
        return Err(fail("command_not_found", format!("no key command named '{name}'{place}: search with find {{query, kind: 'key_command'}}")));
    }
    let with_key: Vec<&CommandEntry> = matches
        .into_iter()
        .filter(|e| !e.shortcut.is_empty())
        .collect();
    let Some(&entry) = with_key.first() else {
        return Err(fail("no_shortcut", format!("'{name}' has no key assigned in Logic's key commands: use its menu item instead (find {{query}}) or assign a key in Logic")));
    };
    let shortcuts: BTreeSet<&str> = with_key.iter().map(|e| e.shortcut.as_str()).collect();
    if shortcuts.len() > 1 {
        let all: Vec<String> = with_key
            .iter()
            .map(|e| format!("{} = {}", e.group(), e.shortcut))
            .collect();
        return Err(fail(
            "command_ambiguous",
            format!(
                "'{name}' exists in several groups with different keys: add group. {}",
                all.join(" | ")
            ),
        ));
    }
    if let Some(why) = refusal(entry, trusted) {
        return Err(fail("forbidden_item", format!("'{}' is not sent as a key command by this tool ({why}): use its menu item with `menu`, or the dedicated command", entry.path)));
    }
    let same_key: Vec<&CommandEntry> = keys()
        .filter(|e| {
            e.shortcut == entry.shortcut && !(e.path == entry.path && e.place == entry.place)
        })
        .collect();
    if let Some(twin) = same_key.iter().find(|e| e.place == entry.place) {
        return Err(fail("key_ambiguous", format!("in the same group, '{}' shows the same shortcut '{}' (two different keys print the same character): the key cannot be told apart, nothing sent", twin.path, entry.shortcut)));
    }
    let risky = same_key.iter().find(|e| {
        let group = e.group().to_lowercase();
        !trusted && !OWN_WINDOW.iter().any(|w| group.contains(w)) && refusal(e, trusted).is_some()
    });
    if let Some(risky) = risky {
        return Err(fail("forbidden_item", format!("the same key '{}' also means '{}' ({}) when another area of Logic has the focus: it is not sent. Use the menu item of '{}' instead.", entry.shortcut, risky.path, risky.group(), entry.path)));
    }
    Ok((entry, same_key))
}

/// `trusted`: called by one of our commands, which has already given the keyboard to the Tracks area.
pub fn key_command_command(app: &Element, p: &Object, trusted: bool) -> Outcome {
    let name = params::text(p, &["name"]);
    if name.is_empty() {
        return Err(fail("invalid_params", "key_command requires name: the exact name of a Logic key command that HAS a shortcut (search with find {query, kind: 'key_command'}), optional group ('Global Commands', 'Main Window Tracks'…) when several share the name; confirmed: true. Logic is brought to the front and the key goes to the Logic process only. LAST RESORT: prefer `menu` when the command has a menu item."));
    }
    let (entry, same_key) = choose(index(), &name, &params::text(p, &["group"]), trusted)?;
    let (flags, key) = parse_shortcut(&entry.shortcut);
    let (code, source) = key_code(&key, &entry.shortcut, &layout_characters())?;
    let mut o = base("key_command");
    put(&mut o, "name", entry.path.as_str());
    put(&mut o, "group", entry.group());
    put(&mut o, "shortcut", entry.shortcut.as_str());
    put(&mut o, "key_code", code);
    put(&mut o, "key_source", source);
    if !same_key.is_empty() {
        let elsewhere: Vec<String> = same_key
            .iter()
            .take(8)
            .map(|e| format!("{} ({})", e.path, e.group()))
            .collect();
        put(&mut o, "same_key_elsewhere", elsewhere);
    }
    if !params::confirmed(p) {
        put(&mut o, "verified", false);
        put(&mut o, "hint", "nothing sent: call again with confirmed: true. A key command acts on the area of Logic that has the focus (see same_key_elsewhere).");
        return Ok(ok(o));
    }
    if presence::user_busy(45.0) {
        return Err(fail("user_busy", "the user is typing or clicking: Logic is not brought to the front now. Try again in a moment."));
    }
    let Some(pid) = app.pid() else {
        return Err(fail(
            "logic_not_running",
            "Logic's process id is not readable",
        ));
    };
    if !presence::idle(0.6) {
        return Err(fail(
            "user_busy",
            "the user is holding a key or moving the mouse: nothing sent",
        ));
    }
    let previous = front::active_pid(app, pid);
    let result = send(app, pid, entry, (code, flags), trusted, o);
    front::give_front_back(previous, pid);
    result
}

fn send(
    app: &Element,
    pid: i32,
    entry: &CommandEntry,
    (code, flags): (u16, u64),
    trusted: bool,
    mut o: Object,
) -> Outcome {
    if !app::focus(app) {
        return Err(fail(
            "focus_failed",
            "Logic could not be brought to the front",
        ));
    }
    pause(350);
    if !front::logic_is_active(app, pid) {
        return Err(fail(
            "focus_failed",
            "Logic is not the active app: nothing sent",
        ));
    }
    let before = windows::window_titles(app);
    let sheets_before = dialogs::sheets(app).len();
    let window = app
        .element("AXFocusedWindow")
        .map(|w| w.title())
        .unwrap_or_default();
    put(&mut o, "focused_window", window);
    // Last checks just before sending: the user took nothing back meanwhile, and coming to the front did not move the focus.
    if !presence::idle(0.6) {
        return Err(fail(
            "user_busy",
            "the user typed or moved the mouse while Logic came to the front: nothing sent",
        ));
    }
    if trusted && key_focus_area(app) != "Tracks" {
        return Err(fail("focus_failed", format!("the keyboard focus is not in the Tracks area after Logic came to the front: '{}' was not sent", entry.path)));
    }
    post_shortcut(pid, code, flags);
    pause(450);
    o.extend(dialogs::ui_changes(app, &before, sheets_before));
    put(&mut o, "verified", false);
    put(&mut o, "note", "key SENT to Logic; its effect is not read back by this command: read the state (cycle {}, select {}, dialog {}, panel…) to confirm");
    Ok(ok(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_split() {
        assert_eq!(parse_shortcut("⌃⌥⇧⌘K").0, 0x1E_0000);
        assert_eq!(parse_shortcut("⌥⌘→"), (OPTION | COMMAND, "→".into()));
    }

    #[test]
    fn a_character_of_two_keys_is_not_sent() {
        let layout = [
            (44, "!".to_string()),
            (27, "-".to_string()),
            (18, "&".to_string()),
        ];
        let code = |key: &str| {
            key_code(key, key, &layout).map_err(|r| r.body["error"].as_str().unwrap().to_string())
        };
        assert_eq!(code("!"), Ok((44, "keyboard layout")));
        assert_eq!(code("→"), Ok((124, "named key")));
        assert_eq!(code("5"), Ok((87, "numeric keypad")));
        assert_eq!(code("-"), Err("key_ambiguous".into()));
        assert_eq!(code("é"), Err("key_not_mapped".into()));
    }

    fn entry(group: &str, path: &str, shortcut: &str) -> CommandEntry {
        CommandEntry {
            place: format!("Key Commands / {group}"),
            path: path.into(),
            shortcut: shortcut.into(),
        }
    }

    #[test]
    fn only_harmless_commands_are_sent() {
        let error = |entries: &[CommandEntry], name: &str, trusted: bool| {
            choose(entries, name, "", trusted)
                .err()
                .map(|r| r.body["error"].as_str().unwrap().to_string())
        };
        let entries = [
            entry("Global Commands", "Show/Hide Mixer", "X"),
            entry("Global Commands", "Toggle Track Record Enable", "⌃R"),
            entry("Global Commands", "Delete", "⌫"),
            entry("Global Commands", "Zoom In", "Z"),
            entry("Piano Roll", "Quantize", "Z"),
            entry("Global Commands", "Hide All", ""),
        ];
        assert_eq!(error(&entries, "Show/Hide Mixer", false), None);
        assert_eq!(
            error(&entries, "Toggle Track Record Enable", false),
            Some("forbidden_item".into())
        );
        assert_eq!(error(&entries, "Toggle Track Record Enable", true), None);
        assert_eq!(
            error(&entries, "Delete", true),
            Some("forbidden_item".into())
        );
        assert_eq!(
            error(&entries, "Zoom In", false),
            Some("forbidden_item".into())
        );
        assert_eq!(
            error(&entries, "Hide All", false),
            Some("no_shortcut".into())
        );
        assert_eq!(
            error(&entries, "Nothing", false),
            Some("command_not_found".into())
        );
    }
}
