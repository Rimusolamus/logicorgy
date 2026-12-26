use crate::logic::fader::fader_level;
use crate::logic::strips::Instrument;
use crate::logic::{strips, tracks, windows};
use crate::macos::ax::Element;
use crate::shared::reply::{fail, ok, Object, Outcome};
use serde_json::{json, Value};

/// Strips and track list can disagree after an undone sort: namesakes are then not matched to a track.
fn follow_track_order(strips: &[String], tracks: &[&str]) -> bool {
    if tracks.is_empty() {
        return true;
    }
    let known: Vec<&str> = strips
        .iter()
        .map(String::as_str)
        .filter(|s| tracks.contains(s))
        .collect();
    known.windows(tracks.len()).any(|w| w == tracks)
}

pub fn overview(app: &Element, main: &Element) -> Outcome {
    let strips = strips::mixer_strips(app);
    if strips.is_empty() {
        return Err(fail(
            "mixer_not_visible",
            "the Mixer is not visible: call panel {name: 'Mixer', on: true} first",
        ));
    }
    let names: Vec<String> = strips.iter().map(Element::description).collect();
    let headers = tracks::track_headers(main);
    let track_names: Vec<&str> = headers.iter().map(|h| h.name.as_str()).collect();
    let orders_agree = follow_track_order(&names, &track_names);
    let mut unread = 0;
    let mut rows: Vec<Value> = Vec::new();
    for (index, strip) in strips.iter().enumerate() {
        let name = &names[index];
        let kids: Vec<(Element, [String; 3])> = strip
            .children()
            .into_iter()
            .map(|e| {
                let facts = e.texts(["AXRole", "AXDescription", "AXHelp"]);
                (e, facts)
            })
            .collect();
        let child = |description: &str| {
            kids.iter()
                .find(|(_, f)| f[1] == description)
                .map(|(e, _)| e)
        };
        let mut row = Object::new();
        row.insert("track".into(), index.into());
        row.insert("strip".into(), name.as_str().into());
        if let Some(db) = child("volume fader").and_then(fader_level) {
            row.insert("db".into(), db);
        }
        if let Some(pan) = child("pan").and_then(|p| p.number("AXValue")) {
            row.insert("pan".into(), (pan as i64).into());
        }
        // Mute and solo: the track header of the same name and rank (always current), else the button when visible.
        let same_strips: Vec<usize> = (0..names.len()).filter(|i| names[*i] == *name).collect();
        let same_headers: Vec<_> = headers.iter().filter(|h| h.name == *name).collect();
        let header = (same_headers.len() == same_strips.len()
            && (same_strips.len() == 1 || orders_agree))
            .then(|| {
                same_strips
                    .iter()
                    .position(|i| *i == index)
                    .map(|rank| same_headers[rank])
            })
            .flatten();
        let boxes = header
            .map(|h| h.element.children_with_role("AXCheckBox"))
            .unwrap_or_default();
        for (key, label, button) in [
            ("mute", "Mute", "mute"),
            ("solo", "Solo", "solo"),
            ("armed", "Record Enable", "record"),
        ] {
            let from_header = boxes
                .iter()
                .find(|b| b.description() == label)
                .and_then(|b| b.flag("AXValue"));
            if let Some(on) = from_header {
                row.insert(key.into(), on.into());
            } else if let Some(b) = child(button).filter(|b| windows::is_visible(b)) {
                match b.value().to_lowercase().as_str() {
                    "on" | "1" => row.insert(key.into(), true.into()),
                    "off" | "0" => row.insert(key.into(), false.into()),
                    _ => None,
                };
            } else if key != "armed" {
                unread += 1;
            }
        }
        if let Some(h) = header {
            row.insert("track_list_index".into(), h.index.into());
        }
        let slots = strips::insert_slots(strip);
        let inserts: Vec<Value> = slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.name.as_ref().map(|n| json!({"slot": i, "name": n})))
            .collect();
        row.insert("inserts".into(), inserts.into());
        if let Some((_, f)) = kids.iter().find(|(_, f)| {
            f[0] == "AXButton" && (f[2].starts_with("Output slot") || f[1] == "output")
        }) {
            row.insert("output".into(), f[1].as_str().into());
        }
        let instrument = strips::instrument(strip, &slots);
        match &instrument {
            Instrument::Loaded(n) => drop(row.insert("instrument".into(), n.as_str().into())),
            Instrument::Empty => drop(row.insert("instrument".into(), Value::Null)),
            Instrument::Unknown => drop(row.insert(
                "instrument".into(),
                "not read (out of view: make the Mixer taller)".into(),
            )),
            Instrument::Absent => {}
        }
        let kind = if child("bounce").is_some() {
            "output"
        } else if child("dim").is_some() {
            "master"
        } else if instrument != Instrument::Absent
            || kids
                .iter()
                .any(|(_, f)| f[0] == "AXGroup" && f[1] == "input")
        {
            "instrument"
        } else if child("record").is_some() {
            "audio"
        } else {
            "aux"
        };
        row.insert("kind".into(), kind.into());
        rows.push(row.into());
    }
    let mut out = Object::new();
    out.insert("tool".into(), "logic".into());
    out.insert("command".into(), "mixer".into());
    out.insert("count".into(), rows.len().into());
    out.insert("strips".into(), rows.into());
    if !orders_agree {
        out.insert("order_warning".into(), "the mixer strips are not in the order of the track list (seen after an undone track sort): strips that share a name are not matched to a track".into());
    }
    if unread > 0 {
        out.insert("note".into(), format!("{unread} mute / solo states are not given: those strips have no track header and their buttons are off screen (make the mixer taller)").into());
    }
    Ok(ok(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_order() {
        let s = ["A", "B", "Out"].map(String::from);
        assert!(follow_track_order(&s, &["A", "B"]));
        assert!(!follow_track_order(&s, &["B", "A"]));
        assert!(!follow_track_order(&s, &["A", "B", "C"]));
        assert!(follow_track_order(&s, &[]));
    }
}
