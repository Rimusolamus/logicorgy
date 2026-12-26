use crate::macos::system::pause;
use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::string::CFStringRef;
use std::ffi::c_void;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> CFTypeRef;
    fn TISGetInputSourceProperty(source: CFTypeRef, key: CFStringRef) -> *const c_void;
    fn LMGetKbdType() -> u8;
    #[allow(clippy::too_many_arguments)]
    fn UCKeyTranslate(
        layout: *const c_void,
        code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        dead_keys: *mut u32,
        capacity: usize,
        length: *mut usize,
        text: *mut u16,
    ) -> i32;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, code: u16, down: bool) -> CFTypeRef;
    fn CGEventSetFlags(event: CFTypeRef, flags: u64);
    fn CGEventPostToPid(pid: i32, event: CFTypeRef);
}

pub fn layout_characters() -> Vec<(u16, String)> {
    let mut out = Vec::new();
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return out;
        }
        let raw = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        if !raw.is_null() {
            let data = CFData::wrap_under_get_rule(raw as CFDataRef);
            for code in 0..51u16 {
                let (mut dead, mut length, mut text) = (0u32, 0usize, [0u16; 4]);
                let status = UCKeyTranslate(
                    data.bytes().as_ptr().cast(),
                    code,
                    0,
                    0,
                    LMGetKbdType().into(),
                    0,
                    &mut dead,
                    text.len(),
                    &mut length,
                    text.as_mut_ptr(),
                );
                if status == 0 && length > 0 {
                    out.push((code, String::from_utf16_lossy(&text[..length.min(4)])));
                }
            }
        }
        CFRelease(source);
    }
    out
}

/// To the Logic process ONLY: never to another app, even if the focus changes.
pub fn post_shortcut(pid: i32, code: u16, flags: u64) {
    for down in [true, false] {
        unsafe {
            let event = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
            if event.is_null() {
                continue;
            }
            CGEventSetFlags(event, flags);
            CGEventPostToPid(pid, event);
            CFRelease(event);
        }
        pause(60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Commands run on a worker thread, and so does this test.
    #[test]
    fn the_layout_is_read_off_the_main_thread() {
        let layout = layout_characters();
        assert!(layout
            .iter()
            .all(|(code, text)| *code < 51 && !text.is_empty()));
    }
}
