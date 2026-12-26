//! What the caller knows of the song a set of stems comes from: its tempo, beats, sections and key.

use crate::commands::transport::tempo_event::tempo_text;
use crate::formats::tempo_map::{self, Grid, Marker, TempoMap};
use crate::shared::clock::rounded;
use crate::shared::params::{self, array_param, float, object_param, whole_number};
use crate::shared::reply::{fail, number, object, Object, Outcome, Reply};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TempoChoice {
    /// The tempo is set only when the project holds no region yet.
    Unsaid,
    Set,
    Keep,
    Map,
}

pub struct Song {
    pub at_bar: i64,
    pub beats_per_bar: i64,
    pub bpm: Option<f64>,
    bpm_source: String,
    pub tempo: TempoChoice,
    pub grid: Option<Grid>,
    /// Computed as soon as the beats are known, to say what it would bring; written only when it is asked for.
    map: Option<TempoMap>,
    key: Option<String>,
    /// Seconds from the start of the files, and name.
    sections: Vec<(f64, String)>,
    markers_by_bar: Vec<Marker>,
    wants_markers: bool,
}

fn invalid(hint: &str) -> Reply {
    fail("invalid_params", hint)
}

fn first_of(o: &Object, keys: &[&str]) -> Option<Value> {
    keys.iter().find_map(|k| o.get(*k).cloned())
}

pub fn milliseconds(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

fn read_beats(given: Option<&Value>) -> Vec<(f64, i64)> {
    array_param(given)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            let o = item.as_object()?;
            let time = float(first_of(o, &["time_s", "time"]).as_ref())
                .filter(|t| (0.0..=86_400.0).contains(t))?;
            let position = whole_number(first_of(o, &["bar_position", "position"]).as_ref());
            Some((time, position.unwrap_or(0)))
        })
        .collect()
}

fn read_sections(given: Option<Vec<Value>>) -> (Vec<Marker>, Vec<(f64, String)>) {
    let (mut by_bar, mut by_time) = (Vec::new(), Vec::new());
    for item in given.unwrap_or_default() {
        let Some(o) = item.as_object() else { continue };
        let name = first_of(o, &["name", "label"]);
        let name = name.as_ref().and_then(Value::as_str).unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let name: String = name.chars().take(64).collect();
        if let Some(bar) = whole_number(o.get("bar")).filter(|b| (1..=9999).contains(b)) {
            by_bar.push(Marker {
                bar,
                name,
                off_beats: 0.0,
            });
        } else if let Some(start) = float(first_of(o, &["start_s", "seconds", "start"]).as_ref()) {
            by_time.push((start, name));
        }
    }
    (by_bar, by_time)
}

