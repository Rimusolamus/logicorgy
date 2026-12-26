use crate::logic::app;
use crate::macos::ax::Element;
use crate::macos::system::{pause, wait_for};
use crate::shared::reply::{number, object, Object};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub const CONTROL_ROLES: [&str; 3] = ["AXButton", "AXCheckBox", "AXSlider"];

/// Logic 13 sometimes glues the shortcut to the description after three spaces ("Stop   0").
fn control_name(description: &str) -> &str {
    description.split("   ").next().unwrap_or(description)
}

/// Elements of the control bar itself, else of the whole window: on Logic 13 a full walk costs over a second.
fn in_control_bar(main: &Element, wanted: impl Fn(&str, &str) -> bool) -> Vec<Element> {
    fn walk(
        e: &Element,
        depth: usize,
        wanted: &dyn Fn(&str, &str) -> bool,
        hits: &mut Vec<Element>,
    ) {
        let [role, description] = e.texts(["AXRole", "AXDescription"]);
        if wanted(&role, &description) {
            hits.push(e.clone());
        }
        if depth > 0 {
            for c in e.children() {
                walk(&c, depth - 1, wanted, hits);
            }
        }
    }
    let mut hits = Vec::new();
    for zone in app::areas(main, "Control Bar") {
        walk(&zone, 6, &wanted, &mut hits);
    }
    if hits.is_empty() {
        walk(main, 7, &wanted, &mut hits);
    }
    hits
}

/// A control by its description; the highest on screen, because "Solo" is also in the tracks.
pub fn bar_control(main: &Element, desc: &str, roles: &[&str]) -> Option<Element> {
    in_control_bar(main, |role, description| {
        roles.contains(&role) && control_name(description) == desc
    })
    .into_iter()
    .map(|e| (e.position().1, e))
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .map(|(_, e)| e)
}

pub fn is_playing(main: &Element) -> Option<bool> {
    bar_control(main, "Play", &CONTROL_ROLES)?.flag("AXValue")
}

/// A slider of the PLAYHEAD POSITION ("bar", "beat", "division", "tick"). A customised control bar also shows the cycle
/// locators with sliders of the same names, and the left locator is HIGHER on screen: the position is always the leftmost group.
fn position_slider(main: &Element, desc: &str) -> Option<Element> {
    // The four are looked for together: one that is not shown would send the search through the whole window, which takes
    // longer with every marker and region.
    let sliders = in_control_bar(main, |role, description| {
        role == "AXSlider" && ["bar", "beat", "division", "tick"].contains(&description)
    });
    let hits: Vec<((f64, f64), Element)> = sliders
        .into_iter()
        .filter(|e| e.description() == desc)
        .map(|e| (e.position(), e))
        .collect();
    let top = hits.iter().map(|h| h.0 .1).min_by(f64::total_cmp)?;
    hits.into_iter()
        .filter(|h| h.0 .1 <= top + 45.0)
        .min_by(|a, b| a.0 .0.total_cmp(&b.0 .0))
        .map(|(_, e)| e)
}

pub fn position_text(main: &Element) -> String {
    let read = |desc| position_slider(main, desc).map_or("?".into(), |s| s.value());
    format!("{}.{}", read("bar"), read("beat"))
}

/// A slider that has not moved for so long after a step is at the end of its range.
const STUCK: Duration = Duration::from_millis(1000);

/// AXIncrement and AXDecrement jump by 10; writing AXValue moves ONE step towards the written value.
fn step_slider(slider: &Element, target: i64, max_steps: usize) -> Option<i64> {
    // A busy Logic answers late, or not at all once: one empty reading is not the end.
    let value = || {
        let read = || slider.value().parse::<i64>().ok();
        read().or_else(|| wait_for(10, 100, read))
    };
    for _ in 0..max_steps {
        let v = value()?;
        if v == target {
            return Some(v);
        }
        if target.abs_diff(v) >= 10 {
            slider.perform(if target > v {
                "AXIncrement"
            } else {
                "AXDecrement"
            });
        } else {
            slider.set_number(target as f64);
        }
        let start = Instant::now();
        while value()? == v {
            if start.elapsed() > STUCK {
                return Some(v);
            }
            pause(10);
        }
    }
    value()
}

