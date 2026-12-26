use crate::commands::menus::dialog::verdict;
use crate::commands::menus::key_command;
use crate::commands::tracks::select;
use crate::commands::transport::panel;
use crate::logic::dialogs::describe_dialog;
use crate::logic::menus::{find_titled, menu_items, submenu_of};
use crate::logic::strip_match::{header_by_rank, strip_by_track};
use crate::logic::strips::{inspector_left_strip, pick_strip, strips_in};
use crate::logic::tracks::Header;
use crate::logic::windows::is_own_mixer_window;
use crate::logic::{dialogs, focus, own_windows, tracks, windows};
use crate::macos::ax::Element;
use crate::macos::search::child_described;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome, TOOL};
use serde_json::{json, Value};
use std::collections::HashSet;

fn switch_names(which: &str) -> (&str, &str) {
    match which {
        "mute" => ("mute", "Mute"),
        "solo" => ("solo", "Solo"),
        "arm" => ("record", "Record Enable"),
        "input_monitoring" => ("monitoring", "Input Monitoring"),
        other => (other, other),
    }
}

fn header_box(header: &Element, name: &str) -> Option<Element> {
    header
        .children()
        .into_iter()
        .find(|e| e.is("AXCheckBox", name))
}

fn box_state(header: &Element, name: &str) -> Option<bool> {
    header_box(header, name).and_then(|b| b.flag("AXValue"))
}

fn header_at(main: &Element, index: i64) -> Option<Header> {
    tracks::track_headers(main)
        .into_iter()
        .find(|h| h.index as i64 == index)
}

fn settle(times: usize, wanted: bool, read: impl Fn() -> Option<bool>) -> Option<bool> {
    let mut now = read();
    for _ in 0..times {
        if now == Some(wanted) {
            break;
        }
        pause(100);
        now = read();
    }
    now
}

/// Logic's own way to arm a selected track, for the strips without a record button (instruments): the key command means something
/// else outside the Tracks area, which gets the keyboard first, even if the lower pane is hidden for a moment.
fn toggle_record_enable(
    app: &Element,
    main: &Element,
    index: i64,
    wanted: bool,
) -> Outcome<Option<bool>> {
    let (focused, hidden) = focus::focus_tracks_area(app, main);
    focus::focus_track_headers(main);
    if !focused {
        focus::reshow_panel(hidden.as_deref(), main);
        return Err(fail("focus_failed", format!("the Tracks area could not get the keyboard focus: track {index} was selected, but not armed")));
    }
    let sent = key_command::key_command_command(
        app,
        &object(json!({"name": "Toggle Track Record Enable", "confirmed": true})),
        true,
    );
    let read = || header_at(main, index).and_then(|h| box_state(&h.element, "Record Enable"));
    let armed = if sent.is_ok() {
        settle(12, wanted, read)
    } else {
        None
    };
    focus::reshow_panel(hidden.as_deref(), main);
    sent.map(|_| armed)
}

const BOX_NOT_READ_BACK: &str = "the Record Enable box did not read back the requested state";

