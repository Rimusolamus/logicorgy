use crate::catalog::registry;
use crate::commands::call::Runner;
use crate::commands::sounds::{instrument, patch_save};
use crate::commands::template::sheet::TemplateInfo;
use crate::commands::template::steps::{
    step_command, step_params, template_insert_unchanged, template_step_problem,
    template_track_target_is_created, Insert, TEMPLATE_STEPS_THAT_MOVE_STRIPS,
    TEMPLATE_STEPS_THAT_MOVE_TRACKS,
};
use crate::logic::app::project_window;
use crate::logic::{app, control_bar, strips, tracks};
use crate::shared::clock::elapsed;
use crate::shared::reply::{
    fail, number, object, ok, reply_of, unverified, Object, Outcome, Reply,
};
use crate::shared::{params, places};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

fn live_insert(track: i64, slot: i64) -> Option<Insert> {
    let strips = strips::mixer_strips(&app::app()?);
    let strip = strips.get(usize::try_from(track).ok()?)?;
    let plugin = strips::insert_slots(strip)
        .into_iter()
        .nth(usize::try_from(slot).ok()?)?
        .name?;
    (!plugin.is_empty()).then(|| (strip.description(), plugin))
}

pub fn live_tracks() -> Vec<(i64, String)> {
    project_window()
        .map(|main| tracks::track_headers(&main))
        .unwrap_or_default()
        .into_iter()
        .map(|h| (h.index as i64, h.name))
        .collect()
}

/// In the OPEN project, stopping at the first failure: what is done stays done, and is said. $created is the name of
/// the first track a former step created, $track its place when the command returns it; $strip and $slot are where the
/// last insert went.
pub fn template_run_steps(chosen: &TemplateInfo, runner: Runner) -> Outcome {
    let slug = &chosen.slug;
    if project_window().is_none() {
        return Err(fail("no_project_open", format!("the template '{slug}' works in the open project: open or create one first (project {{action: 'new', …}})")));
    }
    // First check, before any gesture, on the parameters as written: no variable is known yet.
    for step in &chosen.steps {
        let raw = step_params(step, &Object::new());
        if let Some(problem) = template_step_problem(step_command(step), &raw, None, None, None) {
            return Err(fail(
                "template_step_refused",
                format!("the template '{slug}': {problem}. Nothing done"),
            ));
        }
    }
    let started = Instant::now();
    let mut progress = Progress::default();
    let mut done: Vec<Value> = Vec::new();
    let mut o = object(
        json!({"tool": "logic", "command": "template", "template": slug, "title": chosen.title, "into": "current"}),
    );
    let mut last_read: Option<Object> = None;
    for (i, step) in chosen.steps.iter().enumerate() {
        let name = step_command(step);
        let optional = step.get("optional") == Some(&Value::Bool(true));
        let mut p = step_params(step, &progress.vars);
        if let Some(problem) = progress.problem(name, &p) {
            o.insert("steps".into(), done.into());
            o.insert("error".into(), "template_step_refused".into());
            o.insert(
                "hint".into(),
                format!(
                    "step {} refused: {problem}. What was done before it stays in the project",
                    i + 1
                )
                .into(),
            );
            return Err(unverified(o));
        }
        if name == "instrument" {
            p = progress.sound_to_load(&p);
        }
        let changes = registry::find(name).is_some_and(|c| c.changes);
        if changes {
            p.insert("confirmed".into(), true.into());
        }
        // Without the usual checks: the whole template was confirmed.
        let result = reply_of((runner.bare)(name, &p));
        let good = !result.is_error;
        let r = result.body;
        progress.learn(name, good, &r);
        let mut entry =
            json!({"step": i + 1, "command": name, "ok": good, "at": number(elapsed(started))});
        if !good {
            for key in ["error", "hint"] {
                if let Some(text) = r.get(key).filter(|v| v.is_string()) {
                    entry[key] = text.clone();
                }
            }
            if optional {
                entry["skipped"] = true.into();
            }
        }
        done.push(entry);
        if good {
            if !changes && ["project_audit", "mixer", "tracks"].contains(&name) {
                last_read = Some(r);
            }
        } else if !optional {
            o.insert("steps".into(), done.into());
            o.insert("failed_step".into(), r.into());
            o.insert("hint".into(), format!("step {} ({name}) failed: what was done before it stays in the project; fix the cause and finish by hand, or undo", i + 1).into());
            return Err(unverified(o));
        }
    }
    let total = elapsed(started);
    let applied = done.iter().filter(|d| d["ok"] == true).count();
    o.insert(
        "line".into(),
        format!(
            "{applied} of {} steps · {total:.1} s · verified",
            done.len()
        )
        .into(),
    );
    o.insert("steps".into(), done.into());
    o.insert("seconds".into(), number(total));
    if let Some(read) = last_read {
        o.insert("result".into(), read.into());
    }
    Ok(ok(o))
}

