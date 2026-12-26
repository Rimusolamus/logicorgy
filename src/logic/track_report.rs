use crate::logic::regions::{self, RegionInfo};
use crate::logic::tracks::{header_switch, track_headers, track_index, track_name};
use crate::macos::ax::Element;
use crate::macos::search::is_selected;
use crate::shared::reply::{object, Object};
use serde_json::{json, Value};

pub fn track_row(header: &Element, regions: &[RegionInfo]) -> Object {
    let label = header.description();
    let index = track_index(&label);
    let shown = index.map_or(-1, |i| i as i64);
    let mut row = object(json!({
        "index": shown, "number": shown + 1, "name": track_name(&label),
        "selected": is_selected(header),
    }));
    for (key, name) in [
        ("mute", "Mute"),
        ("solo", "Solo"),
        ("record_enabled", "Record Enable"),
    ] {
        if let Some(on) = header_switch(header, name) {
            row.insert(key.into(), on.into());
        }
    }
    let own: Vec<Value> = regions
        .iter()
        .filter(|r| Some(r.track_index) == index)
        .map(|r| {
            json!({"name": r.name, "kind": r.kind, "start_bar": r.start_bar, "end_bar": r.end_bar})
        })
        .collect();
    row.insert("regions".into(), own.into());
    row
}

pub fn tracks_report(main: &Element) -> Object {
    let regions = regions::regions(main).0;
    let rows: Vec<Object> = track_headers(main)
        .iter()
        .map(|h| track_row(&h.element, &regions))
        .collect();
    object(json!({
        "count": rows.len(), "tracks": rows,
        "note": "index is 0-based and matches track_index of regions; only the tracks shown in the track list are listed (scroll or resize Logic to see more)",
    }))
}
