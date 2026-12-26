use crate::logic::targets;
use crate::macos::ax::{Element, Point, Rect};
use crate::macos::system::pause;

/// True when something scrolled. AXScrollDownByPage answers -25205 yet scrolls.
pub fn scroll_header_into_view(header: &Element) -> bool {
    let above = std::iter::successors(header.parent(), Element::parent)
        .take(5)
        .find(|e| e.role() == "AXScrollArea");
    // Logic 13.0.1 can cut the chain of parents.
    let Some(scroll) = above.or_else(|| targets::tracks_scroll_area("Tracks header")) else {
        return false;
    };
    let visible = scroll.frame();
    let bottom = visible.y + visible.height;
    let is_shown = |f: Rect| {
        if f.height <= visible.height {
            return f.y >= visible.y && f.y + f.height <= bottom;
        }
        // The Tracks area is lower than one track (small window, Mixer open): the middle, where the click goes, is enough.
        let middle = f.y + f.height / 2.0;
        middle > visible.y + 3.0 && middle < bottom - 3.0
    };
    let mut moved = false;
    // The scroll bar goes straight there; a page can jump over a track when the Tracks area is low.
    if !is_shown(header.frame()) {
        moved = scroll_by_bar(header, visible.height);
    }
    for _ in 0..40 {
        let f = header.frame();
        if is_shown(f) {
            return moved;
        }
        scroll.perform(if f.y > bottom - f.height {
            "AXScrollDownByPage"
        } else {
            "AXScrollUpByPage"
        });
        moved = true;
        pause(120);
        if header.frame() == f {
            break; // the edge of the list
        }
    }
    moved
}

fn scroll_by_bar(header: &Element, visible: f64) -> bool {
    let Some(area) = targets::tracks_scroll_area("Tracks contents") else {
        return false;
    };
    let bar = area
        .children_with_role("AXScrollBar")
        .into_iter()
        .find(|b| {
            let (width, height) = b.size();
            height > width
        });
    let contents = area
        .children()
        .into_iter()
        .find(|e| e.is("AXGroup", "Tracks contents"));
    let (Some(bar), Some(contents)) = (bar, contents) else {
        return false;
    };
    let (all, f) = (contents.frame(), header.frame());
    let hidden = all.height - visible;
    if hidden <= 0.0 {
        return false;
    }
    let above = f.y - all.y - (visible - f.height) / 2.0;
    bar.set_number((above / hidden).clamp(0.0, 1.0));
    pause(250);
    header.frame() != f
}

/// A point of the header that touches none of its controls.
pub fn empty_point(header: &Element) -> Option<Point> {
    let blocked: Vec<Rect> = header.children().iter().map(Element::frame).collect();
    empty_spot(header.frame(), &blocked)
}

/// The MIDDLE of the widest free band: on Logic 13 a click at the far left of a subtrack selects its whole stack.
fn empty_spot(f: Rect, controls: &[Rect]) -> Option<Point> {
    if f.width <= 10.0 || f.height <= 6.0 {
        return None;
    }
    const MARGIN: f64 = 3.0;
    let is_free = |x: f64, y: f64| {
        !controls.iter().any(|c| {
            x >= c.x - MARGIN
                && x < c.x + c.width + MARGIN
                && y >= c.y - MARGIN
                && y < c.y + c.height + MARGIN
        })
    };
    let last = f.x + f.width - 2.0;
    [0.5, 0.3, 0.7].iter().find_map(|fraction| {
        let y = f.y + f.height * fraction;
        let (mut best, mut run): ((f64, f64), Option<f64>) = ((0.0, 0.0), None);
        let mut x = f.x + 2.0;
        while x <= last {
            let free = is_free(x, y);
            if free && run.is_none() {
                run = Some(x);
            }
            if !free || x + 2.0 > last {
                if let Some(start) = run.take() {
                    let length = if free { x } else { x - 2.0 } - start;
                    if length > best.1 {
                        best = (start, length);
                    }
                }
            }
            x += 2.0;
        }
        (best.1 >= 8.0).then(|| Point {
            x: best.0 + best.1 / 2.0,
            y,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_click_lands_in_the_widest_free_band() {
        let header = rect(0.0, 0.0, 200.0, 40.0);
        let spot = empty_spot(header, &[rect(50.0, 0.0, 20.0, 40.0)]).unwrap();
        assert!(spot.x > 73.0 && spot.x < 198.0 && spot.y == 20.0);
        assert_eq!(empty_spot(header, &[header]), None);
        assert_eq!(empty_spot(rect(0.0, 0.0, 8.0, 40.0), &[]), None);
    }
}
