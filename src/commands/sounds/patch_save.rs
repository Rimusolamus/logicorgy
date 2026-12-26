//! Keeps a track's SOUND as a patch of the user's Library, and installs the patch that comes with a template block.
//!
//! A patch is a folder "name.patch" (data.plist, #Root.cst, com.apple.musicapps.metadata.plist). One COPIED into the user's
//! folder is seen by Logic at once, without a restart.

use crate::commands::call::{Blocked, Session};
use crate::commands::tracks::select::track_select_command;
use crate::commands::transport::panel;
use crate::logic::tracks::selected_headers;
use crate::logic::{app, browser, control_bar, controls, dialogs};
use crate::macos::ax::Element;
use crate::macos::files::copy_item;
use crate::macos::presence::user_is_busy;
use crate::macos::system::pause;
use crate::macos::{input, search};
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use crate::shared::{params, places, text};
use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::propertylist;
use core_foundation::string::CFString;
use serde_json::json;
use std::path::{Path, PathBuf};

pub fn user_patch_folder() -> PathBuf {
    places::user_home().join("Music/Audio Music Apps/Patches/Instrument")
}

/// Control characters, and the invisible format characters that would disguise a name.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{AD}' | '\u{600}'..='\u{605}' | '\u{61C}' | '\u{6DD}' | '\u{70F}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}

fn patch_name_problem(name: &str) -> Option<String> {
    let problem = if name.is_empty() || name.trim() != name {
        "the patch name is empty or starts / ends with a space"
    } else if name.chars().count() > 80 {
        "the patch name is longer than 80 characters"
    } else if name.contains(['/', ':', '\\']) || name.starts_with('.') || name.contains("..") {
        "the patch name cannot contain / : \\ or '..', nor start with a dot"
    } else if name.chars().any(is_hidden) {
        "the patch name holds a control character"
    } else {
        return None;
    };
    Some(problem.into())
}

struct Seen {
    files: usize,
    bytes: u64,
    has_data: bool,
}

fn check_folder(dir: &Path, level: usize, seen: &mut Seen) -> Result<(), String> {
    let unreadable = |_| "the patch folder cannot be read".to_string();
    for entry in std::fs::read_dir(dir).map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry
            .metadata()
            .map_err(|_| "an item of the patch cannot be read".to_string())?;
        if meta.is_symlink() {
            return Err(format!("the patch holds a link ({name}): refused"));
        }
        if level > 3 {
            return Err("the patch folder is nested too deep".into());
        }
        if meta.is_dir() {
            check_folder(&entry.path(), level + 1, seen)?;
            continue;
        }
        if !meta.is_file() {
            return Err(format!(
                "the patch holds something that is not a plain file ({name})"
            ));
        }
        if name == ".DS_Store" {
            continue;
        }
        let extension = Path::new(&name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !["cst", "plist", "pst", "aupreset"].contains(&extension.as_str()) {
            return Err(format!("the patch holds a file that is not a setting ({name}): only .cst, .plist, .pst, .aupreset"));
        }
        seen.files += 1;
        seen.bytes += meta.len();
        seen.has_data |= level == 1 && name == "data.plist";
        if seen.files > 400 || seen.bytes > 20_000_000 {
            return Err("the patch is too large (more than 400 files or 20 MB)".into());
        }
    }
    Ok(())
}

/// A patch that comes with a template may be a stranger's: setting files only, nothing else.
fn patch_bundle_problem(bundle: &Path) -> Option<String> {
    if !bundle.is_dir() {
        return Some("the patch folder is missing".into());
    }
    if !std::fs::symlink_metadata(bundle).is_ok_and(|m| !m.is_symlink()) {
        return Some("the patch folder is a link".into());
    }
    let mut seen = Seen {
        files: 0,
        bytes: 0,
        has_data: false,
    };
    match check_folder(bundle, 1, &mut seen) {
        Err(problem) => Some(problem),
        Ok(()) if seen.has_data => None,
        Ok(()) => Some("the patch folder has no data.plist: it is not a Logic patch".into()),
    }
}