fn arm_only_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let strips = strips_in(main);
    if strips.is_empty() {
        return Err(fail("mixer_not_visible", "arm with only: true needs the Mixer shown in the main window: call panel {name: 'Mixer', on: true}"));
    }
    let names: Vec<String> = strips.iter().map(Element::description).collect();
    let wanted_name = params::text(params, &["strip", "name"]);
    let target = match params::int(params, &["track", "index"]) {
        Some(t) => {
            let index = usize::try_from(t).ok().filter(|t| *t < names.len());
            let Some(t) = index else {
                return Err(fail(
                    "invalid_params",
                    format!("track index out of range (0..{})", names.len() - 1),
                ));
            };
            if !wanted_name.is_empty() && names[t] != wanted_name {
                return Err(fail(
                    "invalid_params",
                    format!("strip {t} is '{}', not '{wanted_name}'", names[t]),
                ));
            }
            t
        }
        None => {
            let hits: Vec<usize> = (0..names.len())
                .filter(|i| names[*i] == wanted_name)
                .collect();
            if hits.len() != 1 {
                return Err(fail(
                    "strip_not_found",
                    format!(
                        "{} mixer strips named '{wanted_name}': use track (mixer index)",
                        hits.len()
                    ),
                ));
            }
            hits[0]
        }
    };
    let armed_tracks = || -> Vec<(usize, String)> {
        tracks::track_headers(main)
            .into_iter()
            .filter(|h| box_state(&h.element, "Record Enable") == Some(true))
            .map(|h| (h.index, h.name))
            .collect()
    };
    let indexes =
        |tracks: &[(usize, String)]| -> Vec<usize> { tracks.iter().map(|t| t.0).collect() };
    let strip_of = strip_by_track(&tracks::track_headers(main), &strips);
    let Some(target_track) = strip_of
        .iter()
        .find(|(_, s)| **s == target)
        .map(|(t, _)| *t)
    else {
        return Err(fail("track_not_matched", format!("strip {target} '{}' could not be matched to one track of the track list: arm it with arm {{track, on: true}}", names[target])));
    };
    let arm = |mut params: Object, on: bool| {
        params.extend(object(json!({"on": on, "confirmed": true})));
        mute_solo_command(app, main, "arm", &params)
    };
    let before = armed_tracks();
    let mut o = object(
        json!({"tool": TOOL, "command": "arm", "only": true, "strip": names[target], "track": target,
        "track_index": target_track, "armed_before": indexes(&before)}),
    );
    // The wanted track first: if Logic refuses to arm it (audio track without an input…), the others stay as they were.
    if !before.iter().any(|t| t.0 == target_track) {
        arm(object(json!({"track": target})), true)?;
    }
    let mut disarmed: Vec<usize> = Vec::new();
    for (index, name) in before.iter().filter(|t| t.0 != target_track) {
        let params = match strip_of.get(index) {
            Some(strip) => json!({"track": strip}),
            None => json!({"strip": name}),
        };
        if arm(object(params), false).is_err() {
            return Err(unverified(merged(
                &o,
                json!({"disarmed": disarmed, "armed_after": indexes(&armed_tracks()),
                "hint": format!("'{}' is armed, but track {index} '{name}' could not be disarmed: stopped there", names[target])}),
            )));
        }
        disarmed.push(*index);
    }
    // The headers only show the displayed tracks: the VISIBLE record buttons of the Mixer are read too. A strip whose state can be
    // read nowhere is named, and the result is then not verified.
    let strips_now = strips_in(main);
    let matched: HashSet<usize> = strip_by_track(&tracks::track_headers(main), &strips_now)
        .into_values()
        .collect();
    let (mut unreadable, mut strip_only): (Vec<String>, Vec<usize>) = (Vec::new(), Vec::new());
    for (i, strip) in strips_now.iter().enumerate() {
        if i == target || matched.contains(&i) {
            continue;
        }
        let Some(button) = child_described(strip, "record") else {
            continue;
        };
        if !windows::is_visible(&button) {
            unreadable.push(strip.description());
        } else if button.value().to_lowercase() == "on" {
            if arm(object(json!({"track": i})), false).is_err() {
                unreadable.push(strip.description());
            } else {
                strip_only.push(i);
            }
        }
    }
    pause(200);
    let after = indexes(&armed_tracks());
    o.insert("disarmed".into(), disarmed.into());
    if !strip_only.is_empty() {
        o.insert(
            "disarmed_strips_without_visible_track".into(),
            strip_only.into(),
        );
    }
    o.insert("armed_after".into(), after.clone().into());
    if after != [target_track] {
        return verdict(
            false,
            o,
            &format!(
                "the track headers read {after:?} as record-enabled, not only track {target_track}"
            ),
        );
    }
    if !unreadable.is_empty() {
        o.insert("unchecked_strips".into(), unreadable.into());
        return verdict(false, o, "these strips have no visible track header and their record button is out of view: their record state could not be checked (make the track list or the Mixer taller)");
    }
    Ok(ok(o))
}

fn select_track(app: &Element, main: &Element, index: i64) -> Outcome {
    select::track_select_command(app, main, &object(json!({"index": index})))
}

