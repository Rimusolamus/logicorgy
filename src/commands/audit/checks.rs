//! What an audit looks for in the facts read from the project, and the steps that would put it right.

use crate::logic::strips::Instrument;
use crate::shared::text::{plural, slug};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct AuditStep {
    pub id: String,
    pub what: String,
    pub why: String,
    pub risk: String,
    /// project_cleanup {action: 'apply', step} can do it by itself.
    pub applies_itself: bool,
    pub needs: Option<String>,
    pub command: Option<Value>,
    pub tracks: Vec<usize>,
}

impl AuditStep {
    pub fn json(&self) -> Value {
        let mut o = json!({"id": self.id, "what": self.what, "why": self.why, "risk": self.risk, "applies_itself": self.applies_itself, "tracks": self.tracks});
        if let Some(needs) = &self.needs {
            o["needs"] = needs.as_str().into();
        }
        if let Some(command) = &self.command {
            o["by_hand"] = command.clone();
        }
        o
    }
}

pub struct TrackFacts {
    pub index: usize,
    pub name: String,
    pub mute: Option<bool>,
    pub solo: Option<bool>,
    pub armed: Option<bool>,
    pub region_kinds: Vec<String>,
    /// Its strip in the Mixer, when the Mixer is shown and the match is certain.
    pub strip: Option<usize>,
    pub instrument: Instrument,
}

/// The names Logic gives by itself.
fn is_default_track_name(name: &str) -> bool {
    const BASES: [&str; 9] = [
        "Audio",
        "Inst",
        "MIDI",
        "Aux",
        "Track",
        "Instrument",
        "Drummer",
        "External MIDI",
        "Software Instrument",
    ];
    BASES.iter().any(|base| {
        name.strip_prefix(base)
            .is_some_and(|rest| rest.trim_start().chars().all(|c| c.is_ascii_digit()))
    })
}

fn count_verb(n: usize, noun: &str, one: &str, many: &str) -> String {
    format!("{} {}", plural(n, noun), if n == 1 { one } else { many })
}

#[derive(Default)]
pub struct Notes {
    pub findings: Vec<Value>,
    pub steps: Vec<AuditStep>,
}

impl Notes {
    pub fn add(&mut self, code: &str, severity: &str, area: &str, message: impl Into<String>) {
        self.on(code, severity, area, message, &[]);
    }

    fn on(
        &mut self,
        code: &str,
        severity: &str,
        area: &str,
        message: impl Into<String>,
        tracks: &[usize],
    ) {
        let mut f =
            json!({"code": code, "severity": severity, "area": area, "message": message.into()});
        if !tracks.is_empty() {
            f["tracks"] = tracks.into();
        }
        self.findings.push(f);
    }

    pub fn status(&self) -> &'static str {
        let has = |severity: &str| self.findings.iter().any(|f| f["severity"] == severity);
        if has("blocker") {
            "blocked"
        } else if has("warn") {
            "attention"
        } else {
            "clean"
        }
    }
}

pub fn which(facts: &[TrackFacts], wanted: impl Fn(&TrackFacts) -> bool) -> Vec<usize> {
    facts
        .iter()
        .filter(|f| wanted(f))
        .map(|f| f.index)
        .collect()
}

pub fn name_of(facts: &[TrackFacts], index: usize) -> &str {
    facts
        .iter()
        .find(|f| f.index == index)
        .map_or("", |f| f.name.as_str())
}

pub fn check_names(facts: &[TrackFacts], notes: &mut Notes) {
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for f in facts.iter().filter(|f| !f.name.is_empty()) {
        groups.entry(&f.name).or_default().push(f.index);
    }
    let mut groups: Vec<(&str, Vec<usize>)> =
        groups.into_iter().filter(|(_, i)| i.len() > 1).collect();
    groups.sort_by_key(|(_, indexes)| indexes[0]);
    for (name, indexes) in groups {
        let n = indexes.len();
        notes.on("duplicate_track_names", "warn", "tracks", format!("{n} tracks are named '{name}': an export gives them numbered file names, and commands by name cannot tell them apart"), &indexes);
        notes.steps.push(AuditStep {
            id: format!("rename_duplicates_{}", slug(name)),
            what: format!("Give each of the {n} tracks named '{name}' its own name."),
            why: "exported files and name-based commands need distinct names".into(),
            risk: "low".into(),
            applies_itself: true,
            needs: Some("names: {\"<track index>\": \"new name\", …} for the tracks to rename (the others keep their name)".into()),
            command: Some(json!({"command": "track_rename", "params": {"index": indexes[0], "to": "…", "confirmed": true}})),
            tracks: indexes,
        });
    }
    let placeholders = which(facts, |f| {
        f.name.trim().is_empty() || is_default_track_name(&f.name)
    });
    if !placeholders.is_empty() {
        notes.on(
            "default_track_names",
            "warn",
            "tracks",
            format!(
                "{} a default or empty name: exported files will be hard to tell apart",
                count_verb(placeholders.len(), "track", "still has", "still have")
            ),
            &placeholders,
        );
        notes.steps.push(AuditStep {
            id: "rename_default_names".into(),
            what: "Name the tracks that still have a default name.".into(),
            why: "a file called 'Audio 2.wav' says nothing to whoever receives it".into(),
            risk: "low".into(),
            applies_itself: true,
            needs: Some("names: {\"<track index>\": \"new name\", …}".into()),
            command: Some(json!({"command": "track_rename", "params": {"index": placeholders[0], "to": "…", "confirmed": true}})),
            tracks: placeholders,
        });
    }
}

