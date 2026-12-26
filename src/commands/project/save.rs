use crate::logic::app::window_of;
use crate::logic::dialogs::{open_question, sheets_and_windows};
use crate::logic::installation::{hand_to_logic, running_app_path};
use crate::logic::menu_bar::disabled_or;
use crate::logic::{app, controls, dialogs, menu_bar};
use crate::macos::ax::Element;
use crate::macos::files::{is_taken, last_write, move_item};
use crate::macos::paths;
use crate::macos::paths::expand_tilde;
use crate::macos::presence::user_is_busy;
use crate::macos::system::pause;
use crate::shared::clock::stamp_of;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use crate::shared::{params, text};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;

pub fn save_project(app: &Element, main: &Element, o: Object) -> Outcome {
    let name = app::project_name(main);
    let Some(path) = app::project_path(main) else {
        return Err(fail("never_saved", format!("'{name}' has never been saved: use project {{action: 'save_as', path: '/…/{name}.logicx', confirmed: true}}")));
    };
    let written_before = last_write(Path::new(&path));
    if let Some(why) = menu_bar::press_bar_item_fresh(app, &["File", "Save"], false) {
        if why == menu_bar::REALLY_DISABLED {
            return Ok(ok(merged(
                &o,
                json!({"name": name, "path": path, "saved": false, "note": "File > Save is disabled: Logic has nothing to save in this project"}),
            )));
        }
        return Err(fail("menu_failed", why));
    }
    let mut written_after = written_before;
    for _ in 0..40 {
        pause(250);
        if let Some(question) = open_question(app) {
            return Ok(unverified(merged(
                &o,
                json!({"dialog": question, "error": "logic_dialog_open", "hint": "Logic asks something while saving: read it and answer with dialog"}),
            )));
        }
        written_after = last_write(Path::new(&path));
        if written_after > written_before {
            break;
        }
    }
    let written = written_after > written_before;
    let o = merged(
        &o,
        json!({"name": name, "path": path, "saved": written,
            "written_before": stamp_of(written_before), "written_after": stamp_of(written_after)}),
    );
    Ok(if written {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": "no file of the project was written in the 10 s after File > Save"}),
        ))
    })
}

fn save_as_target(path: &str) -> Option<(String, String, String)> {
    let path = expand_tilde(path);
    if !path.starts_with('/') {
        return None;
    }
    let path = if path.ends_with(".logicx") {
        path
    } else {
        format!("{path}.logicx")
    };
    let (folder, file) = path.rsplit_once('/')?;
    let folder = paths::real_path(if folder.is_empty() { "/" } else { folder });
    let name = file.strip_suffix(".logicx")?.to_string();
    let wanted = format!("{}/{file}", folder.trim_end_matches('/'));
    Some((folder, wanted, name))
}

