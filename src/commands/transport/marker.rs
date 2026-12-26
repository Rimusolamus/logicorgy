//! marker: the project's markers, read and changed through the Marker List window and the ruler.

use crate::logic::control_bar::{playhead_parts, Playhead};
use crate::logic::focus::{focus_now, focus_selected_header, focus_tracks_area, reshow_panel};
use crate::logic::lists::{
    all_read, delete_row, list_row, list_rows, list_window, note_unread, position_parts,
    slider_cells, step_list_value, undrawn_count, ListRow, LIST_MOVE_LIMIT,
};
use crate::logic::menu_bar::{press_bar_item, press_bar_item_fresh, REALLY_DISABLED};
use crate::logic::mouse::MouseGesture;
use crate::logic::own_windows::close_window;
use crate::logic::{app, control_bar, front, mouse, targets, timeline};
use crate::macos::ax::{Element, Point};
use crate::macos::presence;
use crate::macos::system::{pause, wait_for};
use crate::shared::clock::tenths;
use crate::shared::params;
use crate::shared::params::action_name;
use crate::shared::reply::{base, fail, hinted, needs_confirmation, ok, put, Object, Outcome};
use crate::shared::text::spaced;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::time::Instant;

const CREATE: [&str; 2] = ["Navigate", "Create Marker"];
const DELETE: [&str; 2] = ["Navigate", "Delete Marker at Playhead Position"];
const LONGEST_NAME: usize = 120;

#[derive(Clone)]
pub struct MarkerInfo {
    pub row: Element,
    /// Its row in the Marker List, from 1.
    pub number: i64,
    /// Bar, beat, division, tick.
    pub position: Vec<i64>,
    pub name: String,
    pub length: String,
}

impl MarkerInfo {
    fn bar(&self) -> i64 {
        self.position.first().copied().unwrap_or(0)
    }
}

fn marker_info(number: i64, r: ListRow) -> Option<MarkerInfo> {
    let mut described = r.cells.into_iter().filter(|c| !c.is_empty());
    let (position, name) = (described.next()?, described.next()?);
    Some(MarkerInfo {
        row: r.element,
        number,
        position: position_parts(&position),
        name,
        length: described.next().unwrap_or_default(),
    })
}

fn markers(window: &Element) -> Vec<MarkerInfo> {
    list_rows(window)
        .into_iter()
        .zip(1..)
        .filter_map(|(r, number)| marker_info(number, r))
        .collect()
}

pub fn marker_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let action = action_name(p);
    if !["list", "create", "rename", "move", "delete", "goto"].contains(&action.as_str()) {
        return Err(fail("invalid_params", "marker action: list (default) | create {bar?, name?} | rename {marker, to} | move {marker, to_bar} | delete {marker} | goto {marker}; marker = its exact name, or number: n (row in the Marker List), or bar: n; create / rename / move / delete need confirmed: true"));
    }
    if !["list", "goto"].contains(&action.as_str()) && !params::confirmed(p) {
        return Err(needs_confirmation(format!(
            "marker {action} changes the project: call again with confirmed: true"
        )));
    }
    // The Marker List is the only reliable reading of the markers: opened if needed, closed if we opened it.
    let find_list = || list_window(app, " - Marker List");
    let already_open = find_list();
    let opened_by_us = already_open.is_none();
    let list = match already_open {
        Some(list) => list,
        None => {
            if let Some(why) = press_bar_item(app, &["Navigate", "Open Marker List"]) {
                return Err(fail("menu_failed", why));
            }
            wait_for(30, 100, find_list)
                .ok_or_else(|| fail("window_not_found", "the Marker List window did not open"))?
        }
    };
    let session = Session {
        app,
        main,
        list,
        playhead: Playhead::read(main),
        hidden: RefCell::new(None),
    };
    let mut o = base("marker");
    put(&mut o, "action", action.as_str());
    let unread = undrawn_count(&list_rows(&session.list));
    let result = match action.as_str() {
        "list" => {
            let all = session.listing();
            note_unread(&mut o, unread);
            put(&mut o, "count", all.len());
            put(&mut o, "markers", all);
            Ok(ok(o))
        }
        _ if unread > 0 => all_read(unread).map(|()| ok(o)),
        "goto" => session.goto(p, o),
        "create" => match p.get("markers").and_then(Value::as_array) {
            Some(many) => session.create_many(many, o),
            None => session.create(p, o),
        },
        "rename" => session.rename_command(p, o),
        "move" => session.move_command(p, o),
        _ => session.delete(p, o),
    };
    reshow_panel(session.hidden.borrow().as_deref(), main);
    if opened_by_us {
        close_window(&session.list);
    }
    result
}

