//! audio_analyze: an audio file measured alone, against thresholds, or against a reference.

use crate::formats::audio;
use crate::formats::audio::Levels;
use crate::formats::true_peak::true_peak;
use crate::macos::paths::{canonical_path, expand_tilde};
use crate::shared::params;
use crate::shared::reply::{fail, number, object, ok, unverified, Object, Outcome, Reply};
use serde_json::{json, Value};
use std::path::Path;

fn rounded1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// One decimal; "-inf" for silence.
fn round1(x: f64) -> Value {
    if x.is_finite() {
        number(rounded1(x))
    } else {
        "-inf".into()
    }
}

fn round1_text(x: f64) -> String {
    if x.is_finite() {
        format!("{:?}", rounded1(x))
    } else {
        "-inf".into()
    }
}

fn hundredths(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn round2(x: f64) -> Value {
    number(hundredths(x))
}

fn round1_or_null(x: Option<f64>) -> Value {
    x.map_or(Value::Null, round1)
}

fn difference1(a: f64, b: f64) -> Value {
    if a.is_finite() && b.is_finite() {
        round1(a - b)
    } else {
        Value::Null
    }
}

struct Measured {
    channels: Vec<Vec<f32>>,
    rate: f64,
    bit_depth: i64,
    format: String,
    frames: i64,
    levels: Levels,
    peak: f64,
    true_peak: f64,
    rms: f64,
    correlation: Option<f64>,
}

impl Measured {
    fn read(path: &str, max_seconds: f64) -> Result<Measured, String> {
        let path = Path::new(path);
        let frames = audio::length(path)?;
        let (channels, rate, bit_depth, format) = audio::read(path, max_seconds)?;
        let levels = audio::levels(&channels, rate);
        let peak = levels
            .peak_db
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let power: f64 = levels
            .rms_db
            .iter()
            .filter(|r| r.is_finite())
            .map(|r| 10f64.powf(r / 10.0))
            .sum();
        let rms = audio::db((power / channels.len().max(1) as f64).sqrt());
        let true_peak = audio::db(true_peak(&channels, rate));
        let correlation = audio::stereo_correlation(&channels);
        Ok(Measured {
            channels,
            rate,
            bit_depth,
            format,
            frames,
            levels,
            peak,
            true_peak,
            rms,
            correlation,
        })
    }

    fn duration(&self) -> f64 {
        self.frames as f64 / self.rate
    }

    fn crest(&self) -> f64 {
        self.peak - self.rms
    }

    fn spectrum(&self) -> Vec<f64> {
        if self.peak.is_finite() {
            audio::average_spectrum(&self.channels, 8192)
        } else {
            Vec::new()
        }
    }
}

/// Must be absolute; links are followed.
fn resolve(given: &str) -> Option<String> {
    (given.starts_with('/') || given.starts_with('~')).then(|| canonical_path(&expand_tilde(given)))
}

fn refuse_outside(path: &str, root: &str) -> Result<(), Reply> {
    let folder = if root.ends_with('/') {
        root.to_string()
    } else {
        format!("{root}/")
    };
    if path.starts_with(&folder) {
        return Ok(());
    }
    Err(fail(
        "outside_folder",
        format!("{path} is not inside {root}: not read"),
    ))
}

pub fn audio_analyze_command(p: &Object) -> Outcome {
    let request = Request::read(p)?;
    let file = Measured::read(&request.path, request.max_seconds).map_err(|e| {
        fail(
            "unreadable_audio",
            format!("the file could not be read as audio: {e}"),
        )
    })?;
    let near_silence_db =
        params::double(p, &["near_silence_db", "near_silence_dbfs"]).unwrap_or(-60.0);
    let silence_ratio = audio::silence_ratio(&file.channels, file.rate, near_silence_db);
    let mut o = describe(&file, &request, silence_ratio, near_silence_db);
    let checks = requested_checks(p, &file, request.file_size, silence_ratio)?;
    let wants_eq = params::boolean(p, &["eq", "recommend_eq"]) == Some(true);
    let wants_spectrum = params::boolean(p, &["spectrum"]) == Some(true) || wants_eq;
    let spectrum = if wants_spectrum || request.reference.is_some() {
        file.spectrum()
    } else {
        Vec::new()
    };
    if wants_spectrum {
        describe_spectrum(p, &file, &spectrum, wants_eq, &mut o);
    }
    if let Some(reference_path) = request.reference {
        let other = Measured::read(&reference_path, request.max_seconds).map_err(|e| {
            fail(
                "unreadable_audio",
                format!("the reference could not be read as audio: {e}"),
            )
        })?;
        compare(&file, &spectrum, &other, &reference_path, &mut o);
    }
    if !checks.is_empty() {
        let failed: Vec<&str> = checks
            .iter()
            .filter(|c| c["passed"] == false)
            .filter_map(|c| c["check"].as_str())
            .collect();
        o.insert("checks_passed".into(), failed.is_empty().into());
        let failed = failed.join(", ");
        o.insert("checks".into(), checks.into());
        if !failed.is_empty() {
            o.insert("error".into(), "checks_failed".into());
            o.insert(
                "hint".into(),
                format!("the file was read, but these checks did not pass: {failed}").into(),
            );
            return Ok(unverified(o));
        }
    }
    Ok(ok(o))
}

struct Request {
    path: String,
    file_size: i64,
    reference: Option<String>,
    max_seconds: f64,
}

impl Request {
    fn read(p: &Object) -> Outcome<Request> {
        const USAGE: &str = "audio_analyze needs path (an audio file: WAV, AIFF, CAF, MP3, M4A…). Optional: spectrum: true, eq: true, reference: '/another file to compare with', within: '/folder' (refuse a file outside it), max_seconds (default 900), and checks: min_duration_s, expected_duration_s, max_duration_drift_s, min_file_size_bytes, max_peak_db, max_true_peak_db, min_correlation, max_silence_ratio, near_silence_db, expected_sample_rate, expected_channels";
        let refuse = |hint: String| Err(fail("invalid_params", hint));
        let given = params::text(p, &["path", "file"]).trim().to_string();
        if given.is_empty() {
            return refuse(USAGE.into());
        }
        let Some(path) = resolve(&given) else {
            return refuse(format!(
                "path must be absolute (or start with ~): '{given}'"
            ));
        };
        let Ok(facts) = std::fs::metadata(&path) else {
            return Err(fail("file_not_found", format!("no file at {path}")));
        };
        if facts.is_dir() {
            return refuse(format!("{path} is a folder: give one audio file"));
        }
        // A guard for an agent that was told to read only in one folder.
        let within = if p.contains_key("within") || p.contains_key("output_root") {
            let folder = params::text(p, &["within", "output_root"]);
            let root = canonical_path(&expand_tilde(folder.trim()));
            if !root.starts_with('/') || root.len() <= 1 {
                return refuse("within must be an absolute folder".into());
            }
            refuse_outside(&path, &root)?;
            Some(root)
        } else {
            None
        };
        let mut reference_path = None;
        if p.contains_key("reference") || p.contains_key("compare_to") {
            let given = params::text(p, &["reference", "compare_to"]);
            let Some(candidate) = resolve(given.trim()) else {
                return refuse(
                    "reference must be the absolute path of an audio file (or start with ~)".into(),
                );
            };
            let Ok(facts) = std::fs::metadata(&candidate) else {
                return Err(fail(
                    "file_not_found",
                    format!("no reference file at {candidate}"),
                ));
            };
            if facts.is_dir() {
                return refuse(format!(
                    "{candidate} is a folder: reference must be one audio file"
                ));
            }
            if let Some(root) = &within {
                refuse_outside(&candidate, root)?;
            }
            if candidate == path {
                return refuse(
                    "reference is the file itself: give another file to compare it with".into(),
                );
            }
            reference_path = Some(candidate);
        }
        let mut max_seconds = 900.0;
        if p.contains_key("max_seconds") {
            match params::double(p, &["max_seconds", "max_input_duration_seconds"]) {
                Some(m) if (1.0..=3600.0).contains(&m) => max_seconds = m,
                _ => return refuse("max_seconds must be between 1 and 3600".into()),
            }
        }
        let file_size = facts.len() as i64;
        if let Some(limit) = params::int(p, &["max_file_size_bytes", "max_input_file_size_bytes"]) {
            if file_size > limit {
                return Err(fail(
                    "file_too_large",
                    format!(
                    "the file is {file_size} bytes, above max_file_size_bytes {limit}: not read"
                ),
                ));
            }
        }
        Ok(Request {
            path,
            file_size,
            reference: reference_path,
            max_seconds,
        })
    }
}

fn describe(
    file: &Measured,
    request: &Request,
    silence_ratio: f64,
    near_silence_db: f64,
) -> Object {
    let (peak, rms, rate) = (file.peak, file.rms, file.rate);
    let analysed = file.channels.first().map_or(0, Vec::len);
    let complete = analysed as i64 >= file.frames;
    let levels = &file.levels;
    let each = |list: &[f64]| -> Vec<Value> { list.iter().map(|v| round1(*v)).collect() };

    let mut o = object(json!({
        "tool": "logic", "command": "audio_analyze", "path": request.path, "file_size_bytes": request.file_size,
        "format": file.format, "sample_rate": rate as i64, "channels": file.channels.len(),
        "duration_s": round2(file.duration()), "analysed_s": round2(analysed as f64 / rate), "complete": complete,
        "peak_db": round1(peak), "peak_db_per_channel": each(&levels.peak_db),
        "true_peak_db": round1(file.true_peak),
        "rms_db": round1(rms), "rms_db_per_channel": each(&levels.rms_db),
        "stereo_correlation": file.correlation.map(round2),
        "crest_db": difference1(peak, rms),
        "lufs_integrated": round1_or_null(levels.lufs),
        "clipped_samples": levels.clipped_samples,
        "dc_offset": levels.dc_offset.iter().map(|d| number((d * 100000.0).round() / 100000.0)).collect::<Vec<_>>(),
        "silence_at_start_s": round2(levels.silent_start_seconds), "silence_at_end_s": round2(levels.silent_end_seconds),
        "silence_ratio": round2(silence_ratio), "near_silence_db": number(near_silence_db),
        "note": "measured on the file itself (the server cannot hear what Logic plays). lufs_integrated follows ITU-R BS.1770 with gating; peak_db is the highest sample; true_peak_db is what the sound reaches between the samples, the figure streaming services limit. stereo_correlation: 1 = mono, 0 = wide, below 0 = part of the sound disappears in mono",
    }));
    if file.bit_depth > 0 {
        o.insert("bit_depth".into(), file.bit_depth.into());
    }
    if !complete {
        let capped_by_memory =
            (analysed as f64) < (file.frames as f64).min(request.max_seconds * rate) - 1.0;
        let reason = if capped_by_memory {
            format!("only the first {} s were analysed (memory limit of {} million samples): bounce a shorter section to measure the rest", (analysed as f64 / rate) as i64, audio::MAX_SAMPLES / 1_000_000)
        } else {
            format!(
                "only the first {} s were analysed: raise max_seconds (3600 at most) to read more",
                request.max_seconds as i64
            )
        };
        o.insert("partial_reason".into(), reason.into());
    }
    if file.channels.len() > 2 {
        o.insert("lufs_note".into(), "loudness is not computed for more than 2 channels (BS.1770 weights each surround channel by its position, unknown here)".into());
    }
    if !peak.is_finite() {
        o.insert("silent".into(), true.into());
    }
    o
}

fn requested_checks(
    p: &Object,
    file: &Measured,
    file_size: i64,
    silence_ratio: f64,
) -> Outcome<Vec<Value>> {
    let wanted = |keys: &[&str]| -> Outcome<Option<f64>> {
        let Some(key) = keys.iter().find(|k| p.contains_key(**k)) else {
            return Ok(None);
        };
        match params::double(p, &[key]).filter(|v| v.is_finite()) {
            Some(v) => Ok(Some(v)),
            None => Err(fail("invalid_params", format!("{key} must be a number"))),
        }
    };
    let mut checks: Vec<Value> = Vec::new();
    let mut check = |name: &str, expected: Value, measured: Value, passed: bool| {
        checks.push(
            json!({"check": name, "expected": expected, "measured": measured, "passed": passed}),
        );
    };
    let (duration, peak, count) = (file.duration(), file.peak, file.channels.len());
    let lufs = file.levels.lufs.unwrap_or(f64::NEG_INFINITY);
    if let Some(v) = wanted(&["min_duration_s", "min_duration_seconds"])? {
        check("min_duration_s", number(v), round2(duration), duration >= v);
    }
    if let Some(v) = wanted(&["expected_duration_s", "expected_duration_seconds"])? {
        let drift = wanted(&["max_duration_drift_s", "max_duration_drift_seconds"])?.unwrap_or(0.5);
        check(
            "expected_duration_s",
            format!("{v:?} ± {drift:?}").into(),
            round2(duration),
            (duration - v).abs() <= drift,
        );
    }
    if let Some(v) = wanted(&["min_file_size_bytes"])? {
        check(
            "min_file_size_bytes",
            number(v),
            file_size.into(),
            file_size as f64 >= v,
        );
    }
    if let Some(v) = wanted(&["max_peak_db", "max_peak_dbfs"])? {
        check("max_peak_db", number(v), round1(peak), peak <= v);
    }
    if let Some(v) = wanted(&["max_true_peak_db", "max_true_peak_dbtp"])? {
        let measured = file.true_peak;
        check(
            "max_true_peak_db",
            number(v),
            round1(measured),
            measured <= v,
        );
    }
    if let Some(v) = wanted(&["min_correlation"])? {
        let measured = file.correlation;
        check(
            "min_correlation",
            number(v),
            json!(measured.map(round2)),
            measured.is_some_and(|c| c >= v),
        );
    }
    if let Some(v) = wanted(&["max_silence_ratio"])? {
        check(
            "max_silence_ratio",
            number(v),
            round2(silence_ratio),
            silence_ratio <= v,
        );
    }
    if let Some(v) = wanted(&["expected_sample_rate"])? {
        check(
            "expected_sample_rate",
            number(v),
            (file.rate as i64).into(),
            v == file.rate,
        );
    }
    if let Some(v) = wanted(&["expected_channels", "expected_channel_count"])? {
        check(
            "expected_channels",
            number(v),
            count.into(),
            v == count as f64,
        );
    }
    if let Some(v) = wanted(&["min_lufs"])? {
        check(
            "min_lufs",
            number(v),
            round1_or_null(file.levels.lufs),
            lufs >= v,
        );
    }
    if let Some(v) = wanted(&["max_lufs"])? {
        check(
            "max_lufs",
            number(v),
            round1_or_null(file.levels.lufs),
            lufs <= v,
        );
    }
    if params::boolean(p, &["no_clipping"]) == Some(true) {
        let clipped = file.levels.clipped_samples;
        check("no_clipping", 0.into(), clipped.into(), clipped == 0);
    }
    Ok(checks)
}

fn describe_spectrum(
    p: &Object,
    file: &Measured,
    spectrum: &[f64],
    wants_eq: bool,
    o: &mut Object,
) {
    let (rate, rms) = (file.rate, file.rms);
    if !file.peak.is_finite() {
        o.insert(
            "spectrum_note".into(),
            "the file is silent: there is no spectrum to read".into(),
        );
        if wants_eq {
            o.insert("eq".into(), json!([]));
            o.insert("eq_reason".into(), "the file is silent".into());
        }
        return;
    }
    if spectrum.is_empty() {
        o.insert(
            "spectrum_note".into(),
            "the file is too short for a spectrum (8192 samples needed)".into(),
        );
        return;
    }
    let bin_width = rate / 2.0 / spectrum.len() as f64;
    let bands = audio::bands(spectrum, rate);
    let rows: Vec<Value> = bands
        .iter()
        .map(|b| {
            // A band above half the sample rate holds nothing to measure.
            let measured = b.low < rate / 2.0;
            let share = if measured { round1(b.db) } else { Value::Null };
            json!({"band": b.name, "from_hz": number(b.low), "to_hz": number(b.high), "share_db": share, "measured": measured})
        })
        .collect();
    o.insert("bands".into(), rows.into());
    o.insert("bands_note".into(), "share_db is each band's energy relative to the whole 20 Hz-20 kHz energy (0 dB would be all of it)".into());
    let centroid = audio::centroid(spectrum, rate);
    o.insert("spectral_centroid_hz".into(), number(centroid.round()));
    let found = audio::resonances(spectrum, rate, 9.0);
    let frequencies: Vec<f64> = found.iter().map(|r| r.0).collect();
    let harmonic = audio::harmonic_members(&frequencies);
    let (notes, resonances): (Vec<_>, Vec<_>) = found
        .into_iter()
        .enumerate()
        .partition(|(i, _)| harmonic.contains(i));
    let resonances: Vec<(f64, f64)> = resonances.into_iter().map(|(_, r)| r).collect();
    let rows: Vec<Value> = resonances
        .iter()
        .map(|(f, excess)| {
            json!({"frequency_hz": number(f.round()), "above_neighbourhood_db": round1(*excess)})
        })
        .collect();
    o.insert("resonances".into(), rows.into());
    if !notes.is_empty() {
        let rows: Vec<Value> = notes
            .iter()
            .map(|(_, (f, _))| json!({"frequency_hz": number(f.round())}))
            .collect();
        o.insert("harmonic_peaks".into(), rows.into());
        o.insert("harmonic_note".into(), "these peaks form a harmonic series: they are notes being played, not resonances, and no cut is proposed for them".into());
    }
    let rows: Vec<Value> = audio::peaks(spectrum, rate, 5)
        .iter()
        .map(|(f, db)| json!({"frequency_hz": number(f.round()), "level_db": round1(*db)}))
        .collect();
    o.insert("frequency_peaks".into(), rows.into());
    o.insert("frequency_resolution_hz".into(), round2(bin_width));
    o.insert(
        "character_guess".into(),
        audio::character_guess(&bands, centroid, file.crest()).into(),
    );
    o.insert("character_note".into(), "a coarse guess from the spectrum balance, not a measurement: noise reads as percussive, a pure tone as sustained".into());
    if !wants_eq {
        return;
    }
    // Under a certain level there is nothing to equalise: said instead of proposed.
    let floor = params::double(p, &["min_rms_db"])
        .or_else(|| params::double(p, &["minimum_level"]).map(|level| level * 40.0 - 60.0))
        .unwrap_or(-36.0);
    if !rms.is_finite() || rms < floor {
        o.insert("eq".into(), json!([]));
        o.insert("eq_reason".into(), format!("the file is too quiet (rms {} dB, floor {} dB) for a recommendation to mean anything", round1_text(rms), round1_text(floor)).into());
        return;
    }
    let cuts: Vec<Value> = resonances
        .iter()
        .map(|(f, excess)| {
            let width = audio::width_hz(spectrum, *f, rate);
            let limited = width <= 2.5 * bin_width;
            let q = (f / width.max(bin_width)).clamp(0.5, 16.0);
            let over = excess - 9.0;
            let confidence = (over / 9.0).clamp(0.0, if limited { 0.5 } else { 1.0 });
            json!({
                "type": "peak", "frequency_hz": number(f.round()), "gain_db": number(-hundredths((over / 2.0 + 2.0).clamp(2.0, 6.0))),
                "q": round2(q), "q_is_lower_bound": limited, "prominence_db": round1(*excess), "confidence": round2(confidence),
                "reason": format!("a narrow peak stands {} dB above its third-octave neighbourhood", round1_text(*excess)),
            })
        })
        .collect();
    let reason = if cuts.is_empty() {
        "no narrow resonance stands 9 dB or more above its neighbourhood: nothing to cut on these grounds"
    } else {
        "cuts to try, weakest confidence = just above the detection threshold. Apply one with eq_band {track, slot, band: 'peak1'…, frequency, gain, q, confirmed: true}, then listen: the ears decide"
    };
    o.insert("eq".into(), cuts.into());
    o.insert("eq_reason".into(), reason.into());
}

fn compare(file: &Measured, mine: &[f64], other: &Measured, other_path: &str, o: &mut Object) {
    let nan = f64::NAN;
    let mut reference = object(json!({
        "path": other_path, "sample_rate": other.rate as i64, "channels": other.channels.len(), "duration_s": round2(other.duration()),
        "peak_db": round1(other.peak), "true_peak_db": round1(other.true_peak), "rms_db": round1(other.rms),
        "stereo_correlation": other.correlation.map(round2), "crest_db": difference1(other.peak, other.rms),
        "lufs_integrated": round1_or_null(other.levels.lufs),
    }));
    let mut difference = object(json!({
        "peak_db": difference1(file.peak, other.peak), "true_peak_db": difference1(file.true_peak, other.true_peak),
        "stereo_correlation": file.correlation.zip(other.correlation).map(|(a, b)| round2(a - b)), "rms_db": difference1(file.rms, other.rms),
        "crest_db": difference1(file.crest(), other.crest()),
        "lufs": difference1(file.levels.lufs.unwrap_or(nan), other.levels.lufs.unwrap_or(nan)),
        "duration_s": round2(file.duration() - other.duration()),
    }));
    let theirs = other.spectrum();
    if mine.is_empty() || theirs.is_empty() {
        o.insert("toward_reference".into(), json!([]));
        o.insert("toward_reference_note".into(), "one of the two files is silent or shorter than 8192 samples: only the levels are compared".into());
    } else {
        // Under a millionth of the energy, a band's figure means nothing.
        const FLOOR: f64 = -60.0;
        let top = file.rate.min(other.rate) / 2.0;
        let (mut rows, mut moves): (Vec<Value>, Vec<Value>) = (Vec::new(), Vec::new());
        let ours = audio::bands(mine, file.rate);
        for (a, b) in ours.iter().zip(audio::bands(&theirs, other.rate)) {
            if a.low >= top {
                continue;
            }
            let (from, to) = (number(a.low), number(a.high));
            let (x, y) = (a.db.max(FLOOR), b.db.max(FLOOR));
            let mut row = json!({"band": a.name, "from_hz": from, "to_hz": to, "this_file_db": round1(x), "reference_db": round1(y)});
            if a.db < FLOOR && b.db < FLOOR {
                row["difference_db"] = Value::Null;
                row["note"] = "almost nothing in this band in either file".into();
            } else {
                let d = x - y;
                row["difference_db"] = round1(d);
                if d.abs() >= 2.0 {
                    moves.push(json!({"band": a.name, "from_hz": from, "to_hz": to, "gain_db": round1((-d).clamp(-6.0, 6.0))}));
                }
            }
            rows.push(row);
        }
        difference.insert("bands".into(), rows.into());
        let centroid = audio::centroid(mine, file.rate);
        let other_centroid = audio::centroid(&theirs, other.rate);
        reference.insert(
            "spectral_centroid_hz".into(),
            number(other_centroid.round()),
        );
        difference.insert(
            "spectral_centroid_hz".into(),
            number((centroid - other_centroid).round()),
        );
        let note = if moves.is_empty() {
            "no band is 2 dB or more away from the reference's balance: nothing to move on these grounds"
        } else {
            "broad moves that would bring this file's balance closer to the reference: the opposite of each difference of 2 dB or more, never beyond 6 dB. A starting point for eq_band on the track or the output, then listen: the ears decide. Loudness is a separate matter (difference.lufs)"
        };
        o.insert("toward_reference".into(), moves.into());
        o.insert("toward_reference_note".into(), note.into());
    }
    o.insert("reference".into(), reference.into());
    o.insert("difference".into(), difference.into());
    o.insert("difference_note".into(), "this file minus the reference: +2 means this file has 2 dB more. Band figures compare the BALANCE of each file (each band against that file's own 20 Hz-20 kHz total), not its level: read lufs, rms_db and peak_db for the level".into());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::reply::reply_of;
    use crate::shared::text::{plural, slug};
    use crate::testing::{sine, Seeded, RATE};
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let folder =
                std::env::temp_dir().join(format!("logicorgy-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            Scratch(folder)
        }

        fn path(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }

        fn wav(&self, name: &str, samples: &[f32], channels: u16) -> String {
            let (rate, frame) = (RATE as u32, u32::from(channels) * 2);
            let size = samples.len() as u32 * frame;
            let mut out = b"RIFF".to_vec();
            out.extend((36 + size).to_le_bytes());
            out.extend(b"WAVEfmt ");
            out.extend(16u32.to_le_bytes());
            out.extend(1u16.to_le_bytes());
            out.extend(channels.to_le_bytes());
            out.extend(rate.to_le_bytes());
            out.extend((rate * frame).to_le_bytes());
            out.extend((frame as u16).to_le_bytes());
            out.extend(16u16.to_le_bytes());
            out.extend(b"data");
            out.extend(size.to_le_bytes());
            for x in samples {
                for _ in 0..channels {
                    out.extend(((x * 32767.0).round() as i16).to_le_bytes());
                }
            }
            std::fs::write(self.0.join(name), out).unwrap();
            self.path(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn analyze(p: Value) -> Reply {
        reply_of(audio_analyze_command(&object(p)))
    }

    fn band<'a>(rows: &'a Value, prefix: &str) -> &'a Value {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| r["band"].as_str().unwrap().starts_with(prefix))
            .unwrap()
    }

    fn near(v: &Value, wanted: f64, accuracy: f64) {
        let v = v.as_f64().unwrap();
        assert!((v - wanted).abs() <= accuracy, "{v} is not {wanted}");
    }

    #[test]
    fn a_file_is_compared_with_a_reference() {
        let folder = Scratch::new("compare");
        let mut random = Seeded(11);
        let white: Vec<f32> = (0..(RATE * 3.0) as usize)
            .map(|_| (0.25 * random.next()) as f32)
            .collect();
        let mut previous = 0.0;
        let dark: Vec<f32> = white
            .iter()
            .map(|x| {
                previous = 0.9 * previous + 0.1 * f64::from(*x);
                previous as f32
            })
            .collect();
        let bright = folder.wav("bright.wav", &white, 1);
        let dull = folder.wav("dull.wav", &dark, 1);

        let compared = analyze(json!({"path": bright, "reference": dull}));
        assert!(!compared.is_error);
        let difference = &compared.body["difference"];
        let rows = &difference["bands"];
        assert_eq!(rows.as_array().unwrap().len(), 7);
        assert!(band(rows, "air")["difference_db"].as_f64().unwrap() > 2.0);
        assert!(band(rows, "bass")["difference_db"].as_f64().unwrap() < -2.0);
        assert!(difference["rms_db"].as_f64().unwrap() > 3.0);
        assert!(difference["spectral_centroid_hz"].as_f64().unwrap() > 1000.0);
        assert_eq!(compared.body["reference"]["path"], canonical_path(&dull));
        let moves = &compared.body["toward_reference"];
        assert!(band(moves, "air")["gain_db"].as_f64().unwrap() < 0.0);
        assert!(band(moves, "bass")["gain_db"].as_f64().unwrap() > 0.0);
        assert!(moves
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["gain_db"].as_f64().unwrap().abs() <= 6.0));
        let back = analyze(json!({"path": dull, "reference": bright}));
        let rows = &back.body["difference"]["bands"];
        assert!(band(rows, "air")["difference_db"].as_f64().unwrap() < -2.0);
        let twin = folder.path("twin.wav");
        std::fs::copy(&bright, &twin).unwrap();
        let same = analyze(json!({"path": bright, "reference": twin}));
        assert_eq!(same.body["toward_reference"], json!([]));
        near(&same.body["difference"]["rms_db"], 0.0, 0.05);
        let absent = analyze(json!({"path": bright, "reference": format!("{dull}.absent")}));
        assert_eq!(absent.body["error"], "file_not_found");
        let itself = analyze(json!({"path": bright, "reference": bright}));
        assert_eq!(itself.body["error"], "invalid_params");
        let elsewhere = Scratch::new("outside");
        let outside = elsewhere.wav("outside.wav", &dark, 1);
        let refused =
            analyze(json!({"path": bright, "reference": outside, "within": folder.path("")}));
        assert_eq!(refused.body["error"], "outside_folder");
    }

    #[test]
    fn a_file_is_read_and_failed_checks_are_reported() {
        let folder = Scratch::new("checks");
        let tone = sine(1000.0, 10f64.powf(-6.0 / 20.0), 2.0);
        let path = folder.wav("tone.wav", &tone, 2);
        let good = analyze(json!({"path": path, "expected_duration_s": 2, "eq": true}));
        assert!(!good.is_error);
        near(&good.body["peak_db"], -6.0, 0.1);
        near(&good.body["lufs_integrated"], -6.0, 0.2);
        near(&good.body["true_peak_db"], -6.0, 0.1);
        assert_eq!(good.body["stereo_correlation"], 1);
        assert_eq!(good.body["sample_rate"], 48000);
        assert_eq!(good.body["channels"], 2);
        assert_eq!(good.body["bit_depth"], 16);
        assert_eq!(good.body["duration_s"], 2);
        assert_eq!(good.body["complete"], true);
        assert_eq!(good.body["checks"][0]["expected"], "2.0 ± 0.5");
        assert_eq!(good.body["checks_passed"], true);
        assert_eq!(good.body["bands"].as_array().unwrap().len(), 7);
        let partial = analyze(json!({"path": path, "max_seconds": 1}));
        assert_eq!(partial.body["complete"], false);
        assert_eq!(partial.body["analysed_s"], 1);
        assert!(partial.body["partial_reason"]
            .as_str()
            .unwrap()
            .contains("raise max_seconds"));
        let bad = analyze(json!({"path": path, "max_peak_db": -10}));
        assert!(bad.is_error);
        assert_eq!(bad.body["error"], "checks_failed");
        let mono = analyze(json!({"path": path, "max_true_peak_db": -5, "min_correlation": 0.5}));
        assert_eq!(mono.body["checks_passed"], true);
        let odd = analyze(json!({"path": path, "max_peak_db": "loud"}));
        assert_eq!(odd.body["hint"], "max_peak_db must be a number");
        let missing = analyze(json!({"path": format!("{path}.absent")}));
        assert_eq!(missing.body["error"], "file_not_found");
        let outside = analyze(json!({"path": path, "within": "/Users/nobody"}));
        assert_eq!(outside.body["error"], "outside_folder");
        let text = folder.path("notes.wav");
        std::fs::write(&text, "not audio").unwrap();
        assert_eq!(
            analyze(json!({"path": text})).body["error"],
            "unreadable_audio"
        );
        assert_eq!(
            analyze(json!({"path": "tone.wav"})).body["error"],
            "invalid_params"
        );
    }

    #[test]
    fn a_silent_file_gets_no_spectrum() {
        let folder = Scratch::new("silent");
        let path = folder.wav("silent.wav", &vec![0.0; RATE as usize], 1);
        let r = analyze(json!({"path": path, "eq": true}));
        assert_eq!(r.body["peak_db"], "-inf");
        assert_eq!(r.body["lufs_integrated"], Value::Null);
        assert_eq!(r.body["crest_db"], Value::Null);
        assert_eq!(r.body["true_peak_db"], "-inf");
        assert_eq!(r.body["stereo_correlation"], Value::Null);
        assert_eq!(r.body["silent"], true);
        assert_eq!(r.body["eq_reason"], "the file is silent");
    }

    #[test]
    fn numbers_are_written_short_and_plurals_agree() {
        assert_eq!(json!({"x": round1(-9.3)}).to_string(), "{\"x\":-9.3}");
        assert_eq!(round1(f64::NEG_INFINITY), "-inf");
        assert_eq!(round1_text(-40.0), "-40.0");
        assert_eq!(plural(1, "track"), "1 track");
        assert_eq!(plural(3, "track"), "3 tracks");
        assert_eq!(slug("Classic House Organ"), "classic_house_organ");
        assert_eq!(slug("—"), "unnamed");
    }
}
