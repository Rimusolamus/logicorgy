//! The files of a set of stems: their order, their track names, and which are already in the project.

use crate::macos::paths::{
    base_name, compare_like_finder, composed, contains_ignoring_case, equal_ignoring_case,
    extension, last_component,
};
use std::collections::HashSet;

pub const AUDIO_EXTENSIONS: [&str; 9] = [
    "wav", "wave", "aif", "aiff", "aifc", "caf", "mp3", "m4a", "flac",
];

/// Beyond that it is not a set of stems: it is a folder of samples.
pub const LIMIT: usize = 32;

pub fn extension_list() -> String {
    let mut all = AUDIO_EXTENSIONS;
    all.sort_unstable();
    all.join(", ")
}

pub fn is_audio(name: &str) -> bool {
    let last = last_component(name);
    !last.starts_with('.') && AUDIO_EXTENSIONS.contains(&extension(&last).to_lowercase().as_str())
}

/// The number at the head of a file name: "2 Drums" gives (2, "Drums"), "03 - Bass" gives (3, "Bass").
fn numbered(base: &str) -> Option<(i64, String)> {
    let digits = base.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&digits) {
        return None;
    }
    let after = &base[digits..];
    let rest = after.trim_start_matches([' ', '.', '_', '-']);
    if rest.len() == after.len() || rest.is_empty() {
        return None;
    }
    Some((base[..digits].parse().ok()?, rest.to_string()))
}

/// The numbers, when the whole set is NUMBERED (0, 1, 2… or 1, 2, 3…, without gap or double). "808 Bass" or "12 String
/// Guitar" is not a numbering: a number is only removed when it orders the whole set.
fn numbering(bases: &[String]) -> Option<Vec<i64>> {
    if bases.len() < 2 {
        return None;
    }
    let numbers: Vec<i64> = bases
        .iter()
        .map(|b| numbered(b).map(|(n, _)| n))
        .collect::<Option<_>>()?;
    let (low, high) = (*numbers.iter().min()?, *numbers.iter().max()?);
    let distinct: HashSet<&i64> = numbers.iter().collect();
    (distinct.len() == numbers.len() && low <= 1 && high - low == numbers.len() as i64 - 1)
        .then_some(numbers)
}

/// The files in the order of the session: their numbering if they have one, else the Finder's order.
pub fn ordered(files: &[String]) -> Vec<String> {
    let bases: Vec<String> = files.iter().map(|f| base_name(f)).collect();
    if let Some(numbers) = numbering(&bases) {
        let mut pairs: Vec<(i64, &String)> = numbers.into_iter().zip(files).collect();
        pairs.sort_by_key(|(n, _)| *n);
        return pairs.into_iter().map(|(_, f)| f.clone()).collect();
    }
    let mut out = files.to_vec();
    out.sort_by(|a, b| compare_like_finder(&last_component(a), &last_component(b)));
    out
}

/// Is a stem already in the project? Yes when a region bears exactly the file's name, on any track: the planned track name
/// changes when the folder changes between two calls, and the user may have renamed the track. Otherwise the track must
/// bear the planned name and one of its regions must look like the file. "rows": each track's name and region names.
pub fn is_already_in(file: &str, track: &str, rows: &[(String, Vec<String>)]) -> bool {
    let base = base_name(file);
    if base.is_empty() {
        return false;
    }
    let track = composed(track);
    rows.iter().any(|(name, regions)| {
        regions.iter().any(|r| equal_ignoring_case(r, &base))
            || composed(name) == track
                && regions
                    .iter()
                    .any(|r| contains_ignoring_case(r, &base) || contains_ignoring_case(&base, r))
    })
}