/// Never overwrites: a patch of that name already there stays as it is, and is the one that will be loaded.
/// Returns (installed, problem).
pub fn install_template_patch(
    name: &str,
    templates: &Path,
    destination_folder: &Path,
) -> (bool, Option<String>) {
    let refused = |problem: String| (false, Some(problem));
    if let Some(problem) = patch_name_problem(name) {
        return refused(problem);
    }
    let target = destination_folder.join(format!("{name}.patch"));
    if std::fs::symlink_metadata(&target).is_ok() {
        return (false, None);
    }
    let source = templates.join(format!("{name}.patch"));
    if !source.exists() {
        return (false, None); // nothing shipped: a factory patch
    }
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let inside = real(&source).and_then(|s| s.parent().map(PathBuf::from));
    if inside.is_none() || inside != real(templates) {
        return refused(
            "the patch of this template is not a plain folder of the templates folder".into(),
        );
    }
    if let Some(problem) = patch_bundle_problem(&source) {
        return refused(problem);
    }
    let copied = std::fs::create_dir_all(destination_folder)
        .map_err(|e| e.to_string())
        .and_then(|()| copy_item(&source, &target));
    match copied {
        Ok(()) => (true, None),
        Err(e) => refused(format!(
            "the patch could not be copied to {}: {e}",
            target.display()
        )),
    }
}

/// An AXUIElement may be used from any thread.
struct Carried(Element);

unsafe impl Send for Carried {}

/// Nothing is overwritten; the track, its regions and the project do not change.
pub fn patch_save_command(params: &Object) -> Outcome {
    let name = params::text(params, &["name", "patch"]);
    if let Some(problem) = patch_name_problem(&name) {
        return Err(fail("invalid_params", format!("{problem}. patch_save {{name: 'My Pad', index?: track list position | track_name?: 'Pad', confirmed: true}}")));
    }
    let target = user_patch_folder().join(format!("{name}.patch"));
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(fail("file_exists", format!("a patch named '{name}' already exists ({}): nothing is ever overwritten, choose another name", target.display())));
    }
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "patch_save writes a patch in the user Library: call again with confirmed: true",
        ));
    }
    let Session { app, main } = Session::open("patch_save", Blocked::ByAlert, 1.5)?;
    if user_is_busy() {
        return Err(fail(
            "user_busy",
            "the user is typing or clicking: nothing was opened, nothing saved",
        ));
    }
    let mut wanted = Object::new();
    for (from, to) in [
        ("index", "index"),
        ("number", "number"),
        ("track_name", "name"),
    ] {
        if let Some(v) = params.get(from) {
            wanted.insert(to.into(), v.clone());
        }
    }
    if !wanted.is_empty() {
        let selection = track_select_command(&app, &main, &wanted)?;
        if selection.is_error {
            return Ok(selection);
        }
    }
    let selected = selected_headers(&main);
    let [track] = selected.as_slice() else {
        return Err(fail("selection_not_single", format!("{} tracks are selected: give index or track_name so that exactly one track is saved", selected.len())));
    };
    // What opens "Save Patch as…": the Library's "Save…" button on Logic 12, an item of the Browser's "More" menu on 13.
    let is_13 = app::is_version_13_or_later();
    let mut shown_by_us = false;
    let opener = if is_13 {
        browser_save_item(&app, &main, &mut shown_by_us)
    } else {
        library_save_button(&app, &main, &mut shown_by_us)
    };
    let result = opener.and_then(|opener| save_through_panel(&app, opener, &name, &target));
    if shown_by_us {
        if is_13 {
            browser::hide_browser13(&main);
        } else {
            let _ = library_panel(&main, false);
        }
    }
    let saved = result?;
    let mut o = object(
        json!({"tool": "logic", "command": "patch_save", "track": track.name, "name": name}),
    );
    o.extend(saved);
    if !target.join("data.plist").exists() {
        return Ok(unverified(merged(
            &o,
            json!({"hint": format!("no patch was read at {} within 6 s", target.display())}),
        )));
    }
    o.insert("path".into(), target.to_string_lossy().into());
    // Logic 13 renames the track after the patch just saved: said, not undone.
    if let Some(now) = selected_headers(&main)
        .into_iter()
        .next()
        .filter(|h| h.name != track.name)
    {
        o.insert("track_after".into(), now.name.into());
        o.insert("track_note".into(), "Logic renamed the track after the saved patch (it does so when the track still had the sound's name); rename it with track_rename if needed".into());
    }
    o.insert("files".into(), count_items(&target).into());
    if let Some(needs) = needed_samples(&target.join("com.apple.musicapps.metadata.plist")) {
        o.insert("needs".into(), needs.into());
    }
    Ok(ok(o))
}

