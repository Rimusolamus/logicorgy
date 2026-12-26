//! export_tracks: every track as an audio file, through a new staging folder on the Desktop.

use crate::logic::controls::{choose_popup, labelled, press_named_button, set_checkbox};
use crate::logic::dialogs::{dialog_reply, logic_is_rendering, open_dialog};
use crate::logic::focus::{open_dialog_by_menu, reshow_panel};
use crate::logic::track_report;
use crate::logic::{control_bar, dialogs, file_panel, regions, tracks};
use crate::macos::ax::Element;
use crate::macos::files::{is_writable_folder, move_without_replacing, names_in, size_of};
use crate::macos::paths;
use crate::macos::paths::{expand_tilde, standardized};
use crate::macos::search::{descendant, find_by_id, find_by_title, is_enabled, is_on};
use crate::macos::system::{pause, wait_for};
use crate::shared::clock::tenths;
use crate::shared::reply::{
    base, fail, hinted, needs_confirmation, number, ok, put, Object, Outcome, Reply,
};
use crate::shared::text::plural;
use crate::shared::{params, places};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const USAGE: &str = "export_tracks requires folder (absolute destination folder; created if its parent exists; existing files are never overwritten), optional file_type ('AIFF' | 'WAVE'…), bit_depth ('16-bit' | '24-bit'…), range (exact title of the Range pop-up), normalize ('Off' | 'Overload Protection Only' | 'On'), bypass_effects, automation (Include Volume/Pan Automation), tail (true | false), timeout_s (default 1200); confirmed: true. One file per track, named after the track.";

const POPUPS: [(&str, &str); 4] = [
    ("file_type", "File Type"),
    ("bit_depth", "Bit Depth"),
    ("range", "Range"),
    ("normalize", "Normalize"),
];

const BOXES: [(&str, &str); 3] = [
    ("bypass_effects", "Bypass Effect Plug-ins"),
    ("tail", "Include Audio Tail"),
    ("automation", "Include Volume/Pan Automation"),
];

pub fn export_tracks_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let raw = expand_tilde(&params::text(p, &["folder", "path"]));
    if !raw.starts_with('/') {
        return Err(fail("invalid_params", USAGE));
    }
    let destination = standardized(&raw);
    let shown = destination.display();
    if destination.exists() {
        if !is_writable_folder(&destination) {
            return Err(fail(
                "invalid_params",
                format!("folder exists but is not a writable folder: {shown}"),
            ));
        }
    } else if !destination.parent().is_some_and(is_writable_folder) {
        return Err(fail(
            "invalid_params",
            format!(
                "neither the folder nor its parent exists (or the parent is not writable): {shown}"
            ),
        ));
    }
    let timeout = match params::double(p, &["timeout_s"]) {
        None if !p.contains_key("timeout_s") => 1200.0,
        Some(t) if (10.0..=7200.0).contains(&t) => t,
        _ => {
            return Err(fail(
                "invalid_params",
                "timeout_s must be between 10 and 7200",
            ))
        }
    };
    if params::boolean(p, &["dry_run"]) == Some(true) {
        return Ok(plan(app, main, p, &destination, timeout));
    }
    if !params::confirmed(p) {
        return Err(needs_confirmation(
            "export_tracks renders every track to an audio file: call again with confirmed: true",
        ));
    }
    let stage = Stage::create()?;
    let mut hidden = None;
    let result = export(app, main, p, &destination, timeout, &stage, &mut hidden);
    reshow_panel(hidden.as_deref(), main);
    result
}

fn extension_of(file_type: &str) -> Option<&'static str> {
    let file_type = file_type.to_uppercase();
    [("AIF", "aif"), ("WAV", "wav"), ("CAF", "caf")]
        .into_iter()
        .find(|(start, _)| file_type.starts_with(start))
        .map(|(_, extension)| extension)
}