pub fn check_empty(facts: &[TrackFacts], some_lanes_hidden: bool, notes: &mut Notes) {
    let empty = which(facts, |f| f.region_kinds.is_empty());
    if !empty.is_empty() {
        let among = if some_lanes_hidden {
            " (among the lanes that are visible)"
        } else {
            ""
        };
        notes.on(
            "empty_tracks",
            "info",
            "tracks",
            format!(
                "{} no region{among}",
                count_verb(empty.len(), "track", "shows", "show")
            ),
            &empty,
        );
        notes.steps.push(AuditStep {
            id: "review_empty_tracks".into(),
            what: "Look at the tracks without any region; delete only the ones you do not need.".into(),
            why: "empty tracks export as silent files".into(),
            risk: "medium: deleting a track cannot be undone by this server once the project is saved".into(),
            applies_itself: false,
            needs: None,
            command: Some(json!({"command": "track_delete", "params": {"index": empty[0], "confirmed": true}})),
            tracks: empty,
        });
    }
}

pub fn check_switches(facts: &[TrackFacts], notes: &mut Notes) {
    let soloed = which(facts, |f| f.solo == Some(true));
    let muted = which(facts, |f| f.mute == Some(true));
    let armed = which(facts, |f| f.armed == Some(true));
    let unread = which(facts, |f| f.mute.is_none() || f.solo.is_none());
    if !soloed.is_empty() {
        notes.on(
            "soloed_tracks",
            "warn",
            "export",
            format!(
                "{} soloed: a bounce would carry nothing else",
                count_verb(soloed.len(), "track", "is", "are")
            ),
            &soloed,
        );
        notes.steps.push(AuditStep {
            id: "clear_solo".into(),
            what: "Turn solo off on every soloed track.".into(),
            why: "a forgotten solo silences the rest of the mix in a bounce".into(),
            risk: "low".into(),
            applies_itself: true,
            needs: None,
            command: Some(json!({"command": "solo", "params": {"strip": name_of(facts, soloed[0]), "on": false, "confirmed": true}})),
            tracks: soloed,
        });
    }
    if !muted.is_empty() {
        notes.on(
            "muted_tracks",
            "info",
            "export",
            format!(
                "{} muted: silent in a bounce (maybe on purpose)",
                count_verb(muted.len(), "track", "is", "are")
            ),
            &muted,
        );
    }
    if !armed.is_empty() {
        notes.on(
            "armed_tracks",
            "warn",
            "export",
            format!(
                "{} record-enabled: Record would write there",
                count_verb(armed.len(), "track", "is", "are")
            ),
            &armed,
        );
        notes.steps.push(AuditStep {
            id: "clear_arm".into(),
            what: "Turn record-enable off on every armed track.".into(),
            why: "an armed track records as soon as Record is pressed".into(),
            risk: "low".into(),
            applies_itself: true,
            needs: None,
            command: Some(json!({"command": "arm", "params": {"strip": name_of(facts, armed[0]), "on": false, "confirmed": true}})),
            tracks: armed,
        });
    }
    let both = which(facts, |f| f.mute == Some(true) && f.solo == Some(true));
    if !both.is_empty() {
        notes.on(
            "muted_and_soloed",
            "warn",
            "tracks",
            "tracks both muted and soloed: which one is meant?",
            &both,
        );
    }
    let both = which(facts, |f| f.mute == Some(true) && f.armed == Some(true));
    if !both.is_empty() {
        notes.on(
            "muted_and_armed",
            "warn",
            "tracks",
            "tracks both muted and record-enabled",
            &both,
        );
    }
    if !unread.is_empty() {
        notes.on("track_switches_unread", "warn", "tracks", format!("the Mute or Solo switch of {} is not shown, so their state is unknown, not off (right-click a track header > Track Header Components)", plural(unread.len(), "track header")), &unread);
    }
}

