//! Sends, output, input and side chain of a mixer strip.
//!
//! Measured in Logic: an empty send slot is a button, a used one a group (bypass, list) with a "send knob" at the same
//! height. The bus is in no attribute: it is the first checked item of the slot's menu. The INPUT menu is not exposed to
//! Accessibility at all, but its layout is fixed ([current bus], No Input, Bus ▸): it is driven by keys sent to Logic's
//! process alone, and only while one of its menu windows is open.

use crate::commands::call::{reach_logic, Blocked};
use crate::logic::app;
use crate::logic::menus::menu_item;
use crate::logic::strip_menus::{
    bus_item, db_value, first_mode, logic_menu_window_count, logic_menu_window_open, output_label,
    pick_in_menu, range_title, read_menu, title_is_bus, turn_knob, KEY_DOWN, KEY_ESCAPE,
    KEY_RETURN, KEY_RIGHT, PAN_MODES, SEND_MODES,
};
use crate::logic::strips::{
    fast_mixer_strips, fresh_strip, input_button, output_button, same_or_abbreviated, send_slots,
};
use crate::macos::ax::Element;
use crate::macos::system::{pause, wait_for};
use crate::macos::{input, presence};
use crate::shared::reply::{fail, number, object, ok, unverified, Object, Outcome};
use crate::shared::{params, reply, text};
use serde_json::{json, Value};

fn invalid(hint: impl Into<String>) -> reply::Reply {
    fail("invalid_params", hint)
}

/// "3", "Bus 3", "bus3".
fn bus_number(text: &str) -> Option<i64> {
    text.to_lowercase().replace("bus", "").trim().parse().ok()
}

pub fn is_bus_name(path: &[String]) -> bool {
    matches!(path, [one] if one.to_lowercase().starts_with("bus "))
}

#[derive(Default, Debug)]
struct Request {
    slot: usize,
    bus: Option<i64>,
    remove: bool,
    mode: String,
    db: f64,
    path: Vec<String>,
}

fn read_request(command: &str, track: i64, params: &Object) -> Outcome<Request> {
    let mut r = Request::default();
    let slot = || {
        params::int(params, &["slot", "send"])
            .and_then(|s| usize::try_from(s).ok())
            .ok_or_else(|| invalid(format!("{command} requires `slot` (send slot, 0 = top)")))
    };
    let confirm = |hint: &str| {
        if params::confirmed(params) {
            Ok(())
        } else {
            Err(fail("confirmation_required", hint))
        }
    };
    match command {
        "send" => {
            r.slot = slot()?;
            r.mode = params::text(params, &["mode"]);
            if !r.mode.is_empty() && !SEND_MODES.contains(&r.mode.as_str()) {
                return Err(invalid(format!(
                    "mode must be one of: {}",
                    SEND_MODES.join(", ")
                )));
            }
            let raw = params::text(params, &["bus", "destination"])
                .trim()
                .to_lowercase();
            if ["none", "no send", "off"].contains(&raw.as_str()) {
                r.remove = true;
            } else if !raw.is_empty() {
                r.bus = Some(
                    bus_number(&raw)
                        .ok_or_else(|| invalid("bus must be a number (3), 'Bus 3', or 'none'"))?,
                );
            }
            if r.bus.is_some_and(|n| !(1..=256).contains(&n)) {
                return Err(invalid("bus number out of range"));
            }
            if r.bus.is_none() && !r.remove && r.mode.is_empty() {
                return Err(invalid(
                    "send needs `bus` (number, 'Bus N' or 'none') and/or `mode`",
                ));
            }
            confirm(&format!("send changes the routing of strip {track} (choosing a bus may create an Aux strip): call again with confirmed: true"))?;
        }
        "send_level" => {
            r.slot = slot()?;
            let raw = params::text(params, &["db", "level"]).to_lowercase();
            r.db = if ["-inf", "-∞", "off", "inf"].contains(&raw.as_str()) {
                f64::NEG_INFINITY
            } else {
                params::double(params, &["db", "level"])
                    .filter(|d| (-96.0..=6.0).contains(d))
                    .ok_or_else(|| {
                        invalid("send_level needs `db` between -96 and +6 (or '-inf')")
                    })?
            };
        }
        "output" => {
            r.path = text::segments(&params::text(params, &["path", "destination"]));
            if is_bus_name(&r.path) {
                r.path.insert(0, "Bus".into());
            }
            let Some(first) = r.path.first() else {
                return Ok(r);
            };
            if first != "Output" && first != "Bus" && !(first == "No Output" && r.path.len() == 1) {
                return Err(invalid("output path must start with 'Output' or 'Bus' (e.g. 'Bus > Bus 5', 'Output > Stereo Output'), or be 'No Output'"));
            }
            if first != "No Output" && r.path.len() < 2 {
                return Err(invalid(format!(
                    "output path needs a destination after '{first}' (e.g. '{first} > …')"
                )));
            }
            confirm(&format!(
                "output changes where strip {track} is routed: call again with confirmed: true"
            ))?;
        }
        "input" => {
            r.path = text::segments(&params::text(params, &["path", "source"]));
            if is_bus_name(&r.path) {
                r.path.insert(0, "Bus".into());
            }
            match r.path.as_slice() {
                [] => return Ok(r),
                [one] if one.eq_ignore_ascii_case("No Input") => {}
                [bus, name] if bus == "Bus" => {
                    r.bus = bus_number(name).filter(|n| (1..=256).contains(n));
                }
                _ => {}
            }
            if r.bus.is_none() && !(r.path.len() == 1 && r.path[0].eq_ignore_ascii_case("No Input"))
            {
                return Err(invalid("input path must be 'No Input' or 'Bus N' / 'Bus > Bus N' (hardware inputs are not supported)"));
            }
            confirm(&format!(
                "input changes the input of strip {track}: call again with confirmed: true"
            ))?;
        }
        _ => {}
    }
    Ok(r)
}

