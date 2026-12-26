use crate::macos::ax::Element;
use crate::macos::search;
use crate::macos::search::is_selected;
use std::collections::BTreeMap;

/// 'Track 12 “Name”' gives 11.
pub fn track_index(label: &str) -> Option<usize> {
    let digits: String = label
        .strip_prefix("Track ")?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<usize>().ok()?.checked_sub(1)
}

pub fn track_name(label: &str) -> &str {
    match (label.find('“'), label.rfind('”')) {
        (Some(a), Some(b)) if a < b => &label[a + '“'.len_utf8()..b],
        _ => label,
    }
}

pub struct Header {
    pub index: usize,
    pub name: String,
    pub element: Element,
}

pub fn track_headers(main: &Element) -> Vec<Header> {
    fn walk(e: &Element, depth: usize, out: &mut Vec<Header>) {
        let [role, label, help] = e.texts(["AXRole", "AXDescription", "AXHelp"]);
        if role == "AXLayoutItem" && help.starts_with("Track header") {
            if let Some(index) = track_index(&label) {
                out.push(Header {
                    index,
                    name: track_name(&label).into(),
                    element: e.clone(),
                });
                return;
            }
        }
        if depth > 0 {
            e.children().iter().for_each(|c| walk(c, depth - 1, out));
        }
    }
    let mut out = Vec::new();
    main.children()
        .iter()
        .filter(|e| e.description() == "Tracks")
        .for_each(|zone| walk(zone, 8, &mut out));
    if out.is_empty() {
        walk(main, 9, &mut out);
    }
    out.sort_by_key(|h| h.index);
    out
}

pub fn track_names(main: &Element) -> Vec<String> {
    track_headers(main).into_iter().map(|h| h.name).collect()
}

pub fn indexed_track_names(main: &Element) -> BTreeMap<usize, String> {
    track_headers(main)
        .into_iter()
        .map(|h| (h.index, h.name))
        .collect()
}

/// The track that carries this index, not the one at this place of the visible list.
pub fn name_of_track(main: &Element, index: usize) -> Option<String> {
    track_headers(main)
        .into_iter()
        .find(|h| h.index == index)
        .map(|h| h.name)
}

pub fn header_of(main: &Element, index: usize) -> Option<Element> {
    track_headers(main)
        .into_iter()
        .find(|h| h.index == index)
        .map(|h| h.element)
}

pub fn label_of(main: &Element, index: usize) -> String {
    header_of(main, index)
        .map(|h| h.description())
        .unwrap_or_default()
}

pub fn selected_track_names(main: &Element) -> Vec<String> {
    track_headers(main)
        .into_iter()
        .filter(|h| h.element.flag("AXSelected") == Some(true))
        .map(|h| h.name)
        .collect()
}

pub fn header_switch(header: &Element, name: &str) -> Option<bool> {
    header
        .children()
        .iter()
        .find(|e| e.is("AXCheckBox", name))?
        .flag("AXValue")
}

pub fn selected_headers(main: &Element) -> Vec<Header> {
    track_headers(main)
        .into_iter()
        .filter(|h| is_selected(&h.element))
        .collect()
}

pub fn listed(headers: &[Header]) -> String {
    let all: Vec<String> = headers
        .iter()
        .map(|h| format!("{}:{}", h.index, h.name))
        .collect();
    all.join(", ")
}

pub fn indexes_of(headers: &[Header]) -> Vec<usize> {
    headers.iter().map(|h| h.index).collect()
}

pub fn joined(items: &[usize]) -> String {
    let all: Vec<String> = items.iter().map(usize::to_string).collect();
    all.join(", ")
}

pub fn find_tracks(main: &Element, wanted: Option<i64>, name: &str) -> Vec<Header> {
    track_headers(main)
        .into_iter()
        .filter(|h| match wanted {
            Some(w) => h.index as i64 == w && (name.is_empty() || h.name == name),
            None => h.name == name,
        })
        .collect()
}

pub fn stack_arrow(header: &Element) -> Option<Element> {
    search::descendants(header, 3, |e: &Element| {
        let [role, help] = e.texts(["AXRole", "AXHelp"]);
        role == "AXDisclosureTriangle" && help.starts_with("Track stack disclosure")
    })
    .into_iter()
    .next()
}

pub fn is_stack_main(header: &Element) -> bool {
    stack_arrow(header).is_some()
}

pub fn still_only_selected(main: &Element, label: &str) -> bool {
    matches!(selected_headers(main).as_slice(), [only] if only.element.description() == label)
}

/// Also admits a stack's main track selected with its subtracks. Only for gestures that act on the track that has the
/// keyboard (rename).
pub fn selected_alone_or_with_its_stack(main: &Element, label: &str) -> bool {
    let selected = selected_headers(main);
    selected.first().is_some_and(|first| {
        first.element.description() == label
            && (selected.len() == 1 || is_stack_main(&first.element))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_labels() {
        assert_eq!(track_index("Track 12 “Bass”"), Some(11));
        assert_eq!(track_index("Track 0 “x”"), None);
        assert_eq!(track_index("Tracks"), None);
        assert_eq!(track_name("Track 12 “Bass “DI””, mute"), "Bass “DI”");
        assert_eq!(track_name("plain"), "plain");
    }
}
