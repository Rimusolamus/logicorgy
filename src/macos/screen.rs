use crate::macos::ax::{Element, Point, Rect};

#[repr(C)]
#[derive(Clone, Copy)]
struct DisplayBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetActiveDisplayList(max: u32, out: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> DisplayBounds;
}

/// Same coordinates as Accessibility; `None` when macOS does not tell.
fn displays() -> Option<Vec<Rect>> {
    let (mut ids, mut count) = ([0u32; 16], 0u32);
    let status = unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) };
    if status != 0 || count == 0 {
        return None;
    }
    let bounds = |id: &u32| {
        let d = unsafe { CGDisplayBounds(*id) };
        Rect {
            x: d.x,
            y: d.y,
            width: d.width,
            height: d.height,
        }
    };
    Some(ids[..count as usize].iter().map(bounds).collect())
}

pub fn is_on_a_display(x: f64, y: f64) -> bool {
    displays().is_none_or(|all| all.iter().any(|d| contains(d, Point { x, y })))
}

/// On a display, at least 2 points from its edges.
pub fn point_on_screen(at: Point) -> bool {
    displays().is_some_and(|all| all.iter().any(|d| contains(&inset(*d, 2.0, 2.0), at)))
}

pub fn inset(r: Rect, dx: f64, dy: f64) -> Rect {
    Rect {
        x: r.x + dx,
        y: r.y + dy,
        width: r.width - 2.0 * dx,
        height: r.height - 2.0 * dy,
    }
}

pub fn contains(r: &Rect, at: Point) -> bool {
    at.x >= r.x && at.x < r.x + r.width && at.y >= r.y && at.y < r.y + r.height
}

pub fn right(r: &Rect) -> f64 {
    r.x + r.width
}

pub fn element_at(at: Point) -> Option<Element> {
    let screen = Element::system_wide();
    screen.set_timeout(1.0);
    screen.element_at(at.x, at.y)
}

pub fn ancestors(e: &Element) -> impl Iterator<Item = Element> {
    std::iter::successors(Some(e.clone()), Element::parent).take(14)
}

pub fn is_same_or_descendant(hit: &Element, target: &Element) -> bool {
    ancestors(hit).any(|e| e == *target)
}

pub fn ordered(v: f64) -> i64 {
    (v * 1000.0) as i64
}
