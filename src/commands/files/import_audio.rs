//! An audio file into the arrangement, by File > Import > Audio File…: at the playhead, on the selected track.
//!
//! Logic's file panel ignores the keys sent to Logic alone, so it is walked through Accessibility: a row of the
//! sidebar, then each folder and the file in column view. No dialog is answered, except the tempo question when the
//! caller gave `tempo`.

use crate::commands::call::{reach_logic, Blocked};
use crate::formats::stem_names::{extension_list, AUDIO_EXTENSIONS};
use crate::logic::dialogs::alert_report;
use crate::logic::file_panel::{
    cancel_file_panel, child_titled, commit_button, file_panel, selected_filename, set_panel_view,
    sidebar_root, wait_column_item,
};
use crate::logic::regions::{new_regions, region_snapshot, RegionInfo};
use crate::logic::{app, front};
use crate::macos::ax::Element;
use crate::macos::paths::{
    composed, contains_ignoring_case, expand_tilde, extension, last_component, standardized,
    without_extension,
};
use crate::macos::presence::{still_busy, ANY_INPUT};
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome};
use serde_json::{json, Value};
use std::path::Path;

fn region_json(r: &RegionInfo) -> Value {
    json!({"name": r.name, "track_index": r.track_index, "start_bar": r.start_bar, "end_bar": r.end_bar, "kind": r.kind})
}

pub fn import_audio_command(params: &Object) -> Outcome {
    let Request { path, tempo } = Request::read(params)?;
    let app = reach_logic("import_audio", Blocked::ByAlert, 2.0)?;
    if file_panel(&app).is_some() {
        return Err(fail(
            "file_panel_already_open",
            "a file panel is already open in Logic: close it first",
        ));
    }
    let before = region_snapshot();
    let panel = open_import_panel(&app)?;
    let committed = import_from_panel(&app, &panel, &path)?;
    let tempo_answer = wait_for_import(&app, &path, &tempo, &committed)?;

    let stem = without_extension(&last_component(&path));
    let looks_like_it = |r: &&RegionInfo| {
        contains_ignoring_case(&r.name, &stem) || contains_ignoring_case(&stem, &r.name)
    };
    let mut added = Vec::new();
    let mut after = before.clone();
    for _ in 0..20 {
        pause(250);
        after = region_snapshot();
        added = new_regions(&before, &after);
        if added.iter().any(|r| looks_like_it(&r)) {
            break;
        }
    }
    let mut out = object(json!({
        "tool": "logic", "command": "import_audio", "path": path, "import_button": committed,
        "track_count_before": before.track_count, "track_count_after": after.track_count,
        "tempo_dialog": tempo_answer.unwrap_or_else(|| if tempo.is_empty() { "not_requested" } else { "not_shown" }.into()),
        "added_regions": added.iter().map(region_json).collect::<Vec<_>>(),
    }));
    let Some(region) = added.iter().find(looks_like_it) else {
        let hint = if after.complete {
            format!("Import was pressed but no new region named like '{stem}' was read in the arrangement")
        } else {
            format!("Import was pressed but no new region named like '{stem}' was read in the VISIBLE arrangement area (the region may be outside the view): check on screen")
        };
        out.insert("hint".into(), hint.into());
        return Ok(unverified(out));
    };
    out.insert("region".into(), region_json(region));
    Ok(ok(out))
}

struct Request {
    path: String,
    /// "import" (a new song takes the file's tempo), "keep" (a configured one keeps its own), or nothing: Logic's question is
    /// then reported, not answered.
    tempo: String,
}

