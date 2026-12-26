use crate::logic::app;
use crate::logic::tracks::{track_headers, track_index};
use crate::macos::ax::Element;
use crate::macos::screen::ordered;
use crate::macos::search::is_selected;
use crate::shared::text::contains_ci;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct RegionInfo {
    pub name: String,
    /// "audio", "midi", or the first word of Logic's own type ("drummer", "pattern"…).
    pub kind: String,
    pub track_index: usize,
    pub start_bar: i64,
    pub end_bar: i64,
}

/// A region's name without its state (", muted"…).
pub fn region_base_name(region: &Element) -> String {
    [", muted", ", selected", ", looped", ", no output"]
        .iter()
        .fold(region.description(), |d, suffix| d.replace(suffix, ""))
}

/// "9 bars 153 ticks" gives 9; "4 beats 4 divisions" gives 1 (Logic leaves bar 1 out).
fn bar_in_span(span: &str) -> i64 {
    let words: Vec<&str> = span.split_whitespace().collect();
    words
        .windows(2)
        .find(|w| w[1] == "bar" || w[1] == "bars")
        .and_then(|w| w[0].parse().ok())
        .unwrap_or(1)
}

/// "Region starts at 4 beats 226 ticks  and ends at 9 bars 153 ticks , Audio region. …": start bar, end bar, kind.
fn parse_region_help(help: &str) -> (i64, i64, String) {
    let span = help
        .split_once("starts at ")
        .and_then(|(_, rest)| rest.split_once(" and ends at "));
    let (start, end) = span.map_or((1, 1), |(from, rest)| {
        (
            bar_in_span(from),
            bar_in_span(rest.split(" ,").next().unwrap_or("")),
        )
    });
    // On an audio region with Flex, Logic can describe the tool instead ("Flex Marker Plus 3 tool. …", "Transient Plus 3
    // tool. …"), and the text changes from one reading to the next.
    let tail = help.split_once(" , ").map(|(_, tail)| tail.to_lowercase());
    let kind = tail.map_or("region".into(), |tail| {
        let words: Vec<&str> = tail
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        ["audio", "midi"]
            .into_iter()
            .find(|k| words.iter().any(|w| w.starts_with(k)))
            .or_else(|| {
                let first = words.first().copied()?;
                Some(match first {
                    "flex" | "transient" | "quantize" | "pitch" => "audio",
                    other => other,
                })
            })
            .unwrap_or("region")
            .to_string()
    });
    (start, end, kind)
}

fn is_editor(description: &str) -> bool {
    [
        "Session Player",
        "Drummer",
        "Editor",
        "Piano Roll",
        "Score",
        "Step",
    ]
    .iter()
    .any(|w| description.contains(w))
}

/// With the automation shown, Logic 13.0.1 gives no lane at all: every track would read as empty.
pub fn regions_are_hidden(main: &Element) -> bool {
    region_elements(main).1 == 0 && !track_headers(main).is_empty()
}

fn region_elements(main: &Element) -> (Vec<(usize, Element)>, usize) {
    fn walk(e: &Element, depth: usize, out: &mut Vec<(usize, Element)>, lanes: &mut usize) {
        let [role, label] = e.texts(["AXRole", "AXDescription"]);
        if role == "AXLayoutArea" {
            if let Some(index) = track_index(&label) {
                *lanes += 1;
                out.extend(
                    e.children()
                        .into_iter()
                        .filter(|k| {
                            let [role, help] = k.texts(["AXRole", "AXHelp"]);
                            role == "AXLayoutItem" && help.to_lowercase().contains("region")
                        })
                        .map(|k| (index, k)),
                );
                return;
            }
        }
        if depth > 0 {
            e.children()
                .iter()
                .for_each(|c| walk(c, depth - 1, out, lanes));
        }
    }
    let (mut out, mut lanes) = (Vec::new(), 0);
    main.children()
        .iter()
        .filter(|e| e.description() == "Tracks")
        .for_each(|zone| walk(zone, 11, &mut out, &mut lanes));
    // Another layout of the window; never the editors, whose lane is numbered from 1 whatever its track.
    if lanes == 0 {
        main.children()
            .iter()
            .filter(|e| !e.children().is_empty() && !is_editor(&e.description()))
            .for_each(|part| walk(part, 11, &mut out, &mut lanes));
    }
    (out, lanes)
}

/// Regions sorted by track then start, the number of track headers, the number of lanes.
pub fn regions(main: &Element) -> (Vec<RegionInfo>, usize, usize) {
    let (elements, lanes) = region_elements(main);
    let mut infos: Vec<RegionInfo> = elements
        .iter()
        .map(|(index, e)| describe_region(e, *index))
        .collect();
    infos.sort_by_key(|r| (r.track_index, r.start_bar));
    (infos, track_headers(main).len(), lanes)
}

fn describe_region(region: &Element, track_index: usize) -> RegionInfo {
    let (start_bar, end_bar, kind) = parse_region_help(&region.help());
    RegionInfo {
        name: region_base_name(region),
        kind,
        track_index,
        start_bar,
        end_bar,
    }
}

