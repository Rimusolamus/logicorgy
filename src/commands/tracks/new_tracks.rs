//! new_tracks: Logic's New Track sheet, filled and read back.

use crate::logic::controls::{press_named_button, set_checkbox};
use crate::logic::dialogs::dialog_reply;
use crate::logic::focus::{open_dialog_by_menu, reshow_panel};
use crate::logic::targets::shown_track_names;
use crate::logic::{app, dialogs, tracks};
use crate::macos::ax::Element;
use crate::macos::search::{descendant, find_by_title, find_described, is_on};
use crate::macos::system::{pause, wait_for};
use crate::shared::reply::{
    base, fail, hinted, needs_confirmation, ok, put, Object, Outcome, Reply,
};
use crate::shared::{params, text};

struct TrackType {
    key: &'static str,
    prefix: &'static str,
    kinds: &'static [&'static str],
}

const TYPES: [TrackType; 4] = [
    TrackType {
        key: "audio",
        prefix: "Audio",
        kinds: &["Mic or Line", "Guitar or Bass"],
    },
    TrackType {
        key: "midi",
        prefix: "MIDI",
        kinds: &["Software Instrument", "External MIDI"],
    },
    TrackType {
        key: "pattern",
        prefix: "Pattern",
        kinds: &["Software Instrument", "External MIDI"],
    },
    TrackType {
        key: "session_player",
        prefix: "Session Player",
        kinds: &["Drummer", "Bass Player", "Keyboard Player"],
    },
];

fn track_type(wanted: &str) -> Option<&'static TrackType> {
    let wanted = wanted.to_lowercase().replace(' ', "_");
    let key = match wanted.as_str() {
        "instrument" | "software_instrument" => "midi",
        "drummer" | "session" => "session_player",
        other => other,
    };
    TYPES.iter().find(|t| t.key == key)
}

struct Request {
    track_type: &'static TrackType,
    kind: Option<&'static str>,
    count: usize,
    open_library: bool,
    default_patch: Option<bool>,
}

impl Request {
    fn read(p: &Object) -> Outcome<Request> {
        let Some(track_type) = track_type(&params::text(p, &["type"])) else {
            return Err(fail("invalid_params", "new_tracks requires type: audio | midi (software instrument) | pattern | session_player; optional kind ('Software Instrument' | 'External MIDI' | 'Drummer' | 'Bass Player' | 'Keyboard Player' | 'Mic or Line' | 'Guitar or Bass'), count (1..16), open_library (default false), load_default_patch; confirmed: true"));
        };
        let wanted = params::text(p, &["kind"]);
        let kind = if !wanted.is_empty() {
            let found = track_type
                .kinds
                .iter()
                .find(|k| text::canon(k) == text::canon(&wanted));
            Some(*found.ok_or_else(|| {
                fail(
                    "invalid_params",
                    format!(
                        "kind for type '{}' must be one of: {}",
                        track_type.key,
                        track_type.kinds.join(" | ")
                    ),
                )
            })?)
        } else if ["midi", "pattern"].contains(&track_type.key) {
            // Without a kind the sheet keeps Logic's LAST choice; a software instrument is what one expects of a MIDI track.
            Some("Software Instrument")
        } else {
            None
        };
        let count = match params::int(p, &["count"]) {
            None if !p.contains_key("count") => 1,
            Some(n @ 1..=16) => n as usize,
            _ => {
                return Err(fail(
                    "invalid_params",
                    "count must be an integer from 1 to 16",
                ))
            }
        };
        if !params::confirmed(p) {
            return Err(needs_confirmation(
                "new_tracks creates tracks in the project: call again with confirmed: true",
            ));
        }
        Ok(Request {
            track_type,
            kind,
            count,
            open_library: params::boolean(p, &["open_library"]).unwrap_or(false), // an open Library slows everything down
            default_patch: params::boolean(p, &["load_default_patch"]),
        })
    }
}

pub fn new_tracks_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let request = Request::read(p)?;
    let mut hidden = None;
    let result = create(app, main, &request, &mut hidden);
    reshow_panel(hidden.as_deref(), main);
    result
}

fn new_track_sheet(app: &Element) -> Option<Element> {
    dialogs::sheets(app)
        .into_iter()
        .find(|s| s.description() == "New Track")
}