#[derive(Default)]
struct Progress {
    vars: Object,
    created_names: HashSet<String>,
    /// The plug-ins this template inserted, by "strip:slot". A rank is not an identity (a track created later shifts the
    /// Mixer): before each set the strip and slot are READ AGAIN and must bear the same names.
    inserted: HashMap<String, Insert>,
}

impl Progress {
    fn created_track(&self) -> Option<i64> {
        self.vars.get("$track").and_then(Value::as_i64)
    }

    /// Second check, on the FINAL parameters: exactly what the command will receive.
    fn problem(&self, name: &str, p: &Object) -> Option<String> {
        let places: HashSet<String> = self.inserted.keys().cloned().collect();
        let created = Some(&self.created_names);
        let problem = template_step_problem(name, p, created, Some(&places), self.created_track());
        if problem.is_some() {
            return problem;
        }
        let int = |key: &str| p.get(key).and_then(Value::as_i64);
        if name == "set" {
            let (t, s) = int("track").zip(int("slot"))?;
            let recorded = self.inserted.get(&format!("{t}:{s}"));
            return (!template_insert_unchanged(recorded, live_insert(t, s).as_ref())).then(|| format!("the mixer changed since this template inserted the plug-in (strip {t}, slot {s} no longer reads as it did): set refused"));
        }
        let is_ours = !["arm", "input_monitoring"].contains(&name)
            || template_track_target_is_created(
                int("track_index"),
                p.get("strip").and_then(Value::as_str),
                &self.created_names,
                &live_tracks(),
            );
        (!is_ours).then(|| format!("the track list no longer shows a track this template created at that place (or two tracks share its name): {name} refused"))
    }

    /// Loading a sound is rebuilt here from its two only fields: nothing else reaches the command.
    ///
    /// Two tracks may bear the created track's name (two new tracks take the same default sound), and instrument refuses a
    /// shared name. The place returned by THIS template's new_tracks is the right one, provided the header there bears that
    /// name. It comes from the engine, never from the template file.
    fn sound_to_load(&self, p: &Object) -> Object {
        let field = |key: &str| p.get(key).cloned().unwrap_or_else(|| "".into());
        let (patch, target) = (field("name"), field("track_name"));
        let wanted = target.as_str().unwrap_or("");
        let place = self.created_track().filter(|index| {
            !wanted.is_empty() && live_tracks().iter().any(|t| t.0 == *index && t.1 == wanted)
        });
        object(match place {
            Some(index) => json!({"name": patch, "index": index}),
            None => json!({"name": patch, "track_name": target}),
        })
    }

