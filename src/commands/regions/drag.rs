use crate::logic::mouse::{gesture_or_refusal, MouseGesture, USER_BUSY_NOW};
use crate::logic::targets::choose;
use crate::logic::timeline::{region_span, timeline_scale};
use crate::logic::{regions, track_view, tracks};
use crate::macos::ax::{Element, Point, Rect};
use crate::macos::presence;
use crate::macos::screen::right;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, number, object, ok, unverified, Object, Outcome};
use serde_json::json;

pub fn region_gesture_command(
    app: &Element,
    main: &Element,
    command: &str,
    params: &Object,
) -> Outcome {
    let moving = command == "region_move";
    let name = params::text(params, &["region", "name"]);
    if name.is_empty() {
        let rest = if moving {
            " or to_bar"
        } else {
            " and edge: end | start"
        };
        return Err(fail("invalid_params", format!("{command} requires region (exact name), optional index, bars (±n, decimals allowed){rest}, confirmed: true")));
    }
    if !params::confirmed(params) {
        return Err(fail("confirmation_required", format!("{command} changes the arrangement with a real mouse drag: call again with confirmed: true")));
    }
    // Calm first, measure next.
    if presence::user_is_busy() {
        return Err(fail("user_busy", USER_BUSY_NOW));
    }
    let region = named_region(main, params, &name)?;
    let scale = timeline_scale(main).ok_or_else(|| fail("no_timeline_scale", "no visible region with whole-bar boundaries to measure the timeline (pixels per bar): cannot convert bars to a distance"))?;
    scroll_into_view(main, &region);
    let frame = region.frame();
    let drag = Drag::plan(command, params, frame, scale)?;
    let span_before = region_span(&region);
    let base_name = regions::region_base_name(&region);
    let same_row = || -> Vec<(Element, Rect)> {
        regions::all_regions(main)
            .into_iter()
            .filter(|r| regions::region_base_name(r) == base_name)
            .map(|r| {
                let frame = r.frame();
                (r, frame)
            })
            .filter(|(_, now)| (now.y - frame.y).abs() < 4.0)
            .collect()
    };
    let count_before = same_row().len();
    let gesture = MouseGesture::Drag(drag.to());
    gesture_or_refusal(app, &region, frame, drag.start, gesture, false)?;

    let expected_x = drag.expected().0;
    let mut now = None;
    let (mut good, mut count_after) = (false, count_before);
    for _ in 0..6 {
        pause(300);
        let again = same_row();
        count_after = again.len();
        let frames: Vec<Rect> = again.iter().map(|(_, g)| *g).collect();
        now = again.into_iter().min_by(|a, b| {
            (a.1.x - expected_x)
                .abs()
                .total_cmp(&(b.1.x - expected_x).abs())
        });
        good = drag.has_landed(&frames);
        if good {
            break;
        }
    }
    let mut o = object(json!({
        "tool": "logic", "command": command, "region": name, "bars": number(drag.bars), "pixels_per_bar": number(drag.per_bar), "before": span_before,
    }));
    if let Some(edge) = drag.edge {
        o.insert("edge".into(), edge.name().into());
    }
    let Some((now, _)) = now else {
        o.insert(
            "hint".into(),
            "the region was not found again after the drag: look at the screen".into(),
        );
        return Ok(unverified(o));
    };
    o.insert("after".into(), region_span(&now).into());
    if count_after != count_before {
        o.insert("hint".into(), format!("there are now {count_after} regions of that name on the track instead of {count_before}: a copy may have been made. Look at the screen; use undo.").into());
        return Ok(unverified(o));
    }
    if !good {
        o.insert("hint".into(), "the region did not land where expected (drag ignored, snap, No Overlap drag mode, or a neighbouring region): compare before / after".into());
        return Ok(unverified(o));
    }
    Ok(ok(o))
}

fn named_region(main: &Element, params: &Object, name: &str) -> Outcome<Element> {
    let matches: Vec<Element> = regions::all_regions(main)
        .into_iter()
        .filter(|r| regions::region_base_name(r) == name || r.description() == name)
        .collect();
    choose(
        params,
        matches,
        || {
            let mut names: Vec<String> = regions::all_regions(main)
                .iter()
                .map(regions::region_base_name)
                .collect();
            names.sort();
            names.dedup();
            names.truncate(30);
            fail(
                "region_not_found",
                format!(
                    "no region named '{name}' in the visible arrangement. Regions: {}",
                    names.join(" | ")
                ),
            )
        },
        |n| {
            fail(
                "region_ambiguous",
                format!("{n} regions are named '{name}': add index (0 = highest on screen)"),
            )
        },
    )
}

