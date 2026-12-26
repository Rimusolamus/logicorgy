//! Standard MIDI files (format 0, 480 ticks per quarter) from note sequences given as text.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedNote {
    pub pitch: u8,
    /// From the start of the sequence.
    pub offset_ms: i64,
    pub duration_ms: i64,
    pub velocity: u8,
    /// 0…15
    pub channel: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub hint: String,
}

fn is_newline(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// "pitch,offsetMs,durMs[,velocity[,channel]]" separated by ";" or line ends.
pub fn parse(text: &str) -> Result<Vec<ParsedNote>, ParseError> {
    let mut notes = Vec::new();
    let chunks = text
        .split(|c| c == ';' || is_newline(c))
        .map(str::trim)
        .filter(|c| !c.is_empty());
    for (i, chunk) in chunks.enumerate() {
        let error = |what: &str| ParseError {
            hint: format!("note {}: {what}", i + 1),
        };
        let fields: Vec<&str> = chunk.split(',').map(str::trim).collect();
        if !(3..=5).contains(&fields.len()) {
            return Err(ParseError {
                hint: format!(
                    "note {} ('{chunk}'): expected pitch,offsetMs,durMs[,vel[,ch]]",
                    i + 1
                ),
            });
        }
        let within = |field: usize, low: i64, high: i64| {
            fields[field]
                .parse::<i64>()
                .ok()
                .filter(|v| (low..=high).contains(v))
        };
        let pitch =
            within(0, 0, 127).ok_or_else(|| error("pitch must be 0…127 (60 = middle C)"))?;
        // One hour at most each, so that no sum can overflow.
        let offset_ms = within(1, 0, 3_600_000).ok_or_else(|| {
            error("offsetMs must be a whole number of milliseconds, 0 to 3600000")
        })?;
        let duration_ms = within(2, 1, 3_600_000)
            .ok_or_else(|| error("durMs must be a whole number of milliseconds, 1 to 3600000"))?;
        let velocity = if fields.len() >= 4 {
            within(3, 1, 127).ok_or_else(|| error("velocity must be 1…127"))?
        } else {
            100
        };
        let channel = if fields.len() == 5 {
            within(4, 0, 15).ok_or_else(|| error("channel must be 0…15"))?
        } else {
            0
        };
        notes.push(ParsedNote {
            pitch: pitch as u8,
            offset_ms,
            duration_ms,
            velocity: velocity as u8,
            channel: channel as u8,
        });
    }
    Ok(notes)
}

pub fn smf_timing_violation(notes: &[ParsedNote]) -> Option<String> {
    const LIMIT_MS: i64 = 30 * 60 * 1000;
    notes
        .iter()
        .find(|n| n.offset_ms + n.duration_ms > LIMIT_MS)
        .map(|far| {
            format!(
                "a note ends after 30 minutes (offset {} ms + {} ms): split the sequence",
                far.offset_ms, far.duration_ms
            )
        })
}

const TICKS_PER_QUARTER: i64 = 480;

#[derive(Debug, Clone, PartialEq)]
pub struct NoteEvent {
    pub pitch: u8,
    pub offset_ticks: i64,
    pub duration_ticks: i64,
    pub velocity: u8,
    pub channel: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WriteError {
    Invalid(String),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let WriteError::Invalid(why) = self;
        f.write_str(why)
    }
}

impl std::error::Error for WriteError {}

pub fn ms_to_ticks(offset_ms: i64, duration_ms: i64, tempo: f64) -> (i64, i64) {
    let ticks_per_ms = TICKS_PER_QUARTER as f64 * tempo / 60_000.0;
    let ticks = |ms: i64| (ms as f64 * ticks_per_ms).round() as i64;
    (ticks(offset_ms), ticks(duration_ms).max(1))
}

pub fn generate(
    events: &[NoteEvent],
    bar: i64,
    tempo: f64,
    time_signature: (i64, i64),
) -> Result<Vec<u8>, WriteError> {
    let invalid = |why: String| Err(WriteError::Invalid(why));
    if bar < 1 {
        return invalid("bar must be 1 or more".into());
    }
    if !(5.0..=990.0).contains(&tempo) {
        return invalid("tempo must be between 5 and 990".into());
    }
    let (numerator, denominator) = time_signature;
    if !(1..=32).contains(&numerator) || ![1, 2, 4, 8, 16, 32].contains(&denominator) {
        return invalid(format!(
            "unsupported time signature {numerator}/{denominator}"
        ));
    }
    let ticks_per_bar = TICKS_PER_QUARTER * 4 * numerator / denominator;
    let shift = (bar - 1).saturating_mul(ticks_per_bar);

    // Each note gives two messages. At the same tick, ends come before starts.
    let mut messages: Vec<(i64, u8, [u8; 3])> = Vec::with_capacity(events.len() * 2);
    for e in events {
        let on = shift.saturating_add(e.offset_ticks.max(0));
        let off = on.saturating_add(e.duration_ticks.max(1));
        // A MIDI variable-length quantity holds 28 bits.
        if off > 0x0FFF_FFFF {
            return invalid(format!(
                "the sequence is too long for a MIDI file (bar {bar})"
            ));
        }
        let (channel, pitch) = (e.channel & 0x0F, e.pitch & 0x7F);
        messages.push((on, 1, [0x90 | channel, pitch, (e.velocity & 0x7F).max(1)]));
        messages.push((off, 0, [0x80 | channel, pitch, 0]));
    }
    messages.sort_by_key(|(tick, order, _)| (*tick, *order));

    let mut track: Vec<u8> = vec![0x00, 0xFF, 0x51, 0x03];
    track.extend(big_endian((60_000_000.0 / tempo).round() as i64, 3)); // microseconds per quarter
                                                                        // Numerator, power of two of the denominator, 24 clocks per beat, 8 thirty-seconds per quarter.
    let signature = [numerator as u8, denominator.trailing_zeros() as u8, 24, 8];
    track.extend([0x00, 0xFF, 0x58, 0x04]);
    track.extend(signature);
    let mut last = 0;
    for (tick, _, bytes) in messages {
        track.extend(variable_length(tick - last));
        track.extend(bytes);
        last = tick;
    }
    track.extend([0x00, 0xFF, 0x2F, 0x00]);

    let mut data = b"MThd".to_vec();
    data.extend(big_endian(6, 4));
    data.extend(big_endian(0, 2)); // format 0
    data.extend(big_endian(1, 2)); // one track
    data.extend(big_endian(TICKS_PER_QUARTER, 2));
    data.extend(b"MTrk");
    data.extend(big_endian(track.len() as i64, 4));
    data.extend(track);
    Ok(data)
}

/// 7 bits per byte, high bit set except on the last one.
fn variable_length(value: i64) -> Vec<u8> {
    let mut v = value.max(0);
    let mut bytes = vec![(v & 0x7F) as u8];
    v >>= 7;
    while v > 0 {
        bytes.insert(0, (v & 0x7F) as u8 | 0x80);
        v >>= 7;
    }
    bytes
}

fn big_endian(value: i64, bytes: usize) -> Vec<u8> {
    value.to_be_bytes()[8 - bytes..].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_length_quantity() {
        assert_eq!(variable_length(0), [0x00]);
        assert_eq!(variable_length(127), [0x7F]);
        assert_eq!(variable_length(128), [0x81, 0x00]);
        assert_eq!(variable_length(16383), [0xFF, 0x7F]);
        assert_eq!(variable_length(16384), [0x81, 0x80, 0x00]);
    }

    #[test]
    fn milliseconds_to_ticks() {
        assert_eq!(ms_to_ticks(500, 250, 120.0), (480, 240));
        assert_eq!(ms_to_ticks(0, 0, 120.0).1, 1);
    }

    fn note(pitch: u8, offset_ticks: i64, duration_ticks: i64, velocity: u8) -> NoteEvent {
        NoteEvent {
            pitch,
            offset_ticks,
            duration_ticks,
            velocity,
            channel: 0,
        }
    }

    fn find(bytes: &[u8], part: &[u8]) -> Option<usize> {
        bytes.windows(part.len()).position(|w| w == part)
    }

    #[test]
    fn file_layout_and_note_order() {
        let notes = [note(60, 0, 480, 100), note(64, 480, 480, 90)];
        let bytes = generate(&notes, 1, 120.0, (4, 4)).unwrap();
        assert_eq!(&bytes[0..4], b"MThd");
        assert_eq!(bytes[8..14], [0, 0, 0, 1, 0x01, 0xE0]);
        assert_eq!(&bytes[14..18], b"MTrk");
        // 120 = 500,000 microseconds per quarter = 07 A1 20.
        assert_eq!(bytes[22..29], [0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20]);
        assert!(bytes.ends_with(&[0x00, 0xFF, 0x2F, 0x00]));
        let off = find(&bytes, &[0x80, 0x3C, 0x00]).unwrap();
        let on = find(&bytes, &[0x90, 0x40, 0x5A]).unwrap();
        assert!(off < on);
        let declared = u32::from_be_bytes(bytes[18..22].try_into().unwrap());
        assert_eq!(declared as usize, bytes.len() - 22);
    }

    #[test]
    fn bar_offset_and_refusals() {
        let one = [note(60, 0, 10, 100)];
        let at_bar_3 = generate(&one, 3, 120.0, (4, 4)).unwrap();
        // Two bars of 4/4 = 3,840 ticks = 9E 00.
        assert!(find(&at_bar_3, &[0x9E, 0x00, 0x90, 0x3C, 0x64]).is_some());
        assert!(generate(&one, 0, 120.0, (4, 4)).is_err());
        assert!(generate(&one, 1, 2.0, (4, 4)).is_err());
        assert!(generate(&one, 1, 120.0, (4, 3)).is_err());
    }

    #[test]
    fn time_signature_bytes_and_long_sequences() {
        let six_eight = generate(&[note(60, 0, 10, 100)], 2, 90.0, (6, 8)).unwrap();
        assert!(find(&six_eight, &[0x00, 0xFF, 0x58, 0x04, 0x06, 0x03, 24, 8]).is_some());
        // One bar of 6/8 = 1,440 ticks = 8B 20.
        assert!(find(&six_eight, &[0x8B, 0x20, 0x90, 0x3C, 0x64]).is_some());
        assert!(generate(&[note(60, 0x0FFF_FFFF, 10, 100)], 1, 120.0, (4, 4)).is_err());
        assert!(generate(&[note(60, 0, 10, 100)], i64::MAX, 120.0, (4, 4)).is_err());
    }

    #[test]
    fn notes_separated_by_windows_line_ends() {
        let parsed = parse("60,0,480\r\n64,500,480\r\n").unwrap();
        assert_eq!(parsed.iter().map(|n| n.pitch).collect::<Vec<_>>(), [60, 64]);
    }

    #[test]
    fn note_parser() {
        let parsed = parse("60,0,480; 64,500,480,90 ;67,1000,480,110,9").unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].velocity, 100);
        assert_eq!(parsed[1].velocity, 90);
        assert_eq!(parsed[2].channel, 9);
        for bad in [
            "128,0,10",
            "60,-1,10",
            "60,0,0",
            "60,0",
            "60,0,10,0",
            "60,0,10,100,16",
            "do,0,10",
            "60,9223372036854775807,1",
        ] {
            assert!(parse(bad).is_err(), "wrongly accepted: {bad}");
        }
        assert!(parse("60,0,500;64,500,500").is_ok());
        assert!(smf_timing_violation(&parse("60,1800000,10").unwrap()).is_some());
        assert!(smf_timing_violation(&parsed).is_none());
    }
}