pub fn goto_bar(main: &Element, bar: i64, beat: i64) -> (bool, String) {
    let (Some(bar_slider), Some(beat_slider)) =
        (position_slider(main, "bar"), position_slider(main, "beat"))
    else {
        return (false, "?".into());
    };
    // Without divisions and ticks in the display, a playhead between two beats would keep its offset unseen: it starts again
    // from the beginning, which is exact.
    if position_slider(main, "division").is_none() && is_playing(main) == Some(false) {
        let start = in_control_bar(main, |role, description| {
            role == "AXButton" && description.starts_with("Go to Beginning")
        });
        if let Some(button) = start.first() {
            button.press();
            wait_for(10, 30, || (position_text(main) == "1.1").then_some(()));
        }
    }
    let current: i64 = bar_slider.value().parse().unwrap_or(1);
    let steps = (current.abs_diff(bar) / 10) as usize + 30;
    let b = step_slider(&bar_slider, bar, steps);
    let t = step_slider(&beat_slider, beat, 12);
    // A stopped playback leaves the playhead between two beats, and what is laid "at the playhead" then falls off the grid.
    let mut exact = true;
    for (name, steps) in [("division", 12), ("tick", 60)] {
        let Some(slider) = position_slider(main, name).filter(|s| s.value().parse::<i64>().is_ok())
        else {
            continue;
        };
        if step_slider(&slider, 1, steps) != Some(1) {
            exact = false;
        }
    }
    (
        b == Some(bar) && t == Some(beat) && exact,
        position_text(main),
    )
}

/// Why `goto_bar` failed, from the position it returned.
pub fn not_reached(bar: i64, position: &str) -> String {
    let stopped = position
        .split('.')
        .next()
        .and_then(|b| b.parse::<i64>().ok());
    match stopped {
        Some(at) if at < bar => format!(
            "the playhead stopped at bar {at}, before bar {bar}: the project probably ends there"
        ),
        Some(_) => format!("the position display reads {position}, not the position asked for"),
        None => "the position display could not be read".into(),
    }
}

pub fn control_bar_group(main: &Element) -> Option<Element> {
    main.children()
        .into_iter()
        .find(|e| e.is("AXGroup", "Control Bar"))
}

pub fn is_recording(main: &Element) -> Option<bool> {
    bar_control(main, "Record", &["AXCheckBox"])?.flag("AXValue")
}

pub struct Playhead<'a> {
    main: &'a Element,
    saved: Vec<i64>,
}

impl<'a> Playhead<'a> {
    pub fn read(main: &'a Element) -> Playhead<'a> {
        let saved = playhead_parts(main);
        Playhead { main, saved }
    }

    pub fn is_known(&self) -> bool {
        self.saved.len() == 2
    }

    pub fn restore(&self) {
        if let [bar, beat] = self.saved[..] {
            goto_bar(self.main, bar, beat);
        }
    }
}

pub fn playhead_parts(main: &Element) -> Vec<i64> {
    position_text(main)
        .split('.')
        .filter_map(|p| p.parse().ok())
        .collect()
}

pub fn panel_box(main: &Element, name: &str) -> Option<Element> {
    bar_control(main, name, &["AXCheckBox"])
}

pub fn current_bar(main: &Element) -> Option<i64> {
    position_slider(main, "bar")?.value().parse().ok()
}

pub fn tempo_shown(main: &Element) -> Option<f64> {
    let tempo = bar_control(main, "Tempo", &CONTROL_ROLES)?;
    tempo.value().parse().ok()
}

pub fn transport_state(main: &Element) -> Object {
    let mut o = object(
        json!({"playing": is_playing(main), "recording": is_recording(main), "position": position_text(main)}),
    );
    if let Some(tempo) = bar_control(main, "Tempo", &CONTROL_ROLES) {
        let shown = tempo.value().parse().map_or(Value::Null, number);
        o.insert("tempo".into(), shown);
    }
    if let Some(cycle) = bar_control(main, "Cycle", &["AXCheckBox"]) {
        o.insert(
            "cycle_on".into(),
            (cycle.flag("AXValue") == Some(true)).into(),
        );
    }
    for name in [
        "Metronome Click",
        "Count In",
        "Replace",
        "Autopunch",
        "Solo",
    ] {
        let on = bar_control(main, name, &["AXCheckBox"]).and_then(|b| b.flag("AXValue"));
        if let Some(on) = on {
            o.insert(name.to_lowercase().replace(' ', "_"), on.into());
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glued_shortcut_is_removed_from_the_name() {
        assert_eq!(control_name("Stop   0"), "Stop");
        assert_eq!(control_name("Play"), "Play");
        assert_eq!(control_name("Metronome Click"), "Metronome Click");
    }

    #[test]
    fn a_failed_move_says_where_the_playhead_stopped() {
        assert!(not_reached(130, "129.1").starts_with("the playhead stopped at bar 129"));
        assert!(not_reached(9, "9.3").starts_with("the position display reads 9.3"));
        assert!(not_reached(9, "?.?").ends_with("could not be read"));
    }
}