impl Request {
    fn read(params: &Object) -> Outcome<Request> {
        let path = expand_tilde(&params::text(params, &["path", "file"]));
        if !path.starts_with('/') {
            return Err(fail(
                "invalid_params",
                "import_audio requires `path`: the absolute path of an audio file",
            ));
        }
        if !Path::new(&path).exists() || Path::new(&path).is_dir() {
            return Err(fail("file_not_found", format!("no audio file at {path}")));
        }
        let ext = extension(&path).to_lowercase();
        if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            return Err(fail(
                "unsupported_format",
                format!(
                    "'.{ext}' is not an audio format this command imports ({})",
                    extension_list()
                ),
            ));
        }
        let tempo = params::text(params, &["tempo"]).to_lowercase();
        if !["", "import", "keep"].contains(&tempo.as_str()) {
            return Err(fail("invalid_params", "tempo must be 'import' (new song: take the file's tempo) or 'keep' (configured song: Don't Import)"));
        }
        if !params::confirmed(params) {
            return Err(fail("confirmation_required", "import_audio adds an audio region to the open project, at the playhead, on the selected track (Logic may create a new audio track): call again with confirmed: true"));
        }
        Ok(Request { path, tempo })
    }
}

/// Logic only revalidates "Audio File…" when it is in front and its File menu open: read as disabled otherwise, even with an
/// audio track selected. If it reads disabled and the user is not typing, Logic comes forward for an instant, File opens, and
/// the item is pressed in the open menu; the front app is given back at once.
fn open_import_panel(app: &Element) -> Outcome<Element> {
    let Some(leaf) = import_audio_menu_item(app) else {
        return Err(fail(
            "menu_not_found",
            "File > Import > Audio File… was not found in Logic's menu bar",
        ));
    };
    let is_enabled = |e: &Element| e.flag("AXEnabled") != Some(false);
    let mut pressed_in_open_menu = false;
    if !is_enabled(&leaf) && !still_busy(&ANY_INPUT, 5.0) {
        if let Some((file_item, file_menu)) = file_menu(app) {
            let logic_pid = app.pid().unwrap_or(0);
            let previous_front = front::active_pid(app, logic_pid);
            app::focus(app);
            pause(300);
            file_item.press();
            pause(300);
            match import_audio_menu_item(app).filter(|e| is_enabled(e)) {
                Some(fresh) => {
                    fresh.press();
                    pressed_in_open_menu = true;
                }
                None => {
                    file_menu.perform("AXCancel");
                    pause(150);
                }
            }
            front::give_front_back(previous_front, logic_pid);
        }
    }
    if !pressed_in_open_menu {
        if !is_enabled(&leaf) {
            return Err(fail("menu_disabled", "File > Import > Audio File… is disabled: Logic enables it only while an AUDIO track is selected and a project is open (seen on Logic 12 and 13, 15/11/2026). Select an audio track with track_select, then import again"));
        }
        leaf.press();
    }
    wait_for(60, 100, || file_panel(app)).ok_or_else(|| {
        alert_report(app, "after_menu", "import_audio", &Object::new()).unwrap_or_else(|| {
            fail(
                "panel_not_found",
                "the Import Audio File panel did not appear within 6 s",
            )
        })
    })
}

/// Column view for the way down, then the user's view again. Returns the title of the button pressed.
fn import_from_panel(app: &Element, panel: &Element, path: &str) -> Outcome<String> {
    let file = standardized(path);
    let file_name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = file
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some((row, root)) = sidebar_root(panel, &dir) else {
        cancel_file_panel(app);
        return Err(fail("no_sidebar_root", format!("no sidebar place of the file panel contains {dir} (home, Desktop, Downloads, Documents, Music, Applications or a mounted volume): move the file there. Panel closed, nothing imported")));
    };
    row.set_flag("AXSelected", true);
    let previous_view = set_panel_view(panel, app, "Columns");
    let restore_view = || {
        if let Some(view) = &previous_view {
            set_panel_view(panel, app, view);
        }
    };
    let dir = composed(&dir);
    let below = dir.strip_prefix(&composed(&root)).unwrap_or("");
    let steps: Vec<&str> = below
        .split('/')
        .filter(|s| !s.is_empty())
        .chain([file_name.as_str()])
        .collect();
    for (column, name) in steps.iter().enumerate() {
        let Some((list, group)) = wait_column_item(panel, column, name) else {
            restore_view();
            cancel_file_panel(app);
            return Err(fail("item_not_found", format!("'{name}' did not appear in column {} of the file panel (column view expected). Panel closed, nothing imported", column + 1)));
        };
        list.set_elements("AXSelectedChildren", &[group]);
    }

    let wanted = composed(&file_name);
    let selected = wait_for(50, 100, || {
        selected_filename(panel, steps.len() - 1).filter(|s| *s == wanted)
    })
    .is_some();
    restore_view();
    for _ in 0..if selected { 30 } else { 0 } {
        if let Some(button) = commit_button(panel).filter(|b| b.flag("AXEnabled") == Some(true)) {
            let title = button.title();
            button.press();
            return Ok(title);
        }
        pause(100);
    }
    cancel_file_panel(app);
    Err(fail("selection_not_confirmed", "the file was not shown as selected with an enabled Open/Import button within 7 s (panel closed, nothing imported)"))
}

