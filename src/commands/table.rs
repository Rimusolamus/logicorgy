//! Every command: what runs it, what it needs first, and what the server does around it.
//!
//! Its texts, its operations and its confirmation are in `assets/commands.json` (`catalog::registry`).

use crate::commands::call::{reach_logic, Blocked, Call, Session, PATIENCE};
use crate::commands::files::{
    audio_analyze, bounce, export_midi, export_tracks, import_audio, import_midi, import_stems,
    midi, sequence,
};
use crate::commands::menus::{
    bar, context, dialog, find as menu_find, key_command, local, mouse, undo,
};
use crate::commands::mixer::{
    automation_mode, fader_pan, overview, routing, strip_setting, switches,
};
use crate::commands::plugins::{amplitube, eq_band, insert, plugin_list, window};
use crate::commands::project::{actions, process};
use crate::commands::regions::{
    automation_points, drag, edit, inspector, region_menu, select, session_player, stem_split,
};
use crate::commands::sounds::{instrument, library, patch_save};
use crate::commands::template::command as template;
use crate::commands::tracks::{
    delete, list, new_tracks, select as track_select, single, sort, stack,
};
use crate::commands::transport::{
    control_switches, cycle, marker, panel, playback, record, tempo, tempo_event, zoom,
};
use crate::commands::{audit, batch, compat, health, help, trace};
use crate::macos::ax::Element;
use crate::shared::params;
use crate::shared::reply::{ok, Object, Outcome};
use serde_json::Value;

enum Handler {
    /// It finds Logic by itself, or does without it.
    Alone(fn(&Call) -> Outcome),
    /// Dialogs and the menu bar exist without a project.
    InLogic(fn(&Call, &Element) -> Outcome),
    InProject(fn(&Call, &Session) -> Outcome),
}

/// What becomes of a command that reads regions while Logic hides them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Regions {
    Unread,
    /// Refused without them: an unread region is not an empty track.
    Needed,
    /// The rest of the answer still holds.
    Told,
}

pub struct Command {
    pub name: &'static str,
    handler: Handler,
    blocked: Blocked,
    patience: f32,
    pub regions: Regions,
    /// macOS hides every window behind a locked screen.
    pub needs_screen: fn(&Object) -> bool,
    /// Logic 13's Browser holds thousands of elements: only the commands that work in it walk through it.
    pub avoids_browser: bool,
    /// False for quick reads, which never bring Logic forward.
    pub may_come_forward: bool,
    /// Logic goes on loading after the answer, and may come forward once it has finished.
    pub loads_project: fn(&Object) -> bool,
    pub in_journal: bool,
}

const fn command(name: &'static str, handler: Handler) -> Command {
    Command {
        name,
        handler,
        blocked: Blocked::Never,
        patience: PATIENCE,
        regions: Regions::Unread,
        needs_screen: |_| true,
        avoids_browser: true,
        may_come_forward: true,
        loads_project: |_| false,
        in_journal: true,
    }
}

const fn alone(name: &'static str, run: fn(&Call) -> Outcome) -> Command {
    command(name, Handler::Alone(run))
}

const fn in_logic(name: &'static str, run: fn(&Call, &Element) -> Outcome) -> Command {
    command(name, Handler::InLogic(run))
}

const fn in_project(name: &'static str, run: fn(&Call, &Session) -> Outcome) -> Command {
    command(name, Handler::InProject(run))
}

impl Command {
    const fn stops_at_alert(mut self) -> Command {
        self.blocked = Blocked::ByAlert;
        self
    }

    const fn stops_at_dialog(mut self) -> Command {
        self.blocked = Blocked::ByDialog;
        self
    }

    const fn patience(mut self, seconds: f32) -> Command {
        self.patience = seconds;
        self
    }

    const fn needs_regions(mut self) -> Command {
        self.regions = Regions::Needed;
        self
    }

    const fn tells_regions(mut self) -> Command {
        self.regions = Regions::Told;
        self
    }

    const fn needs_screen_when(mut self, when: fn(&Object) -> bool) -> Command {
        self.needs_screen = when;
        self
    }

    const fn without_screen(self) -> Command {
        self.needs_screen_when(|_| false)
    }

    const fn in_browser(mut self) -> Command {
        self.avoids_browser = false;
        self
    }