fn library_panel(main: &Element, on: bool) -> Outcome {
    panel::panel_command(main, &object(json!({"name": "Library", "on": on})))
}

/// The menu is a child of the group "soundLibrary/LocalMenuBar", not a window.
fn browser_save_item(app: &Element, main: &Element, shown_by_us: &mut bool) -> Outcome<Element> {
    let (zone, opened) = browser::show_browser13(main);
    *shown_by_us = opened;
    let found = zone.and_then(|z| browser::browser13_parts(&z).more.map(|more| (z, more)));
    let Some((zone, more)) = found else {
        return Err(fail(
            "control_not_found",
            "the Logic 13 Browser or its More (…) button was not found",
        ));
    };
    more.press();
    let menu = (0..15).find_map(|_| {
        pause(100);
        browser::browser13_parts(&zone)
            .local_menu_bar?
            .child_with_role("AXMenu")
    });
    let item = menu.as_ref().and_then(|m| {
        m.children()
            .into_iter()
            .find(|i| i.title().starts_with("Save Patch for Selected Track"))
    });
    let Some(item) = item else {
        if let Some(menu) = menu {
            menu.perform("AXCancel");
        } else if app
            .element("AXFocusedUIElement")
            .is_some_and(|e| e.role() == "AXMenuItem")
        {
            // A menu open elsewhere would capture the user's keystrokes: Escape, to Logic only.
            if let Some(pid) = app.pid() {
                input::post_key(pid, 53, None);
            }
        }
        return Err(fail(
            "control_not_found",
            "the Browser's More menu has no 'Save Patch for Selected Track…' item",
        ));
    };
    if item.flag("AXEnabled") == Some(false) {
        if let Some(menu) = menu {
            menu.perform("AXCancel");
        }
        return Err(fail("save_disabled", "'Save Patch for Selected Track…' is disabled for this track (nothing to save as a patch)"));
    }
    Ok(item)
}

fn library_save_button(app: &Element, main: &Element, shown_by_us: &mut bool) -> Outcome<Element> {
    let was_shown = control_bar::bar_control(main, "Library", &["AXCheckBox"])
        .is_some_and(|b| b.flag("AXValue") == Some(true));
    if !was_shown {
        let _ = library_panel(main, true);
        *shown_by_us = true;
    }
    let find = || {
        let main = app::main_window(app)?;
        search::descendants(&main, 8, |e: &Element| e.is("AXGroup", "Library"))
            .iter()
            .flat_map(|library| {
                search::descendants(library, 6, |e: &Element| {
                    e.texts(["AXRole", "AXTitle"]) == ["AXButton", "Save…"]
                })
            })
            .next()
    };
    let button = (0..20).find_map(|_| {
        let found = find();
        if found.is_none() {
            pause(100);
        }
        found
    });
    let Some(button) = button else {
        return Err(fail(
            "control_not_found",
            "the Save… button of the Library was not found",
        ));
    };
    if button.flag("AXEnabled") == Some(false) {
        return Err(fail(
            "save_disabled",
            "the Library's Save… button is disabled for this track (nothing to save as a patch)",
        ));
    }
    Ok(button)
}