/// By its place in the TRACK LIST: the track is selected, the button of the inspector's left strip is pressed, and the
/// box of its header is read back. Works with several tracks of one name and with the Mixer hidden.
fn track_switch_by_index(
    app: &Element,
    main: &Element,
    which: &str,
    index: i64,
    params: &Object,
) -> Outcome {
    let (strip_button, box_name) = switch_names(which);
    let read_box = || header_at(main, index).and_then(|h| box_state(&h.element, box_name));
    let Some(header) = header_at(main, index) else {
        return Err(fail(
            "track_not_found",
            format!("no track at index {index} in the track list (see tracks {{}})"),
        ));
    };
    let name = header.name;
    let Some(before) = read_box() else {
        return Err(fail(
            "state_unreadable",
            format!("the {box_name} box of track {index} '{name}' is not shown in its header"),
        ));
    };
    let mut o = object(
        json!({"tool": TOOL, "command": which, "track_index": index, "name": name, "via": "track header + inspector strip"}),
    );
    let want = params::boolean(params, &["on", "enabled"]);
    if want.is_none() && params::boolean(params, &["toggle"]) != Some(true) {
        return Ok(ok(merged(
            &o,
            json!({"on": before, "note": "read only: give on: true | false (or toggle: true) and confirmed: true to set it"}),
        )));
    }
    let wanted = want.unwrap_or(!before);
    o.insert("before".into(), before.into());
    if before == wanted {
        return Ok(ok(merged(&o, json!({"after": before}))));
    }
    select_track(app, main, index)?;
    // Without the inspector, a unique track name can go the way by name; otherwise it is shown for the call.
    let mut borrowed = None;
    let mut found = inspector_left_strip(main);
    if found.is_none() {
        let same_name = tracks::track_headers(main)
            .iter()
            .filter(|h| h.name == name)
            .count();
        if same_name == 1 {
            let mut by_name = params.clone();
            for key in ["track_index", "track", "index", "name"] {
                by_name.remove(key);
            }
            by_name.insert("strip".into(), name.into());
            return mute_solo_command(app, main, which, &by_name);
        }
        let Some(inspector) = BorrowedInspector::show(main) else {
            return Err(fail("inspector_not_shown", format!("the inspector is hidden, {same_name} tracks are named '{name}', and the inspector could not be shown: show it with panel {{name: 'Inspector', on: true}}")));
        };
        found = inspector.strip_of(&name);
        borrowed = Some(inspector);
        o.insert(
            "inspector".into(),
            "shown for this call, then hidden again".into(),
        );
    }
    let restore_panels = || {
        if let Some(inspector) = &borrowed {
            inspector.give_back();
        }
    };
    let Some(mut inspector) = found else {
        restore_panels();
        return Err(fail(
            "inspector_not_shown",
            "the inspector is hidden: show it with panel {name: 'Inspector', on: true}",
        ));
    };
    if inspector.description() != name {
        match refresh_inspector(app, main, index, &name) {
            Err(refusal) => {
                restore_panels();
                return Err(refusal);
            }
            Ok(None) => {}
            Ok(Some(again)) => {
                inspector = again;
                o.insert("inspector".into(), "refreshed by selecting the track again (it showed the name the track had before)".into());
            }
        }
    }
    let shown_name = inspector.description();
    if shown_name != name {
        restore_panels();
        return Err(fail(
            "inspector_mismatch",
            format!(
                "the inspector shows '{shown_name}', not track {index} '{name}': nothing pressed"
            ),
        ));
    }
    let Some(button) = child_described(&inspector, strip_button) else {
        if which != "arm" {
            restore_panels();
            return Err(fail(
                "button_not_found",
                format!("the inspector strip of '{name}' has no {strip_button} button"),
            ));
        }
        let armed = toggle_record_enable(app, main, index, wanted);
        restore_panels();
        let armed = armed?;
        o.insert("via".into(), "track selection + key command".into());
        o.insert("after".into(), armed.into());
        return verdict(armed == Some(wanted), o, BOX_NOT_READ_BACK);
    };
    button.press();
    let after = settle(10, wanted, read_box);
    if after != Some(wanted) {
        if let Some(alert) = dialogs::alert(app) {
            // Panels are not pressed over an open question.
            if borrowed.is_some() {
                o.insert(
                    "inspector".into(),
                    "shown for this call and left shown (a Logic question is open)".into(),
                );
            }
            return Err(unverified(merged(
                &o,
                json!({"error": "logic_dialog_open", "dialog": describe_dialog(&alert),
                "hint": "Logic refused and says why: read it and answer with dialog"}),
            )));
        }
    }
    restore_panels();
    o.insert("after".into(), after.into());
    verdict(
        after == Some(wanted),
        o,
        &format!("the {box_name} box of the track header did not read back the requested state"),
    )
}

struct BorrowedInspector<'a> {
    main: &'a Element,
    /// The panels Logic hid to make room for it.
    hidden_by_logic: Vec<String>,
}

