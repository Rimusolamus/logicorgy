use crate::logic::track_report::track_row;
use crate::logic::track_view::{empty_point, scroll_header_into_view};
use crate::logic::tracks::{
    find_tracks, indexes_of, is_stack_main, joined, listed, selected_headers, Header,
};
use crate::logic::{app, mouse, regions, tracks};
use crate::macos::ax::Element;
use crate::macos::search::is_selected;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use serde_json::{json, Value};

pub fn track_select_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    if let Some(many) = params.get("indexes").or_else(|| params.get("names")) {
        return track_select_many(main, many, !params.contains_key("indexes"));
    }
    let name = params::text(params, &["name"]);
    // index and number are positions in the track list. "track" is a mixer strip elsewhere: not accepted here, so that one
    // word never aims at two things.
    let wanted = params::int(params, &["index"]).or_else(|| {
        params::int(params, &["number"])
            .filter(|n| (1..=100_000).contains(n))
            .map(|n| n - 1)
    });
    if params.contains_key("track") && wanted.is_none() && name.is_empty() {
        return Err(fail("invalid_params", "use index (0-based position in the track list, see tracks {}) or name: `track` is the mixer strip index of the mixer and plug-in commands"));
    }
    if wanted.is_none() && name.is_empty() {
        return Err(fail("invalid_params", "track_select needs index (0-based), number (1-based) or name (exact track name; see tracks {})"));
    }
    // Index AND name given: they must agree, or a track moved in between would be taken silently.
    let find = || find_tracks(main, wanted, &name);
    let hits = find();
    if hits.is_empty() {
        return Err(fail(
            "track_not_found",
            format!(
                "no such track in the track list. Tracks: {}",
                listed(&tracks::track_headers(main))
            ),
        ));
    }
    if hits.len() > 1 {
        return Err(fail(
            "track_ambiguous",
            format!(
                "{} tracks are named '{name}' (indexes {}): use index",
                hits.len(),
                joined(&indexes_of(&hits))
            ),
        ));
    }
    let header = &hits[0].element;
    let was_selected = is_selected(header);
    let mut o =
        object(json!({"tool": "logic", "command": "track_select", "was_selected": was_selected}));
    if !(was_selected && selected_headers(main).len() == 1) {
        // The header list accepts being told which children are selected: no mouse, Logic stays behind. Neither AXSelected,
        // AXFocused nor the header's "Has Focus" button does it.
        let Some(list) = header.parent() else {
            return Err(fail(
                "control_not_found",
                "the track list that holds this header was not found",
            ));
        };
        let status = list.set_elements("AXSelectedChildren", std::slice::from_ref(header));
        if status != 0 {
            return Err(fail(
                "select_refused",
                format!("Logic refused the selection (Accessibility error {status})"),
            ));
        }
        // Taken means selected ALONE, or with the subtracks of its own stack.
        let tries = if app::is_version_13_or_later() { 4 } else { 15 };
        let took = (0..tries).any(|_| {
            pause(100);
            find().first().is_some_and(|h| {
                is_selected(&h.element)
                    && (is_stack_main(&h.element) || selected_headers(main).len() == 1)
            })
        });
        // Logic 13 accepts the write without an error and does nothing: the header itself is clicked, on an empty spot.
        let fresh = if took {
            None
        } else {
            find().into_iter().next()
        };
        if let Some(mut fresh) = fresh {
            if scroll_header_into_view(&fresh.element) {
                o.insert("scrolled".into(), true.into());
                if let Some(again) = find().into_iter().next() {
                    fresh = again;
                }
            }
            let Some(point) = empty_point(&fresh.element) else {
                return Err(fail("no_free_spot", "the track could not be selected: Logic ignored the selection by Accessibility, and its header has no empty spot to click (make the track taller)"));
            };
            if let Some(refusal) = mouse::verified_mouse(
                app,
                &fresh.element,
                fresh.element.frame(),
                point,
                mouse::MouseGesture::Click,
                true,
            ) {
                let read = |key: &str| refusal.body.get(key).and_then(Value::as_str).unwrap_or("");
                return Err(fail(
                    read("error"),
                    format!("the track could not be selected: Logic ignored the selection by Accessibility, and the click on its header was refused: {}", read("hint")),
                ));
            }
            o.insert("via".into(), "click on the track header".into());
            for _ in 0..15 {
                pause(100);
                if find().first().is_some_and(|h| is_selected(&h.element)) {
                    break;
                }
            }
        }
    }
    let Some(fresh) = find().into_iter().next() else {
        return Ok(unverified(merged(
            &o,
            json!({"hint": "the track header disappeared after the press"}),
        )));
    };
    o.extend(track_row(&fresh.element, &regions::regions(main).0));
    let now = indexes_of(&selected_headers(main));
    o.insert("selected_tracks".into(), now.clone().into());
    let taken = is_selected(&fresh.element);
    if taken && now == [fresh.index] {
        return Ok(ok(o));
    }
    // Logic selects a stack's subtracks with its main track.
    if taken && is_stack_main(&fresh.element) && now.first() == Some(&fresh.index) {
        o.insert("stack_members_selected".into(), now[1..].to_vec().into());
        o.insert(
            "note".into(),
            "this is the main track of a Track Stack: Logic selects its subtracks with it".into(),
        );
        return Ok(ok(o));
    }
    let hint = if taken {
        format!("the track is selected, but not alone: selected tracks are {now:?}")
    } else {
        "the track did not read back as selected".into()
    };
    Ok(unverified(merged(&o, json!({"hint": hint}))))
}

