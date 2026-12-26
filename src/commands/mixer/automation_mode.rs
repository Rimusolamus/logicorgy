use crate::logic::menu_bar::bar_item;
use crate::logic::strips::pick_strip;
use crate::logic::{menus, own_windows, strips, windows};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, with, Object, Outcome};
use serde_json::json;

fn automation_group(strip: &Element) -> Option<Element> {
    strip.children().into_iter().find(|e| {
        let [role, description] = e.texts(["AXRole", "AXDescription"]);
        role == "AXGroup" && description.to_lowercase().contains("automation")
    })
}

fn automation_menu_button(strip: &Element) -> Option<Element> {
    automation_group(strip)?
        .children()
        .into_iter()
        .find(|e| e.description() == "list")
}

fn automation_mode_shown(group: &Element) -> String {
    let description = group.description();
    description
        .split(',')
        .next()
        .unwrap_or_default()
        .to_string()
}

struct OpenedWindow(Option<Element>);

impl Drop for OpenedWindow {
    fn drop(&mut self) {
        if let Some(w) = &self.0 {
            own_windows::close_window(w);
        }
    }
}

pub fn automation_mode_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let name = params::text(params, &["strip", "name"]);
    let track = params::int(params, &["track"]);
    let mode = params::text(params, &["mode"]);
    if name.is_empty() && track.is_none() {
        return Err(fail("invalid_params", "automation_mode requires strip (exact name) or track (mixer index), and mode: Read | Touch | Latch | Write (without mode it reads)"));
    }
    let strips = strips::strips_in(main);
    let mut found = pick_strip(&strips, &name, track);
    let mut o = object(json!({"tool": "logic", "command": "automation_mode"}));
    if mode.is_empty() {
        let read = found.and_then(|strip| {
            automation_group(&strip)
                .map(|g| (strip.description(), automation_mode_shown(&g)))
                .ok_or_else(|| "that strip shows no automation control".into())
        });
        let code = if strips.is_empty() {
            "mixer_not_visible"
        } else {
            "strip_not_found"
        };
        let (strip, mode) = read.map_err(|why| fail(code, why))?;
        return Ok(ok(with(o, json!({"strip": strip, "mode": mode}))));
    }
    let wanted = ["Read", "Touch", "Latch", "Write"]
        .into_iter()
        .find(|m| m.eq_ignore_ascii_case(&mode))
        .ok_or_else(|| {
            fail(
                "invalid_params",
                "mode must be Read | Touch | Latch | Write",
            )
        })?;
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", "automation_mode changes how the track reads or writes automation: call again with confirmed: true"));
    }
    // The menu button must be visible; else the separate Mixer window serves, as for mute and solo.
    let mut opened = OpenedWindow(None);
    let button_of =
        |found: &Result<Element, String>| found.as_ref().ok().and_then(automation_menu_button);
    let mut button = button_of(&found);
    if !button.as_ref().is_some_and(windows::is_visible) {
        let own_mixer = || {
            app.windows()
                .into_iter()
                .find(|w| windows::is_own_mixer_window(w, main))
        };
        let mut mixer = own_mixer();
        if mixer.is_none() {
            if let Some(item) = bar_item(app, &["Window", "Open Mixer"]) {
                item.press();
                wait_for(30, 100, || {
                    mixer = own_mixer();
                    mixer
                        .as_ref()
                        .filter(|w| !strips::strips_in(w).is_empty())
                        .map(|_| ())
                });
                opened.0 = mixer.clone();
            }
        }
        let mixer = mixer.ok_or_else(|| {
            fail(
                "mixer_window_unavailable",
                "the automation control is not visible and the separate Mixer window did not open",
            )
        })?;
        pause(300);
        let there = strips::strips_in(&mixer);
        let names = |strips: &[Element]| -> Vec<String> {
            strips.iter().map(Element::description).collect()
        };
        if track.is_some() && !strips.is_empty() && names(&strips) != names(&there) {
            return Err(fail("strip_order_mismatch", "the separate Mixer window does not list the same strips as the main window: address the strip by name"));
        }
        found = pick_strip(&there, &name, track);
        button = button_of(&found);
    }
    let strip = found.map_err(|why| fail("strip_not_found", why))?;
    let (Some(group), Some(button)) =
        (automation_group(&strip), button.filter(windows::is_visible))
    else {
        return Err(fail(
            "control_not_visible",
            "the automation menu of that strip is not visible",
        ));
    };
    let before = automation_mode_shown(&group);
    o.insert("strip".into(), strip.description().into());
    o.insert("before".into(), before.as_str().into());
    if before != wanted {
        if presence::keyboard_busy(45.0) {
            return Err(fail("user_busy", menus::BUSY_HINT));
        }
        button.press();
        // This menu is not always attached to its button.
        let menu = menus::visible_menu(&button, app)
            .or_else(|| menus::opened_menu(&button, app))
            .ok_or_else(|| {
                fail(
                    "menu_open_failed",
                    "the automation mode menu did not open (look at the screen)",
                )
            })?;
        let item = menus::find_titled(&menus::menu_items(&menu), wanted)
            .filter(|i| i.flag("AXEnabled") != Some(false));
        let Some(item) = item else {
            menus::cancel_menu(Some(&menu), app);
            return Err(fail(
                "mode_not_found",
                format!("'{wanted}' is not available in that menu"),
            ));
        };
        item.press();
        pause(450);
    }
    let after = automation_group(&strip)
        .map(|g| automation_mode_shown(&g))
        .unwrap_or_default();
    let good = after == wanted;
    o.insert("after".into(), after.into());
    if good {
        return Ok(ok(o));
    }
    o.insert(
        "hint".into(),
        "the strip did not read back the requested mode".into(),
    );
    Ok(unverified(o))
}
