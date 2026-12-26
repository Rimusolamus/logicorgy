//! A set of stems becomes a session: one named audio track per stem, all on the same bar, the project tempo set, the
//! sections as markers.
//!
//! Only files of this Mac are read; what the song's service knows (tempo, beats, sections) is given by the agent in
//! `analysis`. Everything goes through existing commands, each read back as usual. A stem already in place is skipped,
//! so an interrupted call is resumed by the same call.

use crate::catalog::registry;
use crate::commands::call::{Blocked, Runner, Session, PATIENCE};
use crate::commands::files::stem_plan::{refused, StemPlan};
use crate::commands::files::stem_song::{map_row, marker_rows, milliseconds, Song, TempoChoice};
use crate::commands::transport::tempo_event::tempo_text;
use crate::formats::audio::audio_seconds;
use crate::formats::stem_names;
use crate::formats::tempo_map::{Grid, TempoEvent, TempoMap};
use crate::formats::zip::{self, Entry};
use crate::logic::lists::list_window;
use crate::logic::own_windows::close_window;
use crate::logic::track_report::tracks_report;
use crate::logic::{app, file_panel, regions, timeline, tracks};
use crate::macos::ax::Element;
use crate::macos::files;
use crate::macos::paths::{composed, last_component};
use crate::macos::presence::keyboard_busy;
use crate::macos::system::wait_for;
use crate::shared::clock::{rounded, stamp, tenths};
use crate::shared::params::float;
use crate::shared::reply::{
    fail, number, object, ok, opt_number, unverified, with, Object, Outcome, Reply,
};
use crate::shared::{journal, params, places};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::Instant;

fn brief(body: &Object) -> Object {
    ["error", "hint", "dialog_text", "dialog_buttons", "stage"]
        .iter()
        .filter_map(|k| body.get(*k).map(|v| (k.to_string(), v.clone())))
        .collect()
}

fn joined(mut a: Object, b: Object) -> Object {
    a.extend(b);
    a
}

fn rows_of(body: &Object, key: &str) -> Vec<Object> {
    body.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .cloned()
        .collect()
}

fn whole_field(o: &Object, key: &str) -> Option<i64> {
    o.get(key).and_then(Value::as_f64).map(|d| d as i64)
}

fn text_field<'a>(o: &'a Object, key: &str) -> &'a str {
    o.get(key).and_then(Value::as_str).unwrap_or("")
}

fn is_on_bar_line(position: &str) -> bool {
    position
        .split(' ')
        .filter(|s| !s.is_empty())
        .skip(1)
        .all(|n| n == "1")
}

fn is_default_audio_name(name: &str) -> bool {
    name.strip_prefix("Audio ")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn region_names(track: &Object) -> Vec<String> {
    rows_of(track, "regions")
        .iter()
        .map(|r| text_field(r, "name").to_string())
        .collect()
}

pub fn import_stems_command(params: &Object, runner: Runner) -> Outcome {
    let started = Instant::now();
    let plan = StemPlan::read(params)?;
    let song = Song::read(params, &plan.source_name)?;
    let extraction = Extraction::of(&plan)?;
    let report = joined(describe(&plan, &song, &extraction), song.describe());
    if !file_panel::panel_reachable(&plan.folder, &places::user_home().to_string_lossy()) {
        return Err(fail("folder_not_reachable", format!("Logic's file panel cannot reach {}: put the stems under your home folder (not Library, not a hidden folder) or on a mounted volume{}", plan.folder, if plan.archive.is_some() { ", or give into: '/a/folder/there'" } else { "" })));
    }
    if params::boolean(params, &["dry_run"]) == Some(true) {
        return Ok(ok(dry_run(report, &song, &extraction)));
    }
    if !params::confirmed(params) {
        return Err(unconfirmed(&plan, &song, &extraction));
    }
    let Session { app, main } = Session::open("import_stems", Blocked::ByAlert, PATIENCE)?;
    let budget = float(params.get("max_seconds"))
        .unwrap_or(110.0)
        .clamp(20.0, 900.0);
    let import = Import {
        plan: &plan,
        song: &song,
        runner,
        app,
        main,
        started,
        budget,
        report,
    };
    import.run(&extraction)
}

/// The files of the zip that are not beside it yet.
struct Extraction<'a> {
    files: Vec<(&'a Entry, &'a String)>,
    bytes: u64,
}

