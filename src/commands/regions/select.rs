use crate::commands::menus::opened::{index_out_of_range, is_menu_button};
use crate::logic::menu_risk::MenuOrigin;
use crate::logic::menus::{walk_open_menu, OpenMenuOutcome};
use crate::logic::regions::{all_regions, region_base_name};
use crate::logic::targets::{name_of, sort_by_height};
use crate::logic::{menus, regions};
use crate::macos::ax::Element;
use crate::macos::presence::keyboard_busy;
use crate::macos::search::collect_limited;
use crate::macos::search::is_selected;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::params::read_index;
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome, TOOL};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// False when the menu could not be used.
fn deselect_all_regions(app: &Element, main: &Element) -> bool {
    let mut edits = collect_limited(main, 16, |e| is_menu_button(e) && name_of(e) == "Edit");
    edits.retain(|b| {
        b.parent().is_some_and(|parent| {
            parent
                .children()
                .iter()
                .any(|e| is_menu_button(e) && name_of(e) == "Functions")
        })
    });
    sort_by_height(&mut edits);
    let Some(button) = edits.first() else {
        return false;
    };
    if keyboard_busy(20.0) {
        return false;
    }
    button.press();
    let Some(root) = menus::visible_menu(button, app) else {
        return false;
    };
    let origin = MenuOrigin::Local {
        menu: "Edit".into(),
        window: main.title(),
    };
    let outcome = walk_open_menu(
        &root,
        app,
        &["Select", "Deselect All"],
        origin,
        false,
        false,
    );
    if matches!(outcome, OpenMenuOutcome::Pressed(_)) {
        pause(250);
        return true;
    }
    false
}

pub fn select_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let mut names: Vec<String> = params
        .get("regions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let single = params::text(params, &["region", "name"]);
    if !single.is_empty() {
        names.push(single);
    }
    let none = params::boolean(params, &["none"]) == Some(true);
    let exclusive = params::boolean(params, &["exclusive"]) != Some(false);
    let all = all_regions(main);
    let describe =
        |list: &[Element]| -> Vec<String> { list.iter().map(Element::description).collect() };
    if !none && names.is_empty() {
        let selected: Vec<Element> = all.iter().filter(|e| is_selected(e)).cloned().collect();
        return Ok(ok(object(
            json!({"tool": TOOL, "command": "select", "selected": describe(&selected), "regions": describe(&all),
            "note": "read only: give regions: [names] (or region), optional index, exclusive (default true), or none: true"}),
        )));
    }
    let given = read_index(params)?;
    if given.is_some() && names.len() != 1 {
        return Err(fail(
            "invalid_params",
            "index only makes sense with ONE region name",
        ));
    }
    let mut targets: Vec<Element> = Vec::new();
    if !none {
        for n in &names {
            let mut hits: Vec<Element> = all
                .iter()
                .filter(|e| region_base_name(e) == *n || e.description() == *n)
                .cloned()
                .collect();
            if hits.is_empty() {
                let known: BTreeSet<String> = all.iter().map(region_base_name).collect();
                return Err(fail(
                    "region_not_found",
                    format!(
                        "no region named '{n}' in the visible arrangement. Regions: {}",
                        known.into_iter().take(40).collect::<Vec<_>>().join(" | ")
                    ),
                ));
            }
            match given {
                Some(i) if hits.len() > 1 => {
                    if i >= hits.len() {
                        return Err(index_out_of_range(hits.len()));
                    }
                    targets.push(hits.swap_remove(i));
                }
                None if hits.len() > 1
                    && params::boolean(params, &["all_matches"]) != Some(true) =>
                {
                    return Err(fail("region_ambiguous", format!("{} regions are named '{n}': add index (0 = highest on screen) or all_matches: true", hits.len())));
                }
                _ => targets.append(&mut hits),
            }
        }
    }
    // AXSelected only sees VISIBLE regions: Logic's own Deselect All comes first, so that none stays selected out of view.
    let mut deselected_all = None;
    if none || exclusive {
        deselected_all = Some(deselect_all_regions(app, main));
        for r in all
            .iter()
            .filter(|r| !targets.contains(r) && is_selected(r))
        {
            r.set_flag("AXSelected", false);
        }
    }
    let missed = deselected_all == Some(false);
    for t in &targets {
        t.set_flag("AXSelected", true);
    }
    let read = || {
        let now = all_regions(main);
        let selected: Vec<Element> = now.iter().filter(|e| is_selected(e)).cloned().collect();
        let is_target_selected = |t: &Element| {
            if now.contains(t) {
                is_selected(t)
            } else {
                let key = regions::region_key(t);
                selected.iter().any(|e| regions::region_key(e) == key)
            }
        };
        let good = if none {
            selected.is_empty()
        } else {
            targets.iter().all(is_target_selected)
                && (!exclusive || selected.len() == targets.len())
        };
        (selected, good)
    };
    pause(350);
    let (mut selected_now, mut good) = read();
    // Logic can carry out Deselect All, or draw the regions again, later than that.
    for _ in 0..5 {
        if good {
            break;
        }
        targets.iter().filter(|t| !is_selected(t)).for_each(|t| {
            t.set_flag("AXSelected", true);
        });
        pause(300);
        (selected_now, good) = read();
    }
    let selected = describe(&selected_now);
    let count = selected.len();
    let mut o = object(
        json!({"tool": TOOL, "command": "select", "selected": selected, "selected_count": count, "requested": names,
        "scope": "regions visible in the Tracks area"}),
    );
    if missed {
        o.insert("warning".into(), "Deselect All could not be pressed (menu not reachable or user typing): regions OUTSIDE the visible area may still be selected. Check before any Edit command.".into());
    }
    if good && !missed {
        return Ok(ok(o));
    }
    o.insert("hint".into(), if missed {
        "Deselect All could not be pressed, so regions outside the visible area may still be selected: the selection is not guaranteed. Nothing else was done"
    } else {
        "the selection read back does not match the request"
    }.into());
    Err(unverified(o))
}
