//! The `project` command: read, new, open, save, close, and Logic itself (launch, quit).

use crate::commands::call::{reach_logic, Blocked, PATIENCE};
use crate::commands::project::close::close_project;
use crate::commands::project::create::new_project;
use crate::commands::project::open::{open_project, switch_project};
use crate::commands::project::save::{save_project, save_project_as};
use crate::logic::app::open_projects;
use crate::logic::dialogs::{new_track_sheet, open_question};
use crate::logic::{app, control_bar, dialogs, menu_bar, regions, strips};
use crate::macos::ax::Element;
use crate::shared::params;
use crate::shared::reply::{
    base, fail, merged, object, ok, opt_number, unverified, with, Object, Outcome,
};
use serde_json::{json, Value};

pub fn project_report(app: &Element, main: &Element) -> Object {
    let name = app::project_name(main);
    let path = app::project_path(main);
    let mut o = object(json!({
        "window": main.title(), "name": name, "saved_once": path.is_some(), "path": path,
    }));
    // "Save" is greyed once everything is written. Read with the menu closed, so it can date from the last opening.
    if let Some(save) = menu_bar::bar_item(app, &["File", "Save"]) {
        o.insert(
            "save_enabled_last_seen".into(),
            save.flag("AXEnabled").into(),
        );
    }
    let roles = ["AXButton", "AXCheckBox", "AXSlider"];
    if let Some(tempo) = control_bar::bar_control(main, "Tempo", &roles) {
        let shown = tempo.value().trim().parse::<f64>().ok();
        o.insert(
            "tempo".into(),
            opt_number(shown.or_else(|| tempo.number("AXValue"))),
        );
    }
    o.insert("playing".into(), control_bar::is_playing(main).into());
    if let Some(cycle) = control_bar::bar_control(main, "Cycle", &["AXCheckBox"]) {
        o.insert(
            "cycle_on".into(),
            (cycle.flag("AXValue") == Some(true)).into(),
        );
    }
    let open = open_projects();
    if open.len() > 1 {
        o.insert("open_projects".into(), open.into());
        o.insert("note".into(), format!("several projects are open: commands act on '{name}'. Use project {{action: 'switch', name}} to work on another one").into());
    }
    let (regions, tracks, _) = regions::regions(main);
    o.insert("tracks_visible".into(), tracks.into());
    o.insert("regions_visible".into(), regions.len().into());
    o.insert(
        "mixer_strips".into(),
        strips::mixer_strips(app).len().into(),
    );
    o
}

/// `new` and `open` must work when no project is open.
pub fn project_command(params: &Object) -> Outcome {
    let action = params::text(params, &["action"]).to_lowercase();
    let app = reach_logic("project", Blocked::Never, PATIENCE)?;
    let main = app::main_window(&app);
    if main.is_none() && !["new", "open"].contains(&action.as_str()) {
        return Err(app::not_reachable());
    }
    match main {
        Some(main) if action.is_empty() => Ok(ok(with(
            project_report(&app, &main),
            Value::Object(base("project")),
        ))),
        main => project_action_command(&app, main.as_ref(), &action, params),
    }
}

pub fn project_action_command(
    app: &Element,
    main: Option<&Element>,
    action: &str,
    params: &Object,
) -> Outcome {
    const ACTIONS: [&str; 6] = ["new", "open", "save", "save_as", "close", "switch"];
    if !ACTIONS.contains(&action) {
        return Err(fail(
            "invalid_params",
            format!(
                "project takes action: {} (nothing = read the project)",
                ACTIONS.join(" | ")
            ),
        ));
    }
    if action != "switch" && !params::confirmed(params) {
        return Err(fail("confirmation_required", format!("project {action} changes what is open or what is on disk: call again with confirmed: true")));
    }
    // Except the New Track sheet of a new project, which "new" fills itself.
    let own_sheet = action == "new" && new_track_sheet(app) && dialogs::alert(app).is_none();
    // Called again with `unsaved` while the save question is still open: close_project reads and answers it.
    let answered = action == "close"
        && dialogs::alert(app).is_some()
        && !params::text(params, &["unsaved"]).is_empty();
    if let Some(question) = (!own_sheet && !answered)
        .then(|| open_question(app))
        .flatten()
    {
        return Ok(unverified(merged(
            &question,
            json!({"tool": "logic", "command": "project", "action": action, "error": "logic_dialog_open",
                "hint": "a Logic dialog is already open: read it and answer with dialog, then call again"}),
        )));
    }
    let before = open_projects();
    let o = object(
        json!({"tool": "logic", "command": "project", "action": action, "open_before": before}),
    );
    let need_main = || main.ok_or_else(|| fail("no_project", "no project is open"));
    match action {
        "switch" => switch_project(app, params, o, &before),
        "new" => new_project(app, params, o, &before),
        "open" => open_project(app, params, o),
        "save" => save_project(app, need_main()?, o),
        "close" => close_project(app, need_main()?, params, o),
        _ => {
            need_main()?;
            save_project_as(app, params, o)
        }
    }
}
