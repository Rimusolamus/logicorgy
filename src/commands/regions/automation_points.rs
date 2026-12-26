//! automation_points: Logic's own "Create … at Region Borders".

use crate::commands::regions::select;
use crate::logic::menu_bar::bar_item;
use crate::logic::{dialogs, menus, regions};
use crate::macos::ax::Element;
use crate::macos::search::is_enabled;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{base, fail, needs_confirmation, ok, put, Object, Outcome};
use serde_json::Value;

pub fn automation_points_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let mut names: Vec<String> = p
        .get("regions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let single = params::text(p, &["region"]);
    if !single.is_empty() {
        names.push(single);
    }
    let points = match params::int(p, &["points"]) {
        Some(n @ (1 | 2)) => n,
        None if !p.contains_key("points") => 2,
        _ => return Err(fail("invalid_params", "points must be 1 or 2")),
    };
    if names.is_empty() {
        return Err(fail("invalid_params", "automation_points requires regions: [exact names] (or region), optional index, points: 1 | 2 (default 2: two points at each region border, to ride the volume or a parameter inside the region); confirmed: true"));
    }
    if !params::confirmed(p) {
        return Err(needs_confirmation(
            "automation_points writes track automation: call again with confirmed: true",
        ));
    }
    let mut selection = Object::new();
    put(&mut selection, "regions", names.clone());
    if let Some(index) = p.get("index") {
        put(&mut selection, "index", index.clone());
    }
    let selected = select::select_command(app, main, &selection)?;
    if selected.is_error {
        return Ok(selected);
    }
    let Some(menu) = bar_item(app, &["Mix", "Create Track Automation"])
        .and_then(|item| menus::submenu_of(&item))
    else {
        return Err(fail(
            "menu_failed",
            "'Mix > Create Track Automation' was not found",
        ));
    };
    let items: Vec<(String, Element)> = menus::menu_items(&menu)
        .into_iter()
        .map(|i| (i.title(), i))
        .collect();
    let prefix = format!("Create {points} ");
    let Some((title, item)) = items
        .iter()
        .find(|(t, _)| t.starts_with(&prefix) && t.contains("Region Border"))
    else {
        let titles: Vec<&str> = items
            .iter()
            .map(|(t, _)| t.as_str())
            .filter(|t| !t.is_empty())
            .collect();
        return Err(fail("menu_failed", format!("no 'Create {points} … at Region Borders' item under Mix > Create Track Automation: {}", titles.join(" | "))));
    };
    if !is_enabled(item) {
        return Err(fail(
            "menu_failed",
            format!("'{title}' is disabled (no region selected?)"),
        ));
    }
    if item.perform("AXPress") != 0 {
        return Err(fail("menu_failed", "the item could not be pressed"));
    }
    pause(400);
    let mut o = base("automation_points");
    put(&mut o, "regions", names);
    put(
        &mut o,
        "pressed",
        format!("Mix > Create Track Automation > {title}"),
    );
    // Logic shows the automation by itself then, which hides every region from the next commands.
    if regions::regions_are_hidden(main) {
        let toggle = bar_item(app, &["Mix", "Show Automation"]);
        if toggle.is_some_and(|i| i.perform("AXPress") == 0) {
            pause(400);
        }
        put(
            &mut o,
            "automation_hidden_again",
            !regions::regions_are_hidden(main),
        );
    }
    if let Some(alert) = dialogs::alert(app) {
        put(&mut o, "dialog", dialogs::describe_dialog(&alert));
    }
    put(&mut o, "verified", false);
    put(&mut o, "note", "command SENT on the selected regions; automation points are not readable through Accessibility: show the automation (Mix > Show Automation) and look, or undo {activate: true} to read 'Undo Create Automation…'");
    Ok(ok(o))
}