pub fn routing_command(command: &str, params: &Object) -> Outcome {
    let strip_name = params::text(params, &["name", "strip_name"]);
    let mut track = params::int(params, &["track", "strip", "index"]);
    if track.is_none() && !strip_name.is_empty() {
        let names: Vec<String> = fast_mixer_strips()
            .iter()
            .map(Element::description)
            .collect();
        let wanted = strip_name.to_lowercase();
        let hits: Vec<usize> = (0..names.len())
            .filter(|i| names[*i].to_lowercase() == wanted)
            .collect();
        let [one] = hits.as_slice() else {
            let visible: Vec<String> = names
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{i}={n}"))
                .collect();
            return Err(fail(
                if hits.is_empty() {
                    "strip_not_found"
                } else {
                    "strip_name_ambiguous"
                },
                format!(
                    "strip '{strip_name}' matches {} strips; visible strips: {}",
                    hits.len(),
                    visible.join(", ")
                ),
            ));
        };
        track = Some(*one as i64);
    }
    let track = track.filter(|t| *t >= 0).ok_or_else(|| {
        invalid(format!(
            "{command} requires `track` (mixer strip index, Int >= 0) or `name` (strip name)"
        ))
    })?;
    let request = read_request(command, track, params)?;
    let app = &reach_logic(command, Blocked::ByAlert, 1.5)?;
    let strip = &fresh_strip(track).ok_or_else(|| fail("mixer_not_visible", format!("strip {track} not found: the Mixer must be visible (panel {{name: 'Mixer', on: true}})")))?;
    let out = object(
        json!({"tool": "logic", "command": command, "track": track, "strip_name": strip.description()}),
    );
    match command {
        "sends" => sends(app, strip, out),
        "send" => send(app, strip, track, &request, out),
        "send_level" => send_level(strip, track, &request, out),
        "output" => output(app, strip, track, &request.path, out),
        "input" => set_input(app, strip, track, &request, out),
        _ => Err(fail("unknown_command", command)),
    }
}

fn level(knob: &Option<Element>) -> Option<String> {
    knob.as_ref().map(|k| k.text("AXValueDescription"))
}

fn sends(app: &Element, strip: &Element, mut out: Object) -> Outcome {
    let mut rows = Vec::new();
    for (i, s) in send_slots(strip).iter().enumerate() {
        let mut row = object(json!({"slot": i, "occupied": s.occupied}));
        if s.occupied {
            row.insert("level_db".into(), level(&s.knob).into());
            row.insert(
                "bypass_checkbox".into(),
                s.bypass.as_ref().map(Element::value).into(),
            );
            match read_menu(&s.menu_button, app) {
                Some(info) => {
                    row.insert("mode".into(), first_mode(&info.checked, &SEND_MODES).into());
                    row.insert("destination".into(), info.current.into());
                }
                None => drop(row.insert(
                    "destination".into(),
                    "unreadable (menu did not open)".into(),
                )),
            }
        }
        rows.push(Value::Object(row));
    }
    out.insert("sends".into(), rows.into());
    out.insert(
        "note".into(),
        "slot 0 = top send slot; Logic adds a new empty slot below the last occupied one".into(),
    );
    Ok(ok(out))
}

