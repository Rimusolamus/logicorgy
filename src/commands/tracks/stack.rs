use crate::logic::tracks;
use crate::logic::tracks::{find_tracks, stack_arrow};
use crate::macos::ax::Element;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use serde_json::json;

pub fn track_stack_command(main: &Element, params: &Object) -> Outcome {
    let name = params::text(params, &["name"]);
    let wanted = params::int(params, &["index"])
        .or_else(|| params::int(params, &["number"]).map(|n| n.saturating_sub(1)));
    if wanted.is_none() && name.is_empty() {
        return Err(fail(
            "invalid_params",
            "track_stack needs index (0-based, see tracks {}) or name of the stack's main track",
        ));
    }
    let find = || find_tracks(main, wanted, &name);
    let hits = find();
    let [header] = hits.as_slice() else {
        return Err(fail(
            if hits.is_empty() {
                "track_not_found"
            } else {
                "track_ambiguous"
            },
            format!("{} tracks match: use index (see tracks {{}})", hits.len()),
        ));
    };
    let Some(triangle) = stack_arrow(&header.element) else {
        return Err(fail(
            "not_a_stack",
            "this track is not the main track of a Track Stack",
        ));
    };
    let is_open = |t: &Element| t.number("AXValue").unwrap_or(0.0) >= 1.0;
    let read = || {
        find()
            .first()
            .and_then(|h| stack_arrow(&h.element))
            .map(|t| is_open(&t))
    };
    let before = is_open(&triangle);
    let mut o = object(json!({
        "tool": "logic", "command": "track_stack", "name": header.name, "index": header.index, "was_open": before,
    }));
    let Some(want) = params::boolean(params, &["open"]) else {
        return Ok(ok(merged(&o, json!({"open": before}))));
    };
    if before != want {
        triangle.press();
        for _ in 0..20 {
            pause(100);
            if read() == Some(want) {
                break;
            }
        }
    }
    let now = read();
    o.insert("open".into(), now.unwrap_or(before).into());
    o.insert(
        "tracks_visible".into(),
        tracks::track_headers(main).len().into(),
    );
    Ok(if now == Some(want) {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": "the stack arrow did not read back in the wanted state"}),
        ))
    })
}
