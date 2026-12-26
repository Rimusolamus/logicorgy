use crate::shared::clock::rounded;
use std::collections::HashSet;

/// A tempo written in the name of a file or folder: "… Stems (122.99999999999999BPM)" gives 123.
pub fn bpm(name: &str) -> Option<f64> {
    fn followed_by_bpm(text: &str) -> bool {
        let text = text.trim_start().as_bytes();
        text.len() >= 3 && text[..3].eq_ignore_ascii_case(b"bpm")
    }
    fn number_at(text: &str) -> Option<f64> {
        let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
        for whole in (2..=digits(text).min(3)).rev() {
            let after = &text[whole..];
            if after.starts_with(['.', ',']) {
                let decimals = digits(&after[1..]);
                if decimals > 0 && followed_by_bpm(&after[1 + decimals..]) {
                    return text[..whole + 1 + decimals].replace(',', ".").parse().ok();
                }
            }
            if followed_by_bpm(after) {
                return text[..whole].parse().ok();
            }
        }
        None
    }
    let value = name
        .char_indices()
        .filter(|(_, c)| c.is_ascii_digit())
        .find_map(|(i, _)| number_at(&name[i..]))?;
    Some(rounded(value, 4)).filter(|v| (30.0..=300.0).contains(v))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    /// The song's average tempo, from ALL its beats.
    pub bpm: f64,
    /// Where the first measured downbeat falls, in seconds from the start of the file.
    pub first_downbeat: f64,
    /// The largest gap between a measured beat and the regular grid: small = steady tempo.
    pub max_off_ms: f64,
    pub beats: i64,
}

fn beats_are_readable(beats: &[(f64, i64)]) -> bool {
    (8..=100_000).contains(&beats.len()) && beats.iter().all(|(t, _)| (0.0..=86_400.0).contains(t))
}

