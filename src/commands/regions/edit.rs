//! `edit {action}`: Logic's Edit menu on the selected regions, then what appeared, disappeared, is selected or reached
//! the clipboard is read back.

use crate::commands::menus::local;
use crate::commands::regions::select;
use crate::logic::regions::{
    region_key, region_rows, selected_region_keys, selected_region_names, RegionSnapshot,
};
use crate::logic::{control_bar, controls, dialogs, focus, menu_bar, regions};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::search;
use crate::macos::search::descendants;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{accepted, fail, object, ok, unverified, with, Object, Outcome};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Proof {
    More,
    Fewer,
    Clipboard,
    SelectionAll,
    Moved,
    Dialog,
    Window,
}

pub struct EditAction {
    pub name: &'static str,
    pub path: &'static [&'static str],
    pub proof: Proof,
    pub needs_selection: bool,
    pub changes: bool,
}

const fn action(
    name: &'static str,
    path: &'static [&'static str],
    proof: Proof,
    needs_selection: bool,
    changes: bool,
) -> EditAction {
    EditAction {
        name,
        path,
        proof,
        needs_selection,
        changes,
    }
}

#[rustfmt::skip]
const EDIT_ACTIONS: [EditAction; 15] = [
    action("bounce_in_place", &["Edit", "Bounce or Join", "Bounce Regions in Place…"], Proof::Dialog, true, true),
    action("copy", &["Edit", "Copy"], Proof::Clipboard, true, false),
    action("cut", &["Edit", "Cut"], Proof::Fewer, true, true),
    action("delete", &["Edit", "Delete"], Proof::Fewer, true, true),
    action("duplicate", &["Edit", "Repeat", "Once"], Proof::More, true, true),
    action("join", &["Edit", "Bounce or Join", "Join"], Proof::Fewer, true, true),
    action("join_per_track", &["Edit", "Bounce or Join", "Join per Tracks"], Proof::Fewer, true, true),
    action("move_to_playhead", &["Edit", "Move", "To Playhead"], Proof::Moved, true, true),
    // Not in the menu bar: it is in the local Functions menu of the Tracks area.
    action("normalize", &["Functions", "Normalize Region Gain…"], Proof::Dialog, true, true),
    action("paste", &["Edit", "Paste"], Proof::More, false, true),
    action("paste_at_original_position", &["Edit", "Paste at Original Position"], Proof::More, false, true),
    action("select_all", &["Edit", "Select", "All"], Proof::SelectionAll, false, false),
    action("split", &["Edit", "Split", "Regions at Playhead"], Proof::More, true, true),
    action("split_at_locators", &["Edit", "Split", "Regions at Locators"], Proof::More, true, true),
    action("step_input", &["Window", "Show Step Input Keyboard"], Proof::Window, false, false),
];

fn clipboard_changes() -> isize {
    unsafe {
        let board: Option<Retained<AnyObject>> = msg_send![class!(NSPasteboard), generalPasteboard];
        board.map_or(0, |b| msg_send![&*b, changeCount])
    }
}

fn window_titles(app: &Element) -> Vec<String> {
    app.windows().iter().map(Element::title).collect()
}

const CROSSING_CHOICES: [&str; 3] = ["keep", "shorten", "split"];

/// Logic's question after an edit. Only one is known and can be answered in advance: what to do with the MIDI notes that
/// cross a split point (`crossing_notes`). Any other is returned as it is.
fn answer_crossing_notes(dialog: &Element, params: &Object, o: &mut Object) -> Result<(), Outcome> {
    let radios: Vec<(String, Element)> = descendants(dialog, 6, |e| e.role() == "AXRadioButton")
        .into_iter()
        .map(|e| {
            let [title, description] = e.texts(["AXTitle", "AXDescription"]);
            let label = if title.is_empty() { description } else { title };
            (label.to_lowercase(), e)
        })
        .collect();
    let choice = params::text(params, &["crossing_notes"]).to_lowercase();
    let is_known = CROSSING_CHOICES
        .iter()
        .all(|c| radios.iter().any(|(label, _)| label == c));
    let radio = radios.iter().find(|(label, _)| {
        is_known && CROSSING_CHOICES.contains(&choice.as_str()) && *label == choice
    });
    let Some((_, radio)) = radio else {
        let hint = if is_known {
            "Logic asks what to do with the notes that cross the split point: answer with dialog, or call again with crossing_notes: 'keep' | 'shorten' | 'split'"
        } else {
            "Logic asks something: read it and answer with dialog (never answered automatically)"
        };
        let mut body = dialogs::describe_dialog(dialog);
        body.extend(o.clone());
        return Err(Ok(unverified(with(
            body,
            json!({"error": "logic_dialog_open", "hint": hint}),
        ))));
    };
    if radio.flag("AXValue") != Some(true) {
        radio.press();
        pause(200);
    }
    controls::press_named_button(dialog, &["OK"]);
    pause(500);
    o.insert("crossing_notes".into(), choice.into());
    Ok(())
}

