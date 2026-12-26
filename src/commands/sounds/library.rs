//! Browses Logic's Library, a browser in columns: categories, subcategories, then patches. Choosing a category only shows
//! the next column; choosing a PATCH loads it on the selected track and replaces its plug-ins. Folders are entered freely,
//! a patch is never touched without load: true and confirmed: true.

use crate::commands::call::{Blocked, Session, PATIENCE};
use crate::commands::sounds::disk_scan::{library_disk_scan, save_library_inventory};
use crate::commands::sounds::library13;
use crate::commands::transport::panel;
use crate::logic::tracks::selected_headers;
use crate::logic::{app, dialogs};
use crate::macos::ax::Element;
use crate::macos::search;
use crate::macos::system::pause;
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use crate::shared::text::folders_of;
use serde_json::{json, Value};

pub struct LibraryColumn {
    pub list: Element,
    pub rows: Vec<Element>,
}

impl LibraryColumn {
    fn names(&self) -> Vec<String> {
        self.rows.iter().map(Element::value).collect()
    }

    fn row(&self, name: &str) -> Option<&Element> {
        self.rows.iter().find(|r| r.value() == name)
    }
}

fn library_browser(main: &Element) -> Option<Element> {
    search::descendant(main, 10, |e: &Element| e.is("AXBrowser", "Library"))
}

fn library_columns(browser: &Element) -> Vec<LibraryColumn> {
    browser
        .children_with_role("AXScrollArea")
        .iter()
        .flat_map(|outer| outer.children_with_role("AXScrollArea"))
        .filter_map(|inner| {
            let list = inner.child_with_role("AXList")?;
            let rows = list.children_with_role("AXStaticText");
            Some(LibraryColumn { list, rows })
        })
        .collect()
}

/// A folder's help speaks of a category; anything else is something to load.
fn is_folder(row: &Element) -> bool {
    let help = row.help().to_lowercase();
    help.contains("category") || help.contains("folder")
}

fn described(row: &Element) -> Value {
    json!({"name": row.value(), "kind": if is_folder(row) { "folder" } else { "patch" }})
}

fn selected_name(column: &LibraryColumn) -> Option<String> {
    let name = column.list.elements("AXSelectedChildren").first()?.value();
    (!name.is_empty()).then_some(name)
}

fn library_describe(browser: &Element) -> Vec<Object> {
    const LIMIT: usize = 400;
    library_columns(browser)
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let items: Vec<Value> = column.rows.iter().take(LIMIT).map(described).collect();
            let mut o =
                object(json!({"column": index, "count": column.rows.len(), "items": items}));
            if let Some(selected) = selected_name(column) {
                o.insert("selected".into(), selected.into());
            }
            if column.rows.len() > LIMIT {
                o.insert("truncated".into(), true.into());
            }
            o
        })
        .collect()
}

fn library_enter(browser: &Element, index: usize, name: &str) -> bool {
    let columns = library_columns(browser);
    let Some(column) = columns.get(index) else {
        return false;
    };
    let Some(row) = column.row(name).filter(|r| is_folder(r)) else {
        return false;
    };
    let next = columns.get(index + 1);
    if next.is_some() && selected_name(column).as_deref() == Some(name) {
        return true;
    }
    let before = next.map(LibraryColumn::names).unwrap_or_default();
    column
        .list
        .set_elements("AXSelectedChildren", std::slice::from_ref(row));
    let is_chosen = |columns: &[LibraryColumn]| {
        columns.get(index).and_then(selected_name).as_deref() == Some(name)
    };
    for _ in 0..20 {
        pause(100);
        let now = library_columns(browser);
        if !is_chosen(&now) {
            continue;
        }
        if let Some(next) = now.get(index + 1) {
            if !next.rows.is_empty() && (before.is_empty() || next.names() != before) {
                return true;
            }
        }
    }
    is_chosen(&library_columns(browser))
}

fn open_path(browser: &Element) -> String {
    let names: Vec<String> = library_columns(browser)
        .iter()
        .filter_map(selected_name)
        .collect();
    names.join("/")
}

fn show_panel(main: &Element, on: bool) -> Outcome {
    panel::panel_command(main, &object(json!({"name": "Library", "on": on})))
}

fn scan_mode(params: &Object) -> Outcome<Option<String>> {
    if !params.contains_key("scan") && !params.contains_key("mode") {
        return Ok(None);
    }
    let scan = params::text(params, &["scan", "mode"]).to_lowercase();
    match scan.as_str() {
        "panel" | "ax" | "true" => Ok(Some("panel".into())),
        "disk" | "both" => Ok(Some(scan)),
        _ => Err(fail("invalid_params", "library scan: 'panel' (what the Library shows) | 'disk' (patch files on this Mac) | 'both'")),
    }
}

