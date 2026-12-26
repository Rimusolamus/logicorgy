//! ONE MIDI region of the project into a ".mid" file, by File > Export > Selection as MIDI File….
//!
//! Logic's save panel does not give the path of its folder through Accessibility. So the Desktop is chosen in its sidebar and
//! a unique name written; the file is found by that name, there or in the usual folders, read back and moved to the wanted
//! place. Nothing is ever overwritten.

use crate::commands::regions::select;
use crate::formats::midi_read::{midi_file_content, midi_file_summary, note_name, MidiContent};
use crate::logic::dialogs::alert_report;
use crate::logic::{app, controls, dialogs, file_panel, menu_bar};
use crate::macos::ax::Element;
use crate::macos::files::{move_without_replacing, random_hex};
use crate::macos::paths::{expand_tilde, standardized};
use crate::macos::presence;
use crate::macos::system::{pause, wait_for};
use crate::shared::clock::rounded;
use crate::shared::reply::{
    fail, number, object, ok, unverified, unverified_with, with, Object, Outcome,
};
use crate::shared::{params, places, text};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

fn export_search_folders(project_path: Option<&str>) -> Vec<PathBuf> {
    let home = places::user_home();
    let mut folders: Vec<PathBuf> = project_path
        .map(Path::new)
        .into_iter()
        .flat_map(|project| project.ancestors().skip(1).take(2))
        .map(Path::to_path_buf)
        .collect();
    folders.extend(
        [
            "Music/Logic",
            "Desktop",
            "Documents",
            "Downloads",
            "Music",
            "Music/Logic/Bounces",
        ]
        .iter()
        .map(|f| home.join(f)),
    );
    folders.push(home);
    let mut seen = HashSet::new();
    folders.retain(|f| seen.insert(standardized(&f.to_string_lossy())));
    folders
}

fn is_save_as_field(c: &dialogs::DialogControl) -> bool {
    c.kind == "field" && text::canon(&c.label).starts_with("save as")
}

/// The region selected alone, Logic's export panel filled with a unique name, then the file found where Logic wrote it.
/// Returns that file and the fields of the answer. A question from Logic is returned, never answered.
fn export_region_as_midi(
    app: &Element,
    main: &Element,
    region: &str,
    params: &Object,
    command: &str,
) -> Outcome<(PathBuf, Object)> {
    if presence::user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the menu was not opened, nothing exported",
        ));
    }
    select_alone(app, main, region, params, command)?;
    let panel = export_panel(app, command)?;
    let saved = save_under_unique_name(&panel);
    let (temporary, folder) = saved.inspect_err(|_| {
        controls::press_named_button(&panel, &["Cancel"]);
    })?;
    let mut folders = export_search_folders(app::project_path(main).as_deref());
    if !folder.is_empty() && !folder.contains('/') {
        folders.push(places::user_home().join("Music/Logic").join(&folder));
    }
    let o = object(
        json!({"tool": "logic", "command": command, "region": region, "panel_folder": folder}),
    );
    let file_name = format!("{temporary}.mid");
    for _ in 0..60 {
        pause(100);
        if let Some(report) = alert_report(app, "after_save", command, &Object::new()) {
            return Err(report);
        }
        let hit = folders
            .iter()
            .map(|f| f.join(&file_name))
            .find(|f| f.exists());
        if let Some(file) = hit {
            return Ok((file, o));
        }
    }
    let looked: Vec<String> = folders.iter().map(|f| f.display().to_string()).collect();
    Err(unverified(with(
        o,
        json!({"hint": format!("Logic closed the panel but no file named {file_name} was found in {}: look in the folder the panel showed ('{folder}')", looked.join(", "))}),
    )))
}

