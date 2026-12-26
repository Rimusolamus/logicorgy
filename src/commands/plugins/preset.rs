use crate::logic::menus::{has_submenu, item_titles, menu_item, open_submenu, visible_menu};
use crate::logic::plugin_window::{base, current_preset, preset_popup, Target};
use crate::logic::{app, menus};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::system::{pause, wait_for};
use crate::shared::reply::{fail, ok, unverified, Object, Outcome};
use crate::shared::text::same;
use crate::shared::{params, text};
use std::time::Instant;

/// The way back can take as long, and an MCP client does not wait for minutes.
const STEPPING_SECONDS: u64 = 25;

pub fn preset_step_button(window: &Element, direction: &str) -> Option<Element> {
    window.children_with_role("AXGroup").iter().find_map(|g| {
        g.children()
            .into_iter()
            .find(|e| e.description() == direction)
    })
}

pub fn preset(window: &Element, target: &Target, params: &Object) -> Outcome {
    let shown = || current_preset(window).unwrap_or_default();
    let mut out = base(target, Some(window));
    let start = shown();
    out.insert("preset_before".into(), start.as_str().into());
    let step = params::text(params, &["step", "direction"]).to_lowercase();
    let name = params::text(params, &["name", "preset"]);
    if !step.is_empty() {
        let button = Some(&step)
            .filter(|s| ["next", "previous"].contains(&s.as_str()))
            .and_then(|s| preset_step_button(window, s))
            .ok_or_else(|| fail("invalid_params", "step must be next|previous"))?;
        button.press();
        pause(350);
        let now = current_preset(window);
        let moved = now.as_ref().is_some_and(|n| *n != start);
        out.insert("preset".into(), now.into());
        out.insert("verified".into(), moved.into());
        return Ok(ok(out));
    }
    if name.is_empty() {
        return Err(fail("invalid_params", "preset needs `name` or `step`"));
    }
    if same(&start, &name) {
        out.insert("preset".into(), start.into());
        out.insert("steps".into(), 0.into());
        return Ok(ok(out));
    }
    // A category holds many presets: stepping through them all would take minutes.
    if let Some((root, menu)) = app::app().and_then(|app| open_preset_menu(window, &app, &[])) {
        let category = menu_item(&menu, &name).is_some_and(|i| has_submenu(&i));
        root.perform("AXCancel");
        pause(200);
        if category {
            return Err(fail(
                "preset_is_a_category",
                format!("'{name}' is a category of presets, not a preset: preset_menu {{path: '{name}'}} lists it, then give name: '{name} > <preset>'. Nothing was changed"),
            ));
        }
    }
    // Always forward: the list of presets loops.
    let button = preset_step_button(window, "next").ok_or_else(|| {
        fail(
            "preset_buttons_missing",
            "the header previous/next buttons were not found (header hidden?)",
        )
    })?;
    let max_steps = params::int(params, &["max_steps"])
        .unwrap_or(400)
        .clamp(1, 400);
    let mut seen = vec![start.clone()];
    let started = Instant::now();
    let (mut taken, mut stopped_by_user, mut too_long) = (0, false, false);
    for i in 1..=max_steps {
        if started.elapsed().as_secs() >= STEPPING_SECONDS {
            too_long = true;
            break;
        }
        if presence::key_pressed_since(started) {
            stopped_by_user = true;
            break;
        }
        taken = i;
        button.press();
        pause(220);
        let now = shown();
        if same(&now, &name) {
            out.insert("preset".into(), now.into());
            out.insert("steps".into(), i.into());
            out.insert("direction".into(), "next".into());
            return Ok(ok(out));
        }
        if now == start && i > 1 {
            break;
        }
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    // Not found: back to the first preset, so that the plug-in is not left on a random one.
    if shown() != start {
        if let Some(back) = preset_step_button(window, "previous") {
            for _ in 0..taken {
                back.press();
                pause(220);
                if shown() == start {
                    break;
                }
            }
        }
    }
    let now = current_preset(window);
    let back_to_start = now.as_deref().unwrap_or("") == start;
    out.insert("back_to_start".into(), back_to_start.into());
    out.insert("preset".into(), now.into());
    seen.truncate(200);
    out.insert("presets_seen".into(), seen.into());
    let error = if stopped_by_user {
        format!("the user started typing: stepping stopped before '{name}' was reached")
    } else if too_long {
        format!("preset '{name}' was not reached in {STEPPING_SECONDS} s; give its full path (preset_menu lists the categories)")
    } else {
        format!("preset '{name}' was not reached; see presets_seen")
    };
    out.insert("error".into(), error.into());
    Ok(unverified(out))
}

fn open_preset_menu(
    window: &Element,
    app: &Element,
    segments: &[String],
) -> Option<(Element, Element)> {
    let popup = preset_popup(window)?;
    popup.press();
    let root = visible_menu(&popup, app).or_else(|| {
        if presence::user_is_busy() {
            return None;
        }
        app::focus(app);
        popup.press();
        visible_menu(&popup, app)
    })?;
    let mut menu = root.clone();
    for segment in segments {
        match menu_item(&menu, segment).and_then(|item| open_submenu(&item)) {
            Some(sub) => menu = sub,
            None => {
                menus::cancel_menu(Some(&root), app);
                return None;
            }
        }
    }
    Some((root, menu))
}

pub fn preset_menu(window: &Element, app: &Element, target: &Target, path: &str) -> Outcome {
    let segments = text::segments(path);
    let (root, menu) = open_preset_menu(window, app, &segments).ok_or_else(|| {
        fail(
            "menu_walk_failed",
            format!("the preset menu did not open, or '{path}' is not a category of it"),
        )
    })?;
    let mut out = base(target, Some(window));
    let mut entries = item_titles(&menu);
    if segments.is_empty() {
        entries.retain(|t| !PRESET_MENU_COMMANDS.contains(&t.as_str()));
    }
    root.perform("AXCancel");
    out.insert("path".into(), segments.join(" > ").into());
    out.insert("entries".into(), entries.into());
    Ok(ok(out))
}

/// Commands at the root of the preset menu, never pressed by `preset`: "Delete" erases the preset, "Save As Default"
/// replaces the default setting.
#[rustfmt::skip]
const PRESET_MENU_COMMANDS: [&str; 18] = [
    "Setting", "Undo", "Redo", "Include Plug-in Undo Steps in Project Undo History", "Next", "Previous",
    "Copy", "Paste", "Load…", "Load...", "Save", "Save As…", "Save As...", "Save A Copy As…", "Save A Copy As...",
    "Save As Default", "Recall Default", "Delete",
];

pub fn is_preset_menu_command(title: &str) -> bool {
    let t = normalized_menu_title(title);
    PRESET_MENU_COMMANDS
        .iter()
        .any(|c| normalized_menu_title(c) == t)
        || ["save ", "delete ", "load ", "recall ", "undo ", "redo "]
            .iter()
            .any(|start| t.starts_with(start))
}

pub fn normalized_menu_title(title: &str) -> String {
    title
        .to_lowercase()
        .replace('…', "")
        .replace("...", "")
        .trim()
        .to_string()
}

pub fn preset_by_menu(window: &Element, app: &Element, target: &Target, path: &str) -> Outcome {
    let segments = text::segments(path);
    let Some((leaf, categories)) = segments.split_last() else {
        return Err(fail(
            "invalid_params",
            "preset needs a name, or a path 'Category > Preset' (see preset_menu)",
        ));
    };
    if let Some(bad) = segments.iter().find(|s| is_preset_menu_command(s)) {
        return Err(fail(
            "forbidden_menu_command",
            format!("'{bad}' is a preset-menu command, not a preset: refused"),
        ));
    }
    let mut out = base(target, Some(window));
    out.insert("preset_before".into(), current_preset(window).into());
    let (root, menu) = open_preset_menu(window, app, categories).ok_or_else(|| {
        fail(
            "menu_walk_failed",
            format!("the preset menu did not open, or a category of '{path}' is missing (see preset_menu)"),
        )
    })?;
    let Some(item) = menu_item(&menu, leaf) else {
        let offered = first_joined(&item_titles(&menu), 60);
        root.perform("AXCancel");
        return Err(fail(
            "preset_not_found",
            format!("'{leaf}' is not in this menu level. Offered: {offered}"),
        ));
    };
    if categories.is_empty() && has_submenu(&item) {
        root.perform("AXCancel");
        return Err(fail(
            "preset_is_a_category",
            format!("'{leaf}' is a category: give 'Category > Preset' (see preset_menu)"),
        ));
    }
    item.press();
    let shown = || current_preset(window).unwrap_or_default();
    let reached = wait_for(15, 150, || Some(shown()).filter(|now| same(now, leaf)));
    let verified = reached.is_some();
    out.insert("requested".into(), segments.join(" > ").into());
    out.insert("preset".into(), reached.unwrap_or_else(shown).into());
    Ok(if verified { ok(out) } else { unverified(out) })
}

pub fn first_joined(titles: &[String], count: usize) -> String {
    titles[..titles.len().min(count)].join(", ")
}