/// The mouse only reaches what is shown.
fn scroll_into_view(main: &Element, region: &Element) {
    let middle = region.position().1 + region.size().1 / 2.0;
    let on_its_row = |h: &tracks::Header| {
        let row = h.element.frame();
        (row.y..row.y + row.height).contains(&middle)
    };
    if let Some(header) = tracks::track_headers(main).into_iter().find(on_its_row) {
        track_view::scroll_header_into_view(&header.element);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Edge {
    Start,
    End,
}

impl Edge {
    fn name(self) -> &'static str {
        match self {
            Edge::Start => "start",
            Edge::End => "end",
        }
    }
}

/// A region taken by the mouse: by its body to move it, by a lower corner to resize it.
struct Drag {
    frame: Rect,
    per_bar: f64,
    bars: f64,
    /// None when the whole region moves.
    edge: Option<Edge>,
    start: Point,
}

impl Drag {
    /// The scale: where bar 1 is on screen, and how many pixels a bar takes.
    fn plan(command: &str, params: &Object, frame: Rect, scale: (f64, f64)) -> Outcome<Drag> {
        let moving = command == "region_move";
        let invalid = |hint: String| Err(fail("invalid_params", hint));
        if frame.width < 12.0 || frame.height < 12.0 {
            return Err(fail(
                "region_too_small",
                "the region is too small on screen to grab safely: zoom in",
            ));
        }
        let (origin, per_bar) = scale;
        let to_bar = params::double(params, &["to_bar"]).filter(|_| moving);
        let bars = match (to_bar, params::double(params, &["bars"])) {
            (Some(to_bar), _) => to_bar - (1.0 + (frame.x - origin) / per_bar),
            (None, Some(bars)) => bars,
            _ => {
                let or = if moving { " or to_bar" } else { "" };
                return invalid(format!("{command} requires bars (±n){or}"));
            }
        };
        if !(0.01..=400.0).contains(&bars.abs()) {
            return invalid("bars must be between 0.01 and 400 in absolute value".into());
        }
        let edge = match params::text(params, &["edge"]).to_lowercase().as_str() {
            _ if moving => None,
            "" | "end" => Some(Edge::End),
            "start" => Some(Edge::Start),
            _ => return invalid("edge must be end | start".into()),
        };
        let corner_y = frame.y + frame.height - 6.0;
        let start = match edge {
            // The body, away from the corners (resize at the bottom, loop at the top right).
            None => Point {
                x: frame.x + (frame.width * 0.4).clamp(10.0, 60.0),
                y: frame.y + frame.height * 0.38,
            },
            Some(Edge::End) => Point {
                x: right(&frame) - 3.0,
                y: corner_y,
            },
            Some(Edge::Start) => Point {
                x: frame.x + 3.0,
                y: corner_y,
            },
        };
        let drag = Drag {
            frame,
            per_bar,
            bars,
            edge,
            start,
        };
        if drag.pixels().abs() < 6.0 {
            return Err(fail("move_too_small", "at this zoom the move is under 6 pixels and could not be read back: zoom in horizontally, or give a larger value"));
        }
        Ok(drag)
    }

    fn pixels(&self) -> f64 {
        self.bars * self.per_bar
    }

    fn to(&self) -> Point {
        Point {
            x: self.start.x + self.pixels(),
            y: self.start.y,
        }
    }

    fn expected(&self) -> (f64, f64) {
        let (x, width, dx) = (self.frame.x, self.frame.width, self.pixels());
        match self.edge {
            None => (x + dx, width),
            Some(Edge::End) => (x, width + dx),
            Some(Edge::Start) => (x + dx, width - dx),
        }
    }

    /// `now`: the regions of this name on the row. One left at the old place means that the drag was ignored, or that a
    /// copy was made. Logic snaps to its grid: half a beat of tolerance, never more than half the move.
    fn has_landed(&self, now: &[Rect]) -> bool {
        let (x, width) = self.expected();
        let tolerance = (self.per_bar / 8.0).max(4.0).min(self.pixels().abs() / 2.0);
        let nearest = now
            .iter()
            .min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs()));
        let is_there = nearest
            .is_some_and(|g| (g.x - x).abs() <= tolerance && (g.width - width).abs() <= tolerance);
        let is_left_behind = |g: &Rect| {
            (g.x - self.frame.x).abs() <= 1.5 && (g.width - self.frame.width).abs() <= 1.5
        };
        is_there && !now.iter().any(is_left_behind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Rect = Rect {
        x: 100.0,
        y: 50.0,
        width: 80.0,
        height: 40.0,
    };

    fn plan(command: &str, params: serde_json::Value) -> Outcome<Drag> {
        Drag::plan(command, &object(params), FRAME, (20.0, 40.0))
    }

    fn at(x: f64, width: f64) -> Rect {
        Rect { x, width, ..FRAME }
    }

    #[test]
    fn a_region_moves_by_its_body() {
        // The region starts at bar 3: (100 - 20) / 40 bars after bar 1.
        let drag = plan("region_move", json!({"to_bar": 5})).unwrap();
        assert_eq!((drag.bars, drag.edge), (2.0, None));
        assert_eq!(drag.expected(), (180.0, 80.0));
        assert!(drag.has_landed(&[at(182.0, 80.0)]));
        assert!(!drag.has_landed(&[at(100.0, 80.0)]));
        assert!(!drag.has_landed(&[at(100.0, 80.0), at(180.0, 80.0)]));
        assert!(!drag.has_landed(&[]));
    }

    #[test]
    fn a_region_is_resized_by_a_corner() {
        let end = plan("region_resize", json!({"bars": 1})).unwrap();
        assert_eq!(end.expected(), (100.0, 120.0));
        let start = plan("region_resize", json!({"bars": 1, "edge": "start"})).unwrap();
        assert_eq!(start.expected(), (140.0, 40.0));
        assert!(start.start.y > FRAME.y + FRAME.height / 2.0);
    }

    #[test]
    fn a_drag_that_cannot_be_checked_is_refused() {
        let code = |params| plan("region_resize", params).err().unwrap().body["error"].clone();
        assert_eq!(code(json!({"bars": 0.1})), "move_too_small");
        assert_eq!(code(json!({"bars": 500})), "invalid_params");
        assert_eq!(code(json!({"to_bar": 5})), "invalid_params");
        assert_eq!(code(json!({"bars": 1, "edge": "middle"})), "invalid_params");
    }
}
