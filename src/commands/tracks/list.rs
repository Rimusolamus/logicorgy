use crate::logic::track_report::tracks_report;
use crate::macos::ax::Element;
use crate::shared::reply::{base, ok, with, Reply};
use serde_json::Value;

pub fn tracks_command(main: &Element) -> Reply {
    ok(with(tracks_report(main), Value::Object(base("tracks"))))
}
