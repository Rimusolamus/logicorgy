use crate::logic::control_bar::{bar_control, goto_bar, is_playing, not_reached, CONTROL_ROLES};
use crate::logic::file_panel::{navigate_and_commit, PanelOutcome};
use crate::logic::regions::RegionInfo;
use crate::logic::{dialogs, file_panel, regions};
use crate::macos::ax::Element;
use crate::macos::paths::expand_tilde;
use crate::macos::system::{pause, wait_for};
use crate::shared::clock::now_seconds;
use crate::shared::reply::{fail, number, object, ok, unverified, with, Object, Outcome};
use crate::shared::{params, places};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const ESCAPE: u16 = 53;

/// Logic lays the region at the playhead, which is first brought to `at_bar`.
pub fn import_midi_file(
    app: &Element,
    main: &Element,
    file: &Path,
    at_bar: i64,
    command: &str,
    extra: &Object,
) -> Outcome {
    if is_playing(main) == Some(true) {
        if let Some(stop) = bar_control(main, "Stop", &CONTROL_ROLES) {
            stop.press();
            wait_for(20, 100, || (is_playing(main) == Some(false)).then_some(()));
        }
    }
    let (home, position) = goto_bar(main, at_bar, 1);
    if !home {
        return Err(fail("goto_failed", not_reached(at_bar, &position)));
    }
    let before = regions::region_snapshot();
    let leaf = import_menu_item(app, "MIDI File")
        .ok_or_else(|| fail("menu_not_found", "File > Import > MIDI File… was not found"))?;
    leaf.press();
    let started = Instant::now();
    let at = || number((started.elapsed().as_secs_f64() * 100.0).round() / 100.0);
    let mut timing = Object::new();
    let Some(panel) = wait_for(150, 40, || file_panel::file_panel(app)) else {
        return Err(
            dialogs::alert_report(app, "after_menu", "import_midi", &Object::new())
                .unwrap_or_else(|| fail("panel_not_found", "the MIDI import panel did not appear")),
        );
    };
    timing.insert("panel".into(), at());
    let path = file.to_string_lossy();
    if let PanelOutcome::Failure(code, hint) = navigate_and_commit(app, &panel, &path) {
        return Err(fail(&code, hint));
    }
    timing.insert("committed".into(), at());
    // The MIDI import's own tempo question is declined: the project keeps its tempo.
    let mut tempo_declined = None;
    for _ in 0..45 {
        tempo_declined = decline_midi_tempo_dialog(app);
        if tempo_declined.is_some()
            || file_panel::file_panel(app).is_none()
                && dialogs::alert(app).is_none()
                && regions::region_snapshot().regions.len() > before.regions.len()
        {
            break;
        }
        pause(50);
    }
    if let Some(report) = dialogs::alert_report(
        app,
        "after_import",
        "import_midi",
        &object(json!({"path": path})),
    ) {
        return Err(report);
    }
    let mut added: Vec<RegionInfo> = Vec::new();
    let mut after_tracks = before.track_count;
    for _ in 0..50 {
        let after = regions::region_snapshot();
        after_tracks = after.track_count;
        added = regions::new_regions(&before, &after);
        added.retain(|r| r.kind == "midi");
        if !added.is_empty() {
            break;
        }
        pause(80);
    }
    timing.insert("region_read".into(), at());
    let rows: Vec<Value> = added
        .iter()
        .map(|r| json!({"name": r.name, "track_index": r.track_index, "start_bar": r.start_bar, "end_bar": r.end_bar}))
        .collect();
    let mut o = object(json!({
        "seconds_at": timing,
        "tool": "logic", "command": command,
        "track_count_before": before.track_count, "track_count_after": after_tracks,
        "tempo_dialog": tempo_declined.unwrap_or_else(|| "not_shown".into()),
        "added_regions": rows,
    }));
    o.extend(extra.clone());
    let Some(r) = added.first() else {
        return Ok(unverified(with(
            o,
            json!({"hint": "the import ran but no new MIDI region was read in the arrangement: check on screen"}),
        )));
    };
    o = with(
        o,
        json!({"created_track_index": r.track_index, "start_bar": r.start_bar, "end_bar": r.end_bar}),
    );
    if r.start_bar != at_bar {
        let hint = format!("the region was imported at bar {}, not at bar {at_bar} as asked: move it (select it, goto {{bar}}, local_menu Edit > Move > To Playhead) or undo", r.start_bar);
        return Ok(unverified(with(o, json!({"hint": hint}))));
    }
    Ok(ok(o))
}

