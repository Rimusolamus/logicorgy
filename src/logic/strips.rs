use crate::logic::app::{is_standard, main_window};
use crate::logic::windows::{descendant_outside_sound_browser, is_visible};
use crate::logic::{app, control_bar};
use crate::macos::ax::Element;
use crate::macos::system::pause;
use crate::shared::reply::{fail, Reply};
use crate::shared::text::contains_ci;

pub struct Slot {
    /// Logic truncates it on a narrow strip; `None` when the slot is empty.
    pub name: Option<String>,
    pub element: Element,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Instrument {
    Absent,
    Loaded(String),
    Empty,
    Unknown,
}

pub fn mixer_strips(app: &Element) -> Vec<Element> {
    fn is_strip(e: &Element) -> bool {
        e.role() == "AXLayoutItem"
            && e.size().1 > 300.0
            && !e.help().to_lowercase().contains("inspector channel strip")
    }
    fn walk(e: &Element, depth: usize, best: &mut Vec<Element>) {
        const SKIP: [&str; 7] = [
            "AXLayoutItem",
            "AXList",
            "AXOutline",
            "AXTable",
            "AXBrowser",
            "AXMenuBar",
            "AXTextArea",
        ];
        let role = e.role();
        if depth >= 12 && role != "AXLayoutArea" || SKIP.contains(&role.as_str()) {
            return;
        }
        let kids = e.children();
        if role == "AXLayoutArea" {
            let strips: Vec<Element> = kids.iter().filter(|k| is_strip(k)).cloned().collect();
            if !strips.is_empty() {
                if strips.len() > best.len() {
                    *best = strips;
                }
                return;
            }
        }
        if depth < 12 {
            kids.iter().for_each(|k| walk(k, depth + 1, best));
        }
    }
    let mut best = Vec::new();
    let main = main_window(app);
    if let Some(main) = &main {
        walk(main, 0, &mut best);
        if !best.is_empty() {
            return best;
        }
    }
    // No strip in the project window: a separate Mixer window of the SAME project.
    let title = main.as_ref().map(Element::title).unwrap_or_default();
    let project = title.strip_suffix(" - Tracks").unwrap_or(&title);
    for w in app.windows() {
        if is_standard(&w)
            && Some(&w) != main.as_ref()
            && (project.is_empty() || w.title().starts_with(&format!("{project} - ")))
        {
            walk(&w, 0, &mut best);
        }
    }
    best
}

/// Logic rebuilds its strips after an insert or a removal: the list is empty for an instant.
pub fn strip(app: &Element, track: i64) -> Result<Element, Reply> {
    let mut strips = mixer_strips(app);
    for _ in 0..5 {
        if !strips.is_empty() {
            break;
        }
        pause(200);
        strips = mixer_strips(app);
    }
    if strips.is_empty() {
        return Err(fail(
            "mixer_not_visible",
            "the Mixer is not visible: call panel {name: 'Mixer', on: true} first",
        ));
    }
    let count = strips.len();
    usize::try_from(track)
        .ok()
        .and_then(|i| strips.into_iter().nth(i))
        .ok_or_else(|| {
            fail(
                "track_out_of_range",
                format!("track {track} is out of range: {count} visible strips"),
            )
        })
}

fn is_loaded_slot(e: &Element) -> bool {
    if e.role() != "AXGroup" {
        return false;
    }
    let parts: Vec<String> = e.children().iter().map(Element::description).collect();
    ["bypass", "open"]
        .iter()
        .all(|p| parts.iter().any(|d| d == p))
}

fn top(e: &Element) -> f64 {
    e.position().1
}

fn is_midi_slot(help: &str, description: &str) -> bool {
    help.starts_with("MIDI Effect slot") || description == "MIDI plug-in"
}

/// The audio effect slots from top to bottom, without the instrument and the MIDI effects.
pub fn insert_slots(strip: &Element) -> Vec<Slot> {
    let kids: Vec<(Element, String, String)> = strip
        .children()
        .into_iter()
        .map(|e| {
            let [description, help] = e.texts(["AXDescription", "AXHelp"]);
            (e, description, help)
        })
        .collect();
    // The input row (an audio track's input, or the instrument) sits just above the audio effects.
    let input = kids.iter().find(|(_, d, h)| {
        d == "input" || h.starts_with("Instrument slot") || h.starts_with("Input slot")
    });
    let floor = match input {
        Some((e, ..)) => top(e),
        None => kids.iter().find(|(_, d, h)| is_midi_slot(h, d)).map_or(
            f64::NEG_INFINITY,
            |(midi, ..)| {
                let midi = top(midi);
                let instrument = kids
                    .iter()
                    .filter(|(e, ..)| is_loaded_slot(e))
                    .map(|(e, ..)| top(e))
                    .filter(|y| *y > midi)
                    .fold(f64::INFINITY, f64::min);
                if instrument.is_finite() {
                    instrument
                } else {
                    midi
                }
            },
        ),
    };
    let mut found: Vec<(f64, Slot)> = Vec::new();
    for (e, description, help) in kids {
        let y = top(&e);
        if y <= floor + 2.0 || description == "insert bar" || e.size().1 <= 2.0 {
            continue;
        }
        if description != "input" && is_loaded_slot(&e) {
            found.push((
                y,
                Slot {
                    name: Some(description),
                    element: e,
                },
            ));
        } else if e.role() == "AXButton" && help.starts_with("Audio Effect slot")
            || description == "audio plug-in"
        {
            found.push((
                y,
                Slot {
                    name: None,
                    element: e,
                },
            ));
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, slot)| slot).collect()
}

pub fn instrument_element(strip: &Element, slots: &[Slot]) -> Option<Element> {
    let kids = strip.children();
    let midi = top(kids
        .iter()
        .find(|e| is_midi_slot(&e.help(), &e.description()))?);
    let first_effect = slots
        .iter()
        .map(|s| top(&s.element))
        .fold(f64::INFINITY, f64::min);
    kids.into_iter()
        .map(|e| (top(&e), e))
        .filter(|(y, e)| *y > midi && *y < first_effect && is_loaded_slot(e))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, e)| e)
}

