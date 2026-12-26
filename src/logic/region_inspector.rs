use crate::macos::ax::Element;
use crate::macos::search;
use crate::macos::system::pause;

pub struct InspectorRow {
    pub label: String,
    pub kind: String,
    pub control: Element,
    pub value: String,
}

pub fn inspector_group(main: &Element) -> Option<Element> {
    search::collect_limited(main, 6, |e| e.is("AXGroup", "Inspector"))
        .into_iter()
        .next()
}

/// The "Region:" block: its title, its rows (label on the left, control on the right), the "More" triangle.
pub fn region_inspector(main: &Element) -> Option<(String, Vec<InspectorRow>, Option<Element>)> {
    let block = search::collect_limited(&inspector_group(main)?, 4, |e| {
        e.role() == "AXGroup"
            && e.children().iter().any(|c| {
                let [role, value] = c.texts(["AXRole", "AXValue"]);
                role == "AXStaticText" && value.starts_with("Region")
            })
    })
    .into_iter()
    .next()?;
    let title = block
        .child_with_role("AXTextField")
        .map(|e| e.value())
        .unwrap_or_default();
    let outline = search::collect_limited(&block, 4, |e| e.role() == "AXOutline")
        .into_iter()
        .next();
    let Some(outline) = outline else {
        return Some((title, Vec::new(), None));
    };
    fn leaves(e: &Element, depth: usize, out: &mut Vec<Element>) {
        let kids = e.children();
        if kids.is_empty() || depth == 0 {
            out.push(e.clone());
        } else {
            kids.iter().for_each(|k| leaves(k, depth - 1, out));
        }
    }
    let (mut rows, mut more) = (Vec::new(), None);
    for row in outline.children_with_role("AXRow") {
        let mut found = Vec::new();
        leaves(&row, 3, &mut found);
        if let Some(triangle) = found.iter().find(|e| e.role() == "AXDisclosureTriangle") {
            more = Some(triangle.clone());
            continue;
        }
        let [first, .., last] = found.as_slice() else {
            continue;
        };
        let label = first
            .value()
            .trim_matches(|c: char| c == ':' || c.is_whitespace())
            .to_string();
        let [role, value] = last.texts(["AXRole", "AXValue"]);
        let kind = match role.as_str() {
            "AXCheckBox" => "checkbox",
            "AXSlider" => "slider",
            "AXPopUpButton" => "popup",
            "AXTextField" => "field",
            _ => continue,
        };
        if label.is_empty() || label == "-" {
            continue;
        }
        rows.push(InspectorRow {
            label,
            kind: kind.into(),
            control: last.clone(),
            value,
        });
    }
    Some((title, rows, more))
}

/// A direct write first (Transpose, Velocity Offset), then step by step when the slider refuses it (Q-Swing).
pub fn step_control(control: &Element, v: f64) {
    control.set_number(v);
    pause(250);
    let mut current = control.number("AXValue");
    for _ in 0..200 {
        // An unreadable value ends it: no step in the dark.
        let Some(c) = current.filter(|c| c.is_finite() && *c != v) else {
            break;
        };
        control.perform(if v > c { "AXIncrement" } else { "AXDecrement" });
        pause(25);
        let next = control.number("AXValue");
        let crossed = next.is_some_and(|n| n != v && (v > c) != (v > n));
        if next == current || crossed {
            break;
        }
        current = next;
    }
}
