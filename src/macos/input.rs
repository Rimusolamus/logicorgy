//! The synthetic mouse and keyboard events.

use crate::macos::ax::Point;
use std::ffi::c_void;
use std::thread::sleep;
use std::time::Duration;

type EventRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGEventCreate(source: *const c_void) -> EventRef;
    fn CGEventGetLocation(event: EventRef) -> CGPoint;
    fn CGEventCreateMouseEvent(
        source: *const c_void,
        kind: u32,
        position: CGPoint,
        button: u32,
    ) -> EventRef;
    fn CGEventCreateKeyboardEvent(source: *const c_void, code: u16, down: bool) -> EventRef;
    fn CGEventKeyboardSetUnicodeString(event: EventRef, length: usize, text: *const u16);
    fn CGEventSetFlags(event: EventRef, flags: u64);
    fn CGEventSetIntegerValueField(event: EventRef, field: u32, value: i64);
    fn CGEventPost(tap: u32, event: EventRef);
    fn CGEventPostToPid(pid: i32, event: EventRef);
    fn CGWarpMouseCursorPosition(position: CGPoint) -> i32;
    fn CFRelease(value: *const c_void);
}

const HID_TAP: u32 = 0;
const LEFT_BUTTON: u32 = 0;
const CLICK_STATE: u32 = 1;
const DELTA_X: u32 = 4;
const DELTA_Y: u32 = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u32)]
pub enum MouseEvent {
    Down = 1,
    Up = 2,
    Moved = 5,
    Dragged = 6,
}

/// Left button, without any modifier inherited from the keyboard (Option-drag copies in Logic). A drag carries its
/// displacement like a real mouse: pulling a region's edge follows these deltas.
pub fn post_mouse(kind: MouseEvent, at: Point, clicks: i64, delta: Point) {
    unsafe {
        let position = CGPoint { x: at.x, y: at.y };
        let event = CGEventCreateMouseEvent(std::ptr::null(), kind as u32, position, LEFT_BUTTON);
        if event.is_null() {
            return;
        }
        CGEventSetFlags(event, 0);
        CGEventSetIntegerValueField(event, CLICK_STATE, clicks);
        CGEventSetIntegerValueField(event, DELTA_X, delta.x.round() as i64);
        CGEventSetIntegerValueField(event, DELTA_Y, delta.y.round() as i64);
        CGEventPost(HID_TAP, event);
        CFRelease(event);
    }
}

pub fn pointer() -> Option<Point> {
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let at = CGEventGetLocation(event);
        CFRelease(event);
        Some(Point { x: at.x, y: at.y })
    }
}

pub fn warp_pointer(to: Point) {
    unsafe { CGWarpMouseCursorPosition(CGPoint { x: to.x, y: to.y }) };
}

pub fn post_key(pid: i32, code: u16, unicode: Option<&str>) {
    for down in [true, false] {
        unsafe {
            let event = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
            if event.is_null() {
                continue;
            }
            if let Some(text) = unicode {
                let units: Vec<u16> = text.encode_utf16().collect();
                CGEventKeyboardSetUnicodeString(event, units.len(), units.as_ptr());
            }
            CGEventPostToPid(pid, event);
            CFRelease(event);
        }
        sleep(Duration::from_millis(20));
    }
}

pub fn post_text(pid: i32, text: &str) {
    let mut buffer = [0u8; 4];
    for c in text.chars() {
        post_key(pid, 0, Some(c.encode_utf8(&mut buffer)));
    }
}