fn pick<'a>(all: &'a [MarkerInfo], p: &Object) -> Result<&'a MarkerInfo, String> {
    if let Some(n) = params::int(p, &["number"]) {
        return all
            .iter()
            .find(|m| m.number == n)
            .ok_or_else(|| format!("no marker number {n}"));
    }
    let only = |hits: Vec<&'a MarkerInfo>, problem: String| match hits[..] {
        [one] => Ok(one),
        _ => Err(problem),
    };
    if let Some(b) = params::int(p, &["bar"]) {
        let hits: Vec<_> = all
            .iter()
            .filter(|m| m.position.first() == Some(&b))
            .collect();
        let problem = format!("{} markers start in bar {b}", hits.len());
        return only(hits, problem);
    }
    let name = params::text(p, &["marker", "name"]);
    if name.is_empty() {
        return Err("give marker (exact name), number or bar".into());
    }
    let hits: Vec<_> = all.iter().filter(|m| m.name == name).collect();
    let advice = if hits.len() > 1 {
        ": use number or bar"
    } else {
        ""
    };
    let problem = format!("{} markers are named '{name}'{advice}", hits.len());
    only(hits, problem)
}

/// Bar and beat where the playhead is INSIDE the marker: its start when it falls on a beat; otherwise the first whole beat
/// after it, if that comes before the next marker (without this the marker before it was renamed).
fn inside_points(m: &MarkerInfo, all: &[MarkerInfo]) -> Vec<(i64, i64)> {
    let [bar, beat, division, tick] = m.position[..] else {
        return Vec::new();
    };
    if (division, tick) == (1, 1) {
        return vec![(bar, beat)];
    }
    let next = all.iter().find(|n| n.number == m.number + 1);
    [[bar, beat + 1, 1, 1], [bar + 1, 1, 1, 1]]
        .iter()
        .filter(|c| next.is_none_or(|n| c[..] < n.position[..]))
        .map(|c| (c[0], c[1]))
        .collect()
}

/// The marker present now at a position that had none, when the list grew by exactly one.
fn new_marker(before: &[MarkerInfo], now: Vec<MarkerInfo>) -> Option<MarkerInfo> {
    if now.len() != before.len() + 1 {
        return None;
    }
    now.into_iter()
        .find(|n| before.iter().all(|b| b.position != n.position))
}

struct Renaming {
    /// `None` = the intended marker, and only it, has the new name.
    problem: Option<String>,
    changes: Vec<String>,
}

/// Compares the WHOLE list before and after: only the marker `number` may have changed its name.
fn judge_renaming(
    before: &[MarkerInfo],
    after: &[MarkerInfo],
    target: &MarkerInfo,
    new_name: &str,
    failure: Option<String>,
) -> Renaming {
    let mut changes = Vec::new();
    let mut renamed = target.name == new_name;
    let mut other_changed = after.len() != before.len();
    for (b, a) in before.iter().zip(after) {
        if b.name == a.name && b.position == a.position {
            continue;
        }
        changes.push(format!(
            "{} '{}' → {} '{}'",
            spaced(&b.position),
            b.name,
            spaced(&a.position),
            a.name
        ));
        if b.number == target.number && b.position == a.position {
            renamed = a.name == new_name;
        } else {
            other_changed = true;
        }
    }
    let problem = if other_changed {
        Some("ANOTHER marker changed (see changes): the playhead was not inside the intended marker. Use undo {activate: true} to go back.".into())
    } else {
        failure
            .or_else(|| (!renamed).then(|| "the Marker List did not read back the new name".into()))
    };
    Renaming { problem, changes }
}

enum FieldError {
    /// Rename Marker is greyed out or opened no field: the Tracks area does not have the keyboard.
    NoField,
    Other(String),
}

