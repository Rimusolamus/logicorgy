use crate::logic::fader::{fader_db, fader_position, FADER_LAW};
use crate::logic::strips;
use crate::logic::strips::pick_strip;
use crate::macos::ax::Element;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, number, object, ok, unverified, Object, Outcome};
use serde_json::json;

pub fn fader_pan_command(main: &Element, which: &str, params: &Object) -> Outcome {
    let name = params::text(params, &["strip", "name"]);
    let track = params::int(params, &["track"]);
    if name.is_empty() && track.is_none() {
        return Err(fail(
            "invalid_params",
            if which == "fader" {
                "fader requires strip (exact name) or track (mixer index), and db (e.g. -6, 0, +3 ; '-inf' for silence); without db it reads the level"
            } else {
                "pan requires strip or track, and value (-64 = left … 0 = centre … 63 = right); without value it reads the pan"
            },
        ));
    }
    let strips = strips::strips_in(main);
    if strips.is_empty() {
        return Err(fail("mixer_not_visible", "no mixer strip in the main window: show the Mixer first (panel {name: 'Mixer', on: true})"));
    }
    let strip = pick_strip(&strips, &name, track).map_err(|why| fail("strip_not_found", why))?;
    let strip_name = strip.description();
    // In the separate Mixer window descriptions are one word ("volumeFader").
    let names: &[&str] = if which == "fader" {
        &["volume fader", "volumeFader"]
    } else {
        &["pan"]
    };
    let slider = strip
        .children()
        .into_iter()
        .find(|e| {
            let [role, description] = e.texts(["AXRole", "AXDescription"]);
            role == "AXSlider" && names.contains(&description.as_str())
        })
        .ok_or_else(|| {
            fail(
                "control_not_found",
                format!("'{strip_name}' has no {which} control"),
            )
        })?;
    let raw = || slider.number("AXValue").unwrap_or(f64::NAN);
    // A write moves by ONE step toward the value written: one step at a time, read back.
    let step_to = |target: f64, limit: usize| {
        for _ in 0..limit {
            let c = raw();
            if c == target || c.is_nan() {
                return;
            }
            slider.set_number(c + if target > c { 1.0 } else { -1.0 });
            pause(16);
            if raw() == c {
                return;
            }
        }
    };
    let mut o = object(json!({"tool": "logic", "command": which, "strip": strip_name}));
    let now = raw();
    if now.is_nan() {
        return Err(fail("logic_unreadable", format!("the {which} value of '{strip_name}' could not be read (Logic busy?): nothing done, try again")));
    }
    if which == "pan" {
        if !params.contains_key("value") {
            o.insert("value".into(), number(now));
            return Ok(ok(o));
        }
        let v = params::double(params, &["value"])
            .filter(|v| (-64.0..=63.0).contains(v) && v.fract() == 0.0)
            .ok_or_else(|| {
                fail(
                    "invalid_params",
                    "pan value must be an integer from -64 to 63",
                )
            })?;
        if !params::confirmed(params) {
            return Err(fail(
                "confirmation_required",
                "pan changes the mix: call again with confirmed: true",
            ));
        }
        o.insert("before".into(), number(now));
        step_to(v, 140);
        let after = raw();
        o.insert("after".into(), number(after));
        if after == v {
            return Ok(ok(o));
        }
        o.insert(
            "hint".into(),
            "the pan knob stopped at another value".into(),
        );
        return Ok(unverified(o));
    }
    if slider.number("AXMaxValue") != Some((FADER_LAW.len() - 1) as f64) {
        return Err(fail(
            "fader_scale_unknown",
            "this fader does not have the measured 0..233 scale: level not set",
        ));
    }
    let Some(asked) = params.get("db") else {
        o.insert("db".into(), fader_db(now));
        return Ok(ok(o));
    };
    let target = if asked
        .as_str()
        .is_some_and(|t| t.to_lowercase().contains("inf"))
    {
        f64::NEG_INFINITY
    } else {
        params::double(params, &["db"])
            .filter(|v| (-96.0..=6.0).contains(v))
            .ok_or_else(|| {
                fail(
                    "invalid_params",
                    "db must be a number from -96 to +6, or '-inf'",
                )
            })?
    };
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "fader changes the mix: call again with confirmed: true",
        ));
    }
    let goal = fader_position(target) as f64;
    o.insert("before_db".into(), fader_db(now));
    step_to(goal, 260);
    let after = raw();
    o.insert("after_db".into(), fader_db(after));
    o.insert(
        "requested_db".into(),
        if target.is_infinite() {
            "-inf".into()
        } else {
            number(target)
        },
    );
    if after == goal {
        return Ok(ok(o));
    }
    o.insert(
        "hint".into(),
        "the fader stopped before the target position".into(),
    );
    Ok(unverified(o))
}
