use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use std::thread::sleep;
use std::time::Duration;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> CFArrayRef;
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

pub fn pause(ms: u64) {
    sleep(Duration::from_millis(ms));
}

/// Tries `check` after each pause, up to `times` times.
pub fn wait_for<T>(times: usize, ms: u64, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    (0..times).find_map(|_| {
        pause(ms);
        check()
    })
}

/// While the screen is locked, macOS gives no window of any app: an open project looks closed.
pub fn screen_is_locked() -> bool {
    let session = unsafe { CGSessionCopyCurrentDictionary() };
    if session.is_null() {
        return false;
    }
    let session: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(session.cast()) };
    session
        .find(CFString::from_static_string("CGSSessionScreenIsLocked"))
        .and_then(|v| v.downcast::<CFBoolean>())
        .is_some_and(bool::from)
}

pub fn can_post_events() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}

/// The owner of the topmost normal window. NSWorkspace's answer goes stale in a process without an event loop.
pub fn front_pid() -> Option<i32> {
    const ON_SCREEN_WITHOUT_DESKTOP: u32 = 1 | 16;
    let list = unsafe { CGWindowListCopyWindowInfo(ON_SCREEN_WITHOUT_DESKTOP, 0) };
    if list.is_null() {
        return None;
    }
    let list: CFArray<CFDictionary<CFString, CFType>> =
        unsafe { CFArray::wrap_under_create_rule(list) };
    let (layer, owner) = (
        CFString::new("kCGWindowLayer"),
        CFString::new("kCGWindowOwnerPID"),
    );
    let int = |d: &CFDictionary<CFString, CFType>, key: &CFString| {
        d.find(key)
            .and_then(|v| v.downcast::<CFNumber>())
            .and_then(|n| n.to_i32())
    };
    list.iter()
        .find(|d| int(d, &layer) == Some(0))
        .and_then(|d| int(&d, &owner))
}

pub fn running_app(pid: i32) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

pub fn activate(app: &NSRunningApplication) {
    app.activateWithOptions(NSApplicationActivationOptions::empty());
}