/// Same extension if known, otherwise any audio one.
fn clashes(existing: &[String], track: &str, extension: Option<&str>) -> Vec<String> {
    const AUDIO: [&str; 6] = ["wav", "aif", "aiff", "caf", "mp3", "m4a"];
    existing
        .iter()
        .filter(|file| {
            let path = Path::new(file);
            let has = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            path.file_stem()
                .is_some_and(|s| s.to_string_lossy() == track)
                && extension.map_or(AUDIO.contains(&has.as_str()), |e| e == has)
        })
        .cloned()
        .collect()
}

/// The answer to `dry_run`.
fn plan(app: &Element, main: &Element, p: &Object, destination: &Path, timeout: f64) -> Reply {
    let (mut warnings, mut blockers) = (Vec::<String>::new(), Vec::<String>::new());
    if let Some(dialog) = open_dialog(app) {
        let said = dialogs::first_words(&dialog, 120);
        blockers.push(format!(
            "a Logic dialog is open{said}: answer it first (dialog {{}})"
        ));
    }
    if control_bar::is_recording(main) == Some(true) {
        blockers.push("Logic is recording".into());
    } else if control_bar::is_playing(main) == Some(true) {
        warnings.push("Logic is playing: stop first (transport {action: 'stop'})".into());
    }
    let (regions, track_count, lane_count) = regions::regions(main);
    let rows: Vec<Object> = tracks::track_headers(main)
        .iter()
        .map(|h| track_report::track_row(&h.element, &regions))
        .collect();
    if rows.is_empty() {
        blockers.push("no track is shown in the track list".into());
    }
    let extension = extension_of(&params::text(p, &["file_type"]));
    let existing: Vec<String> = names_in(destination)
        .into_iter()
        .filter(|n| !n.starts_with('.'))
        .collect();
    let is = |row: &Object, key: &str| row.get(key) == Some(&Value::Bool(true));
    let Planned {
        files: planned,
        empty,
        clashing,
        shared,
    } = Planned::from_rows(&rows, &existing, extension);
    let soloed = rows.iter().filter(|r| is(r, "solo")).count();
    let muted = rows.iter().filter(|r| is(r, "mute")).count();
    if soloed > 0 {
        warnings.push(format!(
            "{} soloed: check what the others render (project_cleanup clear_solo)",
            plural(soloed, "track")
        ));
    }
    if muted > 0 {
        warnings.push(format!(
            "{} muted: Logic may leave them out or render silence",
            plural(muted, "track")
        ));
    }
    if empty > 0 {
        warnings.push(format!(
            "{} without a visible region: silent files, or none",
            plural(empty, "track")
        ));
    }
    if !shared.is_empty() {
        warnings.push(format!("several tracks share a name ({}): they give ONE file between them. Rename them first (project_cleanup rename_duplicates_…)", shared.join(", ")));
    }
    if clashing > 0 {
        warnings.push(format!("{} of the same name already in the folder: they are never overwritten; the new ones would be reported as left in the staging folder", plural(clashing, "file")));
    }
    if lane_count < track_count {
        warnings.push(format!("only {lane_count} of {track_count} lanes are visible: regions of the hidden lanes were not counted"));
    }
    let folder_exists = destination.exists();
    let mut o = base("export_tracks");
    put(&mut o, "dry_run", true);
    put(&mut o, "folder", destination.to_string_lossy());
    put(&mut o, "folder_exists", folder_exists);
    put(&mut o, "would_create_folder", !folder_exists);
    put(&mut o, "timeout_s", number(timeout));
    put(&mut o, "requested_settings", requested_settings(p));
    put(&mut o, "settings_note", "options you do not give keep the value the export panel shows (it remembers the last export); they are read back in the real run");
    put(&mut o, "count", planned.len());
    put(&mut o, "tracks", planned);
    put(&mut o, "warnings", warnings);
    put(&mut o, "ready", blockers.is_empty());
    put(&mut o, "blockers", blockers);
    put(&mut o, "note", "nothing was opened, written or changed. Run it for real with the same parameters and confirmed: true instead of dry_run");
    ok(o)
}

