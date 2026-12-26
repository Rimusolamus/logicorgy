use crate::commands::project::save::save_project_as;
use crate::commands::tracks::new_tracks;
use crate::logic::app::open_projects;
use crate::logic::app::window_of;
use crate::logic::dialogs::{new_track_sheet, open_question, sheets_and_windows};
use crate::logic::menu_bar::disabled_or;
use crate::logic::{app, controls, dialogs, file_panel, menu_bar};
use crate::macos::ax::Element;
use crate::macos::files::is_taken;
use crate::macos::paths;
use crate::macos::paths::{expand_tilde, lexically_clean};
use crate::macos::presence::user_is_busy;
use crate::macos::search::quick_find;
use crate::macos::system::pause;
use crate::shared::clock::Stopwatch;
use crate::shared::reply::{fail, merged, object, ok, reply_of, unverified, Object, Outcome};
use crate::shared::{params, places};
use serde_json::json;
use std::path::Path;

/// Saves the open project as a FOLDER "in/name/name.logicx": straight there when "in" is a place of the save panel's
/// sidebar; otherwise the folder is created here and save_as goes there.
fn save_new_project_in_folder(app: &Element, params: &Object) -> Outcome {
    let project = NewProject::read(params)?;
    let target = &project.target;
    let mut o =
        object(json!({"tool": "logic", "command": "project", "action": "new", "saved_as": target}));
    let mut watch = Stopwatch::new();
    let panel = open_save_panel(app, &mut watch)?;
    let cancel = || {
        controls::press_named_button(&panel, &["Cancel"]);
        pause(300);
    };
    let place = file_panel::sidebar_root(&panel, &project.parent).filter(|r| r.1 == project.parent);
    let Some((row, _)) = place else {
        cancel();
        return project.save_by_path(app);
    };
    row.set_flag("AXSelected", true);
    fill_save_panel(&panel, &project, &mut watch).inspect_err(|_| cancel())?;
    watch.mark("save_pressed");
    o.insert("save_seconds_at".into(), watch.steps.clone().into());
    for _ in 0..100 {
        pause(150);
        if let Some(alert) = dialogs::alert(app) {
            return Ok(unverified(merged(
                &o,
                json!({"error": "logic_dialog_open", "dialog": dialogs::describe_dialog(&alert), "hint": "Logic asks something while saving: read it and answer with dialog"}),
            )));
        }
        if let Some(w) = window_of(&paths::real_path(target)) {
            watch.mark("read_back");
            return Ok(ok(merged(
                &o,
                json!({
                    "path": target, "name": app::project_name(&w), "save_seconds_at": watch.steps,
                    "via_save": format!("save panel, saved as a project folder directly in {}", project.parent),
                }),
            )));
        }
    }
    Ok(unverified(merged(
        &o,
        json!({"hint": format!("the project was not read back at {target} within 15 s: read project {{}}")}),
    )))
}

struct NewProject {
    name: String,
    parent: String,
    folder: String,
    target: String,
}

impl NewProject {
    fn read(params: &Object) -> Outcome<NewProject> {
        let name = params::text(params, &["name"]).trim().to_string();
        if name.is_empty()
            || name.chars().count() > 120
            || name.contains(['/', ':'])
            || name.starts_with('.')
        {
            return Err(fail("invalid_params", "name must be a plain project name (no '/', ':' or leading dot), 120 characters at most"));
        }
        let given = params::text(params, &["in", "folder"]);
        let parent = lexically_clean(&expand_tilde(if given.is_empty() {
            "~/Desktop"
        } else {
            &given
        }));
        if !Path::new(&parent).is_dir() {
            return Err(fail(
                "invalid_params",
                format!("in must be an existing folder: {parent}"),
            ));
        }
        let folder = format!("{parent}/{name}");
        let target = format!("{folder}/{name}.logicx");
        if is_taken(&folder) {
            return Err(fail("file_exists", format!("{folder} already exists: nothing is ever overwritten. Choose another name, or open the project there with project {{action: 'open'}}")));
        }
        Ok(NewProject {
            name,
            parent,
            folder,
            target,
        })
    }

