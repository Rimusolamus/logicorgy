use crate::logic::mouse::{gesture_or_refusal, px, safe_px, MouseGesture, USER_BUSY_NOW};
use crate::logic::targets::{choose, mouse_targets};
use crate::logic::timeline::{bar_x, no_scale, timeline_scale};
use crate::macos::ax::{Element, Point};
use crate::macos::presence;
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, with, Object, Outcome};
use serde_json::json;

pub fn mouse_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let action = params::text(params, &["action"]).to_lowercase();
    let kind = params::text(params, &["target"]).to_lowercase();
    let name = params::text(params, &["name"]);
    if !["click", "double_click", "drag"].contains(&action.as_str())
        || !["region", "track", "lane", "strip", "ruler", "cycle"].contains(&kind.as_str())
    {
        return Err(fail("invalid_params", "mouse requires action: click | double_click | drag, target: region | track | lane | strip | ruler | cycle, name (not for ruler / cycle), optional index, where to grab inside the target: fx, fy (0..1, default 0.5) or bar (timeline position), and for drag: to_fx / to_fy, or to_bar, or bars (delta), or dx / dy (pixels); confirmed: true"));
    }
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "a real mouse gesture acts on the project: call again with confirmed: true",
        ));
    }
    for (key, limit) in [
        ("bar", 10000),
        ("to_bar", 10000),
        ("bars", 1000),
        ("dx", 10000),
        ("dy", 10000),
    ] {
        if params.contains_key(key)
            && !params::double(params, &[key]).is_some_and(|v| v.abs() <= f64::from(limit))
        {
            return Err(fail(
                "invalid_params",
                format!("{key} must be a number between -{limit} and {limit}"),
            ));
        }
    }
    // Calm first, measure next: a measure must not grow old during a wait.
    if presence::user_is_busy() {
        return Err(fail("user_busy", USER_BUSY_NOW));
    }
    let element = choose(
        params,
        mouse_targets(app, main, &kind, &name),
        || {
            fail(
                "target_not_found",
                format!("no {kind} matching '{name}' is visible in the main window"),
            )
        },
        |n| {
            fail(
                "target_ambiguous",
                format!("{n} {kind} elements match '{name}': add index (0 = highest on screen)"),
            )
        },
    )?;
    let f = element.frame();
    let scale = timeline_scale(main);
    let unit = |key: &str, fallback: f64| {
        if !params.contains_key(key) {
            return Some(fallback);
        }
        params::double(params, &[key]).filter(|v| (0.0..=1.0).contains(v))
    };
    let inside = |fx: f64, fy: f64| Point {
        x: f.x + f.width * fx,
        y: f.y + f.height * fy,
    };
    // The UPPER half of the ruler switches the cycle on a click, the LOWER half places the playhead: low by default.
    let (Some(fx), Some(fy)) = (
        unit("fx", 0.5),
        unit("fy", if kind == "ruler" { 0.8 } else { 0.5 }),
    ) else {
        return Err(fail("invalid_params", "fx and fy must be between 0 and 1"));
    };
    let mut start = inside(fx, fy);
    if let Some(bar) = params::double(params, &["bar"]) {
        start.x = bar_x(scale.ok_or_else(|| no_scale("use fx instead of bar"))?, bar);
    }
    let mut o = object(json!({
        "tool": "logic", "command": "mouse", "action": action, "target": kind, "element": element.description(),
        "from": [safe_px(start.x), safe_px(start.y)],
    }));
    let gesture = match action.as_str() {
        "drag" => {
            let mut to = start;
            if let Some(bar) = params::double(params, &["to_bar"]) {
                to.x = bar_x(
                    scale.ok_or_else(|| no_scale("use dx instead of to_bar"))?,
                    bar,
                );
            } else if let Some(bars) = params::double(params, &["bars"]) {
                to.x += bars * scale.ok_or_else(|| no_scale("use dx instead of bars"))?.1;
            } else if params.contains_key("to_fx") || params.contains_key("to_fy") {
                let (Some(tx), Some(ty)) = (unit("to_fx", fx), unit("to_fy", fy)) else {
                    return Err(fail(
                        "invalid_params",
                        "to_fx and to_fy must be between 0 and 1",
                    ));
                };
                to = inside(tx, ty);
            }
            to.x += params::double(params, &["dx"]).unwrap_or(0.0);
            to.y += params::double(params, &["dy"]).unwrap_or(0.0);
            if (to.x - start.x).abs() < 2.0 && (to.y - start.y).abs() < 2.0 {
                return Err(fail(
                    "invalid_params",
                    "the drag has no distance: give to_bar, bars, to_fx / to_fy, or dx / dy",
                ));
            }
            o.insert("to".into(), json!([safe_px(to.x), safe_px(to.y)]));
            MouseGesture::Drag(to)
        }
        "double_click" => MouseGesture::DoubleClick,
        _ => MouseGesture::Click,
    };
    gesture_or_refusal(app, &element, f, start, gesture, false)?;
    // The musical effect is not read here, so it is not announced as verified.
    Ok(ok(with(
        o,
        json!({
            "frame_before": px(&f), "frame_after": px(&element.frame()), "verified": false,
            "note": "gesture SENT, effect NOT read back by this command: frames are those of the target before and after; read the project state (region_get, cycle {}, select {}, a screenshot) to confirm the result",
        }),
    )))
}