pub fn check_instruments(facts: &[TrackFacts], notes: &mut Notes) {
    let has_midi = |f: &TrackFacts| f.region_kinds.iter().any(|k| k == "midi");
    let silent = which(facts, |f| f.instrument == Instrument::Empty && has_midi(f));
    if !silent.is_empty() {
        notes.on("midi_regions_without_instrument", "blocker", "export", "MIDI regions sit on tracks whose instrument slot is empty: they will render as silence", &silent);
    }
    let external = which(facts, |f| {
        has_midi(f) && f.strip.is_some() && f.instrument == Instrument::Absent
    });
    if !external.is_empty() {
        notes.on("midi_regions_without_sound_source", "blocker", "export", "MIDI regions sit on tracks whose strip holds no software instrument (External MIDI?): an offline bounce does not record what an outside synth plays", &external);
    }
    // The "External" instrument sends its MIDI to an outside device.
    let through_plugin = which(facts, |f| {
        matches!(&f.instrument, Instrument::Loaded(n) if n.starts_with("External")) && has_midi(f)
    });
    if !through_plugin.is_empty() {
        notes.on("midi_regions_on_external_instrument", "warn", "export", "MIDI regions play through the External instrument (an outside synth): an offline bounce only carries it if its audio comes back through the plug-in's input, and only in a real-time bounce", &through_plugin);
    }
    let not_read = which(facts, |f| {
        f.strip.is_some() && f.instrument == Instrument::Unknown && has_midi(f)
    });
    if !not_read.is_empty() {
        notes.on("instruments_not_read", "info", "mixer", format!("the instrument slot of {} with MIDI regions is out of view in the Mixer, so whether it holds an instrument was not checked (make the Mixer taller)", plural(not_read.len(), "track")), &not_read);
    }
    let unmatched = which(facts, |f| f.strip.is_none());
    if !unmatched.is_empty() {
        notes.on("strips_not_matched", "info", "mixer", format!("{} could not be matched to one mixer strip by name (the Mixer shows another set of strips, or names differ): their instrument was not checked", plural(unmatched.len(), "track")), &unmatched);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(index: usize, name: &str) -> TrackFacts {
        TrackFacts {
            index,
            name: name.into(),
            mute: Some(false),
            solo: Some(false),
            armed: Some(false),
            region_kinds: vec!["midi".into()],
            strip: Some(index),
            instrument: Instrument::Loaded("Alchemy".into()),
        }
    }

    fn codes(notes: &Notes) -> Vec<&str> {
        notes
            .findings
            .iter()
            .map(|f| f["code"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn default_names_are_recognised() {
        for name in [
            "Audio 2",
            "Inst",
            "Instrument 12",
            "Software Instrument 1",
            "MIDI3",
        ] {
            assert!(is_default_track_name(name), "{name}");
        }
        for name in ["Audio 2 L", "Lead", "Instrumental", "audio 1", ""] {
            assert!(!is_default_track_name(name), "{name}");
        }
    }

    #[test]
    fn a_tidy_project_gets_no_note() {
        let facts = [track(0, "Bass"), track(1, "Lead")];
        let mut notes = Notes::default();
        check_names(&facts, &mut notes);
        check_empty(&facts, false, &mut notes);
        check_switches(&facts, &mut notes);
        check_instruments(&facts, &mut notes);
        assert!(notes.findings.is_empty() && notes.steps.is_empty());
        assert_eq!(notes.status(), "clean");
    }

    #[test]
    fn what_spoils_an_export_is_noted_with_its_step() {
        let mut facts = [track(0, "Bass"), track(1, "Bass"), track(2, "Audio 3")];
        facts[0].solo = Some(true);
        facts[1].instrument = Instrument::Empty;
        facts[2].region_kinds.clear();
        let mut notes = Notes::default();
        check_names(&facts, &mut notes);
        check_empty(&facts, false, &mut notes);
        check_switches(&facts, &mut notes);
        assert_eq!(notes.status(), "attention");
        check_instruments(&facts, &mut notes);
        assert_eq!(notes.status(), "blocked");
        assert_eq!(
            codes(&notes),
            [
                "duplicate_track_names",
                "default_track_names",
                "empty_tracks",
                "soloed_tracks",
                "midi_regions_without_instrument"
            ]
        );
        let steps: Vec<&str> = notes.steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            steps,
            [
                "rename_duplicates_bass",
                "rename_default_names",
                "review_empty_tracks",
                "clear_solo"
            ]
        );
    }
}
