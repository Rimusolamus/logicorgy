use crate::commands::files::import_midi::import_midi_file;
use crate::commands::files::import_midi::Transit;
use crate::formats::midi_write;
use crate::formats::midi_write::NoteEvent;
use crate::logic::control_bar;
use crate::macos::ax::Element;
use crate::shared::clock::{file_stamp, now_seconds};
use crate::shared::reply::{fail, number, object, Object, Outcome};
use crate::shared::{params, places};
use serde_json::json;
use std::io::Write;

fn parse_signature(text: &str) -> Option<(i64, i64)> {
    let parts: Vec<i64> = text
        .split('/')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    match parts[..] {
        [n, d] if (1..=32).contains(&n) && [1, 2, 4, 8, 16, 32].contains(&d) => Some((n, d)),
        _ => None,
    }
}

pub fn sequence_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let notes = params::text(params, &["notes"]);
    if notes.is_empty() {
        return Err(fail(
            "invalid_params",
            "sequence requires notes: 'pitch,offsetMs,durMs[,vel[,ch]];…'",
        ));
    }
    let bar = params::int(params, &["bar"]).unwrap_or(1);
    if !(1..=9999).contains(&bar) {
        return Err(fail("invalid_params", "bar must be 1..9999"));
    }
    let tempo = params::double(params, &["tempo"])
        .or_else(|| control_bar::tempo_shown(main))
        .ok_or_else(|| {
            fail(
                "tempo_unreadable",
                "the project tempo could not be read in the control bar: give tempo: <bpm>",
            )
        })?;
    if !(5.0..=990.0).contains(&tempo) {
        return Err(fail(
            "invalid_params",
            "tempo must be a number from 5 to 990",
        ));
    }
    // Logic does not give its time signature through Accessibility: 4/4 unless the caller says otherwise.
    let signature_text = params::text(params, &["time_signature", "signature"]);
    let signature = if signature_text.is_empty() {
        (4, 4)
    } else {
        parse_signature(&signature_text).ok_or_else(|| {
            fail(
                "invalid_params",
                "time_signature must look like '4/4', '3/4', '6/8' or '12/8'",
            )
        })?
    };
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", format!("sequence creates a NEW MIDI track with a region at bar {bar}: call again with confirmed: true")));
    }
    let parsed = midi_write::parse(&notes).map_err(|e| fail("invalid_notes", e.hint))?;
    if let Some(violation) = midi_write::smf_timing_violation(&parsed) {
        return Err(fail("invalid_notes", violation));
    }
    if parsed.is_empty() || parsed.len() > 1024 {
        return Err(fail("invalid_notes", "1 to 1024 notes"));
    }
    let events: Vec<NoteEvent> = parsed
        .iter()
        .map(|n| {
            let (offset_ticks, duration_ticks) =
                midi_write::ms_to_ticks(n.offset_ms, n.duration_ms, tempo);
            NoteEvent {
                pitch: n.pitch,
                offset_ticks,
                duration_ticks,
                velocity: n.velocity,
                channel: n.channel,
            }
        })
        .collect();
    // The notes start at the beginning of the file and the IMPORT happens at the wanted bar: Logic drops empty leading bars.
    let data = midi_write::generate(&events, 1, tempo, signature)
        .map_err(|e| fail("smf_write_failed", e.to_string()))?;
    let dir = places::midi_import();
    let file = dir.join(format!("sequence-{}.mid", file_stamp(now_seconds())));
    if file.exists() {
        return Err(fail(
            "file_exists",
            format!("{} already exists: try again in a second", file.display()),
        ));
    }
    let mut transit = Transit::create(&dir).map_err(|e| fail("smf_write_failed", e.to_string()))?;
    let unwritable = |_| {
        fail(
            "smf_write_failed",
            format!("the MIDI file could not be written in {}", dir.display()),
        )
    };
    let mut handle = std::fs::File::create_new(&file).map_err(unwritable)?;
    transit.file = Some(file.clone());
    handle.write_all(&data).map_err(unwritable)?;
    drop(handle);
    let extra = object(json!({"notes_written": events.len(), "tempo": number(tempo), "bar": bar}));
    import_midi_file(app, main, &file, bar, "sequence", &extra)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_signatures() {
        assert_eq!(parse_signature("4/4"), Some((4, 4)));
        assert_eq!(parse_signature(" 12 / 8 "), Some((12, 8)));
        for bad in ["", "4", "4/3", "0/4", "33/4", "4/4/4", "a/b"] {
            assert_eq!(parse_signature(bad), None, "{bad}");
        }
    }

    #[test]
    fn transit_removes_only_what_it_created() {
        let root = std::env::temp_dir().join(format!("transit-test-{}", std::process::id()));
        let file = root.join("a.mid");
        let mut transit = Transit::create(&root).unwrap();
        std::fs::write(&file, "x").unwrap();
        transit.file = Some(file.clone());
        drop(transit);
        assert!(!root.exists());
        std::fs::create_dir(&root).unwrap();
        std::fs::write(&file, "x").unwrap();
        drop(Transit::create(&root).unwrap());
        assert!(file.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
