//! MIDI played live: a virtual port, "logicorgy", that Logic receives like a plugged-in keyboard, on the selected or armed
//! instrument track. Sound cannot be read back, so "verified" stays false, except for MMC (its effect shows on the
//! transport) and step input (the notes show in the Piano Roll).

use crate::commands::call::{Blocked, Session, PATIENCE};
use crate::formats::midi_write;
use crate::logic::{app, control_bar};
use crate::macos::ax::Element;
use crate::macos::midi_port::{midi_ports, port, send, PORT_NAME};
use crate::macos::search;
use crate::macos::system::{pause, wait_for};
use crate::shared::clock::rounded;
use crate::shared::params;
use crate::shared::reply::{fail, number, object, ok, unverified_with, Object, Outcome};
use serde_json::{json, Value};
use std::time::Instant;

fn whole(v: &Value, low: i64, high: i64) -> Option<i64> {
    v.as_i64()
        .or_else(|| {
            v.as_f64()
                .filter(|d| d.fract() == 0.0 && d.abs() < 9.0e15)
                .map(|d| d as i64)
        })
        .filter(|i| (low..=high).contains(i))
}

fn invalid<T>(hint: &str) -> Outcome<T> {
    Err(fail("invalid_params", hint))
}

const ACTIONS: [&str; 12] = [
    "ports",
    "note",
    "chord",
    "cc",
    "program",
    "pitch_bend",
    "aftertouch",
    "sysex",
    "play",
    "mmc",
    "panic",
    "step",
];

pub fn midi_command(params: &Object) -> Outcome {
    let mut action = params::text(params, &["action"]).to_lowercase();
    if action.is_empty() {
        action = "ports".into();
    }
    let mut o = object(json!({"tool": "logic", "command": "midi", "action": action}));
    if action == "ports" {
        if params::boolean(params, &["open"]) == Some(true) {
            port()
                .ensure()
                .map_err(|why| fail("midi_unavailable", why))?;
        }
        o.extend(midi_ports());
        o.insert("note".into(), "read only. Our port opens at the first message sent (or with open: true) and stays open while this server runs; Logic receives it like a keyboard, on the selected or armed instrument track".into());
        return Ok(ok(o));
    }
    if !ACTIONS.contains(&action.as_str()) {
        return invalid(&format!("midi takes action: {}", ACTIONS.join(" | ")));
    }
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", format!("midi {action} plays or changes the instrument of the selected track (it can be heard, and it is recorded if Logic is recording): call again with confirmed: true")));
    }
    let first_use = {
        let mut port = port();
        let first = port.source == 0;
        port.ensure().map_err(|why| fail("midi_unavailable", why))?;
        first
    };
    // Logic takes a moment to see a new port.
    if first_use {
        pause(1200);
    }
    o.insert("port".into(), PORT_NAME.into());
    o.insert("verified".into(), false.into());
    let channel = params::int(params, &["channel"]).unwrap_or(1);
    if !(1..=16).contains(&channel) {
        return invalid("channel must be 1…16");
    }
    let ch = (channel - 1) as u8;
    let sent = match action.as_str() {
        "note" => {
            let Some(pitch) = in7(params, "pitch") else {
                return invalid("midi note needs pitch: 0…127 (60 = middle C)");
            };
            play_together(params, ch, &[pitch])?
        }
        "chord" => play_together(params, ch, &chord_pitches(params)?)?,
        "cc" => control_change(params, ch)?,
        "program" => program_change(params, ch)?,
        "pitch_bend" => pitch_bend(params, ch)?,
        "aftertouch" => aftertouch(params, ch)?,
        "sysex" => sysex(params)?,
        "play" => play_sequence(params)?,
        "mmc" => return mmc(params, o),
        "step" => return step_input(params, ch, o),
        _ => silence(),
    };
    o.extend(object(sent));
    Ok(ok(o))
}

const LISTENING: &str = "sent, not verified: sound cannot be read back. Logic plays it on the selected or armed software instrument track";

fn in7(params: &Object, key: &str) -> Option<u8> {
    params::int(params, &[key])
        .filter(|v| (0..=127).contains(v))
        .map(|v| v as u8)
}

fn chord_pitches(params: &Object) -> Outcome<Vec<u8>> {
    let raw = params
        .get("pitches")
        .and_then(Value::as_array)
        .filter(|a| (1..=16).contains(&a.len()));
    let Some(raw) = raw else {
        return invalid("midi chord needs pitches: [60, 64, 67] (16 at most)");
    };
    let pitches: Option<Vec<u8>> = raw
        .iter()
        .map(|v| whole(v, 0, 127).map(|i| i as u8))
        .collect();
    pitches.map_or_else(|| invalid("each pitch must be 0…127"), Ok)
}

