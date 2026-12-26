use crate::shared::reply::{fail, Outcome};
use serde_json::{json, Value};
use std::ops::Range;

#[derive(Clone, PartialEq, Debug)]
pub struct AmpControl {
    /// Of its element, without the root: "AmpA/Amp".
    pub path: String,
    pub name: String,
    pub value: String,
    pub range: Range<usize>,
}

impl AmpControl {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.path, self.name)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn skip(text: &str, at: usize, accept: impl Fn(char) -> bool) -> usize {
    text[at..]
        .find(|c| !accept(c))
        .map_or(text.len(), |n| at + n)
}

struct Tag {
    closing: bool,
    self_closing: bool,
    name: Range<usize>,
    attributes: Vec<(Range<usize>, Range<usize>)>,
    end: usize,
}

fn read_tag(xml: &str, at: usize) -> Option<Tag> {
    let space = |c: char| c.is_whitespace();
    let next = |i: usize, c: char| xml[i..].starts_with(c);
    let closing = next(at + 1, '/');
    let start = at + 1 + usize::from(closing);
    let first = xml[start..].chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut i = skip(xml, start, |c| is_word(c) || c == '.' || c == '-');
    let name = start..i;
    let mut attributes = Vec::new();
    loop {
        let after_space = skip(xml, i, space);
        let self_closing = next(after_space, '/');
        if next(after_space + usize::from(self_closing), '>') {
            return Some(Tag {
                closing,
                self_closing,
                name,
                attributes,
                end: after_space + usize::from(self_closing) + 1,
            });
        }
        let key_end = skip(xml, after_space, |c| is_word(c) || ".:-".contains(c));
        let equal = skip(xml, key_end, space);
        if after_space == i || key_end == after_space || !next(equal, '=') {
            return None;
        }
        let quote = skip(xml, equal + 1, space);
        if !next(quote, '"') {
            return None;
        }
        let value_end = quote + 1 + xml[quote + 1..].find('"')?;
        attributes.push((after_space..key_end, quote + 1..value_end));
        i = value_end + 1;
    }
}

pub fn amp_controls(xml: &str) -> Vec<AmpControl> {
    let mut stack: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = xml[at..].find('<').map(|n| at + n) {
        let Some(tag) = read_tag(xml, open) else {
            at = open + 1;
            continue;
        };
        at = tag.end;
        if tag.closing {
            stack.pop();
            continue;
        }
        stack.push(&xml[tag.name]);
        for (key, value) in tag.attributes {
            out.push(AmpControl {
                path: stack[1..].join("/"),
                name: xml[key].into(),
                value: xml[value.clone()].into(),
                range: value,
            });
        }
        if tag.self_closing {
            stack.pop();
        }
    }
    out
}

/// "Treble_AmpB750=3; AmpA/Amp/Bright_AmpB750=0": the changed XML and what changed. A name held by several elements needs
/// its path.
pub fn amp_apply(changes: &str, xml: &str) -> Outcome<(String, Vec<Value>)> {
    let (mut text, mut changed) = (xml.to_string(), Vec::new());
    for part in changes.split(';').map(str::trim).filter(|c| !c.is_empty()) {
        let (wanted, value) = part
            .split_once('=')
            .map(|(a, b)| (a.trim(), b.trim()))
            .ok_or_else(|| fail("invalid_params", format!("'{part}' is not name=value")))?;
        let hits: Vec<AmpControl> = amp_controls(&text)
            .into_iter()
            .filter(|c| !c.path.is_empty() && (c.name == wanted || c.full_name() == wanted))
            .collect();
        let hit = match hits.as_slice() {
            [one] => one,
            [] => {
                return Err(fail(
                    "control_not_found",
                    format!("no control named '{wanted}' (see amplitube {{read: …}})"),
                ))
            }
            several => {
                let paths: Vec<String> = several.iter().map(AmpControl::full_name).collect();
                return Err(fail(
                    "control_ambiguous",
                    format!(
                        "'{wanted}' is in several places, give its path: {}",
                        paths.join(", ")
                    ),
                ));
            }
        };
        // A model identifier (GUID) cannot be guessed: only numbers are written.
        let is_number = value.parse::<f64>().is_ok_and(f64::is_finite);
        if hit.value.parse::<f64>().is_err() || !is_number {
            return Err(fail(
                "invalid_value",
                format!(
                    "'{wanted}' holds '{}': only numeric controls can be set, with a number",
                    hit.value
                ),
            ));
        }
        text.replace_range(hit.range.clone(), value);
        changed.push(json!({"control": hit.full_name(), "before": hit.value, "after": value}));
    }
    Ok((text, changed))
}

fn find_bytes(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).position(|w| w == wanted)
}