    fn learn(&mut self, name: &str, good: bool, r: &Object) {
        let int = |key: &str| r.get(key).and_then(Value::as_i64);
        // Only the commands that CREATE a track feed the variables: no other answer can forge them.
        if good && ["new_tracks", "import_midi", "sequence"].contains(&name) {
            let created: Option<Vec<String>> = r
                .get("created")
                .and_then(Value::as_array)
                .and_then(|a| a.iter().map(|n| n.as_str().map(String::from)).collect());
            if let Some(created) = created.filter(|c| !c.is_empty()) {
                self.vars
                    .insert("$created".into(), created[0].as_str().into());
                self.created_names.extend(created);
            }
            // A creation that returns no place makes the former one forgotten: $track is never older than $created.
            match int("created_track_index") {
                Some(index) => self.vars.insert("$track".into(), index.into()),
                None => self.vars.remove("$track"),
            };
        }
        if good && name == "insert" {
            if let (Some(t), Some(s)) = (int("track"), int("slot")) {
                let strip = r.get("strip").and_then(Value::as_str);
                if let Some(live) = live_insert(t, s).filter(|l| strip == Some(l.0.as_str())) {
                    self.vars.insert("$strip".into(), t.into());
                    self.vars.insert("$slot".into(), s.into());
                    self.inserted.insert(format!("{t}:{s}"), live);
                }
            }
        }
        if TEMPLATE_STEPS_THAT_MOVE_STRIPS.contains(&name) {
            self.inserted.clear();
            self.vars.remove("$strip");
            self.vars.remove("$slot");
        }
        if TEMPLATE_STEPS_THAT_MOVE_TRACKS.contains(&name) {
            self.vars.remove("$track");
        }
        // Logic gives the track the name of the patch it loads: under that name it is still the template's track.
        if good && name == "instrument" {
            if let Some(after) = r.get("track_after").and_then(Value::as_str) {
                if !after.is_empty() {
                    self.created_names.insert(after.into());
                }
            }
        }
    }
}

pub fn summary_line(tracks: &str, seconds: f64, verified: bool) -> Value {
    let state = if verified { "verified" } else { "check" };
    format!("{tracks} · {seconds:.1} s · {state}").into()
}

pub fn set_tempo(runner: Runner, bpm: i64) -> Reply {
    let p = object(json!({"bpm": bpm, "confirmed": true}));
    reply_of((runner.bare)("tempo", &p))
}

pub fn start_playing(runner: Runner) -> bool {
    let p = object(json!({"action": "play"}));
    !reply_of((runner.bare)("transport", &p)).is_error
}