fn requested_settings(p: &Object) -> Object {
    let mut settings = Object::new();
    for (key, _) in POPUPS {
        let wanted = params::text(p, &[key]);
        if !wanted.is_empty() {
            put(&mut settings, key, wanted);
        }
    }
    for (key, _) in BOXES {
        if let Some(wanted) = params::boolean(p, &[key]) {
            put(&mut settings, key, wanted);
        }
    }
    settings
}

struct Planned {
    files: Vec<Value>,
    empty: usize,
    clashing: usize,
    shared: Vec<String>,
}

impl Planned {
    fn from_rows(rows: &[Object], existing: &[String], extension: Option<&str>) -> Planned {
        let is = |row: &Object, key: &str| row.get(key) == Some(&Value::Bool(true));
        let name_of = |row: &Object| {
            row.get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let mut name_count: BTreeMap<String, usize> = BTreeMap::new();
        for row in rows {
            *name_count.entry(name_of(row)).or_default() += 1;
        }
        let (mut empty, mut clashing) = (0, 0);
        let mut planned: Vec<Value> = Vec::new();
        for row in rows {
            let name = name_of(row);
            let mut item = Object::new();
            put(
                &mut item,
                "index",
                row.get("index").cloned().unwrap_or((-1).into()),
            );
            let file = extension.map_or(
                format!("{name}.<extension of the panel's File Type>"),
                |e| format!("{name}.{e}"),
            );
            put(&mut item, "file", file);
            let regions = row
                .get("regions")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            empty += usize::from(regions == 0);
            put(&mut item, "regions_visible", regions);
            if is(row, "mute") {
                put(&mut item, "muted", true);
            }
            if is(row, "solo") {
                put(&mut item, "solo", true);
            }
            if name_count[&name] > 1 {
                put(&mut item, "name_shared_with_other_tracks", true);
            }
            let there = clashes(existing, &name, extension);
            if !there.is_empty() {
                clashing += 1;
                put(&mut item, "already_in_folder", there);
            }
            put(&mut item, "track", name);
            planned.push(item.into());
        }
        let shared = name_count
            .into_iter()
            .filter(|(_, n)| *n > 1)
            .map(|(name, _)| name)
            .collect();
        Planned {
            files: planned,
            empty,
            clashing,
            shared,
        }
    }
}

/// The new folder of the Desktop where Logic writes, before each file is moved.
struct Stage {
    name: String,
    folder: PathBuf,
    desktop: PathBuf,
    desktop_before: HashSet<String>,
}

impl Stage {
    fn create() -> Outcome<Stage> {
        let desktop = places::desktop();
        let name = places::staging_name("export");
        let folder = desktop.join(&name);
        if folder.exists() {
            return Err(fail(
                "file_exists",
                format!(
                    "the staging folder {} already exists: try again",
                    folder.display()
                ),
            ));
        }
        fs::create_dir(&folder).map_err(|e| {
            fail(
                "staging_failed",
                format!("the staging folder could not be created on the Desktop: {e}"),
            )
        })?;
        let desktop_before = names_in(&desktop).into_iter().collect();
        Ok(Stage {
            name,
            folder,
            desktop,
            desktop_before,
        })
    }

    fn path(&self) -> String {
        self.folder.to_string_lossy().into_owned()
    }

    /// Hidden files count too: a track named ".Intro" gives ".Intro.wav". Only the Finder's view file is ignored.
    fn files(&self) -> Vec<String> {
        names_in(&self.folder)
            .into_iter()
            .filter(|n| n != ".DS_Store")
            .collect()
    }

    fn bytes(&self) -> i64 {
        self.files()
            .iter()
            .map(|n| size_of(&self.folder.join(n)).max(0))
            .sum()
    }

