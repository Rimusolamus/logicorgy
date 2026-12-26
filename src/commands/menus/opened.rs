use crate::commands::menus::bar::NOT_VERIFIED_NOTE;
use crate::logic::dialogs::ui_changes;
use crate::logic::menu_risk::{
    is_destructive, joined_path, menu_risk, never_pressed, MenuOrigin, MenuRisk,
};
use crate::logic::menus::OpenMenuOutcome;
use crate::macos::ax::Element;
use crate::macos::system::pause;
use crate::shared::reply::{fail, ok, Object, Outcome, Reply};

pub fn finish_open_menu(
    outcome: OpenMenuOutcome,
    mut base: Object,
    app: &Element,
    before: &[String],
    sheets_before: usize,
    path: &[String],
) -> Outcome {
    match outcome {
        OpenMenuOutcome::Failure(code, hint) => return Err(fail(&code, hint)),
        OpenMenuOutcome::Listed(entries) => {
            base.insert("count".into(), entries.len().into());
            base.insert("entries".into(), entries.into());
            base.insert("path".into(), joined_path(path).into());
        }
        OpenMenuOutcome::Pressed(actual) => {
            pause(700);
            base.insert("pressed".into(), joined_path(&actual).into());
            base.extend(ui_changes(app, before, sheets_before));
            if is_destructive(&actual) {
                base.insert("risk".into(), "destructive".into());
            }
            base.insert("verified".into(), false.into());
            base.insert("note".into(), NOT_VERIFIED_NOTE.into());
        }
    }
    Ok(ok(base))
}

pub fn forbidden_up_front(path: &[String], origin: &MenuOrigin) -> Outcome<()> {
    if path.is_empty() {
        return Ok(());
    }
    match menu_risk(path, origin) {
        MenuRisk::Forbidden(why) => Err(fail("forbidden_item", never_pressed(path, &why))),
        _ => Ok(()),
    }
}

pub fn is_menu_button(e: &Element) -> bool {
    e.role() == "AXMenuButton"
}

pub fn index_out_of_range(count: usize) -> Reply {
    fail(
        "invalid_params",
        format!("index out of range (0..{})", count as i64 - 1),
    )
}