/// Logic's file panel does not reach every folder: a copy in the transit folder is imported, then removed (the notes are
/// copied into the project).
pub fn import_midi_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", "import_midi creates new tracks and regions in the project: call again with confirmed: true"));
    }
    let path = expand_tilde(&params::text(params, &["path"]));
    if !path.starts_with('/') {
        return Err(fail(
            "invalid_params",
            "import_midi needs path: absolute path of a .mid or .midi file",
        ));
    }
    let source = Path::new(&path);
    let extension = source
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !["mid", "midi", "smf"].contains(&extension.as_str()) {
        return Err(fail(
            "invalid_params",
            "the file must end with .mid or .midi",
        ));
    }
    if !source.exists() || source.is_dir() {
        return Err(fail("file_not_found", format!("no file at {path}")));
    }
    let file_name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut head = [0u8; 4];
    let is_midi = std::fs::File::open(source)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && head == *b"MThd";
    if !is_midi {
        return Err(fail(
            "not_a_midi_file",
            format!("{file_name} does not start like a standard MIDI file"),
        ));
    }
    let bar = params::int(params, &["bar"]).unwrap_or(1);
    if !(1..=9999).contains(&bar) {
        return Err(fail("invalid_params", "bar must be 1..9999"));
    }
    let dir = places::midi_import();
    let copy = dir.join(format!("import-{}-{file_name}", now_seconds()));
    if copy.exists() {
        return Err(fail(
            "file_exists",
            format!("{} already exists: try again in a second", copy.display()),
        ));
    }
    let mut transit = Transit::create(&dir).map_err(|e| {
        fail(
            "copy_failed",
            format!("the transit folder could not be created: {e}"),
        )
    })?;
    std::fs::copy(source, &copy).map_err(|e| {
        fail(
            "copy_failed",
            format!("the file could not be copied for the import: {e}"),
        )
    })?;
    transit.file = Some(copy.clone());
    let extra = object(json!({"path": path, "bar": bar}));
    import_midi_file(app, main, &copy, bar, "import_midi", &extra)
}

fn import_menu_item(app: &Element, prefix: &str) -> Option<Element> {
    let titled = |e: &Element, title: &str| e.children().into_iter().find(|c| c.title() == title);
    let file = titled(&app.element("AXMenuBar")?, "File")?;
    let import = titled(&file.child_with_role("AXMenu")?, "Import")?;
    import
        .child_with_role("AXMenu")?
        .children()
        .into_iter()
        .find(|e| e.title().starts_with(prefix))
}

/// "No" or "Don't Import", and nothing else.
fn decline_midi_tempo_dialog(app: &Element) -> Option<String> {
    let dialog = app.windows().into_iter().find(|w| {
        w.text("AXSubrole") == "AXDialog"
            && w.children_with_role("AXStaticText")
                .iter()
                .any(|t| t.value().to_lowercase().contains("tempo"))
    })?;
    let (title, button) = dialog
        .children_with_role("AXButton")
        .into_iter()
        .map(|b| (b.title(), b))
        .find(|(t, _)| ["No", "Don't Import"].contains(&t.replace('\u{2019}', "'").as_str()))?;
    button.press();
    Some(title)
}

/// Removes, at the end of a call, only what that call created: its file, then the transit folder if it is empty.
#[derive(Default)]
pub struct Transit {
    pub file: Option<PathBuf>,
    folder: Option<PathBuf>,
}

impl Transit {
    pub fn create(folder: &Path) -> std::io::Result<Transit> {
        let ours = !folder.exists();
        std::fs::create_dir_all(folder)?;
        Ok(Transit {
            file: None,
            folder: ours.then(|| folder.to_path_buf()),
        })
    }
}

impl Drop for Transit {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir(folder);
        }
    }
}
