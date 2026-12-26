use crate::commands::menus::opened::{finish_open_menu, forbidden_up_front, index_out_of_range};
use crate::logic::dialogs::sheets;
use crate::logic::menu_risk::MenuOrigin;
use crate::logic::menus::{opened_menu, refuse_if_typing, walk_open_menu};
use crate::logic::targets::context_targets;
use crate::logic::windows::window_titles;
use crate::macos::ax::Element;
use crate::shared::params;
use crate::shared::params::read_index;
use crate::shared::reply::{fail, object, Object, Outcome, TOOL};
use crate::shared::text::segments;
use serde_json::json;
use std::collections::BTreeSet;

pub fn context_menu_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let kind = params::text(params, &["target", "kind"]).to_lowercase();
    let given: BTreeSet<String> = ["name", "region", "track", "strip"]
        .iter()
        .map(|k| params::text(params, &[k]))
        .filter(|v| !v.is_empty())
        .collect();
    if given.len() > 1 {
        return Err(fail(
            "invalid_params",
            format!(
                "give ONE of name | region | track | strip (got {} different values)",
                given.len()
            ),
        ));
    }
    let name = given.into_iter().next().unwrap_or_default();
    let mut path = params::text(params, &["path"]);
    if path.is_empty() {
        path = params::text(params, &["item"]);
    }
    let path = segments(&path);
    let kinds = ["region", "track", "lane", "strip", "control"];
    if !kinds.contains(&kind.as_str())
        && !["track_header", "track_lane", "button"].contains(&kind.as_str())
    {
        return Err(fail("invalid_params", format!("context_menu requires target: {}, name (region name, track name or number, strip name, control-bar button like 'Play', 'Record', 'Cycle', 'Metronome Click', 'Control Bar'), optional index, optional path", kinds.join(" | "))));
    }
    let is_control = kind == "control" || kind == "button";
    if is_control && name.is_empty() {
        return Err(fail(
            "invalid_params",
            "target control requires name (e.g. 'Play')",
        ));
    }
    let matches = context_targets(app, main, &kind, &name);
    if matches.is_empty() {
        return Err(fail(
            "target_not_found",
            format!("no {kind} matching '{name}' is visible in the main window"),
        ));
    }
    let given = read_index(params)?;
    if matches.len() != 1 && given.is_none() && !is_control {
        let candidates: Vec<String> = matches
            .iter()
            .take(20)
            .enumerate()
            .map(|(i, e)| format!("{i}: {}", e.description()))
            .collect();
        return Err(fail("target_ambiguous", format!("{} {kind} elements match '{name}': add index (0 = highest on screen). Candidates: {}", matches.len(), candidates.join(" ; "))));
    }
    let Some(element) = matches.get(given.unwrap_or(0)) else {
        return Err(index_out_of_range(matches.len()));
    };
    let list_only = params::boolean(params, &["list"]) == Some(true);
    if !list_only {
        forbidden_up_front(&path, &MenuOrigin::Context)?;
    }
    let (before, sheets_before) = (window_titles(app), sheets(app).len());
    refuse_if_typing()?;
    element.perform("AXShowMenu");
    let Some(root) = opened_menu(element, app) else {
        return Err(fail("menu_open_failed", format!("the context menu of that {kind} did not open (element off screen, or no menu on it)")));
    };
    let outcome = walk_open_menu(
        &root,
        app,
        &path,
        MenuOrigin::Context,
        params::confirmed(params),
        list_only,
    );
    let base = object(
        json!({"tool": TOOL, "command": "context_menu", "target": kind, "element": element.description()}),
    );
    finish_open_menu(outcome, base, app, &before, sheets_before, &path)
}
