use crate::logic::{focus, menu_bar, tracks};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::system::pause;
use crate::shared::reply::{fail, object, ok, unverified, with, Object, Outcome};
use crate::shared::{params, text};
use serde_json::json;

const SORT_CHOICES: [&str; 7] = [
    "Track Name",
    "MIDI Channel",
    "Used, Unused",
    "Audio Channel",
    "Creation Date",
    "Output Channel",
    "Instrument Name",
];

pub fn track_sort_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let wanted = text::canon(&params::text(params, &["by"]));
    let by = SORT_CHOICES
        .into_iter()
        .find(|c| text::canon(c) == wanted)
        .ok_or_else(|| {
            let quoted: Vec<String> = SORT_CHOICES.iter().map(|c| format!("'{c}'")).collect();
            fail(
                "invalid_params",
                format!("track_sort takes by: {}", quoted.join(" | ")),
            )
        })?;
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", "track_sort reorders the tracks of the project: call again with confirmed: true (undo puts the order back)"));
    }
    let before = tracks::track_names(main);
    if presence::user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the menu was not opened, nothing sorted",
        ));
    }
    // Pressed with Logic behind, this item does nothing at all: the menu is opened for real, with the keyboard in the Tracks area.
    let (_, hidden) = focus::focus_tracks_area(app, main);
    focus::focus_track_headers(main);
    let why = menu_bar::press_bar_item_fresh(app, &["Track", "Sort Tracks by", by], true);
    focus::reshow_panel(hidden.as_deref(), main);
    if let Some(why) = why {
        return Err(fail(
            "menu_failed",
            if why == menu_bar::REALLY_DISABLED {
                format!("'Track > Sort Tracks by > {by}' is disabled")
            } else {
                why
            },
        ));
    }
    pause(600);
    let after = tracks::track_names(main);
    let changed = before != after;
    let sorted = |names: &[String]| {
        let mut names = names.to_vec();
        names.sort();
        names
    };
    let same_tracks = sorted(&before) == sorted(&after);
    let o = object(
        json!({"tool": "logic", "command": "track_sort", "by": by, "order_before": before, "order_after": after, "changed": changed}),
    );
    // The same tracks in another order: a change after the press is the proof of the sort.
    let hint = if !same_tracks {
        "the track list does not hold the same tracks after the sort: check tracks {}"
    } else if changed {
        return Ok(ok(with(
            o,
            json!({"note": "the order changed: undo {activate: true} reads 'Undo Sort Tracks' to put it back"}),
        )));
    } else if by == "Track Name" {
        "Logic did not reorder anything: on Logic 12.3.1 'Sort Tracks by > Track Name' has no effect when pressed this way (Creation Date and Output Channel do work). Reorder by dragging track headers in Logic"
    } else {
        "the order did not change: the tracks may already be in that order"
    };
    Ok(unverified(with(o, json!({"hint": hint}))))
}
