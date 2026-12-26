//! Checked mouse gestures.
//!
//! A real click acts on whatever lies under the pointer at that instant, not on the element aimed at (a region hidden
//! under the ruler: the drag moved the cycle). So the target is always a named element, the point must be on a display
//! with the target really under it, and the user must be idle.

use crate::logic::app;
use crate::logic::front::{active_pid, FrontGuard};
use crate::logic::targets::tracks_scroll_area;
use crate::macos::ax::{Element, Point, Rect};
use crate::macos::input::MouseEvent;
use crate::macos::presence::idle;
use crate::macos::screen::{
    ancestors, contains, element_at, inset, is_same_or_descendant, point_on_screen,
};
use crate::macos::system::pause;
use crate::macos::{input, presence};
use crate::shared::reply::{fail, Outcome, Reply};
use crate::shared::{journal, places};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

pub fn safe_px(v: f64) -> i64 {
    if v.is_finite() {
        v.clamp(-1_000_000.0, 1_000_000.0) as i64
    } else {
        0
    }
}

pub fn px(r: &Rect) -> Value {
    json!([r.x, r.y, r.width, r.height].map(safe_px))
}

/// Where a drag may end: the visible part of the target's scroll area, without its edges, near which Logic scrolls by
/// itself. Else its window.
fn drop_zone(target: &Element) -> Option<Rect> {
    let above = ancestors(target).find_map(|e| match e.role().as_str() {
        "AXScrollArea" => Some(inset(e.frame(), 24.0, 2.0)),
        "AXWindow" => Some(inset(e.frame(), 8.0, 8.0)),
        _ => None,
    });
    above.or_else(|| {
        // Since Logic 13.0.1 the lane of a track gives no parent: its scroll area is looked for from the window down.
        if !["AXLayoutItem", "AXLayoutArea"].contains(&target.role().as_str()) {
            return None;
        }
        Some(inset(
            tracks_scroll_area("Tracks contents")?.frame(),
            24.0,
            2.0,
        ))
    })
}