fn play_together(params: &Object, ch: u8, pitches: &[u8]) -> Outcome<Value> {
    let velocity = params::int(params, &["velocity"]).unwrap_or(100);
    if !(1..=127).contains(&velocity) {
        return invalid("velocity must be 1…127");
    }
    let duration = params::int(params, &["duration_ms"]).unwrap_or(500);
    if !(10..=10_000).contains(&duration) {
        return invalid("duration_ms must be 10…10000");
    }
    for pitch in pitches {
        send(&[0x90 | ch, *pitch, velocity as u8]);
    }
    pause(duration as u64);
    for pitch in pitches {
        send(&[0x80 | ch, *pitch, 0]);
    }
    Ok(
        json!({"pitches": pitches, "velocity": velocity, "duration_ms": duration, "channel": ch + 1, "note": LISTENING}),
    )
}

fn control_change(params: &Object, ch: u8) -> Outcome<Value> {
    let (Some(controller), Some(value)) = (in7(params, "controller"), in7(params, "value")) else {
        return invalid("midi cc needs controller: 0…127 and value: 0…127");
    };
    send(&[0xB0 | ch, controller, value]);
    Ok(
        json!({"controller": controller, "value": value, "channel": ch + 1,
        "note": "sent, not verified. A controller that Logic has learned (Logic Pro > Control Surfaces > Controller Assignments) moves what it is assigned to"}),
    )
}

fn program_change(params: &Object, ch: u8) -> Outcome<Value> {
    let Some(program) = in7(params, "program") else {
        return invalid("midi program needs program: 0…127");
    };
    send(&[0xC0 | ch, program]);
    Ok(json!({"program": program, "channel": ch + 1, "note": LISTENING}))
}

fn pitch_bend(params: &Object, ch: u8) -> Outcome<Value> {
    let bend = params::int(params, &["value"]).filter(|v| (-8192..=8191).contains(v));
    let Some(bend) = bend else {
        return invalid("midi pitch_bend needs value: -8192…8191 (0 = centre)");
    };
    let raw = bend + 8192;
    send(&[0xE0 | ch, (raw & 0x7F) as u8, ((raw >> 7) & 0x7F) as u8]);
    Ok(
        json!({"value": bend, "channel": ch + 1, "note": format!("{LISTENING}. Send value: 0 to centre it again")}),
    )
}

fn aftertouch(params: &Object, ch: u8) -> Outcome<Value> {
    let Some(pressure) = in7(params, "pressure") else {
        return invalid(
            "midi aftertouch needs pressure: 0…127 (and pitch: 0…127 for one key only)",
        );
    };
    let mut fields = json!({"pressure": pressure, "channel": ch + 1, "note": LISTENING});
    if params.contains_key("pitch") {
        let Some(pitch) = in7(params, "pitch") else {
            return invalid("pitch must be 0…127");
        };
        send(&[0xA0 | ch, pitch, pressure]);
        fields["pitch"] = pitch.into();
    } else {
        send(&[0xD0 | ch, pressure]);
    }
    Ok(fields)
}

fn sysex(params: &Object) -> Outcome<Value> {
    let raw = params
        .get("bytes")
        .and_then(Value::as_array)
        .filter(|a| (3..=512).contains(&a.len()));
    let Some(raw) = raw else {
        return invalid("midi sysex needs bytes: [240, …, 247] (3 to 512 numbers)");
    };
    let bytes: Option<Vec<u8>> = raw
        .iter()
        .map(|v| whole(v, 0, 255).map(|i| i as u8))
        .collect();
    let Some(bytes) = bytes else {
        return invalid("each byte must be 0…255");
    };
    if !is_sysex(&bytes) {
        return invalid("a SysEx message starts with 240, ends with 247, and holds only values below 128 in between");
    }
    send(&bytes);
    Ok(json!({"bytes_sent": bytes.len(), "note": "sent, not verified"}))
}