fn select_alone(
    app: &Element,
    main: &Element,
    region: &str,
    params: &Object,
    command: &str,
) -> Outcome<()> {
    let mut selection = object(json!({"region": region, "exclusive": true}));
    if let Some(index) = params.get("index") {
        selection.insert("index".into(), index.clone());
    }
    let selected = select::select_command(app, main, &selection).unwrap_or_else(|refusal| refusal);
    let alone = selected.body.get("verified") == Some(&Value::Bool(true))
        && selected.body.get("selected_count").and_then(Value::as_f64) == Some(1.0);
    if alone && !selected.is_error {
        return Ok(());
    }
    let mut r = selected.body;
    r.insert("command".into(), command.into());
    r.insert("stage".into(), "selection".into());
    if !r.get("hint").is_some_and(Value::is_string) {
        r.insert(
            "hint".into(),
            "the region could not be selected alone: nothing exported".into(),
        );
    }
    Err(unverified(r))
}

fn export_panel(app: &Element, command: &str) -> Outcome<Element> {
    let find_panel = || {
        dialogs::sheets(app)
            .into_iter()
            .chain(app.windows())
            .find(|w| {
                w.title().contains("MIDI")
                    && dialogs::dialog_controls(w).iter().any(is_save_as_field)
            })
    };
    if find_panel().is_none() {
        let path = ["File", "Export", "Selection as MIDI File…"];
        if let Some(why) = menu_bar::press_bar_item_fresh(app, &path, false) {
            let hint = if why == menu_bar::REALLY_DISABLED {
                "'File > Export > Selection as MIDI File…' is disabled (is the selected region a MIDI region?)".into()
            } else {
                why
            };
            return Err(fail("menu_failed", hint));
        }
    }
    wait_for(45, 100, find_panel).ok_or_else(|| {
        alert_report(app, "after_menu", command, &Object::new())
            .unwrap_or_else(|| fail("panel_not_found", "Logic's MIDI export panel did not open"))
    })
}

/// Fills the panel and presses Save. Returns the name given, which nothing else bears (the file is found by it), and the
/// folder the panel shows.
fn save_under_unique_name(panel: &Element) -> Outcome<(String, String)> {
    let controls = dialogs::dialog_controls(panel);
    let Some(field) = controls.iter().find(|c| is_save_as_field(c)) else {
        return Err(fail(
            "control_not_found",
            "the name field of the export panel was not found: cancelled",
        ));
    };
    let field = &field.element;
    let temporary = format!("nb-export-{}", random_hex(8));
    field.set_text("AXValue", &temporary);
    wait_for(6, 50, || (field.value() == temporary).then_some(()));
    let shown = field.value();
    if shown != temporary {
        return Err(fail(
            "name_not_written",
            format!("the name field reads '{shown}': cancelled, nothing exported"),
        ));
    }
    // The panel opens on the last folder used, which can be any: the Desktop is a place that is always searched.
    let desktop = places::desktop().to_string_lossy().into_owned();
    if let Some((row, root)) = file_panel::sidebar_root(panel, &desktop) {
        if root == desktop {
            row.set_flag("AXSelected", true);
            pause(400);
            if field.value() != temporary {
                field.set_text("AXValue", &temporary);
                pause(150);
            }
        }
    }
    let folder = dialogs::dialog_controls(panel)
        .into_iter()
        .find(|c| c.kind == "popup" && text::canon(&c.label).starts_with("where"))
        .map(|c| c.value)
        .unwrap_or_default();
    if !controls::press_named_button(panel, &["Save"]) {
        return Err(fail(
            "button_not_found",
            "the Save button of the export panel was not found: cancelled",
        ));
    }
    Ok((temporary, folder))
}

/// Logic may not have finished writing it: read once more after a moment.
fn read_back<T>(file: &Path, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let read = || parse(&fs::read(file).unwrap_or_default());
    read().or_else(|| {
        pause(300);
        read()
    })
}