    /// `remove_dir` refuses a folder that is not empty: nothing Logic wrote can be deleted here.
    fn drop_if_empty(&self) {
        if self.files().is_empty() {
            let _ = fs::remove_file(self.folder.join(".DS_Store"));
            let _ = fs::remove_dir(&self.folder);
        }
    }

    /// What appeared on the Desktop itself, in case Logic did not take the chosen folder: reported, not moved.
    fn strays(&self) -> Vec<String> {
        names_in(&self.desktop)
            .into_iter()
            .filter(|n| !self.desktop_before.contains(n) && *n != self.name && n != ".DS_Store")
            .collect()
    }
}

fn export_panel(app: &Element) -> Option<Element> {
    app.windows().into_iter().find(|w| {
        w.text("AXIdentifier") == "open-panel"
            && descendant(w, 4, |e| {
                let [id, title] = e.texts(["AXIdentifier", "AXTitle"]);
                id == "OKButton" && title == "Export"
            })
            .is_some()
    })
}

/// A question attached to the panel: described, never answered (its Cancel button must not be pressed).
fn sheet_on(panel: &Element) -> Option<Element> {
    panel.child_with_role("AXSheet")
}

fn press_cancel(panel: &Element) -> bool {
    let button = panel.children().into_iter().find_map(|c| {
        std::iter::once(c.clone())
            .chain(c.children())
            .find(|e| e.text("AXIdentifier") == "CancelButton")
    });
    if let Some(b) = &button {
        b.press();
    }
    button.is_some()
}

fn cancelled(app: &Element, stage: &Stage, code: &str, hint: String) -> Reply {
    for _ in 0..3 {
        let Some(panel) = export_panel(app) else {
            break;
        };
        if let Some(sheet) = sheet_on(&panel) {
            let mut reply = dialog_reply(&sheet, "export_tracks", "logic_dialog_open", Some(&format!("{hint}. Logic shows a question on the export panel: read it and answer with `dialog` (never answered automatically); the panel is still open.")));
            put(&mut reply.body, "staged_folder", stage.path());
            return reply;
        }
        if !press_cancel(&panel) {
            press_named_button(&panel, &["Cancel"]);
        }
        pause(450);
    }
    stage.drop_if_empty();
    fail(
        code,
        format!("{hint}. The export panel was cancelled: nothing exported."),
    )
}

fn export(
    app: &Element,
    main: &Element,
    p: &Object,
    destination: &Path,
    timeout: f64,
    stage: &Stage,
    hidden: &mut Option<String>,
) -> Outcome {
    let (panel, hidden_panel, why) = open_dialog_by_menu(
        app,
        main,
        &["File", "Export", "All Tracks as Audio Files…"],
        &|| export_panel(app),
    );
    *hidden = hidden_panel;
    if let Some(why) = why {
        stage.drop_if_empty();
        return Err(fail("menu_failed", why));
    }
    let Some(panel) = panel else {
        stage.drop_if_empty();
        if let Some(alert) = dialogs::alert(app) {
            return Ok(dialog_reply(
                &alert,
                "export_tracks",
                "logic_dialog_open",
                None,
            ));
        }
        return Err(fail(
            "panel_not_found",
            "the export panel did not appear within 5 s (look at the screen)",
        ));
    };
    let (go, settings) = fill_panel(app, &panel, p, stage)
        .map_err(|(code, hint)| cancelled(app, stage, code, hint))?;
    go.press();

    let mut o = base("export_tracks");
    put(&mut o, "settings", settings);
    if let Some(panel) = hidden {
        put(&mut o, "note", format!("the {panel} panel was hidden during the command to give the Tracks area the keyboard focus, and is shown again at the end"));
    }
    if wait_for(40, 150, || export_panel(app).is_none().then_some(())).is_none() {
        return Ok(still_open(app, stage, o));
    }
    if let Err(answer) = wait_for_files(app, stage, timeout, &mut o) {
        return Ok(answer);
    }
    move_files(stage, destination, o)
}

fn still_open(app: &Element, stage: &Stage, mut o: Object) -> Reply {
    let mut hint = "the export panel did not close after Export: it was cancelled";
    if let Some(still) = export_panel(app) {
        if let Some(sheet) = sheet_on(&still) {
            put(&mut o, "dialog", dialogs::describe_dialog(&sheet));
            hint = "Logic shows a question on the export panel after Export: read it and answer with `dialog` (never answered automatically); the panel is still open";
        } else {
            put(&mut o, "dialog", dialogs::describe_dialog(&still));
            press_cancel(&still);
            pause(500);
        }
    }
    put(&mut o, "error", "panel_still_open");
    put(&mut o, "staged_folder", stage.path());
    put(&mut o, "staged_files", stage.files());
    put(&mut o, "new_on_desktop", stage.strays());
    stage.drop_if_empty();
    hinted(o, hint)
}

type Problem = (&'static str, String);

/// Returns the Export button and the settings read back.
fn fill_panel(
    app: &Element,
    panel: &Element,
    p: &Object,
    stage: &Stage,
) -> Result<(Element, Object), Problem> {
    let desktop = stage.desktop.to_string_lossy();
    let (row, _) = file_panel::sidebar_root(panel, &stage.path())
        .filter(|(_, root)| *root == desktop)
        .ok_or_else(|| {
            (
                "no_sidebar_root",
                "the export panel has no 'Desktop' place in its sidebar".to_string(),
            )
        })?;
    row.set_flag("AXSelected", true);
    let previous_view = file_panel::set_panel_view(panel, app, "Columns");
    let (list, group) =
        file_panel::wait_column_item(panel, 0, &stage.name).ok_or_else(|| {
            ("item_not_found", "the staging folder did not appear in the first column of the panel (column view expected)".to_string())
        })?;
    list.set_elements("AXSelectedChildren", &[group]);
    let wanted = paths::composed(&stage.name);
    let is_selected = || file_panel::selected_filename(panel, 0).as_ref() == Some(&wanted);
    if wait_for(30, 150, || is_selected().then_some(())).is_none() {
        return Err((
            "folder_not_selected",
            "the staging folder did not read back as selected in the panel".into(),
        ));
    }
    if let Some(view) = previous_view {
        file_panel::set_panel_view(panel, app, &view);
    }

    let mut settings = Object::new();
    for (key, label) in POPUPS {
        let wanted = params::text(p, &[key]);
        if wanted.is_empty() {
            continue;
        }
        let popup = labelled(panel, label, "popup").ok_or_else(|| {
            (
                "control_not_found",
                format!("the '{label}' pop-up was not found in the export panel"),
            )
        })?;
        if let Some(why) = choose_popup(&popup, &wanted, app) {
            return Err(("option_not_written", format!("{label}: {why}")));
        }
    }
    for (_, label) in POPUPS {
        if let Some(popup) = labelled(panel, label, "popup") {
            put(&mut settings, label, popup.value());
        }
    }
    // Always off: the project would refer to files that are moved afterwards.
    let mut boxes = vec![("Add resulting files to Project Browser", false)];
    boxes.extend(
        BOXES
            .iter()
            .filter_map(|(key, title)| Some((*title, params::boolean(p, &[key])?))),
    );
    for (title, wanted) in boxes {
        let checkbox = find_by_title(panel, 5, "AXCheckBox", &|t| t == title).ok_or_else(|| {
            (
                "option_not_found",
                format!("the '{title}' checkbox was not found in the export panel"),
            )
        })?;
        if !set_checkbox(&checkbox, wanted) {
            return Err((
                "option_not_written",
                format!("the '{title}' checkbox did not read back as requested"),
            ));
        }
        put(&mut settings, title, is_on(&checkbox));
    }
    let go = find_by_id(panel, 4, "OKButton").filter(|b| is_selected() && is_enabled(b));
    go.map(|go| (go, settings)).ok_or_else(|| {
        (
            "control_not_found",
            "the Export button is not available, or the staging folder is no longer selected"
                .into(),
        )
    })
}

/// Number and size of the files stable for 5 s, and no dialog or rendering window. `Err` is the answer to give.
fn wait_for_files(app: &Element, stage: &Stage, timeout: f64, o: &mut Object) -> Outcome<()> {
    let start = Instant::now();
    let mut last = (0, -1);
    let mut stable_since: Option<Instant> = None;
    let mut done = false;
    while start.elapsed().as_secs_f64() < timeout {
        pause(700);
        if let Some(alert) = dialogs::alert(app) {
            put(o, "dialog", dialogs::describe_dialog(&alert));
            put(o, "error", "logic_dialog_open");
            put(o, "staged_folder", stage.path());
            put(o, "staged_files", stage.files());
            put(o, "new_on_desktop", stage.strays());
            return Err(hinted(std::mem::take(o), "Logic asks a question during the export: read it and answer with `dialog` (never answered automatically). Files already written are in staged_folder."));
        }
        let now = (stage.files().len(), stage.bytes());
        if now.0 > 0 && now == last && !logic_is_rendering(app) {
            if stable_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                .as_secs()
                >= 5
            {
                done = true;
                break;
            }
        } else {
            stable_since = None;
        }
        last = now;
    }
    put(o, "seconds", tenths(start));
    let strays = stage.strays();
    if !strays.is_empty() {
        put(o, "new_on_desktop", strays);
    }
    if done {
        return Ok(());
    }
    put(o, "staged_folder", stage.path());
    put(o, "staged_files", stage.files());
    Err(hinted(
        std::mem::take(o),
        format!(
            "no stable set of files within {} s: look at the screen; nothing was moved",
            timeout as i64
        ),
    ))
}

fn move_files(stage: &Stage, destination: &Path, mut o: Object) -> Outcome {
    if !destination.exists() {
        if let Err(e) = fs::create_dir(destination) {
            put(&mut o, "staged_folder", stage.path());
            put(&mut o, "staged_files", stage.files());
            return Ok(hinted(
                o,
                format!("the destination folder could not be created: {e}"),
            ));
        }
    }
    let (mut moved, mut kept) = (Vec::<Value>::new(), Vec::<String>::new());
    for name in stage.files() {
        let from = stage.folder.join(&name);
        let bytes = size_of(&from).max(0);
        if move_without_replacing(&from, &destination.join(&name)).is_ok() {
            moved.push(serde_json::json!({"name": name, "bytes": bytes}));
        } else {
            kept.push(name);
        }
    }
    stage.drop_if_empty();
    put(&mut o, "folder", destination.to_string_lossy());
    put(&mut o, "count", moved.len());
    put(&mut o, "files", moved);
    if kept.is_empty() {
        return Ok(ok(o));
    }
    let hint = format!("{} file(s) were NOT moved because a file of the same name already exists in the destination (never overwritten): they stay in staged_folder", kept.len());
    put(&mut o, "staged_folder", stage.path());
    put(&mut o, "not_moved", kept);
    Ok(hinted(o, hint))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_already_there_are_named() {
        let there = ["Bass.wav", "Bass.aif", "Bass.txt", "Bass 2.wav"].map(String::from);
        assert_eq!(clashes(&there, "Bass", None), ["Bass.wav", "Bass.aif"]);
        assert_eq!(clashes(&there, "Bass", Some("wav")), ["Bass.wav"]);
        assert!(clashes(&there, "Drums", None).is_empty());
        assert_eq!(extension_of("Wave"), Some("wav"));
        assert_eq!(extension_of("AIFF"), Some("aif"));
        assert_eq!(extension_of(""), None);
    }
}