fn play_sequence(params: &Object) -> Outcome<Value> {
    let bad = |hint: String| Err(fail("invalid_notes", hint));
    let parsed = match midi_write::parse(&params::text(params, &["notes"])) {
        Ok(parsed) => parsed,
        Err(e) => return bad(e.hint),
    };
    if !(1..=512).contains(&parsed.len()) {
        return bad(
            "midi play needs notes: 'pitch,offsetMs,durMs[,velocity[,channel]];…' (1 to 512 notes)"
                .into(),
        );
    }
    let end = parsed
        .iter()
        .map(|n| n.offset_ms + n.duration_ms)
        .max()
        .unwrap_or(0);
    if end > 120_000 {
        return bad(format!("a sequence played live lasts 2 minutes at most (this one: {} s): use sequence to write longer parts", end / 1000));
    }
    let started = Instant::now();
    for (ms, _, bytes) in timed_messages(&parsed) {
        let wait = ms as f64 / 1000.0 - started.elapsed().as_secs_f64();
        if wait > 0.001 {
            pause((wait * 1000.0) as u64);
        }
        send(&bytes);
    }
    let seconds = number(rounded(started.elapsed().as_secs_f64(), 1));
    Ok(json!({"notes_played": parsed.len(), "seconds": seconds, "note": LISTENING}))
}

fn silence() -> Value {
    for c in 0..16 {
        send(&[0xB0 | c, 123, 0]);
        send(&[0xB0 | c, 64, 0]);
    }
    json!({"note": "all notes off and sustain released on the 16 channels: sent, not verified"})
}

fn is_sysex(bytes: &[u8]) -> bool {
    matches!(bytes, [0xF0, inner @ .., 0xF7] if inner.iter().all(|b| *b < 0x80))
}

/// Note starts and ends in time order; at the same time, ends first.
fn timed_messages(notes: &[midi_write::ParsedNote]) -> Vec<(i64, u8, [u8; 3])> {
    let mut events: Vec<(i64, u8, [u8; 3])> = Vec::with_capacity(notes.len() * 2);
    for n in notes {
        events.push((n.offset_ms, 1, [0x90 | n.channel, n.pitch, n.velocity]));
        events.push((
            n.offset_ms + n.duration_ms,
            0,
            [0x80 | n.channel, n.pitch, 0],
        ));
    }
    events.sort_by_key(|(ms, order, _)| (*ms, *order));
    events
}

/// MMC Locate aims at hours, minutes, seconds, frames (25 per second).
fn mmc_locate(total_seconds: f64) -> [u8; 13] {
    let whole = total_seconds as i64;
    let frames = ((total_seconds - whole as f64) * 25.0) as u8;
    let hours = 0x20 | (whole / 3600) as u8;
    let (minutes, seconds) = ((whole / 60 % 60) as u8, (whole % 60) as u8);
    [
        0xF0, 0x7F, 0x7F, 0x06, 0x44, 0x06, 0x01, hours, minutes, seconds, frames, 0x00, 0xF7,
    ]
}