impl Song {
    pub fn read(params: &Object, source_name: &str) -> Outcome<Song> {
        let analysis = object_param(params.get("analysis")).unwrap_or_default();
        let given = |key: &str| {
            [params, &analysis]
                .into_iter()
                .find_map(|o| o.get(key).filter(|v| !v.is_null()))
        };
        let at_bar = params::int(params, &["bar"]).unwrap_or(1);
        if !(1..=9999).contains(&at_bar) {
            return Err(invalid("bar must be 1..9999"));
        }
        let beats_per_bar =
            given("time_signature").map_or(4, |v| whole_number(Some(v)).unwrap_or(0));
        if !(1..=16).contains(&beats_per_bar) {
            return Err(invalid(
                "time_signature is the number of beats in a bar (1..16; 4 by default)",
            ));
        }
        let beats = read_beats(given("beats"));
        let grid = tempo_map::grid(&beats);
        let in_range = |b: &f64| (5.0..=990.0).contains(b);
        let asked = float(params.get("bpm"));
        let (bpm, bpm_source) = if let Some(asked) = asked {
            if !in_range(&asked) {
                return Err(invalid("bpm must be a number from 5 to 990"));
            }
            (Some(rounded(asked, 4)), "bpm".to_string())
        } else if let Some(grid) = &grid {
            let source = format!("beats ({} beats, least squares)", grid.beats);
            (Some(grid.bpm), source)
        } else if let Some(stated) = float(analysis.get("bpm")).filter(in_range) {
            (Some(rounded(stated, 4)), "analysis.bpm".into())
        } else {
            let source = "name of the archive or folder".into();
            (tempo_map::bpm(source_name), source)
        };
        let tempo = match params::text(params, &["tempo"]).to_lowercase().as_str() {
            "" => TempoChoice::Unsaid,
            "set" => TempoChoice::Set,
            "keep" => TempoChoice::Keep,
            "map" => TempoChoice::Map,
            _ => return Err(invalid("tempo must be 'set' (the project takes the stems' tempo), 'map' (a tempo map that follows the song's beats) or 'keep'; without it the tempo is set only when the project holds no region yet")),
        };
        let map = tempo_map::tempo_map(&beats, beats_per_bar, at_bar, 10.0, 48);
        if tempo == TempoChoice::Map {
            if asked.is_some() {
                return Err(invalid("tempo: 'map' follows the beats: give either bpm (one tempo) or tempo: 'map', not both"));
            }
            if map.is_none() {
                return Err(invalid("tempo: 'map' needs the song's beats in order (beats: [{time_s, bar_position}], at the top level or inside analysis), at least three bars of them. Without beats, give bpm or use tempo: 'set'"));
            }
        }
        let listed = array_param(params.get("markers")).or_else(|| array_param(given("sections")));
        let (markers_by_bar, sections) = read_sections(listed);
        let key = given("key").and_then(Value::as_str).unwrap_or("");
        Ok(Song {
            at_bar,
            beats_per_bar,
            bpm,
            bpm_source,
            tempo,
            grid,
            map,
            key: (!key.is_empty()).then(|| key.to_string()),
            sections,
            markers_by_bar,
            wants_markers: params::boolean(params, &["markers"]) != Some(false),
        })
    }

    pub fn written_map(&self) -> Option<&TempoMap> {
        self.map.as_ref().filter(|_| self.tempo == TempoChoice::Map)
    }

    pub fn one_tempo(&self) -> Option<String> {
        self.bpm
            .filter(|_| self.tempo != TempoChoice::Keep)
            .map(tempo_text)
    }

    pub fn sections_need_a_tempo(&self) -> bool {
        self.bpm.is_none() && !self.sections.is_empty()
    }

    pub fn markers(&self, tempo: Option<f64>) -> Vec<Marker> {
        if !self.wants_markers {
            return Vec::new();
        }
        let mut all = self.markers_by_bar.clone();
        if let Some(map) = self.written_map() {
            all.extend(tempo_map::markers_from_map(&self.sections, map));
        } else if let Some(tempo) = tempo {
            let (beats, bar) = (self.beats_per_bar, self.at_bar);
            all.extend(tempo_map::markers(&self.sections, tempo, beats, bar));
        }
        all.sort_by_key(|m| m.bar);
        all.dedup_by_key(|m| m.bar);
        all
    }

    pub fn describe(&self) -> Object {
        let mut o = Object::new();
        if let Some(bpm) = self.bpm {
            let source = if self.tempo == TempoChoice::Map {
                "average of the beats, for information: the tempo map below is what is written"
            } else {
                &self.bpm_source
            };
            o.insert("bpm".into(), number(bpm));
            o.insert("bpm_source".into(), source.into());
        }
        if let Some(grid) = &self.grid {
            let first = (grid.first_downbeat * 10_000.0).round() / 10.0;
            o.insert("grid".into(), json!({"bpm": number(grid.bpm), "first_downbeat_ms": number(first), "max_off_ms": number(grid.max_off_ms)}));
        }
        if let Some(map) = self.written_map() {
            o.insert("tempo_map".into(), map_row(map).into());
        } else if let (Some(grid), Some(map)) = (&self.grid, &self.map) {
            let off_the_lines = grid.max_off_ms > 25.0 || grid.first_downbeat > 0.02;
            if self.tempo != TempoChoice::Keep && off_the_lines {
                o.insert("grid_note".into(), format!("with one tempo the music will not sit on Logic's bar lines: the song's beats move up to {} ms around a regular grid, and its first downbeat is {} ms after the start of the files. tempo: 'map' writes {} tempo event(s) instead, which keep every bar line within {} ms of the song's downbeats", grid.max_off_ms.round() as i64, milliseconds(grid.first_downbeat), map.events.len(), map.max_off_ms.ceil() as i64).into());
            }
        }
        if let Some(key) = &self.key {
            o.insert("key".into(), key.as_str().into());
            o.insert(
                "key_note".into(),
                "reported only: the project key signature is not changed".into(),
            );
        }
        o
    }
}