    /// For a folder that is not a place of the save panel's sidebar.
    fn save_by_path(&self, app: &Element) -> Outcome {
        let NewProject {
            parent,
            folder,
            target,
            ..
        } = self;
        std::fs::create_dir(folder).map_err(|e| {
            fail(
                "folder_not_created",
                format!("{folder} could not be created: {e}"),
            )
        })?;
        let saved = reply_of(save_project_as(
            app,
            &object(json!({"path": target, "confirmed": true})),
            object(
                json!({"tool": "logic", "command": "project", "action": "save_as", "open_before": open_projects()}),
            ),
        ));
        let mut r = saved.body;
        r.insert("via_save".into(), format!("folder created, then save_as ({parent} is not a place of the save panel's sidebar)").into());
        Ok(if saved.is_error { unverified(r) } else { ok(r) })
    }
}

fn name_field(panel: &Element) -> Option<Element> {
    quick_find(panel, 6, &|e| {
        e.text("AXIdentifier") == "saveAsNameTextField"
    })
}

fn open_save_panel(app: &Element, watch: &mut Stopwatch) -> Outcome<Element> {
    let save_panel = || {
        sheets_and_windows(app)
            .into_iter()
            .find(|w| name_field(w).is_some())
    };
    // "Save As…" only opens with its menu open and Logic in front.
    if save_panel().is_none() {
        if let Some(why) = menu_bar::press_bar_item_fresh(app, &["File", "Save As…"], true) {
            return Err(fail("menu_failed", disabled_or(why, "File > Save As…")));
        }
    }
    watch.mark("menu_pressed");
    let found = (0..40).find_map(|_| {
        pause(100);
        save_panel()
    });
    watch.mark("panel_shown");
    found.ok_or_else(|| fail("panel_not_found", "Logic's save panel did not open"))
}

/// The folder is already chosen in the sidebar: read back, then the name, "Folder", and Save. Nothing is saved on an error.
fn fill_save_panel(panel: &Element, project: &NewProject, watch: &mut Stopwatch) -> Outcome<()> {
    let (name, parent) = (&project.name, &project.parent);
    let give_up = |code: &str, hint: String| Err(fail(code, hint));
    let place = parent.rsplit('/').next().unwrap_or("");
    let on_desktop = Path::new(parent) == places::desktop();
    let chosen = (0..20).any(|_| {
        pause(100);
        quick_find(panel, 6, &|e| e.text("AXIdentifier") == "where popup").is_some_and(|w| {
            let shown = w.value();
            paths::composed(&shown) == paths::composed(place) || on_desktop && shown == "Desktop"
        })
    });
    watch.mark("folder_chosen");
    if !chosen {
        return give_up(
            "folder_not_selected",
            format!("the save panel did not read back '{place}' as its folder: nothing saved"),
        );
    }
    let Some(field) = name_field(panel) else {
        return give_up(
            "control_not_found",
            "the Save As field was not found: nothing saved".into(),
        );
    };
    field.set_text("AXValue", name);
    pause(200);
    if field.value() != *name {
        return give_up(
            "field_not_written",
            "the name did not read back in the save panel: nothing saved".into(),
        );
    }
    let Some(radio) = quick_find(panel, 9, &|e| {
        e.texts(["AXRole", "AXTitle"]) == ["AXRadioButton", "Folder"]
    }) else {
        return give_up(
            "control_not_found",
            "the 'Folder' choice (Organize my project as a) was not found: nothing saved".into(),
        );
    };
    if radio.flag("AXValue") != Some(true) {
        radio.press();
        pause(250);
    }
    if radio.flag("AXValue") != Some(true) {
        return give_up(
            "control_not_written",
            "'Folder' did not read back as chosen: nothing saved".into(),
        );
    }
    if !controls::press_named_button(panel, &["Save"]) {
        return give_up(
            "control_not_found",
            "the Save button was not found: nothing saved".into(),
        );
    }
    Ok(())
}