fn send(app: &Element, strip: &Element, track: i64, r: &Request, mut out: Object) -> Outcome {
    let slots = send_slots(strip);
    let s = slots.get(r.slot).ok_or_else(|| {
        fail(
            "slot_out_of_range",
            format!(
                "strip {track} shows {} send slots (0…{})",
                slots.len(),
                slots.len() as i64 - 1
            ),
        )
    })?;
    let before = if s.occupied {
        read_menu(&s.menu_button, app)
            .and_then(|i| i.current)
            .unwrap_or_else(|| "?".into())
    } else {
        "none".into()
    };
    out.insert("before".into(), before.into());
    if r.remove {
        if !s.occupied {
            out.insert("note".into(), "slot was already empty".into());
            return Ok(ok(out));
        }
        let picked = pick_in_menu(&s.menu_button, app, &[], |m| menu_item(m, "No Send"))
            .ok_or_else(|| fail("menu_failed", "could not choose 'No Send'"))?;
        out.insert("chosen".into(), picked.into());
    } else if let Some(n) = r.bus {
        let mut path = vec!["Bus".to_string()];
        if n > 32 {
            path.push(range_title(n));
        }
        let picked = pick_in_menu(&s.menu_button, app, &path, |m| bus_item(m, n)).ok_or_else(|| fail("bus_not_found", format!("Bus {n} is not offered in this send menu (a bus used by a summing stack shows the stack name instead)")))?;
        out.insert("chosen".into(), picked.into());
    }
    let fresh_slot = || {
        fresh_strip(track).map(|strip| {
            let mut slots = send_slots(&strip);
            (r.slot < slots.len()).then(|| slots.swap_remove(r.slot))
        })
    };
    if !r.mode.is_empty() {
        pause(400);
        let slot = fresh_slot()
            .flatten()
            .filter(|s| s.occupied)
            .ok_or_else(|| fail("send_not_occupied", "mode needs an occupied send slot"))?;
        pick_in_menu(&slot.menu_button, app, &[], |m| menu_item(m, &r.mode));
    }
    // Read afresh: Logic rebuilds the strip, and sometimes creates an Aux strip.
    pause(500);
    let after = match fresh_slot() {
        Some(Some(slot)) => slot,
        lost => {
            let why = if lost.is_none() {
                "strip_lost"
            } else {
                "slot_lost"
            };
            out.insert("error".into(), why.into());
            return Ok(unverified(out));
        }
    };
    let info = after
        .occupied
        .then(|| read_menu(&after.menu_button, app))
        .flatten();
    let current = info.as_ref().and_then(|i| i.current.clone());
    let checked = info.map(|i| i.checked).unwrap_or_default();
    let level = level(&after.knob);
    let verified = (!r.remove || !after.occupied)
        && r.bus
            .is_none_or(|n| current.as_ref().is_some_and(|c| title_is_bus(c, n)))
        && (r.mode.is_empty() || checked.contains(&r.mode));
    if r.bus.is_some() && verified && level.as_deref() == Some("-∞") {
        out.insert(
            "note".into(),
            "new send level is -∞ dB: set it with send_level".into(),
        );
    }
    let shown = if after.occupied {
        current.unwrap_or_else(|| "?".into())
    } else {
        "none".into()
    };
    out.insert("after".into(), shown.into());
    out.insert(
        "mode_after".into(),
        first_mode(&checked, &SEND_MODES).into(),
    );
    out.insert("level_db".into(), level.into());
    Ok(if verified { ok(out) } else { unverified(out) })
}