impl<'a> Extraction<'a> {
    fn of(plan: &'a StemPlan) -> Outcome<Extraction<'a>> {
        let mut files = Vec::new();
        for (file, entry) in plan.files.iter().zip(&plan.entries) {
            match fs::symlink_metadata(file) {
                Ok(m) if m.len() == entry.size => {}
                Ok(_) => return Err(fail("file_exists", format!("{file} already exists with another size than in the archive: nothing is overwritten. Give into: '/another/folder', or remove that file"))),
                Err(_) => files.push((entry, file)),
            }
        }
        let bytes = files.iter().map(|(e, _)| e.size).sum();
        Ok(Extraction { files, bytes })
    }

    fn write(&self, archive: &Path, folder: &str) -> Outcome<()> {
        fs::create_dir_all(folder).map_err(|e| {
            fail(
                "write_failed",
                format!("the folder {folder} could not be created: {e}"),
            )
        })?;
        if let Some(free) = files::free_space(folder).filter(|f| *f < self.bytes + 200_000_000) {
            return Err(fail("disk_full", format!("the stems need {} MB and the disk of {folder} has {} MB free: give into: '/a/folder/on/another/disk'", self.bytes / 1_000_000, free / 1_000_000)));
        }
        for (entry, destination) in &self.files {
            zip::extract(entry, archive, Path::new(destination)).map_err(refused)?;
        }
        Ok(())
    }
}

fn describe(plan: &StemPlan, song: &Song, extraction: &Extraction) -> Object {
    let stems: Vec<Value> = plan
        .files
        .iter()
        .zip(&plan.tracks)
        .map(|(f, t)| json!({"file": last_component(f), "track": t}))
        .collect();
    let mut o = object(json!({
        "tool": "logic", "command": "import_stems", "bar": song.at_bar, "stems": stems, "stems_folder": plan.folder,
    }));
    if plan.archive.is_some() {
        let to_extract = extraction.files.len();
        o.insert("archive".into(), json!({"to_extract": to_extract, "already_there": plan.files.len() - to_extract, "bytes_to_write": extraction.bytes}));
    }
    o
}

fn dry_run(mut o: Object, song: &Song, extraction: &Extraction) -> Object {
    o.insert("dry_run".into(), true.into());
    o.insert(
        "markers".into(),
        marker_rows(&song.markers(song.bpm)).into(),
    );
    if song.sections_need_a_tempo() {
        o.insert("markers_note".into(), "sections are given in seconds: their bars will be computed from the project tempo when the command runs".into());
    }
    let writes = match extraction.files.len() {
        0 => String::new(),
        n => format!("{n} file(s) are written to stems_folder; "),
    };
    let at_bar = song.at_bar;
    let tempo = match (song.written_map(), song.one_tempo()) {
        (Some(map), _) => format!(
            "; {} tempo event(s) are written from bar {at_bar} (tempo_map)",
            map.events.len()
        ),
        (None, Some(t)) => format!(
            "; the project tempo becomes {t} if the project holds no region yet (or tempo: 'set')"
        ),
        (None, None) => String::new(),
    };
    o.insert("note".into(), format!("nothing was done. With confirmed: true: {writes}one audio track per stem is created, named, and its file placed at bar {at_bar}{tempo}").into());
    o
}

fn unconfirmed(plan: &StemPlan, song: &Song, extraction: &Extraction) -> Reply {
    let writes = match extraction.files.len() {
        0 => String::new(),
        n => format!(", writes {n} file(s) to {}", plan.folder),
    };
    let tempo = match (song.written_map(), song.one_tempo()) {
        (Some(map), _) => format!(", and writes a tempo map of {} event(s)", map.events.len()),
        (None, Some(t)) => format!(", and may set the project tempo to {t}"),
        (None, None) => String::new(),
    };
    fail("confirmation_required", format!("import_stems creates {} audio track(s) in the open project{writes}{tempo}: call again with confirmed: true (dry_run: true shows the plan first)", plan.files.len()))
}

struct Pace {
    guess: f64,
    spent: f64,
    timed: u32,
}

impl Pace {
    fn new(guess: f64) -> Pace {
        Pace {
            guess,
            spent: 0.0,
            timed: 0,
        }
    }