pub fn library_command(params: &Object) -> Outcome {
    let scan = scan_mode(params)?;
    if scan.as_deref() == Some("disk") {
        return Ok(ok(merged(
            &library_disk_scan(params),
            json!({"tool": "logic", "command": "library", "scan": "disk"}),
        )));
    }
    let Session { app, main } = Session::open("library", Blocked::ByDialog, PATIENCE)?;
    let raw_path = params::text(params, &["path", "resolve"])
        .trim()
        .to_string();
    let segments = folders_of(&raw_path);
    let wants_load = params::boolean(params, &["load"]) == Some(true);
    if wants_load {
        if segments.is_empty() {
            return Err(fail(
                "invalid_params",
                "library load: true needs path: 'Category/…/Patch name'",
            ));
        }
        if !params::confirmed(params) {
            return Err(fail("confirmation_required", "loading a patch REPLACES the instrument and plug-ins of the selected track: call again with confirmed: true"));
        }
    }
    if app::is_version_13_or_later() {
        return library13::library13_command(
            &app,
            &main,
            params,
            &segments,
            wants_load,
            scan.as_deref(),
        );
    }

    let mut browser = library_browser(&main);
    let mut opened_by_us = false;
    let wait_browser = || {
        (0..20).find_map(|_| {
            pause(100);
            library_browser(&main)
        })
    };
    if browser.is_none() {
        let shown = show_panel(&main, true)?;
        if shown.is_error {
            return Ok(shown);
        }
        browser = wait_browser();
        opened_by_us = browser.is_some();
    }
    // A running search replaces the browser by its results: it is cleared (nothing is loaded).
    let mut search_cleared = false;
    if browser.is_none() {
        let search = search::descendant(&main, 10, |e: &Element| {
            let [subrole, help] = e.texts(["AXSubrole", "AXHelp"]);
            subrole == "AXSearchField" && help.contains("patches and presets")
        });
        if let Some(search) = search.filter(|s| !s.value().is_empty()) {
            search.set_text("AXValue", "");
            search.perform("AXConfirm");
            browser = wait_browser();
            search_cleared = browser.is_some();
        }
    }
    let Some(browser) = browser else {
        if opened_by_us {
            let _ = show_panel(&main, false);
        }
        if selected_headers(&main).is_empty() {
            return Err(fail("no_track_selected", "the Library is empty while no track is selected: select one with track_select (the Library lists what fits the selected track)"));
        }
        return Err(fail(
            "library_unavailable",
            "the Library browser was not found in the main window, even after showing the Library",
        ));
    };
    let mut o = object(json!({"tool": "logic", "command": "library"}));
    if opened_by_us {
        o.insert(
            "panel_note".into(),
            "the Library was hidden: it was shown for this call and hidden again".into(),
        );
    }
    if search_cleared {
        o.insert(
            "search_note".into(),
            "a search was active in the Library: it was cleared to show the folders".into(),
        );
    }
    let filter = search::descendant(&main, 10, |e: &Element| {
        let [role, help] = e.texts(["AXRole", "AXHelp"]);
        role == "AXPopUpButton" && help.starts_with("Filter pop-up menu")
    });
    if let Some(filter) = filter {
        o.insert("filter".into(), filter.value().into());
    }
    let mut question_open = false;
    let result = if let Some(mode) = &scan {
        let mut found = library_panel_scan(&browser, params);
        if mode == "both" {
            found.insert("disk".into(), library_disk_scan(params).into());
        }
        o.extend(found);
        o.insert("scan".into(), mode.as_str().into());
        Ok(ok(o))
    } else if segments.is_empty() {
        let columns = library_describe(&browser);
        Ok(if columns.is_empty() {
            unverified(merged(
                &o,
                json!({"hint": "the Library shows no column: select a track first (the Library lists what fits the selected track)"}),
            ))
        } else {
            ok(merged(
                &o,
                json!({"path": open_path(&browser), "columns": columns,
                    "note": "read only. library {path: 'Category/Subcategory'} opens a folder; a patch is only loaded with load: true and confirmed: true"}),
            ))
        })
    } else {
        let request = Request {
            raw_path: &raw_path,
            segments: &segments,
            wants_load,
        };
        follow_path(&app, &main, &browser, &request, o, &mut question_open)
    };
    // With a question of Logic open, nothing more is touched.
    if opened_by_us && !question_open {
        let _ = show_panel(&main, false);
    }
    result
}

struct Request<'a> {
    raw_path: &'a str,
    segments: &'a [String],
    wants_load: bool,
}

