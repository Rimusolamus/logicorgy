//! Logic 13's Region inspector: no table (AXOutline) any more, but a flat group.
//!  - "Region:", then the region's name (two AXStaticText);
//!  - section headers: AXButton whose value is "Expanded" / "Collapsed" (Region, General, More, Quantize, More, Details);
//!  - checkboxes (Mute, Loop, Clip Length, Lock Time Position);
//!  - parameters as AXButton described "Label, value" ("Transpose, 0 semitones"). Some open an ordinary menu (Quantize, Q-Algorithm,
//!    Pitch Source, Dynamics, Gate Time, Score); the NUMBER fields (Transpose, Velocity Offset, Delay, Q-Swing…) answer neither to
//!    a press, nor a click, nor a drag, nor the arrows;
//!  - since 13.0.1, the parts lie straight in a scroll area shared with the Track inspector: the headers "Region, <name>" and
//!    "Track, <name>" bound them, menus are AXPopUpButton and number fields AXIncrementor;
//!  - under "Details", position and length as AXStaticText that accept AXIncrement / AXDecrement.

use crate::logic::region_inspector;
use crate::macos::ax::Element;
use crate::macos::search::collect_limited;
use crate::macos::system::pause;

#[derive(Debug, Clone)]
pub struct Inspector13Row {
    pub label: String,
    /// checkbox, stepper, button or readonly.
    pub kind: String,
    pub control: Element,
    pub value: String,
}

fn is_header(e: &Element) -> bool {
    let [role, value] = e.texts(["AXRole", "AXValue"]);
    role == "AXButton" && ["Expanded", "Collapsed"].contains(&value.as_str())
}

/// The elements of the Region block, and the region's name when a header gives it (13.0.1).
fn region_parts13(main: &Element) -> Option<(Option<String>, Vec<Element>)> {
    let inspector = region_inspector::inspector_group(main)?;
    let titled = |e: &Element, block: &str| {
        is_header(e) && e.description().starts_with(&format!("{block}, "))
    };
    for block in collect_limited(&inspector, 6, |e| {
        ["AXGroup", "AXScrollArea"].contains(&e.role().as_str())
    }) {
        let kids = block.children();
        if let Some(start) = kids.iter().position(|k| titled(k, "Region")) {
            let end = kids.iter().position(|k| titled(k, "Track"));
            let parts = kids[start..end.filter(|e| *e > start).unwrap_or(kids.len())].to_vec();
            let title = split_label13(&parts[0].description()).map(|(_, name)| name);
            return Some((title, parts));
        }
        let old = |c: &Element| c.texts(["AXRole", "AXValue"]) == ["AXStaticText", "Region:"];
        if kids.iter().any(old) {
            return Some((None, kids));
        }
    }
    None
}

/// "Transpose, 0 semitones" gives ("Transpose", "0 semitones").
fn split_label13(description: &str) -> Option<(String, String)> {
    let (label, value) = description.split_once(", ")?;
    Some((label.into(), value.trim().into()))
}

#[derive(Default)]
struct Reading {
    title: String,
    rows: Vec<Inspector13Row>,
    collapsed: Vec<Element>,
    after_region_label: bool,
}

impl Reading {
    fn add(&mut self, label: String, kind: &str, control: &Element, value: String) {
        self.rows.push(Inspector13Row {
            label,
            kind: kind.into(),
            control: control.clone(),
            value,
        });
    }