/// The track name of each file, in the given order: without extension, without the numbering of the set, and without the
/// beginning common to all when it ends with a separator ("Worry - Drums", "Worry - Bass" give "Drums", "Bass").
pub fn track_names(files: &[String]) -> Vec<String> {
    const SEPARATORS: [char; 8] = ['-', '_', '(', '[', ':', '|', '–', '—'];
    let mut names: Vec<String> = files
        .iter()
        .map(|f| composed(base_name(f).trim()))
        .collect();
    if numbering(&names).is_some() {
        names = names
            .into_iter()
            .map(|n| numbered(&n).map_or(n, |(_, rest)| rest))
            .collect();
    }
    if names.len() < 2 {
        return names;
    }
    let mut cut: Vec<char> = names[0].chars().collect();
    for name in &names[1..] {
        let common = cut.iter().zip(name.chars()).take_while(|(a, b)| **a == *b);
        cut.truncate(common.count());
    }
    // Back to the last separator of the common beginning: never in the middle of a word ("Backing", "Bass").
    while let Some(last) = cut.last().filter(|c| !SEPARATORS.contains(c)) {
        let before = cut.iter().rev().find(|c| **c != ' ');
        if *last == ' ' && before.is_some_and(|c| SEPARATORS.contains(c)) {
            break;
        }
        cut.pop();
    }
    let Some(opener) = cut.iter().rev().find(|c| **c != ' ').copied() else {
        return names;
    };
    let trimmed: Vec<String> = names
        .iter()
        .map(|name| {
            let rest: String = name.chars().skip(cut.len()).collect();
            let mut rest = rest.trim();
            for (open, close) in [('(', ')'), ('[', ']')] {
                if opener == open && rest.ends_with(close) && !rest.contains(open) {
                    rest = &rest[..rest.len() - 1];
                }
            }
            rest.trim().to_string()
        })
        .collect();
    let distinct: HashSet<&String> = trimmed.iter().collect();
    if trimmed.iter().any(String::is_empty) || distinct.len() != trimmed.len() {
        return names;
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn numbered_set_is_ordered_and_loses_its_numbers() {
        let files = strings(&[
            "8 Other.wav",
            "2 Drums.wav",
            "0 Lead Vocals.wav",
            "1 Backing Vocals.wav",
            "3 Bass.wav",
            "4 Guitar.wav",
            "5 Keyboard.wav",
            "6 Percussion.wav",
            "7 Synth.wav",
        ]);
        let ordered = ordered(&files);
        assert_eq!(ordered[0], "0 Lead Vocals.wav");
        assert_eq!(ordered[8], "8 Other.wav");
        assert_eq!(
            track_names(&ordered),
            [
                "Lead Vocals",
                "Backing Vocals",
                "Drums",
                "Bass",
                "Guitar",
                "Keyboard",
                "Percussion",
                "Synth",
                "Other"
            ]
        );
    }

    fn named(v: &[&str]) -> Vec<String> {
        track_names(&strings(v))
    }

    #[test]
    fn a_number_that_is_part_of_the_name_is_kept() {
        assert_eq!(
            named(&["808 Bass.wav", "12 String Guitar.wav"]),
            ["808 Bass", "12 String Guitar"]
        );
        assert_eq!(named(&["808 Bass.wav"]), ["808 Bass"]);
        assert_eq!(numbering(&strings(&["1 Drums", "3 Bass"])), None);
        assert_eq!(numbering(&strings(&["1 Drums", "1 Bass"])), None);
        assert_eq!(
            numbering(&strings(&["01 - Drums", "02 - Bass"])),
            Some(vec![1, 2])
        );
    }

    #[test]
    fn common_prefix_is_removed_only_at_a_separator() {
        assert_eq!(
            named(&[
                "Worry - Drums.wav",
                "Worry - Bass.wav",
                "Worry - Lead Vocals.wav"
            ]),
            ["Drums", "Bass", "Lead Vocals"]
        );
        assert_eq!(
            named(&["Song (Vocals).mp3", "Song (Instrumental).mp3"]),
            ["Vocals", "Instrumental"]
        );
        assert_eq!(
            named(&["song_drums.wav", "song_bass.wav"]),
            ["drums", "bass"]
        );
        assert_eq!(
            named(&["Backing Vocals.wav", "Bass.wav"]),
            ["Backing Vocals", "Bass"]
        );
        assert_eq!(
            named(&["Lead Vocals.wav", "Lead Guitar.wav"]),
            ["Lead Vocals", "Lead Guitar"]
        );
        assert_eq!(
            named(&["Mix - .wav", "Mix - Bass.wav"]),
            ["Mix -", "Mix - Bass"]
        );
    }

    #[test]
    fn a_stem_already_in_is_recognised_when_the_folder_grew() {
        let rows = |name: &str, regions: &[&str]| vec![(name.to_string(), strings(regions))];
        assert_eq!(named(&["Demo 01 - Drums.wav"]), ["Demo 01 - Drums"]);
        let project = rows("Demo 01 - Drums", &["Demo 01 - Drums"]);
        assert!(is_already_in(
            "/stems/Demo 01 - Drums.wav",
            "Drums",
            &project
        ));
        assert!(!is_already_in(
            "/stems/Demo 01 - Bass.wav",
            "Bass",
            &project
        ));
        assert!(is_already_in(
            "Drums.wav",
            "Drums",
            &rows("Kit", &["drums"])
        ));
        let backing = rows("Backing Vocals", &["Backing Vocals"]);
        assert!(!is_already_in("Vocals.wav", "Vocals", &backing));
        assert!(is_already_in(
            "Backing Vocals.wav",
            "Backing Vocals",
            &backing
        ));
        // Logic adds "_1" or "#01" to region names.
        assert!(is_already_in(
            "Song - Bass.wav",
            "Bass",
            &rows("Bass", &["Song - Bass_1"])
        ));
        assert!(!is_already_in(
            "Song - Bass.wav",
            "Bass",
            &rows("Bass", &[])
        ));
        assert!(!is_already_in("", "", &project));
    }

    #[test]
    fn unnumbered_files_follow_finder_order() {
        assert_eq!(
            ordered(&strings(&["drums 10.wav", "drums 2.wav", "Bass.wav"])),
            ["Bass.wav", "drums 2.wav", "drums 10.wav"]
        );
    }

    #[test]
    fn audio_files_only() {
        assert!(is_audio("Drums.WAV"));
        assert!(is_audio("folder/Bass.flac"));
        assert!(!is_audio("notes.txt"));
        assert!(!is_audio("._Drums.wav"));
        assert!(!is_audio("Drums"));
    }
}
