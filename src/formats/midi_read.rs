use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn be32(b: &[u8], i: usize) -> usize {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

fn be16(b: &[u8], i: usize) -> i64 {
    u16::from_be_bytes([b[i], b[i + 1]]) as i64
}

fn after_header(b: &[u8]) -> Option<usize> {
    if b.len() < 14 || &b[..4] != b"MThd" {
        return None;
    }
    let length = be32(b, 4);
    (length >= 6 && 8 + length <= b.len()).then_some(8 + length)
}

fn track_chunk(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let end = i + 8 + be32(b, i + 4);
    (&b[i..i + 4] == b"MTrk" && end <= b.len()).then_some((i + 8, end))
}

/// What a standard MIDI file holds: format, tracks, division, number of notes, pitches. "None" when it cannot be read to
/// its end.
pub fn midi_file_summary(b: &[u8]) -> Option<(i64, i64, i64, i64, BTreeSet<i64>)> {
    let mut i = after_header(b)?;
    let (format, declared, division) = (be16(b, 8), be16(b, 10), be16(b, 12));
    let (mut tracks, mut notes) = (0, 0);
    let mut pitches = BTreeSet::new();
    fn skip(b: &[u8], p: &mut usize, end: usize) {
        let mut n = 0;
        for _ in 0..4 {
            if *p >= end {
                break;
            }
            let byte = b[*p];
            *p += 1;
            n = n << 7 | (byte & 0x7F) as usize;
            if byte & 0x80 == 0 {
                break;
            }
        }
        *p += n;
    }
    while i + 8 <= b.len() {
        let (mut p, end) = track_chunk(b, i)?;
        let mut running = 0u8;
        while p < end {
            let mut read = 0;
            while p < end && b[p] & 0x80 != 0 && read < 4 {
                p += 1;
                read += 1;
            }
            p += 1;
            if p >= end {
                break;
            }
            let mut status = b[p];
            if status & 0x80 != 0 {
                p += 1;
            } else {
                status = running;
            }
            match status {
                0xFF => {
                    if p >= end {
                        return None;
                    }
                    p += 1; // type of the meta event
                    skip(b, &mut p, end);
                }
                0xF0 | 0xF7 => skip(b, &mut p, end),
                _ if status & 0x80 == 0 => return None, // a data byte without a status
                _ => {
                    running = status;
                    let kind = status & 0xF0;
                    let size = if kind == 0xC0 || kind == 0xD0 { 1 } else { 2 };
                    if p + size > end {
                        return None;
                    }
                    if kind == 0x90 && b[p + 1] > 0 {
                        notes += 1;
                        pitches.insert(b[p] as i64);
                    }
                    p += size;
                }
            }
        }
        tracks += 1;
        i = end;
    }
    (tracks > 0 && (declared == 0 || tracks <= declared))
        .then_some((format, tracks, division, notes, pitches))
}

/// A note read in a MIDI file, in ticks from the start of the file. Channels count from 1.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiNote {
    pub tick: i64,
    pub length_ticks: i64,
    pub pitch: i64,
    pub velocity: i64,
    pub channel: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MidiContent {
    pub format: i64,
    pub tracks: i64,
    pub division: i64,
    pub numerator: i64,
    pub denominator: i64,
    pub bpm: Option<f64>,
    pub notes: Vec<MidiNote>,
}

fn quantity(b: &[u8], p: &mut usize, end: usize) -> Option<usize> {
    let mut n = 0;
    for _ in 0..4 {
        if *p >= end {
            return None;
        }
        let byte = b[*p];
        *p += 1;
        n = n << 7 | (byte & 0x7F) as usize;
        if byte & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

/// Every note, each note-on paired with its note-off by channel and pitch. "None" when the file cannot be read to its end, or
/// counts time in frames (SMPTE) and not in ticks.
pub fn midi_file_content(b: &[u8]) -> Option<MidiContent> {
    let mut i = after_header(b)?;
    let (format, division) = (be16(b, 8), be16(b, 12));
    if division & 0x8000 != 0 || division == 0 {
        return None;
    }
    let (mut numerator, mut denominator, mut saw_signature) = (4, 4, false);
    let mut tracks = 0;
    let mut bpm = None;
    let mut notes: Vec<MidiNote> = Vec::new();
    while i + 8 <= b.len() {
        let (mut p, end) = track_chunk(b, i)?;
        let mut running = 0u8;
        let mut tick = 0i64;
        // (channel, pitch) to the starts still held (tick, velocity).
        let mut held: BTreeMap<(i64, i64), VecDeque<(i64, i64)>> = BTreeMap::new();
        let note = |channel, pitch, (start, velocity): (i64, i64), tick: i64| MidiNote {
            tick: start,
            length_ticks: (tick - start).max(0),
            pitch,
            velocity,
            channel: channel + 1,
        };
        while p < end {
            tick += quantity(b, &mut p, end)? as i64;
            if p >= end {
                break;
            }
            let mut status = b[p];
            if status & 0x80 != 0 {
                p += 1;
            } else {
                status = running;
            }
            match status {
                0xFF => {
                    if p >= end {
                        return None;
                    }
                    let kind = b[p];
                    p += 1;
                    let n = quantity(b, &mut p, end)?;
                    if p + n > end {
                        return None;
                    }
                    if kind == 0x51 && n == 3 && bpm.is_none() {
                        let microseconds = u32::from_be_bytes([0, b[p], b[p + 1], b[p + 2]]);
                        if microseconds > 0 {
                            bpm = Some(60_000_000.0 / microseconds as f64);
                        }
                    }
                    if kind == 0x58 && n >= 2 && !saw_signature && b[p] > 0 && b[p + 1] < 8 {
                        numerator = b[p] as i64;
                        denominator = 1 << b[p + 1];
                        saw_signature = true;
                    }
                    p += n;
                }
                0xF0 | 0xF7 => {
                    let n = quantity(b, &mut p, end)?;
                    if p + n > end {
                        return None;
                    }
                    p += n;
                }
                _ if !(0x80..0xF0).contains(&status) => return None,
                _ => {
                    running = status;
                    let (kind, channel) = (status & 0xF0, (status & 0x0F) as i64);
                    let size = if kind == 0xC0 || kind == 0xD0 { 1 } else { 2 };
                    if p + size > end {
                        return None;
                    }
                    if kind == 0x90 || kind == 0x80 {
                        let (pitch, velocity) = (b[p] as i64, b[p + 1] as i64);
                        let waiting = held.entry((channel, pitch)).or_default();
                        if kind == 0x90 && velocity > 0 {
                            waiting.push_back((tick, velocity));
                        } else if let Some(start) = waiting.pop_front() {
                            notes.push(note(channel, pitch, start, tick));
                        }
                    }
                    p += size;
                }
            }
        }
        // A note never released lasts until the end of its track.
        for ((channel, pitch), waiting) in held {
            notes.extend(
                waiting
                    .into_iter()
                    .map(|start| note(channel, pitch, start, tick)),
            );
        }
        tracks += 1;
        i = end;
    }
    if tracks == 0 {
        return None;
    }
    notes.sort_by_key(|n| (n.tick, n.pitch, n.channel));
    Some(MidiContent {
        format,
        tracks,
        division,
        numerator,
        denominator,
        bpm,
        notes,
    })
}

/// As Logic shows it: 60 = C3.
pub fn note_name(pitch: i64) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!("{}{}", NAMES[pitch.rem_euclid(12) as usize], pitch / 12 - 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::midi_write::{generate, NoteEvent};

    fn one_track_file(track: &[u8]) -> Vec<u8> {
        let mut file = b"MThd".to_vec();
        file.extend([0, 0, 0, 6, 0, 0, 0, 1, 0x01, 0xE0]);
        file.extend(b"MTrk");
        file.extend([0, 0, 0, track.len() as u8]);
        file.extend(track);
        file
    }

    #[test]
    fn midi_file_is_read_back() {
        let track = [
            0x00, 0xFF, 0x03, 0x03, 0x50, 0x61, 0x64, 0x00, 0x90, 60, 100, 0x60, 62, 90, 0x60, 60,
            0, 0x00, 62, 0, 0x00, 0xFF, 0x2F, 0x00,
        ];
        let file = one_track_file(&track);
        let (_, _, division, notes, pitches) = midi_file_summary(&file).unwrap();
        assert_eq!(notes, 2);
        assert_eq!(pitches, BTreeSet::from([60, 62]));
        assert_eq!(division, 480);
        assert!(midi_file_summary(b"not a midi file").is_none());
        assert!(
            midi_file_summary(&file[..file.len() - 6]).is_none(),
            "a truncated track"
        );
    }

    fn event(
        pitch: u8,
        offset_ticks: i64,
        duration_ticks: i64,
        velocity: u8,
        channel: u8,
    ) -> NoteEvent {
        NoteEvent {
            pitch,
            offset_ticks,
            duration_ticks,
            velocity,
            channel,
        }
    }

    #[test]
    fn notes_are_read_back_with_their_bars() {
        let events = [
            event(60, 0, 480, 100, 0),
            event(64, 480, 240, 90, 0),
            event(67, 480, 960, 80, 0),
            event(48, 1440, 120, 70, 1),
        ];
        let data = generate(&events, 5, 96.5, (3, 4)).unwrap();
        let content = midi_file_content(&data).unwrap();
        assert_eq!(
            (content.division, content.numerator, content.denominator),
            (480, 3, 4)
        );
        assert!((content.bpm.unwrap() - 96.5).abs() < 0.001);
        let all = |field: fn(&MidiNote) -> i64| content.notes.iter().map(field).collect::<Vec<_>>();
        assert_eq!(all(|n| n.pitch), [60, 64, 67, 48]);
        assert_eq!(all(|n| n.length_ticks), [480, 240, 960, 120]);
        assert_eq!(all(|n| n.velocity), [100, 90, 80, 70]);
        assert_eq!(all(|n| n.channel), [1, 1, 1, 2]);
        assert_eq!(content.notes[0].tick, 4 * 3 * 480);
        assert_eq!(midi_file_summary(&data).unwrap().3, 4);
    }

    #[test]
    fn a_file_that_cannot_be_read_gives_no_notes() {
        let data = generate(&[event(60, 0, 480, 100, 0)], 1, 120.0, (4, 4)).unwrap();
        assert!(midi_file_content(b"not a midi file").is_none());
        assert!(
            midi_file_content(&data[..data.len() - 6]).is_none(),
            "a truncated track"
        );
        let mut smpte = data.clone();
        smpte[12] = 0xE7;
        assert!(midi_file_content(&smpte).is_none());
        // A note never released lasts until the end of its track.
        let open = one_track_file(&[0, 0x90, 60, 100, 0x83, 0x60, 0xFF, 0x2F, 0]);
        assert_eq!(
            midi_file_content(&open).unwrap().notes,
            [MidiNote {
                tick: 0,
                length_ticks: 480,
                pitch: 60,
                velocity: 100,
                channel: 1
            }]
        );
        assert_eq!(note_name(60), "C3");
        assert_eq!(note_name(0), "C-2");
        assert_eq!(note_name(127), "G8");
    }
}
