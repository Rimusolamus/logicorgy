use crate::catalog::registry;
use crate::shared::reply::{number, object, Object};
use serde_json::Value;
use std::collections::HashSet;

/// What a template of steps may play: only what ADDS or adjusts, never what deletes, closes a project, saves, exports or
/// presses a free menu. A template file sometimes comes from a third party: it must destroy nothing, nor disturb a track it
/// did not create. So no send, fader or pan: they write on any strip (and send with bus 'none' removes a send).
const TEMPLATE_STEP_COMMANDS: [&str; 21] = [
    "arm",
    "close",
    "cycle",
    "goto",
    "import_midi",
    "input_monitoring",
    "insert",
    "instrument",
    "library",
    "marker",
    "mixer",
    "new_tracks",
    "panel",
    "project_audit",
    "project_cleanup",
    "sequence",
    "set",
    "tempo",
    "track_select",
    "track_stack",
    "tracks",
];

const DECISION_KEYS: [&str; 3] = ["action", "step", "step_id"];

fn only_keys(p: &Object, allowed: &[&str]) -> bool {
    p.keys().all(|k| allowed.contains(&k.as_str()))
}

fn has_key(p: &Object, names: &[&str]) -> bool {
    p.keys().any(|k| names.contains(&k.to_lowercase().as_str()))
}

/// What a template may not ask, read as the command will read it (lower case, trimmed); None when the step is allowed. The
/// fields that decide the effect must be written in plain: never a variable ($created, a track's name, could be "delete").
/// With created_names or inserted it is the last check, on the parameters the command will really receive.
pub fn template_step_problem(
    name: &str,
    p: &Object,
    created_names: Option<&HashSet<String>>,
    inserted: Option<&HashSet<String>>,
    created_track: Option<i64>,
) -> Option<String> {
    if !TEMPLATE_STEP_COMMANDS.contains(&name) || registry::find(name).is_none() {
        return Some(format!(
            "'{name}' is not a command a template may run (allowed: {})",
            TEMPLATE_STEP_COMMANDS.join(", ")
        ));
    }
    for key in DECISION_KEYS {
        if word(p, key).is_some_and(|w| w.contains('$') || w == "?") {
            return Some(format!(
                "'{key}' must be a plain word in a template, not a variable"
            ));
        }
    }
    for key in p.keys() {
        if DECISION_KEYS.contains(&key.to_lowercase().as_str())
            && !DECISION_KEYS.contains(&key.as_str())
        {
            return Some(format!("the key '{key}' must be written in lower case"));
        }
    }
    match name {
        "marker" => marker_problem(p),
        "project_cleanup" => cleanup_problem(p),
        // replace swaps or removes a plug-in already in place.
        "insert" => has_key(p, &["replace"])
            .then(|| "a template may add a plug-in, not replace or remove one".into()),
        "library" => library_problem(p),
        "instrument" => instrument_problem(p, created_names),
        "arm" | "input_monitoring" => recording_problem(name, p, created_names, created_track),
        "set" => set_problem(p, inserted),
        _ => None,
    }
}

/// "?" for a number or a list: never accepted as a deciding word.
fn word(p: &Object, key: &str) -> Option<String> {
    p.get(key).map(|v| {
        v.as_str()
            .map_or_else(|| "?".into(), |t| t.trim().to_lowercase())
    })
}

fn text<'a>(p: &'a Object, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

fn int(p: &Object, key: &str) -> Option<i64> {
    p.get(key).and_then(Value::as_i64)
}

fn marker_problem(p: &Object) -> Option<String> {
    let action = word(p, "action").unwrap_or_default();
    if !["", "list", "create", "goto"].contains(&action.as_str()) {
        return Some(format!(
            "a template may only list, create or go to markers (asked: {action})"
        ));
    }
    None
}

fn cleanup_problem(p: &Object) -> Option<String> {
    let action = word(p, "action").unwrap_or_else(|| "plan".into());
    if !["", "plan", "apply"].contains(&action.as_str()) {
        return Some(format!(
            "project_cleanup in a template takes action 'plan' or 'apply' (asked: {action})"
        ));
    }
    if action == "apply" {
        let steps: Vec<String> = ["step", "step_id"]
            .into_iter()
            .filter_map(|key| word(p, key))
            .collect();
        let allowed = ["clear_solo", "clear_arm", "show_mixer"];
        if steps.is_empty() || !steps.iter().all(|s| allowed.contains(&s.as_str())) {
            return Some(
                "a template may only apply the clean-up steps clear_solo, clear_arm and show_mixer"
                    .into(),
            );
        }
    }
    None
}