/// The regular grid closest to the measured beats (time, position in the bar), by least squares. At least 8 beats.
pub fn grid(beats: &[(f64, i64)]) -> Option<Grid> {
    if !beats_are_readable(beats) {
        return None;
    }
    let n = beats.len() as f64;
    let mean_i = (n - 1.0) / 2.0;
    let mean_t = beats.iter().map(|(t, _)| t).sum::<f64>() / n;
    let (mut covariance, mut variance) = (0.0, 0.0);
    for (i, (time, _)) in beats.iter().enumerate() {
        let di = i as f64 - mean_i;
        covariance += di * (time - mean_t);
        variance += di * di;
    }
    let step = covariance / variance;
    if !(step > 0.06 && step < 2.0) {
        return None;
    }
    let origin = mean_t - step * mean_i;
    let worst = beats
        .iter()
        .enumerate()
        .map(|(i, (time, _))| (time - (origin + step * i as f64)).abs())
        .fold(0.0, f64::max);
    let first = beats.iter().position(|(_, p)| *p == 1).unwrap_or(0);
    Some(Grid {
        bpm: rounded(60.0 / step, 3),
        first_downbeat: rounded(beats[first].0, 4),
        max_off_ms: (worst * 10_000.0).round() / 10.0,
        beats: beats.len() as i64,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct TempoEvent {
    pub bar: i64,
    pub bpm: f64,
}

/// A series of tempos that makes Logic's bar lines fall on the downbeats measured in the song.
#[derive(Debug, Clone, PartialEq)]
pub struct TempoMap {
    pub events: Vec<TempoEvent>,
    /// The bar lines the map gives, in seconds from the start of the file: "lines[k]" is the line of bar "at_bar + k".
    pub lines: Vec<f64>,
    pub max_off_ms: f64,
    /// The tolerance kept (loosened when the map would need too many events).
    pub tolerance_ms: f64,
    /// Seconds before the first downbeat: Logic's first bar absorbs them.
    pub lead_in: f64,
    /// The bar of Logic where the first measured downbeat falls ("at_bar", or later after a pick-up or a silence).
    pub first_downbeat_bar: i64,
    pub at_bar: i64,
    pub beats_per_bar: i64,
}

impl TempoMap {
    pub fn bar(&self, seconds: f64) -> f64 {
        let (lines, at_bar) = (&self.lines, self.at_bar as f64);
        if lines.len() < 2 || !seconds.is_finite() {
            return at_bar;
        }
        let last = lines.len() - 1;
        if seconds >= lines[last] {
            let length = lines[last] - lines[last - 1];
            return at_bar + last as f64 + ((seconds - lines[last]) / length).min(100_000.0);
        }
        let mut k = 0;
        while k + 1 < last && lines[k + 1] <= seconds {
            k += 1;
        }
        at_bar + k as f64 + (seconds - lines[k]).max(0.0) / (lines[k + 1] - lines[k])
    }
}

/// Stretches of bars (from, to) that one tempo each keeps within the tolerance.
fn tempo_segments(lines: &[f64], tolerance: f64) -> Vec<(usize, usize)> {
    let last = lines.len() - 1;
    let mut out = Vec::new();
    let mut k = 0;
    while k < last {
        let mut best = k + 1;
        for j in k + 2..=last {
            let slope = (lines[j] - lines[k]) / (j - k) as f64;
            let fits = (k + 1..j)
                .all(|m| (lines[k] + slope * (m - k) as f64 - lines[m]).abs() <= tolerance);
            if !fits {
                break;
            }
            best = j;
        }
        out.push((k, best));
        k = best;
    }
    out
}

/// The tempo map of a song whose beats (time, position in the bar) are known. The file starts at bar "at_bar"; each following
/// bar line aims at a measured downbeat. One tempo is kept as long as the lines stay within the tolerance: a steady song gives
/// one or two events, a song that breathes gives one per passage. What precedes the first downbeat is absorbed by the first bar,
/// longer by half a bar at most, or left in a shorter first bar.
pub fn tempo_map(
    beats: &[(f64, i64)],
    beats_per_bar: i64,
    at_bar: i64,
    tolerance_ms: f64,
    max_events: i64,
) -> Option<TempoMap> {
    if !beats_are_readable(beats)
        || !(1..=16).contains(&beats_per_bar)
        || !(1..=9999).contains(&at_bar)
        || !tolerance_ms.is_finite()
        || tolerance_ms < 0.5
        || max_events < 2
        || beats.windows(2).any(|w| w[1].0 <= w[0].0)
    {
        return None;
    }
    let per_bar = beats_per_bar as f64;
    // The downbeats the source names (position 1); without them, one beat out of "beats_per_bar" from the first.
    let mut downbeats: Vec<f64> = beats
        .iter()
        .filter(|(_, p)| *p == 1)
        .map(|(t, _)| *t)
        .collect();
    if downbeats.len() < 3 {
        downbeats = beats
            .iter()
            .step_by(beats_per_bar as usize)
            .map(|(t, _)| *t)
            .collect();
    }
    if !(3..=3000).contains(&downbeats.len()) {
        return None;
    }
    let mut lengths: Vec<f64> = downbeats.windows(2).map(|w| w[1] - w[0]).collect();
    lengths.sort_by(f64::total_cmp);
    let median = lengths[lengths.len() / 2];
    let beat_seconds = median / per_bar;
    if !(beat_seconds > 0.06 && beat_seconds < 12.0) {
        return None;
    }
    let mut before = Vec::new();
    let mut lead_in = downbeats[0];
    while lead_in - median >= 0.0 && before.len() < 3000 {
        lead_in -= median;
        before.push(lead_in);
    }
    let mut first_downbeat_line = before.len() as i64;
    let mut starts: Vec<f64> = before.into_iter().rev().collect();
    starts.extend(downbeats);
    let mut lines = vec![0.0];
    if lead_in < 0.002 || lead_in <= median / 2.0 {
        lines.extend(&starts[1..]); // the first bar holds the remainder: it lasts a little longer
    } else {
        lines.extend(&starts); // the remainder makes a short first bar: the song starts at the next one
        first_downbeat_line += 1;
    }
    let last = lines.len() - 1;
    if last < 2 || at_bar + last as i64 > 9999 {
        return None;
    }

    let mut tolerance = tolerance_ms / 1000.0;
    let mut chosen = tempo_segments(&lines, tolerance);
    while chosen.len() as i64 > max_events && tolerance < 0.25 {
        tolerance *= 1.5;
        chosen = tempo_segments(&lines, tolerance);
    }
    if chosen.len() as i64 > max_events {
        return None;
    }

    let mut events: Vec<TempoEvent> = Vec::new();
    let mut actual = vec![0.0; lines.len()];
    for (from, to) in chosen {
        let bpm = rounded(
            (to - from) as f64 * per_bar * 60.0 / (lines[to] - lines[from]),
            4,
        );
        if !(5.0..=990.0).contains(&bpm) {
            return None;
        }
        if events.last().map(|e| e.bpm) != Some(bpm) {
            events.push(TempoEvent {
                bar: at_bar + from as i64,
                bpm,
            });
        }
        for m in from + 1..=to {
            actual[m] = actual[from] + (m - from) as f64 * per_bar * 60.0 / bpm;
        }
    }
    let worst = actual
        .iter()
        .zip(&lines)
        .map(|(a, l)| (a - l).abs())
        .fold(0.0, f64::max);
    Some(TempoMap {
        events,
        lines: actual,
        max_off_ms: (worst * 10_000.0).round() / 10.0,
        tolerance_ms: (tolerance * 10_000.0).round() / 10.0,
        lead_in: rounded(lead_in, 4),
        first_downbeat_bar: at_bar + first_downbeat_line,
        at_bar,
        beats_per_bar,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub bar: i64,
    pub name: String,
    /// Beats between the bar line kept and the start of the section (positive: the section starts after it).
    pub off_beats: f64,
}

fn in_time_order(sections: &[(f64, String)]) -> Vec<&(f64, String)> {
    let mut out: Vec<_> = sections
        .iter()
        .filter(|(start, _)| (0.0..=86_400.0).contains(start))
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn off_beats(exact: f64, beats_per_bar: i64) -> f64 {
    rounded((exact - exact.round()) * beats_per_bar as f64, 2)
}

pub fn markers_from_map(sections: &[(f64, String)], map: &TempoMap) -> Vec<Marker> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (start, name) in in_time_order(sections) {
        let exact = map.bar(*start);
        if !exact.is_finite() || exact >= 10_000.0 {
            continue;
        }
        let bar = exact.round() as i64;
        if bar >= map.at_bar && bar <= 9999 && seen.insert(bar) {
            out.push(Marker {
                bar,
                name: name.clone(),
                off_beats: off_beats(exact, map.beats_per_bar),
            });
        }
    }
    out
}

/// Section starts in bars of Logic: the file starts at "at_bar". Two sections on the same bar make one (the first).
pub fn markers(
    sections: &[(f64, String)],
    bpm: f64,
    beats_per_bar: i64,
    at_bar: i64,
) -> Vec<Marker> {
    if !(bpm > 0.0 && beats_per_bar > 0) {
        return Vec::new();
    }
    let bar_seconds = beats_per_bar as f64 * 60.0 / bpm;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (start, name) in in_time_order(sections) {
        let exact = start / bar_seconds;
        if !exact.is_finite() || exact >= 100_000.0 {
            continue;
        }
        let bar = at_bar + exact.round() as i64;
        if bar <= 9999 && seen.insert(bar) {
            out.push(Marker {
                bar,
                name: name.clone(),
                off_beats: off_beats(exact, beats_per_bar),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_written_in_a_name() {
        assert_eq!(bpm("My Song Stems (122.99999999999999BPM)"), Some(123.0));
        assert_eq!(bpm("My Song 98,5 bpm"), Some(98.5));
        assert_eq!(bpm("Take_128BPM_final"), Some(128.0));
        assert_eq!(bpm("Stems 2026"), None);
        assert_eq!(bpm("999 BPM"), None);
    }

    fn near(a: f64, b: f64, accuracy: f64) -> bool {
        (a - b).abs() <= accuracy
    }

    #[test]
    fn grid_from_beats_keeps_decimals() {
        let step = 60.0 / 123.63;
        let beats: Vec<(f64, i64)> = (0..300)
            .map(|i| {
                let wobble = if i % 2 == 0 { 0.002 } else { -0.002 };
                (0.030 + step * i as f64 + wobble, i % 4 + 1)
            })
            .collect();
        let found = grid(&beats).unwrap();
        assert!(near(found.bpm, 123.63, 0.002));
        assert!(near(found.first_downbeat, 0.030, 0.003));
        assert!(found.max_off_ms < 3.0);
        assert_eq!(found.beats, 300);
        assert_eq!(grid(&beats[..7]), None);
        let absurd: Vec<_> = (0..20).map(|i| (i as f64 * 1e300, 1)).collect();
        assert_eq!(grid(&absurd), None);
        assert_eq!(grid(&[(1.0, 1); 20]), None);
    }

    #[test]
    fn grid_finds_a_late_first_downbeat() {
        let beats: Vec<_> = (0..40).map(|i| (0.5 * i as f64, (i + 2) % 4 + 1)).collect();
        assert!(near(grid(&beats).unwrap().first_downbeat, 1.0, 0.001));
    }

    fn map_of(beats: &[(f64, i64)]) -> Option<TempoMap> {
        tempo_map(beats, 4, 1, 10.0, 48)
    }

    /// Bars of four beats, the first downbeat at "lead" seconds, one length per bar.
    fn beat_list(lead: f64, bar_seconds: &[f64], pickup_beats: i64) -> Vec<(f64, i64)> {
        let mut out: Vec<(f64, i64)> = (0..pickup_beats)
            .map(|i| {
                let before = (pickup_beats - i) as f64 * bar_seconds[0] / 4.0;
                (lead - before, 4 - pickup_beats + i + 1)
            })
            .collect();
        let mut t = lead;
        for length in bar_seconds {
            out.extend((0..4).map(|beat| (t + beat as f64 * length / 4.0, beat + 1)));
            t += length;
        }
        out
    }

    #[test]
    fn steady_song_on_the_downbeat_needs_one_tempo() {
        let map = map_of(&beat_list(0.0, &[2.0; 40], 0)).unwrap();
        assert_eq!(map.events, [TempoEvent { bar: 1, bpm: 120.0 }]);
        assert!(near(map.max_off_ms, 0.0, 0.1));
        assert_eq!(map.first_downbeat_bar, 1);
        assert_eq!(map.lead_in, 0.0);
    }

    fn bars(map: &TempoMap) -> Vec<i64> {
        map.events.iter().map(|e| e.bar).collect()
    }

    #[test]
    fn a_few_milliseconds_before_the_first_downbeat_go_into_bar_one() {
        let map = map_of(&beat_list(0.03, &[2.0; 40], 0)).unwrap();
        assert_eq!(bars(&map), [1, 2]);
        assert!(near(map.events[0].bpm, 240.0 / 2.03, 0.0001));
        assert_eq!(map.events[1].bpm, 120.0);
        assert_eq!(map.first_downbeat_bar, 1);
        assert!(near(map.lines[1], 2.03, 0.0001));
        assert!(map.max_off_ms < 0.1);
    }

    #[test]
    fn a_pick_up_gets_its_own_short_bar() {
        let map = map_of(&beat_list(1.5, &[2.0; 20], 3)).unwrap();
        assert_eq!(map.first_downbeat_bar, 2);
        assert_eq!(bars(&map), [1, 2]);
        assert_eq!(map.events[0].bpm, 160.0);
        assert_eq!(map.events[1].bpm, 120.0);
        assert!(near(map.bar(1.5), 2.0, 0.0001));
    }

    #[test]
    fn a_long_silence_is_filled_with_whole_bars() {
        let map = map_of(&beat_list(5.03, &[2.0; 20], 0)).unwrap();
        assert_eq!(map.first_downbeat_bar, 4);
        assert_eq!(bars(&map), [1, 2]);
        assert!(near(map.events[0].bpm, 240.0 / 1.03, 0.0001));
        assert!(near(map.bar(5.03), 4.0, 0.0001));
    }

    #[test]
    fn a_tempo_that_moves_is_followed_within_the_tolerance() {
        // From 120 to 123.7 over 90 bars, with 3 ms of wobble.
        let lengths: Vec<f64> = (0..90)
            .map(|k| 2.0 - 0.0006 * k as f64 + if k % 2 == 0 { 0.003 } else { -0.003 })
            .collect();
        let beats = beat_list(0.21, &lengths, 0);
        let map = map_of(&beats).unwrap();
        assert!(map.max_off_ms <= 10.1);
        assert!(map.events.len() > 3 && map.events.len() <= 48);
        assert!(grid(&beats).unwrap().max_off_ms > 100.0);
        let mut t = 0.21;
        for (k, length) in lengths[..89].iter().enumerate() {
            t += length;
            let bar = map.bar(t);
            assert!(near(bar, bar.round(), 0.012), "downbeat {}", k + 1);
        }
        assert!(bars(&map).windows(2).all(|w| w[0] < w[1]));
        assert!(map.events.iter().all(|e| (5.0..=990.0).contains(&e.bpm)));
    }

    #[test]
    fn too_many_events_loosen_the_tolerance() {
        let lengths: Vec<f64> = (0..40)
            .map(|k| if k % 2 == 0 { 2.0 } else { 2.08 })
            .collect();
        let beats = beat_list(0.0, &lengths, 0);
        assert_eq!(map_of(&beats).unwrap().tolerance_ms, 10.0);
        let loose = tempo_map(&beats, 4, 1, 10.0, 4).unwrap();
        assert!(loose.tolerance_ms > 10.0);
        assert!(loose.events.len() <= 4);
    }

    #[test]
    fn tempo_map_refuses_what_it_cannot_read() {
        let good = beat_list(0.0, &[2.0; 10], 0);
        assert_eq!(map_of(&good[..7]), None);
        assert_eq!(
            map_of(&good.iter().rev().copied().collect::<Vec<_>>()),
            None
        );
        assert_eq!(tempo_map(&good, 0, 1, 10.0, 48), None);
        assert_eq!(tempo_map(&good, 4, 9995, 10.0, 48), None);
        let mut broken = good.clone();
        broken[5].0 = f64::NAN;
        assert_eq!(map_of(&broken), None);
        let plain: Vec<_> = good.iter().map(|(t, _)| (*t, 0)).collect();
        assert_eq!(
            map_of(&plain).unwrap().events,
            [TempoEvent { bar: 1, bpm: 120.0 }]
        );
        assert_eq!(map_of(&beat_list(0.0, &[60.0; 10], 0)), None);
    }

    fn sections(v: &[(f64, &str)]) -> Vec<(f64, String)> {
        v.iter().map(|(t, n)| (*t, n.to_string())).collect()
    }

    fn marker_bars(v: &[Marker]) -> Vec<i64> {
        v.iter().map(|m| m.bar).collect()
    }

    #[test]
    fn sections_follow_the_tempo_map() {
        let lengths: Vec<f64> = (0..60).map(|k| if k < 30 { 2.0 } else { 1.9 }).collect();
        let map = map_of(&beat_list(0.2, &lengths, 0)).unwrap();
        // B starts at the 31st downbeat (60.2 s), C eight bars later (75.4 s).
        let list = [
            (0.0, "A"),
            (60.25, "B"),
            (75.4, "C"),
            (1e9, "far"),
            (-1.0, "before"),
        ];
        let found = markers_from_map(&sections(&list), &map);
        assert_eq!(marker_bars(&found), [1, 31, 39]);
        assert_eq!(found[2].name, "C");
        assert!(near(found[1].off_beats, 0.11, 0.02));
    }

    #[test]
    fn sections_become_bars() {
        // Read back in Logic at bars 1, 9, 17, 34, 42, 48.
        let list = sections(&[
            (0.0, "A"),
            (16.24, "B"),
            (31.32, "C"),
            (63.12, "D"),
            (79.68, "D"),
            (92.0, "D"),
        ]);
        let found = markers(&list, 123.6, 4, 1);
        assert_eq!(marker_bars(&found), [1, 9, 17, 34, 42, 48]);
        let names: String = found.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, "ABCDDD");
        assert_eq!(found[0].off_beats, 0.0);
        assert_eq!(
            marker_bars(&markers(&list, 123.6, 4, 5)),
            [5, 13, 21, 38, 46, 52]
        );
    }

    #[test]
    fn markers_ignore_nonsense() {
        let odd = sections(&[
            (-3.0, "before"),
            (0.0, "A"),
            (0.1, "same bar"),
            (1e12, "far"),
            (f64::INFINITY, "never"),
        ]);
        assert_eq!(marker_bars(&markers(&odd, 120.0, 4, 1)), [1]);
        assert!(markers(&sections(&[(10.0, "x")]), 0.0, 4, 1).is_empty());
        assert!(markers(&sections(&[(80_000.0, "late")]), 300.0, 1, 1).is_empty());
    }
}