    fn add(&mut self, began: Instant) {
        self.spent += began.elapsed().as_secs_f64();
        self.timed += 1;
    }

    fn next(&self) -> f64 {
        if self.timed == 0 {
            self.guess
        } else {
            self.spent / f64::from(self.timed)
        }
    }
}

struct Step {
    good: bool,
    body: Object,
}

struct Import<'a> {
    plan: &'a StemPlan,
    song: &'a Song,
    runner: Runner,
    app: Element,
    main: Element,
    started: Instant,
    /// Seconds after which nothing new is begun: the same call, made again, goes on from there.
    budget: f64,
    report: Object,
}

impl Import<'_> {
    fn run(mut self, extraction: &Extraction) -> Outcome {
        let (plan, song) = (self.plan, self.song);
        if let Some(archive) = plan
            .archive
            .as_ref()
            .filter(|_| !extraction.files.is_empty())
        {
            extraction.write(archive, &plan.folder)?;
            self.put("extracted", extraction.files.len());
            self.put("extract_seconds", tenths(self.started));
        }
        let before = rows_of(&tracks_report(&self.main), "tracks");
        let had_regions = !regions::regions(&self.main).0.is_empty();

        // The tempo first: a stem laid at another tempo than its own no longer falls on the grid.
        let mut takes_our_tempo = false;
        if let Some(map) = song.written_map() {
            takes_our_tempo = true;
            let left = self.write_tempo_map(map)?;
            if left > 0 {
                self.put("complete", false);
                self.put("seconds", tenths(self.started));
                self.put("hint", format!("the time budget (max_seconds: {}) was reached while writing the tempo map, {left} event(s) left: call import_stems again with the same parameters, what is already right is skipped", self.budget as i64));
                return Ok(ok(self.report));
            }
        } else if let Some(bpm) = song.bpm {
            takes_our_tempo = match song.tempo {
                TempoChoice::Set => true,
                TempoChoice::Unsaid => !had_regions,
                TempoChoice::Keep | TempoChoice::Map => false,
            };
            let row = if takes_our_tempo {
                self.set_tempo(bpm)?
            } else {
                let kept = if song.tempo == TempoChoice::Keep {
                    "tempo: 'keep'"
                } else {
                    "the project already holds regions: its tempo is not changed without tempo: 'set'"
                };
                json!({"bpm": number(bpm), "changed": false, "kept": kept})
            };
            self.put("tempo", row);
        }

        let (mut all_good, remaining) = self.import_all(&before);
        if all_good && remaining.is_empty() {
            let tempo = if takes_our_tempo {
                song.bpm
            } else {
                self.project_tempo().or(song.bpm)
            };
            all_good = self.place_markers(tempo);
        }

        let after = rows_of(&tracks_report(&self.main), "tracks");
        let seen = self.stems_in_place(&after);
        self.put("read_back", json!({"stems_seen_in_track_list": seen, "of": plan.files.len(), "note": "only the tracks shown in the track list are read: a taller Logic window shows more"}));
        let mut lengths_hold = true;
        if let Some(map) = song.written_map() {
            if song.beats_per_bar == 4 && all_good && remaining.is_empty() {
                lengths_hold = self.check_lengths(map, &after);
            }
        }
        self.put("seconds", tenths(self.started));
        self.finish(
            all_good,
            remaining,
            seen == plan.files.len() && lengths_hold,
        )
    }

    fn finish(mut self, all_good: bool, remaining: Vec<String>, read_back: bool) -> Outcome {
        let late = |g: &&Grid| g.first_downbeat > 0.02;
        if let Some(grid) = self.song.grid.as_ref().filter(late) {
            if self.song.written_map().is_none() {
                self.put("downbeat_note", format!("the first downbeat is {} ms after the start of the files: the music sits that much after Logic's bar lines", milliseconds(grid.first_downbeat)));
            }
        }
        if !remaining.is_empty() {
            self.put("complete", false);
            self.put("hint", format!("the time budget (max_seconds: {}) was reached with {} stem(s) left: call import_stems again with the same parameters, the stems already in are skipped", self.budget as i64, remaining.len()));
            self.put("remaining", remaining);
            return Ok(if all_good {
                ok(self.report)
            } else {
                unverified(self.report)
            });
        }
        self.put("complete", all_good);
        if !all_good {
            self.put("hint", "one step did not succeed (see results): what was done stays in the project. Fix the cause, then call again with the same parameters: the stems already in are skipped");
            return Ok(unverified(self.report));
        }
        if !read_back {
            self.put("verified", false);
        }
        Ok(ok(self.report))
    }

    fn put(&mut self, key: &str, value: impl Into<Value>) {
        self.report.insert(key.into(), value.into());
    }

    fn is_out_of_time(&self, pace: &Pace) -> bool {
        self.started.elapsed().as_secs_f64() + pace.next() > self.budget
    }

    /// With the command's own checks, and noted in the journal as in batch.
    fn step(&self, name: &str, given: Value) -> Step {
        let given = object(given);
        let opens_a_menu = registry::find(name).is_some_and(|s| s.quiet);
        if opens_a_menu && keyboard_busy(60.0) {
            let body = object(
                json!({"error": "user_busy", "hint": format!("the user has been typing for 60 s: {name} opens a Logic menu, which would capture the keyboard")}),
            );
            return Step { good: false, body };
        }
        let (at, began) = (stamp(), Instant::now());
        let reply = (self.runner.checked)(name, &given);
        // The step has reset what our own walks must stay out of.
        app::skip_browser(&self.main);
        journal::add(at, &format!("import_stems › {name}"), &given, &reply, began);
        let success = reply.body.get("success").and_then(Value::as_bool);
        Step {
            good: success.unwrap_or(!reply.is_error),
            body: reply.body,
        }
    }

    fn stopped(&self, hint: impl Into<String>, extra: Value) -> Reply {
        let mut body = joined(self.report.clone(), object(extra));
        body.insert("seconds".into(), tenths(self.started));
        body.insert("hint".into(), hint.into().into());
        unverified(body)
    }

    fn project_tempo(&self) -> Option<f64> {
        let shown = self.step("tempo", json!({}));
        shown.body.get("bpm").and_then(Value::as_f64)
    }

    fn set_tempo(&self, bpm: f64) -> Outcome<Value> {
        let current = self.project_tempo();
        if current.is_some_and(|c| (c - bpm).abs() < 0.00005) {
            return Ok(json!({"bpm": number(bpm), "changed": false}));
        }
        let set = self.step("tempo", json!({"bpm": bpm, "confirmed": true}));
        let row = json!({"bpm": number(bpm), "changed": set.good, "before": opt_number(current)});
        if set.good {
            return Ok(row);
        }
        Err(self.stopped(
            format!("the project tempo could not be set to {}: nothing was imported (stems placed at another tempo would not sit on the grid). Set it yourself with tempo, or call again with tempo: 'keep'", tempo_text(bpm)),
            json!({"tempo": joined(object(row), brief(&set.body))}),
        ))
    }

    /// The Tempo List is opened once for the whole map: each tempo_event finds it open. Returns how many events are
    /// left when the time runs out.
    fn write_tempo_map(&mut self, map: &TempoMap) -> Outcome<usize> {
        let tempo_list = || list_window(&self.app, " - Tempo");
        let mut opened_by_us = false;
        if tempo_list().is_none() {
            self.step(
                "local_menu",
                json!({"menu": "Edit", "area": "tracks", "path": "Tempo > Show Tempo List", "confirmed": true}),
            );
            opened_by_us = wait_for(30, 100, tempo_list).is_some();
        }
        let result = self.write_events(map);
        if let Some(list) = tempo_list().filter(|_| opened_by_us) {
            close_window(&list);
        }
        let (row, left) = result?;
        self.put("tempo_map", row);
        Ok(left)
    }

    fn write_events(&self, map: &TempoMap) -> Outcome<(Object, usize)> {
        let listed = self.step("tempo_event", json!({}));
        if !listed.good || !listed.body.get("events").is_some_and(Value::is_array) {
            return Err(self.stopped(
                "the Tempo List could not be read: nothing was changed",
                json!({"tempo_map": joined(map_row(map), brief(&listed.body))}),
            ));
        }
        let existing = rows_of(&listed.body, "events");
        let bar_of = |e: &Object| whole_field(e, "bar").unwrap_or(0);
        let foreign: Vec<&Object> = existing
            .iter()
            .filter(|e| {
                let bar = bar_of(e);
                let is_ours = map.events.iter().any(|m| m.bar == bar)
                    && is_on_bar_line(text_field(e, "position"));
                bar >= self.song.at_bar && !is_ours
            })
            .collect();
        if !foreign.is_empty() {
            return Err(self.stopped(
                "the project already holds tempo changes that are not part of this map (tempo_map.other_events): delete them first (tempo_event {action: 'delete', bar}), or call again with tempo: 'keep' or 'set'. Nothing was changed",
                json!({"tempo_map": with(map_row(map), json!({"other_events": foreign}))}),
            ));
        }
        let (mut written, mut already_there, mut left) = (0, 0, 0);
        let mut pace = Pace::new(8.0);
        for (n, event) in map.events.iter().enumerate() {
            let now = existing.iter().find(|e| bar_of(e) == event.bar);
            let value = now.and_then(|e| e.get("bpm")).and_then(Value::as_f64);
            if value.is_some_and(|v| (v - event.bpm).abs() < 0.00006) {
                already_there += 1;
                continue;
            }
            if written > 0 && self.is_out_of_time(&pace) {
                left = map.events.len() - n;
                break;
            }
            let began = Instant::now();
            let done = self.write_event(event, now.is_some());
            if !done.good {
                let progress = object(json!({"written": written, "already_there": already_there}));
                return Err(self.stopped(
                    format!("the tempo event at bar {} ({}) could not be written: the map is incomplete. Call again with the same parameters to continue (events already right are skipped), or with tempo: 'keep'", event.bar, tempo_text(event.bpm)),
                    json!({"tempo_map": joined(joined(map_row(map), brief(&done.body)), progress)}),
                ));
            }
            written += 1;
            pace.add(began);
        }
        let mut row = with(
            map_row(map),
            json!({"written": written, "already_there": already_there}),
        );
        if left > 0 {
            row.insert("left".into(), left.into());
        }
        Ok((row, left))
    }

    fn write_event(&self, event: &TempoEvent, exists: bool) -> Step {
        if event.bar == 1 {
            return self.step("tempo", json!({"bpm": event.bpm, "confirmed": true}));
        }
        let action = if exists { "set" } else { "create" };
        self.step(
            "tempo_event",
            json!({"action": action, "bar": event.bar, "bpm": event.bpm, "confirmed": true}),
        )
    }

    /// Returns whether all succeeded, and the files the time budget left out.
    fn import_all(&mut self, before: &[Object]) -> (bool, Vec<String>) {
        let plan = self.plan;
        let present: Vec<(String, Vec<String>)> = before
            .iter()
            .map(|row| (text_field(row, "name").to_string(), region_names(row)))
            .collect();
        let (already_in, pending): (Vec<usize>, Vec<usize>) = (0..plan.files.len())
            .partition(|i| stem_names::is_already_in(&plan.files[*i], &plan.tracks[*i], &present));
        let mut rows: Vec<Object> = already_in
            .iter()
            .map(|i| object(json!({"file": last_component(&plan.files[*i]), "track": plan.tracks[*i], "status": "already_in"})))
            .collect();
        // A new project comes with an empty audio track: the first stem takes it, instead of leaving a dead track on top.
        let mut takes_empty_track = matches!(before, [only]
            if region_names(only).is_empty() && is_default_audio_name(text_field(only, "name")));
        let mut remaining = Vec::new();
        let mut imported = 0;
        let mut all_good = true;
        let mut pace = Pace::new(14.0);
        for (position, index) in pending.iter().enumerate() {
            if position > 0 && self.is_out_of_time(&pace) {
                remaining = pending[position..]
                    .iter()
                    .map(|i| last_component(&plan.files[*i]))
                    .collect();
                break;
            }
            let began = Instant::now();
            match self.import_stem(*index, std::mem::take(&mut takes_empty_track)) {
                Ok(row) => {
                    imported += 1;
                    rows.push(row);
                }
                Err(row) => {
                    rows.push(row);
                    all_good = false;
                    break;
                }
            }
            pace.add(began);
        }
        self.put("imported", imported);
        self.put("already_in", already_in.len());
        self.put("results", rows);
        (all_good, remaining)
    }

    /// `Err` when any step failed, the renaming included: a stem without its name could be imported a second time when
    /// the call is resumed.
    fn import_stem(&self, index: usize, takes_empty_track: bool) -> Result<Object, Object> {
        let began = Instant::now();
        let (file, track) = (&self.plan.files[index], &self.plan.tracks[index]);
        let at_bar = self.song.at_bar;
        let mut row = object(json!({"file": last_component(file), "track": track}));
        let failed_at = |row: &Object, at: &str, body: &Object| {
            let row = with(row.clone(), json!({"status": "failed", "at": at}));
            joined(row, brief(body))
        };

        let target = if takes_empty_track && self.step("track_select", json!({"index": 0})).good {
            row.insert("reused_empty_track".into(), true.into());
            0
        } else {
            let created = self.step(
                "new_tracks",
                json!({"type": "audio", "count": 1, "confirmed": true}),
            );
            if !created.good {
                return Err(failed_at(&row, "new_tracks", &created.body));
            }
            whole_field(&created.body, "created_track_index")
                .or_else(|| self.selected_track())
                .ok_or_else(|| failed_at(&row, "new_tracks", &object(json!({"hint": "the new track was created but its place in the track list could not be read"}))))?
        };
        row.insert("track_index".into(), target.into());

        let moved = self.step("goto", json!({"bar": at_bar}));
        if !moved.good {
            return Err(failed_at(&row, "goto", &moved.body));
        }
        let imported = self.step(
            "import_audio",
            json!({"path": file, "tempo": "keep", "confirmed": true}),
        );
        let region = imported.body.get("region").and_then(Value::as_object);
        let landed = region.and_then(|r| {
            Some((
                whole_field(r, "track_index")?,
                whole_field(r, "start_bar")?,
                whole_field(r, "end_bar").unwrap_or(0),
            ))
        });
        let Some((landed_track, landed_bar, end_bar)) = landed.filter(|_| imported.good) else {
            return Err(failed_at(&row, "import_audio", &imported.body));
        };
        row.insert(
            "region".into(),
            json!({"start_bar": landed_bar, "end_bar": end_bar, "track_index": landed_track}),
        );
        if landed_track != target || landed_bar != at_bar {
            return Err(with(
                row,
                json!({"status": "misplaced", "hint": format!("the file was imported, but Logic put it on track {landed_track} at bar {landed_bar} instead of track {target} at bar {at_bar}: nothing more was imported")}),
            ));
        }

        let renamed = self.step(
            "track_rename",
            json!({"index": target, "to": track, "confirmed": true}),
        );
        row.insert("seconds".into(), tenths(began));
        if renamed.good {
            row.insert("status".into(), "imported".into());
            return Ok(row);
        }
        row.extend(brief(&renamed.body));
        row.insert("status".into(), "imported_not_renamed".into());
        Err(row)
    }

    fn selected_track(&self) -> Option<i64> {
        tracks::track_headers(&self.main)
            .iter()
            .find(|h| h.element.flag("AXSelected") == Some(true))
            .map(|h| h.index as i64)
    }

    fn place_markers(&mut self, tempo: Option<f64>) -> bool {
        let wanted = self.song.markers(tempo);
        if wanted.is_empty() {
            return true;
        }
        let existing: Vec<i64> = rows_of(&self.step("marker", json!({})).body, "markers")
            .iter()
            .filter_map(|m| whole_field(m, "bar"))
            .collect();
        let missing: Vec<Value> = wanted
            .iter()
            .filter(|m| !existing.contains(&m.bar))
            .map(|m| json!({"bar": m.bar, "name": m.name}))
            .collect();
        let mut info = object(
            json!({"planned": marker_rows(&wanted), "already_there": wanted.len() - missing.len()}),
        );
        let mut good = true;
        if !missing.is_empty() {
            let made = self.step(
                "marker",
                json!({"action": "create", "confirmed": true, "markers": missing}),
            );
            good = made.good;
            let created = if good { missing.len() } else { 0 };
            info.insert("created".into(), created.into());
            if !good {
                info.extend(brief(&made.body));
            }
        }
        self.put("markers", info);
        good
    }

    fn is_track_of(&self, row: &Object, index: usize) -> bool {
        composed(text_field(row, "name")) == composed(&self.plan.tracks[index])
    }

    fn stems_in_place(&self, after: &[Object]) -> usize {
        let starts_there = |r: &Object| whole_field(r, "start_bar") == Some(self.song.at_bar);
        (0..self.plan.files.len())
            .filter(|i| {
                after.iter().any(|row| {
                    self.is_track_of(row, *i) && rows_of(row, "regions").iter().any(starts_there)
                })
            })
            .count()
    }

    /// A file lasts what it lasts, so its end, read in bars, must fall where the tempo map says. Otherwise Logic stretched
    /// the audio (Flex & Follow), or the project's map is not the one just written.
    fn check_lengths(&mut self, map: &TempoMap, after: &[Object]) -> bool {
        let at_bar = self.song.at_bar as f64;
        let ends: Vec<(i64, f64)> = regions::region_help_texts(&self.main)
            .iter()
            .filter_map(|(track, help)| {
                let (start, end, _) = timeline::region_bounds(help)?;
                ((start - at_bar).abs() < 0.001).then_some((*track as i64, end))
            })
            .collect();
        let (mut checked, mut as_expected, mut worst) = (0, 0, 0f64);
        for (i, file) in self.plan.files.iter().enumerate() {
            let track = after
                .iter()
                .find(|row| self.is_track_of(row, i))
                .and_then(|row| whole_field(row, "index"));
            let end = ends.iter().find(|(t, _)| Some(*t) == track);
            let (Some((_, end)), Some(seconds)) = (end, audio_seconds(file)) else {
                continue;
            };
            let gap = (end - map.bar(seconds)).abs();
            checked += 1;
            worst = worst.max(gap);
            if gap <= 0.05 {
                as_expected += 1;
            }
        }
        if checked == 0 {
            return true;
        }
        let mut check = json!({"regions_checked": checked, "end_where_the_map_says": as_expected, "largest_gap_bars": number(rounded(worst, 3))});
        if as_expected < checked {
            check["note"] = "a region does not end where the tempo map puts the end of its file: Logic stretched the audio (Flex & Follow on the region), or the project's tempo map is not the one written here. Read tempo_event {} and the region's Flex & Follow setting".into();
        }
        self.put("length_check", check);
        as_expected == checked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_readings() {
        assert!(is_on_bar_line("4 1 1 1"));
        assert!(!is_on_bar_line("4 2 1 1"));
        assert!(is_default_audio_name("Audio 1"));
        assert!(!is_default_audio_name("Audio 1b"));
        assert!(!is_default_audio_name("Audio "));
    }

    #[test]
    fn the_pace_is_the_average_once_known() {
        let mut pace = Pace::new(14.0);
        assert_eq!(pace.next(), 14.0);
        pace.add(Instant::now());
        assert!(pace.next() < 1.0);
    }
}
