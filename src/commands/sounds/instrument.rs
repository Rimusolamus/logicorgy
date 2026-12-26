use crate::commands::call::{Blocked, Session};
use crate::commands::plugins::preset::first_joined;
use crate::commands::sounds::instrument13;
use crate::commands::tracks::select;
use crate::logic::front::{active_pid, FrontGuard};
use crate::logic::tracks::selected_track_names;
use crate::logic::{app, dialogs};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::search::descendant;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome};
use crate::shared::text::same;
use serde_json::json;

/// Through the search field, no key sent.
pub fn instrument_command(params: &Object) -> Outcome {
    let name = params::text(params, &["name", "patch", "preset"])
        .trim()
        .to_string();
    if name.is_empty() {
        return Err(fail(
            "invalid_params",
            "instrument needs `name` (e.g. 'Warm Synth Pad')",
        ));
    }
    let Session { app, main } = &Session::open("instrument", Blocked::ByAlert, 1.5)?;
    let mut selection = Object::new();
    for (from, to) in [
        ("index", "index"),
        ("number", "number"),
        ("track_name", "name"),
    ] {
        if let Some(v) = params.get(from) {
            selection.insert(to.into(), v.clone());
        }
    }
    if !selection.is_empty() {
        let selected = select::track_select_command(app, main, &selection)?;
        if selected.is_error {
            return Ok(selected);
        }
    }
    let track_names = || selected_track_names(main);
    let before_names = track_names();
    let [track_before] = before_names.as_slice() else {
        return Err(fail(
            if before_names.is_empty() { "no_track_selected" } else { "several_tracks_selected" },
            "instrument loads onto ONE selected track: give index (0-based, see tracks {}) or select exactly one track first",
        ));
    };
    if app::is_version_13_or_later() {
        return instrument13::instrument_browser13(app, main, &name, track_before, track_names);
    }
    let logic_pid = app.pid().unwrap_or(0);
    let mut front = FrontGuard::new(active_pid(app, logic_pid), logic_pid);
    let library = Library::open(main)?;
    let shows = |texts: &[String]| texts.iter().any(|t| same(t, &name));
    let before = header_texts(&library.pane);
    let matches = library.find(app, &name, &mut front)?;
    matches[0].set_flag("AXSelected", true);
    let mut after = Vec::new();
    wait_for(83, 60, || {
        after = header_texts(&library.pane);
        shows(&after).then_some(())
    });
    let (header_shows, header_had) = (shows(&after), shows(&before));
    // Logic gives the track the patch's name, unless it already had a chosen one.
    let mut names = track_names();
    for _ in 0..25 {
        if names.first() != Some(track_before) || same(track_before, &name) {
            break;
        }
        pause(60);
        names = track_names();
    }
    let renamed = names.first().is_some_and(|n| same(n, &name));
    // A Library header that already carried the name proves nothing alone.
    let loaded = renamed || header_shows && !header_had;
    let four = |texts: &[String]| texts[..texts.len().min(4)].to_vec();
    let mut out = object(json!({
        "tool": "logic", "requested": name, "exact_matches": matches.len(),
        "library_header_before": four(&before), "library_header_after": four(&after),
        "track_before": track_before, "track_after": names.first().cloned().unwrap_or_default(),
        "verify_source": if renamed { "track_name" } else { "library_header_patch_name" },
        "note": "loads onto the track that was SELECTED",
    }));
    if !loaded {
        let hint = if header_had {
            format!("the Library already showed '{name}' before the load and the track's name did not change: the patch may not have been loaded on this track (read it with tracks {{}} or mixer {{}})")
        } else {
            format!("'{name}' was not read back on the track nor in the Library header")
        };
        out.insert("hint".into(), hint.into());
    }
    if let Some(open) = dialogs::alert(app) {
        out.insert("dialog".into(), dialogs::describe_dialog(&open).into());
        out.insert("hint".into(), "Logic asks a question after loading (missing sounds?): read it and answer with dialog; it is never answered automatically".into());
        return Ok(unverified(out));
    }
    library.put_back();
    Ok(if loaded { ok(out) } else { unverified(out) })
}

fn search_field(main: &Element) -> Option<Element> {
    descendant(main, 9, |e| {
        e.text("AXSubrole") == "AXSearchField" && e.help().contains("patches and presets")
    })
}