/// Adds the template to the OPEN project. A region (the model's MIDI file) goes on a new track, then the patch is loaded on
/// that track (the region stays). The project's tempo changes only when tempo is given.
pub fn template_into_current(
    chosen: &TemplateInfo,
    tempo: Option<i64>,
    play: bool,
    p: &Object,
    runner: Runner,
) -> Outcome {
    let slug = &chosen.slug;
    let Some(midi) = &chosen.into_midi else {
        return Err(fail("mode_not_available", format!("the template '{slug}' has no MIDI file for into: 'current': open it as a new project (template {{name, confirmed: true}})")));
    };
    let Some(main) = project_window() else {
        return Err(fail("no_project_open", "into: 'current' needs an open project: call template {name, confirmed: true} to open the template as a new project"));
    };
    let started = Instant::now();
    let now = || number(elapsed(started));
    let mut o = object(
        json!({"tool": "logic", "command": "template", "template": slug, "title": chosen.title, "into": "current", "project": app::project_name(&main)}),
    );
    let mut steps = Object::new();
    let mut verified = true;
    // Checked before the tempo is touched, so that a refusal leaves the project as it was.
    let bar = params::int(p, &["bar"]).unwrap_or(1);
    if !(1..=9999).contains(&bar) {
        return Err(fail("invalid_params", "bar must be 1..9999"));
    }
    if let Some(tempo) = tempo {
        let set = set_tempo(runner, tempo);
        if set.is_error {
            return Err(set);
        }
        o.insert("tempo".into(), tempo.into());
        steps.insert("tempo_set".into(), now());
    }
    let imported = reply_of((runner.bare)(
        "import_midi",
        &object(json!({"path": midi.to_string_lossy(), "bar": bar, "confirmed": true})),
    ));
    steps.insert("region_placed".into(), now());
    let created = imported
        .body
        .get("created_track_index")
        .and_then(Value::as_i64);
    let failed_at = |stage: &str, mut r: Object| {
        r.insert("command".into(), "template".into());
        r.insert("template".into(), slug.as_str().into());
        r.insert("stage".into(), stage.into());
        r
    };
    let Some(track_index) = created.filter(|_| !imported.is_error) else {
        return Err(Reply {
            body: failed_at("region", imported.body),
            is_error: true,
        });
    };
    o.insert("track_index".into(), track_index.into());
    o.insert("bar".into(), bar.into());
    o.insert(
        "end_bar".into(),
        imported.body.get("end_bar").cloned().unwrap_or_default(),
    );
    if let Some(patch) = chosen.into_patch.as_ref().filter(|p| !p.is_empty()) {
        // The sound, when it comes with the template (a <patch>.patch folder beside it), is first put in the user's
        // Library. Never overwritten, and settings files only.
        let (installed, problem) = patch_save::install_template_patch(
            patch,
            &places::templates(),
            &patch_save::user_patch_folder(),
        );
        if let Some(problem) = problem {
            o.insert("error".into(), "patch_refused".into());
            o.insert("stage".into(), "patch".into());
            o.insert("hint".into(), format!("the region is on track {track_index}, but the sound of this template was not installed: {problem}").into());
            return Err(unverified(o));
        }
        if installed {
            o.insert("patch_installed".into(), patch.as_str().into());
            steps.insert("patch_installed".into(), now());
        }
        let loaded = reply_of(instrument::instrument_command(&object(
            json!({"name": patch, "index": track_index, "confirmed": true}),
        )));
        steps.insert("sound_loaded".into(), now());
        if loaded.is_error {
            let mut r = failed_at("sound", loaded.body);
            r.insert("track_index".into(), track_index.into());
            r.insert(
                "note".into(),
                format!("the region is on track {track_index}, but its sound was not loaded")
                    .into(),
            );
            return Err(Reply {
                body: r,
                is_error: true,
            });
        }
        o.insert("sound".into(), patch.as_str().into());
        o.insert(
            "track".into(),
            loaded.body.get("track_after").cloned().unwrap_or_default(),
        );
        verified = loaded.body.get("verified") != Some(&Value::Bool(false));
    }
    let ready = elapsed(started);
    steps.insert("ready".into(), number(ready));
    if play {
        if let Some(main) = project_window() {
            control_bar::goto_bar(&main, bar, 1);
            let playing = start_playing(runner);
            steps.insert("playing".into(), now());
            o.insert("playing".into(), playing.into());
        }
    }
    o.insert("seconds_at".into(), steps.into());
    o.insert("seconds".into(), number(ready));
    o.insert("line".into(), summary_line("1 track", ready, verified));
    o.insert("next".into(), "ask for one change now (make the kick drier, mute a part, another sound): the track is yours".into());
    if verified {
        Ok(ok(o))
    } else {
        Err(unverified(o))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_creation_feeds_the_variables() {
        let mut progress = Progress::default();
        progress.learn(
            "tracks",
            true,
            &object(json!({"created": ["Bass"], "created_track_index": 0})),
        );
        assert!(progress.vars.is_empty());
        progress.learn(
            "new_tracks",
            true,
            &object(json!({"created": ["Inst 1"], "created_track_index": 4})),
        );
        assert_eq!(progress.vars["$created"], "Inst 1");
        assert_eq!(progress.created_track(), Some(4));
        // The patch renames the track: it is still ours.
        progress.learn(
            "instrument",
            true,
            &object(json!({"track_after": "Warm Pad"})),
        );
        assert!(progress.created_names.contains("Warm Pad"));
        progress.learn("sequence", true, &object(json!({"created": ["Lead"]})));
        assert_eq!(progress.vars["$created"], "Lead");
        assert_eq!(progress.created_track(), None);
    }

    #[test]
    fn a_failed_creation_teaches_nothing() {
        let mut progress = Progress::default();
        progress.learn(
            "new_tracks",
            false,
            &object(json!({"created": ["Inst 1"], "created_track_index": 4})),
        );
        assert!(progress.vars.is_empty() && progress.created_names.is_empty());
    }
}