struct Session<'a> {
    app: &'a Element,
    main: &'a Element,
    list: Element,
    playhead: Playhead<'a>,
    hidden: RefCell<Option<String>>,
}

impl Session<'_> {
    fn markers(&self) -> Vec<MarkerInfo> {
        markers(&self.list)
    }

    fn listing(&self) -> Vec<Value> {
        self.markers()
            .iter()
            .map(|m| {
                json!({
                    "number": m.number,
                    "bar": m.bar(),
                    "position": spaced(&m.position),
                    "name": m.name,
                    "length": m.length,
                })
            })
            .collect()
    }

    fn target(&self, p: &Object) -> Outcome<MarkerInfo> {
        pick(&self.markers(), p)
            .cloned()
            .map_err(|problem| fail("marker_not_found", problem))
    }

    fn name_at(&self, position: &[i64]) -> String {
        self.markers()
            .into_iter()
            .find(|m| m.position == position)
            .map(|m| m.name)
            .unwrap_or_default()
    }

    /// "Navigate > Rename Marker" opens a text field in the ruler, writable without a keystroke. It closes as soon as
    /// Logic leaves the front, so it is all done in one go.
    fn write_name(&self, name: &str) -> Result<(), FieldError> {
        let app = self.app;
        let already_front = app.flag("AXFrontmost") == Some(true);
        if !app::focus(app) {
            return Err(FieldError::Other(
                "Logic could not be brought to the front".into(),
            ));
        }
        if !already_front {
            pause(300);
        }
        match press_bar_item_fresh(app, &["Navigate", "Rename Marker"], false) {
            None => {}
            Some(why) if why == REALLY_DISABLED => return Err(FieldError::NoField),
            Some(why) => return Err(FieldError::Other(why)),
        }
        let field = wait_for(12, 100, || {
            app.element("AXFocusedUIElement").filter(|f| {
                f.role() == "AXTextField"
                    && f.is_settable("AXValue")
                    && f.parent()
                        .is_some_and(|p| p.description() == "Tracks time ruler")
            })
        })
        .ok_or(FieldError::NoField)?;
        field.set_text("AXValue", name);
        // The field can read back empty although the text was taken: the Marker List tells.
        wait_for(5, 80, || (field.value() == name).then_some(()));
        let named = || self.markers().iter().filter(|m| m.name == name).count();
        let before = named();
        field.perform("AXConfirm");
        wait_for(10, 50, || (named() > before).then_some(()));
        Ok(())
    }

    /// Renames the marker under the playhead. `keep_front`: in a series Logic stays in front, the caller gives it back.
    fn rename_at_playhead(
        &self,
        name: &str,
        (bar, beat): (i64, i64),
        keep_front: bool,
    ) -> Option<String> {
        if presence::user_busy(45.0) {
            return Some(
                "the user is typing or clicking: Logic is not brought to the front now".into(),
            );
        }
        let pid = self.app.pid().unwrap_or(0);
        let previous = front::active_pid(self.app, pid);
        let result = self.rename_with_focus(name, bar, beat);
        if !keep_front {
            front::give_front_back(previous, pid);
        }
        match result {
            Ok(()) => None,
            Err(FieldError::Other(why)) => Some(why),
            Err(FieldError::NoField) => Some("the marker name field did not appear in the ruler, even after giving the Tracks area the keyboard focus".into()),
        }
    }

    fn rename_with_focus(&self, name: &str, bar: i64, beat: i64) -> Result<(), FieldError> {
        let mut result = self.write_name(name);
        // The keyboard was in the bottom panel, or in the Marker List this command opened.
        if matches!(result, Err(FieldError::NoField)) && focus_selected_header(self.app, self.main)
        {
            result = self.write_name(name);
        }
        if matches!(result, Err(FieldError::NoField)) {
            let (focused, hidden) = focus_tracks_area(self.app, self.main);
            let retry = focused || hidden.is_some();
            if hidden.is_some() {
                *self.hidden.borrow_mut() = hidden;
            }
            if retry {
                result = self.write_name(name);
            }
        }
        if matches!(result, Err(FieldError::NoField)) {
            self.click_ruler(bar, beat).map_err(FieldError::Other)?;
            result = self.write_name(name);
        }
        result
    }

    /// A verified click low in the ruler, inside the marker, gives the keyboard to the Tracks area and moves the playhead.
    fn click_ruler(&self, bar: i64, beat: i64) -> Result<(), String> {
        const INACTIVE: &str =
            "the Tracks area does not have the keyboard focus (Rename Marker is inactive) and the ruler";
        let ruler = targets::mouse_targets(self.app, self.main, "ruler", "")
            .into_iter()
            .next();
        let Some((ruler, (bar_one_x, per_bar))) = ruler.zip(timeline::timeline_scale(self.main))
        else {
            let holder = focus_now(self.app).unwrap_or_else(|| "nothing".into());
            return Err(format!(
                "{INACTIVE} could not be measured to click in it; the keyboard is in {holder}"
            ));
        };
        let frame = ruler.frame();
        // Just after the chosen point; 4/4 is assumed for the beat, and reading the list again catches a mistake.
        let offset = (bar - 1) as f64 + (beat - 1) as f64 / 4.0 + 0.04;
        let click = Point {
            x: bar_one_x + offset * per_bar,
            y: frame.y + frame.height * 0.8,
        };
        match mouse::verified_mouse(self.app, &ruler, frame, click, MouseGesture::Click, false) {
            None => Ok(()),
            Some(refusal) => Err(format!(
                "{INACTIVE} click that gives it was refused: {}",
                refusal
                    .body
                    .get("hint")
                    .and_then(Value::as_str)
                    .unwrap_or("")
            )),
        }
    }

    /// `in_series`: the playhead and the front app are put back by the caller, at the end.
    fn rename(&self, m: &MarkerInfo, name: &str, in_series: bool) -> Renaming {
        let before = self.markers();
        let here = playhead_parts(self.main);
        let reached = inside_points(m, &before).into_iter().find(|(bar, beat)| {
            in_series && here == [*bar, *beat] || control_bar::goto_bar(self.main, *bar, *beat).0
        });
        let restore = || {
            if !in_series {
                self.playhead.restore();
            }
        };
        let Some(point) = reached else {
            restore();
            return Renaming {
                problem: Some("the playhead could not be placed inside that marker (it starts between two beats and the next marker follows too closely): move it onto a bar first".into()),
                changes: Vec::new(),
            };
        };
        let failure = self.rename_at_playhead(name, point, in_series);
        restore();
        judge_renaming(&before, &self.markers(), m, name, failure)
    }

    fn goto(&self, p: &Object, mut o: Object) -> Outcome {
        let m = self.target(p)?;
        let Some(bar) = m.position.first() else {
            return Err(fail("marker_not_found", ""));
        };
        let beat = m.position.get(1).copied().unwrap_or(1);
        let (reached, position) = control_bar::goto_bar(self.main, *bar, beat);
        put(&mut o, "marker", m.name);
        put(&mut o, "position", position);
        if reached {
            Ok(ok(o))
        } else {
            Ok(hinted(o, "the playhead did not read back at the marker"))
        }
    }

    fn create_many(&self, many: &[Value], mut o: Object) -> Outcome {
        let wanted = read_series(many)?;
        let pid = self.app.pid().unwrap_or(0);
        let previous = front::active_pid(self.app, pid);
        let start = Instant::now();
        let mut report: Vec<Value> = Vec::new();
        let mut all_good = true;
        for (bar, name) in &wanted {
            let mut entry = Object::new();
            put(&mut entry, "bar", *bar);
            let result = self.create_one(*bar, name, &mut entry);
            if let Err(why) = &result {
                put(&mut entry, "failed", why.as_str());
            } else if !entry.contains_key("skipped") {
                put(&mut entry, "at", tenths(start));
            }
            report.push(entry.into());
            if result.is_err() {
                all_good = false;
                break;
            }
        }
        front::give_front_back(previous, pid);
        self.playhead.restore();
        put(&mut o, "created", report);
        put(&mut o, "markers", self.listing());
        if all_good {
            Ok(ok(o))
        } else {
            Ok(hinted(
                o,
                "the run stopped at the first marker that failed: the ones before it are in place",
            ))
        }
    }

    fn create_one(&self, bar: i64, name: &str, entry: &mut Object) -> Result<(), String> {
        let before = self.markers();
        if before.iter().any(|m| m.position == [bar, 1, 1, 1]) {
            put(entry, "name", name);
            put(entry, "skipped", "a marker already starts at this bar");
            return Ok(());
        }
        let (reached, position) = control_bar::goto_bar(self.main, bar, 1);
        if !reached {
            return Err(control_bar::not_reached(bar, &position));
        }
        if let Some(why) = press_bar_item(self.app, &CREATE) {
            return Err(why);
        }
        let made = wait_for(50, 60, || new_marker(&before, self.markers()))
            .ok_or("no new marker appeared in the Marker List")?;
        put(entry, "bar", made.bar());
        put(entry, "name", made.name.as_str());
        if name.is_empty() {
            return Ok(());
        }
        let renaming = self.rename(&made, name, true);
        put(entry, "name", self.name_at(&made.position));
        match renaming.problem {
            None => Ok(()),
            Some(hint) => Err(format!("created but not renamed: {hint}")),
        }
    }

    fn create(&self, p: &Object, mut o: Object) -> Outcome {
        let before = self.markers();
        let name = params::text(p, &["name"]);
        check_length(&name)?;
        if p.contains_key("bar") {
            let bar =
                bar_of(p, "bar").ok_or_else(|| fail("invalid_params", "bar must be 1..9999"))?;
            if before.iter().any(|m| m.position == [bar, 1, 1, 1]) {
                return Err(fail(
                    "marker_exists",
                    format!("a marker already starts at bar {bar}: use rename or move"),
                ));
            }
            let (reached, position) = control_bar::goto_bar(self.main, bar, 1);
            if !reached {
                self.playhead.restore();
                return Err(fail(
                    "goto_failed",
                    control_bar::not_reached(bar, &position),
                ));
            }
        } else if !self.playhead.is_known() {
            return Err(fail(
                "position_unreadable",
                "the playhead position is not readable: give bar",
            ));
        }
        if let Some(why) = press_bar_item(self.app, &CREATE) {
            self.playhead.restore();
            return Err(fail("menu_failed", why));
        }
        // Logic rounds a new marker to the nearest bar: it is the row whose position did not exist.
        let Some(m) = wait_for(20, 150, || new_marker(&before, self.markers())) else {
            self.playhead.restore();
            put(&mut o, "markers", self.listing());
            return Ok(hinted(o, "no new marker appeared in the Marker List (one may already start at the nearest bar)"));
        };
        put(&mut o, "bar", m.bar());
        put(&mut o, "position", spaced(&m.position));
        put(&mut o, "name", m.name.as_str());
        if params::int(p, &["bar"]).is_some_and(|b| b != m.bar()) {
            put(
                &mut o,
                "note",
                format!("Logic rounded the marker to bar {}", m.bar()),
            );
        }
        let mut problem = None;
        if name.is_empty() {
            self.playhead.restore();
        } else {
            let renaming = self.rename(&m, &name, false);
            put(&mut o, "name", self.name_at(&m.position));
            if !renaming.changes.is_empty() {
                put(&mut o, "changes", renaming.changes);
            }
            problem = renaming.problem;
        }
        put(&mut o, "markers", self.listing());
        match problem {
            None => Ok(ok(o)),
            Some(hint) => Ok(hinted(
                o,
                format!("the marker was created but not renamed: {hint}"),
            )),
        }
    }

    fn rename_command(&self, p: &Object, mut o: Object) -> Outcome {
        let name = params::text(p, &["to", "new_name"]);
        if name.is_empty() || name.chars().count() > LONGEST_NAME {
            return Err(fail(
                "invalid_params",
                "rename requires to: '<new name>' (1 to 120 characters)",
            ));
        }
        let m = self.target(p)?;
        put(&mut o, "before", m.name.as_str());
        let renaming = self.rename(&m, &name, false);
        put(&mut o, "after", self.name_at(&m.position));
        if !renaming.changes.is_empty() {
            put(&mut o, "changes", renaming.changes);
        }
        match renaming.problem {
            None => Ok(ok(o)),
            Some(hint) => Ok(hinted(o, hint)),
        }
    }

    fn move_command(&self, p: &Object, mut o: Object) -> Outcome {
        let to_bar = bar_of(p, "to_bar")
            .ok_or_else(|| fail("invalid_params", "move requires to_bar: 1..9999"))?;
        let m = self.target(p)?;
        let from_bar = m.bar();
        if (to_bar - from_bar).abs() > LIST_MOVE_LIMIT {
            return Err(fail("invalid_params", format!("a marker moves at most {LIST_MOVE_LIMIT} bars per call (one step per write): move it in several calls")));
        }
        // No other marker on the way: the order of the rows does not change, so the row is followed by its rank (default
        // names "Marker N" are renumbered when the order changes).
        let before = self.markers();
        let way = from_bar.min(to_bar)..=from_bar.max(to_bar);
        if let Some(blocker) = before
            .iter()
            .find(|b| b.number != m.number && way.contains(&b.bar()))
        {
            return Err(fail("marker_in_the_way", format!("marker '{}' at {} is on the way between bar {from_bar} and bar {to_bar}: move or delete it first", blocker.name, spaced(&blocker.position))));
        }
        let index = (m.number - 1) as usize;
        put(&mut o, "marker", m.name.as_str());
        put(&mut o, "before", spaced(&m.position));
        let reached = step_list_value(to_bar, LIST_MOVE_LIMIT + 8, 90.0, &|| {
            let row = list_row(&self.list, index)?;
            let slider = slider_cells(&row.element)
                .into_iter()
                .next()?
                .into_iter()
                .next()?;
            Some((slider, marker_info(m.number, row)?.bar()))
        });
        let after = self.markers();
        put(
            &mut o,
            "after",
            after
                .get(index)
                .map(|m| spaced(&m.position))
                .unwrap_or_default(),
        );
        let others_same = after.len() == before.len()
            && before
                .iter()
                .zip(&after)
                .all(|(b, a)| b.number == m.number || b.position == a.position && b.name == a.name);
        let problem = if reached != Some(to_bar) {
            format!(
                "the marker stopped at bar {}",
                reached.map_or("?".into(), |b| b.to_string())
            )
        } else if !others_same {
            "another marker changed: compare with the list".into()
        } else {
            return Ok(ok(o));
        };
        put(&mut o, "markers", self.listing());
        Ok(hinted(o, problem))
    }

    fn delete(&self, p: &Object, mut o: Object) -> Outcome {
        let m = self.target(p)?;
        let before = self.markers();
        put(&mut o, "marker", m.name.as_str());
        put(&mut o, "position", spaced(&m.position));
        let shorter = || (self.markers().len() < before.len()).then_some(());
        let mut problem = None;
        // Logic 13.0.1 accepts the row's Delete action and does nothing: the menu is used then.
        if !(delete_row(&m.row) && wait_for(8, 100, shorter).is_some()) {
            problem = self.delete_at_playhead(&m, &before);
            if problem.is_none() {
                wait_for(20, 100, shorter);
            }
            put(&mut o, "via", DELETE.join(" > "));
        }
        let left: Vec<_> = self.markers().into_iter().map(|m| m.position).collect();
        let wanted: Vec<_> = before
            .iter()
            .filter(|b| b.number != m.number)
            .map(|b| b.position.clone())
            .collect();
        put(&mut o, "markers", self.listing());
        if left == wanted {
            return Ok(ok(o));
        }
        let hint = problem.unwrap_or_else(|| {
            if left.len() == before.len() {
                "the Marker List did not lose one row".into()
            } else {
                "the Marker List is not the former one without this marker: compare, and use undo if another marker went".into()
            }
        });
        Ok(hinted(o, hint))
    }

    fn delete_at_playhead(&self, m: &MarkerInfo, before: &[MarkerInfo]) -> Option<String> {
        let reached = inside_points(m, before)
            .into_iter()
            .any(|(bar, beat)| control_bar::goto_bar(self.main, bar, beat).0);
        let problem = if reached {
            press_bar_item_fresh(self.app, &DELETE, false)
        } else {
            Some("the playhead could not be placed inside that marker: nothing was deleted".into())
        };
        pause(300);
        self.playhead.restore();
        problem
    }
}