fn send_level(strip: &Element, track: i64, r: &Request, mut out: Object) -> Outcome {
    let knob = send_slots(strip)
        .into_iter()
        .nth(r.slot)
        .filter(|s| s.occupied)
        .and_then(|s| s.knob)
        .ok_or_else(|| fail("send_not_occupied", format!("send slot {} of strip {track} has no destination: route it first with send {{bus}}", r.slot)))?;
    let shown = || knob.text("AXValueDescription");
    out.insert("before_db".into(), shown().into());
    let (steps, last_step) = turn_knob(&knob, r.db);
    let after = shown();
    let verified = db_value(&after).is_some_and(|got| {
        if r.db.is_infinite() {
            got.is_infinite()
        } else {
            (got - r.db).abs() <= (last_step / 2.0 + 0.05).max(0.6)
        }
    });
    out.insert(
        "requested_db".into(),
        if r.db.is_infinite() {
            "-∞".into()
        } else {
            number(r.db)
        },
    );
    out.insert("after_db".into(), after.into());
    out.insert("steps".into(), steps.into());
    if verified {
        return Ok(ok(out));
    }
    out.insert(
        "note".into(),
        "closest reachable value kept (the knob moves by steps)".into(),
    );
    Ok(unverified(out))
}

fn output(app: &Element, strip: &Element, track: i64, path: &[String], mut out: Object) -> Outcome {
    let button = output_button(strip).ok_or_else(|| {
        fail(
            "output_slot_missing",
            format!("no Output slot on strip {track}"),
        )
    })?;
    let before = read_menu(&button, app);
    let pan_mode = before
        .as_ref()
        .and_then(|i| first_mode(&i.checked, &PAN_MODES));
    let menu_hidden = before.is_none();
    let current = before
        .and_then(|i| i.current)
        .or_else(|| output_label(&button))
        .unwrap_or_else(|| "unreadable".into());
    out.insert("output".into(), current.into());
    out.insert("pan_mode".into(), pan_mode.into());
    let Some((leaf, folders)) = path.split_last() else {
        return Ok(ok(out));
    };
    if menu_hidden {
        return Err(fail("output_menu_hidden", "Logic opened the Output menu of this strip without showing it to Accessibility (seen on 13.0.1 when the strip is on 'No Output'): it was closed and nothing changed. Choose the output by hand in the Mixer"));
    }
    let mut walk = folders.to_vec();
    let bus = bus_number(leaf).filter(|_| path[0] == "Bus");
    if let Some(n) = bus.filter(|n| *n > 32) {
        walk.push(range_title(n));
    }
    let picked = pick_in_menu(&button, app, &walk, |m| match bus {
        Some(n) => bus_item(m, n),
        None => menu_item(m, leaf),
    })
    .ok_or_else(|| {
        fail(
            "destination_not_found",
            format!("'{}' is not offered in the Output menu", path.join(" > ")),
        )
    })?;
    out.insert("chosen".into(), picked.as_str().into());
    pause(500);
    let after = fresh_strip(track).and_then(|s| output_button(&s));
    let after = after.and_then(|b| {
        if picked == "No Output" {
            return output_label(&b);
        }
        read_menu(&b, app)
            .and_then(|i| i.current)
            .or_else(|| output_label(&b))
    });
    let Some(after) = after else {
        out.insert("error".into(), "readback_failed".into());
        return Ok(unverified(out));
    };
    let verified = same_or_abbreviated(&after, &picked);
    if picked == "No Output" {
        out.insert("note".into(), "on Logic 13.0.1 the menu of a strip on 'No Output' is hidden from Accessibility: another output will have to be chosen by hand".into());
    }
    out.insert("output_after".into(), after.into());
    Ok(if verified { ok(out) } else { unverified(out) })
}

/// The button's label is the current input; plain "Input" means none.
fn input_label(button: &Element) -> String {
    let label = button.description();
    if label.to_lowercase() == "input" {
        "No Input".into()
    } else {
        label
    }
}