impl BorrowedInspector<'_> {
    fn show(main: &Element) -> Option<BorrowedInspector<'_>> {
        let shown = set_panel(main, "Inspector", true).ok()?;
        let hidden = shown.body.get("also_hidden").and_then(Value::as_array);
        let hidden_by_logic = hidden
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        Some(BorrowedInspector {
            main,
            hidden_by_logic,
        })
    }

    /// The inspector follows the selected track, a little late.
    fn strip_of(&self, name: &str) -> Option<Element> {
        let read = || inspector_left_strip(self.main);
        let mut found = wait_for(15, 100, read);
        for _ in 0..10 {
            if found.as_ref().is_some_and(|s| s.description() == name) {
                break;
            }
            pause(100);
            found = read();
        }
        found
    }

    fn give_back(&self) {
        let _ = set_panel(self.main, "Inspector", false);
        for other in &self.hidden_by_logic {
            let _ = set_panel(self.main, other, true);
        }
    }
}

fn set_panel(main: &Element, name: &str, on: bool) -> Outcome {
    panel::panel_command(main, &object(json!({"name": name, "on": on})))
}

/// After a rename the inspector strip keeps the old name until the selection changes: it goes to a neighbour and back.
fn refresh_inspector(
    app: &Element,
    main: &Element,
    index: i64,
    name: &str,
) -> Outcome<Option<Element>> {
    let shown: Vec<i64> = tracks::track_headers(main)
        .iter()
        .map(|h| h.index as i64)
        .collect();
    let neighbour = [index + 1, index - 1]
        .into_iter()
        .find(|i| shown.contains(i));
    let Some(neighbour) = neighbour else {
        return Ok(None);
    };
    select_track(app, main, neighbour)?;
    select_track(app, main, index)?;
    Ok(wait_for(15, 100, || {
        inspector_left_strip(main).filter(|s| s.description() == name)
    }))
}

fn arm_header_is_unique(headers: usize, strips: usize) -> bool {
    headers == 1 && strips == 1
}

fn strip_state(button: &Element) -> Option<bool> {
    match button.value().to_lowercase().as_str() {
        "on" | "1" => Some(true),
        "off" | "0" => Some(false),
        _ => None,
    }
}

pub fn mute_solo_command(app: &Element, main: &Element, which: &str, params: &Object) -> Outcome {
    if let Some(index) = params::int(params, &["track_index"]) {
        return track_switch_by_index(app, main, which, index, params);
    }
    if which == "arm" && params::boolean(params, &["only"]) == Some(true) {
        return arm_only_command(app, main, params);
    }
    let name = params::text(params, &["strip", "name"]);
    let track = params::int(params, &["track", "index"]);
    let want = params::boolean(params, &["on", "enabled"]);
    if name.is_empty() && track.is_none() {
        return Err(fail("invalid_params", format!("{which} requires strip (exact mixer strip name) or track (mixer index), optional on: true | false (reads when omitted; toggle: true flips)")));
    }
    let (strip_button, _) = switch_names(which);
    let button = |strip: &Element| child_described(strip, strip_button);
    let main_strips = strips_in(main);
    let found = pick_strip(&main_strips, &name, track);
    if want.is_none() && params::boolean(params, &["toggle"]) != Some(true) {
        return read_switch(main, which, &name, &main_strips, found);
    }
    // To write, the header's box is useless: pressed through Accessibility it changes nothing while Logic is behind. The strip's
    // button is pressed, when it is visible; else the one of the Mixer in a separate window.
    let shows_button = |s: &&Element| button(s).as_ref().is_some_and(windows::is_visible);
    let mut mixer = None;
    let (strip, strips) = match found.as_ref().ok().filter(shows_button) {
        Some(strip) => (strip.clone(), main_strips.clone()),
        None => {
            let window = MixerWindow::open(app, main, which)?;
            pause(300);
            let strips = strips_in(&window.window);
            let strip = strip_in_window(&strips, &main_strips, &name, track);
            let window = mixer.insert(window);
            let strip = strip.inspect_err(|_| window.close_if_ours())?;
            (strip, strips)
        }
    };
    let close_mixer = || {
        if let Some(window) = &mixer {
            window.close_if_ours();
        }
    };
    let strip_name = strip.description();
    let Some(target) = button(&strip) else {
        // Counted in the Mixer the strip was found in, before that window closes.
        let same_here = strips
            .iter()
            .filter(|s| s.description() == strip_name)
            .count();
        close_mixer();
        if which != "arm" {
            return Err(fail(
                "button_not_found",
                format!("that strip has no {which} button"),
            ));
        }
        return arm_by_header(
            app,
            main,
            &strip_name,
            same_here,
            &main_strips,
            found.ok().as_ref(),
            want,
        );
    };
    if !windows::is_visible(&target) {
        close_mixer();
        return Err(fail("button_off_screen", format!("the {which} button of '{strip_name}' is not visible even in the Mixer window (scroll or resize it)")));
    }
    let in_main = target.element("AXWindow").is_none_or(|w| w == *main);
    let Some(before) = strip_state(&target) else {
        close_mixer();
        return Err(fail(
            "state_unreadable",
            format!("the {which} button of '{strip_name}' does not report on/off: nothing pressed"),
        ));
    };
    let wanted = want.unwrap_or(!before);
    if before != wanted {
        target.press();
        wait_for(12, 100, || {
            (strip_state(&target) == Some(wanted)).then_some(())
        });
    }
    let after = strip_state(&target);
    let refusal = (after != Some(wanted)).then(|| late_alert(app)).flatten();
    close_mixer();
    let opened = mixer.as_ref().filter(|m| m.opened_by_us);
    let via = if opened.is_some() {
        "separate Mixer window (opened and closed)"
    } else if in_main {
        "main window"
    } else {
        "separate Mixer window"
    };
    let mut o = object(
        json!({"tool": TOOL, "command": which, "strip": strip_name, "before": before, "after": after, "via": via}),
    );
    if let Some(dialog) = refusal {
        if opened.is_some_and(|m| own_windows::is_still_open(&m.window)) {
            o.insert(
                "via".into(),
                "separate Mixer window (opened, still open)".into(),
            );
            o.insert("note".into(), "the separate Mixer window opened for this command cannot be closed while the alert is open: it is closed at the next call".into());
        }
        return Err(unverified(merged(
            &o,
            json!({"error": "logic_dialog_open", "dialog": dialog,
            "hint": "Logic refused and says why in an alert: read it and answer with dialog {action: 'press', button, confirmed: true}"}),
        )));
    }
    verdict(
        after == Some(wanted),
        o,
        &format!("the {which} button did not read back the requested state"),
    )
}