fn create(
    app: &Element,
    main: &Element,
    request: &Request,
    hidden: &mut Option<String>,
) -> Outcome {
    let before = shown_track_names(app, main);
    // The sheet of a new project is taken as it is: its Cancel would close the whole new project.
    let existing = new_track_sheet(app);
    let of_new_project = existing.is_some();
    let sheet = match existing {
        Some(sheet) => sheet,
        None => {
            if let Some(refusal) = dialogs::open_dialog_refusal(app, "new_tracks") {
                return Err(refusal);
            }
            let (sheet, panel, why) =
                open_dialog_by_menu(app, main, &["Track", "New Tracks…"], &|| {
                    new_track_sheet(app)
                });
            *hidden = panel;
            if let Some(why) = why {
                return Err(fail("menu_failed", why));
            }
            match (sheet, dialogs::alert(app)) {
                (Some(sheet), _) => sheet,
                (None, Some(alert)) => {
                    return Ok(dialog_reply(
                        &alert,
                        "new_tracks",
                        "logic_dialog_open",
                        None,
                    ))
                }
                (None, None) => {
                    return Err(fail(
                        "dialog_not_found",
                        "the New Track sheet did not appear within 3 s (look at the screen)",
                    ))
                }
            }
        }
    };
    let options = fill_sheet(&sheet, request)
        .map_err(|(code, hint)| cancelled(&sheet, of_new_project, code, &hint))?;

    let mut o = base("new_tracks");
    put(&mut o, "type", request.track_type.prefix);
    put(
        &mut o,
        "kind",
        request.kind.unwrap_or("(as shown in the sheet)"),
    );
    put(&mut o, "count", request.count);
    put(&mut o, "options", options);
    put(&mut o, "tracks_before", before.len());
    if wait_for(40, 150, || new_track_sheet(app).is_none().then_some(())).is_none() {
        if !of_new_project {
            press_named_button(&sheet, &["Cancel"]);
        }
        pause(400);
        put(&mut o, "tracks_after", shown_track_names(app, main).len());
        return Ok(hinted(o, "the sheet did not close after Create: it was cancelled. Compare tracks_before / tracks_after."));
    }
    let wanted = before.len() + request.count;
    let mut after = before.clone();
    for _ in 0..40 {
        pause(200);
        if let Some(alert) = dialogs::alert(app) {
            put(&mut o, "dialog", dialogs::describe_dialog(&alert));
            put(&mut o, "error", "logic_dialog_open");
            return Ok(hinted(o, "Logic asks a question after Create (missing sounds?): read it and answer with `dialog`; it is never answered automatically."));
        }
        after = shown_track_names(app, main);
        if after.len() >= wanted {
            break;
        }
    }
    let created = created_names(&before, &after);
    put(&mut o, "tracks_after", after.len());
    // Logic selects what it has just created. Two tracks can share a name, so the place is only given for a SELECTED track
    // that has the name of a created one.
    let place = tracks::track_headers(main)
        .into_iter()
        .find(|h| h.element.flag("AXSelected") == Some(true) && created.contains(&h.name));
    if let Some(header) = place {
        put(&mut o, "created_track_index", header.index);
    }
    put(&mut o, "created", created);
    if after.len() == wanted {
        Ok(ok(o))
    } else {
        Ok(hinted(
            o,
            format!(
                "the track list did not grow by {}: look at the screen (a sheet may still be open)",
                request.count
            ),
        ))
    }
}

fn created_names(before: &[String], after: &[String]) -> Vec<String> {
    let mut remaining: Vec<&str> = before.iter().map(|l| tracks::track_name(l)).collect();
    let mut created = Vec::new();
    for name in after.iter().map(|l| tracks::track_name(l)) {
        match remaining.iter().position(|r| *r == name) {
            Some(i) => {
                remaining.remove(i);
            }
            None => created.push(name.to_string()),
        }
    }
    created
}

fn cancelled(sheet: &Element, of_new_project: bool, code: &str, hint: &str) -> Reply {
    if of_new_project {
        return fail(code, format!("{hint}. The New Track sheet of the new project is left open (Cancel would close the project): call new_tracks again with another type or kind, or answer it with dialog."));
    }
    press_named_button(sheet, &["Cancel"]);
    pause(400);
    fail(
        code,
        format!("{hint}. The sheet was cancelled: nothing created."),
    )
}

