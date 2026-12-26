use crate::commands::menus::key_command;
use crate::logic::control_bar::control_bar_group;
use crate::logic::{dialogs, focus, windows};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{accepted, fail, object, ok, unverified, with, Object, Outcome};
use serde_json::json;

struct Control {
    name: String,
    is_switch: bool,
    element: Element,
}

impl Control {
    fn state(&self) -> Option<bool> {
        self.element.flag("AXValue")
    }

    fn row(&self) -> Object {
        let kind = if self.is_switch { "switch" } else { "button" };
        let mut o = object(json!({"name": self.name, "kind": kind}));
        if let Some(on) = self.state().filter(|_| self.is_switch) {
            o.insert("on".into(), on.into());
        }
        o
    }
}

fn control_bar_items(main: &Element) -> Vec<Control> {
    let mut items: Vec<(f64, Control)> = control_bar_group(main)
        .map(|bar| bar.children())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|element| {
            let [role, name] = element.texts(["AXRole", "AXDescription"]);
            let is_switch = role == "AXCheckBox";
            (!name.is_empty() && (is_switch || role == "AXButton")).then(|| {
                let x = element.position().0;
                (
                    x,
                    Control {
                        name,
                        is_switch,
                        element,
                    },
                )
            })
        })
        .collect();
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    items.into_iter().map(|(_, c)| c).collect()
}

/// These have their own command, which reads back better.
fn command_elsewhere(label: &str) -> Option<&'static str> {
    match label {
        "Play" => Some("transport"),
        "Record" => Some("record"),
        "Cycle" => Some("cycle"),
        _ => None,
    }
}

pub fn control_bar_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let name = params::text(params, &["name", "control"]);
    let items = control_bar_items(main);
    if items.is_empty() {
        return Err(fail(
            "control_not_found",
            "the control bar was not found in the project window",
        ));
    }
    let base = object(json!({"tool": "logic", "command": "control_bar"}));
    if name.is_empty() {
        let rows: Vec<Object> = items.iter().map(Control::row).collect();
        return Ok(ok(with(
            base,
            json!({
                "controls": rows,
                "note": "read only: give name and on: true | false (or toggle: true) to set a switch. Controls shown depend on how the control bar is customised in Logic",
            }),
        )));
    }
    let wanted_name = name.to_lowercase();
    let Some(item) = items.iter().find(|c| c.name.to_lowercase() == wanted_name) else {
        // Autopunch without its button: Logic has only the key command for it, and its state shows in the ruler.
        if wanted_name == "autopunch" {
            return autopunch_command(app, main, params);
        }
        let names: Vec<&str> = items.iter().map(|c| c.name.as_str()).collect();
        return Err(fail("control_not_found", format!(
            "no control named '{name}' in the control bar. Controls: {}. A control that is not shown can be added in Logic (right-click the control bar > Customize Control Bar and Display…)",
            names.join(" | ")
        )));
    };
    let Some(want) = Want::read(params) else {
        let mut o = base;
        o.extend(item.row());
        return Ok(ok(o));
    };
    let label = &item.name;
    if let Some(other) = command_elsewhere(label) {
        return Err(fail(
            "use_other_command",
            format!("'{label}' is set with the command `{other}`"),
        ));
    }
    let before = item.state().filter(|_| item.is_switch).ok_or_else(|| {
        fail("not_a_switch", format!("'{label}' is a button, not an on/off switch: press it through its menu command (see find)"))
    })?;
    let wanted = want.from(before);
    if before != wanted {
        item.element.press();
        wait_for(12, 100, || (item.state() == Some(wanted)).then_some(()));
    }
    let after = item.state();
    let o = with(
        base,
        json!({"name": label, "before": before, "after": after}),
    );
    Ok(if after == Some(wanted) {
        ok(o)
    } else {
        unverified(with(
            o,
            json!({"hint": "the switch did not read back the requested state"}),
        ))
    })
}

/// What a switch is asked: `on` wins over `toggle`; neither is a reading.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Want {
    On(bool),
    Toggle,
}

impl Want {
    fn read(params: &Object) -> Option<Want> {
        params::boolean(params, &["on"]).map(Want::On).or_else(|| {
            (params::boolean(params, &["toggle"]) == Some(true)).then_some(Want::Toggle)
        })
    }

    fn from(self, before: bool) -> bool {
        match self {
            Want::On(on) => on,
            Want::Toggle => !before,
        }
    }
}

fn autopunch_state(main: &Element) -> Option<bool> {
    let ruler = windows::descendant_outside_sound_browser(main, 10, |e| {
        e.description() == "Tracks time ruler"
    })?;
    Some(ruler.children().iter().any(|e| {
        e.texts(["AXDescription", "AXHelp"])
            .join(" ")
            .to_lowercase()
            .contains("punch")
    }))
}

fn autopunch_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let mut o = object(
        json!({"tool": "logic", "command": "control_bar", "name": "Autopunch", "via": "ruler (no Autopunch button in the control bar)"}),
    );
    let before = autopunch_state(main).ok_or_else(|| fail("state_unreadable", "Autopunch has no button in the control bar and the Tracks ruler is not shown: its state cannot be read"))?;
    let Some(want) = Want::read(params) else {
        return Ok(ok(with(o, json!({"on": before, "kind": "switch"}))));
    };
    let wanted = want.from(before);
    o.insert("before".into(), before.into());
    if before == wanted {
        return Ok(ok(with(o, json!({"after": before}))));
    }
    if let Some(blocked) = dialogs::open_dialog_refusal(app, "control_bar") {
        return Err(blocked);
    }
    if presence::user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the Autopunch key was not sent",
        ));
    }
    let (focused, hidden) = focus::focus_tracks_area(app, main);
    focus::focus_track_headers(main);
    if !focused {
        focus::reshow_panel(hidden.as_deref(), main);
        return Err(fail(
            "focus_failed",
            "the Tracks area could not get the keyboard focus: Autopunch was not toggled",
        ));
    }
    let key = object(json!({"name": "Toggle Autopunch Mode", "confirmed": true}));
    let sent = accepted(key_command::key_command_command(app, &key, true));
    let mut after = autopunch_state(main);
    if sent.is_ok() {
        for _ in 0..15 {
            pause(100);
            after = autopunch_state(main);
            if after == Some(wanted) {
                break;
            }
        }
    }
    focus::reshow_panel(hidden.as_deref(), main);
    sent?;
    o.insert("after".into(), after.into());
    Ok(if after == Some(wanted) {
        ok(o)
    } else {
        unverified(with(
            o,
            json!({"hint": "the Autopunch area of the ruler did not read back the requested state"}),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn some_controls_have_their_own_command() {
        assert_eq!(command_elsewhere("Record"), Some("record"));
        assert_eq!(command_elsewhere("Metronome Click"), None);
    }

    #[test]
    fn on_wins_over_toggle() {
        let read = |v: Value| Want::read(&object(v));
        assert_eq!(read(json!({})), None);
        assert_eq!(read(json!({"toggle": false})), None);
        assert_eq!(
            read(json!({"on": false, "toggle": true})),
            Some(Want::On(false))
        );
        assert!(Want::Toggle.from(false) && !Want::Toggle.from(true));
    }
}
