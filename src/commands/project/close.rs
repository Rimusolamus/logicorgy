use crate::logic::app::open_projects;
use crate::logic::menu_bar::disabled_or;
use crate::logic::{app, controls, dialogs, file_panel, menu_bar};
use crate::macos::ax::Element;
use crate::macos::presence::user_is_busy;
use crate::macos::search;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, ok, unverified, Object, Outcome};
use serde_json::{json, Value};

/// Closing demands the NAME of the project: never "the one in front" by default. Logic shows the name with or without
/// ".logicx": both mean the same project.
fn names_project(name: &str, current: &str) -> bool {
    !name.is_empty()
        && (file_panel::same_filename(name, current) || file_panel::same_filename(current, name))
}

pub fn close_project(app: &Element, main: &Element, params: &Object, mut o: Object) -> Outcome {
    let current = app::project_name(main);
    if !names_project(&params::text(params, &["name"]), &current) {
        return Err(fail("name_required", format!("project close needs name: '{current}' (the current project), exactly. To close another open project, switch to it first")));
    }
    let unsaved = params::text(params, &["unsaved"]).to_lowercase();
    if !["", "save", "discard"].contains(&unsaved.as_str()) {
        return Err(fail(
            "invalid_params",
            "unsaved must be 'save' or 'discard' (leave it out to get Logic's question back)",
        ));
    }
    if user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: the menu was not opened, nothing closed",
        ));
    }
    if dialogs::alert(app).is_none() {
        if let Some(why) = menu_bar::press_bar_item_fresh(app, &["File", "Close Project"], false) {
            return Err(fail(
                "menu_failed",
                disabled_or(why, "File > Close Project"),
            ));
        }
    }
    let is_open = || open_projects().contains(&current);
    for _ in 0..40 {
        pause(150);
        if !is_open() {
            break;
        }
        let Some(dialog) = dialogs::alert(app).or_else(|| dialogs::current_dialog(app, "")) else {
            continue;
        };
        // The only question answered in advance is "save before closing?", only when "unsaved" says so, and only when it
        // names THIS project: another open project may be asking for itself.
        let titles: Vec<String> =
            search::descendants(&dialog, 6, |e: &Element| e.role() == "AXButton")
                .iter()
                .map(Element::title)
                .collect();
        let dont = titles.iter().find(|t| t.starts_with("Don"));
        let described = dialogs::describe_dialog(&dialog);
        let texts: Vec<&str> = described
            .get("texts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let save_question = dont.filter(|_| titles.iter().any(|t| t == "Save"));
        let Some(dont) =
            save_question.filter(|_| !unsaved.is_empty() && texts.join(" ").contains(&current))
        else {
            let hint = if save_question.is_some() {
                "the project has unsaved changes: answer with dialog, or call again with unsaved: 'save' | 'discard'"
            } else {
                "Logic asks something: read it and answer with dialog"
            };
            return Ok(unverified(merged(
                &o,
                json!({"dialog": described, "error": "logic_dialog_open", "hint": hint}),
            )));
        };
        let saving = unsaved == "save";
        controls::press_named_button(&dialog, &[if saving { "Save" } else { dont.as_str() }]);
        o.insert(
            "unsaved_changes".into(),
            if saving { "saved" } else { "discarded" }.into(),
        );
        pause(600);
    }
    for _ in 0..20 {
        if !is_open() {
            break;
        }
        pause(200);
    }
    let after = open_projects();
    let closed = !after.contains(&current);
    let o = merged(&o, json!({"open_after": after, "closed": current}));
    Ok(if closed {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": format!("'{current}' still has a window")}),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_needs_the_exact_name() {
        assert!(names_project("Song", "Song"));
        assert!(names_project("Song.logicx", "Song"));
        assert!(names_project("Song", "Song.logicx"));
        for wrong in ["", "song", "Son", ".logicx"] {
            assert!(!names_project(wrong, "Song"), "{wrong}");
        }
        assert!(!names_project("", ""));
    }
}