/// The Mixer in a separate window, for a strip whose button the main window does not show.
struct MixerWindow {
    window: Element,
    opened_by_us: bool,
}

impl MixerWindow {
    fn open(app: &Element, main: &Element, which: &str) -> Outcome<MixerWindow> {
        let own_mixer = || {
            app.windows()
                .into_iter()
                .find(|w| is_own_mixer_window(w, main))
        };
        if let Some(window) = own_mixer() {
            return Ok(MixerWindow {
                window,
                opened_by_us: false,
            });
        }
        let item = app
            .element("AXMenuBar")
            .and_then(|bar| find_titled(&menu_items(&bar), "Window"))
            .and_then(|w| submenu_of(&w))
            .and_then(|m| find_titled(&menu_items(&m), "Open Mixer"));
        let Some(item) = item else {
            return Err(fail(
                "mixer_window_unavailable",
                format!(
                    "the {which} button is not visible and 'Window > Open Mixer' was not found"
                ),
            ));
        };
        item.press();
        let mut opened = None;
        for _ in 0..30 {
            pause(100);
            opened = own_mixer();
            if opened.as_ref().is_some_and(|w| !strips_in(w).is_empty()) {
                break;
            }
        }
        let window = opened.ok_or_else(|| {
            fail(
                "mixer_window_unavailable",
                "the separate Mixer window did not open",
            )
        })?;
        Ok(MixerWindow {
            window,
            opened_by_us: true,
        })
    }

    fn close_if_ours(&self) {
        if self.opened_by_us {
            own_windows::close_window(&self.window);
        }
    }
}

/// The separate window does not always show the same strips in the same order: an index of the main window's Mixer is found
/// there by the strip's NAME and its rank among those of that name.
fn strip_in_window(
    strips: &[Element],
    main_strips: &[Element],
    name: &str,
    track: Option<i64>,
) -> Outcome<Element> {
    let index = track
        .and_then(|t| usize::try_from(t).ok())
        .filter(|t| *t < main_strips.len());
    let Some(index) = index else {
        return pick_strip(strips, name, track).map_err(|why| fail("strip_not_found", why));
    };
    let main_names: Vec<String> = main_strips.iter().map(Element::description).collect();
    let wanted = &main_names[index];
    let rank = main_names[..index].iter().filter(|n| *n == wanted).count();
    let expected = main_names.iter().filter(|n| *n == wanted).count();
    let same: Vec<&Element> = strips
        .iter()
        .filter(|s| s.description() == *wanted)
        .collect();
    if same.len() != expected {
        return Err(fail("strip_order_mismatch", format!("the separate Mixer window does not show strip {index} '{wanted}' the way the main window does ({} strips of that name there): show it in the Mixer, or make the mixer pane taller", same.len())));
    }
    Ok(same[rank].clone())
}

