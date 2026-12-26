use crate::commands::transport::tempo_event;
use crate::logic::control_bar;
use crate::macos::ax::Element;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, number, object, ok, reply_of, unverified, Object, Outcome};
use serde_json::{json, Value};

/// Logic gives the tempo in single precision (108.61689758 for 108.6169): read to its four decimals.
fn four_decimals(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

pub fn tempo_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let slider = control_bar::bar_control(main, "Tempo", &["AXSlider"]).ok_or_else(|| {
        fail(
            "control_not_found",
            "the Tempo display was not found in the control bar",
        )
    })?;
    let value = || slider.number("AXValue").map_or(f64::NAN, four_decimals);
    let before = value();
    if before.is_nan() {
        return Err(fail(
            "logic_unreadable",
            "the Tempo display could not be read (Logic busy?): nothing done, try again",
        ));
    }
    if !params.contains_key("bpm") {
        return Ok(ok(object(
            json!({"tool": "logic", "command": "tempo", "bpm": number(before)}),
        )));
    }
    let bpm = params::double(params, &["bpm"])
        .filter(|v| (5.0..=990.0).contains(v))
        .map(four_decimals)
        .ok_or_else(|| {
            fail(
                "invalid_params",
                "bpm must be a number from 5 to 990 (up to 4 decimals, e.g. 123.63)",
            )
        })?;
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "tempo changes the project tempo: call again with confirmed: true",
        ));
    }
    let mut o = object(json!({"tool": "logic", "command": "tempo", "before": number(before)}));
    // The control bar's display only takes whole numbers (123.63 written, 123 read), and keeps the current decimals (124
    // asked from 98.6062 gives 123.6062). Decimals go through the Tempo List: the event of bar 1 IS the project's tempo.
    if bpm.fract() != 0.0 || (before - before.round()).abs() > 0.00005 {
        let event =
            object(json!({"action": "set", "bar": 1, "bpm": number(bpm), "confirmed": true}));
        let set = reply_of(tempo_event::tempo_event_command(app, main, &event));
        o.insert("after".into(), number(value()));
        o.insert("set_through".into(), "Tempo List".into());
        if set.is_error {
            let why = ["hint", "error"]
                .iter()
                .find_map(|k| set.body.get(*k).and_then(Value::as_str))
                .unwrap_or("see tempo_event {}");
            o.insert(
                "hint".into(),
                format!("the decimal tempo was not confirmed in the Tempo List: {why}").into(),
            );
            return Ok(unverified(o));
        }
        let read = set
            .body
            .get("after")
            .and_then(|events| events.get(0)?.get("bpm"))
            .filter(|v| v.is_number());
        if let Some(read) = read {
            o.insert("after".into(), read.clone());
        }
        return Ok(ok(o));
    }
    slider.set_number(bpm);
    pause(250);
    for _ in 0..1000 {
        let c = value();
        if c == bpm {
            break;
        }
        slider.set_number(bpm);
        pause(15);
        if value() == c {
            break;
        }
    }
    let after = value();
    o.insert("after".into(), number(after));
    if after == bpm {
        return Ok(ok(o));
    }
    o.insert(
        "hint".into(),
        "the Tempo display stopped at another value".into(),
    );
    Ok(unverified(o))
}
