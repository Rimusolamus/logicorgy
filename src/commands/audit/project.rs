//! Goes round the project without changing anything: the report, and the facts for whoever applies a step next.

use crate::commands::audit::checks::{
    check_empty, check_instruments, check_names, check_switches, name_of, which, AuditStep, Notes,
    TrackFacts,
};
use crate::commands::project::actions;
use crate::commands::transport::marker;
use crate::logic::regions::{self, RegionInfo};
use crate::logic::strip_match::strip_index_by_track;
use crate::logic::strips::{self, Instrument, Slot};
use crate::logic::track_report::track_row;
use crate::logic::tracks::{self, Header};
use crate::logic::{control_bar, dialogs};
use crate::macos::ax::Element;
use crate::shared::params;
use crate::shared::reply::{base, is_true, object, ok, reply_of, Object, Outcome};
use crate::shared::text::plural;
use serde_json::{json, Value};

pub struct Audit {
    pub report: Object,
    pub steps: Vec<AuditStep>,
    pub tracks: Vec<TrackFacts>,
}

impl Audit {
    pub fn name_of(&self, index: usize) -> &str {
        name_of(&self.tracks, index)
    }
}

pub fn audit_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let with_markers = params::boolean(p, &["markers"]).unwrap_or(true);
    let mut report = project_audit(app, main, with_markers).report;
    report.extend(base("project_audit"));
    Ok(ok(report))
}

pub fn project_audit(app: &Element, main: &Element, with_markers: bool) -> Audit {
    let mut notes = Notes::default();
    let dialog = dialogs::open_dialog(app);
    if let Some(dialog) = &dialog {
        note_dialog(dialog, &mut notes);
    }
    let project = actions::project_report(app, main);
    check_saved(&project, &mut notes);
    let transport = control_bar::transport_state(main);
    check_transport(&transport, &mut notes);

    let headers = tracks::track_headers(main);
    let (regions, track_count, lane_count) = regions::regions(main);
    if headers.is_empty() {
        notes.add(
            "no_tracks",
            "info",
            "tracks",
            "no track is shown in the track list (empty project, or the Tracks area is hidden)",
        );
    }
    if lane_count < track_count {
        notes.add("regions_partly_read", "warn", "regions", format!("{track_count} tracks are listed but only {lane_count} lanes are visible in the Tracks area: regions of the hidden lanes are not counted (make the Tracks area taller, or zoom {{fit: true}})"));
    }
    let mixer = Mixer::read(app);
    let facts = read_facts(main, &headers, &regions, &mixer);
    check_names(&facts, &mut notes);
    check_empty(&facts, lane_count < track_count, &mut notes);
    check_switches(&facts, &mut notes);
    let plugins = mixer.report(&mut notes);
    if !mixer.strips.is_empty() {
        check_instruments(&facts, &mut notes);
    }
    // The Marker List opens for the time of the reading: not over a question.
    let markers = (with_markers && dialog.is_none())
        .then(|| read_markers(app, main, &mut notes))
        .flatten();

    let names: Vec<Value> = facts
        .iter()
        .map(|f| json!({"index": f.index, "name": f.name}))
        .collect();
    let mut report = object(json!({
        "status": notes.status(), "read_only": true,
        "project": project, "transport": transport,
        "tracks": {
            "count": facts.len(), "names": names,
            "soloed": which(&facts, |f| f.solo == Some(true)),
            "muted": which(&facts, |f| f.mute == Some(true)),
            "armed": which(&facts, |f| f.armed == Some(true)),
            "empty": which(&facts, |f| f.region_kinds.is_empty()),
        },
        "regions": {"visible": regions.len(), "lanes_visible": lane_count},
        "mixer": plugins,
        "instruments": instrument_rows(&facts),
        "findings": notes.findings,
        "cleanup": notes.steps.iter().map(AuditStep::json).collect::<Vec<_>>(),
        "note": "status: clean (nothing found), attention (warnings), blocked (a bounce or an export would fail or come out wrong). Nothing was changed. Apply a step with project_cleanup {action: 'apply', step: '<id>', confirmed: true}",
    }));
    if let Some(rows) = markers {
        report.insert("markers".into(), rows.into());
    }
    Audit {
        report,
        steps: notes.steps,
        tracks: facts,
    }
}

fn note_dialog(dialog: &Element, notes: &mut Notes) {
    let said = dialogs::first_words(dialog, 160);
    notes.add("dialog_open", "blocker", "system", format!("a Logic dialog is open and waits for an answer{said}: read it with dialog {{}} and answer it first"));
}

fn check_saved(project: &Object, notes: &mut Notes) {
    if project.get("saved_once") == Some(&Value::Bool(false)) {
        notes.add("project_never_saved", "warn", "project", "the project has never been saved: it lives only in Logic's memory (project {action: 'save_as', …})");
    } else if is_true(project, "save_enabled_last_seen") {
        notes.add("unsaved_changes", "info", "project", "File > Save was enabled the last time the File menu was read: there may be unsaved changes");
    }
}

fn check_transport(transport: &Object, notes: &mut Notes) {
    if is_true(transport, "recording") {
        notes.add(
            "recording_in_progress",
            "blocker",
            "transport",
            "Logic is recording: stop first (record {action: 'stop', confirmed: true})",
        );
    } else if is_true(transport, "playing") {
        notes.add(
            "playing",
            "warn",
            "transport",
            "Logic is playing: stop before a bounce or an export (transport {action: 'stop'})",
        );
    }
    if transport.get("playing") == Some(&Value::Null) {
        notes.add(
            "transport_unread",
            "warn",
            "transport",
            "the play state could not be read in the control bar",
        );
    }
    if is_true(transport, "cycle_on") {
        notes.add("cycle_on", "info", "transport", "the cycle is on: a bounce takes the cycle range by default, and recording starts at the cycle start");
    }
}

