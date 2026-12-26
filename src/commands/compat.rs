//! `compat {}`: does this version of Logic still show what the commands look for? Reads only, opens no menu.
//!
//! Each Logic update can rename or move something. Every landmark says which commands rest on it, and what was found is
//! kept per Logic version, so that a new version is compared with the last one that worked.

use crate::logic::{
    app, control_bar, menu_bar, region_inspector, regions, strips, targets, tracks,
};
use crate::macos::ax::Element;
use crate::shared::reply::Object;
use crate::shared::{clock, places, reply};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
enum State {
    Found,
    Missing,
    NotChecked(&'static str),
}

struct Landmark {
    name: String,
    commands: &'static str,
    state: State,
}

const MENU_ITEMS: [(&[&str], &str); 13] = [
    (&["File", "New"], "project new"),
    (&["File", "Save"], "project save"),
    (&["File", "Save As…"], "project save_as"),
    (&["File", "Close Project"], "project close"),
    (
        &["File", "Import", "Audio File…"],
        "import_audio, import_stems",
    ),
    (&["Mix", "Create Track Automation"], "automation_points"),
    (&["Navigate", "Create Marker"], "marker create"),
    (&["Navigate", "Rename Marker"], "marker rename"),
    (&["Navigate", "Open Marker List"], "marker"),
    (
        &["Navigate", "Delete Marker at Playhead Position"],
        "marker delete",
    ),
    (&["Track", "Delete Track"], "track_delete"),
    (&["Track", "Rename Track"], "track_rename"),
    (&["Track", "Sort Tracks by"], "track_sort"),
];

const CONTROLS: [(&str, &str); 4] = [
    ("Play", "transport, goto, record"),
    ("Record", "record"),
    ("Cycle", "cycle, bounce"),
    ("Inspector", "region_get, region_set, panel"),
];

fn state(found: bool) -> State {
    if found {
        State::Found
    } else {
        State::Missing
    }
}

fn landmarks(app: &Element, main: &Element) -> Vec<Landmark> {
    let mut all = Vec::new();
    let mut add = |name: &str, commands: &'static str, state: State| {
        all.push(Landmark {
            name: name.into(),
            commands,
            state,
        });
    };
    for (path, commands) in MENU_ITEMS {
        add(
            &format!("menu {}", path.join(" > ")),
            commands,
            state(menu_bar::bar_item(app, path).is_some()),
        );
    }
    for (name, commands) in CONTROLS {
        let shown = control_bar::bar_control(main, name, &["AXCheckBox", "AXButton"]).is_some();
        add(&format!("control bar {name}"), commands, state(shown));
    }

    let headers = tracks::track_headers(main);
    let (regions, _, lanes) = regions::regions(main);
    add(
        "track headers",
        "tracks, track_select and every command that takes a track",
        state(!headers.is_empty()),
    );
    let with_tracks = |found: bool| {
        if headers.is_empty() {
            State::NotChecked("no track header was read")
        } else {
            state(found)
        }
    };
    add(
        "track lanes",
        "tracks, region commands",
        with_tracks(lanes > 0),
    );
    for (holds, commands) in [
        ("Tracks header", "track_select on a track out of view"),
        ("Tracks contents", "region_move, region_resize, mouse"),
    ] {
        let area = targets::tracks_scroll_area(holds).is_some();
        add(
            &format!("scroll area of {holds}"),
            commands,
            with_tracks(area),
        );
    }
    // Without its help text a region reads as bar 1 to 1, kind "region".
    add(
        "region position and kind",
        "tracks, region_move, region_resize, select, stem_split",
        if regions.is_empty() {
            State::NotChecked("no region in view")
        } else {
            state(
                regions
                    .iter()
                    .any(|r| r.kind != "region" && r.end_bar > r.start_bar),
            )
        },
    );

    let strips = strips::mixer_strips(app);
    let on_strips = |test: &dyn Fn(&Element) -> bool| {
        if strips.is_empty() {
            State::NotChecked("the Mixer is not shown: panel {name: 'Mixer', on: true}")
        } else {
            state(strips.iter().any(test))
        }
    };
    add(
        "strip fader",
        "fader, mixer",
        on_strips(&|s| {
            s.children()
                .iter()
                .any(|c| c.is("AXSlider", "volume fader"))
        }),
    );
    add(
        "strip insert slots",
        "insert and every plug-in command",
        on_strips(&|s| !strips::insert_slots(s).is_empty()),
    );
    add(
        "strip output slot",
        "output, mixer",
        on_strips(&|s| strips::output_button(s).is_some()),
    );
    let inspector = control_bar::bar_control(main, "Inspector", &["AXCheckBox"])
        .and_then(|b| b.flag("AXValue"))
        == Some(true);
    add(
        "Inspector",
        "region_get, region_set",
        if inspector {
            state(region_inspector::inspector_group(main).is_some())
        } else {
            State::NotChecked("the Inspector is not shown: panel {name: 'Inspector', on: true}")
        },
    );
    all
}