/// One mouse gesture at a time, between calls and between servers. Released when the file is dropped.
fn gesture_lock() -> Option<File> {
    const O_NOFOLLOW: i32 = 0x0100;
    const LOCK_EXCLUSIVE_NOW: i32 = 2 | 4;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(places::gesture_lock())
        .ok()?;
    (unsafe { flock(file.as_raw_fd(), LOCK_EXCLUSIVE_NOW) } == 0).then_some(file)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MouseGesture {
    Click,
    DoubleClick,
    Drag(Point),
}

/// `None` = done, else the refusal.
///
/// The CALLER first waits for calm (`presence::user_is_busy`), THEN measures the target: nothing here waits for long,
/// so that the measure stays true. `exact`: the target ITSELF must be under the pointer, not one of its children (a
/// click on a track header must never fall on its Mute button).
pub fn verified_mouse(
    app: &Element,
    target: &Element,
    frame: Rect,
    start: Point,
    gesture: MouseGesture,
    exact: bool,
) -> Option<Reply> {
    gesture_or_refusal(app, target, frame, start, gesture, exact).err()
}

fn near(a: Point, b: Point, tolerance: f64) -> bool {
    (a.x - b.x).abs() <= tolerance && (a.y - b.y).abs() <= tolerance
}

pub fn gesture_or_refusal(
    app: &Element,
    target: &Element,
    frame: Rect,
    start: Point,
    gesture: MouseGesture,
    exact: bool,
) -> Outcome<()> {
    const BUSY: &str = "the user is typing, holding a key or a button, or moving the mouse: no gesture is made and Logic is not brought to the front. Try again in a moment.";
    let logic_pid = app
        .pid()
        .ok_or_else(|| fail("logic_not_running", "Logic's process id is not readable"))?;
    let dest = match gesture {
        MouseGesture::Drag(to) => Some(to),
        _ => None,
    };
    let finite = |at: Point| at.x.is_finite() && at.y.is_finite();
    if !finite(start) || !dest.is_none_or(finite) {
        return Err(fail(
            "invalid_params",
            "the gesture coordinates are not finite numbers",
        ));
    }
    let shown = |at: Point| format!("({}, {})", safe_px(at.x), safe_px(at.y));
    if !point_on_screen(start) {
        return Err(fail("target_off_screen", format!("the point to grab {} is not on a screen: the Logic window is partly outside the display, or the target is scrolled out of view", shown(start))));
    }
    if let Some(to) = dest {
        if !point_on_screen(to) {
            return Err(fail(
                "destination_off_screen",
                format!(
                    "the drop point {} is not on a screen: scroll or zoom the Tracks area first",
                    shown(to)
                ),
            ));
        }
        let zone = drop_zone(target);
        if !zone.as_ref().is_some_and(|zone| contains(zone, to)) {
            let area = zone.map_or("not readable".to_string(), |z| px(&z).to_string());
            return Err(fail("destination_out_of_area", format!("the drop point {} is outside the visible area that holds the target (x, y, width, height: {area}), or too close to its edge (Logic scrolls by itself there): scroll or zoom first, or make a shorter move", shown(to))));
        }
    }
    if presence::seconds_since_key() < 3.0 || !idle(0.6) {
        return Err(fail("user_busy", BUSY));
    }
    let _lock = gesture_lock().ok_or_else(|| fail("busy", "another mouse gesture of this tool is in progress (this session or another one): try again in a moment"))?;
    let previous = active_pid(app, logic_pid);
    journal::debug(&format!(
        "start: previous={previous:?} logic={logic_pid} start={start:?} dest={dest:?}"
    ));
    let mut front = FrontGuard::new(previous, logic_pid);
    front.arm();
    if !app::focus(app) {
        return Err(fail(
            "focus_failed",
            "Logic could not be brought to the front",
        ));
    }
    pause(350);
    let now = target.frame();
    let still = [
        now.x - frame.x,
        now.y - frame.y,
        now.width - frame.width,
        now.height - frame.height,
    ]
    .iter()
    .all(|d| d.abs() <= 1.5);
    if !still {
        return Err(fail("target_moved", "the target moved or changed size since it was measured (zoom, scroll): nothing done. Try again."));
    }
    let hit = element_at(start)
        .ok_or_else(|| fail("target_covered", "nothing readable under the point to grab"))?;
    let in_logic = hit.pid() == Some(logic_pid);
    // Logic 13 answers with the list of headers for an empty part of a track header: no control is under the point then.
    let reached = if exact {
        hit == *target || target.parent().as_ref() == Some(&hit) && contains(&now, start)
    } else {
        is_same_or_descendant(&hit, target)
    };
    if !in_logic || !reached {
        let [role, description, title] = hit.texts(["AXRole", "AXDescription", "AXTitle"]);
        let whose = if in_logic { "" } else { " of another app" };
        return Err(fail("target_covered", format!("the element under the pointer is not the target but {role} '{description}{title}'{whose}: the target is hidden (scrolled under the ruler, covered by a window): nothing done")));
    }
    if let Some(to) = dest {
        if element_at(to).and_then(|e| e.pid()) != Some(logic_pid) {
            return Err(fail(
                "destination_covered",
                "the drop point is covered by another app's window: nothing done",
            ));
        }
    }
    if !idle(0.6) {
        return Err(fail("user_busy", BUSY));
    }
    let before = input::pointer().unwrap_or(start);
    let pointer = || {
        input::pointer().unwrap_or(Point {
            x: -9999.0,
            y: -9999.0,
        })
    };
    let post = |kind, at, clicks| input::post_mouse(kind, at, clicks, Point::default());
    post(MouseEvent::Moved, start, 1);
    pause(150);
    if !near(pointer(), start, 12.0) {
        return Err(fail("user_busy", "the pointer did not stay on the target (the user is moving the mouse) or the call was cancelled: no click made"));
    }
    let mut end = Some(start);
    match gesture {
        MouseGesture::Click => {
            post(MouseEvent::Down, start, 1);
            pause(70);
            post(MouseEvent::Up, start, 1);
        }
        MouseGesture::DoubleClick => {
            post(MouseEvent::Down, start, 1);
            pause(60);
            post(MouseEvent::Up, start, 1);
            pause(90);
            post(MouseEvent::Down, start, 2);
            pause(60);
            post(MouseEvent::Up, start, 2);
        }
        MouseGesture::Drag(to) => end = drag(start, to, &pointer).then_some(to),
    }
    pause(350);
    // The pointer goes back only if the user has not taken it.
    if end.is_some_and(|end| near(pointer(), end, 14.0)) {
        input::warp_pointer(before);
    }
    drop(front);
    if end.is_none() {
        return Err(fail("gesture_interrupted", "the user took the mouse back, or the call was cancelled, during the drag: the item was brought back to where it was grabbed and released there. Look at the screen; use undo if something moved."));
    }
    Ok(())
}

/// False when the user took the mouse back: the item is then never dropped halfway, but brought back to its start.
fn drag(start: Point, to: Point, pointer: &dyn Fn() -> Point) -> bool {
    let post = |kind, at: Point, from: Point| {
        let delta = Point {
            x: at.x - from.x,
            y: at.y - from.y,
        };
        input::post_mouse(kind, at, 1, delta);
    };
    post(MouseEvent::Down, start, start);
    pause(220);
    let distance = (to.x - start.x).abs().max((to.y - start.y).abs());
    let steps = ((distance / 12.0) as i64).clamp(24, 160);
    let step_length = distance / steps as f64;
    let mut last = start;
    let mut interrupted = false;
    for i in 1..=steps {
        if !near(pointer(), last, step_length + 14.0) {
            journal::debug(&format!(
                "interrupted step {i}/{steps} pointer={:?} expected={last:?}",
                pointer()
            ));
            interrupted = true;
            break;
        }
        let f = i as f64 / steps as f64;
        let at = Point {
            x: start.x + (to.x - start.x) * f,
            y: start.y + (to.y - start.y) * f,
        };
        post(MouseEvent::Dragged, at, last);
        last = at;
        pause(22);
    }
    if !interrupted {
        pause(260);
        interrupted = !near(pointer(), to, 14.0);
    }
    if interrupted {
        post(MouseEvent::Dragged, start, last);
        pause(60);
        post(MouseEvent::Up, start, start);
    } else {
        post(MouseEvent::Up, to, to);
    }
    !interrupted
}

pub const USER_BUSY_NOW: &str =
    "the user is typing or clicking: no mouse gesture is made now. Try again in a moment.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_never_overflow() {
        assert_eq!(safe_px(f64::NAN), 0);
        assert_eq!(safe_px(1e30), 1_000_000);
        assert_eq!(safe_px(12.7), 12);
    }
}