fn name_field(panel: &Element) -> Option<Element> {
    dialogs::dialog_controls(panel)
        .into_iter()
        .find(|c| c.kind == "field" && text::canon(&c.label).starts_with("save as"))
        .map(|c| c.element)
}

/// Returns what it read of the panel, once the patch is on disk or 6 s have passed.
fn save_through_panel(
    app: &Element,
    opener: Element,
    name: &str,
    target: &Path,
) -> Outcome<Object> {
    let find_panel = || {
        let mut all = dialogs::sheets(app);
        all.extend(app.windows());
        all.into_iter()
            .find(|w| w.title().starts_with("Save Patch") && name_field(w).is_some())
    };
    // The panel is modal: the press only returns when it closes. It leaves on its own thread.
    let carried = Carried(opener);
    std::thread::spawn(move || {
        let carried = carried;
        carried.0.press();
    });
    let panel = (0..50).find_map(|_| {
        pause(100);
        find_panel()
    });
    let Some(panel) = panel else {
        return Err(
            dialogs::alert_report(app, "after_save_button", "patch_save", &Object::new())
                .unwrap_or_else(|| {
                    fail("panel_not_found", "the 'Save Patch as…' panel did not open")
                }),
        );
    };
    let give_up = |code: &str, hint: String| {
        controls::press_named_button(&panel, &["Cancel"]);
        Err(fail(code, hint))
    };
    let folder = dialogs::dialog_controls(&panel)
        .into_iter()
        .find(|c| c.kind == "popup" && text::canon(&c.label).starts_with("where"))
        .map(|c| c.value)
        .unwrap_or_default();
    if folder != "Instrument" {
        return give_up("unexpected_folder", format!("the save panel shows the folder '{folder}', not 'Instrument' (the user patches): cancelled, nothing saved"));
    }
    let Some(field) = name_field(&panel) else {
        return give_up(
            "control_not_found",
            "the name field of the panel was not found: cancelled".into(),
        );
    };
    field.set_text("AXValue", name);
    for _ in 0..6 {
        pause(50);
        if field.value() == name {
            break;
        }
    }
    let shown = field.value();
    if shown != name {
        return give_up(
            "name_not_written",
            format!("the name field reads '{shown}': cancelled, nothing saved"),
        );
    }
    if !controls::press_named_button(&panel, &["Save"]) {
        return give_up(
            "button_not_found",
            "the Save button was not found: cancelled".into(),
        );
    }
    for _ in 0..60 {
        pause(100);
        if let Some(report) = dialogs::alert_report(app, "after_save", "patch_save", &Object::new())
        {
            return Err(report);
        }
        if target.join("data.plist").exists() {
            break;
        }
    }
    Ok(object(json!({"panel_folder": folder})))
}

fn count_items(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name() != ".DS_Store")
        .map(|e| {
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            1 + if is_dir { count_items(&e.path()) } else { 0 }
        })
        .sum()
}