fn set_input(app: &Element, strip: &Element, track: i64, r: &Request, mut out: Object) -> Outcome {
    let button = input_button(strip).ok_or_else(|| fail("input_slot_missing", format!("no Input slot on strip {track} (an instrument track has an instrument slot instead)")))?;
    let before = input_label(&button);
    out.insert("input".into(), before.as_str().into());
    if r.path.is_empty() {
        return Ok(ok(out));
    }
    let wanted = r
        .bus
        .map_or_else(|| "No Input".to_string(), |n| format!("Bus {n}"));
    if before == wanted {
        out.insert("note".into(), "already set".into());
        return Ok(ok(out));
    }
    // The number of arrow keys depends on the menu's layout, known only from "No Input" or a bus.
    let from_bus = before
        .strip_prefix("Bus ")
        .is_some_and(|n| n.parse::<i64>().is_ok());
    if before != "No Input" && !from_bus {
        return Err(fail("unsupported_current_input", format!("the current input is '{before}' (a hardware input): its menu is laid out differently, so no key is sent. Set it in Logic")));
    }
    let pid = app
        .pid()
        .ok_or_else(|| fail("pid_unavailable", "Logic pid unreadable"))?;
    if presence::user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: Logic was not brought to the front, nothing sent",
        ));
    }
    // A NEW menu must appear: one already there proves nothing.
    let menus_before = logic_menu_window_count(pid);
    app::focus(app);
    button.press();
    let opened = wait_for(20, 100, || {
        Some(logic_menu_window_count(pid)).filter(|n| *n > menus_before)
    });
    let menus_open = opened.ok_or_else(|| {
        fail(
            "menu_not_opened",
            "the Input menu did not open: no key was sent",
        )
    })?;
    // Root: [the current input if it is a bus], No Input, Bus ▸.
    let downs = 1 + usize::from(from_bus) + usize::from(r.bus.is_some());
    for _ in 0..downs {
        input::post_key(pid, KEY_DOWN, None);
        pause(150);
    }
    if let Some(n) = r.bus {
        input::post_key(pid, KEY_RIGHT, None);
        pause(400);
        if logic_menu_window_count(pid) <= menus_open {
            input::post_key(pid, KEY_ESCAPE, None);
            return Err(fail(
                "submenu_not_opened",
                "the Bus submenu did not open (the menu was closed)",
            ));
        }
        if n > 32 {
            let level = logic_menu_window_count(pid);
            input::post_text(pid, &range_title(n));
            pause(250);
            input::post_key(pid, KEY_RIGHT, None);
            pause(400);
            if logic_menu_window_count(pid) <= level {
                input::post_key(pid, KEY_ESCAPE, None);
                input::post_key(pid, KEY_ESCAPE, None);
                return Err(fail(
                    "submenu_not_opened",
                    "the range submenu did not open (the menus were closed)",
                ));
            }
        }
        input::post_text(pid, &wanted);
        pause(250);
    }
    input::post_key(pid, KEY_RETURN, None);
    pause(900);
    if logic_menu_window_open(pid) {
        input::post_key(pid, KEY_ESCAPE, None);
        pause(300);
    }
    let after = fresh_strip(track)
        .and_then(|s| input_button(&s))
        .map_or_else(|| "?".into(), |b| input_label(&b));
    let verified = after == wanted;
    out.insert("input_after".into(), after.into());
    out.insert(
        "method".into(),
        "keyboard posted to the Logic process only, while its menu window was open".into(),
    );
    Ok(if verified { ok(out) } else { unverified(out) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(command: &str, params: Value) -> Outcome<Request> {
        read_request(command, 0, &object(params))
    }

    #[test]
    fn requests_are_checked_before_any_gesture() {
        let r = request(
            "send",
            json!({"slot": 0, "bus": "Bus 3", "confirmed": true}),
        )
        .unwrap();
        assert_eq!(r.bus, Some(3));
        assert!(
            request("send", json!({"slot": 0, "bus": "none", "confirmed": true}))
                .unwrap()
                .remove
        );
        let error = |command, params| request(command, params).unwrap_err().body["error"].clone();
        assert_eq!(
            error("send", json!({"slot": 0, "bus": 3})),
            "confirmation_required"
        );
        assert_eq!(
            error("send", json!({"slot": 0, "bus": 300, "confirmed": true})),
            "invalid_params"
        );
        assert_eq!(
            error("send", json!({"slot": 0, "confirmed": true})),
            "invalid_params"
        );
        assert_eq!(
            error("send_level", json!({"slot": 0, "db": 7})),
            "invalid_params"
        );
        assert_eq!(
            error(
                "output",
                json!({"path": "Stereo Output", "confirmed": true})
            ),
            "invalid_params"
        );
        assert_eq!(
            error("input", json!({"path": "Input 1", "confirmed": true})),
            "invalid_params"
        );
        assert_eq!(
            error("input", json!({"path": "No Input"})),
            "confirmation_required"
        );
        let r = request("output", json!({"path": "bus 40", "confirmed": true})).unwrap();
        assert_eq!(r.path, ["Bus", "bus 40"]);
        let r = request("input", json!({"path": "Bus > Bus 5", "confirmed": true})).unwrap();
        assert_eq!(r.bus, Some(5));
        assert!(request("input", json!({})).unwrap().path.is_empty());
    }
}