/// Through a temporary file, removed afterwards. It keeps the region's position in the project (tick 0 is bar 1).
pub fn region_notes_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let region = params::text(params, &["region", "name"]);
    if region.is_empty() {
        return Err(fail("invalid_params", "region_notes needs region: the exact name of ONE MIDI region. region_notes {region: 'name', index?, limit?: 500}"));
    }
    let mut limit = 500;
    if params.contains_key("limit") {
        limit = params::int(params, &["limit"])
            .filter(|l| (1..=5000).contains(l))
            .ok_or_else(|| fail("invalid_params", "limit must be between 1 and 5000"))?;
    }
    let (file, mut o) = export_region_as_midi(app, main, &region, params, "region_notes")?;
    let content = read_back(&file, midi_file_content);
    let removed = fs::remove_file(&file).is_ok() || !file.exists();
    let Some(content) = content else {
        return Err(fail("unreadable_midi", format!("what Logic exported for '{region}' could not be read as a MIDI file (the temporary file was removed)")));
    };
    o.extend(notes_report(&content, limit));
    o.insert("temporary_file_removed".into(), removed.into());
    if content.notes.is_empty() {
        return unverified_with(
            o,
            json!({"hint": "the region was exported but holds no note: was the right region selected?"}),
        );
    }
    Ok(ok(o))
}

pub fn notes_report(content: &MidiContent, limit: i64) -> Object {
    let round3 = |x: f64| number(rounded(x, 3));
    let notes = &content.notes;
    let ticks_per_beat = content.division as f64 * 4.0 / content.denominator as f64;
    let ticks_per_bar = ticks_per_beat * content.numerator as f64;
    let channels: BTreeSet<i64> = notes.iter().map(|n| n.channel).collect();
    let many_channels = channels.len() > 1;
    let rows: Vec<Value> = notes
        .iter()
        .take(limit.max(0) as usize)
        .map(|n| {
            let bar = (n.tick as f64 / ticks_per_bar) as i64;
            let beat = (n.tick as f64 - bar as f64 * ticks_per_bar) / ticks_per_beat;
            let mut row = vec![
                (bar + 1).into(),
                round3(beat + 1.0),
                n.pitch.into(),
                note_name(n.pitch).into(),
                round3(n.length_ticks as f64 / ticks_per_beat),
                n.velocity.into(),
            ];
            if many_channels {
                row.push(n.channel.into());
            }
            Value::Array(row)
        })
        .collect();
    let mut columns = vec!["bar", "beat", "pitch", "name", "length_beats", "velocity"];
    if many_channels {
        columns.push("channel");
    }
    let beat_is = if content.denominator == 4 {
        "quarter note".to_string()
    } else {
        format!("1/{} note", content.denominator)
    };
    let returned = rows.len();
    let mut o = object(json!({
        "count": notes.len(), "returned": returned, "columns": columns, "notes": rows,
        "time_signature": format!("{}/{}", content.numerator, content.denominator),
        "note": format!("bar and beat are counted from bar 1 of the project in the time signature of the file's start (a time signature change before the region would shift them); a beat is one {beat_is}; pitch 60 is {}, as Logic shows it", note_name(60)),
        "as_played_note": "these are the notes as Logic plays them: its export applies the region's playback parameters (a region with Transpose +12 gives its notes 12 semitones higher than the Piano Roll shows). region_get reads those parameters",
    }));
    if !channels.is_empty() && !channels.iter().eq([&1]) {
        o.insert("channels".into(), json!(channels));
    }
    if let Some(bpm) = content.bpm {
        o.insert("tempo".into(), number(rounded(bpm, 4)));
    }
    let named = |pitch: i64| json!({"pitch": pitch, "name": note_name(pitch)});
    let last = notes.iter().map(|n| n.tick + n.length_ticks).max();
    if let (Some(first), Some(last)) = (notes.first(), last) {
        let pitches = || notes.iter().map(|n| n.pitch);
        o.extend(object(json!({
            "first_bar": (first.tick as f64 / ticks_per_bar) as i64 + 1,
            "end_bar": round3(last as f64 / ticks_per_bar + 1.0),
            "lowest": pitches().min().map(named),
            "highest": pitches().max().map(named),
        })));
    }
    if returned < notes.len() {
        o.insert("truncated".into(), true.into());
        o.insert(
            "hint".into(),
            format!("only the first {returned} notes are listed: raise limit (5000 at most)")
                .into(),
        );
    }
    o
}