fn file() -> PathBuf {
    places::home().join("logic-versions.json")
}

/// {"13.0.1": {"checked": "2026-12-25 16:50:00", "found": [names], "missing": [names]}}
fn history() -> Object {
    std::fs::read_to_string(file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn names(record: &Value, key: &str) -> Vec<String> {
    record[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

/// A landmark not looked at now keeps its last state.
fn remember(history: &mut Object, version: &str, now: &[Landmark]) {
    let old = history.get(version).cloned().unwrap_or(Value::Null);
    let updated = |key: &str, wanted: State| -> Vec<String> {
        let mut list = names(&old, key);
        list.retain(|n| {
            now.iter()
                .all(|l| l.name != *n || matches!(l.state, State::NotChecked(_)))
        });
        list.extend(
            now.iter()
                .filter(|l| l.state == wanted)
                .map(|l| l.name.clone()),
        );
        list
    };
    let record = json!({
        "checked": clock::stamp(),
        "found": updated("found", State::Found),
        "missing": updated("missing", State::Missing),
    });
    history.insert(version.into(), record);
}

fn worked_on(history: &Object, version: &str, name: &str) -> Vec<String> {
    history
        .iter()
        .filter(|(v, r)| *v != version && names(r, "found").iter().any(|n| n == name))
        .map(|(v, _)| v.clone())
        .collect()
}

/// `None` when Logic is not running or its version was already checked.
pub fn unchecked_version() -> Option<String> {
    app::version().filter(|v| !history().contains_key(v))
}

pub fn check(app: &Element, main: &Element) -> Object {
    let version = app::version().unwrap_or_else(|| "unknown".into());
    let mut history = history();
    let first_time = !history.contains_key(&version);
    let all = landmarks(app, main);
    let missing: Vec<Value> = all
        .iter()
        .filter(|l| l.state == State::Missing)
        .map(|l| json!({"landmark": l.name, "commands_at_risk": l.commands, "found_on": worked_on(&history, &version, &l.name)}))
        .collect();
    let not_checked: Vec<Value> = all
        .iter()
        .filter_map(|l| match l.state {
            State::NotChecked(why) => Some(json!({"landmark": l.name, "why": why})),
            _ => None,
        })
        .collect();
    let found = all.iter().filter(|l| l.state == State::Found).count();
    remember(&mut history, &version, &all);
    let kept = std::fs::create_dir_all(places::home())
        .and_then(|()| std::fs::write(file(), Value::Object(history).to_string()));
    let mut o = reply::object(json!({
        "tool": "logic", "command": "compat", "logic_version": version, "first_check_of_this_version": first_time,
        "compatible": missing.is_empty(), "found": found, "missing": missing, "not_checked": not_checked,
        "note": "reads only: it shows that Logic still offers what the commands look for, not that each command works. The live tests do that",
    }));
    if let Err(e) = kept {
        o.insert("not_saved".into(), e.to_string().into());
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn landmark(name: &str, state: State) -> Landmark {
        Landmark {
            name: name.into(),
            commands: "",
            state,
        }
    }

    #[test]
    fn a_new_version_is_compared_with_the_old_one() {
        let mut h = Object::new();
        remember(
            &mut h,
            "13.0",
            &[landmark("a", State::Found), landmark("b", State::Found)],
        );
        remember(
            &mut h,
            "13.1",
            &[landmark("a", State::Missing), landmark("b", State::Found)],
        );
        assert_eq!(worked_on(&h, "13.1", "a"), ["13.0"]);
        assert_eq!(names(&h["13.1"], "missing"), ["a"]);
        assert!(worked_on(&h, "13.0", "a").is_empty());
    }

    #[test]
    fn what_is_out_of_view_keeps_its_last_state() {
        let mut h = Object::new();
        remember(
            &mut h,
            "13.0",
            &[landmark("a", State::Found), landmark("b", State::Missing)],
        );
        remember(
            &mut h,
            "13.0",
            &[
                landmark("a", State::NotChecked("hidden")),
                landmark("b", State::Found),
            ],
        );
        assert_eq!(names(&h["13.0"], "found"), ["a", "b"]);
        assert!(names(&h["13.0"], "missing").is_empty());
    }
}
