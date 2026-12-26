use crate::logic::app;
use crate::logic::app::open_projects;
use crate::logic::app::window_of;
use crate::logic::dialogs::open_question;
use crate::logic::installation::{hand_to_logic, running_app_path};
use crate::macos::ax::Element;
use crate::macos::paths;
use crate::macos::paths::expand_tilde;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, ok, unverified, Object, Outcome};
use serde_json::json;
use std::path::Path;

pub fn switch_project(app: &Element, params: &Object, mut o: Object, before: &[String]) -> Outcome {
    let name = params::text(params, &["name"]);
    if name.is_empty() {
        return Err(fail(
            "invalid_params",
            format!("project switch needs name: one of {}", before.join(" | ")),
        ));
    }
    let hits: Vec<Element> = app::project_windows()
        .into_iter()
        .filter(|w| app::project_name(w) == name)
        .collect();
    let [window] = hits.as_slice() else {
        return Err(fail(
            "project_not_open",
            format!(
                "{} open projects are named '{name}'. Open projects: {}",
                hits.len(),
                before.join(" | ")
            ),
        ));
    };
    window.perform("AXRaise");
    window.set_flag("AXMain", true);
    let current = || app::main_window(app).map(|w| app::project_name(&w));
    for _ in 0..10 {
        pause(100);
        if current().as_deref() == Some(&name) {
            break;
        }
    }
    let now = current().unwrap_or_default();
    o.insert("current".into(), now.clone().into());
    Ok(if now == name {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": format!("the current project still reads '{now}'")}),
        ))
    })
}

pub fn open_project(app: &Element, params: &Object, mut o: Object) -> Outcome {
    let path = expand_tilde(&params::text(params, &["path"]));
    if !path.starts_with('/') || !path.ends_with(".logicx") {
        return Err(fail(
            "invalid_params",
            "project open needs path: absolute path of a .logicx project",
        ));
    }
    if !Path::new(&path).exists() {
        return Err(fail("file_not_found", format!("no project at {path}")));
    }
    let wanted = paths::real_path(&path);
    if let Some(already) = window_of(&wanted) {
        already.perform("AXRaise");
        already.set_flag("AXMain", true);
        let is_main = (0..10).any(|_| {
            pause(100);
            app::main_window(app)
                .and_then(|w| app::project_path(&w))
                .is_some_and(|p| paths::real_path(&p) == wanted)
        });
        let r = merged(
            &o,
            json!({"path": path, "name": app::project_name(&already), "note": "this project is already open: it is now the project commands act on"}),
        );
        return Ok(if is_main {
            ok(r)
        } else {
            unverified(merged(
                &r,
                json!({"hint": "the project is open but did not read back as Logic's main window"}),
            ))
        });
    }
    let app_path =
        running_app_path().ok_or_else(|| fail("logic_not_running", "Logic Pro is not running"))?;
    hand_to_logic(&app_path, Some(&path)).map_err(|e| {
        fail(
            "open_failed",
            format!("macOS could not hand the project to Logic: {e}"),
        )
    })?;
    // A window without a text or a button is Logic's loading progress, not a question.
    let asks = |d: &Object| {
        ["buttons", "texts"]
            .iter()
            .any(|k| d[*k].as_array().is_some_and(|a| !a.is_empty()))
    };
    for _ in 0..180 {
        pause(250);
        if let Some(question) = open_question(app).filter(asks) {
            return Ok(unverified(merged(
                &o,
                json!({"dialog": question, "path": path, "error": "logic_dialog_open",
                    "hint": "Logic asks something before opening (for instance whether to close the current project): read it and answer with dialog"}),
            )));
        }
        if window_of(&wanted).is_some() {
            break;
        }
    }
    o.insert("open_after".into(), open_projects().into());
    o.insert("path".into(), path.into());
    let Some(window) = window_of(&wanted) else {
        return Ok(unverified(merged(
            &o,
            json!({"hint": "no project window reads this file after 45 s (a large project may still be loading: call project {} in a moment)"}),
        )));
    };
    o.insert("name".into(), app::project_name(&window).into());
    Ok(ok(o))
}
