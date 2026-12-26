use crate::macos::ax::Element;
use crate::macos::search::static_texts;
use crate::macos::system::pause;
use crate::shared::reply::{number, opt_number, Object};
use serde_json::json;
use std::cell::RefCell;

pub fn known_names() -> Vec<String> {
    NAMES.with_borrow(|cache| {
        cache.as_ref().map_or_else(Vec::new, |c| {
            c.names.iter().take(80).map(|n| n.1.clone()).collect()
        })
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Slider,
    Popup,
    Checkbox,
    Radio,
    Section,
    Unknown,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Slider => "slider",
            Kind::Popup => "popup",
            Kind::Checkbox => "checkbox",
            Kind::Radio => "radio",
            Kind::Section => "section",
            Kind::Unknown => "unknown",
        }
    }
}

pub struct Row {
    index: usize,
    pub name: String,
    pub kind: Kind,
    pub control: Option<Element>,
    pub display: Option<Element>,
    pub radios: Vec<Element>,
    /// What the row held, told when it is not recognised.
    roles: Vec<String>,
}

impl Row {
    pub fn json(&self) -> Object {
        let mut o = Object::new();
        o.insert("name".into(), self.name.as_str().into());
        o.insert("kind".into(), self.kind.name().into());
        match (self.kind, &self.control) {
            (Kind::Slider, Some(c)) => {
                let [value, min, max] = c.numbers(["AXValue", "AXMinValue", "AXMaxValue"]);
                o.insert("value".into(), opt_number(value));
                o.insert("min".into(), opt_number(min));
                o.insert("max".into(), opt_number(max));
                if let Some(d) = &self.display {
                    o.insert("display".into(), d.value().into());
                }
            }
            (Kind::Popup, Some(c)) => drop(o.insert("value".into(), c.value().into())),
            (Kind::Checkbox, Some(c)) => drop(o.insert("on".into(), (c.value() == "1").into())),
            (Kind::Radio, _) => {
                o.insert(
                    "options".into(),
                    self.radios
                        .iter()
                        .map(Element::title)
                        .collect::<Vec<_>>()
                        .into(),
                );
                o.insert("value".into(), self.chosen().into());
            }
            (Kind::Unknown, _) => drop(o.insert("roles_seen".into(), self.roles.clone().into())),
            _ => {}
        }
        o
    }

    pub fn chosen(&self) -> Option<String> {
        self.radios
            .iter()
            .find(|r| r.value() == "1")
            .map(Element::title)
    }
}

pub fn table(window: &Element) -> Vec<Element> {
    window
        .child_with_role("AXScrollArea")
        .and_then(|s| s.child_with_role("AXTable"))
        .map(|t| t.children())
        .unwrap_or_default()
}

/// The label's text, and whether it ends with a colon (a section title does not).
fn clean_label(raw: &str) -> (String, bool) {
    let raw = raw.trim();
    match raw.strip_suffix(':') {
        Some(name) => (name.trim().into(), true),
        None => (raw.into(), false),
    }
}

fn cell_items(row: &Element) -> Vec<Element> {
    row.children()
        .iter()
        .map(Element::role_and_children)
        .find(|(role, _)| role == "AXCell")
        .map(|(_, items)| items)
        .unwrap_or_default()
}

fn row_items(row: &Element) -> Vec<(Element, [String; 2])> {
    cell_items(row)
        .into_iter()
        .map(|e| {
            let facts = e.texts(["AXRole", "AXValue"]);
            (e, facts)
        })
        .collect()
}

fn row_name(row: &Element) -> Option<String> {
    cell_items(row)
        .iter()
        .map(|e| e.texts(["AXRole", "AXValue"]))
        .find(|f| f[0] == "AXStaticText")
        .map(|f| clean_label(&f[1]).0)
}

pub fn read_row(index: usize, row: &Element) -> Option<Row> {
    let items = row_items(row);
    let label = items.iter().position(|(_, f)| f[0] == "AXStaticText")?;
    let (name, has_colon) = clean_label(&items[label].1[1]);
    let first = |role: &str| {
        items
            .iter()
            .find(|(_, f)| f[0] == role)
            .map(|(e, _)| e.clone())
    };
    let radios: Vec<Element> = items
        .iter()
        .filter(|(_, f)| f[0] == "AXRadioButton")
        .map(|(e, _)| e.clone())
        .collect();
    let control = [
        ("AXSlider", Kind::Slider),
        ("AXPopUpButton", Kind::Popup),
        ("AXCheckBox", Kind::Checkbox),
    ]
    .into_iter()
    .find_map(|(role, kind)| first(role).map(|e| (kind, e)));
    let (kind, control) = match control {
        Some((kind, e)) => (kind, Some(e)),
        None if !radios.is_empty() => (Kind::Radio, None),
        None if !has_colon => (Kind::Section, None),
        None => (Kind::Unknown, None),
    };
    Some(Row {
        index,
        name,
        kind,
        control,
        display: first("AXGroup"),
        radios,
        roles: items.iter().map(|(_, f)| f[0].clone()).collect(),
    })
}