fn follow_path(
    app: &Element,
    main: &Element,
    browser: &Element,
    request: &Request,
    mut o: Object,
    question_open: &mut bool,
) -> Outcome {
    let segments = request.segments;
    o.insert("requested".into(), segments.join("/").into());
    for (depth, name) in segments.iter().enumerate() {
        let columns = library_columns(browser);
        let above = segments[..depth].join("/");
        let Some(column) = columns.get(depth) else {
            return Err(fail(
                "path_not_found",
                format!("'{above}' has nothing below it: '{name}' cannot be reached"),
            ));
        };
        let Some(row) = column.row(name) else {
            let place = if depth == 0 {
                "the first column".into()
            } else {
                format!("'{above}'")
            };
            return Err(fail(
                "path_not_found",
                format!("no '{name}' in {place}. {}", near(&column.names(), name)),
            ));
        };
        let is_last = depth + 1 == segments.len();
        if is_folder(row) {
            if !library_enter(browser, depth, name) {
                return Ok(unverified(merged(
                    &o,
                    json!({"hint": format!("the folder '{name}' did not open in the Library"), "path": open_path(browser)}),
                )));
            }
            if !is_last {
                continue;
            }
            if request.wants_load {
                return Err(fail(
                    "not_a_patch",
                    format!(
                        "'{}' is a folder, not a patch: nothing loaded",
                        request.raw_path
                    ),
                ));
            }
            let contents: Vec<Value> = library_columns(browser)
                .get(depth + 1)
                .map(|c| c.rows.iter().map(described).collect())
                .unwrap_or_default();
            return Ok(ok(merged(
                &o,
                json!({"kind": "folder", "exists": true, "path": open_path(browser), "count": contents.len(), "contents": contents}),
            )));
        }
        if !is_last {
            return Err(fail(
                "path_not_found",
                format!("'{name}' is a patch, not a folder: nothing is below it"),
            ));
        }
        if !request.wants_load {
            return Ok(ok(merged(
                &o,
                json!({"kind": "patch", "exists": true, "loadable": true, "loaded": false,
                    "note": "the patch exists; it was not selected (selecting it would load it). Add load: true and confirmed: true to load it on the selected track"}),
            )));
        }
        let selected = selected_headers(main);
        let [target] = selected.as_slice() else {
            return Err(fail("selection_not_single", format!("{} tracks are selected: select exactly one (track_select) before loading a patch", selected.len())));
        };
        column
            .list
            .set_elements("AXSelectedChildren", std::slice::from_ref(row));
        let mut chosen = false;
        for _ in 0..30 {
            pause(150);
            if let Some(alert) = dialogs::alert(app) {
                *question_open = true;
                let mut r = dialogs::describe_dialog(&alert);
                r.extend(o);
                return Ok(unverified(merged(
                    &r,
                    json!({"error": "logic_dialog_open", "hint": "Logic asks something about this patch: read it and answer with dialog"}),
                )));
            }
            let now = library_columns(browser);
            if now.get(depth).and_then(selected_name).as_ref() == Some(name) {
                chosen = true;
                break;
            }
        }
        // The proof of the load is the patch's name in the Library's header, not the row just selected.
        let shown = (0..25).any(|_| {
            pause(200);
            header_shows_patch(main, name)
        });
        let loaded = chosen && shown;
        let after = selected_headers(main)
            .into_iter()
            .next()
            .map(|h| h.name)
            .unwrap_or_default();
        let o = merged(
            &o,
            json!({"kind": "patch", "loaded": loaded, "track_before": target.name, "track_after": after, "path": open_path(browser),
                "note": "the patch replaced the instrument and plug-ins of the selected track; Logic renames the track after the patch when it still had its default name"}),
        );
        return Ok(if loaded {
            ok(o)
        } else {
            unverified(merged(
                &o,
                json!({"hint": format!("the Library header does not show '{name}' after selecting it: check the track (undo {{activate: true}} names what was done)")}),
            ))
        });
    }
    Err(fail(
        "path_not_found",
        format!("'{}' could not be followed", request.raw_path),
    ))
}

fn near(names: &[String], wanted: &str) -> String {
    let wanted = wanted.to_lowercase();
    let close: Vec<&str> = names
        .iter()
        .filter(|n| {
            let n = n.to_lowercase();
            !n.is_empty() && (n.contains(&wanted) || wanted.contains(&n))
        })
        .map(String::as_str)
        .take(10)
        .collect();
    if close.is_empty() {
        let first: Vec<&str> = names.iter().map(String::as_str).take(40).collect();
        format!("It holds: {}", first.join(", "))
    } else {
        format!("Close names: {}", close.join(", "))
    }
}

fn header_shows_patch(main: &Element, name: &str) -> bool {
    search::descendant(main, 8, |e: &Element| e.is("AXGroup", "Library"))
        .and_then(|l| search::descendant(&l, 5, |e: &Element| e.role() == "AXSplitGroup"))
        .and_then(|split| split.children().into_iter().next())
        .is_some_and(|group| {
            search::descendant(&group, 2, |e: &Element| {
                e.texts(["AXRole", "AXValue"]) == ["AXStaticText", name]
            })
            .is_some()
        })
}

