use crate::logic::tracks::{indexed_track_names, label_of, name_of_track, still_only_selected};
use crate::logic::{dialogs, focus, menu_bar, tracks};
use crate::macos::ax::Element;
use crate::macos::presence::user_is_busy;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use serde_json::json;
use std::collections::BTreeMap;

pub fn track_duplicate(
    app: &Element,
    main: &Element,
    index: usize,
    name: &str,
    params: &Object,
    hidden: &mut Option<String>,
) -> Outcome {
    let with_content = params::boolean(params, &["with_content", "content"]) == Some(true);
    let item = if with_content {
        "New Track With Duplicate Settings and Content"
    } else {
        "New Track With Duplicate Settings"
    };
    let before = indexed_track_names(main);
    let mut o = object(json!({
        "tool": "logic", "command": "track_duplicate", "source": name, "source_index": index,
        "with_content": with_content, "tracks_before": before.len(),
    }));
    if user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the menu was not opened, nothing duplicated",
        ));
    }
    if !still_only_selected(main, &label_of(main, index)) {
        return Err(fail(
            "selection_changed",
            "the track selection changed while waiting for a quiet keyboard: nothing duplicated",
        ));
    }
    *hidden = focus::focus_tracks_area(app, main).1;
    if !focus::focus_track_header(main, index) {
        return Err(fail("focus_failed", format!("the keyboard focus could not be given to the header of track {index}: nothing duplicated")));
    }
    if let Some(why) = menu_bar::press_bar_item_fresh(app, &["Track", "Other", item], false) {
        return Err(fail(
            "menu_failed",
            if why == menu_bar::REALLY_DISABLED {
                format!("'Track > Other > {item}' is disabled")
            } else {
                why
            },
        ));
    }
    let mut count = before.len();
    for _ in 0..25 {
        pause(100);
        count = tracks::track_headers(main).len();
        if count == before.len() + 1 {
            break;
        }
        if let Some(alert) = dialogs::alert(app) {
            let mut r = o;
            for (key, value) in dialogs::describe_dialog(&alert) {
                r.insert(key, value);
            }
            return Ok(unverified(merged(
                &r,
                json!({"error": "logic_dialog_open", "hint": "Logic asks something: read it and answer with dialog"}),
            )));
        }
    }
    o.insert("tracks_after".into(), count.into());
    if count != before.len() + 1 {
        return Ok(unverified(merged(
            &o,
            json!({"hint": "the track list did not grow by one"}),
        )));
    }
    // The copy lands right below its source.
    let new_index = index + 1;
    let copy = name_of_track(main, new_index);
    o.insert("new_index".into(), new_index.into());
    o.insert(
        "new_track".into(),
        copy.clone().unwrap_or_else(|| "?".into()).into(),
    );
    let Some(copy) = copy else {
        return Ok(unverified(merged(
            &o,
            json!({"hint": format!("the new track could not be read at index {new_index}: check tracks {{}}")}),
        )));
    };
    let shifted = only_shifted_below(&before, &indexed_track_names(main), new_index);
    Ok(if shifted && copy.starts_with(name) {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": "a track was added, but not right below the source: check tracks {}"}),
        ))
    })
}

/// Tracks above the new one keep their index, those below move down by one; a track out of view says nothing.
fn only_shifted_below(
    before: &BTreeMap<usize, String>,
    after: &BTreeMap<usize, String>,
    new_index: usize,
) -> bool {
    before.iter().all(|(i, name)| {
        after
            .get(&if *i < new_index { *i } else { i + 1 })
            .is_none_or(|n| n == name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_moves_only_what_is_below_it() {
        let map = |l: &[(usize, &str)]| {
            l.iter()
                .map(|(i, n)| (*i, n.to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        let before = map(&[(3, "Kick"), (4, "Bass"), (5, "Pad")]);
        let good = map(&[(3, "Kick"), (4, "Bass"), (5, "Bass"), (6, "Pad")]);
        let bad = map(&[(3, "Bass"), (4, "Kick"), (5, "Bass"), (6, "Pad")]);
        assert!(only_shifted_below(&before, &good, 5));
        assert!(only_shifted_below(&before, &map(&[(4, "Bass")]), 5));
        assert!(!only_shifted_below(&before, &bad, 5));
    }
}