pub fn new_project(app: &Element, params: &Object, mut o: Object, before: &[String]) -> Outcome {
    let mut watch = Stopwatch::new();
    if user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the menu was not opened, nothing created",
        ));
    }
    watch.mark("keyboard_checked");
    const VIA_CHOOSER: &str = "Choose a Project window (empty project)";
    let chooser = || {
        app.windows()
            .into_iter()
            .find(|w| w.text("AXIdentifier") == "newProjectDialog")
    };
    let sheet = || new_track_sheet(app);
    let mut via = None;
    if sheet() {
        via = Some("the New Track sheet of a new project was already open");
    } else if let Some(window) = chooser() {
        if !controls::press_named_button(&window, &["Choose"]) {
            return Err(fail(
                "control_not_found",
                "the 'Choose a Project' window has no Choose button",
            ));
        }
        via = Some(VIA_CHOOSER);
    } else if let Some(why) = menu_bar::press_bar_item_fresh(app, &["File", "New"], false) {
        return Err(fail("menu_failed", disabled_or(why, "File > New")));
    }
    for _ in 0..40 {
        if via.is_some() && sheet() {
            break;
        }
        pause(150);
        if sheet() || chooser().is_some() || dialogs::alert(app).is_some() {
            break;
        }
    }
    // Logic first asks whether to save the current project: returned, never answered.
    if !sheet() {
        if let Some(alert) = dialogs::alert(app) {
            return Ok(unverified(merged(
                &dialogs::describe_dialog(&alert),
                json!({"tool": "logic", "command": "project", "action": "new", "error": "logic_dialog_open", "open_before": before,
                    "hint": "Logic asks about the current project before creating the new one: answer with dialog (Save / Don't Save), then call project new again with the same parameters: it takes the new project's New Track sheet"}),
            )));
        }
    }
    // "Choose a Project" can also come AFTER File > New.
    if via.is_none() && chooser().is_some_and(|w| controls::press_named_button(&w, &["Choose"])) {
        via = Some(VIA_CHOOSER);
    }
    if let Some(via) = via {
        o.insert("via".into(), via.into());
    }
    if params.contains_key("type") || params.contains_key("count") {
        return first_tracks(app, params, &o, before, watch);
    }
    if params.contains_key("name") {
        for _ in 0..40 {
            if app::main_window(app).is_some() && dialogs::sheets(app).is_empty() {
                break;
            }
            pause(150);
        }
        if !dialogs::sheets(app).is_empty() {
            return Ok(unverified(merged(
                &o,
                json!({"hint": "Logic shows its New Track sheet: give type and count to project new, or fill it with new_tracks, then save"}),
            )));
        }
        return save_new_project_in_folder(app, params);
    }
    for _ in 0..40 {
        pause(150);
        if let Some(question) = open_question(app) {
            let after = open_projects();
            return Ok(ok(merged(
                &o,
                json!({"verified": after.len() > before.len(), "open_after": after, "dialog": question,
                    "note": "Logic shows its New Track sheet: fill it with new_tracks {type, kind?, count?, confirmed: true} (it takes this open sheet). Do NOT press Cancel on it: Logic would close the new project. Next time give type and count to project new directly"}),
            )));
        }
        if app::project_windows().len() > before.len() {
            break;
        }
    }
    let after = open_projects();
    let grew = after.len() > before.len();
    o.insert("open_after".into(), after.into());
    Ok(if grew {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": "no new project window was read"}),
        ))
    })
}

fn first_tracks(
    app: &Element,
    params: &Object,
    o: &Object,
    before: &[String],
    mut watch: Stopwatch,
) -> Outcome {
    let seen = (0..40).any(|_| {
        let shown = new_track_sheet(app);
        if !shown {
            pause(150);
        }
        shown
    });
    watch.mark("sheet_shown");
    let Some(main) = app::main_window(app).filter(|_| seen) else {
        return Ok(unverified(merged(
            o,
            json!({"hint": "the new project's New Track sheet did not appear: read it with dialog {}"}),
        )));
    };
    let mut wanted = object(json!({"type": "audio", "confirmed": true}));
    for key in [
        "type",
        "kind",
        "count",
        "open_library",
        "load_default_patch",
    ] {
        if let Some(v) = params.get(key) {
            wanted.insert(key.into(), v.clone());
        }
    }
    let created = reply_of(new_tracks::new_tracks_command(app, &main, &wanted));
    watch.mark("tracks_created");
    let mut r = merged(
        &created.body,
        json!({"command": "project", "action": "new", "open_before": before, "seconds_at": watch.steps}),
    );
    if created.is_error {
        r.insert("open_after".into(), open_projects().into());
        return Ok(unverified(r));
    }
    if params.contains_key("name") {
        let saved = reply_of(save_new_project_in_folder(app, params));
        watch.mark("saved");
        r.insert("seconds_at".into(), watch.steps.into());
        const KEPT: [&str; 6] = [
            "path",
            "saved_as",
            "error",
            "hint",
            "via_save",
            "save_seconds_at",
        ];
        r.extend(
            saved
                .body
                .into_iter()
                .filter(|(k, _)| KEPT.contains(&k.as_str())),
        );
        r.insert("open_after".into(), open_projects().into());
        return Ok(if saved.is_error { unverified(r) } else { ok(r) });
    }
    r.insert("open_after".into(), open_projects().into());
    r.insert(
        "note".into(),
        "the project is untitled: give name (and in) to project new, or save it with save_as"
            .into(),
    );
    Ok(ok(r))
}