pub fn save_project_as(app: &Element, params: &Object, mut o: Object) -> Outcome {
    let (folder, wanted, name) = save_as_target(&params::text(params, &["path"])).ok_or_else(|| fail("invalid_params", "project save_as needs path: absolute path of the new project, like /Users/me/Music/Logic/My Song.logicx"))?;
    if !Path::new(&folder).is_dir() {
        return Err(fail(
            "folder_not_found",
            format!("the folder {folder} does not exist"),
        ));
    }
    if is_taken(&wanted) {
        return Err(fail(
            "file_exists",
            format!("{wanted} already exists: nothing is ever overwritten, choose another name"),
        ));
    }
    if name.is_empty() || name.contains(['/', ':']) {
        return Err(fail(
            "invalid_params",
            "the project name cannot contain / or :",
        ));
    }
    if user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the menu was not opened, nothing saved",
        ));
    }
    let field_of = |w: &Element| {
        dialogs::dialog_controls(w)
            .into_iter()
            .find(|c| c.kind == "field" && text::canon(&c.label).starts_with("save as"))
    };
    let save_panel = || {
        sheets_and_windows(app)
            .into_iter()
            .find(|w| field_of(w).is_some())
    };
    if save_panel().is_none() {
        if let Some(why) = menu_bar::press_bar_item_fresh(app, &["File", "Save As…"], false) {
            return Err(fail("menu_failed", disabled_or(why, "File > Save As…")));
        }
    }
    let Some(panel) = (0..30).find_map(|_| {
        pause(150);
        save_panel()
    }) else {
        return Err(fail("panel_not_found", "Logic's save panel did not open"));
    };
    let give_up = |code: &str, hint: String| {
        controls::press_named_button(&panel, &["Cancel"]);
        Err(fail(code, hint))
    };
    let Some(field) = field_of(&panel) else {
        return give_up(
            "control_not_found",
            "the name field of the save panel was not found: cancelled".into(),
        );
    };
    field.element.set_text("AXValue", &name);
    pause(300);
    let shown = field.element.value();
    if shown != name {
        return give_up(
            "name_not_written",
            format!("the name field reads '{shown}' instead of '{name}': cancelled, nothing saved"),
        );
    }
    let place = dialogs::dialog_controls(&panel)
        .into_iter()
        .find(|c| c.kind == "popup" && text::canon(&c.label).starts_with("where"))
        .map(|c| c.value)
        .unwrap_or_default();
    o.insert("panel_folder".into(), place.into());
    // The saved project is a file that was NOT open before: another open project of the same name is never taken for it,
    // nor moved.
    let paths_before: HashSet<String> = app::project_windows()
        .iter()
        .filter_map(app::project_path)
        .map(|p| paths::real_path(&p))
        .collect();
    if !controls::press_named_button(&panel, &["Save"]) {
        return give_up(
            "button_not_found",
            "the Save button of the panel was not found: cancelled".into(),
        );
    }
    let mut saved = None;
    for _ in 0..240 {
        pause(250);
        if let Some(alert) = dialogs::alert(app) {
            let question = dialogs::describe_dialog(&alert);
            controls::press_named_button(&alert, &["Cancel"]);
            pause(300);
            if let Some(still) = save_panel() {
                controls::press_named_button(&still, &["Cancel"]);
            }
            return Ok(unverified(merged(
                &o,
                json!({"dialog": question, "error": "logic_asked",
                "hint": "Logic asked a question while saving (a project of that name may already exist in the panel's folder): it was cancelled and nothing was saved"}),
            )));
        }
        if save_panel().is_none() {
            saved = app::project_windows()
                .iter()
                .filter(|w| app::project_name(w) == name)
                .filter_map(app::project_path)
                .map(|p| paths::real_path(&p))
                .find(|p| !paths_before.contains(p));
            if saved.is_some() {
                break;
            }
        }
    }
    let Some(saved) = saved else {
        return Ok(unverified(merged(
            &o,
            json!({"hint": format!("no project named '{name}' with a file was read within 60 s")}),
        )));
    };
    o.insert("name".into(), name.into());
    if saved == wanted {
        o.insert("path".into(), saved.into());
        return Ok(ok(o));
    }
    move_saved_project(app, &saved, &wanted, o)
}

/// The panel's folder cannot be chosen without typing: when it wrote elsewhere, the project is closed, its package moved to
/// the wanted place, and opened again from there.
fn move_saved_project(app: &Element, saved: &str, wanted: &str, mut o: Object) -> Outcome {
    o.insert("saved_first_at".into(), saved.into());
    let stayed = |o: &Object, extra: Value| {
        let mut r = merged(o, json!({"path": saved}));
        r.extend(object(extra));
        Ok(unverified(r))
    };
    if let Some(why) = menu_bar::press_bar_item_fresh(app, &["File", "Close Project"], false) {
        return stayed(
            &o,
            json!({"hint": format!("the project was saved at {saved}, but could not be closed to move it to {wanted}: {why}")}),
        );
    }
    let mut closed = false;
    for _ in 0..40 {
        pause(200);
        if window_of(saved).is_none() {
            closed = true;
            break;
        }
        if let Some(question) = open_question(app) {
            return stayed(
                &o,
                json!({"dialog": question, "error": "logic_dialog_open",
                "hint": format!("the project was saved at {saved}; Logic asks something before closing it, so it was not moved to {wanted}")}),
            );
        }
    }
    if !closed {
        return stayed(
            &o,
            json!({"hint": format!("the project was saved at {saved}, but its window did not close within 8 s, so it was not moved to {wanted}")}),
        );
    }
    if let Err(e) = move_item(saved, wanted) {
        return stayed(
            &o,
            json!({"hint": format!("the project is saved at {saved} but could not be moved to {wanted}: {e}. It is closed: open it with project {{action: 'open'}}")}),
        );
    }
    let app_path =
        running_app_path().ok_or_else(|| fail("logic_not_running", "Logic Pro is not running"))?;
    let _ = hand_to_logic(&app_path, Some(wanted));
    let reopened = (0..80).any(|_| {
        pause(250);
        window_of(wanted).is_some()
    });
    let o = merged(&o, json!({"path": wanted, "moved": true}));
    Ok(if reopened {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": format!("the project is at {wanted} but its window was not read after reopening: call project {{}} in a moment")}),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_as_needs_an_absolute_path() {
        assert_eq!(save_as_target("Song.logicx"), None);
        assert_eq!(save_as_target(""), None);
        let (folder, wanted, name) = save_as_target("/Applications/Song").unwrap();
        assert_eq!(folder, "/Applications");
        assert_eq!(wanted, "/Applications/Song.logicx");
        assert_eq!(name, "Song");
        assert_eq!(save_as_target("/Applications/.logicx").unwrap().2, "");
    }
}
