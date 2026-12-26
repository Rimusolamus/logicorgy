use crate::commands::menus::key_command;
use crate::macos::ax::Element;
use crate::macos::search::descendants;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{
    accepted, fail, number, object, ok, opt_number, unverified, with, Object, Outcome,
};
use serde_json::{json, Value};

/// The zoom sliders of the Tracks area (not those of the editors): horizontal, vertical.
fn tracks_zoom_sliders(main: &Element) -> (Option<Element>, Option<Element>) {
    let tracks = main
        .children()
        .into_iter()
        .find(|e| e.is("AXGroup", "Tracks"))
        .unwrap_or_else(|| main.clone());
    let sliders = descendants(&tracks, 6, |e| e.role() == "AXSlider");
    let named = |name: &str| sliders.iter().find(|e| e.description() == name).cloned();
    (named("Horizontal Zoom"), named("Vertical Zoom"))
}

/// One write moves one step towards the written value: repeated until it is reached, within 2 % of the slider's travel.
/// Returns what went wrong.
fn set_zoom(slider: Option<&Element>, wanted: f64, label: &str) -> Option<String> {
    let range = slider.and_then(|s| {
        let [low, high] = s.numbers(["AXMinValue", "AXMaxValue"]);
        Some((s, low?, high?))
    });
    let Some((slider, low, high)) = range else {
        return Some(format!("{label} zoom slider not found"));
    };
    if !(low..=high).contains(&wanted) {
        return Some(format!("{label} must be between {low:?} and {high:?}"));
    }
    let tolerance = ((high - low) * 0.02).max(0.0001);
    let mut last = f64::NAN;
    for _ in 0..400 {
        let Some(now) = slider.number("AXValue") else {
            break;
        };
        if (now - wanted).abs() <= tolerance || now == last {
            break;
        }
        last = now;
        slider.set_number(wanted);
        pause(40);
    }
    slider
        .number("AXValue")
        .filter(|now| (now - wanted).abs() > tolerance)
        .map(|now| format!("{label} zoom reads {now:?} instead of {wanted:?}"))
}

pub fn zoom_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let (horizontal, vertical) = tracks_zoom_sliders(main);
    let row = |slider: &Option<Element>| -> Value {
        let Some(slider) = slider else {
            return Value::Null;
        };
        match slider.numbers(["AXValue", "AXMinValue", "AXMaxValue"]) {
            [Some(value), min, max] => {
                json!({"value": number(value), "min": opt_number(min), "max": opt_number(max)})
            }
            _ => Value::Null,
        }
    };
    let state = || json!({"horizontal": row(&horizontal), "vertical": row(&vertical)});
    let base = object(json!({"tool": "logic", "command": "zoom"}));
    let want_h = params::double(params, &["horizontal"]);
    let want_v = params::double(params, &["vertical"]);
    let fit = params::boolean(params, &["fit"]) == Some(true);
    let before = state();
    if want_h.is_none() && want_v.is_none() && !fit {
        return Ok(ok(with(
            with(base, before),
            json!({"note": "read only: give horizontal and / or vertical (a slider value between min and max), or fit: true"}),
        )));
    }
    if horizontal.is_none() && vertical.is_none() {
        return Err(fail(
            "control_not_found",
            "the zoom sliders of the Tracks area were not found",
        ));
    }
    if fit {
        // "Zoom to fit" exists only as a key command, sent to Logic's process alone.
        let key = object(
            json!({"name": "Toggle Zoom to fit Selection or All Contents", "confirmed": true}),
        );
        accepted(key_command::key_command_command(app, &key, false))?;
        pause(400);
    }
    let problems: Vec<String> = [
        (&horizontal, want_h, "horizontal"),
        (&vertical, want_v, "vertical"),
    ]
    .into_iter()
    .filter_map(|(slider, wanted, label)| set_zoom(slider.as_ref(), wanted?, label))
    .collect();
    let after = state();
    let moved = zoom_moved(&before, &after);
    let mut o = with(base, json!({"before": before, "after": after}));
    if fit {
        o.insert(
            "note".into(),
            "fit toggles between the fitted view and the view before it".into(),
        );
        if !moved && want_h.is_none() && want_v.is_none() {
            return Ok(unverified(with(
                o,
                json!({"hint": "neither zoom slider moved: the view may already be fitted, or the key did not reach the Tracks area"}),
            )));
        }
    }
    Ok(if problems.is_empty() {
        ok(o)
    } else {
        unverified(with(o, json!({"hint": problems.join(" ; ")})))
    })
}

fn zoom_moved(before: &Value, after: &Value) -> bool {
    ["horizontal", "vertical"].iter().any(|key| {
        let value = |state: &Value| state[key]["value"].as_f64();
        matches!((value(before), value(after)), (Some(b), Some(a)) if (a - b).abs() > 0.0001)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zoom_moves_only_when_both_readings_exist() {
        let at = |h: Value| json!({"horizontal": {"value": h}, "vertical": null});
        assert!(zoom_moved(&at(json!(0.2)), &at(json!(0.5))));
        assert!(!zoom_moved(&at(json!(0.2)), &at(json!(0.20001))));
        assert!(!zoom_moved(&at(Value::Null), &at(json!(0.5))));
    }
}