/// The help text of every visible region: Logic writes its start and end there to the tick.
pub fn region_help_texts(main: &Element) -> Vec<(usize, String)> {
    region_elements(main)
        .0
        .into_iter()
        .map(|(index, e)| (index, e.help()))
        .collect()
}

fn selected_regions(main: &Element) -> Vec<Element> {
    all_regions(main).into_iter().filter(is_selected).collect()
}

pub fn selected_region_names(main: &Element) -> Vec<String> {
    selected_regions(main)
        .iter()
        .map(region_base_name)
        .collect()
}

/// A region's identity: its name, its track and its positions (Logic's help text). Two copies of the same name differ.
pub fn region_key(region: &Element) -> String {
    let lane = region.parent().map(|p| p.description()).unwrap_or_default();
    format!("{} | {lane} | {}", region_base_name(region), region.help())
}

pub fn selected_region_keys(main: &Element) -> Vec<String> {
    let mut keys: Vec<String> = selected_regions(main).iter().map(region_key).collect();
    keys.sort();
    keys
}

pub fn region_rows(list: &[RegionInfo]) -> Vec<Value> {
    list.iter()
        .map(|r| json!({"name": r.name, "kind": r.kind, "track_index": r.track_index, "start_bar": r.start_bar, "end_bar": r.end_bar}))
        .collect()
}

pub fn all_regions(main: &Element) -> Vec<Element> {
    fn walk(e: &Element, depth: usize, hits: &mut Vec<Element>) {
        if e.role() == "AXLayoutItem" && contains_ci(&e.help(), "region") {
            hits.push(e.clone());
            return;
        }
        if depth > 0 {
            e.children().iter().for_each(|c| walk(c, depth - 1, hits));
        }
    }
    let mut hits = Vec::new();
    // An open editor shows the region it edits a second time.
    let tracks = app::areas(main, "Tracks");
    if tracks.is_empty() {
        walk(main, 14, &mut hits);
    }
    tracks.iter().for_each(|zone| walk(zone, 13, &mut hits));
    hits.sort_by_cached_key(|e| {
        let (x, y) = e.position();
        (ordered(y), ordered(x))
    });
    hits
}

#[derive(Debug, Clone, Default)]
pub struct RegionSnapshot {
    pub regions: Vec<RegionInfo>,
    pub track_count: usize,
    /// Every track of the list shows its lane.
    pub complete: bool,
}

/// WITHOUT the track index: a track inserted above shifts the index of the regions already there.
fn region_identity(r: &RegionInfo) -> String {
    format!("{}|{}|{}|{}", r.name, r.start_bar, r.end_bar, r.kind)
}

/// Regions there after and not before. Counted: two identical regions on two tracks count twice.
pub fn new_regions(before: &RegionSnapshot, after: &RegionSnapshot) -> Vec<RegionInfo> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for r in &before.regions {
        *counts.entry(region_identity(r)).or_default() += 1;
    }
    after
        .regions
        .iter()
        .filter(|r| match counts.get_mut(&region_identity(r)) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .cloned()
        .collect()
}

pub fn region_snapshot() -> RegionSnapshot {
    let Some(main) = app::app().and_then(|a| app::main_window(&a)) else {
        return RegionSnapshot::default();
    };
    let (regions, track_count, lane_count) = regions(&main);
    RegionSnapshot {
        regions,
        track_count,
        complete: track_count > 0 && lane_count >= track_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_help_is_read() {
        let help = "Region starts at 4 beats 4 divisions 226 ticks  and ends at 9 bars 153 ticks , Audio region. Drag";
        assert_eq!(parse_region_help(help), (1, 9, "audio".into()));
        assert_eq!(
            parse_region_help("Region starts at 5 bars  and ends at 21 bars , Drummer region."),
            (5, 21, "drummer".into())
        );
        let tool = "Region starts at 9 bars  and ends at 13 bars , Transient Plus 3 tool. Hover over a transient marker";
        assert_eq!(parse_region_help(tool), (9, 13, "audio".into()));
        assert_eq!(parse_region_help("nothing"), (1, 1, "region".into()));
    }

    fn region(name: &str, track_index: usize, start_bar: i64) -> RegionInfo {
        RegionInfo {
            name: name.into(),
            kind: "audio".into(),
            track_index,
            start_bar,
            end_bar: start_bar + 4,
        }
    }

    #[test]
    fn only_new_regions_are_reported() {
        let snapshot = |regions: Vec<RegionInfo>| RegionSnapshot {
            regions,
            ..Default::default()
        };
        let before = snapshot(vec![region("A", 0, 1), region("B", 1, 1)]);
        let after = snapshot(vec![
            region("A", 1, 1),
            region("A", 0, 1),
            region("B", 2, 1),
        ]);
        let added = new_regions(&before, &after);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].name, "A");
        assert!(new_regions(&after, &before).is_empty());
    }
}
