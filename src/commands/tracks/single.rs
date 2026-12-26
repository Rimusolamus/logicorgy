use crate::commands::tracks::duplicate::track_duplicate;
use crate::commands::tracks::rename::track_rename;
use crate::commands::tracks::select::track_select_command;
use crate::logic::focus;
use crate::logic::tracks::{is_stack_main, selected_headers};
use crate::macos::ax::Element;
use crate::shared::params;
use crate::shared::reply::{fail, Object, Outcome};

pub fn track_command(app: &Element, main: &Element, command: &str, params: &Object) -> Outcome {
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            format!("{command} changes the project: call again with confirmed: true"),
        ));
    }
    let selection = track_select_command(app, main, params)?;
    if selection.is_error {
        return Ok(selection);
    }
    let selected = selected_headers(main);
    let rename = command == "track_rename";
    let target = selected
        .first()
        .filter(|h| selected.len() == 1 || rename && is_stack_main(&h.element));
    let Some(target) = target else {
        return Err(fail(
            "selection_not_single",
            format!("{} tracks are selected: nothing done", selected.len()),
        ));
    };
    // A bottom panel hidden to give the keyboard back to the Tracks area is shown again on every path.
    let mut hidden = None;
    let result = if rename {
        track_rename(app, main, target.index, &target.name, params, &mut hidden)
    } else {
        track_duplicate(app, main, target.index, &target.name, params, &mut hidden)
    };
    focus::reshow_panel(hidden.as_deref(), main);
    result
}