fn library_problem(p: &Object) -> Option<String> {
    if has_key(p, &["scan", "save"]) {
        return Some("a template may not scan the Library or write its listing to a file".into());
    }
    if has_key(p, &["load"]) {
        return Some("a template loads a sound with instrument {name, track_name: '$created'}, not with library".into());
    }
    None
}

/// Loading a sound REPLACES the track's instrument: only on a track THIS template just created, by its NAME and nothing else.
/// A key the command does not read ("INDEX") would leave it on the selected track; number counts from 1 and would aim at the
/// neighbour.
fn instrument_problem(p: &Object, created_names: Option<&HashSet<String>>) -> Option<String> {
    if !only_keys(p, &["name", "track_name", "confirmed"]) {
        return Some(
            "instrument in a template takes only name and track_name (written exactly so)".into(),
        );
    }
    if text(p, "name").is_none_or(|n| n.is_empty() || n.contains('$')) {
        return Some(
            "instrument in a template needs name: the patch to load, in plain text".into(),
        );
    }
    let Some(target) = text(p, "track_name").filter(|t| !t.is_empty()) else {
        return Some("instrument in a template needs track_name: '$created'".into());
    };
    match created_names {
        Some(names) if !names.contains(target) => {
            return Some("instrument may only load on a track this template created".into())
        }
        None if target != "$created" => {
            return Some(
                "instrument in a template must target '$created' (a track the template created)"
                    .into(),
            )
        }
        _ => {}
    }
    None
}

/// It changes what gets recorded and heard: only on the track this template just created, by the place its own creation
/// returned ($track). only (disarms every other track), toggle and the other ways to aim are refused.
fn recording_problem(
    name: &str,
    p: &Object,
    created_names: Option<&HashSet<String>>,
    created_track: Option<i64>,
) -> Option<String> {
    if !only_keys(p, &["track_index", "strip", "on", "confirmed"]) {
        return Some(format!("{name} in a template takes only track_index: '$track', strip and on (written exactly so)"));
    }
    if p.get("on").is_some_and(|on| !on.is_boolean()) {
        return Some(format!("{name} in a template takes on: true or false"));
    }
    match (created_names, int(p, "track_index")) {
        (Some(_), Some(index)) => {
            if created_track != Some(index) {
                return Some(format!(
                    "{name} may only reach the track this template created"
                ));
            }
        }
        // The creation did not return a place: the command aims by the strip's name.
        (Some(names), None) => {
            if text(p, "track_index") != Some("$track")
                || !text(p, "strip").is_some_and(|s| names.contains(s))
            {
                return Some(format!(
                    "{name} may only reach a track this template created"
                ));
            }
        }
        (None, _) => {
            if text(p, "track_index") != Some("$track") {
                return Some(format!("{name} in a template must target track_index: '$track' (the track the template created)"));
            }
        }
    }
    None
}

/// Only the plug-ins the template just inserted: the strip and slot its own insert returned.
fn set_problem(p: &Object, inserted: Option<&HashSet<String>>) -> Option<String> {
    let mut aims: Vec<&str> = p
        .keys()
        .filter(|k| ["track", "slot"].contains(&k.to_lowercase().as_str()))
        .map(String::as_str)
        .collect();
    aims.sort_unstable();
    let others = [
        "strip",
        "index",
        "insert",
        "window",
        "plugin",
        "plugin_name",
    ];
    if has_key(p, &others) || aims != ["slot", "track"] {
        return Some("set in a template takes track: '$strip' and slot: '$slot' (written exactly so), the plug-in the template just inserted".into());
    }
    if let Some(inserted) = inserted {
        let known = int(p, "track")
            .zip(int(p, "slot"))
            .is_some_and(|(t, s)| inserted.contains(&format!("{t}:{s}")));
        if !known {
            return Some("set may only tune a plug-in this template inserted".into());
        }
    } else if text(p, "track") != Some("$strip") || text(p, "slot") != Some("$slot") {
        return Some("set in a template must target track: '$strip', slot: '$slot' (the plug-in the template just inserted)".into());
    }
    None
}

