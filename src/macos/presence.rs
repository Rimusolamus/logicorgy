use std::cell::Cell;
use std::time::Instant;

use crate::macos::system::pause;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
}

const COMBINED_SESSION: i32 = 0;
const LEFT_DOWN: u32 = 1;
const RIGHT_DOWN: u32 = 3;
pub const KEY_DOWN: u32 = 10;
const SCROLL: u32 = 22;
const OTHER_DOWN: u32 = 25;
/// Pointer moves do not count.
pub const ANY_INPUT: [u32; 4] = [KEY_DOWN, LEFT_DOWN, RIGHT_DOWN, SCROLL];
/// Shift, Control, Option, Command.
const MODIFIERS: u64 = 0x2_0000 | 0x4_0000 | 0x8_0000 | COMMAND;
const COMMAND: u64 = 0x10_0000;

fn seconds_since(kinds: &[u32]) -> f64 {
    kinds
        .iter()
        .map(|k| unsafe { CGEventSourceSecondsSinceLastEventType(COMBINED_SESSION, *k) })
        .fold(f64::INFINITY, f64::min)
}

/// Waits up to `timeout` seconds for 3 s without any of these events; true when they never stopped that long.
pub fn still_busy(kinds: &[u32], timeout: f64) -> bool {
    let start = Instant::now();
    while seconds_since(kinds) < 3.0 {
        if start.elapsed().as_secs_f64() >= timeout {
            return true;
        }
        pause(250);
    }
    false
}

/// A menu opened while the user types would receive the letters, and Return would press an item.
pub fn keyboard_busy(timeout: f64) -> bool {
    still_busy(&[KEY_DOWN], timeout)
}

pub fn user_busy(timeout: f64) -> bool {
    still_busy(&ANY_INPUT, timeout)
}

pub fn keyboard_is_quiet() -> bool {
    !keyboard_busy(90.0)
}

pub fn user_is_busy() -> bool {
    user_busy(45.0)
}

pub fn seconds_since_key() -> f64 {
    seconds_since(&[KEY_DOWN])
}

pub fn key_pressed_since(start: Instant) -> bool {
    seconds_since_key() < start.elapsed().as_secs_f64()
}

/// No key, modifier, click, movement, drag, scroll or trackpad gesture for `seconds`, and nothing held down now.
pub fn idle(seconds: f64) -> bool {
    // Key, flags, left / right / other down, moved, the three drags, scroll, trackpad gestures.
    const KINDS: [u32; 12] = [KEY_DOWN, 12, 1, 3, 25, 5, 6, 7, 27, 22, 29, 30];
    seconds_since(&KINDS) >= seconds
        && unsafe {
            !(0..3).any(|button| CGEventSourceButtonState(COMBINED_SESSION, button))
                && CGEventSourceFlagsState(COMBINED_SESSION) & MODIFIERS == 0
        }
}

/// A click since `date`, or the Command key held now (app switcher).
pub fn user_gesture_since(date: Instant) -> bool {
    seconds_since(&[LEFT_DOWN, RIGHT_DOWN, OTHER_DOWN]) <= date.elapsed().as_secs_f64() + 0.05
        || unsafe { CGEventSourceFlagsState(COMBINED_SESSION) } & COMMAND != 0
}

thread_local! {
    static LAST_ACTIVATION: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub fn note_activation() {
    LAST_ACTIVATION.with(|a| a.set(Some(Instant::now())));
}

/// During a long call, a click that came after our last activation means the user chose the front app.
pub fn user_chose_front_app(started: Instant) -> bool {
    let elapsed = started.elapsed().as_secs_f64();
    let click = seconds_since(&[LEFT_DOWN, RIGHT_DOWN]);
    if elapsed <= 20.0 || click >= elapsed - 2.0 {
        return false;
    }
    match LAST_ACTIVATION.with(Cell::get).filter(|a| *a >= started) {
        Some(activation) => click < activation.elapsed().as_secs_f64() - 0.5,
        None => true,
    }
}