pub fn edit_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let name = params::text(params, &["action"])
        .to_lowercase()
        .replace(' ', "_");
    let known: Vec<&str> = EDIT_ACTIONS.iter().map(|a| a.name).collect();
    if name.is_empty() {
        return Ok(ok(object(json!({
            "tool": "logic", "command": "edit", "actions": known, "selected_regions": selected_region_names(main),
            "note": "read only: give action. Actions work on the selected regions (give regions: [names] to select them first) and at the playhead (goto)",
        }))));
    }
    let action = EDIT_ACTIONS
        .iter()
        .find(|a| a.name == name)
        .ok_or_else(|| {
            fail(
                "invalid_params",
                format!("edit takes action: {}", known.join(" | ")),
            )
        })?;
    if action.changes && !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            format!("edit {name} changes the project: call again with confirmed: true"),
        ));
    }
    let mut o = object(json!({"tool": "logic", "command": "edit", "action": name}));
    if params.contains_key("regions") || params.contains_key("region") {
        select_exactly(app, main, params)?;
    }
    let selection_before = selected_region_names(main);
    o.insert("selected_before".into(), selection_before.clone().into());
    if action.needs_selection && selection_before.is_empty() {
        return Err(fail("no_region_selected", format!("edit {name} works on the selected regions and none is selected: give regions: ['exact name', …] (see select {{}})")));
    }
    let before = Before {
        regions: regions::region_snapshot(),
        clipboard: clipboard_changes(),
        windows: window_titles(app),
        playhead_bar: control_bar::current_bar(main),
    };
    press_edit_item(app, main, action, &selection_before)?;
    if ![Proof::Dialog, Proof::Window].contains(&action.proof) {
        if let Some(dialog) = dialogs::alert(app).or_else(|| dialogs::current_dialog(app, "")) {
            if let Err(answer) = answer_crossing_notes(&dialog, params, &mut o) {
                return answer;
            }
        }
    }
    read_result(app, main, action, &before, o)
}

/// A selection that is not exactly the one asked stops everything: regions left selected off screen could be deleted.
fn select_exactly(app: &Element, main: &Element, params: &Object) -> Outcome<()> {
    let mut wanted: Object = params
        .iter()
        .filter(|(k, _)| ["regions", "region", "index", "all_matches"].contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    wanted.insert("exclusive".into(), true.into());
    let selected = accepted(select::select_command(app, main, &wanted))?;
    if let Some(warning) = selected.body.get("warning").and_then(Value::as_str) {
        return Err(fail(
            "selection_unsure",
            format!("{warning} Nothing was done."),
        ));
    }
    Ok(())
}

/// The Edit menu acts on the area that has the keyboard: it is given to the Tracks area first.
fn press_edit_item(
    app: &Element,
    main: &Element,
    action: &EditAction,
    selection: &[String],
) -> Outcome<()> {
    let keys_before = selected_region_keys(main);
    if presence::user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: Logic is not brought to the front now, nothing done",
        ));
    }
    let (_, hidden) = focus::focus_tracks_area(app, main);
    // The selection can drop when the area changes: EXACTLY the same regions are put back, or everything stops.
    if action.needs_selection && selected_region_keys(main) != keys_before {
        for region in regions::all_regions(main) {
            region.set_flag("AXSelected", keys_before.contains(&region_key(&region)));
        }
        pause(300);
        if selected_region_keys(main) != keys_before {
            focus::reshow_panel(hidden.as_deref(), main);
            return Err(fail("selection_changed", "the region selection changed while Logic took the keyboard and could not be put back exactly: nothing done"));
        }
    }
    let why = if ["Functions", "Edit"].contains(&action.path[0]) {
        // The LOCAL menu of the Tracks area aims at it wherever Logic put the keyboard; the menu bar's Edit greyed Copy.
        let request = object(json!({
            "menu": action.path[0], "area": "tracks", "path": action.path[1..].join(" > "), "confirmed": true,
        }));
        accepted(local::local_menu_command(app, main, &request))
            .err()
            .map(|refusal| {
                let read = |key: &str| refusal.body.get(key).and_then(Value::as_str);
                read("hint").or(read("error")).unwrap_or("").to_string()
            })
    } else {
        menu_bar::press_bar_item_fresh(app, action.path, false)
    };
    pause(500);
    focus::reshow_panel(hidden.as_deref(), main);
    let Some(why) = why else { return Ok(()) };
    let hint = if why == menu_bar::REALLY_DISABLED {
        format!(
            "'{}' is disabled for this selection ({})",
            action.path.join(" > "),
            selection.join(", ")
        )
    } else {
        why
    };
    Err(fail("menu_failed", hint))
}

