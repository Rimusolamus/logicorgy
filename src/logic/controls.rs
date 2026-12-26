use crate::logic::{dialogs, menus};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::search::{find_by_title, is_enabled, is_on};
use crate::macos::system::pause;
use crate::shared::text;

/// Picks a pop-up's option by its exact title; the menu is closed when it is not there. `None` = done.
pub fn choose_popup(popup: &Element, option: &str, app: &Element) -> Option<String> {
    let is_chosen = || text::canon(&popup.value()) == text::canon(option);
    if is_chosen() {
        return None;
    }
    if presence::keyboard_busy(20.0) {
        return Some("the user is typing: the pop-up was not opened".into());
    }
    popup.press();
    let Some(menu) = menus::visible_menu(popup, app).or_else(|| menus::opened_menu(popup, app))
    else {
        return Some("the pop-up menu did not open".into());
    };
    let items = menus::menu_items(&menu);
    let Some(item) = menus::find_titled(&items, option)
        .filter(|i| menus::submenu_of(i).is_none() && is_enabled(i))
    else {
        let titles: Vec<String> = items
            .iter()
            .map(Element::title)
            .filter(|t| !t.is_empty())
            .take(40)
            .collect();
        menus::cancel_menu(Some(&menu), app);
        return Some(format!(
            "'{option}' is not an option of that pop-up. Options: {}",
            titles.join(" | ")
        ));
    };
    item.press();
    pause(400);
    (!is_chosen()).then(|| format!("the pop-up did not read back '{option}'"))
}

pub fn set_checkbox(checkbox: &Element, on: bool) -> bool {
    if is_enabled(checkbox) && is_on(checkbox) != on {
        checkbox.press();
        pause(250);
    }
    is_on(checkbox) == on
}

pub fn press_named_button(root: &Element, titles: &[&str]) -> bool {
    let button = find_by_title(root, 6, "AXButton", &|t| titles.contains(&t));
    if let Some(b) = &button {
        b.press();
    }
    button.is_some()
}

pub fn labelled(dialog: &Element, label: &str, kind: &str) -> Option<Element> {
    dialogs::dialog_controls(dialog)
        .into_iter()
        .find(|c| c.kind == kind && text::canon(&c.label) == text::canon(label))
        .map(|c| c.element)
}
