use crate::commands::menus::opened::{
    finish_open_menu, forbidden_up_front, index_out_of_range, is_menu_button,
};
use crate::logic::dialogs::sheets;
use crate::logic::menu_risk::MenuOrigin;
use crate::logic::menus::{refuse_if_typing, walk_open_menu};
use crate::logic::targets::{name_of, sort_by_height};
use crate::logic::windows::window_titles;
use crate::logic::{app, menus};
use crate::macos::ax::Element;
use crate::macos::search::collect_limited;
use crate::shared::params;
use crate::shared::params::read_index;
use crate::shared::reply::{fail, object, Object, Outcome, TOOL};
use crate::shared::text::{canon, contains_ci, segments};
use serde_json::json;
use std::collections::BTreeSet;

pub fn local_menu_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let menu_name = params::text(params, &["menu"]);
    let path = segments(&params::text(params, &["path"]));
    let window_name = params::text(params, &["window"]);
    let area = params::text(params, &["area"]).to_lowercase();
    let list_only = params::boolean(params, &["list"]) == Some(true);
    if menu_name.is_empty() {
        return Err(fail("invalid_params", "local_menu requires menu (Edit | Functions | View | Options | Lanes | Layout | Audio File…), optional window (title part), area (tracks | mixer), index, path"));
    }
    let host = if window_name.is_empty() {
        main.clone()
    } else {
        window_named(app, main, &window_name)?
    };
    let button = &menu_button(&host, &menu_name, &area, params)?;
    let origin = MenuOrigin::Local {
        menu: menu_name.clone(),
        window: host.title(),
    };
    if !list_only {
        forbidden_up_front(&path, &origin)?;
    }
    let (before, sheets_before) = (window_titles(app), sheets(app).len());
    refuse_if_typing()?;
    button.press();
    let Some(root) = menus::visible_menu(button, app) else {
        return Err(fail(
            "menu_open_failed",
            format!(
                "the '{menu_name}' menu did not open (look at the screen: nothing was pressed)"
            ),
        ));
    };
    let outcome = walk_open_menu(
        &root,
        app,
        &path,
        &origin,
        params::confirmed(params),
        list_only,
    );
    let base = object(
        json!({"tool": TOOL, "command": "local_menu", "menu": menu_name, "window": host.title()}),
    );
    finish_open_menu(outcome, base, app, &before, sheets_before, &path)
}

/// The first window containing the text could belong to another project: an exact title wins, else a single match, else a
/// window of THIS project.
fn window_named(app: &Element, main: &Element, name: &str) -> Outcome<Element> {
    let all: Vec<(Element, String)> = app
        .windows()
        .into_iter()
        .map(|w| {
            let title = w.title();
            (w, title)
        })
        .collect();
    let own_prefix = format!("{} - ", app::project_name(main));
    let exact: Vec<_> = all.iter().filter(|(_, t)| *t == name).collect();
    let containing: Vec<_> = all.iter().filter(|(_, t)| contains_ci(t, name)).collect();
    let own: Vec<_> = containing
        .iter()
        .copied()
        .filter(|(w, t)| t.starts_with(&own_prefix) || w == main)
        .collect();
    let count = containing.len();
    let pick = if exact.len() == 1 {
        exact
    } else if count == 1 {
        containing
    } else {
        own
    };
    if pick.len() != 1 {
        let titles: Vec<&str> = all.iter().map(|(_, t)| t.as_str()).collect();
        let (code, problem) = if count == 0 {
            (
                "window_not_found",
                format!("no Logic window whose title contains '{name}'"),
            )
        } else {
            (
                "window_ambiguous",
                format!("{count} windows contain '{name}': give more of the title"),
            )
        };
        return Err(fail(
            code,
            format!("{problem}. Windows: {}", titles.join(" | ")),
        ));
    }
    Ok(pick[0].0.clone())
}

fn siblings(button: &Element) -> Vec<String> {
    button
        .parent()
        .map(|parent| parent.children_with_role("AXMenuButton"))
        .unwrap_or_default()
        .iter()
        .map(name_of)
        .filter(|n| !n.is_empty() && !n.contains("Tool"))
        .collect()
}

/// An area is told by the buttons beside: Options in the Mixer, Functions in the Tracks area.
fn menu_button(host: &Element, menu_name: &str, area: &str, params: &Object) -> Outcome<Element> {
    let wanted = canon(menu_name);
    let mut buttons = collect_limited(host, 16, |e| {
        is_menu_button(e) && canon(&name_of(e)) == wanted
    });
    sort_by_height(&mut buttons);
    if area == "mixer" {
        buttons.retain(|b| siblings(b).iter().any(|s| s == "Options"));
    }
    if area == "tracks" {
        buttons.retain(|b| siblings(b).iter().any(|s| s == "Functions"));
        buttons.truncate(1);
    }
    if buttons.is_empty() {
        let all: BTreeSet<String> = collect_limited(host, 16, is_menu_button)
            .iter()
            .map(name_of)
            .filter(|n| !n.is_empty())
            .collect();
        return Err(fail(
            "menu_button_not_found",
            format!(
                "no '{menu_name}' menu button in that window{}. Menu buttons there: {}",
                if area.is_empty() {
                    String::new()
                } else {
                    format!(" for area '{area}'")
                },
                all.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    let given = read_index(params)?;
    if buttons.len() != 1 && given.is_none() && area.is_empty() {
        let candidates: Vec<String> = buttons
            .iter()
            .enumerate()
            .map(|(i, b)| {
                format!(
                    "{i}: y={} [{}]",
                    b.position().1 as i64,
                    siblings(b).join(", ")
                )
            })
            .collect();
        return Err(fail("menu_ambiguous", format!("{} '{menu_name}' menus in that window: give index (0 = highest on screen), area (tracks | mixer) or window. Candidates: {}", buttons.len(), candidates.join(" ; "))));
    }
    let index = given.unwrap_or(0);
    if index >= buttons.len() {
        return Err(index_out_of_range(buttons.len()));
    }
    Ok(buttons.swap_remove(index))
}