    const fn stays_behind(mut self) -> Command {
        self.may_come_forward = false;
        self
    }

    const fn loads_project_when(mut self, when: fn(&Object) -> bool) -> Command {
        self.loads_project = when;
        self
    }

    /// It is about this server: Logic is left alone, and the journal does not mention it.
    const fn about_the_server(mut self) -> Command {
        self.avoids_browser = false;
        self.in_journal = false;
        self.without_screen().stays_behind()
    }

    pub fn run(&self, call: &Call) -> Outcome {
        match self.handler {
            Handler::Alone(run) => run(call),
            Handler::InLogic(run) => {
                run(call, &reach_logic(self.name, self.blocked, self.patience)?)
            }
            Handler::InProject(run) => run(
                call,
                &Session::open(self.name, self.blocked, self.patience)?,
            ),
        }
    }
}

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

fn action(p: &Object) -> String {
    params::text(p, &["action"]).to_lowercase()
}

fn a_step_loads_project(p: &Object) -> bool {
    let steps = p.get("steps").and_then(Value::as_array);
    steps.into_iter().flatten().any(|step| {
        let name = step["command"].as_str().unwrap_or("").to_lowercase();
        let given = step.get("params").or(Some(step)).and_then(Value::as_object);
        given.is_some_and(|g| find(&name).is_some_and(|c| (c.loads_project)(g)))
    })
}