/// Out of view, Logic calls the instrument "input" and its state is stale: only what is visible is read.
pub fn instrument(strip: &Element, slots: &[Slot]) -> Instrument {
    let kids = strip.children();
    if let Some(empty) = kids
        .iter()
        .find(|e| e.role() == "AXButton" && e.help().starts_with("Instrument slot"))
    {
        return if is_visible(empty) {
            Instrument::Empty
        } else {
            Instrument::Unknown
        };
    }
    if !kids
        .iter()
        .any(|e| is_midi_slot(&e.help(), &e.description()))
    {
        return Instrument::Absent;
    }
    match instrument_element(strip, slots) {
        Some(e) if is_visible(&e) && !["", "input"].contains(&e.description().as_str()) => {
            Instrument::Loaded(e.description())
        }
        _ => Instrument::Unknown,
    }
}

pub fn strip_name(strip: &Element) -> Option<String> {
    Some(strip.description())
        .filter(|d| !d.is_empty())
        .or_else(|| {
            strip
                .children()
                .iter()
                .filter(|e| e.is("AXTextField", "name"))
                .map(Element::value)
                .find(|v| !v.is_empty())
        })
}

pub fn strips_in(window: &Element) -> Vec<Element> {
    fn walk(e: &Element, depth: usize, best: &mut Vec<Element>) {
        const SKIP: [&str; 7] = [
            "AXLayoutItem",
            "AXList",
            "AXOutline",
            "AXTable",
            "AXBrowser",
            "AXMenuBar",
            "AXTextArea",
        ];
        let role = e.role();
        if role != "AXLayoutArea" && (depth == 0 || SKIP.contains(&role.as_str())) {
            return;
        }
        let kids = e.children();
        if role == "AXLayoutArea" {
            let strips: Vec<Element> = kids
                .iter()
                .filter(|k| {
                    let [role, help] = k.texts(["AXRole", "AXHelp"]);
                    role == "AXLayoutItem"
                        && k.size().1 > 300.0
                        && !contains_ci(&help, "inspector channel strip")
                })
                .cloned()
                .collect();
            if !strips.is_empty() {
                if strips.len() > best.len() {
                    *best = strips;
                }
                return;
            }
        }
        if depth > 0 {
            kids.iter().for_each(|k| walk(k, depth - 1, best));
        }
    }
    let mut best = Vec::new();
    walk(window, 12, &mut best);
    best
}

/// Not when the control bar's Inspector box reads "off"; an unreadable box (customised control bar) is no reason to give up.
pub fn inspector_worth_searching(box_value: Option<i64>) -> bool {
    box_value != Some(0)
}

/// The inspector's left strip, that of the selected track; none when the inspector is hidden.
pub fn inspector_left_strip(main: &Element) -> Option<Element> {
    let value = control_bar::bar_control(main, "Inspector", &["AXCheckBox"])
        .and_then(|b| b.number("AXValue"))
        .map(|v| v as i64);
    if !inspector_worth_searching(value) {
        return None;
    }
    descendant_outside_sound_browser(main, 14, |e| {
        let [role, help] = e.texts(["AXRole", "AXHelp"]);
        role == "AXLayoutItem" && help.starts_with("Left inspector channel strip")
    })
}

pub fn input_button(strip: &Element) -> Option<Element> {
    strip.children().into_iter().find(|e| {
        let [role, description, help] = e.texts(["AXRole", "AXDescription", "AXHelp"]);
        role == "AXButton"
            && (help.starts_with("Input slot") || description.to_lowercase() == "input")
    })
}