/// After these, a rank in the Mixer may be another strip (track created, stack opened, sound that replaces the plug-ins…).
pub const TEMPLATE_STEPS_THAT_MOVE_STRIPS: [&str; 9] = [
    "new_tracks",
    "sequence",
    "import_midi",
    "track_stack",
    "instrument",
    "library",
    "track_select",
    "panel",
    "project_cleanup",
];

/// After these, a place in the track list may be another track: $track is forgotten.
pub const TEMPLATE_STEPS_THAT_MOVE_TRACKS: [&str; 1] = ["track_stack"];

/// True when arm / input_monitoring aims, NOW, at a track this template created: a place is not an identity.
/// By place, the header read there bears the name of a created track. By name (place unknown), one track only bears it, else
/// the command could take an older one.
pub fn template_track_target_is_created(
    index: Option<i64>,
    strip: Option<&str>,
    created_names: &HashSet<String>,
    live_tracks: &[(i64, String)],
) -> bool {
    if let Some(index) = index {
        return live_tracks
            .iter()
            .find(|t| t.0 == index)
            .is_some_and(|t| !t.1.is_empty() && created_names.contains(&t.1));
    }
    strip.is_some_and(|s| {
        !s.is_empty()
            && created_names.contains(s)
            && live_tracks.iter().filter(|t| t.1 == s).count() == 1
    })
}

/// (strip name, plug-in name)
pub type Insert = (String, String);

pub fn template_insert_unchanged(recorded: Option<&Insert>, live: Option<&Insert>) -> bool {
    recorded.is_some_and(|r| !r.0.is_empty() && !r.1.is_empty() && live == Some(r))
}

fn template_value(any: &Value, vars: &Object) -> Value {
    match any {
        Value::String(s) => vars.get(s).cloned().unwrap_or_else(|| any.clone()),
        Value::Number(n) if !n.is_i64() => n.as_f64().map_or(Value::Null, number),
        Value::Array(a) => a.iter().map(|v| template_value(v, vars)).collect(),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.clone(), template_value(v, vars)))
            .collect(),
        other => other.clone(),
    }
}

pub fn step_command(step: &Object) -> &str {
    step.get("command").and_then(Value::as_str).unwrap_or("")
}

