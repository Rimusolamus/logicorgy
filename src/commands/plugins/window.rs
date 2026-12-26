use crate::commands::call::{reach_logic, Blocked};
use crate::commands::plugins::parameters::{list, options, set};
use crate::commands::plugins::preset::{preset, preset_by_menu, preset_menu, preset_step_button};
use crate::commands::plugins::{preset_save, sidechain};
use crate::logic::plugin_table::{self, row_key, rows, Kind, Row};
use crate::logic::plugin_window::{
    base, bring_forward, find_window, is_unnamed, locate, locate_instrument, open_window,
    shown_name, still_open, strip_windows, switch_view, window_by_its_button, Target,
};
use crate::logic::windows::is_plugin_window;
use crate::macos::ax::Element;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, ok, Object, Outcome};

pub fn plugin_command(name: &str, params: &Object) -> Outcome {
    let window_param = params::text(params, &["window"]);
    let plugin = params::text(params, &["plugin", "plugin_name"]);
    let track = params::int(params, &["track", "strip", "index"]);
    let slot = params::int(params, &["slot", "insert"]);
    let instrument = params::boolean(params, &["instrument"]) == Some(true);
    if instrument && slot.is_some() {
        return Err(fail("invalid_params", "give `slot` (an audio effect) or `instrument: true` (the strip's instrument), not both"));
    }
    let app = &reach_logic(name, Blocked::ByAlert, 1.5)?;
    let target = if !window_param.is_empty() {
        let target = Target {
            track: track.unwrap_or(-1),
            slot: slot.unwrap_or(-1),
            strip_name: Some(window_param.clone()),
            plugin_name: plugin,
            slot_element: None,
            window_title: Some(window_param.clone()),
        };
        if find_window(app, &target).is_none() {
            let open: Vec<String> = app
                .windows()
                .iter()
                .filter(|w| is_plugin_window(w))
                .map(|w| {
                    format!(
                        "{} ({})",
                        w.title(),
                        shown_name(w).unwrap_or_else(|| "?".into())
                    )
                })
                .collect();
            return Err(fail("window_not_found", format!("no single open plug-in window titled '{window_param}'. Open plug-in windows: {}", open.join(", "))));
        }
        target
    } else {
        match (track.filter(|t| *t >= 0), slot.filter(|s| *s >= 0)) {
            (Some(track), _) if instrument => locate_instrument(app, track)?,
            (Some(track), Some(slot)) => locate(app, track, slot, &plugin)?,
            _ => {
                return Err(fail("invalid_params", format!("{name} requires `track` + `slot` (mixer strip index and insert slot, 0 = top), `track` + `instrument: true`, or `window` (the open plug-in window title = track name) with optional `plugin`")));
            }
        }
    };
    if name == "close" {
        return close(app, &target);
    }
    let window = open_window(app, &target)?;
    match name {
        "open" => Ok(ok(base(&target, Some(&window)))),
        "view" => {
            let mode = params::text(params, &["mode", "view"]).to_lowercase();
            if mode != "controls" && mode != "editor" {
                return Err(fail(
                    "invalid_params",
                    "view requires mode: controls|editor",
                ));
            }
            bring_forward(app)?;
            if !switch_view(&window, mode == "controls") {
                return Err(fail(
                    "view_switch_failed",
                    format!("the View menu did not reach {mode}"),
                ));
            }
            Ok(ok(base(&target, Some(&window))))
        }
        "sidechain" => sidechain::sidechain(&window, app, &target, params),
        "preset" => {
            bring_forward(app)?;
            let wanted = params::text(params, &["name", "preset", "path"]);
            // A third-party Audio Unit may lack the previous / next buttons: its saved presets are at the menu's root.
            let stepping = !params::text(params, &["step", "direction"]).is_empty();
            if wanted.contains('>')
                || !wanted.is_empty()
                    && !stepping
                    && preset_step_button(&window, "next").is_none()
            {
                return preset_by_menu(&window, app, &target, &wanted);
            }
            preset(&window, &target, params)
        }
        "preset_menu" | "presets" => {
            bring_forward(app)?;
            preset_menu(&window, app, &target, &params::text(params, &["path"]))
        }
        "preset_save" => preset_save::preset_save(&window, app, &target, params),
        "params" | "set" | "options" => {
            if !switch_view(&window, true) {
                bring_forward(app)?;
                if !switch_view(&window, true) {
                    return Err(fail(
                        "view_switch_failed",
                        "could not switch the plug-in window to Controls view",
                    ));
                }
            }
            pause(300);
            if name == "params" {
                let listed = list(&window, &target, &params::text(params, &["filter"]));
                return still_open(&window).map(|()| listed);
            }
            let wanted = params::text(params, &["param", "name"]);
            let key = row_key(&wanted);
            if key.is_empty() {
                return Err(fail(
                    "invalid_params",
                    format!("{name} requires `param` (the row label, e.g. 'Wet')"),
                ));
            }
            // A write needs the EXACT name: "Gain" must never find "Output Gain".
            let mut found: Vec<Row> = rows(&window, |n| row_key(n) == key)
                .into_iter()
                .filter(|r| r.kind != Kind::Section)
                .collect();
            still_open(&window)?;
            if found.len() != 1 {
                let known = plugin_table::known_names().join(", ");
                return Err(fail("param_not_found", format!("{} Controls-view rows are named exactly '{wanted}' (one is needed). Available: {known}", found.len())));
            }
            let row = found.remove(0);
            if name == "options" {
                bring_forward(app)?;
                return options(&row, &target, &window);
            }
            set(&row, params, &target, &window)
        }
        _ => Err(fail("unknown_command", format!("'{name}' is not a plug-in command. Plug-in commands: open, params, set, options, preset, preset_menu, preset_save, presets, view, close, strip_menu, strip_setting, instrument, sends, send, send_level, output, input, sidechain, import_audio, transport, goto, panel, sequence, region_menu, stem_split, insert, menu, menu_list, local_menu, context_menu, select, dialog, mute, solo, region_get, region_set, region_move, region_resize, mouse, fader, pan, automation_mode, cycle, tempo"))),
    }
}

fn close(app: &Element, target: &Target) -> Outcome {
    let mut out = base(target, None);
    out.insert("closed".into(), true.into());
    let found = if is_unnamed(target) && !strip_windows(app, target).is_empty() {
        Some(window_by_its_button(app, target)?)
    } else {
        find_window(app, target)
    };
    let Some(window) = found else {
        out.insert("note".into(), "no window was open".into());
        return Ok(ok(out));
    };
    if let Some(button) = window
        .children()
        .into_iter()
        .find(|e| e.is("AXButton", "close"))
    {
        button.press();
    }
    match wait_for(10, 100, || (!app.windows().contains(&window)).then_some(())) {
        Some(()) => Ok(ok(out)),
        None => Err(fail("close_failed", "the plug-in window is still open")),
    }
}
