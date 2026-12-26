use crate::macos::ax::Element;

/// `e` and what is under it, in reading order.
pub fn descendants(
    e: &Element,
    max_depth: usize,
    matches: impl Fn(&Element) -> bool,
) -> Vec<Element> {
    fn walk(e: &Element, depth: usize, matches: &dyn Fn(&Element) -> bool, out: &mut Vec<Element>) {
        if matches(e) {
            out.push(e.clone());
        }
        if depth > 0 {
            for c in e.children() {
                walk(&c, depth - 1, matches, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(e, max_depth, &matches, &mut out);
    out
}

/// The first match, depth first; the element itself counts.
pub fn descendant(
    e: &Element,
    max_depth: usize,
    matches: impl Fn(&Element) -> bool,
) -> Option<Element> {
    fn walk(e: &Element, depth: usize, matches: &dyn Fn(&Element) -> bool) -> Option<Element> {
        if matches(e) {
            return Some(e.clone());
        }
        if depth == 0 {
            return None;
        }
        e.children()
            .iter()
            .find_map(|c| walk(c, depth - 1, matches))
    }
    walk(e, max_depth, &matches)
}

pub fn find_described(
    root: &Element,
    depth: usize,
    role: &str,
    description: &str,
) -> Option<Element> {
    descendant(root, depth, |e| e.is(role, description))
}

pub fn find_by_title(
    root: &Element,
    depth: usize,
    role: &str,
    wanted: &dyn Fn(&str) -> bool,
) -> Option<Element> {
    descendant(root, depth, |e| {
        let [r, title] = e.texts(["AXRole", "AXTitle"]);
        r == role && wanted(&title)
    })
}

pub fn find_by_id(root: &Element, depth: usize, id: &str) -> Option<Element> {
    descendant(root, depth, |e| e.text("AXIdentifier") == id)
}

pub fn is_enabled(e: &Element) -> bool {
    e.flag("AXEnabled") != Some(false)
}

pub fn is_on(e: &Element) -> bool {
    e.value() == "1"
}

/// Never goes down the panel's file lists: they made the search take almost 4 s.
pub fn quick_find(
    root: &Element,
    depth: usize,
    matches: &dyn Fn(&Element) -> bool,
) -> Option<Element> {
    const HEAVY: [&str; 5] = [
        "AXBrowser",
        "AXOutline",
        "AXList",
        "AXTable",
        "AXScrollArea",
    ];
    if matches(root) {
        return Some(root.clone());
    }
    if depth == 0 || HEAVY.contains(&root.role().as_str()) {
        return None;
    }
    root.children()
        .iter()
        .find_map(|c| quick_find(c, depth - 1, matches))
}

pub fn is_disabled(e: &Element) -> bool {
    e.flag("AXEnabled") == Some(false)
}

/// A bounded walk that does not go down long lists (Loop Browser, Library, regions).
pub fn collect_limited(
    root: &Element,
    max_depth: usize,
    matches: impl Fn(&Element) -> bool,
) -> Vec<Element> {
    fn walk(e: &Element, depth: usize, matches: &dyn Fn(&Element) -> bool, out: &mut Vec<Element>) {
        if matches(e) {
            out.push(e.clone());
        }
        if depth == 0 {
            return;
        }
        let mut kids = e.children();
        if kids.len() > 150
            || kids.len() > 12
                && ["AXOutline", "AXTable", "AXList", "AXBrowser"].contains(&e.role().as_str())
        {
            kids.truncate(12);
        }
        kids.iter().for_each(|k| walk(k, depth - 1, matches, out));
    }
    let mut out = Vec::new();
    walk(root, max_depth, &matches, &mut out);
    out
}

pub fn child_described(e: &Element, description: &str) -> Option<Element> {
    e.children()
        .into_iter()
        .find(|c| c.description() == description)
}

pub fn all_texts(root: &Element) -> Vec<String> {
    fn walk(e: &Element, depth: usize, out: &mut Vec<String>) {
        if e.role() == "AXStaticText" {
            out.push(e.value());
        }
        if depth > 0 {
            e.children().iter().for_each(|c| walk(c, depth - 1, out));
        }
    }
    let mut out = Vec::new();
    walk(root, 6, &mut out);
    out
}

pub fn static_texts(w: &Element) -> Vec<String> {
    w.children_with_role("AXStaticText")
        .iter()
        .map(Element::value)
        .collect()
}

pub fn is_selected(e: &Element) -> bool {
    e.flag("AXSelected") == Some(true)
}
