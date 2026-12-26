//! The user's app stays in front: their keystrokes must never land in Logic.
//!
//! During a call, Logic may come forward. After a call that opens or closes a project, Logic goes on loading and comes
//! forward by itself when it has finished: a thread watches for a while longer. A click, or Command held (Cmd-Tab), as
//! Logic comes forward is the user's own choice, and ends the watch.

use crate::commands::table::Command;
use crate::logic::app;
use crate::logic::front::logic_is_active;
use crate::macos::ax::Element;
use crate::macos::{presence, system};
use crate::shared::journal;
use crate::shared::reply::Object;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const AFTER_PROJECT_CHANGE: Duration = Duration::from_secs(45);
const MAX_RETURNS: usize = 3;

struct Watch {
    pid: i32,
    until: Instant,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

/// The thread of an older watch sees that it is no longer the current one, and ends.
static CURRENT: AtomicU64 = AtomicU64::new(0);

fn activate(pid: i32) -> bool {
    match system::running_app(pid).filter(|a| !a.isTerminated()) {
        Some(app) => {
            system::activate(&app);
            true
        }
        None => false,
    }
}

/// Runs a command, then puts the user's app back in front unless they chose another themselves.
pub fn keeping_front<T>(command: Option<&Command>, p: &Object, work: impl FnOnce() -> T) -> T {
    if command.is_some_and(|c| !c.may_come_forward) {
        return work();
    }
    let watched = take();
    let app = app::app();
    let logic_pid = app.as_ref().and_then(Element::pid);
    let mut previous = match (&app, logic_pid) {
        (Some(app), Some(pid)) if logic_is_active(app, pid) => None,
        // Logic's window may be on top while an app without windows (the Finder) has the keyboard.
        _ => system::front_pid().filter(|pid| Some(*pid) != logic_pid),
    };
    if let (None, Some(w)) = (previous, &watched) {
        journal::debug("Logic came forward by itself after the last call: the app before it is the one to give back");
        previous = Some(w.pid);
    }
    let started = Instant::now();
    let result = work();
    let Some(previous) = previous.filter(|_| !presence::user_chose_front_app(started)) else {
        return result;
    };
    restore(previous);
    if command.is_some_and(|c| (c.loads_project)(p)) {
        start(previous, Instant::now() + AFTER_PROJECT_CHANGE);
    } else if let Some(w) = watched {
        start(previous, w.until);
    }
    result
}

/// macOS sometimes ignores a request, and Logic can come forward again just after: two calm readings end it.
fn restore(previous: i32) {
    // The command may have launched Logic, or quit it.
    let Some(app) = app::app() else { return };
    let Some(pid) = app.pid() else { return };
    let mut calm = 0;
    for _ in 0..7 {
        if logic_is_active(&app, pid) {
            calm = 0;
            activate(previous);
        } else {
            calm += 1;
            if calm == 2 {
                return;
            }
        }
        system::pause(200);
    }
}

fn take() -> Option<Watch> {
    CURRENT.fetch_add(1, Ordering::SeqCst);
    WATCH
        .lock()
        .unwrap()
        .take()
        .filter(|w| Instant::now() < w.until)
}

fn start(pid: i32, until: Instant) {
    let id = CURRENT.fetch_add(1, Ordering::SeqCst) + 1;
    *WATCH.lock().unwrap() = Some(Watch { pid, until });
    std::thread::spawn(move || objc2::rc::autoreleasepool(|_| watch(id, pid, until)));
}

fn watch(id: u64, pid: i32, until: Instant) {
    let mut returns = 0;
    let mut last_look = Instant::now();
    while Instant::now() < until {
        system::pause(300);
        if CURRENT.load(Ordering::SeqCst) != id {
            return;
        }
        let Some(app) = app::process() else { return };
        let logic_pid = app.processIdentifier();
        if logic_is_active(&Element::application(logic_pid), logic_pid) {
            if presence::user_gesture_since(last_look) {
                // Under the lock, so that a call starting now does not lose its own watch.
                let mut current = WATCH.lock().unwrap();
                if CURRENT.load(Ordering::SeqCst) == id {
                    *current = None;
                }
                return;
            }
            returns += 1;
            if returns > MAX_RETURNS || !activate(pid) {
                return;
            }
            journal::debug(
                "Logic came to the front by itself after the call: the user's app was put back",
            );
        }
        last_look = Instant::now();
    }
}
