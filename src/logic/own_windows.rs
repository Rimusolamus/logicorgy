use crate::logic::{app, dialogs};
use crate::macos::ax::Element;
use crate::macos::system::wait_for;
use std::cell::RefCell;

thread_local! {
    static LEFTOVER_WINDOWS: RefCell<Vec<Element>> = const { RefCell::new(Vec::new()) };
}

pub fn is_still_open(w: &Element) -> bool {
    app::app().is_some_and(|app| app.windows().contains(w))
}

/// Closes a window the server opened and checks that it is gone; otherwise remembers it for the next call (an alert of
/// Logic can block the closing, and a separate Mixer left open kept the keyboard).
pub fn close_window(w: &Element) {
    if let Some(button) = w.element("AXCloseButton") {
        button.press();
    }
    if wait_for(6, 100, || (!is_still_open(w)).then_some(())).is_some() {
        return;
    }
    LEFTOVER_WINDOWS.with_borrow_mut(|left| {
        if !left.contains(w) {
            left.push(w.clone());
        }
    });
}

/// Once no dialog blocks. Returns the titles of the closed windows.
pub fn close_leftover_windows() -> Vec<String> {
    if LEFTOVER_WINDOWS.with_borrow(Vec::is_empty) {
        return Vec::new();
    }
    let Some(app) = app::app() else {
        return Vec::new();
    };
    if dialogs::alert(&app).is_some() || !dialogs::sheets(&app).is_empty() {
        return Vec::new();
    }
    let mut closed = Vec::new();
    for w in LEFTOVER_WINDOWS.take() {
        if !is_still_open(&w) {
            continue;
        }
        let title = w.title();
        close_window(&w);
        if !is_still_open(&w) {
            closed.push(title);
        }
    }
    closed
}
