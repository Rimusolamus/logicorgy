use crate::macos::ax::Element;
use crate::macos::system;
use crate::shared::journal;
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::NSString;

pub fn logic_is_active(app: &Element, pid: i32) -> bool {
    app.flag("AXFrontmost")
        .unwrap_or_else(|| system::front_pid() == Some(pid))
}

/// The app that has the keyboard now. The top window is not enough: just after Logic is activated, it is still another
/// app's; and an app without windows can be active (the Finder, its desktop clicked) while Logic's window is above the
/// others. The Finder is given then.
pub fn active_pid(app: &Element, logic_pid: i32) -> Option<i32> {
    if logic_is_active(app, logic_pid) {
        return Some(logic_pid);
    }
    let top = system::front_pid();
    if top != Some(logic_pid) {
        return top;
    }
    let finder = NSRunningApplication::runningApplicationsWithBundleIdentifier(
        &NSString::from_str("com.apple.finder"),
    );
    finder.iter().next().map(|a| a.processIdentifier())
}

/// Puts back in front, at once, the app that was there before, if Logic still is: the user's keys must not land in Logic
/// during what follows.
pub fn give_front_back(previous: Option<i32>, logic_pid: i32) {
    let logic_in_front = || {
        system::front_pid() == Some(logic_pid)
            || logic_is_active(&Element::application(logic_pid), logic_pid)
    };
    let other = previous
        .filter(|pid| *pid != logic_pid && logic_in_front())
        .and_then(system::running_app);
    match other {
        Some(other) => {
            system::activate(&other);
            journal::debug(&format!("give_front_back: activate {previous:?}"));
        }
        None => journal::debug(&format!(
            "give_front_back: nothing to do (previous={previous:?} logic={logic_pid} front={:?})",
            system::front_pid()
        )),
    }
}

/// Once armed, gives the front back when it goes out of scope, on every way out.
pub struct FrontGuard {
    previous: Option<i32>,
    logic_pid: i32,
    armed: bool,
}

impl FrontGuard {
    pub fn new(previous: Option<i32>, logic_pid: i32) -> FrontGuard {
        FrontGuard {
            previous,
            logic_pid,
            armed: false,
        }
    }

    pub fn arm(&mut self) {
        self.armed = true;
    }
}

impl Drop for FrontGuard {
    fn drop(&mut self) {
        if self.armed {
            give_front_back(self.previous, self.logic_pid);
        }
    }
}
