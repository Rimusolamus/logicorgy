use crate::commands::tracks::select::track_select_command;
use crate::logic::menu_bar::disabled_or;
use crate::logic::tracks::{selected_headers, still_only_selected, track_names};
use crate::logic::{controls, dialogs, focus, menu_bar, regions, tracks};
use crate::macos::ax::Element;
use crate::macos::presence::user_is_busy;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, is_true, merged, object, ok, unverified, Object, Outcome};
use serde_json::json;

/// A bottom panel hidden to give the keyboard back to the Tracks area is shown again on every path.
pub fn track_delete_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let mut hidden = None;
    let result = track_delete_core(app, main, params, &mut hidden);
    focus::reshow_panel(hidden.as_deref(), main);
    result
}

fn track_delete_core(
    app: &Element,
    main: &Element,
    params: &Object,
    hidden: &mut Option<String>,
) -> Outcome {
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", "track_delete removes a track from the project: call again with confirmed: true (and with_regions: true if the track holds regions)"));
    }
    let with_regions = is_true(params, "with_regions");
    if let Some(open) = dialogs::alert(app) {
        return Ok(unverified(merged(
            &dialogs::describe_dialog(&open),
            json!({"tool": "logic", "command": "track_delete", "error": "logic_dialog_open",
                "hint": "a Logic alert is already open: answer it first with dialog"}),
        )));
    }
    let before = track_names(main);
    let selection = track_select_command(app, main, params)?;
    if selection.is_error {
        return Ok(selection);
    }
    let selected = selected_headers(main);
    let [target] = selected.as_slice() else {
        return Err(fail(
            "selection_not_single",
            format!(
                "{} tracks are selected after track_select: nothing deleted",
                selected.len()
            ),
        ));
    };
    let (label, name, index) = (target.element.description(), &target.name, target.index);
    let regions: Vec<String> = regions::regions(main)
        .0
        .into_iter()
        .filter(|r| r.track_index == index)
        .map(|r| r.name)
        .collect();
    let mut o = object(json!({
        "tool": "logic", "command": "track_delete", "track": name, "index": index,
        "regions_on_track": regions, "tracks_before": before.len(),
    }));
    if !regions.is_empty() && !with_regions {
        return Err(fail("track_has_regions", format!("track {index} '{name}' holds {} region(s) ({}): call again with with_regions: true to delete them with the track", regions.len(), regions.join(", "))));
    }
    if user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the menu was not opened, nothing deleted",
        ));
    }
    // The wait can be long, and the menu acts on the selection: read again just before.
    if !still_only_selected(main, &label) {
        return Err(fail(
            "selection_changed",
            "the track selection changed while waiting for a quiet keyboard: nothing deleted",
        ));
    }
    *hidden = focus::focus_tracks_area(app, main).1;
    if !focus::focus_track_header(main, index) {
        return Err(fail("focus_failed", format!("the keyboard focus could not be given to the header of track {index}: nothing deleted")));
    }
    if !still_only_selected(main, &label) {
        return Err(fail(
            "selection_changed",
            "the track selection changed: nothing deleted",
        ));
    }
    if let Some(why) = menu_bar::press_bar_item_fresh(app, &["Track", "Delete Track"], false) {
        return Err(fail(
            "menu_failed",
            disabled_or(why, "Track > Delete Track"),
        ));
    }
    let mut answered = false;
    for _ in 0..15 {
        pause(100);
        if tracks::track_headers(main).len() < before.len() {
            break;
        }
        let Some(alert) = dialogs::alert(app) else {
            continue;
        };
        if !dialogs::alert_texts(&alert)
            .iter()
            .any(|t| t.starts_with("Delete Track and Regions"))
        {
            let mut r = dialogs::describe_dialog(&alert);
            r.extend(o);
            return Ok(unverified(merged(
                &r,
                json!({"error": "logic_dialog_open", "hint": "Logic asks something else: read it and answer with dialog"}),
            )));
        }
        if !with_regions {
            controls::press_named_button(&alert, &["Cancel"]);
            return Err(fail("track_has_regions", "Logic says the track holds regions (some may be outside the visible area): cancelled. Call again with with_regions: true to delete them with the track"));
        }
        answered = controls::press_named_button(&alert, &["Delete"]);
        break;
    }
    let mut after = Vec::new();
    for _ in 0..20 {
        pause(100);
        after = track_names(main);
        if after.len() + 1 == before.len() {
            break;
        }
    }
    o.insert("tracks_after".into(), after.len().into());
    o.insert("alert_answered".into(), answered.into());
    Ok(if one_name_less(&before, &after, name) {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": format!("the visible track names are not the old ones minus '{name}': read tracks {{}} before doing anything else (do not simply call again: indexes may have shifted)")}),
        ))
    })
}

/// Without positions: the list may have scrolled, and tracks are renumbered.
fn one_name_less(before: &[String], after: &[String], name: &str) -> bool {
    let (mut expected, mut after) = (before.to_vec(), after.to_vec());
    let Some(at) = expected.iter().position(|n| n == name) else {
        return false;
    };
    expected.remove(at);
    expected.sort();
    after.sort();
    expected == after
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deletion_is_read_without_positions() {
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let before = names(&["Kick", "Bass", "Bass"]);
        assert!(one_name_less(&before, &names(&["Bass", "Kick"]), "Bass"));
        assert!(!one_name_less(&before, &names(&["Bass", "Bass"]), "Bass"));
        assert!(!one_name_less(&before, &before, "Bass"));
    }
}
