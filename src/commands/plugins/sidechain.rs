use crate::commands::mixer::routing::is_bus_name;
use crate::logic::menus::{item_titles, menu_item, open_submenu};
use crate::logic::plugin_window::Target;
use crate::logic::{app, menus, plugin_window};
use crate::macos::ax::Element;
use crate::macos::system::{pause, wait_for};
use crate::shared::reply::{fail, ok, unverified, Object, Outcome};
use crate::shared::{params, text};

pub fn sidechain(window: &Element, app: &Element, target: &Target, params: &Object) -> Outcome {
    let popup = window
        .children()
        .into_iter()
        .find(|e| {
            let [role, help] = e.texts(["AXRole", "AXHelp"]);
            role == "AXPopUpButton" && help.starts_with("Side Chain")
        })
        .ok_or_else(|| fail("no_sidechain", "this plug-in has no Side Chain input"))?;
    let mut out = plugin_window::base(target, Some(window));
    out.insert("sidechain".into(), popup.value().into());
    let mut path = text::segments(&params::text(params, &["path", "source"]));
    app::focus(app);
    popup.press();
    let root = wait_for(20, 100, || {
        popup
            .children()
            .into_iter()
            .find(|e| e.role() == "AXMenu" && menus::is_on_screen(e))
    })
    .ok_or_else(|| fail("menu_not_opened", "the Side Chain menu did not open"))?;
    if path.is_empty() {
        let mut sources = Object::new();
        for category in ["Audio", "Inst"] {
            if let Some(sub) = menu_item(&root, category).and_then(|i| open_submenu(&i)) {
                sources.insert(category.into(), item_titles(&sub).into());
            }
        }
        sources.insert("Bus".into(), "Bus 1 … (use 'Bus > Bus N')".into());
        root.perform("AXCancel");
        out.insert("sources".into(), sources.into());
        return Ok(ok(out));
    }
    if is_bus_name(&path) {
        path.insert(0, "Bus".into());
    }
    let leaf = path.pop().unwrap_or_default();
    let mut menu = root.clone();
    for segment in &path {
        match menu_item(&menu, segment).and_then(|i| open_submenu(&i)) {
            Some(sub) => menu = sub,
            None => {
                let offered = item_titles(&menu).join(", ");
                root.perform("AXCancel");
                return Err(fail(
                    "segment_not_found",
                    format!("'{segment}' is not offered. Offered: {offered}"),
                ));
            }
        }
    }
    let sources: Vec<(String, Element)> = menu
        .children_with_role("AXMenuItem")
        .into_iter()
        .map(|e| (e.title(), e))
        .filter(|(title, e)| !title.is_empty() && !menus::has_submenu(e))
        .collect();
    let mut hits: Vec<&(String, Element)> = sources.iter().filter(|(t, _)| *t == leaf).collect();
    if hits.is_empty() {
        let starts = [format!("{leaf} ("), format!("{leaf} →")];
        hits = sources
            .iter()
            .filter(|(t, _)| starts.iter().any(|s| t.starts_with(s)))
            .collect();
    }
    let [(chosen, item)] = hits.as_slice() else {
        let offered: Vec<&str> = sources.iter().map(|(t, _)| t.as_str()).collect();
        root.perform("AXCancel");
        return Err(fail(
            if hits.is_empty() {
                "source_not_found"
            } else {
                "source_ambiguous"
            },
            format!(
                "'{leaf}' matches {} entries; give the exact title. Offered: {}",
                hits.len(),
                offered.join(", ")
            ),
        ));
    };
    item.press();
    pause(500);
    let after = popup.value();
    let verified = is_sidechain_shown(&after, chosen, &leaf);
    out.insert("chosen".into(), chosen.as_str().into());
    out.insert("sidechain_after".into(), after.into());
    Ok(if verified { ok(out) } else { unverified(out) })
}

/// The pop-up shows the short form: "My Song (Drums) (Audio 6)" gives "Audio 6".
fn is_sidechain_shown(after: &str, chosen: &str, leaf: &str) -> bool {
    !after.is_empty()
        && (after == chosen
            || chosen.ends_with(&format!("({after})"))
            || chosen.starts_with(&format!("{after} "))
            || after == leaf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_chain_is_shown_in_short() {
        assert!(is_sidechain_shown(
            "Audio 6",
            "My Song (Drums) (Audio 6)",
            "My Song (Drums)"
        ));
        assert!(is_sidechain_shown("Bus 3", "Bus 3 → Room", "Bus 3"));
        assert!(!is_sidechain_shown("Internal", "Bus 3", "Bus 3"));
    }
}