struct NameCache {
    key: String,
    count: usize,
    names: Vec<(usize, String)>,
}

thread_local! {
    /// Row names of the last window read (Kontakt 8 has 2049). It only gives a row's RANK: the name is read again on the
    /// row before use.
    static NAMES: RefCell<Option<NameCache>> = const { RefCell::new(None) };
}

/// The rows whose name satisfies `wanted`, read whole; the others cost only their label, once.
pub fn rows(window: &Element, wanted: impl Fn(&str) -> bool) -> Vec<Row> {
    let kids = table(window);
    let key = format!("{}|{}", window.title(), static_texts(window).join("|"));
    let cached: Option<Vec<(usize, String)>> = NAMES.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|c| c.key == key && c.count == kids.len())
            .map(|c| c.names.iter().filter(|n| wanted(&n.1)).cloned().collect())
    });
    if let Some(hits) = cached.filter(|h| !h.is_empty()) {
        let rows: Vec<Row> = hits
            .iter()
            .filter_map(|(i, name)| read_row(*i, &kids[*i]).filter(|r| r.name == *name))
            .collect();
        if rows.len() == hits.len() {
            return rows;
        }
    }
    let names: Vec<(usize, String)> = kids
        .iter()
        .enumerate()
        .filter_map(|(i, k)| row_name(k).map(|n| (i, n)))
        .collect();
    let rows = names
        .iter()
        .filter(|n| wanted(&n.1))
        .filter_map(|(i, _)| read_row(*i, &kids[*i]))
        .collect();
    NAMES.with(|c| {
        *c.borrow_mut() = Some(NameCache {
            key,
            count: kids.len(),
            names,
        })
    });
    rows
}

/// Case and spacing are ignored, and a final colon; inner colons stay (iZotope: "COMP: Attack").
pub fn row_key(name: &str) -> String {
    let joined = name
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    joined.trim_end_matches([':', ' ']).into()
}

/// Reads the row again by NAME: some parameters rebuild the table. Waits up to 2 s for `done`.
pub fn reread(window: &Element, row: &Row, done: impl Fn(&Row) -> bool) -> Option<Row> {
    let read = || {
        table(window)
            .get(row.index)
            .and_then(|k| read_row(row.index, k))
            .filter(|r| r.name == row.name)
            .or_else(|| rows(window, |n| n == row.name).into_iter().next())
    };
    let mut last = None;
    for _ in 0..10 {
        if let Some(r) = read() {
            if done(&r) {
                // The displayed text follows the value a little late.
                pause(250);
                return read().or(Some(r));
            }
            last = Some(r);
        }
        pause(200);
    }
    last
}

/// The number a text starts with; "-∞" is not one.
pub fn parse_number(text: &str) -> Option<f64> {
    parse_display(text).filter(|v| v.is_finite())
}