fn mmc(params: &Object, mut o: Object) -> Outcome {
    const CODES: [(&str, u8); 8] = [
        ("deferred_play", 0x03),
        ("fast_forward", 0x04),
        ("pause", 0x09),
        ("play", 0x02),
        ("record", 0x06),
        ("record_exit", 0x07),
        ("rewind", 0x05),
        ("stop", 0x01),
    ];
    let what = params::text(params, &["mmc", "send"]).to_lowercase();
    let Some(main) = app::app().and_then(|a| app::main_window(&a)) else {
        return Err(fail(
            "no_project_window",
            "no project window is open in Logic Pro",
        ));
    };
    let playing_before = control_bar::is_playing(&main);
    let position_before = control_bar::position_text(&main);
    let mut located = None;
    if what == "locate" {
        let seconds = params::double(params, &["seconds"]).filter(|s| (0.0..82_800.0).contains(s));
        let Some(seconds) = seconds else {
            return invalid("midi mmc locate needs seconds: position from the start of the song");
        };
        // Logic puts bar 1 at 01:00:00:00 by default (Project Settings > Synchronization): without that offset the playhead
        // lands before bar 1.
        let start_hours = params::int(params, &["start_hours"]).unwrap_or(1);
        if !(0..=22).contains(&start_hours) {
            return invalid(
                "start_hours must be 0…22 (the project's SMPTE start hour, 1 by default)",
            );
        }
        let total = seconds + (start_hours * 3600) as f64;
        if total >= 86_400.0 {
            return invalid(
                "seconds + start_hours must stay under 24 hours (MMC counts hours on 5 bits)",
            );
        }
        send(&mmc_locate(total));
        o.insert("seconds".into(), number(seconds));
        o.insert("smpte_start_hours".into(), start_hours.into());
        located = Some(seconds);
    } else {
        let Some((_, code)) = CODES.iter().find(|(name, _)| *name == what) else {
            let names: Vec<&str> = CODES.iter().map(|(n, _)| *n).chain(["locate"]).collect();
            return invalid(&format!("midi mmc needs mmc: {}", names.join(" | ")));
        };
        send(&[0xF0, 0x7F, 0x7F, 0x06, *code, 0xF7]);
    }
    pause(600);
    let playing_after = control_bar::is_playing(&main);
    // Verified only when the state CHANGED the right way: a stop sent to a stopped transport proves nothing.
    let mut verified = match what.as_str() {
        "play" => playing_before == Some(false) && playing_after == Some(true),
        "stop" | "pause" => playing_before == Some(true) && playing_after == Some(false),
        _ => false,
    };
    o.insert("mmc".into(), what.into());
    o.insert("playing_before".into(), playing_before.into());
    o.insert("playing_after".into(), playing_after.into());
    let tempo = control_bar::bar_control(&main, "Tempo", &["AXButton", "AXCheckBox", "AXSlider"])
        .and_then(|t| t.value().parse::<f64>().ok())
        .filter(|t| *t > 0.0);
    if let (Some(seconds), Some(tempo)) = (located, tempo) {
        // The bar expected with 4 beats to the bar and a steady tempo, to within one bar.
        let expected_bar = 1 + (seconds * tempo / 60.0 / 4.0) as i64;
        let position = control_bar::position_text(&main);
        verified = control_bar::current_bar(&main)
            .is_some_and(|bar| (bar - expected_bar).abs() <= 1 && position != position_before);
        o.insert("position".into(), position.into());
        o.insert("expected_bar".into(), expected_bar.into());
    }
    o.insert("verified".into(), verified.into());
    if !verified {
        o.insert("note".into(), "sent. Logic obeys MMC only when it is told to listen (File > Project Settings > Synchronization > MIDI > Listen to MIDI Machine Control Input). For the transport, the commands transport and record are more direct".into());
    }
    Ok(ok(o))
}

/// 60 = C3, sharps as "♯".
fn logic_pitch_name(pitch: i64) -> String {
    const NAMES: [&str; 12] = [
        "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
    ];
    format!("{}{}", NAMES[(pitch % 12) as usize], pitch / 12 - 2)
}

/// "Note at …, C5", in Logic's order; `None` when the Piano Roll is not shown.
fn piano_roll_notes(main: &Element) -> Option<Vec<String>> {
    let area = search::descendant(main, 14, |e| e.is("AXLayoutArea", "Piano Roll"))?;
    Some(
        area.children()
            .iter()
            .map(Element::description)
            .filter(|d| d.starts_with("Note at "))
            .collect(),
    )
}

fn added_notes(before: &[String], after: Vec<String>) -> Vec<String> {
    let mut remaining = before.to_vec();
    after
        .into_iter()
        .filter(|note| match remaining.iter().position(|r| r == note) {
            Some(i) => {
                remaining.remove(i);
                false
            }
            None => true,
        })
        .collect()
}

/// "Note at 111 1 1 1, C5" gives "111 1 1 1".
fn note_place(note: &str) -> &str {
    let place = note.strip_prefix("Note at ").unwrap_or(note);
    place.split(',').next().unwrap_or("").trim()
}