fn library_button(main: &Element) -> Option<Element> {
    descendant(main, 4, |e| e.is("AXCheckBox", "Library"))
}

struct Library<'a> {
    main: &'a Element,
    field: Element,
    /// The search field's first ancestor that holds the results.
    pane: Element,
    opened_by_us: bool,
}

impl Library<'_> {
    fn open(main: &Element) -> Outcome<Library<'_>> {
        let mut field = search_field(main);
        let mut opened_by_us = false;
        if field.is_none() {
            if let Some(button) = library_button(main) {
                opened_by_us = true;
                button.press();
                field = wait_for(15, 100, || search_field(main));
            }
        }
        let field = field.ok_or_else(|| {
            fail(
                "library_unavailable",
                "the Library search field was not found (Library closed?)",
            )
        })?;
        let mut pane = field.clone();
        for _ in 0..4 {
            let Some(parent) = pane.parent() else { break };
            pane = parent;
            let results = descendant(&pane, 6, |e| {
                ["AXTable", "AXOutline"].contains(&e.role().as_str())
            });
            if results.is_some() {
                break;
            }
        }
        Ok(Library {
            main,
            field,
            pane,
            opened_by_us,
        })
    }

    fn search(&self, text: &str) {
        self.field.set_text("AXValue", text);
        self.field.perform("AXConfirm");
    }

    /// The rows of this name, at least one. The second try is made with Logic in front.
    fn find(&self, app: &Element, name: &str, front: &mut FrontGuard) -> Outcome<Vec<Element>> {
        let mut seen: Vec<String> = Vec::new();
        for attempt in 0..2 {
            if attempt == 1 {
                if presence::user_is_busy() {
                    return Err(fail("user_busy", "the user is typing or clicking: Logic was not brought to the front for the second try, nothing loaded"));
                }
                front.arm();
                app::focus(app);
                self.field.set_flag("AXFocused", true);
            }
            // The list does not always refresh when the text is replaced directly: the field is emptied first.
            self.search("");
            pause(250);
            self.search(name);
            let found = wait_for(83, 60, || {
                let rows = result_rows(&self.pane);
                seen = rows.iter().map(|r| r.1.clone()).collect();
                let hits: Vec<Element> = rows
                    .into_iter()
                    .filter(|r| same(&r.1, name))
                    .map(|r| r.0)
                    .collect();
                (!hits.is_empty()).then_some(hits)
            });
            if let Some(hits) = found {
                return Ok(hits);
            }
        }
        let results = first_joined(&seen, 30);
        Err(fail(
            "patch_not_found",
            format!("no Library result named '{name}'. Results: {results}"),
        ))
    }

    /// The Library goes back to what it was: a search left in place hides its browser. The loaded patch stays.
    fn put_back(&self) {
        if let Some(field) = search_field(self.main).filter(|f| !f.value().is_empty()) {
            field.set_text("AXValue", "");
            field.perform("AXConfirm");
            pause(150);
        }
        if self.opened_by_us {
            let button = library_button(self.main).filter(|b| b.flag("AXValue") == Some(true));
            if let Some(button) = button {
                button.press();
            }
        }
    }
}

fn header_texts(pane: &Element) -> Vec<String> {
    fn walk(e: &Element, depth: usize, out: &mut Vec<String>) {
        let [role, value] = e.texts(["AXRole", "AXValue"]);
        if role == "AXRow" {
            return;
        }
        if role == "AXStaticText" && !value.is_empty() {
            out.push(value);
        }
        if depth < 7 {
            e.children().iter().for_each(|c| walk(c, depth + 1, out));
        }
    }
    let mut out = Vec::new();
    walk(pane, 0, &mut out);
    out
}

fn result_rows(pane: &Element) -> Vec<(Element, String)> {
    fn walk(e: &Element, depth: usize, out: &mut Vec<(Element, String)>) {
        if e.role() == "AXRow" {
            let title = descendant(e, 3, |c| c.role() == "AXStaticText")
                .map(|t| t.value())
                .unwrap_or_default();
            out.push((e.clone(), title));
        } else if depth < 8 {
            e.children().iter().for_each(|c| walk(c, depth + 1, out));
        }
    }
    let mut out = Vec::new();
    walk(pane, 0, &mut out);
    out
}
