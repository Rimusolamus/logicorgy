use crate::logic::control_bar;
use crate::logic::menu_bar::bar_item;
use crate::logic::mouse::{verified_mouse, MouseGesture};
use crate::logic::timeline::{bar_x, timeline_scale};
use crate::macos::ax::{Element, Point};
use crate::macos::screen::right;
use crate::macos::system::pause;
use crate::macos::{presence, search};
use crate::shared::params;
use crate::shared::reply::{
    fail, number, object, ok, refusal_info, unverified, with, Object, Outcome,
};
use serde_json::{json, Value};

fn cycle_region(main: &Element) -> Option<Element> {
    search::collect_limited(main, 13, |e| e.is("AXLayoutItem", "cycle region"))
        .into_iter()
        .next()
}

fn cycle_box(main: &Element) -> Option<Element> {
    control_bar::bar_control(main, "Cycle", &["AXCheckBox"])
}

fn cycle_state(main: &Element) -> Object {
    let mut o = Object::new();
    if let Some(b) = cycle_box(main) {
        o.insert("cycle_on".into(), (b.flag("AXValue") == Some(true)).into());
    }
    if let (Some(c), Some(scale)) = (cycle_region(main), timeline_scale(main)) {
        let f = c.frame();
        let bar = |x: f64| number(((1.0 + (x - scale.0) / scale.1) * 100.0).round() / 100.0);
        o.insert("start_bar".into(), bar(f.x));
        o.insert("end_bar".into(), bar(right(&f)));
    }
    o
}

pub fn cycle_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let mut o = object(json!({"tool": "logic", "command": "cycle"}));
    let on = params::boolean(params, &["on"]);
    let from_selection = params::boolean(params, &["selection"]) == Some(true);
    refuse_strangers(params)?;
    let wants_edges = params.contains_key("start") || params.contains_key("end");
    if on.is_none() && !from_selection && !wants_edges {
        o.extend(cycle_state(main));
        return Ok(ok(o));
    }
    // Everything is checked BEFORE the first gesture: no partial change on a wrong parameter.
    let edges = if wants_edges {
        Some(edges_asked(params, from_selection)?)
    } else {
        None
    };
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "cycle changes the cycle area: call again with confirmed: true",
        ));
    }
    o.insert("before".into(), cycle_state(main).into());
    let mut changed = false;
    if from_selection {
        let item = bar_item(
            app,
            &["Navigate", "Set Rounded Locators by Selection and Enable Cycle"],
        )
        .filter(|i| i.flag("AXEnabled") != Some(false))
        .ok_or_else(|| fail("menu_item_not_found", "'Navigate > Set Rounded Locators by Selection and Enable Cycle' is not available (nothing selected?)"))?;
        item.press();
        changed = true;
        pause(500);
    }
    let moved = edges.map_or(Ok(()), |edges| drag_edges(app, main, edges, &mut changed));
    if let Err(refusal) = moved {
        if !changed {
            return Err(refusal);
        }
        // After a first change a failure is no longer a mere refusal: the state before and after is given.
        let (code, hint) = refusal_info(&refusal);
        return Ok(unverified(with(
            o,
            json!({
                "error": code, "after": cycle_state(main),
                "hint": format!("{hint}. The cycle was ALREADY changed by this call: compare before / after."),
            }),
        )));
    }
    if let Some(on) = on {
        if let Some(b) = cycle_box(main).filter(|b| (b.flag("AXValue") == Some(true)) != on) {
            b.press();
            pause(400);
        }
    }
    let after = cycle_state(main);
    let is_on = after.get("cycle_on").and_then(Value::as_bool);
    let at = |key: &str| after.get(key).and_then(Value::as_f64).unwrap_or(-99.0);
    let good = on.is_none_or(|on| is_on == Some(on))
        && (!from_selection || on == Some(false) || is_on == Some(true))
        && edges.is_none_or(|(s, e)| {
            (at("start_bar") - s).abs() <= 0.13 && (at("end_bar") - e).abs() <= 0.13
        });
    o.insert("after".into(), after.into());
    if good {
        return Ok(ok(o));
    }
    o.insert(
        "hint".into(),
        "the cycle did not read back as requested (snap, or the ruler scale could not be measured)"
            .into(),
    );
    Ok(unverified(o))
}

fn refuse_strangers(params: &Object) -> Outcome<()> {
    let mut strangers: Vec<&str> = params
        .keys()
        .map(String::as_str)
        .filter(|k| !["on", "selection", "start", "end", "confirmed"].contains(k))
        .collect();
    strangers.sort_unstable();
    if strangers.is_empty() {
        return Ok(());
    }
    Err(fail(
        "invalid_params",
        format!(
            "cycle does not take {}: use on, selection, or start and end (bars). Nothing done",
            strangers.join(", ")
        ),
    ))
}

fn edges_asked(params: &Object, from_selection: bool) -> Outcome<(f64, f64)> {
    let edges = params::double(params, &["start"])
        .zip(params::double(params, &["end"]))
        .filter(|(s, e)| *s >= 1.0 && e > s && *e <= 10000.0)
        .ok_or_else(|| {
            fail(
                "invalid_params",
                "give both start and end (bars, 1 <= start < end <= 10000)",
            )
        })?;
    if from_selection {
        return Err(fail(
            "invalid_params",
            "give either selection: true or start / end, not both",
        ));
    }
    Ok(edges)
}

/// `changed` becomes true at the first gesture that acted.
fn drag_edges(
    app: &Element,
    main: &Element,
    (start, end): (f64, f64),
    changed: &mut bool,
) -> Outcome<()> {
    // The cycle must be shown to be pulled by its edges.
    if let Some(b) = cycle_box(main).filter(|b| b.flag("AXValue") != Some(true)) {
        b.press();
        *changed = true;
        pause(400);
    }
    let scale = timeline_scale(main).ok_or_else(|| fail("no_timeline_scale", "no visible region with whole-bar boundaries to measure the timeline: select a region and use selection: true instead"))?;
    let cycle = cycle_region(main).ok_or_else(|| {
        fail(
            "cycle_not_found",
            "the cycle area is not visible in the ruler",
        )
    })?;
    // The edge that moves away goes first, so that it never crosses the other.
    let right_first = bar_x(scale, start) >= right(&cycle.frame()) - 1.0;
    let order = if right_first {
        ["end", "start"]
    } else {
        ["start", "end"]
    };
    for edge in order {
        if presence::user_is_busy() {
            return Err(fail(
                "user_busy",
                "the user is typing or clicking: no mouse gesture is made now",
            ));
        }
        let (Some(scale), Some(cycle)) = (timeline_scale(main), cycle_region(main)) else {
            return Err(fail(
                "cycle_not_found",
                "the cycle area or the timeline scale is no longer readable",
            ));
        };
        let f = cycle.frame();
        let y = f.y + f.height / 2.0;
        let (from, wanted) = if edge == "end" {
            (right(&f) - 2.0, bar_x(scale, end))
        } else {
            (f.x + 2.0, bar_x(scale, start))
        };
        if (wanted - from).abs() < 3.0 {
            continue;
        }
        let gesture = MouseGesture::Drag(Point { x: wanted, y });
        let refusal = verified_mouse(app, &cycle, f, Point { x: from, y }, gesture, false);
        if let Some(refusal) = refusal {
            if !*changed {
                return Err(refusal);
            }
            let (code, hint) = refusal_info(&refusal);
            return Err(fail(
                &code,
                format!("the {edge} edge of the cycle was not dragged: {hint}"),
            ));
        }
        *changed = true;
        pause(300);
    }
    Ok(())
}