fn track_select_many(main: &Element, list: &Value, by_name: bool) -> Outcome {
    let items = list
        .as_array()
        .filter(|l| (1..=500).contains(&l.len()))
        .ok_or_else(|| fail("invalid_params", "indexes must be a list of 0-based track positions (names: a list of exact track names), 1 to 500 of them"))?;
    let headers = tracks::track_headers(main);
    let mut picked: Vec<&Header> = Vec::new();
    for item in items {
        let matches: Vec<&Header> = if by_name {
            let wanted = item
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fail("invalid_params", "names must be exact track names"))?;
            let matches: Vec<&Header> = headers.iter().filter(|h| h.name == wanted).collect();
            if matches.len() > 1 {
                let at: Vec<usize> = matches.iter().map(|h| h.index).collect();
                return Err(fail(
                    "track_ambiguous",
                    format!(
                        "{} tracks are named '{wanted}' (indexes {}): use indexes",
                        matches.len(),
                        joined(&at)
                    ),
                ));
            }
            matches
        } else {
            let wanted = params::int(&object(json!({"i": item})), &["i"]).ok_or_else(|| {
                fail(
                    "invalid_params",
                    "indexes must be whole numbers (0-based track positions)",
                )
            })?;
            headers
                .iter()
                .filter(|h| h.index as i64 == wanted)
                .collect()
        };
        let Some(hit) = matches.first() else {
            let shown = item.as_str().map_or_else(|| item.to_string(), String::from);
            return Err(fail(
                "track_not_found",
                format!(
                    "no track {shown} in the track list. Tracks: {}",
                    listed(&headers)
                ),
            ));
        };
        if !picked.iter().any(|h| h.element == hit.element) {
            picked.push(hit);
        }
    }
    let parent = picked[0].element.parent().ok_or_else(|| {
        fail(
            "control_not_found",
            "the track list that holds these headers was not found",
        )
    })?;
    let mut wanted: Vec<usize> = picked.iter().map(|h| h.index).collect();
    wanted.sort_unstable();
    let elements: Vec<Element> = picked.iter().map(|h| h.element.clone()).collect();
    let status = parent.set_elements("AXSelectedChildren", &elements);
    if status != 0 {
        return Err(fail(
            "select_refused",
            format!("Logic refused the selection (Accessibility error {status})"),
        ));
    }
    let selected_now = || indexes_of(&selected_headers(main));
    let mut now = selected_now();
    for _ in 0..15 {
        if now == wanted {
            break;
        }
        pause(100);
        now = selected_now();
    }
    let o = object(
        json!({"tool": "logic", "command": "track_select", "requested": wanted, "selected_tracks": now}),
    );
    if now == wanted {
        return Ok(ok(o));
    }
    if wanted.iter().all(|i| now.contains(i)) && elements.iter().any(is_stack_main) {
        let extras: Vec<usize> = now.into_iter().filter(|i| !wanted.contains(i)).collect();
        return Ok(ok(merged(
            &o,
            json!({"stack_members_selected": extras, "note": "a Track Stack main track is in the selection: Logic selects its subtracks with it"}),
        )));
    }
    Ok(unverified(merged(
        &o,
        json!({"hint": "the selection read back differs from the tracks asked for"}),
    )))
}