pub static COMMANDS: &[Command] = &[
    alone("help", |c| help::help_command(c.params)).about_the_server(),
    alone("trace", |c| trace::trace_command(c.params)).about_the_server(),
    alone("support", |c| trace::support_command(c.params)).about_the_server(),
    alone("health", |_| Ok(health::report()))
        .without_screen()
        .stays_behind(),
    alone("batch", |c| batch::batch_command(c.params, c.runner))
        .without_screen()
        .loads_project_when(a_step_loads_project),
    in_project("compat", |_, s| Ok(ok(compat::check(&s.app, &s.main)))).stops_at_alert(),
    // Project
    alone("project", |c| actions::project_command(c.params))
        .tells_regions()
        .loads_project_when(|p| !["", "read", "save"].contains(&action(p).as_str())),
    alone("app", |c| process::app_command(c.params))
        .loads_project_when(|p| !["", "read"].contains(&action(p).as_str())),
    in_project("project_audit", |c, s| {
        audit::project::audit_command(&s.app, &s.main, c.params)
    })
    .needs_regions(),
    in_project("project_cleanup", |c, s| {
        audit::cleanup::project_cleanup_command(&s.app, &s.main, c.params)
    })
    .needs_regions(),
    alone("template", |c| {
        template::template_command(c.params, c.runner)
    })
    .in_browser()
    .needs_screen_when(params::confirmed),
    // Transport, time and view
    in_project("transport", |c, s| {
        playback::transport_command(&s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0),
    in_project("goto", |c, s| playback::goto_command(&s.main, c.params))
        .stops_at_alert()
        .patience(2.0),
    in_project("record", |c, s| {
        record::record_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0),
    in_project("control_bar", |c, s| {
        control_switches::control_bar_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0),
    in_project("panel", |c, s| panel::panel_command(&s.main, c.params))
        .stops_at_alert()
        .patience(2.0),
    in_project("cycle", |c, s| {
        cycle::cycle_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert(),
    in_project("tempo", |c, s| {
        tempo::tempo_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert(),
    in_project("tempo_event", |c, s| {
        tempo_event::tempo_event_command(&s.app, &s.main, c.params)
    })
    .stops_at_dialog(),
    in_project("marker", |c, s| {
        marker::marker_command(&s.app, &s.main, c.params)
    })
    .stops_at_dialog(),
    in_project("zoom", |c, s| zoom::zoom_command(&s.app, &s.main, c.params)).stops_at_dialog(),
    // Tracks
    in_project("tracks", |_, s| Ok(list::tracks_command(&s.main)))
        .tells_regions()
        .stays_behind(),
    in_project("track_select", |c, s| {
        track_select::track_select_command(&s.app, &s.main, c.params)
    })
    .tells_regions(),
    in_project("track_stack", |c, s| {
        stack::track_stack_command(&s.main, c.params)
    }),
    in_project("track_delete", |c, s| {
        delete::track_delete_command(&s.app, &s.main, c.params)
    })
    .needs_regions(),
    in_project("track_rename", |c, s| {
        single::track_command(&s.app, &s.main, c.command, c.params)
    })
    .stops_at_dialog(),
    in_project("track_duplicate", |c, s| {
        single::track_command(&s.app, &s.main, c.command, c.params)
    })
    .stops_at_dialog(),
    in_project("track_sort", |c, s| {
        sort::track_sort_command(&s.app, &s.main, c.params)
    })
    .stops_at_dialog(),
    in_project("new_tracks", |c, s| {
        new_tracks::new_tracks_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert(),
    // Regions
    in_project("select", |c, s| {
        select::select_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .needs_regions(),
    in_project("edit", |c, s| edit::edit_command(&s.app, &s.main, c.params))
        .stops_at_dialog()
        .needs_regions(),
    in_project("region_get", |c, s| {
        inspector::region_inspector_command(&s.app, &s.main, c.command, c.params)
    })
    .stops_at_alert()
    .needs_regions(),
    in_project("region_set", |c, s| {
        inspector::region_inspector_command(&s.app, &s.main, c.command, c.params)
    })
    .stops_at_alert()
    .needs_regions(),
    in_project("region_move", |c, s| {
        drag::region_gesture_command(&s.app, &s.main, c.command, c.params)
    })
    .stops_at_alert()
    .needs_regions(),
    in_project("region_resize", |c, s| {
        drag::region_gesture_command(&s.app, &s.main, c.command, c.params)
    })
    .stops_at_alert()
    .needs_regions(),
    in_project("region_menu", |c, s| {
        region_menu::region_menu_command(&s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0)
    .needs_regions(),
    in_project("stem_split", |c, s| {
        stem_split::stem_split_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0)
    .needs_regions(),
    in_project("automation_points", |c, s| {
        automation_points::automation_points_command(&s.app, &s.main, c.params)
    })
    .stops_at_dialog()
    .needs_regions(),
    in_project("session_player", |c, s| {
        session_player::session_player_command(&s.app, &s.main, c.params)
    })
    .stops_at_dialog(),
    // Sounds
    alone("library", |c| library::library_command(c.params))
        .in_browser()
        .needs_screen_when(|p| params::text(p, &["scan", "mode"]).to_lowercase() != "disk"),
    alone("instrument", |c| instrument::instrument_command(c.params)).in_browser(),
    alone("patch_save", |c| patch_save::patch_save_command(c.params)).in_browser(),
    // Mixer and routing
    in_project("mixer", |_, s| overview::overview(&s.app, &s.main))
        .stops_at_alert()
        .stays_behind(),
    in_project("fader", |c, s| {
        fader_pan::fader_pan_command(&s.main, c.command, c.params)
    })
    .stops_at_alert(),
    in_project("pan", |c, s| {
        fader_pan::fader_pan_command(&s.main, c.command, c.params)
    })
    .stops_at_alert(),
    in_project("mute", switch).stops_at_alert(),
    in_project("solo", switch).stops_at_alert(),
    in_project("arm", switch).stops_at_alert(),
    in_project("input_monitoring", switch).stops_at_alert(),
    in_project("automation_mode", |c, s| {
        automation_mode::automation_mode_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert(),
    alone("sends", route),
    alone("send", route),
    alone("send_level", route),
    alone("output", route),
    alone("input", route),
    alone("strip_menu", |c| {
        strip_setting::strip_setting_command(c.command, c.params)
    }),
    alone("strip_setting", |c| {
        strip_setting::strip_setting_command(c.command, c.params)
    }),
    // Plug-ins
    in_project("insert", |c, s| insert::insert_command(&s.app, c.params))
        .stops_at_alert()
        .patience(2.0),
    in_project("plugin_list", |c, s| {
        plugin_list::plugin_list_command(&s.app, c.params)
    })
    .stops_at_dialog(),
    in_project("eq_band", |c, _| eq_band::eq_band_command(c.params)).stops_at_dialog(),
    alone("open", plugin),
    alone("close", plugin),
    alone("view", plugin),
    alone("params", plugin),
    alone("set", plugin),
    alone("options", plugin),
    alone("preset_menu", plugin),
    alone("preset", plugin),
    alone("preset_save", plugin),
    alone("sidechain", plugin),
    alone("amplitube", |c| amplitube::amplitube_command(c.params)).without_screen(),
    // Import, bounce, export
    alone("midi", |c| midi::midi_command(c.params)).without_screen(),
    alone("import_audio", |c| {
        import_audio::import_audio_command(c.params)
    }),
    alone("import_stems", |c| {
        import_stems::import_stems_command(c.params, c.runner)
    }),
    in_project("import_midi", |c, s| {
        import_midi::import_midi_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0),
    in_project("export_midi", |c, s| {
        export_midi::export_midi_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0)
    .needs_regions(),
    in_project("region_notes", |c, s| {
        export_midi::region_notes_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0)
    .needs_regions(),
    in_project("sequence", |c, s| {
        sequence::sequence_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert()
    .patience(2.0),
    in_project("bounce", |c, s| {
        bounce::bounce_command(&s.app, &s.main, c.params)
    })
    .stops_at_dialog(),
    in_project("export_tracks", |c, s| {
        export_tracks::export_tracks_command(&s.app, &s.main, c.params)
    })
    .stops_at_dialog()
    .tells_regions(),
    alone("audio_analyze", |c| {
        audio_analyze::audio_analyze_command(c.params)
    })
    .without_screen()
    .stays_behind(),
    // Any menu, dialog, key command, gesture
    alone("find", |c| menu_find::find_command(c.params)).without_screen(),
    in_logic("menu", |c, app| {
        bar::menu_bar_command(app, c.command, c.params)
    })
    .stops_at_alert(),
    in_logic("menu_list", |c, app| {
        bar::menu_bar_command(app, c.command, c.params)
    })
    .stops_at_alert(),
    in_logic("dialog", |c, app| dialog::dialog_command(app, c.params))
        .loads_project_when(|p| action(p) == "press"),
    in_project("local_menu", |c, s| {
        local::local_menu_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert(),
    in_project("context_menu", |c, s| {
        context::context_menu_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert(),
    in_project("key_command", |c, s| {
        key_command::key_command_command(&s.app, c.params, false)
    })
    .stops_at_dialog(),
    in_project("undo", |c, s| {
        undo::undo_command(&s.app, c.command, c.params)
    })
    .stops_at_alert(),
    in_project("redo", |c, s| {
        undo::undo_command(&s.app, c.command, c.params)
    })
    .stops_at_alert(),
    in_project("mouse", |c, s| {
        mouse::mouse_command(&s.app, &s.main, c.params)
    })
    .stops_at_alert(),
];

fn switch(c: &Call, s: &Session) -> Outcome {
    switches::mute_solo_command(&s.app, &s.main, c.command, c.params)
}

fn route(c: &Call) -> Outcome {
    routing::routing_command(c.command, c.params)
}

fn plugin(c: &Call) -> Outcome {
    window::plugin_command(c.command, c.params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::registry;
    use serde_json::json;

    fn asks(name: &str, rule: fn(&Command) -> fn(&Object) -> bool, p: Value) -> bool {
        rule(find(name).unwrap())(p.as_object().unwrap())
    }

    #[test]
    fn every_command_is_described_and_served() {
        let mut served: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
        let mut described: Vec<&str> = registry::COMMANDS.iter().map(|c| c.name.as_str()).collect();
        served.sort_unstable();
        described.sort_unstable();
        assert_eq!(served, described);
    }

    #[test]
    fn a_locked_screen_only_stops_what_reads_logic() {
        let needs = |c, p| asks(c, |c| c.needs_screen, p);
        assert!(needs("mixer", json!({})) && needs("library", json!({"path": "Bass"})));
        assert!(!needs("library", json!({"scan": "disk"})) && !needs("health", json!({})));
    }

    #[test]
    fn commands_that_change_project() {
        let may = |c, p| asks(c, |c| c.loads_project, p);
        assert!(may("project", json!({"action": "open"})));
        assert!(!may("project", json!({"action": "save"})));
        assert!(!may("project", json!({})));
        assert!(may(
            "batch",
            json!({"steps": [{"command": "mixer"}, {"command": "app", "params": {"action": "quit"}}]})
        ));
        assert!(!may("batch", json!({"steps": [{"command": "mixer"}]})));
    }
}
