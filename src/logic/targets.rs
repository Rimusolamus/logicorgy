use crate::logic::regions::{all_regions, region_base_name};
use crate::logic::{app, strips, tracks};
use crate::macos::ax::Element;
use crate::macos::screen::ordered;
use crate::macos::search;
use crate::macos::search::collect_limited;
use crate::shared::params;
use crate::shared::reply::{fail, Object, Outcome, Reply};

pub fn shown_track_names(app: &Element, main: &Element) -> Vec<String> {
    context_targets(app, main, "track", "")
        .iter()
        .map(Element::description)
        .collect()
}

pub fn sort_by_height(elements: &mut [Element]) {
    elements.sort_by_cached_key(|e| ordered(e.position().1));
}

/// The name of a local menu button is in its DESCRIPTION: its title is empty.
pub fn name_of(e: &Element) -> String {
    let [title, description] = e.texts(["AXTitle", "AXDescription"]);
    if title.is_empty() {
        description
    } else {
        title
    }
}

pub fn context_targets(app: &Element, main: &Element, kind: &str, name: &str) -> Vec<Element> {
    let numbered = format!("Track {name} ");
    match kind {
        "region" => {
            let mut regions = all_regions(main);
            regions.retain(|e| {
                name.is_empty() || region_base_name(e) == name || e.description() == name
            });
            regions
        }
        "track" | "track_header" => {
            let mut headers = collect_limited(main, 16, |e| {
                let [role, help, d] = e.texts(["AXRole", "AXHelp", "AXDescription"]);
                role == "AXLayoutItem"
                    && help.starts_with("Track header")
                    && (name.is_empty()
                        || tracks::track_name(&d) == name
                        || d == name
                        || d.starts_with(&numbered))
            });
            sort_by_height(&mut headers);
            headers
        }
        "lane" | "track_lane" => {
            let mut lanes = collect_limited(main, 16, |e| {
                let [role, help, d] = e.texts(["AXRole", "AXHelp", "AXDescription"]);
                role == "AXLayoutArea"
                    && help.starts_with("Workspace")
                    && !d.is_empty()
                    && (name.is_empty()
                        || tracks::track_name(&d) == name
                        || d.starts_with(&numbered))
            });
            sort_by_height(&mut lanes);
            lanes
        }
        "strip" => {
            let mut strips = strips::mixer_strips(app);
            strips.retain(|e| name.is_empty() || e.description() == name);
            strips
        }
        "control" | "button" => {
            let mut controls = collect_limited(main, 8, |e| {
                let [role, d] = e.texts(["AXRole", "AXDescription"]);
                ["AXCheckBox", "AXButton", "AXGroup"].contains(&role.as_str()) && d == name
            });
            sort_by_height(&mut controls);
            controls
        }
        _ => Vec::new(),
    }
}

pub fn tracks_scroll_area(holds: &str) -> Option<Element> {
    let main = app::main_window(&app::app()?)?;
    search::collect_limited(&main, 7, |e| {
        e.role() == "AXScrollArea" && e.children().iter().any(|c| c.is("AXGroup", holds))
    })
    .into_iter()
    .next()
}

pub fn mouse_targets(app: &Element, main: &Element, kind: &str, name: &str) -> Vec<Element> {
    match kind {
        "ruler" => search::collect_limited(main, 12, |e| e.is("AXLayoutArea", "Tracks time ruler")),
        "cycle" => search::collect_limited(main, 13, |e| e.is("AXLayoutItem", "cycle region")),
        "region" | "track" | "lane" | "strip" => context_targets(app, main, kind, name),
        _ => Vec::new(),
    }
}

pub fn choose(
    params: &Object,
    mut matches: Vec<Element>,
    none: impl FnOnce() -> Reply,
    several: impl FnOnce(usize) -> Reply,
) -> Outcome<Element> {
    let (index, refusal) = params::index_param(params);
    if let Some(refusal) = refusal {
        return Err(refusal);
    }
    let count = matches.len();
    if count == 0 {
        return Err(none());
    }
    if count > 1 && index.is_none() {
        return Err(several(count));
    }
    let index = index.unwrap_or(0);
    if index >= count {
        return Err(fail(
            "invalid_params",
            format!("index out of range (0..{})", count - 1),
        ));
    }
    Ok(matches.swap_remove(index))
}