/// Equal, or one is the other shortened by Logic (3 characters at least): "Bus 1" is not short for "Bus 12".
pub fn same_or_abbreviated(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    if a == b {
        return true;
    }
    let (short, long) = if a.chars().count() < b.chars().count() {
        (a, b)
    } else {
        (b, a)
    };
    let short = short.strip_suffix('…').unwrap_or(&short);
    short.chars().count() >= 3
        && long
            .strip_prefix(short)
            .is_some_and(|rest| !rest.starts_with(char::is_numeric))
}

pub struct SendSlot {
    pub occupied: bool,
    pub menu_button: Element,
    pub knob: Option<Element>,
    pub bypass: Option<Element>,
}

pub fn fast_mixer_strips() -> Vec<Element> {
    app::app().map(|app| mixer_strips(&app)).unwrap_or_default()
}

pub fn fresh_strip(track: i64) -> Option<Element> {
    fast_mixer_strips()
        .into_iter()
        .nth(usize::try_from(track).ok()?)
}

pub fn send_slots(strip: &Element) -> Vec<SendSlot> {
    let kids: Vec<(Element, [String; 3])> = strip
        .children()
        .into_iter()
        .map(|e| {
            let facts = e.texts(["AXRole", "AXDescription", "AXHelp"]);
            (e, facts)
        })
        .collect();
    let knobs: Vec<(f64, &Element)> = kids
        .iter()
        .filter(|(_, f)| f[1] == "send knob")
        .map(|(e, _)| (top(e), e))
        .collect();
    let mut found: Vec<(f64, SendSlot)> = Vec::new();
    for (e, [role, description, help]) in &kids {
        let occupied = role == "AXGroup";
        let parts: Vec<(String, Element)> = if occupied {
            e.children()
                .into_iter()
                .map(|c| (c.description(), c))
                .collect()
        } else {
            Vec::new()
        };
        let part = |name: &str| {
            parts
                .iter()
                .find(|(d, _)| d == name)
                .map(|(_, c)| c.clone())
        };
        let (list, bypass) = (part("list"), part("bypass"));
        // Logic 13 describes a used send by its bus ("Bus 7"), without help: it has "bypass" and "list" but no "open",
        // unlike an insert.
        let used_in_13 = list.is_some() && bypass.is_some() && part("open").is_none();
        if description != "send button" && !help.starts_with("Send slot") && !used_in_13 {
            continue;
        }
        let y = top(e);
        let knob = knobs
            .iter()
            .find(|(at, _)| occupied && (at - y).abs() < 4.0)
            .map(|(_, k)| (*k).clone());
        found.push((
            y,
            SendSlot {
                occupied,
                menu_button: list.unwrap_or_else(|| e.clone()),
                knob,
                bypass,
            },
        ));
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, slot)| slot).collect()
}

/// Described as "output" or by the current output ("Stereo Output").
pub fn output_button(strip: &Element) -> Option<Element> {
    strip.children().into_iter().find(|e| {
        let [role, description, help] = e.texts(["AXRole", "AXDescription", "AXHelp"]);
        role == "AXButton" && (help.starts_with("Output slot") || description == "output")
    })
}

pub fn pick_strip(strips: &[Element], name: &str, track: Option<i64>) -> Result<Element, String> {
    if let Some(track) = track {
        if strips.is_empty() {
            return Err(
                "the Mixer is not visible: call panel {name: 'Mixer', on: true} first".into(),
            );
        }
        let strip = usize::try_from(track)
            .ok()
            .and_then(|i| strips.get(i))
            .ok_or_else(|| format!("track index out of range (0..{})", strips.len() - 1))?;
        let shown = strip.description();
        if !name.is_empty() && shown != name {
            return Err(format!("strip {track} is '{shown}', not '{name}'"));
        }
        return Ok(strip.clone());
    }
    let names: Vec<String> = strips.iter().map(Element::description).collect();
    let hits: Vec<usize> = (0..names.len()).filter(|i| names[*i] == name).collect();
    match hits.as_slice() {
        [one] => Ok(strips[*one].clone()),
        _ => Err(format!(
            "{} mixer strips named '{name}': use track (mixer index). Strips: {}",
            hits.len(),
            names.join(" | ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortened_names_never_confuse_buses() {
        assert!(!same_or_abbreviated("Bus 1", "Bus 12"));
        assert!(same_or_abbreviated("Stereo Out…", "Stereo Output"));
        assert!(same_or_abbreviated("bus 3", "Bus 3"));
    }

    #[test]
    fn a_hidden_inspector_is_not_searched() {
        assert!(!inspector_worth_searching(Some(0)));
        assert!(inspector_worth_searching(Some(1)));
        assert!(inspector_worth_searching(None));
    }
}