/// With "MIDI In (Step Record)" on in the Piano Roll, Logic writes each note it receives in the open region at the
/// playhead and moves one step on.
fn step_input(params: &Object, ch: u8, mut o: Object) -> Outcome {
    let pitches: Vec<i64> = match params.get("pitches") {
        Some(Value::Array(raw)) => {
            match raw.iter().map(|v| whole(v, 0, 127)).collect::<Option<_>>() {
                Some(pitches) => pitches,
                None => return invalid("each pitch must be 0…127"),
            }
        }
        _ => params::int(params, &["pitch"])
            .filter(|v| (0..=127).contains(v))
            .into_iter()
            .collect(),
    };
    if !(1..=64).contains(&pitches.len()) {
        return invalid(
            "midi step needs pitch: 0…127 or pitches: [60, 62, 64] (64 at most), one step each",
        );
    }
    let velocity = params::int(params, &["velocity"]).unwrap_or(100);
    if !(1..=127).contains(&velocity) {
        return invalid("velocity must be 1…127");
    }
    let Session { main, .. } = Session::open("midi", Blocked::ByDialog, PATIENCE)?;
    if piano_roll_notes(&main).is_none() {
        return Err(fail("piano_roll_not_shown", "step input writes into the region open in the Piano Roll: select a MIDI region (select {region}) and show the editor (panel {name: 'Editors', on: true})"));
    }
    let step_box = search::descendant(&main, 9, |e| {
        let [role, description] = e.texts(["AXRole", "AXDescription"]);
        role == "AXCheckBox" && description.starts_with("MIDI In (Step Record)")
    });
    let Some(step_box) = step_box else {
        return Err(fail(
            "control_not_found",
            "the 'MIDI In (Step Record)' button of the Piano Roll was not found",
        ));
    };
    let is_on = || step_box.value() == "1";
    let was_on = is_on();
    if !was_on {
        step_box.press();
        if wait_for(8, 100, || is_on().then_some(())).is_none() && !is_on() {
            return Err(fail(
                "control_not_written",
                "'MIDI In (Step Record)' did not read back as on: nothing sent",
            ));
        }
    }
    let mut entered: Vec<Value> = Vec::new();
    let mut missing = None;
    for pitch in pitches {
        let before = piano_roll_notes(&main).unwrap_or_default();
        send(&[0x90 | ch, pitch as u8, velocity as u8]);
        pause(120);
        send(&[0x80 | ch, pitch as u8, 0]);
        let name = logic_pitch_name(pitch);
        let ending = format!(", {name}");
        let note = wait_for(12, 100, || {
            added_notes(&before, piano_roll_notes(&main).unwrap_or_default())
                .into_iter()
                .find(|n| n.ends_with(&ending))
        });
        match note {
            Some(note) => {
                entered.push(json!({"pitch": pitch, "name": name, "at": note_place(&note)}))
            }
            None => {
                missing = Some((pitch, name));
                break;
            }
        }
    }
    if !was_on && is_on() {
        step_box.press();
        pause(200);
    }
    o.extend(object(json!({
        "entered": entered, "midi_in_was_on": was_on, "position_after": control_bar::position_text(&main),
    })));
    if let Some((pitch, name)) = missing {
        return unverified_with(
            o,
            json!({"hint": format!("pitch {pitch} ({name}) did not appear in the Piano Roll: stopped there. Is the region open in the Piano Roll, and its track selected?")}),
        );
    }
    o.insert("verified".into(), true.into());
    o.insert("note".into(), "each note was read back in the Piano Roll. The step length is Logic's own setting; undo {activate: true} names the step to take back".into());
    Ok(ok(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(v: Value) -> Value {
        midi_command(&object(v)).unwrap_err().body["error"].clone()
    }

    #[test]
    fn nothing_is_sent_without_confirmation() {
        assert_eq!(code(json!({"action": "dance"})), "invalid_params");
        assert_eq!(
            code(json!({"action": "note", "pitch": 60})),
            "confirmation_required"
        );
        assert_eq!(
            code(json!({"action": "note", "pitch": 60, "confirmed": "true"})),
            "confirmation_required"
        );
        assert_eq!(port().source, 0);
    }

    #[test]
    fn whole_numbers_only() {
        assert_eq!(whole(&json!(64.0), 0, 127), Some(64));
        assert_eq!(whole(&json!(2.5), 0, 127), None);
        assert_eq!(whole(&json!(1e20), 0, i64::MAX), None);
        assert_eq!(whole(&json!(128), 0, 127), None);
    }

    #[test]
    fn sysex_messages() {
        assert!(is_sysex(&[0xF0, 0x7F, 0xF7]));
        assert!(!is_sysex(&[0xF0, 0x80, 0xF7]));
        assert!(!is_sysex(&[0x7F, 0x7F, 0xF7]));
    }

    #[test]
    fn locate_counts_hours_minutes_seconds_and_frames() {
        assert_eq!(mmc_locate(3600.0 + 83.5)[7..12], [0x21, 1, 23, 12, 0]);
    }

    #[test]
    fn ends_are_sent_before_starts() {
        let notes = midi_write::parse("60,0,100;62,100,100").unwrap();
        let kinds: Vec<u8> = timed_messages(&notes)
            .iter()
            .map(|(_, _, b)| b[0])
            .collect();
        assert_eq!(kinds, [0x90, 0x80, 0x90, 0x80]);
    }

    #[test]
    fn piano_roll_texts() {
        assert_eq!(logic_pitch_name(60), "C3");
        assert_eq!(logic_pitch_name(44), "G♯1");
        assert_eq!(note_place("Note at 111 1 1 1, C5"), "111 1 1 1");
        let texts = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            added_notes(&texts(&["a", "b"]), texts(&["a", "a", "b"])),
            ["a"]
        );
    }
}