type Problem = (&'static str, String);

fn fill_sheet(sheet: &Element, request: &Request) -> Result<Object, Problem> {
    let prefix = request.track_type.prefix;
    let type_group = || {
        descendant(sheet, 5, |e| {
            let [role, description] = e.texts(["AXRole", "AXDescription"]);
            role == "AXGroup"
                && description
                    .strip_prefix(prefix)
                    .is_some_and(|d| d.starts_with(','))
        })
    };
    let type_is_selected = || type_group().is_some_and(|g| g.description().ends_with(", selected"));
    let group = type_group().ok_or_else(|| {
        (
            "control_not_found",
            format!("the '{prefix}' track type was not found in the sheet"),
        )
    })?;
    if !group.description().ends_with(", selected") {
        group.press();
        wait_for(10, 50, || type_is_selected().then_some(()));
        if !type_is_selected() {
            return Err((
                "not_selected",
                format!("the '{prefix}' track type did not read back as selected"),
            ));
        }
    }
    if let Some(kind) = request.kind {
        let radio = || type_group().and_then(|g| find_described(&g, 3, "AXRadioButton", kind));
        let is_chosen = || radio().is_some_and(|r| is_on(&r));
        let shown = radio().ok_or_else(|| {
            (
                "control_not_found",
                format!("'{kind}' was not found under '{prefix}'"),
            )
        })?;
        if !is_on(&shown) {
            shown.press();
            wait_for(8, 50, || is_chosen().then_some(()));
        }
        if !is_chosen() {
            return Err((
                "not_selected",
                format!("'{kind}' did not read back as selected"),
            ));
        }
    }
    let count = request.count.to_string();
    let field = find_described(sheet, 4, "AXTextField", "Number of tracks to create").ok_or((
        "control_not_found",
        "the 'Number of tracks to create' field was not found".to_string(),
    ))?;
    if field.value() != count {
        field.set_text("AXValue", &count);
        wait_for(6, 50, || (field.value() == count).then_some(()));
    }
    if field.value() != count {
        return Err((
            "field_not_written",
            format!("the number of tracks did not read back as {count}"),
        ));
    }
    let options = set_details(sheet, request)?;
    if !press_named_button(sheet, &["Create"]) {
        return Err((
            "control_not_found",
            "the Create button was not found".into(),
        ));
    }
    Ok(options)
}

/// "Open Library" is ticked by default for an instrument and only exists with the Details triangle open. Logic 13 calls it
/// "Open Browser", and "Load Default Patch" became a menu there.
fn set_details(sheet: &Element, request: &Request) -> Result<Object, Problem> {
    const LIBRARY: [&str; 2] = ["Open Library", "Open Browser"];
    const PATCH: &str = "Load Default Patch";
    let checkbox =
        |titles: &[&str]| find_by_title(sheet, 6, "AXCheckBox", &|t| titles.contains(&t));
    let triangle = descendant(sheet, 4, |e| e.role() == "AXDisclosureTriangle");
    if let Some(closed) = triangle.filter(|t| !is_on(t)) {
        closed.press(); // left open: Logic remembers it, without effect on the project
        wait_for(10, 50, || checkbox(&LIBRARY));
    }
    let mut options = Object::new();
    for (title, titles, wanted) in [
        (LIBRARY[0], LIBRARY.as_slice(), Some(request.open_library)),
        (PATCH, &[PATCH], request.default_patch),
    ] {
        let Some(wanted) = wanted else { continue };
        let is_library = title == LIBRARY[0];
        let Some(found) = checkbox(titles) else {
            if !is_library && app::is_version_13_or_later() {
                put(
                    &mut options,
                    title,
                    "not a checkbox in Logic 13 (Default Patch menu left as is)",
                );
            } else if is_library && request.kind == Some("External MIDI") && !wanted {
                put(&mut options, title, "not offered for External MIDI");
            } else if is_library || wanted {
                // A missing safety box must not let the setting Logic remembers through.
                return Err((
                    "option_not_found",
                    format!("the '{title}' checkbox was not found in the Details of the sheet"),
                ));
            }
            continue;
        };
        if !set_checkbox(&found, wanted) {
            return Err((
                "option_not_written",
                format!("the '{title}' checkbox did not read back as requested"),
            ));
        }
        put(&mut options, title, is_on(&found));
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_tracks_are_told_from_the_others() {
        let labels = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let before = labels(&["Track 1 “Audio 1”", "Track 2 “Bass”"]);
        let after = labels(&[
            "Track 1 “Audio 1”",
            "Track 2 “Audio 1”",
            "Track 3 “Audio 2”",
            "Track 4 “Bass”",
        ]);
        assert_eq!(created_names(&before, &after), ["Audio 1", "Audio 2"]);
    }

    #[test]
    fn types_have_other_names() {
        assert_eq!(track_type("Software Instrument").unwrap().key, "midi");
        assert_eq!(track_type("drummer").unwrap().key, "session_player");
        assert!(track_type("video").is_none());
    }
}