pub fn map_row(map: &TempoMap) -> Object {
    let events: Vec<Value> = map
        .events
        .iter()
        .map(|e| json!({"bar": e.bar, "bpm": number(e.bpm)}))
        .collect();
    let mut row = object(json!({
        "events": events, "count": map.events.len(), "max_off_ms": number(map.max_off_ms),
        "tolerance_ms": number(map.tolerance_ms), "first_downbeat_bar": map.first_downbeat_bar,
    }));
    if map.lead_in >= 0.002 {
        let ms = milliseconds(map.lead_in);
        let (first, at_bar) = (map.first_downbeat_bar, map.at_bar);
        row.insert("lead_in_ms".into(), ms.into());
        row.insert("lead_in_note".into(), if first == at_bar {
            format!("the first downbeat is {ms} ms after the start of the files: bar {at_bar} is made that much longer, and every bar line from bar {} on sits on a downbeat", at_bar + 1)
        } else {
            format!("the song's first downbeat sits on bar {first}: what comes before it (a pick-up, a silence) fills the bar(s) before")
        }.into());
    }
    row
}

pub fn marker_rows(list: &[Marker]) -> Vec<Value> {
    list.iter()
        .map(|m| json!({"bar": m.bar, "name": m.name, "off_beats": number(m.off_beats)}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(v: Value) -> Outcome<Song> {
        Song::read(&object(v), "Stems (123BPM)")
    }

    #[test]
    fn the_tempo_comes_from_the_surest_source() {
        let bpm = |v: Value| song(v).unwrap().bpm;
        assert_eq!(bpm(json!({})), Some(123.0));
        assert_eq!(bpm(json!({"analysis": {"bpm": 98.5}})), Some(98.5));
        assert_eq!(
            bpm(json!({"bpm": 120, "analysis": {"bpm": 98.5}})),
            Some(120.0)
        );
        let kept = song(json!({"tempo": "keep"})).unwrap();
        assert_eq!(kept.one_tempo(), None);
    }

    #[test]
    fn a_map_needs_beats_and_no_tempo() {
        let code = |v: Value| song(v).err().map(|r| r.body["error"].clone());
        assert_eq!(code(json!({"tempo": "map"})), Some("invalid_params".into()));
        assert_eq!(
            code(json!({"tempo": "fast"})),
            Some("invalid_params".into())
        );
        assert_eq!(code(json!({"bpm": 1})), Some("invalid_params".into()));
        assert_eq!(code(json!({"bar": 0})), Some("invalid_params".into()));
        assert_eq!(code(json!({"bpm": 120})), None);
    }

    #[test]
    fn markers_are_given_by_bar_or_by_time() {
        let song = song(json!({"bpm": 120, "sections": [
            {"name": "Verse", "bar": 9}, {"label": "Intro", "start_s": 0}, {"name": " "}
        ]}))
        .unwrap();
        let names: Vec<(i64, String)> = song
            .markers(song.bpm)
            .into_iter()
            .map(|m| (m.bar, m.name))
            .collect();
        assert_eq!(names, [(1, "Intro".to_string()), (9, "Verse".to_string())]);
    }
}
