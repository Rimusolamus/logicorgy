//! transport: play, stop and moves of the playhead through the control bar, with Logic behind.

use crate::logic::control_bar;
use crate::logic::control_bar::{
    bar_control, current_bar, goto_bar, is_playing, not_reached, position_text, CONTROL_ROLES,
};
use crate::macos::ax::Element;
use crate::macos::system::wait_for;
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, with, Object, Outcome};
use serde_json::json;

pub fn transport_command(main: &Element, params: &Object) -> Outcome {
    let mut action = params::text(params, &["action"]).to_lowercase();
    if action.is_empty() {
        let mut o = object(json!({"tool": "logic", "command": "transport", "action": "read"}));
        o.extend(control_bar::transport_state(main));
        return Ok(ok(o));
    }
    let steps = params::int(params, &["bars"]).unwrap_or(1).clamp(1, 9999);
    match action.as_str() {
        "rewind" | "back" => return move_bars(main, -steps, "transport", "rewind"),
        "forward" | "fast_forward" => return move_bars(main, steps, "transport", "forward"),
        "start" | "beginning" => {
            let (reached, position) = goto_bar(main, 1, 1);
            let o = object(
                json!({"tool": "logic", "command": "transport", "action": "start", "position": position}),
            );
            return Ok(if reached {
                ok(o)
            } else {
                unverified(with(
                    o,
                    json!({"hint": "the position display did not read back 1.1"}),
                ))
            });
        }
        // Logic has no separate pause: Stop leaves the playhead where it is.
        "pause" => action = "stop".into(),
        _ => {}
    }
    if !["play", "stop"].contains(&action.as_str()) {
        return Err(fail("invalid_params", "transport takes action: play | stop | pause | rewind | forward | start (nothing = read the state); rewind and forward take bars: n"));
    }
    let want_playing = action == "play";
    let base = object(json!({"tool": "logic", "command": "transport", "action": action}));
    if is_playing(main) == Some(want_playing) {
        return Ok(ok(with(
            base,
            json!({"playing": want_playing, "note": "already in that state"}),
        )));
    }
    let name = if want_playing { "Play" } else { "Stop" };
    let button = bar_control(main, name, &CONTROL_ROLES).ok_or_else(|| {
        fail(
            "control_not_found",
            format!("the {name} control was not found in the control bar"),
        )
    })?;
    button.press();
    let done = wait_for(20, 100, || {
        (is_playing(main) == Some(want_playing)).then_some(())
    });
    Ok(if done.is_some() {
        ok(with(
            base,
            json!({"playing": want_playing, "position": position_text(main)}),
        ))
    } else {
        unverified(with(
            base,
            json!({
                "playing": is_playing(main),
                "hint": "the Play control did not read back the requested state within 2 s",
            }),
        ))
    })
}

pub fn goto_command(main: &Element, params: &Object) -> Outcome {
    if !params.contains_key("bar") {
        if let Some(delta) = params::int(params, &["bars"]).filter(|d| (-9999..=9999).contains(d)) {
            return move_bars(main, delta, "goto", "relative");
        }
    }
    let bar = params::int(params, &["bar"])
        .filter(|b| (1..=9999).contains(b))
        .ok_or_else(|| fail("invalid_params", "goto requires bar: 1..9999 (optional beat: 1..16), or bars: ±n to move from the playhead"))?;
    let beat = params::int(params, &["beat"]).unwrap_or(1);
    let (reached, position) = goto_bar(main, bar, beat);
    let hint = not_reached(bar, &position);
    let o = object(
        json!({"tool": "logic", "command": "goto", "requested": format!("{bar}.{beat}"), "position": position, "playing": is_playing(main)}),
    );
    Ok(if reached {
        ok(o)
    } else {
        unverified(with(o, json!({"hint": hint})))
    })
}

fn move_bars(main: &Element, delta: i64, command: &str, action: &str) -> Outcome {
    let from = current_bar(main).ok_or_else(|| {
        fail(
            "position_unreadable",
            "the bar display could not be read in the control bar",
        )
    })?;
    let target = (from + delta).clamp(1, 9999);
    let (reached, position) = goto_bar(main, target, 1);
    let hint = not_reached(target, &position);
    let o = object(json!({
        "tool": "logic", "command": command, "action": action, "from_bar": from, "requested": format!("{target}.1"),
        "position": position, "playing": is_playing(main),
    }));
    Ok(if reached {
        ok(o)
    } else {
        unverified(with(o, json!({"hint": hint})))
    })
}