pub fn step_params(step: &Object, vars: &Object) -> Object {
    object(template_value(
        step.get("params").unwrap_or(&Value::Null),
        vars,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[track_caller]
    fn refused(name: &str, p: Value) {
        assert!(problem_with(name, p, None).is_some());
    }

    #[track_caller]
    fn allowed(name: &str, p: Value) {
        assert_eq!(problem_with(name, p, None), None);
    }

    fn problem_with(name: &str, p: Value, names: Option<&[&str]>) -> Option<String> {
        let names: Option<HashSet<String>> =
            names.map(|n| n.iter().map(|s| s.to_string()).collect());
        template_step_problem(name, &object(p), names.as_ref(), None, None)
    }

    #[test]
    fn only_additive_commands() {
        refused("track_delete", json!({"index": 0}));
        refused("project", json!({"action": "close"}));
        refused("menu", json!({"path": "File > Save"}));
        allowed("new_tracks", json!({"type": "audio", "count": 1}));
        allowed("panel", json!({"name": "Mixer", "on": true}));
    }

    #[test]
    fn send_fader_and_pan_are_not_template_steps() {
        refused("send", json!({"track": 0, "slot": 0, "bus": "none"}));
        refused("fader", json!({"track": 0, "db": "-inf"}));
        refused("pan", json!({"strip": "Lead Vocal", "value": -64}));
        for name in ["send", "fader", "pan"] {
            assert!(!TEMPLATE_STEP_COMMANDS.contains(&name), "{name}");
        }
    }

    #[test]
    fn arm_and_monitoring_only_reach_the_created_track() {
        for name in ["arm", "input_monitoring"] {
            allowed(
                name,
                json!({"track_index": "$track", "strip": "$created", "on": true}),
            );
            allowed(name, json!({"track_index": "$track"}));
            for p in [
                json!({"track_index": 3, "on": true}),
                json!({"track_index": "3", "on": true}),
                json!({"strip": "Lead Vocal", "on": true}),
                json!({"track_index": "$track", "only": true}),
                json!({"track_index": "$track", "toggle": true}),
                json!({"track_index": "$track", "track": 2, "on": true}),
                json!({"track_index": "$track", "name": "Lead Vocal", "on": true}),
                json!({"Track_Index": "$track", "on": true}),
                json!({"track_index": "$track", "on": "$created"}),
            ] {
                refused(name, p);
            }
            let last = |p: Value, track: Option<i64>| {
                let names = HashSet::from(["Audio 1".to_string()]);
                template_step_problem(name, &object(p), Some(&names), None, track)
            };
            let by_place = json!({"track_index": 4, "strip": "Audio 1", "on": true});
            assert_eq!(last(by_place.clone(), Some(4)), None);
            assert!(last(by_place, Some(5)).is_some());
            assert!(last(json!({"track_index": 4, "on": true}), None).is_some());
            let by_name =
                |strip: &str| json!({"track_index": "$track", "strip": strip, "on": true});
            assert_eq!(last(by_name("Audio 1"), None), None);
            assert!(last(by_name("Lead Vocal"), None).is_some());
            assert!(last(json!({"track_index": "$track", "on": true}), None).is_some());
            assert!(last(json!({"strip": "Audio 1", "on": true}), None).is_some());
        }
    }

    #[test]
    fn the_arm_target_is_read_again_before_the_gesture() {
        let live: Vec<(i64, String)> = [(0, "Lead Vocal"), (1, "Audio 1"), (2, "Bass")]
            .map(|(i, n)| (i, n.to_string()))
            .into();
        let names = HashSet::from(["Audio 1".to_string()]);
        let target = |index, strip, tracks: &[(i64, String)]| {
            template_track_target_is_created(index, strip, &names, tracks)
        };
        assert!(target(Some(1), None, &live));
        assert!(!target(Some(0), None, &live), "an older track is there now");
        assert!(!target(Some(7), None, &live));
        assert!(!template_track_target_is_created(
            Some(1),
            None,
            &HashSet::new(),
            &live
        ));
        assert!(target(None, Some("Audio 1"), &live));
        assert!(!target(None, Some("Lead Vocal"), &live));
        let twice = [live.clone(), vec![(3, "Audio 1".into())]].concat();
        assert!(
            !target(None, Some("Audio 1"), &twice),
            "the older one could be taken"
        );
        assert!(!target(None, Some("Audio 1"), &[]));
        assert!(!target(None, None, &live));
        assert!(TEMPLATE_STEPS_THAT_MOVE_TRACKS.contains(&"track_stack"));
    }

    /// Every step of the shipped templates: a stricter guard must break none.
    const SHIPPED_STEPS: &str = r##"[
        {"command":"project_cleanup","params":{"action":"apply","step":"clear_solo"},"optional":true},
        {"command":"project_cleanup","params":{"action":"apply","step":"clear_arm"},"optional":true},
        {"command":"project_audit","params":{}},
        {"command":"new_tracks","params":{"type":"pattern","count":1}},
        {"command":"instrument","params":{"name":"Roland TR-808","track_name":"$created"}},
        {"command":"new_tracks","params":{"type":"audio","kind":"Guitar or Bass","count":1}},
        {"command":"arm","params":{"track_index":"$track","strip":"$created","on":true},"optional":true},
        {"command":"marker","params":{"action":"create","markers":[{"bar":1,"name":"Intro"},{"bar":9,"name":"Verse"},{"bar":25,"name":"Chorus"},{"bar":41,"name":"Drop"},{"bar":57,"name":"Outro"}]}},
        {"command":"panel","params":{"name":"Mixer","on":true}},
        {"command":"insert","params":{"strip":"Stereo Out","path":"EQ > Linear Phase EQ"}},
        {"command":"close","params":{"track":"$strip","slot":"$slot"},"optional":true},
        {"command":"insert","params":{"strip":"Stereo Out","path":"Dynamics > Adaptive Limiter"}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Gain","value":0}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Out Ceiling","display":-1}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"True Peak Detection","on":true},"optional":true},
        {"command":"close","params":{"track":"$strip","slot":"$slot"}},
        {"command":"insert","params":{"strip":"Stereo Out","path":"Metering > Loudness Meter"}},
        {"command":"panel","params":{"name":"Mixer","on":true}},
        {"command":"insert","params":{"strip":"Stereo Out","path":"Dynamics > Compressor"}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Circuit Type","option":"Vintage VCA"}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Ratio","display":2}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Attack","display":30},"optional":true},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Release","display":100},"optional":true},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Threshold","display":-12}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Auto Gain","option":"Off"}},
        {"command":"close","params":{"track":"$strip","slot":"$slot"}},
        {"command":"insert","params":{"strip":"Stereo Out","path":"Dynamics > Limiter"}},
        {"command":"set","params":{"track":"$strip","slot":"$slot","param":"Output Level","display":-1}},
        {"command":"close","params":{"track":"$strip","slot":"$slot"}},
        {"command":"panel","params":{"name":"Mixer","on":true}},
        {"command":"insert","params":{"strip":"Stereo Out","path":"Dynamics > Compressor"}},
        {"command":"insert","params":{"strip":"Stereo Out","path":"Dynamics > Limiter"}},
        {"command":"new_tracks","params":{"type":"midi","kind":"Software Instrument","count":1}},
        {"command":"instrument","params":{"name":"Steinway Grand Piano","track_name":"$created"}},
        {"command":"arm","params":{"track_index":"$track","strip":"Steinway Grand Piano","on":true},"optional":true},
        {"command":"new_tracks","params":{"type":"session_player","kind":"Drummer","count":1}},
        {"command":"new_tracks","params":{"type":"session_player","kind":"Bass Player","count":1}},
        {"command":"new_tracks","params":{"type":"session_player","kind":"Keyboard Player","count":1}},
        {"command":"new_tracks","params":{"type":"audio","kind":"Mic or Line","count":1}},
        {"command":"instrument","params":{"name":"Natural Vocal","track_name":"$created"}},
        {"command":"arm","params":{"track_index":"$track","strip":"Natural Vocal","on":true},"optional":true}
    ]"##;

    #[test]
    fn shipped_templates_pass_the_step_check() {
        let steps: Vec<Object> = serde_json::from_str(SHIPPED_STEPS).unwrap();
        assert!(steps.len() > 30);
        for step in steps {
            let raw = step_params(&step, &Object::new());
            assert_eq!(
                template_step_problem(step_command(&step), &raw, None, None, None),
                None,
                "{step:?}"
            );
        }
    }

    #[test]
    fn markers_may_only_be_created() {
        allowed("marker", json!({}));
        allowed(
            "marker",
            json!({"action": "create", "bar": 9, "name": "Verse"}),
        );
        for p in [
            json!({"action": "delete", "marker": 1}),
            json!({"action": " Delete ", "marker": 1}),
            json!({"action": "anything else", "marker": 1}),
            json!({"action": "$created"}),
            json!({"Action": "delete"}),
            json!({"action": 3}),
        ] {
            refused("marker", p);
        }
    }

    #[test]
    fn cleanup_steps_are_listed() {
        allowed("project_cleanup", json!({}));
        allowed(
            "project_cleanup",
            json!({"action": "apply", "step": "clear_solo"}),
        );
        allowed(
            "project_cleanup",
            json!({"action": "APPLY", "step_id": "clear_arm"}),
        );
        for p in [
            json!({"action": "Apply", "step": "rename_default_names"}),
            json!({"action": "apply"}),
            json!({"action": "apply", "step": "clear_solo", "step_id": "rename_default_names"}),
            json!({"action": "apply", "step": "$created"}),
            json!({"action": "erase"}),
        ] {
            refused("project_cleanup", p);
        }
    }

    #[test]
    fn settings_only_on_plug_ins_the_template_inserted() {
        allowed(
            "set",
            json!({"track": "$strip", "slot": "$slot", "param": "Ratio", "display": 2}),
        );
        for p in [
            json!({"track": 0, "slot": 0, "param": "Ratio", "display": 2}),
            json!({"window": "Lead Vox", "param": "Ratio", "display": 2}),
            json!({"track": "$strip", "slot": "$slot", "window": "Lead Vox", "param": "Ratio"}),
            json!({"track": "$strip", "slot": "$slot", "Strip": 3, "param": "Ratio"}),
            json!({"TRACK": "$strip", "slot": "$slot", "param": "Ratio"}),
            json!({"track": "$strip", "insert": "$slot", "param": "Ratio"}),
        ] {
            refused("set", p);
        }
        let last = |p: Value, inserted: &[&str]| {
            let inserted = inserted.iter().map(|s| s.to_string()).collect();
            template_step_problem("set", &object(p), None, Some(&inserted), None)
        };
        assert_eq!(
            last(json!({"track": 7, "slot": 1, "param": "Ratio"}), &["7:1"]),
            None
        );
        assert!(last(json!({"track": 7, "slot": 0, "param": "Ratio"}), &["7:1"]).is_some());
        assert!(last(
            json!({"track": "$strip", "slot": "$slot", "param": "Ratio"}),
            &[]
        )
        .is_some());
    }

    #[test]
    fn an_inserted_plug_in_is_an_identity_not_a_rank() {
        let insert = |strip: &str, plugin: &str| Some((strip.to_string(), plugin.to_string()));
        let posed = insert("Stereo Out", "Compressor");
        let unchanged =
            |live: Option<Insert>| template_insert_unchanged(posed.as_ref(), live.as_ref());
        assert!(unchanged(insert("Stereo Out", "Compressor")));
        assert!(!unchanged(insert("Lead Vox", "Compressor")));
        assert!(!unchanged(insert("Stereo Out", "Limiter")));
        assert!(!unchanged(None));
        assert!(!template_insert_unchanged(None, posed.as_ref()));
        for step in [
            "new_tracks",
            "sequence",
            "import_midi",
            "track_stack",
            "instrument",
        ] {
            assert!(TEMPLATE_STEPS_THAT_MOVE_STRIPS.contains(&step), "{step}");
        }
        assert!(!TEMPLATE_STEPS_THAT_MOVE_STRIPS.contains(&"set"));
        assert!(!TEMPLATE_STEPS_THAT_MOVE_STRIPS.contains(&"close"));
    }

    #[test]
    fn sounds_load_only_on_tracks_the_template_created() {
        allowed(
            "instrument",
            json!({"name": "Natural Vocal", "track_name": "$created"}),
        );
        for p in [
            json!({"name": "Lo-Fi Funk", "index": "$track"}),
            json!({"name": "Lo-Fi Funk", "number": "$track"}),
            json!({"name": "Lo-Fi Funk", "INDEX": "$track"}),
            json!({"name": "Lo-Fi Funk", "Track_Name": "$created"}),
            json!({"name": "Lo-Fi Funk", "track_name": "$created", "index": 0}),
            json!({"name": "Studio Grand", "index": 0}),
            json!({"name": "Studio Grand", "track_name": "Lead"}),
            json!({"name": "Studio Grand"}),
            json!({"name": "$created", "track_name": "$created"}),
        ] {
            refused("instrument", p);
        }
        let last = |p: Value| problem_with("instrument", p, Some(&["Audio 2"]));
        assert_eq!(
            last(json!({"name": "Natural Vocal", "track_name": "Audio 2"})),
            None
        );
        assert!(last(json!({"name": "Natural Vocal", "track_name": "Lead"})).is_some());
        assert!(
            last(json!({"name": "Natural Vocal", "track_name": "Audio 2", "index": 0})).is_some()
        );
        refused("library", json!({"path": "Bass/Sub", "load": true}));
        refused("library", json!({"scan": "panel", "save": true}));
        allowed("library", json!({"path": "Bass"}));
    }

    #[test]
    fn plug_ins_are_added_never_replaced() {
        allowed(
            "insert",
            json!({"strip": "Stereo Out", "path": "Dynamics > Limiter"}),
        );
        refused(
            "insert",
            json!({"strip": "Stereo Out", "path": "No Plug-in", "replace": "Compressor"}),
        );
        refused(
            "insert",
            json!({"strip": "Stereo Out", "path": "No Plug-in", "Replace": "Compressor"}),
        );
    }

    #[test]
    fn variables_are_replaced_at_any_depth() {
        let vars = object(json!({"$track": 4}));
        let raw = json!({"a": "$track", "b": ["$track", 2.0, 2.5, true, null], "c": "$slot"});
        assert_eq!(
            template_value(&raw, &vars),
            json!({"a": 4, "b": [4, 2, 2.5, true, null], "c": "$slot"})
        );
    }
}
