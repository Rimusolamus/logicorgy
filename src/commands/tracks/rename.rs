//! track_rename, through a selection read back and Logic's Track menu.

use crate::logic::focus::{focus_now, focused, parent_description};
use crate::logic::tracks::{header_of, label_of, name_of_track, selected_alone_or_with_its_stack};
use crate::logic::{app, focus, front, menu_bar, tracks};
use crate::macos::ax::{Element, Rect};
use crate::macos::presence::user_is_busy;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use serde_json::json;

pub fn track_rename(
    app: &Element,
    main: &Element,
    index: usize,
    old_name: &str,
    params: &Object,
    hidden: &mut Option<String>,
) -> Outcome {
    let new_name = params::text(params, &["to", "new_name"]).trim().to_string();
    if new_name.is_empty() || new_name.chars().count() > 120 || new_name.contains('\n') {
        return Err(fail(
            "invalid_params",
            "track_rename needs to: 'new name' (one line, 120 characters at most)",
        ));
    }
    let o = object(
        json!({"tool": "logic", "command": "track_rename", "index": index, "before": old_name, "requested": new_name}),
    );
    if old_name == new_name {
        return Ok(ok(merged(
            &o,
            json!({"after": old_name, "note": "the track already has this name"}),
        )));
    }
    // The text field only exists with Logic in front, and closes as soon as Logic loses the front: all in one go.
    if user_is_busy() {
        return Err(fail("user_busy", "the user is typing or clicking: Logic is not brought to the front now, nothing renamed"));
    }
    if !selected_alone_or_with_its_stack(main, &label_of(main, index)) {
        return Err(fail(
            "selection_changed",
            "the track selection changed while waiting for a quiet keyboard: nothing renamed",
        ));
    }
    let pid = app.pid().unwrap_or(0);
    let previous = front::active_pid(app, pid);
    let result = rename_in_front(app, main, index, old_name, &new_name, hidden, &o);
    front::give_front_back(previous, pid);
    result
}

#[allow(clippy::too_many_arguments)]
fn rename_in_front(
    app: &Element,
    main: &Element,
    index: usize,
    old_name: &str,
    new_name: &str,
    hidden: &mut Option<String>,
    o: &Object,
) -> Outcome {
    let mut field = NameField {
        app,
        main,
        index,
        trail: Vec::new(),
        last_seen: String::new(),
    };
    let mut written = false;
    let mut problem: Option<String> = None;
    // Two tries: just after another gesture, Logic may not have finished coming to the front and the field stays closed.
    for attempt in 0..2 {
        if attempt > 0 {
            pause(600);
        }
        match field.open(attempt, hidden) {
            Err(why) => problem = Some(why),
            Ok(header) => {
                problem = None;
                written = field.write(new_name, header);
            }
        }
        if written {
            break;
        }
    }
    let NameField {
        trail, last_seen, ..
    } = field;
    if !written {
        if let Some(problem) = problem {
            let mut refusal = fail("menu_failed", problem);
            refusal.body.insert("command".into(), "track_rename".into());
            refusal.body.insert("focus_trail".into(), trail.into());
            return Err(refusal);
        }
        // A field left open is closed without writing in it.
        if let Some(field) = focused(app).filter(|f| f.role() == "AXTextField") {
            field.perform("AXCancel");
        }
        return Ok(unverified(merged(
            o,
            json!({"after": name_of_track(main, index).unwrap_or_else(|| "?".into()),
                "keyboard_focus_seen": last_seen, "focus_trail": trail,
                "hint": "the name field of the track header did not open: nothing renamed"}),
        )));
    }
    let mut after = old_name.to_string();
    for _ in 0..15 {
        pause(100);
        if let Some(read) = name_of_track(main, index) {
            after = read;
        }
        if after == new_name {
            break;
        }
    }
    let o = merged(o, json!({"after": after}));
    Ok(if after == new_name {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": format!("track {index} reads '{after}' after the rename")}),
        ))
    })
}

struct NameField<'a> {
    app: &'a Element,
    main: &'a Element,
    index: usize,
    trail: Vec<String>,
    last_seen: String,
}

impl NameField<'_> {
    fn note(&mut self, step: String) {
        let focus = focus_now(self.app).unwrap_or_else(|| "none".into());
        self.trail.push(format!("{step}: {focus}"));
    }

    /// Returns the frame of the header, read before the field exists.
    fn open(
        &mut self,
        attempt: usize,
        hidden: &mut Option<String>,
    ) -> Result<Option<Rect>, String> {
        if !app::focus(self.app) {
            return Err("Logic could not be brought to the front".into());
        }
        pause(300);
        // Rename Track acts on the track that has the keyboard: a bottom panel that holds it is hidden for a moment.
        self.note(format!("attempt {attempt} start"));
        let hid = focus::focus_tracks_area(self.app, self.main).1;
        self.note(format!(
            "after Tracks area (hid {})",
            hid.as_deref().unwrap_or("nothing")
        ));
        if hid.is_some() {
            *hidden = hid;
        }
        let header_ok = focus::focus_track_header(self.main, self.index);
        self.note(format!("after header focus ({header_ok})"));
        if !header_ok {
            return Err(format!(
                "the keyboard focus could not be given to the header of track {}: nothing renamed",
                self.index
            ));
        }
        let header = header_of(self.main, self.index).map(|h| h.frame());
        let refused =
            menu_bar::press_menu_path_without_refocus(self.app, &["Track", "Rename Track"]);
        self.note(format!(
            "after menu ({})",
            refused.as_deref().unwrap_or("pressed")
        ));
        match refused {
            None => Ok(header),
            Some(why) if why == menu_bar::REALLY_DISABLED => Err("'Track > Rename Track' is disabled (the Tracks area may not have the keyboard focus)".into()),
            Some(why) => Err(why),
        }
    }

    fn write(&mut self, new_name: &str, header: Option<Rect>) -> bool {
        for _ in 0..15 {
            pause(100);
            if let Some(seen) = focus_now(self.app) {
                self.last_seen = seen;
            }
            let Some(field) = focused(self.app).filter(|f| f.role() == "AXTextField") else {
                continue;
            };
            let settable = field.is_settable("AXValue");
            let place = field.frame();
            let note = format!(
                "field '{}' y={} h={} settable={settable} in '{}'",
                field.description(),
                place.y as i64,
                place.height as i64,
                parent_description(&field)
            );
            if self.trail.last() != Some(&note) {
                self.trail.push(note);
            }
            if !settable || !self.is_ours(&field, place, header) {
                continue;
            }
            field.set_text("AXValue", new_name);
            for _ in 0..5 {
                pause(80);
                if field.value() == new_name {
                    break;
                }
            }
            field.perform("AXConfirm");
            return true;
        }
        false
    }

    /// The field must belong to THIS track: inside its header, or at its height in the group of headers, where Logic puts it.
    /// No walk through the headers while the field is open: it makes its position zero.
    fn is_ours(&self, field: &Element, place: Rect, header: Option<Rect>) -> bool {
        let middle = place.y + place.height / 2.0;
        let mut owner = field.parent();
        for _ in 0..4 {
            let Some(node) = owner else { return false };
            let description = node.description();
            if tracks::track_index(&description) == Some(self.index) {
                return true;
            }
            if description == "Tracks header" {
                return header.is_some_and(|f| middle >= f.y && middle <= f.y + f.height);
            }
            owner = node.parent();
        }
        false
    }
}