/// Where the XML is in the JUCE state: "PresetData\0", the byte count of the size, the size (little-endian, type
/// included), the type 8, the data. Gives the place of the size, of the data, its end, the XML, and what follows the XML.
pub fn amp_locate(state: &[u8]) -> Option<(usize, usize, usize, String, Vec<u8>)> {
    const KEY: &[u8] = b"PresetData\0";
    const CLOSE: &[u8] = b"</Program>";
    let size_at = find_bytes(state, KEY)? + KEY.len();
    let width = usize::from(*state.get(size_at)?);
    if !(1..=4).contains(&width) {
        return None;
    }
    let data_at = size_at + width + 2;
    if *state.get(data_at - 1)? != 8 {
        return None;
    }
    let size = state[size_at + 1..=size_at + width]
        .iter()
        .rev()
        .fold(0usize, |n, b| n << 8 | usize::from(*b));
    if size <= 1 {
        return None;
    }
    let end = data_at + size - 1;
    let data = state.get(data_at..end)?;
    let close = data.windows(CLOSE.len()).rposition(|w| w == CLOSE)? + CLOSE.len();
    let xml = String::from_utf8(data[..close].to_vec()).ok()?;
    xml.starts_with("<?xml")
        .then(|| (size_at, data_at, end, xml, data[close..].to_vec()))
}

pub fn amp_replace(state: &[u8], xml: &str) -> Option<Vec<u8>> {
    let (size_at, _, end, _, tail) = amp_locate(state)?;
    let size = xml.len() + tail.len() + 1;
    let mut size_bytes = size.to_le_bytes().to_vec();
    while size_bytes.last() == Some(&0) {
        size_bytes.pop();
    }
    let mut out = state[..size_at].to_vec();
    out.push(size_bytes.len() as u8);
    out.extend(size_bytes);
    out.push(8);
    out.extend(xml.as_bytes());
    out.extend(tail);
    out.extend(&state[end..]);
    Some(out)
}

/// A library file (.at5p) put in the `<Program …>` envelope of the plug-in's state.
pub fn amp_program(file: &str, wrapper: &str, name: &str, path: &str) -> Option<String> {
    let after = |text: &str, tag: &str| {
        let open = text.find(tag)? + tag.len();
        Some(open + text[open..].find('>')? + 1)
    };
    let inner = file.get(after(file, "<Preset")?..file.rfind("</Preset>")?)?;
    let mut header = wrapper[..after(wrapper, "<Program")?].to_string();
    for (key, value) in [("PresetName", name), ("PresetPath", path)] {
        let start = format!("{key}=\"");
        let Some(from) = header.find(&start).map(|at| at + start.len()) else {
            continue;
        };
        if let Some(length) = header[from..].find('"') {
            let escaped = value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;");
            header.replace_range(from..from + length, &escaped);
        }
    }
    let mut body = String::new();
    let mut rest = inner.trim();
    while let Some(at) = rest.find('>') {
        body.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        let next = rest.trim_start();
        if next.starts_with('<') {
            rest = next;
        }
    }
    body.push_str(rest);
    Some(format!("{header}{body}</Program>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(xml: &str) -> Vec<u8> {
        let size = xml.len() + 2;
        assert!(size < 256);
        let mut out = b"State\0\x01\x01PresetData\0\x01".to_vec();
        out.extend([size as u8, 8]);
        out.extend(xml.as_bytes());
        out.extend(b"\nPanels\0\x07");
        out
    }

    const XML: &str = "<?xml version=\"1.0\" ?><Program Version=\"2\" PresetName=\"Old\" PresetPath=\"/a\"><AmpA Bypass=\"0\" Model=\"18f9-x\"><Amp Treble=\"8.8\" Bass=\"5\" /></AmpA><AmpB Bypass=\"1\"><Amp Bass=\"4\" /></AmpB></Program>";

    #[test]
    fn a_preset_is_rewritten_and_read_back() {
        assert_eq!(amp_locate(&state(XML)).unwrap().3, XML);
        assert_eq!(amp_replace(&state(XML), XML), Some(state(XML)));
        let (new, changed) = amp_apply("Treble=3; AmpB/Amp/Bass=12.5", XML).unwrap();
        assert_eq!(changed.len(), 2);
        assert_eq!(amp_replace(&state(XML), &new), Some(state(&new)));
        let bass: Vec<String> = amp_controls(&new)
            .into_iter()
            .filter(|c| c.path == "AmpB/Amp")
            .map(|c| c.value)
            .collect();
        assert_eq!(bass, ["12.5"]);
    }

    #[test]
    fn doubtful_changes_are_refused() {
        let error = |changes| amp_apply(changes, XML).unwrap_err().body["error"].clone();
        assert_eq!(error("Bass=1"), "control_ambiguous");
        assert_eq!(error("Model=2"), "invalid_value");
        assert_eq!(error("Treble=nan"), "invalid_value");
        assert_eq!(error("Presence=1"), "control_not_found");
        assert_eq!(error("Treble"), "invalid_params");
    }

    #[test]
    fn a_library_file_gets_the_envelope() {
        let library = "<?xml version=\"1.0\" ?>\n<Preset Version=\"1\">\n  <AmpA Bypass=\"0\">\n  </AmpA>\n</Preset>";
        assert_eq!(amp_program(library, XML, "A & B", "/b").unwrap(), "<?xml version=\"1.0\" ?><Program Version=\"2\" PresetName=\"A &amp; B\" PresetPath=\"/b\"><AmpA Bypass=\"0\"></AmpA></Program>");
    }

    #[test]
    fn a_large_state_gets_a_wider_size() {
        let long = XML.replace("18f9-x", &"x".repeat(400));
        let grown = amp_replace(&state(XML), &long).unwrap();
        assert_eq!(amp_locate(&grown).unwrap().3, long);
        assert!(grown.ends_with(b"\nPanels\0\x07"));
        assert_eq!(amp_locate(&grown[..60]), None);
    }
}
