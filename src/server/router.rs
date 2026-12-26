//! One call from start to end: the rules of its command, the command, the journal, the user's app back in front.

use crate::catalog::registry;
use crate::commands::call::{Call, Runner};
use crate::commands::compat;
use crate::commands::table::{self, Command, Regions};
use crate::logic::{app, own_windows, regions};
use crate::macos::{ax, system};
use crate::server::front_watch;
use crate::shared::reply::{fail, Object, Outcome, Reply};
use crate::shared::{clock, journal, params};
use serde_json::Value;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

const RUNNER: Runner = Runner {
    bare: run,
    checked: handle,
};

pub fn call(arguments: &Value) -> Reply {
    let command = arguments["command"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let p = match params::given(arguments) {
        Ok(p) => p,
        Err(refusal) => return refusal,
    };
    if command.is_empty() {
        return fail("invalid_params", "give command: one of the names listed in the tool description (help {} explains each one)");
    }
    let (at, started) = (clock::stamp(), Instant::now());
    let served = registry::find(&command).and_then(|spec| table::find(&spec.name));
    let run = || {
        objc2::rc::autoreleasepool(|_| {
            front_watch::keeping_front(served, &p, || handle(&command, &p))
        })
    };
    // A bug in one command must not end the server.
    let reply = catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| {
        ax::set_skipped(Vec::new());
        fail("internal_error", format!("{command} stopped on an error of the server: part of it may have been done, read the project before trying again"))
    });
    if served.is_none_or(|c| c.in_journal) {
        journal::add(at, &command, &p, &reply, started);
    }
    reply
}

fn run(name: &str, p: &Object) -> Outcome {
    let command = table::find(name).ok_or_else(|| registry::unknown_command(name, ""))?;
    command.run(&Call {
        command: name,
        params: p,
        runner: RUNNER,
    })
}

/// Also for a command called from inside another.
fn handle(typed: &str, p: &Object) -> Reply {
    let found = registry::find(&typed.to_lowercase());
    let Some((spec, command)) = found.and_then(|s| Some((s, table::find(&s.name)?))) else {
        let mut reply = registry::unknown_command(typed, "");
        let hint = format!(
            "{} help {{}} lists every command.",
            reply.body["hint"].as_str().unwrap_or_default()
        );
        reply.body.insert("hint".into(), hint.into());
        return reply;
    };
    if let Err(refusal) = spec
        .refuse_unconfirmed(p)
        .and_then(|()| spec.wait_for_quiet_keyboard())
    {
        return refusal;
    }
    let needs_screen = (command.needs_screen)(p);
    if needs_screen && system::screen_is_locked() {
        return fail("screen_locked", "the Mac's screen is locked: macOS hides every window, so Logic cannot be read or driven, and an open project looks closed. Nothing was done. Ask the user to unlock the Mac, then call again");
    }
    own_windows::close_leftover_windows();
    avoid_browser(command);
    let hidden = regions_are_hidden_from(command);
    let mut reply = if hidden && command.regions == Regions::Needed {
        fail(
            "regions_hidden",
            format!("{REGIONS_HIDDEN} Nothing was done: the tracks would have looked empty"),
        )
    } else {
        run(command.name, p).unwrap_or_else(|refusal| refusal)
    };
    ax::set_skipped(Vec::new());
    if hidden && command.regions == Regions::Told {
        reply.body.insert(
            "regions_hidden".into(),
            format!("{REGIONS_HIDDEN} The regions of this answer are missing, not absent").into(),
        );
    }
    if reply.is_error && needs_screen {
        explain_error(&mut reply);
    }
    let unknown = params::unknown(p, &spec.usage);
    if !unknown.is_empty() {
        reply.body.insert("unknown_params".into(), unknown.into());
        reply.body.insert("unknown_params_note".into(), format!("not named in this command's usage, so probably ignored: check help {{command: '{}'}} for the right names", spec.name).into());
    }
    reply
}

const REGIONS_HIDDEN: &str = "Logic shows no region to Accessibility now: it does so while the automation is shown (menu {path: 'Mix > Show Automation', confirmed: true} toggles it).";

fn regions_are_hidden_from(command: &Command) -> bool {
    command.regions != Regions::Unread
        && app::project_window().is_some_and(|main| regions::regions_are_hidden(&main))
}

fn avoid_browser(command: &Command) {
    ax::set_skipped(Vec::new());
    if !command.avoids_browser {
        return;
    }
    if let Some(main) = app::project_window() {
        app::skip_browser(&main);
    }
}

fn explain_error(reply: &mut Reply) {
    if system::screen_is_locked() {
        reply.body.insert("screen_locked".into(), "the Mac's screen was locked during the call, which hides Logic's windows: the error above may come from that. Read the project again once it is unlocked".into());
    }
    if let Some(version) = compat::unchecked_version() {
        reply.body.insert("logic_version_note".into(), format!("Logic {version} was never checked with this server, so the error may come from a change in Logic: compat {{}} tells what moved").into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_write_needs_a_real_true() {
        let p = json!({"track": 0, "slot": 0, "param": "Wet", "value": 1, "confirmed": "true"});
        assert_eq!(
            handle("set", p.as_object().unwrap()).body["error"],
            "confirmation_required"
        );
    }
}