/// A big file, or one that Logic converts to the project's sample rate, keeps the panel open far longer than 6 s (a 24 MB file
/// from an external disk): up to 60 s, and a Logic alert ends the wait. Returns the answer given to the tempo question.
fn wait_for_import(
    app: &Element,
    path: &str,
    tempo_choice: &str,
    committed: &str,
) -> Outcome<Option<String>> {
    let extra = object(json!({"import_button": committed, "path": path}));
    let alert = |stage: &str| alert_report(app, stage, "import_audio", &extra);
    let answer = || {
        (!tempo_choice.is_empty())
            .then(|| answer_tempo_dialog(app, tempo_choice))
            .flatten()
    };
    let mut panel_closed = false;
    let mut tempo_answer: Option<String> = None;
    for tick in 0..400 {
        pause(150);
        if tempo_answer.is_none() {
            tempo_answer = answer();
            if tempo_answer.is_some() {
                continue;
            }
        }
        if file_panel(app).is_none() {
            panel_closed = true;
            break;
        }
        if tick >= 40 && tick % 7 == 0 && alert("after_import_button").is_some() {
            break;
        }
    }
    if !panel_closed {
        if let Some(refusal) = alert("after_import_button") {
            return Err(refusal);
        }
        cancel_file_panel(app);
        return Err(fail("panel_still_open", format!("'{committed}' was pressed but the file panel stayed open: panel closed, check the arrangement")));
    }

    pause(400);
    if tempo_answer.is_none() {
        tempo_answer = answer();
        if tempo_answer.is_some() {
            pause(600);
        }
    }
    alert("after_import").map_or(Ok(tempo_answer), Err)
}

fn file_menu(app: &Element) -> Option<(Element, Element)> {
    let item = child_titled(&app.element("AXMenuBar")?, &["File", "Fichier"])?;
    let menu = item.child_with_role("AXMenu")?;
    Some((item, menu))
}

fn import_audio_menu_item(app: &Element) -> Option<Element> {
    let import = child_titled(&file_menu(app)?.1, &["Import", "Importer"])?;
    import
        .child_with_role("AXMenu")?
        .children()
        .into_iter()
        .find(|item| {
            let title = item.title();
            title.starts_with("Audio File") || title.starts_with("Fichier audio")
        })
}

/// "The added audio file contains tempo information. Do you want to import it into this project?" is the ONLY dialog
/// answered here. Returns the title of the button pressed.
fn answer_tempo_dialog(app: &Element, choice: &str) -> Option<String> {
    let alert = app.windows().into_iter().find(|w| {
        w.text("AXSubrole") == "AXDialog"
            && w.children_with_role("AXStaticText")
                .iter()
                .any(|e| e.value().contains("contains tempo information"))
    })?;
    let wanted = if choice == "import" {
        "Import"
    } else {
        "Don't Import"
    };
    let button = alert
        .children_with_role("AXButton")
        .into_iter()
        .find(|b| b.title().replace('\u{2019}', "'") == wanted)?;
    let title = button.title();
    button.press();
    Some(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_before_logic_is_reached() {
        let code = |v: Value| import_audio_command(&object(v)).unwrap_err().body["error"].clone();
        assert_eq!(code(json!({"path": "a.wav"})), "invalid_params");
        assert_eq!(code(json!({"path": "/nowhere/a.wav"})), "file_not_found");
        assert_eq!(code(json!({"path": "/etc/hosts"})), "unsupported_format");
    }
}
