use crate::logic::control_bar::{
    bar_control, is_playing, is_recording, position_text, CONTROL_ROLES,
};
use crate::logic::regions::{region_rows, RegionSnapshot};
use crate::logic::{dialogs, regions, tracks};
use crate::macos::ax::Element;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, with, Object, Outcome};
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    /// The regions seen just before this server's last `record start`, to tell at the stop what was recorded.
    static REGIONS_BEFORE_RECORDING: RefCell<Option<RegionSnapshot>> = const { RefCell::new(None) };
}

fn dialog_refusal(alert: &Element, o: &Object, more: Value) -> Outcome {
    let mut body = o.clone();
    body.extend(dialogs::describe_dialog(alert));
    body.insert("error".into(), "logic_dialog_open".into());
    Ok(unverified(with(body, more)))
}

pub fn record_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let action = params::text(params, &["action"]).to_lowercase();
    if !["start", "stop", ""].contains(&action.as_str()) {
        return Err(fail(
            "invalid_params",
            "record takes action: 'start' | 'stop' (nothing = read the state)",
        ));
    }
    let recording = is_recording(main).ok_or_else(|| {
        fail(
            "control_not_found",
            "the Record control was not found in the control bar",
        )
    })?;
    let shown = if action.is_empty() { "read" } else { &action };
    let o = object(json!({"tool": "logic", "command": "record", "action": shown}));
    match action.as_str() {
        "" => Ok(ok(with(o, recording_state(main, recording)))),
        "start" => start(app, main, params, recording, o),
        _ => stop(main, recording, o),
    }
}

fn recording_state(main: &Element, recording: bool) -> Value {
    let headers = tracks::track_headers(main);
    let names = |wanted: &dyn Fn(&Element) -> bool| -> Vec<&str> {
        headers
            .iter()
            .filter(|h| wanted(&h.element))
            .map(|h| h.name.as_str())
            .collect()
    };
    let armed = names(&|header| {
        header
            .children()
            .iter()
            .any(|e| e.description() == "Record Enable" && e.flag("AXValue") == Some(true))
    });
    let selected = names(&|header| header.flag("AXSelected") == Some(true));
    json!({
        "recording": recording, "playing": is_playing(main), "position": position_text(main),
        "armed_tracks": armed, "selected_tracks": selected,
        "note": "Logic records on the armed tracks, or on the selected track when none is armed",
    })
}

fn start(
    app: &Element,
    main: &Element,
    params: &Object,
    recording: bool,
    mut o: Object,
) -> Outcome {
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", "record start writes new regions in the project and plays the song out loud: call again with confirmed: true"));
    }
    if recording {
        return Ok(ok(with(
            o,
            json!({"recording": true, "note": "already recording"}),
        )));
    }
    if let Some(alert) = dialogs::alert(app) {
        return dialog_refusal(
            &alert,
            &o,
            json!({"hint": "a Logic alert is open: answer it first with dialog"}),
        );
    }
    let button = bar_control(main, "Record", &["AXCheckBox"])
        .ok_or_else(|| fail("control_not_found", "Record control not found"))?;
    let cycle_on = bar_control(main, "Cycle", &["AXCheckBox"])
        .is_some_and(|c| c.flag("AXValue") == Some(true));
    o = with(
        o,
        json!({"cycle_on": cycle_on, "position_before": position_text(main)}),
    );
    if cycle_on {
        o.insert("warning".into(), "Cycle is on: Logic records from the start of the cycle, not from the playhead (turn it off with cycle {on: false, confirmed: true} to record from the playhead)".into());
    }
    let before = regions::region_snapshot();
    REGIONS_BEFORE_RECORDING.with(|r| *r.borrow_mut() = Some(before));
    button.press();
    for _ in 0..25 {
        pause(100);
        if is_recording(main) == Some(true) {
            return Ok(ok(with(
                o,
                json!({
                    "recording": true, "position": position_text(main),
                    "note": "recording: stop with record {action: 'stop'}. A count-in may run first (see control_bar {name: 'Count In'})",
                }),
            )));
        }
        if let Some(alert) = dialogs::alert(app) {
            return dialog_refusal(
                &alert,
                &o,
                json!({
                    "recording": is_recording(main),
                    "hint": "Logic asks something before recording: read it and answer with dialog (never answered automatically)",
                }),
            );
        }
    }
    Ok(unverified(with(
        o,
        json!({
            "recording": is_recording(main),
            "hint": "the Record control did not read back as on within 2.5 s",
        }),
    )))
}

fn stop(main: &Element, recording: bool, mut o: Object) -> Outcome {
    if !recording && is_playing(main) != Some(true) {
        return Ok(ok(with(
            o,
            json!({"recording": false, "note": "nothing was recording or playing"}),
        )));
    }
    bar_control(main, "Stop", &CONTROL_ROLES)
        .ok_or_else(|| fail("control_not_found", "Stop control not found"))?
        .press();
    wait_for(25, 100, || {
        (is_recording(main) == Some(false) && is_playing(main) != Some(true)).then_some(())
    });
    // Logic lays the region when it stops.
    pause(500);
    o = with(
        o,
        json!({"recording": is_recording(main), "position": position_text(main)}),
    );
    if let Some(before) = REGIONS_BEFORE_RECORDING.with(RefCell::take) {
        let added = regions::new_regions(&before, &regions::region_snapshot());
        o.insert("new_regions".into(), region_rows(&added).into());
    }
    Ok(if is_recording(main) == Some(false) {
        ok(o)
    } else {
        unverified(with(
            o,
            json!({"hint": "the Record control still reads on"}),
        ))
    })
}
