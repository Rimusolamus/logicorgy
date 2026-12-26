use crate::logic::controls::{choose_popup, labelled, press_named_button, set_checkbox};
use crate::logic::dialogs::{dialog_reply, logic_is_rendering};
use crate::logic::focus::{open_dialog_by_menu, reshow_panel};
use crate::logic::{dialogs, file_panel};
use crate::macos::ax::Element;
use crate::macos::files::{is_writable_folder, move_without_replacing, names_in, size_of};
use crate::macos::paths::{expand_tilde, standardized};
use crate::macos::search::{
    descendant, find_by_id, find_by_title, find_described, is_enabled, is_on,
};
use crate::macos::system::{pause, wait_for};
use crate::macos::{paths, search};
use crate::shared::clock::tenths;
use crate::shared::reply::{
    base, fail, hinted, needs_confirmation, ok, put, Object, Outcome, Reply,
};
use crate::shared::text::spaced;
use crate::shared::{params, places};
use std::path::{Path, PathBuf};
use std::time::Instant;

const USAGE: &str = "bounce requires path (absolute file to create, e.g. ~/Music/Bounces/song.wav; never overwrites), optional format: wave | aiff | mp3 | m4a (default from the extension, else wave), bit_depth ('16-bit' | '24-bit' | '32-bit Float'), sample_rate ('44.1 kHz' | '48 kHz'…), start_bar / end_bar (whole bars; default: what the dialog shows, i.e. the cycle), mode ('Offline' | 'Realtime'; Realtime PLAYS the song out loud), normalize ('Off' | 'On' | 'Overload Protection Only'), tail (true | false), add_to_project (default true), timeout_s (default 600); confirmed: true";

pub fn bounce_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let request = Request::read(p)?;
    let mut hidden = None;
    let result = bounce(app, main, p, &request, &mut hidden);
    reshow_panel(hidden.as_deref(), main);
    result
}

fn format_of_extension(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "wav" | "wave" => "wave",
        "aif" | "aiff" => "aiff",
        "mp3" => "mp3",
        "m4a" => "m4a",
        _ => return None,
    })
}

struct Request {
    file: PathBuf,
    format: String,
    destination: &'static str,
    start_bar: Option<i64>,
    end_bar: Option<i64>,
    timeout: f64,
    add_to_project: bool,
    /// Where Logic writes: the asked folder when it is the Desktop or when the project keeps a reference to the file;
    /// otherwise the Desktop under a unique name, then the file is moved.
    stage_dir: PathBuf,
    direct: bool,
    stage_name: String,
    stage_file: PathBuf,
}