/// The samples this sound needs, as Logic notes them in the patch: tells which pack is missing.
fn needed_samples(plist: &Path) -> Option<Vec<String>> {
    let data = CFData::from_buffer(&std::fs::read(plist).ok()?);
    let (root, _) =
        propertylist::create_with_data(data, propertylist::kCFPropertyListImmutable).ok()?;
    let root = unsafe { CFType::wrap_under_create_rule(root) }.downcast::<CFDictionary>()?;
    let key = CFString::new("FileChecks");
    let checks = unsafe { CFType::wrap_under_get_rule(*root.find(key.as_CFTypeRef())?) }
        .downcast::<CFArray>()?;
    checks
        .iter()
        .map(|item| {
            let path = unsafe { CFType::wrap_under_get_rule(*item) }
                .downcast::<CFString>()?
                .to_string();
            let path = path.trim_end_matches('/');
            Some(path.rsplit('/').next().unwrap_or(path).to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn patch_names() {
        assert_eq!(patch_name_problem("NB Afro House Pad"), None);
        let long = "x".repeat(81);
        for bad in [
            "",
            " x",
            "x ",
            "../x",
            "a/b",
            "a:b",
            ".hidden",
            "a\\b",
            &long,
            "a\u{7}b",
            "a\u{202E}b",
        ] {
            assert!(patch_name_problem(bad).is_some(), "{bad}");
        }
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let root =
                std::env::temp_dir().join(format!("logic-mcp-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("tpl")).unwrap();
            Folder(root)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_patch(name: &str, folder: &Path, extra: &[&str], data: bool) -> PathBuf {
        let bundle = folder.join(format!("{name}.patch"));
        fs::create_dir_all(bundle.join("Kick")).unwrap();
        if data {
            fs::write(bundle.join("data.plist"), "d").unwrap();
        }
        for file in ["#Root.cst", "Kick/Kick.cst"].iter().chain(extra) {
            fs::write(bundle.join(file), "c").unwrap();
        }
        bundle
    }

    #[test]
    fn a_patch_holds_only_settings() {
        let root = Folder::new("bundle");
        let tpl = root.0.join("tpl");
        let problem = |p: PathBuf| patch_bundle_problem(&p);
        assert_eq!(problem(make_patch("Good", &tpl, &[], true)), None);
        assert!(problem(make_patch("NoData", &tpl, &[], false)).is_some());
        assert!(problem(make_patch("Script", &tpl, &["run.sh"], true)).is_some());
        assert!(
            problem(make_patch("App", &tpl, &["tool"], true)).is_some(),
            "a file without extension"
        );
        let linked = make_patch("Linked", &tpl, &[], true);
        symlink("/etc/hosts", linked.join("secret.plist")).unwrap();
        assert!(problem(linked).is_some());
        assert!(problem(tpl.join("Missing.patch")).is_some());
    }

    #[test]
    fn install_never_overwrites_and_refuses_what_is_not_a_patch() {
        let root = Folder::new("install");
        let (tpl, user) = (root.0.join("tpl"), root.0.join("user"));
        let install = |name: &str| install_template_patch(name, &tpl, &user);
        make_patch("NB Pad", &tpl, &[], true);
        assert_eq!(install("NB Pad"), (true, None));
        assert!(user.join("NB Pad.patch/Kick/Kick.cst").exists());
        let mine = user.join("NB Pad.patch/data.plist");
        fs::write(&mine, "mine").unwrap();
        assert_eq!(install("NB Pad"), (false, None));
        assert_eq!(fs::read_to_string(&mine).unwrap(), "mine");
        assert_eq!(install("Lo-Fi Funk"), (false, None));
        make_patch("NB Bad", &tpl, &["payload.command"], true);
        assert!(install("NB Bad").1.is_some());
        assert!(!user.join("NB Bad.patch").exists());
        assert!(install("../NB Pad").1.is_some());
        let outside = make_patch("Outside", &root.0, &[], true);
        symlink(outside, tpl.join("NB Link.patch")).unwrap();
        assert!(install("NB Link").1.is_some());
        assert!(!user.join("NB Link.patch").exists());
    }

    #[test]
    fn needed_samples_are_read_from_the_metadata() {
        let root = Folder::new("needs");
        let path = root.0.join("meta.plist");
        fs::write(&path, "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>FileChecks</key><array><string>/a/Kick.wav</string><string>Snare.wav</string></array></dict></plist>").unwrap();
        assert_eq!(needed_samples(&path).unwrap(), ["Kick.wav", "Snare.wav"]);
        assert_eq!(needed_samples(&root.0.join("none.plist")), None);
        assert_eq!(count_items(&make_patch("X", &root.0, &[], true)), 4);
    }
}