struct Before {
    regions: RegionSnapshot,
    clipboard: isize,
    windows: Vec<String>,
    playhead_bar: Option<i64>,
}

fn read_result(
    app: &Element,
    main: &Element,
    action: &EditAction,
    before: &Before,
    mut o: Object,
) -> Outcome {
    let count_before = before.regions.regions.len();
    let mut after = regions::region_snapshot();
    if [Proof::More, Proof::Fewer].contains(&action.proof) {
        for _ in 0..6 {
            if after.regions.len() != count_before {
                break;
            }
            pause(200);
            after = regions::region_snapshot();
        }
    }
    let added = regions::new_regions(&before.regions, &after);
    let removed = regions::new_regions(&after, &before.regions);
    o.insert("regions_before".into(), count_before.into());
    o.insert("regions_after".into(), after.regions.len().into());
    if !added.is_empty() {
        o.insert("appeared".into(), region_rows(&added).into());
    }
    if !removed.is_empty() {
        o.insert("disappeared".into(), region_rows(&removed).into());
    }
    o.insert("selected_after".into(), selected_region_names(main).into());
    let (done, hint) = match action.proof {
        Proof::More => (
            after.regions.len() > count_before,
            "no new region was read after the command",
        ),
        Proof::Fewer => (
            after.regions.len() < count_before,
            "no region disappeared after the command",
        ),
        Proof::Clipboard => (
            clipboard_changes() != before.clipboard,
            "the clipboard did not change",
        ),
        Proof::SelectionAll => {
            let all = regions::all_regions(main);
            (
                !all.is_empty() && all.iter().all(search::is_selected),
                "not every visible region reads as selected",
            )
        }
        Proof::Moved => {
            o.insert("playhead_bar".into(), before.playhead_bar.into());
            (
                before.playhead_bar.is_some_and(|bar| {
                    !added.is_empty() && added.iter().all(|r| r.start_bar == bar)
                }),
                "no selected region reads at the playhead bar (a region that already started there does not move)",
            )
        }
        Proof::Dialog => {
            if let Some(dialog) = dialogs::current_dialog(app, "") {
                return Ok(ok(with(
                    o,
                    json!({
                        "dialog": dialogs::describe_dialog(&dialog),
                        "verified": false,
                        "note": format!("Logic opened its dialog for {}: read it, set its options with dialog {{action: 'set'}}, then press its button with dialog {{action: 'press'}}", action.name),
                    }),
                )));
            }
            (false, "the dialog did not open")
        }
        Proof::Window => {
            let now = window_titles(app);
            let changed = now != before.windows;
            o.insert("windows".into(), now.into());
            (changed, "no window appeared or disappeared")
        }
    };
    Ok(if done {
        ok(o)
    } else {
        unverified(with(o, json!({"hint": hint})))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_actions_are_sorted_and_whole() {
        assert!(EDIT_ACTIONS.windows(2).all(|w| w[0].name < w[1].name));
        assert!(EDIT_ACTIONS.iter().all(|a| a.path.len() >= 2));
    }

    #[test]
    fn only_harmless_actions_go_without_confirmation() {
        let free: Vec<&str> = EDIT_ACTIONS
            .iter()
            .filter(|a| !a.changes)
            .map(|a| a.name)
            .collect();
        assert_eq!(free, ["copy", "select_all", "step_input"]);
    }
}