pub fn export_midi_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let usage = "export_midi {region: 'name', index?, path: '/absolute/file.mid', confirmed: true}";
    let region = params::text(params, &["region", "name"]);
    if region.is_empty() {
        return Err(fail(
            "invalid_params",
            format!("export_midi needs region: the exact name of ONE MIDI region. {usage}"),
        ));
    }
    let mut path = expand_tilde(&params::text(params, &["path"]));
    if !path.starts_with('/') {
        return Err(fail(
            "invalid_params",
            format!("export_midi needs path: where to write the file. {usage}"),
        ));
    }
    if !path.to_lowercase().ends_with(".mid") {
        path += ".mid";
    }
    let wanted = standardized(&path);
    let shown = wanted.display().to_string();
    let folder = wanted.parent().unwrap_or(Path::new("/"));
    if !folder.is_dir() {
        return Err(fail(
            "folder_not_found",
            format!("the folder {} does not exist", folder.display()),
        ));
    }
    if wanted.exists() {
        return Err(fail(
            "file_exists",
            format!("{shown} already exists: nothing is ever overwritten, choose another name"),
        ));
    }
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", "export_midi changes the region selection and writes a file: call again with confirmed: true"));
    }
    let (written, mut o) = export_region_as_midi(app, main, &region, params, "export_midi")?;
    let left_at = written.display().to_string();

    let Some((format, tracks, division, notes, pitches)) = read_back(&written, midi_file_summary)
    else {
        return unverified_with(
            o,
            json!({"written_at": left_at, "hint": "the exported file is not a readable MIDI file: it was left where Logic wrote it"}),
        );
    };
    if let Err(e) = move_without_replacing(&written, &wanted) {
        let hint = if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{shown} appeared meanwhile: the export was left at written_at")
        } else {
            format!("the export could not be moved to {shown}: {e}")
        };
        return unverified_with(o, json!({"written_at": left_at, "hint": hint}));
    }
    o.extend(object(json!({
        "path": shown, "notes": notes, "pitches": pitches, "midi_format": format, "midi_tracks": tracks, "division": division,
    })));
    if notes == 0 {
        return unverified_with(
            o,
            json!({"hint": "the file was written but holds no note: was the right region selected?"}),
        );
    }
    Ok(ok(o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::midi_write::{generate, NoteEvent};

    #[test]
    fn the_projects_folder_is_searched_first() {
        let folders = export_search_folders(Some("/Volumes/Disk/Songs/A/A.logicx"));
        assert_eq!(folders[0], Path::new("/Volumes/Disk/Songs/A"));
        assert_eq!(folders[1], Path::new("/Volumes/Disk/Songs"));
        assert_eq!(folders.last(), Some(&places::user_home()));
    }

    #[test]
    fn notes_are_reported_with_their_bars() {
        let event = |pitch, offset_ticks, duration_ticks, velocity, channel| NoteEvent {
            pitch,
            offset_ticks,
            duration_ticks,
            velocity,
            channel,
        };
        let events = [
            event(60, 0, 480, 100, 0),
            event(64, 480, 240, 90, 0),
            event(67, 480, 960, 80, 0),
            event(48, 1440, 120, 70, 1),
        ];
        let data = generate(&events, 5, 96.5, (3, 4)).unwrap();
        let content = midi_file_content(&data).unwrap();
        let report = notes_report(&content, 3);
        assert_eq!(report["count"], 4);
        assert_eq!(report["returned"], 3);
        assert_eq!(report["truncated"], true);
        assert_eq!(report["time_signature"], "3/4");
        assert_eq!(report["first_bar"], 5);
        assert_eq!(report["channels"], json!([1, 2]));
        assert_eq!(
            report["columns"],
            json!([
                "bar",
                "beat",
                "pitch",
                "name",
                "length_beats",
                "velocity",
                "channel"
            ])
        );
        let rows = &report["notes"];
        assert_eq!(rows[0][0], 5);
        assert_eq!(rows[0][1], 1);
        assert_eq!(rows[0][3], "C3");
        assert_eq!(rows[1][1], 2);
        assert_eq!(rows[1][4], 0.5);
        assert_eq!(rows[2][4], 2);
        let whole = notes_report(&content, 10);
        assert_eq!(whole["notes"][3][0], 6);
        assert_eq!(whole["notes"][3][1], 1);
        assert_eq!(whole["lowest"]["name"], "C2");
    }
}