struct Mixer {
    strips: Vec<Element>,
    slots: Vec<Vec<Slot>>,
}

impl Mixer {
    fn read(app: &Element) -> Mixer {
        let strips = strips::mixer_strips(app);
        let slots = strips.iter().map(strips::insert_slots).collect();
        Mixer { strips, slots }
    }

    fn report(&self, notes: &mut Notes) -> Object {
        let mut mixer =
            object(json!({"visible": !self.strips.is_empty(), "strip_count": self.strips.len()}));
        if self.strips.is_empty() {
            notes.add(
                "mixer_not_visible",
                "warn",
                "mixer",
                "the Mixer is not shown: plug-ins and instruments were not read",
            );
            notes.steps.push(AuditStep {
                id: "show_mixer".into(),
                what: "Show the Mixer, then run the audit again.".into(),
                why: "plug-ins, instruments and outputs are read on the mixer strips".into(),
                risk: "none: it only changes what is on screen".into(),
                applies_itself: true,
                needs: None,
                command: Some(json!({"command": "panel", "params": {"name": "Mixer", "on": true}})),
                tracks: Vec::new(),
            });
            return mixer;
        }
        let mut occupied: Vec<Value> = Vec::new();
        for (index, (strip, slots)) in self.strips.iter().zip(&self.slots).enumerate() {
            let label = strip.description();
            for (slot, name) in slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.name.as_ref().map(|n| (i, n)))
            {
                occupied.push(json!({"track": index, "strip": label, "slot": slot, "name": name}));
            }
        }
        if !occupied.is_empty() {
            notes.add(
                "plugins_present",
                "info",
                "plugins",
                format!(
                    "{} inserted (listed under mixer.plugins)",
                    plural(occupied.len(), "effect plug-in")
                ),
            );
        }
        mixer.insert("plugins".into(), occupied.into());
        mixer
    }
}

fn read_facts(
    main: &Element,
    headers: &[Header],
    regions: &[RegionInfo],
    mixer: &Mixer,
) -> Vec<TrackFacts> {
    let strip_of = strip_index_by_track(headers, &mixer.strips);
    // The left strip of the inspector is the selected track's: its instrument is always in view there.
    let inspector = strips::inspector_left_strip(main);
    let selected: Vec<bool> = headers
        .iter()
        .map(|h| h.element.flag("AXSelected") == Some(true))
        .collect();
    let one_selected = selected.iter().filter(|s| **s).count() == 1;
    let mut facts: Vec<TrackFacts> = Vec::new();
    for (header, is_selected) in headers.iter().zip(&selected) {
        let row = track_row(&header.element, regions);
        let flag = |key: &str| row.get(key).and_then(Value::as_bool);
        let strip = strip_of.get(&header.index).copied();
        let mut instrument = strip.map_or(Instrument::Unknown, |s| {
            strips::instrument(&mixer.strips[s], &mixer.slots[s])
        });
        if instrument == Instrument::Unknown && one_selected && *is_selected {
            if let Some(i) = inspector
                .as_ref()
                .filter(|i| i.description() == header.name)
            {
                instrument = strips::instrument(i, &strips::insert_slots(i));
            }
        }
        facts.push(TrackFacts {
            index: header.index,
            name: header.name.clone(),
            mute: flag("mute"),
            solo: flag("solo"),
            armed: flag("record_enabled"),
            region_kinds: regions
                .iter()
                .filter(|r| r.track_index == header.index)
                .map(|r| r.kind.clone())
                .collect(),
            strip,
            instrument,
        });
    }
    facts
}

fn instrument_rows(facts: &[TrackFacts]) -> Vec<Value> {
    facts
        .iter()
        .filter_map(|f| {
            let shown: Value = match &f.instrument {
                Instrument::Loaded(name) => name.as_str().into(),
                Instrument::Empty => Value::Null,
                Instrument::Unknown if f.strip.is_some() => "not read".into(),
                _ => return None,
            };
            Some(json!({"index": f.index, "instrument": shown}))
        })
        .collect()
}

fn read_markers(app: &Element, main: &Element, notes: &mut Notes) -> Option<Vec<Value>> {
    let listed = reply_of(marker::marker_command(
        app,
        main,
        &object(json!({"action": "list"})),
    ));
    let rows = listed.body.get("markers").and_then(Value::as_array);
    let Some(rows) = rows.filter(|_| !listed.is_error) else {
        notes.add(
            "markers_unread",
            "info",
            "markers",
            "the Marker List could not be read",
        );
        return None;
    };
    if rows.is_empty() {
        notes.add(
            "no_markers",
            "info",
            "markers",
            "the project has no marker: sections (intro, verse, drop…) are not named",
        );
        notes.steps.push(AuditStep {
                    id: "plan_markers".into(),
                    what: "Decide the section names and their bars, then create the markers.".into(),
                    why: "markers make 'go to the drop' and section bounces possible".into(),
                    risk: "low".into(),
                    applies_itself: false,
                    needs: None,
                    command: Some(json!({"command": "marker", "params": {"action": "create", "bar": 1, "name": "Intro", "confirmed": true}})),
                    tracks: Vec::new(),
                });
    }
    let field = |r: &Value, key: &str, missing: Value| r.get(key).cloned().unwrap_or(missing);
    Some(
        rows.iter()
            .map(|r| json!({"bar": field(r, "bar", Value::Null), "name": field(r, "name", "".into())}))
            .collect(),
    )
}