struct Scan<'a> {
    browser: &'a Element,
    max_folders: usize,
    limit: usize,
    folders: usize,
    patches: usize,
    truncated: bool,
    failed: Vec<String>,
    paths: Vec<String>,
}

fn below(prefix: &[String], name: &str) -> String {
    let mut parts = prefix.to_vec();
    parts.push(name.into());
    parts.join("/")
}

impl Scan<'_> {
    fn walk(&mut self, prefix: &[String]) -> Object {
        let depth = prefix.len();
        let mut node = Object::new();
        let columns = library_columns(self.browser);
        let Some(column) = columns.get(depth) else {
            return node;
        };
        let (folders, leaves): (Vec<&Element>, Vec<&Element>) =
            column.rows.iter().partition(|r| is_folder(r));
        let folders: Vec<String> = folders.into_iter().map(Element::value).collect();
        if !leaves.is_empty() {
            node.insert("patches".into(), leaves.len().into());
            self.patches += leaves.len();
            for leaf in leaves {
                if self.paths.len() < self.limit {
                    self.paths.push(below(prefix, &leaf.value()));
                } else {
                    self.truncated = true;
                }
            }
        }
        let mut sub = Object::new();
        for name in folders {
            if self.folders >= self.max_folders || depth >= 6 {
                self.truncated = true;
                break;
            }
            self.folders += 1;
            if library_enter(self.browser, depth, &name) {
                let mut inside = prefix.to_vec();
                inside.push(name.clone());
                let found = self.walk(&inside);
                sub.insert(name, found.into());
            } else {
                self.failed.push(below(prefix, &name));
            }
        }
        if !sub.is_empty() {
            node.insert("folders".into(), sub.into());
        }
        node
    }
}

/// Opens every folder, never a patch. The folder open at the start is opened again at the end.
fn library_panel_scan(browser: &Element, params: &Object) -> Object {
    let bounded = |key: &str, default: i64, low: i64, high: i64| {
        params::int(params, &[key])
            .unwrap_or(default)
            .clamp(low, high) as usize
    };
    // Folders only: a patch selected again would be loaded again.
    let original: Vec<String> = library_columns(browser)
        .iter()
        .filter_map(|c| selected_name(c).filter(|n| c.row(n).is_some_and(is_folder)))
        .collect();
    let mut scan = Scan {
        browser,
        max_folders: bounded("max_folders", 400, 1, 2000),
        limit: bounded("limit", 1500, 0, 20000),
        folders: 0,
        patches: 0,
        truncated: false,
        failed: Vec::new(),
        paths: Vec::new(),
    };
    let tree = scan.walk(&[]);
    for (depth, name) in original.iter().enumerate() {
        if !library_enter(browser, depth, name) {
            break;
        }
    }
    let mut o = object(json!({
        "source": "panel", "folders_visited": scan.folders, "patches_found": scan.patches, "tree": tree, "patch_paths": scan.paths,
        "complete": !scan.truncated && scan.failed.is_empty(),
        "note": "read by opening every folder of the Library, never a patch: nothing was loaded. The Library lists what fits the selected track and the filter",
    }));
    if scan.truncated {
        o.insert(
            "truncated".into(),
            format!(
                "stopped at max_folders {} or limit {} patch paths: raise them to read more",
                scan.max_folders, scan.limit
            )
            .into(),
        );
    }
    if !scan.failed.is_empty() {
        o.insert("folders_not_opened".into(), scan.failed.into());
    }
    if params::boolean(params, &["save"]) == Some(true) {
        let saved = save_library_inventory(&o, "library-panel.json");
        o.insert("saved_to".into(), saved.into());
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_modes() {
        let mode = |v: Value| scan_mode(&object(v));
        assert_eq!(mode(json!({})).unwrap(), None);
        assert_eq!(
            mode(json!({"scan": true})).unwrap().as_deref(),
            Some("panel")
        );
        assert_eq!(
            mode(json!({"mode": "AX"})).unwrap().as_deref(),
            Some("panel")
        );
        assert_eq!(
            mode(json!({"scan": "Both"})).unwrap().as_deref(),
            Some("both")
        );
        assert!(mode(json!({"scan": "cloud"})).is_err());
        assert!(mode(json!({"scan": false})).is_err());
    }

    #[test]
    fn close_names_come_first() {
        let names = ["Bass", "Pad"].map(String::from);
        assert_eq!(near(&names, "Sub Bass"), "Close names: Bass");
        assert_eq!(near(&names, "Organ"), "It holds: Bass, Pad");
    }
}