/// Logic can refuse in an alert that takes a moment to come ("No input source selected!" for an audio track without input).
fn late_alert(app: &Element) -> Option<Object> {
    wait_for(15, 100, || dialogs::alert(app)).map(|alert| describe_dialog(&alert))
}

/// Neither "on" nor "toggle": nothing is pressed. The box of the TRACK HEADER is the good source: the button of a strip out of
/// view gives a stale state.
fn read_switch(
    main: &Element,
    which: &str,
    name: &str,
    strips: &[Element],
    found: Result<Element, String>,
) -> Outcome {
    let (strip_button, box_name) = switch_names(which);
    let answer = |strip: &str, on: bool, via: &str| {
        Ok(ok(object(
            json!({"tool": TOOL, "command": which, "strip": strip, "on": on, "via": via,
            "note": "read only: give on: true | false to set it, or toggle: true to flip it"}),
        )))
    };
    let strip = match found {
        Ok(strip) => strip,
        Err(why) => {
            let headers = tracks::track_headers(main);
            let named: Vec<&Header> = headers
                .iter()
                .filter(|h| !name.is_empty() && h.name == name)
                .collect();
            if let [only] = named[..] {
                if let Some(on) = box_state(&only.element, box_name) {
                    return answer(name, on, "track header");
                }
            }
            return Err(fail("strip_not_found", why));
        }
    };
    let strip_name = strip.description();
    let from_header =
        header_by_rank(main, strips, &strip).and_then(|h| box_state(&h.element, box_name));
    if let Some(on) = from_header {
        return answer(&strip_name, on, "track header");
    }
    // No track header (Stereo Out, Master, Aux): the strip's button, only when visible.
    let on = child_described(&strip, strip_button)
        .filter(windows::is_visible)
        .and_then(|b| strip_state(&b));
    if let Some(on) = on {
        return answer(&strip_name, on, "mixer strip");
    }
    Err(unverified(object(
        json!({"tool": TOOL, "command": which, "strip": strip_name, "on": null,
        "note": "read only: give on: true | false to set it, or toggle: true to flip it",
        "hint": format!("the {which} state of '{strip_name}' cannot be read reliably: its mixer button is off screen and no track header could be read for it. Make the mixer taller, or set it with on: true | false")}),
    )))
}

fn arm_by_header(
    app: &Element,
    main: &Element,
    strip_name: &str,
    same_in_this_mixer: usize,
    main_strips: &[Element],
    found: Option<&Element>,
    want: Option<bool>,
) -> Outcome {
    let headers = tracks::track_headers(main);
    let same: Vec<&Header> = headers.iter().filter(|h| h.name == strip_name).collect();
    // Otherwise the rank is counted in the main pane: the strip may come from the separate Mixer window.
    let index = if arm_header_is_unique(same.len(), same_in_this_mixer) {
        Some(same[0].index)
    } else {
        found
            .and_then(|f| header_by_rank(main, main_strips, f))
            .map(|h| h.index)
    };
    let Some(index) = index.map(|i| i as i64) else {
        return Err(fail("button_not_found", format!("strip '{strip_name}' has no record-enable button and its track header could not be matched: arm it in Logic")));
    };
    let read = || header_at(main, index).and_then(|h| box_state(&h.element, "Record Enable"));
    let Some(before) = read() else {
        return Err(fail("state_unreadable", format!("the Record Enable box of track {index} '{strip_name}' is not shown in its header (right-click a track header > Track Header Components)")));
    };
    let wanted = want.unwrap_or(!before);
    let mut o = object(
        json!({"tool": TOOL, "command": "arm", "strip": strip_name, "track_index": index, "before": before,
        "via": "track selection + key command"}),
    );
    if before != wanted {
        select_track(app, main, index)?;
        toggle_record_enable(app, main, index, wanted)?;
    }
    let after = read();
    o.insert("after".into(), after.into());
    verdict(after == Some(wanted), o, BOX_NOT_READ_BACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unique_name_needs_no_rank() {
        assert!(arm_header_is_unique(1, 1));
        assert!(!arm_header_is_unique(2, 2)); // two tracks share the name: the rank decides
        assert!(!arm_header_is_unique(1, 2));
        assert!(!arm_header_is_unique(0, 1)); // the track is not in the track list
    }
}