impl Request {
    fn read(p: &Object) -> Outcome<Request> {
        let invalid = |hint: String| fail("invalid_params", hint);
        let given = params::text(p, &["path"]);
        let raw = expand_tilde(&given);
        if !raw.starts_with('/') {
            return Err(invalid(USAGE.into()));
        }
        if given.ends_with('/') || Path::new(&raw).is_dir() {
            return Err(invalid(format!("path must be the FILE to create (folder + name + extension), not a folder: {given}")));
        }
        let file = standardized(&raw);
        let part = |s: Option<&std::ffi::OsStr>| {
            s.map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let extension = part(file.extension()).to_lowercase();
        if extension.is_empty() {
            return Err(invalid(
                "path must end with an extension: .wav, .aif, .mp3 or .m4a".into(),
            ));
        }
        let format = match params::text(p, &["format"]).to_lowercase().as_str() {
            "" => format_of_extension(&extension)
                .unwrap_or("wave")
                .to_string(),
            "wav" => "wave".into(),
            "aif" => "aiff".into(),
            other => other.to_string(),
        };
        let (written_extension, destination) = match format.as_str() {
            "wave" => ("wav", "Uncompressed"),
            "aiff" => ("aif", "Uncompressed"),
            "mp3" => ("mp3", "MP3"),
            "m4a" => ("m4a", "M4A"),
            _ => return Err(invalid("format must be wave | aiff | mp3 | m4a".into())),
        };
        if format_of_extension(&extension) != Some(format.as_str()) {
            return Err(invalid(format!("the extension '.{extension}' does not match format '{format}' (expected .{written_extension})")));
        }
        let folder = file.parent().unwrap_or(Path::new("/")).to_path_buf();
        if !is_writable_folder(&folder) {
            return Err(invalid(format!(
                "the destination folder does not exist or is not writable: {}",
                folder.display()
            )));
        }
        if file.exists() {
            return Err(fail(
                "file_exists",
                format!(
                    "{} already exists: this command never overwrites a file. Choose another name.",
                    file.display()
                ),
            ));
        }
        let bar = |key: &str| match params::int(p, &[key]) {
            None if !p.contains_key(key) => Ok(None),
            Some(v @ 1..=9999) => Ok(Some(v)),
            _ => Err(fail(
                "invalid_params",
                format!("{key} must be a whole bar from 1 to 9999"),
            )),
        };
        let (start_bar, end_bar) = (bar("start_bar")?, bar("end_bar")?);
        if start_bar.zip(end_bar).is_some_and(|(s, e)| e <= s) {
            return Err(invalid("end_bar must be greater than start_bar".into()));
        }
        let timeout = match params::double(p, &["timeout_s"]) {
            None if !p.contains_key("timeout_s") => 600.0,
            Some(t) if (10.0..=3600.0).contains(&t) => t,
            _ => return Err(invalid("timeout_s must be between 10 and 3600".into())),
        };
        let add_to_project = params::boolean(p, &["add_to_project"]).unwrap_or(true);
        let desktop = standardized(&places::desktop().to_string_lossy());
        let direct = add_to_project || folder == desktop;
        let stage_dir = if direct { folder } else { desktop };
        if !params::confirmed(p) {
            return Err(needs_confirmation(
                "bounce renders the project to an audio file: call again with confirmed: true",
            ));
        }
        let stage_name = if direct {
            part(file.file_stem())
        } else {
            places::staging_name("bounce")
        };
        let stage_file = stage_dir.join(format!("{stage_name}.{written_extension}"));
        if stage_file.exists() {
            return Err(fail(
                "file_exists",
                format!(
                    "{} already exists: this command never overwrites a file",
                    stage_file.display()
                ),
            ));
        }
        Ok(Request {
            file,
            format,
            destination,
            start_bar,
            end_bar,
            timeout,
            add_to_project,
            stage_dir,
            direct,
            stage_name,
            stage_file,
        })
    }

    /// Everything Logic may have written under the staging name (a "Split" bounce writes name.L.wav and name.R.wav).
    fn staged_files(&self) -> Vec<String> {
        let prefix = format!("{}.", self.stage_name);
        names_in(&self.stage_dir)
            .into_iter()
            .filter(|n| n.starts_with(&prefix))
            .map(|n| self.stage_dir.join(n).to_string_lossy().into_owned())
            .collect()
    }
}

fn is_bounce_dialog(w: &Element) -> bool {
    let [subrole, title] = w.texts(["AXSubrole", "AXTitle"]);
    subrole == "AXDialog" && title.starts_with("Bounce")
}

fn save_panel(app: &Element) -> Option<Element> {
    app.windows()
        .into_iter()
        .find(|w| find_by_id(w, 4, "saveAsNameTextField").is_some())
}

fn cancelled(app: &Element, code: &str, hint: impl std::fmt::Display) -> Reply {
    for _ in 0..3 {
        let Some(w) = app.windows().into_iter().find(is_bounce_dialog) else {
            break;
        };
        press_named_button(&w, &["Cancel"]);
        pause(450);
    }
    fail(
        code,
        format!("{hint}. The Bounce dialog was cancelled: nothing rendered."),
    )
}

fn bounce(
    app: &Element,
    main: &Element,
    p: &Object,
    request: &Request,
    hidden: &mut Option<String>,
) -> Outcome {
    let appears = || {
        app.windows().into_iter().find(|w| {
            is_bounce_dialog(w) && find_described(w, 6, "AXCheckBox", "Uncompressed").is_some()
        })
    };
    let (dialog, panel, why) = open_dialog_by_menu(
        app,
        main,
        &["File", "Bounce", "Project or Section…"],
        &appears,
    );
    *hidden = panel;
    if let Some(why) = why {
        return Err(fail("menu_failed", why));
    }
    let Some(dialog) = dialog else {
        return Err(fail(
            "dialog_not_found",
            "the Bounce dialog did not appear (look at the screen)",
        ));
    };
    let mut settings = Object::new();
    if let Some(panel) = hidden {
        put(&mut settings, "note", format!("the {panel} panel was hidden during the command to give the Tracks area the keyboard focus, and is shown again at the end"));
    }
    let cancel = |code: &str, hint: String| cancelled(app, code, hint);
    choose_destination(&dialog, request, &cancel)?;
    put(&mut settings, "destination", request.destination);
    choose_options(app, &dialog, p, request, &mut settings, &cancel)?;
    set_range(&dialog, request, &mut settings, &cancel)?;
    let estimate = descendant(&dialog, 3, |e| {
        let [role, value] = e.texts(["AXRole", "AXValue"]);
        role == "AXStaticText" && value.starts_with("Requires")
    });
    if let Some(e) = estimate {
        put(&mut settings, "estimate", e.value());
    }

    let Some(ok_button) = find_by_title(&dialog, 3, "AXButton", &|t| t == "OK") else {
        return Err(cancel(
            "control_not_found",
            "the OK button was not found".into(),
        ));
    };
    ok_button.press();
    let Some(panel) = wait_for(50, 100, || save_panel(app)) else {
        if let Some(alert) = dialogs::alert(app) {
            return Ok(dialog_reply(&alert, "bounce", "logic_dialog_open", Some("Logic shows an alert instead of the save panel: read it, answer with `dialog`.")));
        }
        return Err(cancel(
            "panel_not_found",
            "the save panel did not appear after OK".into(),
        ));
    };
    let go = fill_save_panel(app, &panel, request, &cancel)?;
    go.press();

    let mut o = base("bounce");
    put(&mut o, "format", request.format.clone());
    put(&mut o, "settings", settings);
    if wait_for(40, 150, || save_panel(app).is_none().then_some(())).is_none() {
        if let Some(still) = save_panel(app) {
            put(&mut o, "dialog", dialogs::describe_dialog(&still));
            press_named_button(&still, &["Cancel"]);
        }
        pause(500);
        put(&mut o, "error", "panel_still_open");
        put(&mut o, "staged_files", request.staged_files());
        return Ok(hinted(o, "the save panel did not close after Bounce (question on the panel?): it was cancelled. staged_files lists what Logic may have written on the Desktop."));
    }
    wait_for_file(app, request, o)
}

type Cancel<'a> = &'a dyn Fn(&str, String) -> Reply;

fn choose_destination(dialog: &Element, request: &Request, cancel: Cancel) -> Outcome<()> {
    for name in ["Uncompressed", "MP3", "M4A", "Burn to CD / DVD"] {
        let wanted = name == request.destination;
        let Some(checkbox) = find_described(dialog, 6, "AXCheckBox", name) else {
            return Err(cancel(
                "control_not_found",
                format!("the '{name}' destination was not found"),
            ));
        };
        if !set_checkbox(&checkbox, wanted) {
            return Err(cancel(
                "option_not_written",
                format!("the '{name}' destination did not read back as requested"),
            ));
        }
        if wanted {
            // The right side of the dialog shows the settings of the SELECTED row.
            let mut row = checkbox.parent();
            for _ in 0..3 {
                row = row.and_then(|r| {
                    if r.role() == "AXRow" {
                        Some(r)
                    } else {
                        r.parent()
                    }
                });
            }
            if let Some(row) = row.filter(|r| r.role() == "AXRow") {
                row.set_flag("AXSelected", true);
            }
            pause(350);
        }
    }
    Ok(())
}

/// Logic keeps the settings of the last bounce: what changes the NAME or the NUMBER of files (Interleaved / Split) and
/// what makes noise (Realtime) is set every time.
fn choose_options(
    app: &Element,
    dialog: &Element,
    p: &Object,
    request: &Request,
    settings: &mut Object,
    cancel: Cancel,
) -> Outcome<()> {
    let mut popups: Vec<(&str, String)> = Vec::new();
    match request.format.as_str() {
        "wave" => popups.extend([
            ("File Type", "WAVE".into()),
            ("Format", "Interleaved".into()),
        ]),
        "aiff" => popups.extend([
            ("File Type", "AIFF".into()),
            ("Format", "Interleaved".into()),
        ]),
        _ => {}
    }
    for (key, label) in [
        ("bit_depth", "Bit Depth"),
        ("sample_rate", "Sample Rate"),
        ("normalize", "Normalize"),
    ] {
        let wanted = params::text(p, &[key]);
        if !wanted.is_empty() {
            popups.push((label, wanted));
        }
    }
    let default_normalize = params::text(p, &["normalize"]).is_empty();
    if default_normalize {
        popups.push(("Normalize", "On".into()));
    }
    let mode = params::text(p, &["mode"]);
    popups.push((
        "Mode",
        if mode.is_empty() {
            "Offline".into()
        } else {
            mode
        },
    ));
    for (label, option) in popups {
        let Some(popup) = labelled(dialog, label, "popup") else {
            if label == "Normalize" && default_normalize {
                continue; // a destination without Normalize
            }
            return Err(cancel(
                "control_not_found",
                format!("the '{label}' pop-up was not found for this destination"),
            ));
        };
        if let Some(why) = choose_popup(&popup, &option, app) {
            return Err(cancel("option_not_written", format!("{label}: {why}")));
        }
    }
    for label in [
        "File Type",
        "Format",
        "Bit Depth",
        "Sample Rate",
        "Mode",
        "Normalize",
    ] {
        if let Some(popup) = labelled(dialog, label, "popup") {
            put(settings, label, popup.value());
        }
    }

    let mut boxes = vec![
        ("Add to Project", request.add_to_project),
        ("Music Library", false),
    ];
    if let Some(tail) = params::boolean(p, &["tail"]) {
        boxes.push(("Include Audio Tail", tail));
    }
    for (title, wanted) in boxes {
        let Some(checkbox) = find_by_title(dialog, 6, "AXCheckBox", &|t| t.contains(title)) else {
            // A missing safety box must not let the setting Logic remembers through.
            if title == "Music Library" || wanted {
                return Err(cancel("option_not_found", format!("the '{title}' checkbox was not found in the Bounce dialog for this destination")));
            }
            put(settings, title, "absent");
            continue;
        };
        if !set_checkbox(&checkbox, wanted) {
            return Err(cancel(
                "option_not_written",
                format!("the '{title}' checkbox did not read back as requested"),
            ));
        }
        put(settings, title, is_on(&checkbox));
    }
    Ok(())
}

fn parse_position(description: &str) -> Vec<i64> {
    description
        .split(['\t', ' '])
        .filter_map(|p| p.parse().ok())
        .collect()
}

fn position_of(group: &Element) -> Vec<i64> {
    parse_position(&group.description())
}

fn range_groups(dialog: &Element) -> Vec<Element> {
    let mut groups = search::descendants(dialog, 4, |g| {
        // A fifth segment holds the fraction of a tick, when a locator is off the grid.
        g.role() == "AXGroup" && [4, 5].contains(&g.children_with_role("AXSlider").len())
    });
    groups.sort_by(|a, b| a.position().1.total_cmp(&b.position().1));
    groups
}

/// Both groups, readable TOGETHER: with a single one, its rank would name the wrong field. The dialog redraws after a
/// change of settings, so they can be missing for a moment.
fn wait_groups(dialog: &Element, seconds: usize) -> Option<Vec<Element>> {
    let ready = || {
        Some(range_groups(dialog))
            .filter(|g| g.len() == 2 && g.iter().all(|g| position_of(g).len() == 4))
    };
    ready().or_else(|| wait_for(seconds * 10, 100, ready))
}

/// Increment / Decrement of the first slider move by 10 bars; a value WRITTEN moves by ONE step towards it (slider 0 = a
/// bar, slider 1 = a beat): the slider's minimum or maximum is written to give the direction, and the group read again.
fn step_range(dialog: &Element, index: usize, target: i64) -> bool {
    let mut stuck = 0;
    for _ in 0..2_500 {
        let Some(group) = wait_groups(dialog, 2).map(|mut g| g.swap_remove(index)) else {
            return false;
        };
        let now = position_of(&group);
        let sliders = group.children_with_role("AXSlider");
        if now.len() != 4 || sliders.len() < 4 {
            return false;
        }
        let towards = |slider: &Element, up: bool| {
            if let Some(bound) = slider.number(if up { "AXMaxValue" } else { "AXMinValue" }) {
                slider.set_number(bound);
            }
        };
        let up = target > now[0];
        if now == [target, 1, 1, 1] {
            return true;
        } else if now[0] == target {
            if let Some(part) = (1..4).find(|i| now[*i] > 1) {
                towards(&sliders[part], false);
            }
        } else if (target - now[0]).abs() >= 10 {
            sliders[0].perform(if up { "AXIncrement" } else { "AXDecrement" });
        } else {
            towards(&sliders[0], up);
        }
        pause(25);
        if range_groups(dialog)
            .get(index)
            .is_some_and(|g| position_of(g) == now)
        {
            stuck += 1;
            pause(120);
            if stuck >= 4 {
                return false;
            }
        } else {
            stuck = 0;
        }
    }
    false
}

fn set_range(
    dialog: &Element,
    request: &Request,
    settings: &mut Object,
    cancel: Cancel,
) -> Outcome<()> {
    let bars = [request.start_bar, request.end_bar];
    let ready = wait_groups(dialog, 5).is_some();
    if !ready && bars.iter().any(Option::is_some) {
        let seen: Vec<String> = range_groups(dialog)
            .iter()
            .map(|g| format!("'{}'", spaced(&position_of(g))))
            .collect();
        let seen = if seen.is_empty() {
            "none".into()
        } else {
            seen.join(", ")
        };
        return Err(cancel("range_not_readable", format!("the start and end fields of the Bounce dialog were not readable after 5 s (seen: {seen})")));
    }
    for (index, key) in ["start_bar", "end_bar"].into_iter().enumerate() {
        let Some(target) = bars[index] else { continue };
        if !step_range(dialog, index, target) {
            let shown = range_groups(dialog)
                .get(index)
                .map_or("unreadable".into(), |g| spaced(&position_of(g)));
            return Err(cancel(
                "field_not_written",
                format!("{key} did not read back as bar {target} (it shows: {shown})"),
            ));
        }
    }
    if let [start, end] = range_groups(dialog).as_slice() {
        let (start, end) = (position_of(start), position_of(end));
        put(settings, "start", spaced(&start));
        put(settings, "end", spaced(&end));
        if start.len() == 4 && end.len() == 4 && start >= end {
            return Err(cancel(
                "empty_range",
                format!(
                    "the bounce range is empty (start {} , end {}): give start_bar and end_bar",
                    spaced(&start),
                    spaced(&end)
                ),
            ));
        }
    }
    Ok(())
}

/// Returns the button that starts the bounce.
fn fill_save_panel(
    app: &Element,
    panel: &Element,
    request: &Request,
    cancel: Cancel,
) -> Outcome<Element> {
    let dir = request.stage_dir.to_string_lossy();
    let Some((row, root)) = file_panel::sidebar_root(panel, &dir) else {
        return Err(cancel(
            "no_sidebar_root",
            format!("the save panel's sidebar has no place that holds {dir}"),
        ));
    };
    row.set_flag("AXSelected", true);
    let below: Vec<&str> = dir
        .strip_prefix(root.as_str())
        .unwrap_or("")
        .split('/')
        .filter(|f| !f.is_empty())
        .collect();
    let previous_view = if below.is_empty() {
        None
    } else {
        file_panel::set_panel_view(panel, app, "Columns")
    };
    for (column, folder) in below.iter().enumerate() {
        let Some((list, group)) = file_panel::wait_column_item(panel, column as _, folder) else {
            let seen: Vec<String> = file_panel::column_list(panel, column as _)
                .map(|list| list.children())
                .unwrap_or_default()
                .iter()
                .filter_map(|g| {
                    g.children()
                        .iter()
                        .map(|c| c.text("AXFilename"))
                        .find(|n| !n.is_empty())
                })
                .take(20)
                .collect();
            let seen = if seen.is_empty() {
                "nothing readable, the panel may not be in column view".into()
            } else {
                seen.join(", ")
            };
            return Err(cancel("folder_not_found", format!("'{folder}' did not appear in column {} of the save panel (sidebar place: {root}; column holds: {seen})", column + 1)));
        };
        list.set_elements("AXSelectedChildren", &[group]);
        let wanted = paths::composed(folder);
        let picked = wait_for(20, 150, || {
            (file_panel::selected_filename(panel, column as _).as_ref() == Some(&wanted))
                .then_some(())
        });
        if picked.is_none() {
            return Err(cancel(
                "folder_not_selected",
                format!("'{folder}' did not read back as selected in the save panel"),
            ));
        }
    }
    if let Some(view) = previous_view {
        file_panel::set_panel_view(panel, app, &view);
    }
    let root_name = Path::new(&root)
        .file_name()
        .map_or("/".into(), |n| n.to_string_lossy());
    let expected = below.last().copied().unwrap_or(&root_name);
    let on_desktop =
        below.is_empty() && request.stage_dir == standardized(&places::desktop().to_string_lossy());
    let shown = wait_for(20, 150, || {
        let place = find_by_id(panel, 4, "where popup")?.value();
        (paths::composed(&place) == paths::composed(expected) || on_desktop && place == "Desktop")
            .then_some(())
    });
    if shown.is_none() {
        return Err(cancel(
            "folder_not_selected",
            format!("the save panel did not read back '{expected}' as its folder"),
        ));
    }
    let Some(name) = find_by_id(panel, 4, "saveAsNameTextField") else {
        return Err(cancel(
            "control_not_found",
            "the Save As field was not found".into(),
        ));
    };
    name.set_text("AXValue", &request.stage_name);
    pause(300);
    if name.value() != request.stage_name {
        return Err(cancel(
            "field_not_written",
            "the file name did not read back in the save panel".into(),
        ));
    }
    find_by_id(panel, 4, "OKButton")
        .filter(is_enabled)
        .ok_or_else(|| {
            cancel(
                "control_not_found",
                "the Bounce button of the save panel is not available".into(),
            )
        })
}

/// The file is there, its size is stable, and Logic shows no dialog or rendering window any more.
fn wait_for_file(app: &Element, request: &Request, mut o: Object) -> Outcome {
    let start = Instant::now();
    let mut last_size = -1;
    let mut stable_since: Option<Instant> = None;
    let mut done = false;
    while start.elapsed().as_secs_f64() < request.timeout {
        pause(500);
        if let Some(alert) = dialogs::alert(app) {
            put(&mut o, "dialog", dialogs::describe_dialog(&alert));
            put(&mut o, "error", "logic_dialog_open");
            put(&mut o, "staged_files", request.staged_files());
            return Ok(hinted(o, "Logic asks a question during the bounce: read it and answer with `dialog` (never answered automatically). staged_files lists what is on the Desktop."));
        }
        let size = size_of(&request.stage_file);
        if size > 0 && size == last_size && !logic_is_rendering(app) {
            if stable_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                .as_secs_f64()
                >= 2.5
            {
                done = true;
                break;
            }
        } else {
            stable_since = None;
        }
        last_size = size;
    }
    put(&mut o, "seconds", tenths(start));
    if !done {
        put(&mut o, "staged_files", request.staged_files());
        return Ok(hinted(o, format!("the bounced file did not appear (or kept growing) within {} s: look at the screen; nothing was moved. staged_files lists what Logic wrote on the Desktop.", request.timeout as i64)));
    }
    // Logic writes ".aif" where ".aiff" was asked: a file written in place is reported under the name it really has.
    let written = if request.direct {
        &request.stage_file
    } else {
        &request.file
    };
    let shown = written.to_string_lossy().into_owned();
    if !request.direct {
        if let Err(e) = move_without_replacing(&request.stage_file, written) {
            put(&mut o, "staged_files", request.staged_files());
            return Ok(hinted(
                o,
                format!("the file was bounced but could not be moved to {shown}: {e}"),
            ));
        }
    }
    let extra: Vec<String> = request
        .staged_files()
        .into_iter()
        .filter(|f| *f != shown)
        .collect();
    if !extra.is_empty() {
        put(&mut o, "extra_files", extra);
    }
    put(&mut o, "path", shown);
    put(&mut o, "bytes", size_of(written).max(0));
    Ok(ok(o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn refusal(params: serde_json::Value) -> (String, String) {
        let reply = Request::read(params.as_object().unwrap())
            .err()
            .expect("a refusal");
        let text = |key: &str| reply.body[key].as_str().unwrap().to_string();
        (text("error"), text("hint"))
    }

    #[test]
    fn requests_are_checked_before_logic_is_touched() {
        let dir = std::env::temp_dir().join(format!("logic-mcp-bounce-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
        std::fs::write(dir.join("there.wav"), "x").unwrap();
        assert_eq!(refusal(json!({"path": "song.wav"})).1, USAGE);
        assert_eq!(refusal(json!({"path": at("")})).0, "invalid_params");
        assert_eq!(refusal(json!({"path": at("song")})).0, "invalid_params");
        assert!(refusal(json!({"path": at("a.mp3"), "format": "wav"}))
            .1
            .contains("does not match"));
        assert_eq!(
            refusal(json!({"path": at("there.wav"), "confirmed": true})).0,
            "file_exists"
        );
        assert_eq!(
            refusal(json!({"path": at("a.wav"), "start_bar": 5, "end_bar": 5})).1,
            "end_bar must be greater than start_bar"
        );
        assert_eq!(
            refusal(json!({"path": at("a.wav"), "confirmed": "true"})).0,
            "confirmation_required"
        );
        let request = Request::read(
            json!({"path": at("a.wav"), "confirmed": true})
                .as_object()
                .unwrap(),
        )
        .ok()
        .unwrap();
        assert!(request.direct && request.add_to_project);
        assert_eq!(request.stage_name, "a");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn positions_of_the_range_fields() {
        assert_eq!(parse_position("\t12\t1\t1\t1"), [12, 1, 1, 1]);
        assert!(parse_position("").is_empty());
    }
}
