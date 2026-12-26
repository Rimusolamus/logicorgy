//! What a command is handed, and what the commands that work in Logic start with.

use crate::logic::{app, dialogs};
use crate::macos::ax::Element;
use crate::shared::reply::{Object, Outcome, Reply};

/// How a command runs another one. The server hands it down, so that no command has to know the table of them all.
#[derive(Clone, Copy)]
pub struct Runner {
    /// The command alone: its caller answers for the confirmation and the other rules.
    pub bare: fn(&str, &Object) -> Outcome,
    /// Under every rule, as if the call came from outside.
    pub checked: fn(&str, &Object) -> Reply,
}

pub struct Call<'a> {
    pub command: &'a str,
    pub params: &'a Object,
    pub runner: Runner,
}

/// What stops a command before it begins. It is described for the user to decide, never answered here.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Blocked {
    Never,
    ByAlert,
    /// Also by a sheet, a file panel or any other dialog.
    ByDialog,
}

/// Seconds Logic may take to answer one Accessibility request.
pub const PATIENCE: f32 = 2.5;

pub struct Session {
    pub app: Element,
    pub main: Element,
}

impl Session {
    pub fn open(command: &str, blocked: Blocked, patience: f32) -> Outcome<Session> {
        let app = reach_logic(command, blocked, patience)?;
        let main = app::main_window(&app).ok_or_else(app::not_reachable)?;
        if blocked == Blocked::ByDialog {
            if let Some(refusal) = dialogs::open_dialog_refusal(&app, command) {
                return Err(refusal);
            }
        }
        Ok(Session { app, main })
    }
}

/// Logic itself, with or without a project.
pub fn reach_logic(command: &str, blocked: Blocked, patience: f32) -> Outcome<Element> {
    let app = app::app().ok_or_else(app::not_reachable)?;
    app.set_timeout(patience);
    match dialogs::alert(&app) {
        Some(alert) if blocked != Blocked::Never => Err(dialogs::already_open(&alert, command)),
        _ => Ok(app),
    }
}