/// "45 %", "5000 Hz", "-12.0 dB", "1,5 kHz" (in Hz), "-∞ dB".
fn parse_display(text: &str) -> Option<f64> {
    if text.contains('∞') {
        return Some(if text.contains(['-', '−']) {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    let cleaned = text.replace(',', ".");
    let start = cleaned.find(|c: char| c.is_ascii_digit() || "+-.".contains(c))?;
    let rest = &cleaned[start..];
    let end = rest
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || *i == 0))
        .map_or(rest.len(), |(i, _)| i);
    let value: f64 = rest[..end].parse().ok()?;
    Some(if cleaned.to_lowercase().contains("khz") {
        value * 1000.0
    } else {
        value
    })
}

/// Finds the raw value whose DISPLAY is `target`, by halving; the display is taken to be monotonic. The direction comes
/// from a small step around the current value, so the ends of the range are never written on the way (they are audible),
/// and the starting value is put back on any failure.
pub fn bisect(slider: &Element, display: &Element, target: f64) -> Object {
    let read = || parse_display(&display.value());
    let write = |v: f64| {
        slider.set_number(v);
        pause(120);
    };
    let refuse = |why: &str| {
        json!({"verified": false, "error": why})
            .as_object()
            .cloned()
            .unwrap_or_default()
    };
    let [Some(low), Some(high), Some(original)] =
        slider.numbers(["AXMinValue", "AXMaxValue", "AXValue"])
    else {
        return refuse("slider has no readable min, max or value");
    };
    if high <= low || !original.is_finite() {
        return refuse("slider has no readable min, max or value");
    }
    let Some(start) = read() else {
        return refuse("display text is not numeric: nothing written");
    };
    let give_up = |why: &str| {
        write(original);
        let mut o = refuse(&format!(
            "{why}: the parameter was put back to where it was"
        ));
        o.insert("observed_display_text".into(), display.value().into());
        o
    };
    let mut rising = None;
    for fraction in [0.01, 0.05, 0.2] {
        let step = (high - low) * fraction;
        let probe = if original + step <= high {
            original + step
        } else {
            original - step
        };
        write(probe);
        let Some(d) = read() else {
            return give_up("the display could not be read");
        };
        if d != start {
            rising = Some((d > start) == (probe > original));
            break;
        }
    }
    let Some(rising) = rising else {
        return give_up("the display does not move");
    };
    let whole = high.fract() == 0.0 && low.fract() == 0.0;
    let (mut lo, mut hi) = (low, high);
    let mut best = (original, (start - target).abs());
    for _ in 0..32 {
        let mut mid = (lo + hi) / 2.0;
        if whole {
            mid = mid.round();
        }
        if mid == lo || mid == hi {
            break;
        }
        write(mid);
        let Some(d) = read() else {
            return give_up("the display could not be read during the search");
        };
        let error = (d - target).abs();
        if error < best.1 {
            best = (mid, error);
        }
        if error <= target.abs() * 0.002 {
            break;
        }
        if (d < target) == rising {
            lo = mid
        } else {
            hi = mid
        }
    }
    // Halving never tries the ends: one is tried only when the search already stands next to it.
    let neighbour = if whole { 1.0 } else { (high - low) * 0.01 };
    for end in [low, high] {
        if best.1 > 0.0 && end != best.0 && (end - best.0).abs() <= neighbour {
            write(end);
            let Some(d) = read() else {
                return give_up("the display could not be read during the search");
            };
            if (d - target).abs() < best.1 {
                best = (end, (d - target).abs());
            }
        }
    }
    write(best.0);
    let shown = display.value();
    let last = parse_display(&shown);
    let reached = last.is_some_and(|d| (d - target).abs() <= (target.abs() * 0.02).max(0.05));
    let mut o = Object::new();
    o.insert("requested_display".into(), number(target));
    o.insert(
        "observed_display".into(),
        match last {
            Some(d) if d.is_infinite() => shown.as_str().into(),
            other => opt_number(other),
        },
    );
    o.insert("observed_display_text".into(), shown.into());
    o.insert("raw".into(), number(best.0));
    o.insert("verified".into(), reached.into());
    if !reached {
        o.insert("hint".into(), "the closest value the parameter reaches is shown: the requested one may be outside its range".into());
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_never_guesses_a_name() {
        assert_eq!(row_key(" output:  gain "), row_key("OUTPUT: Gain"));
        assert_eq!(row_key("threshold:"), row_key("Threshold"));
        assert_ne!(row_key("Gain"), row_key("OUTPUT: Gain"));
        assert_eq!(row_key(":"), "");
    }

    #[test]
    fn an_infinite_display_is_not_a_number() {
        assert_eq!(parse_number("-25,0"), Some(-25.0));
        assert_eq!(parse_number("-∞"), None);
    }

    #[test]
    fn names_with_colons_keep_their_inner_colon() {
        assert_eq!(row_key("COMP:  Attack:"), "comp: attack");
        assert_eq!(row_key(" Wet : "), "wet");
        assert_ne!(row_key("COMP: Attack"), row_key("Attack"));
        assert_eq!(clean_label("COMP: Attack: "), ("COMP: Attack".into(), true));
        assert_eq!(clean_label("Section"), ("Section".into(), false));
    }

    #[test]
    fn displays_are_read() {
        assert_eq!(parse_display("45 %"), Some(45.0));
        assert_eq!(parse_display("-12.0 dB"), Some(-12.0));
        assert_eq!(parse_display("+3.5 dB"), Some(3.5));
        assert_eq!(parse_display("1,5 kHz"), Some(1500.0));
        assert_eq!(parse_display("-∞ dB"), Some(f64::NEG_INFINITY));
        assert_eq!(parse_display("4.1:1"), Some(4.1));
        assert_eq!(parse_display("Off"), None);
    }
}