fn bar_of(p: &Object, key: &str) -> Option<i64> {
    params::int(p, &[key]).filter(|b| (1..=9999).contains(b))
}

fn check_length(name: &str) -> Outcome<()> {
    if name.chars().count() <= LONGEST_NAME {
        return Ok(());
    }
    Err(fail(
        "invalid_params",
        "name must be at most 120 characters",
    ))
}

fn read_series(many: &[Value]) -> Outcome<Vec<(i64, String)>> {
    if !(1..=64).contains(&many.len()) {
        return Err(fail(
            "invalid_params",
            "markers must list 1 to 64 items like {bar: 9, name: 'Verse'}",
        ));
    }
    many.iter()
        .map(|item| {
            let fields = item.as_object();
            let bar = fields.and_then(|f| bar_of(f, "bar")).ok_or_else(|| {
                fail(
                    "invalid_params",
                    "each marker needs bar: 1..9999 (and name)",
                )
            })?;
            let name = fields
                .map(|f| params::text(f, &["name"]))
                .unwrap_or_default();
            check_length(&name)?;
            Ok((bar, name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(number: i64, position: &[i64], name: &str) -> MarkerInfo {
        MarkerInfo {
            row: Element::application(std::process::id() as i32),
            number,
            position: position.to_vec(),
            name: name.into(),
            length: String::new(),
        }
    }

    #[test]
    fn a_marker_is_picked_only_when_it_is_the_only_one() {
        let all = [
            marker(1, &[1, 1, 1, 1], "Intro"),
            marker(2, &[5, 1, 1, 1], "Verse"),
            marker(3, &[9, 1, 1, 1], "Verse"),
        ];
        let find = |v: Value| pick(&all, v.as_object().unwrap()).map(|m| m.number);
        assert_eq!(find(json!({"marker": "Intro"})), Ok(1));
        assert_eq!(find(json!({"bar": 9})), Ok(3));
        assert_eq!(find(json!({"number": 2})), Ok(2));
        assert_eq!(
            find(json!({"marker": "Verse"})),
            Err("2 markers are named 'Verse': use number or bar".into())
        );
        assert_eq!(
            find(json!({"bar": 2})),
            Err("0 markers start in bar 2".into())
        );
        assert!(find(json!({})).is_err());
    }

    #[test]
    fn the_playhead_goes_inside_the_marker() {
        let off = marker(1, &[4, 2, 3, 1], "a");
        assert_eq!(
            inside_points(&off, std::slice::from_ref(&off)),
            [(4, 3), (5, 1)]
        );
        let near = marker(2, &[4, 3, 1, 1], "b");
        assert!(inside_points(&off, &[off.clone(), near.clone()]).is_empty());
        assert_eq!(inside_points(&near, &[off, near.clone()]), [(4, 3)]);
    }

    #[test]
    fn a_renaming_that_touches_another_marker_is_not_a_success() {
        let before = [marker(1, &[1, 1, 1, 1], "a"), marker(2, &[5, 1, 1, 1], "b")];
        let judge = |after: &[MarkerInfo]| judge_renaming(&before, after, &before[1], "new", None);
        let good = judge(&[before[0].clone(), marker(2, &[5, 1, 1, 1], "new")]);
        assert_eq!(good.problem, None);
        assert_eq!(good.changes, ["5 1 1 1 'b' → 5 1 1 1 'new'"]);
        assert!(judge(&[marker(1, &[1, 1, 1, 1], "new"), before[1].clone()])
            .problem
            .unwrap()
            .starts_with("ANOTHER"));
        assert!(judge(&before).problem.is_some());
    }

    #[test]
    fn a_series_is_checked_first() {
        let read = |v: Value| read_series(v.as_array().unwrap()).ok();
        assert_eq!(
            read(json!([{"bar": 9, "name": "Verse"}])),
            Some(vec![(9, "Verse".into())])
        );
        assert_eq!(read(json!([])), None);
        assert_eq!(read(json!([{"name": "Verse"}])), None);
        assert_eq!(read(json!([{"bar": 1, "name": "x".repeat(121)}])), None);
    }
}
