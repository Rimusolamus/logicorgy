//! A template is a Logic project prepared once (tracks, sounds, regions, stack, buses) and kept in the templates
//! folder.
//!
//! It is COPIED under a new name, then opened (1.7 s for a stack of 5 kits with its regions, against 50 s built live).
//! The model itself is never opened, so it stays intact.

use crate::commands::call::Runner;
use crate::commands::template::open_copy::{destination, open_copy};
use crate::commands::template::run::{template_into_current, template_run_steps};
use crate::commands::template::sheet::{listing, template_key, template_pick, templates_on_disk};
use crate::logic::app;
use crate::logic::app::project_window;
use crate::shared::reply::{fail, object, ok, Object, Outcome};
use crate::shared::{params, places};
use serde_json::{json, Value};

pub fn template_command(p: &Object, runner: Runner) -> Outcome {
    let refuse = |hint: &str| Err(fail("invalid_params", hint));
    let all = templates_on_disk();
    let wanted_name = params::text(p, &["name", "part"]);
    let wanted_genre = params::text(p, &["genre"]);
    if wanted_name.is_empty() {
        let shown: Vec<Value> = all
            .iter()
            .filter(|t| {
                wanted_genre.is_empty() || template_key(&t.genre) == template_key(&wanted_genre)
            })
            .map(listing)
            .collect();
        let note = if all.is_empty() {
            "no template in this folder yet: a template is a Logic project saved there as <name>.logicx"
        } else {
            "template {name, confirmed: true} runs one: see modes (a 'new project' template opens a copy of itself and takes tempo?, save_as?, in?, play?; 'steps in the open project' adds to the project that is open)"
        };
        return Ok(ok(object(json!({
            "tool": "logic", "command": "template", "folder": places::templates().to_string_lossy(), "count": shown.len(),
            "templates": shown, "note": note,
        }))));
    }
    let open_project = project_window()
        .map(|w| app::project_name(&w))
        .unwrap_or_default();
    let (chosen, problem) = template_pick(&all, &wanted_name, &wanted_genre, &open_project);
    let Some(chosen) = chosen else {
        let code = if problem.starts_with("no template") {
            "template_not_found"
        } else {
            "template_ambiguous"
        };
        return Err(fail(code, problem));
    };
    if !params::confirmed(p) {
        let what = if chosen.project.is_some() {
            "open a copy of this template as a new project"
        } else if chosen.steps.is_empty() {
            "add this template to the open project"
        } else {
            "run its steps in the open project"
        };
        return Ok(ok(object(json!({
            "tool": "logic", "command": "template", "preview": listing(&chosen),
            "note": format!("nothing done: call again with confirmed: true to {what}"),
        }))));
    }
    let mut tempo = None;
    if p.contains_key("tempo") {
        tempo = params::int(p, &["tempo"]).filter(|bpm| (5..=990).contains(bpm));
        if tempo.is_none() {
            return refuse("tempo must be a whole number from 5 to 990");
        }
    }
    let play = params::boolean(p, &["play"]).unwrap_or(true);
    let unsaved = params::text(p, &["unsaved"]).to_lowercase();
    if !["", "save", "discard"].contains(&unsaved.as_str()) {
        return refuse("unsaved must be 'save' or 'discard'");
    }
    if !chosen.steps.is_empty() && chosen.project.is_none() && chosen.into_midi.is_none() {
        return template_run_steps(&chosen, runner);
    }
    let into = params::text(p, &["into"]).to_lowercase();
    if !["", "new", "current"].contains(&into.as_str()) {
        return refuse("into must be 'current' (add to the open project) or 'new' (default: open as a new project)");
    }
    // A part (a region and its sound, no model project) can only be added to the open project.
    if into == "current"
        || (into.is_empty() && chosen.project.is_none() && chosen.into_midi.is_some())
    {
        return template_into_current(&chosen, tempo, play, p, runner);
    }
    let Some(model) = &chosen.project else {
        return Err(fail(
            "mode_not_available",
            format!(
                "the template '{}' has no project to open: use into: 'current'",
                chosen.slug
            ),
        ));
    };
    let destination = destination(p, &chosen.title)?;
    open_copy(&chosen, model, &destination, tempo, play, &unsaved, runner)
}
