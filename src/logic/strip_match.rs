use crate::logic::tracks;
use crate::logic::tracks::Header;
use crate::macos::ax::Element;
use std::collections::{BTreeMap, HashMap};

/// True when the names of the shown tracks are found, in one piece, among the strips that bear a track's name. After an
/// undone track sort, Logic restores the track list but NOT the order of the strips: matching namesakes by rank then aims
/// at the wrong strip.
fn strips_follow_track_order<S: AsRef<str>, T: AsRef<str>>(
    strip_names: &[S],
    track_names: &[T],
) -> bool {
    if track_names.is_empty() {
        return true;
    }
    let tracks: Vec<&str> = track_names.iter().map(AsRef::as_ref).collect();
    let known: Vec<&str> = strip_names
        .iter()
        .map(AsRef::as_ref)
        .filter(|s| tracks.contains(s))
        .collect();
    known.windows(tracks.len()).any(|w| w == tracks)
}

fn names_of(headers: &[Header]) -> Vec<&str> {
    headers.iter().map(|h| h.name.as_str()).collect()
}

fn descriptions(strips: &[Element]) -> Vec<String> {
    strips.iter().map(Element::description).collect()
}

/// A name borne by one track and one strip always matches; a shared name only when the strips follow the track order.
fn rank_match_allowed(same_count: usize, strips: &[Element], headers: &[Header]) -> bool {
    same_count == 1 || strips_follow_track_order(&descriptions(strips), &names_of(headers))
}

/// The Mixer strip of each track of the list: same name, same rank among the tracks of that name. Nothing is guessed when
/// the counts differ, nor for a shared name when the orders differ.
pub fn strip_index_by_track(headers: &[Header], strips: &[Element]) -> HashMap<usize, usize> {
    let tracks: Vec<(usize, &str)> = headers.iter().map(|h| (h.index, h.name.as_str())).collect();
    match_strips(&tracks, &descriptions(strips))
}

fn match_strips(tracks: &[(usize, &str)], strip_names: &[String]) -> HashMap<usize, usize> {
    let track_names: Vec<&str> = tracks.iter().map(|t| t.1).collect();
    let orders_agree = strips_follow_track_order(strip_names, &track_names);
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, name) in tracks {
        by_name.entry(name).or_default().push(*index);
    }
    let mut map = HashMap::new();
    for (name, mut indexes) in by_name {
        let same: Vec<usize> = (0..strip_names.len())
            .filter(|i| strip_names[*i] == name)
            .collect();
        if same.len() == indexes.len() && (same.len() == 1 || orders_agree) {
            indexes.sort_unstable();
            map.extend(indexes.into_iter().zip(same));
        }
    }
    map
}

pub fn header_by_rank(main: &Element, strips: &[Element], strip: &Element) -> Option<Header> {
    let name = strip.description();
    let same_strips: Vec<&Element> = strips.iter().filter(|s| s.description() == name).collect();
    let headers = tracks::track_headers(main);
    let same = headers.iter().filter(|h| h.name == name).count();
    if same == 0 || same != same_strips.len() || !rank_match_allowed(same, strips, &headers) {
        return None;
    }
    let rank = same_strips.iter().position(|s| *s == strip)?;
    headers.into_iter().filter(|h| h.name == name).nth(rank)
}

pub fn strip_by_track(headers: &[Header], strips: &[Element]) -> BTreeMap<usize, usize> {
    strip_index_by_track(headers, strips).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_order_against_track_order() {
        let tracks = ["Audio 1", "Stems", "Vox", "Audio 2", "Organ", "Organ"];
        let agree = |strips: &[&str], tracks: &[&str]| strips_follow_track_order(strips, tracks);
        assert!(agree(
            &[
                "Audio 1",
                "Stems",
                "Vox",
                "Audio 2",
                "Organ",
                "Organ",
                "Stereo Out",
                "Master"
            ],
            &tracks
        ));
        assert!(!agree(
            &[
                "Audio 1",
                "Audio 2",
                "Organ",
                "Organ",
                "Stems",
                "Vox",
                "Stereo Out"
            ],
            &tracks
        ));
        assert!(agree(&tracks, &["Vox", "Audio 2"]));
        assert!(agree(&["A"], &[]));
    }

    #[test]
    fn strips_are_matched_by_name_and_rank() {
        let strips =
            |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
        let tracks = [(0, "Kick"), (1, "Organ"), (2, "Organ")];
        assert_eq!(
            match_strips(&tracks, &strips(&["Kick", "Organ", "Organ", "Master"])),
            HashMap::from([(0, 0), (1, 1), (2, 2)])
        );
        assert_eq!(
            match_strips(&tracks, &strips(&["Organ", "Organ", "Kick"])),
            HashMap::from([(0, 2)])
        );
        assert_eq!(
            match_strips(&tracks, &strips(&["Kick", "Organ"])),
            HashMap::from([(0, 0)])
        );
    }
}
