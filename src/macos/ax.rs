//! The macOS Accessibility API, as a small safe type.

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeID, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use std::cell::RefCell;
use std::ffi::c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementGetTypeID() -> CFTypeID;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCopyAttributeValue(e: CFTypeRef, name: CFStringRef, out: *mut CFTypeRef) -> i32;
    fn AXUIElementCopyMultipleAttributeValues(
        e: CFTypeRef,
        names: CFArrayRef,
        options: u32,
        out: *mut CFArrayRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(e: CFTypeRef, name: CFStringRef, value: CFTypeRef) -> i32;
    fn AXUIElementPerformAction(e: CFTypeRef, action: CFStringRef) -> i32;
    fn AXUIElementSetMessagingTimeout(e: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementCopyElementAtPosition(e: CFTypeRef, x: f32, y: f32, out: *mut CFTypeRef) -> i32;
    fn AXUIElementGetPid(e: CFTypeRef, out: *mut i32) -> i32;
    fn AXUIElementIsAttributeSettable(e: CFTypeRef, name: CFStringRef, out: *mut u8) -> i32;
    fn AXUIElementCopyActionNames(e: CFTypeRef, out: *mut CFArrayRef) -> i32;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
}

const AX_VALUE_POINT: u32 = 1;
const AX_VALUE_SIZE: u32 = 2;
pub const API_DISABLED: i32 = -25211;
pub const INVALID_ELEMENT: i32 = -25202;

pub fn is_trusted() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

/// On screen, origin at the top left of the main display.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Equality is `CFEqual`: the same element of the interface.
#[derive(Clone, PartialEq, Debug)]
pub struct Element(CFType);

thread_local! {
    /// Parts of the window that walks do not enter. Logic 13's Browser exposes about 33,000 elements: 100 s to cross.
    static SKIPPED: RefCell<Vec<Element>> = const { RefCell::new(Vec::new()) };
}

pub fn set_skipped(elements: Vec<Element>) {
    SKIPPED.with(|s| *s.borrow_mut() = elements);
}

fn to_text(v: &CFType) -> String {
    if let Some(s) = v.downcast::<CFString>() {
        return s.to_string();
    }
    if let Some(b) = v.downcast::<CFBoolean>() {
        return if bool::from(b) { "1" } else { "0" }.into();
    }
    match v.downcast::<CFNumber>() {
        Some(n) => n.to_f64().map(|d| d.to_string()).unwrap_or_default(),
        None => String::new(),
    }
}

fn to_number(v: &CFType) -> Option<f64> {
    if let Some(b) = v.downcast::<CFBoolean>() {
        return Some(if bool::from(b) { 1.0 } else { 0.0 });
    }
    v.downcast::<CFNumber>().and_then(|n| n.to_f64())
}

fn to_element(v: CFType) -> Option<Element> {
    (v.type_of() == unsafe { AXUIElementGetTypeID() }).then_some(Element(v))
}

fn to_elements(v: CFType) -> Vec<Element> {
    let Some(array) = v.downcast::<CFArray>() else {
        return Vec::new();
    };
    array
        .get_all_values()
        .into_iter()
        .filter(|p| !p.is_null())
        .filter_map(|p| to_element(unsafe { CFType::wrap_under_get_rule(p) }))
        .collect()
}

impl Element {
    pub fn application(pid: i32) -> Element {
        Element(unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) })
    }

    /// The whole screen, for `element_at`: a menu opened by a right click is in no window's tree.
    pub fn system_wide() -> Element {
        Element(unsafe { CFType::wrap_under_create_rule(AXUIElementCreateSystemWide()) })
    }

    pub fn try_attr(&self, name: &str) -> Result<CFType, i32> {
        let name = CFString::new(name);
        let mut out: CFTypeRef = std::ptr::null();
        let status = unsafe {
            AXUIElementCopyAttributeValue(
                self.0.as_CFTypeRef(),
                name.as_concrete_TypeRef(),
                &mut out,
            )
        };
        if status == 0 && !out.is_null() {
            Ok(unsafe { CFType::wrap_under_create_rule(out) })
        } else {
            Err(status)
        }
    }

    fn attr(&self, name: &str) -> Option<CFType> {
        self.try_attr(name).ok()
    }

    /// Several attributes in one round trip to Logic, as texts ("" when missing). One call per attribute is what makes a
    /// large plug-in slow to read.
    pub fn texts<const K: usize>(&self, names: [&str; K]) -> [String; K] {
        self.several(names)
            .map(|v| v.as_ref().map(to_text).unwrap_or_default())
    }

    pub fn numbers<const K: usize>(&self, names: [&str; K]) -> [Option<f64>; K] {
        self.several(names).map(|v| v.as_ref().and_then(to_number))
    }

    fn several<const K: usize>(&self, names: [&str; K]) -> [Option<CFType>; K] {
        let keys = CFArray::from_CFTypes(&names.map(CFString::new));
        let mut out: CFArrayRef = std::ptr::null();
        let status = unsafe {
            AXUIElementCopyMultipleAttributeValues(
                self.0.as_CFTypeRef(),
                keys.as_concrete_TypeRef(),
                0,
                &mut out,
            )
        };
        if status != 0 || out.is_null() {
            return names.map(|n| self.attr(n));
        }
        // A missing attribute comes back as an AXValue holding the error: it reads as no text and no number.
        let values: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(out) };
        std::array::from_fn(|i| values.get(i as isize).map(|v| (*v).clone()))
    }

    pub fn text(&self, name: &str) -> String {
        self.attr(name).as_ref().map(to_text).unwrap_or_default()
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.attr(name).as_ref().and_then(to_number)
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        self.number(name).map(|v| v == 1.0)
    }

    pub fn element(&self, name: &str) -> Option<Element> {
        self.attr(name).and_then(to_element)
    }

    pub fn elements(&self, name: &str) -> Vec<Element> {
        self.attr(name).map(to_elements).unwrap_or_default()
    }

    pub fn role_and_children(&self) -> (String, Vec<Element>) {
        let [role, children] = self.several(["AXRole", "AXChildren"]);
        (
            role.as_ref().map(to_text).unwrap_or_default(),
            children.map(to_elements).unwrap_or_default(),
        )
    }

    pub fn children(&self) -> Vec<Element> {
        let all = self.elements("AXChildren");
        SKIPPED.with(|s| {
            let skipped = s.borrow();
            if skipped.is_empty() {
                all
            } else {
                all.into_iter().filter(|e| !skipped.contains(e)).collect()
            }
        })
    }

    pub fn role(&self) -> String {
        self.text("AXRole")
    }

    pub fn description(&self) -> String {
        self.text("AXDescription")
    }

    pub fn help(&self) -> String {
        self.text("AXHelp")
    }

    pub fn title(&self) -> String {
        self.text("AXTitle")
    }

    pub fn value(&self) -> String {
        self.text("AXValue")
    }

    pub fn is(&self, role: &str, description: &str) -> bool {
        let [r, d] = self.texts(["AXRole", "AXDescription"]);
        r == role && d == description
    }

    pub fn child_with_role(&self, role: &str) -> Option<Element> {
        self.children().into_iter().find(|e| e.role() == role)
    }

    pub fn children_with_role(&self, role: &str) -> Vec<Element> {
        self.children()
            .into_iter()
            .filter(|e| e.role() == role)
            .collect()
    }

    pub fn windows(&self) -> Vec<Element> {
        self.elements("AXWindows")
    }

    pub fn element_at(&self, x: f64, y: f64) -> Option<Element> {
        let mut out: CFTypeRef = std::ptr::null();
        let status = unsafe {
            AXUIElementCopyElementAtPosition(self.0.as_CFTypeRef(), x as f32, y as f32, &mut out)
        };
        (status == 0 && !out.is_null())
            .then(|| Element(unsafe { CFType::wrap_under_create_rule(out) }))
    }

    pub fn parent(&self) -> Option<Element> {
        self.element("AXParent")
    }

    pub fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        (unsafe { AXUIElementGetPid(self.0.as_CFTypeRef(), &mut pid) } == 0).then_some(pid)
    }

    pub fn is_settable(&self, name: &str) -> bool {
        let (name, mut out) = (CFString::new(name), 0u8);
        unsafe {
            AXUIElementIsAttributeSettable(
                self.0.as_CFTypeRef(),
                name.as_concrete_TypeRef(),
                &mut out,
            ) == 0
                && out != 0
        }
    }

    pub fn actions(&self) -> Vec<String> {
        let mut out: CFArrayRef = std::ptr::null();
        if unsafe { AXUIElementCopyActionNames(self.0.as_CFTypeRef(), &mut out) } != 0
            || out.is_null()
        {
            return Vec::new();
        }
        let names: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(out) };
        names.iter().map(|n| n.to_string()).collect()
    }

    fn set(&self, name: &str, value: CFTypeRef) -> i32 {
        let name = CFString::new(name);
        unsafe {
            AXUIElementSetAttributeValue(self.0.as_CFTypeRef(), name.as_concrete_TypeRef(), value)
        }
    }

    pub fn set_text(&self, name: &str, value: &str) -> i32 {
        self.set(name, CFString::new(value).as_CFTypeRef())
    }

    pub fn set_flag(&self, name: &str, value: bool) -> i32 {
        self.set(name, CFBoolean::from(value).as_CFTypeRef())
    }

    pub fn set_elements(&self, name: &str, value: &[Element]) -> i32 {
        let items: Vec<CFType> = value.iter().map(|e| e.0.clone()).collect();
        self.set(name, CFArray::from_CFTypes(&items).as_CFTypeRef())
    }

    pub fn frame(&self) -> Rect {
        let ((x, y), (width, height)) = (self.position(), self.size());
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn pair(&self, name: &str, kind: u32) -> (f64, f64) {
        let mut out = [0f64; 2];
        if let Some(v) = self.attr(name) {
            unsafe {
                if v.type_of() == AXValueGetTypeID() {
                    AXValueGetValue(v.as_CFTypeRef(), kind, out.as_mut_ptr().cast());
                }
            }
        }
        (out[0], out[1])
    }

    /// Top left corner on screen, zero when unreadable.
    pub fn position(&self) -> (f64, f64) {
        self.pair("AXPosition", AX_VALUE_POINT)
    }

    pub fn size(&self) -> (f64, f64) {
        self.pair("AXSize", AX_VALUE_SIZE)
    }

    pub fn press(&self) {
        self.perform("AXPress");
    }

    pub fn perform(&self, action: &str) -> i32 {
        let action = CFString::new(action);
        unsafe { AXUIElementPerformAction(self.0.as_CFTypeRef(), action.as_concrete_TypeRef()) }
    }

    pub fn set_number(&self, value: f64) -> i32 {
        let (name, value) = (CFString::new("AXValue"), CFNumber::from(value));
        unsafe {
            AXUIElementSetAttributeValue(
                self.0.as_CFTypeRef(),
                name.as_concrete_TypeRef(),
                value.as_CFTypeRef(),
            )
        }
    }

    pub fn set_timeout(&self, seconds: f32) {
        unsafe { AXUIElementSetMessagingTimeout(self.0.as_CFTypeRef(), seconds) };
    }
}
