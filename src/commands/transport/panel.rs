use crate::logic::control_bar::bar_control;
use crate::macos::ax::Element;
use crate::macos::system::wait_for;
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, with, Object, Outcome};
use serde_json::json;
use std::collections::BTreeMap;

const PANEL_NAMES: [&str; 11] = [
    "Mixer",
    "Library",
    "Inspector",
    "Editors",
    "Loop Browser",
    "Browsers",
    "Smart Controls",
    "List Editors",
    "Note Pads",
    "Toolbar",
    "Quick Help",
];

pub fn panel_command(main: &Element, params: &Object) -> Outcome {
    let name = params::text(params, &["name", "panel"]).to_lowercase();
    let canonical = PANEL_NAMES
        .into_iter()
        .find(|p| p.to_lowercase() == name)
        .ok_or_else(|| {
            fail(
                "invalid_params",
                format!("panel name must be one of: {}", PANEL_NAMES.join(", ")),
            )
        })?;
    let panel_box = bar_control(main, canonical, &["AXCheckBox"]).ok_or_else(|| {
        fail(
            "control_not_found",
            format!("the '{canonical}' button was not found in the control bar"),
        )
    })?;
    let shown = || panel_box.flag("AXValue");
    let want = params::boolean(params, &["on", "show"]).or_else(|| {
        (params::boolean(params, &["toggle"]) == Some(true)).then(|| !shown().unwrap_or(false))
    });
    let base = object(json!({"tool": "logic", "command": "panel", "panel": canonical}));
    let Some(want) = want else {
        return Ok(ok(with(
            base,
            json!({
                "shown": shown(),
                "note": "read only: give on: true | false to show or hide it, or toggle: true to flip it",
            }),
        )));
    };
    // Some panels share a place (Mixer and Editors, Library and Inspector): showing one hides another. It is said, so that
    // it can be put back.
    let states = || -> BTreeMap<&str, bool> {
        PANEL_NAMES
            .into_iter()
            .filter(|p| *p != canonical)
            .filter_map(|p| Some((p, bar_control(main, p, &["AXCheckBox"])?.flag("AXValue")?)))
            .collect()
    };
    let before = states();
    if shown() != Some(want) {
        panel_box.press();
        wait_for(15, 100, || (shown() == Some(want)).then_some(()));
    }
    let mut o = with(base, json!({"shown": shown()}));
    let after = states();
    let turned = |was: bool| -> Vec<&str> {
        before
            .iter()
            .filter(|(name, on)| **on == was && after.get(*name) == Some(&!was))
            .map(|(name, _)| *name)
            .collect()
    };
    let (hidden, also_shown) = (turned(true), turned(false));
    if !hidden.is_empty() {
        o.insert(
            "note".into(),
            format!(
                "Logic hid {} to make room: show it again with panel {{name, on: true}} when done",
                hidden.join(", ")
            )
            .into(),
        );
        o.insert("also_hidden".into(), hidden.into());
    }
    if !also_shown.is_empty() {
        o.insert("also_shown".into(), also_shown.into());
    }
    Ok(if shown() == Some(want) {
        ok(o)
    } else {
        unverified(with(
            o,
            json!({"hint": "the panel button did not read back the requested state"}),
        ))
    })
}