    fn visit(&mut self, e: &Element, depth: usize) {
        let [role, description, value] = e.texts(["AXRole", "AXDescription", "AXValue"]);
        match role.as_str() {
            "AXStaticText" => {
                if value == "Region:" {
                    self.after_region_label = true;
                } else if self.after_region_label && self.title.is_empty() && description.is_empty()
                {
                    self.title = value;
                    self.after_region_label = false;
                } else if !description.is_empty() {
                    // Bar, Beat… go step by step; Position and Length are summaries.
                    let steps = e.actions().iter().any(|a| a == "AXIncrement");
                    self.add(
                        description,
                        if steps { "stepper" } else { "readonly" },
                        e,
                        value,
                    );
                }
            }
            "AXCheckBox" => self.add(description, "checkbox", e, value),
            "AXIncrementor" => self.add(description, "stepper", e, value),
            "AXPopUpButton" => {
                if let Some((label, shown)) = split_label13(&description) {
                    self.add(label, "button", e, shown);
                }
            }
            "AXButton" => match value.as_str() {
                "Expanded" => {}
                "Collapsed" => self.collapsed.push(e.clone()),
                _ => match split_label13(&description) {
                    Some((label, shown)) => self.add(label, "button", e, shown),
                    None if !description.is_empty() => self.add(description, "readonly", e, value), // Color
                    None => {}
                },
            },
            "AXGroup" if depth < 3 => {
                e.children().iter().for_each(|c| self.visit(c, depth + 1));
            }
            _ => {}
        }
    }
}

pub fn shown_number(text: &str) -> Option<f64> {
    text.split_whitespace()
        .next()?
        .replace(',', ".")
        .parse()
        .ok()
}

/// The title (name of the region shown), the rows, and the collapsed section headers.
pub fn region_inspector13(main: &Element) -> Option<(String, Vec<Inspector13Row>, Vec<Element>)> {
    let (title, parts) = region_parts13(main)?;
    let mut reading = Reading {
        title: title.unwrap_or_default(),
        ..Reading::default()
    };
    parts.iter().for_each(|c| reading.visit(c, 1));
    Some((reading.title, reading.rows, reading.collapsed))
}

pub fn read_row(main: &Element, label: &str) -> Option<Inspector13Row> {
    region_inspector13(main)?
        .1
        .into_iter()
        .find(|r| r.label == label)
}

fn region_headers13(main: &Element) -> Vec<(Element, String, String)> {
    let Some((_, parts)) = region_parts13(main) else {
        return Vec::new();
    };
    parts
        .iter()
        .flat_map(|part| {
            // Since 13.0.1 a header holds a smaller button of its own, with the same state.
            let depth = if is_header(part) { 0 } else { 2 };
            collect_limited(part, depth, is_header)
        })
        .filter_map(|e| {
            let [name, state] = e.texts(["AXDescription", "AXValue"]);
            ["Expanded", "Collapsed"]
                .contains(&state.as_str())
                .then_some((e, name, state))
        })
        .collect()
}

/// Opens every collapsed section, one per turn: an opened one reveals others. Each is remembered by its name and its rank among the
/// headers of that name ("More" exists twice).
pub fn expand_region_sections13(main: &Element) -> Vec<(String, usize)> {
    let mut opened = Vec::new();
    for _ in 0..12 {
        let headers = region_headers13(main);
        let Some(at) = headers.iter().position(|h| h.2 == "Collapsed") else {
            break;
        };
        let (header, name, _) = &headers[at];
        let rank = headers[..at].iter().filter(|h| h.1 == *name).count();
        opened.push((name.clone(), rank));
        header.press();
        pause(250);
    }
    opened
}

pub fn collapse_region_sections13(main: &Element, opened: &[(String, usize)]) {
    for (name, rank) in opened.iter().rev() {
        let headers = region_headers13(main);
        let Some((header, _, state)) = headers.iter().filter(|h| h.1 == *name).nth(*rank) else {
            continue;
        };
        if state == "Expanded" {
            header.press();
            pause(200);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_split_from_their_value() {
        assert_eq!(
            split_label13("Transpose, 0 semitones"),
            Some(("Transpose".into(), "0 semitones".into()))
        );
        assert_eq!(
            split_label13("Quantize, On, strict"),
            Some(("Quantize".into(), "On, strict".into()))
        );
        assert_eq!(split_label13("Color"), None);
    }

    #[test]
    fn a_shown_number_is_read_with_its_unit() {
        assert_eq!(shown_number("50 %"), Some(50.0));
        assert_eq!(shown_number("-3,5 dB"), Some(-3.5));
        assert_eq!(shown_number("Off"), None);
    }
}
