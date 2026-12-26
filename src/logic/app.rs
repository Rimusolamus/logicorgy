//! Logic Pro, its main window and its open projects.

use crate::macos::ax::Element;
use crate::macos::system::{pause, wait_for};
use crate::macos::{ax, paths, presence, system};
use crate::shared::reply::{fail, Reply};
use objc2::rc::Retained;
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::{NSBundle, NSString, NSURL};

pub fn process() -> Option<Retained<NSRunningApplication>> {
    let forced = std::env::var("LOGIC_PRO_BUNDLE_ID")
        .ok()
        .filter(|s| !s.is_empty());
    let known = ["com.apple.mobilelogic", "com.apple.logic10"].map(String::from);
    forced.into_iter().chain(known).find_map(|id| {
        let found =
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(&id));
        found.iter().find(|a| !a.isTerminated())
    })
}

/// Logic can stay silent for a moment after a gesture: asked again for half a second.
pub fn app() -> Option<Element> {
    let element = Element::application(process()?.processIdentifier());
    for attempt in 0..5 {
        match element.try_attr("AXRole") {
            Ok(_) => return Some(element),
            Err(ax::API_DISABLED | ax::INVALID_ELEMENT) => return None,
            Err(_) if attempt < 4 => pause(120),
            Err(_) => {}
        }
    }
    None
}

pub fn is_standard(w: &Element) -> bool {
    w.text("AXSubrole") == "AXStandardWindow"
}

/// The project's Tracks window; else the main window, else the first normal one, never "Choose a Project".
pub fn main_window(app: &Element) -> Option<Element> {
    let main = app.element("AXMainWindow").filter(is_standard);
    if let Some(w) = main.as_ref().filter(|w| w.title().ends_with(" - Tracks")) {
        return Some(w.clone());
    }
    let mut standard: Vec<Element> = Vec::new();
    for attempt in 0..4 {
        standard = app.windows().into_iter().filter(is_standard).collect();
        if !standard.is_empty() {
            break;
        }
        if attempt < 3 {
            pause(120);
        }
    }
    if let Some(w) = standard.iter().find(|w| w.title().ends_with(" - Tracks")) {
        return Some(w.clone());
    }
    main.into_iter()
        .chain(standard)
        .find(|w| w.text("AXIdentifier") != "newProjectDialog")
}

pub fn no_project_state() -> Option<String> {
    let app = app()?;
    let windows = app.windows();
    if windows
        .iter()
        .any(|w| is_standard(w) && w.title().ends_with(" - Tracks"))
    {
        return None;
    }
    let chooser = windows
        .iter()
        .any(|w| w.text("AXIdentifier") == "newProjectDialog");
    Some(format!(
        "Logic is running but no project is open{} Call project {{action: 'new', type?: 'audio', count?: 12, name?: 'Song', in?: '~/Desktop', confirmed: true}} to create one (tracks and save included), or project {{action: 'open', path, confirmed: true}}.",
        if chooser { ": it shows its 'Choose a Project' window." } else { "." }
    ))
}

pub fn not_reachable() -> Reply {
    match no_project_state() {
        Some(state) => fail("no_project_open", state),
        None => fail(
            "logic_not_running",
            "Logic Pro is not running or not reachable through Accessibility (see health {})",
        ),
    }
}

/// Keeps walks out of Logic 13's Browser while a command runs.
pub fn skip_browser(main: &Element) {
    ax::set_skipped(Vec::new());
    ax::set_skipped(
        main.children()
            .into_iter()
            .filter(|e| e.is("AXGroup", "Browser"))
            .collect(),
    );
}

pub fn focus(app: &Element) -> bool {
    let is_front = || app.flag("AXFrontmost") == Some(true);
    if is_front() {
        return true;
    }
    let Some(process) = process() else {
        return false;
    };
    presence::note_activation();
    system::activate(&process);
    wait_for(10, 100, || is_front().then_some(())).is_some()
}

/// A part of the main window by its description ("Tracks", "Control Bar", "Mixer"…), among its direct children.
pub fn areas(main: &Element, description: &str) -> Vec<Element> {
    main.children()
        .into_iter()
        .filter(|e| e.description() == description)
        .collect()
}

pub fn project_windows() -> Vec<Element> {
    app()
        .map(|a| a.windows())
        .unwrap_or_default()
        .into_iter()
        .filter(|w| is_standard(w) && w.title().ends_with(" - Tracks"))
        .collect()
}

pub fn project_name(window: &Element) -> String {
    let title = window.title();
    title
        .strip_suffix(" - Tracks")
        .unwrap_or(&title)
        .to_string()
}

/// `None` until the project has been saved once.
pub fn project_path(window: &Element) -> Option<String> {
    let url = NSURL::URLWithString(&NSString::from_str(&window.text("AXDocument")))?;
    url.path().map(|p| p.to_string()).filter(|p| !p.is_empty())
}

pub fn version() -> Option<String> {
    let bundle = NSBundle::bundleWithURL(&*process()?.bundleURL()?)?;
    let value =
        bundle.objectForInfoDictionaryKey(&NSString::from_str("CFBundleShortVersionString"))?;
    value.downcast::<NSString>().ok().map(|v| v.to_string())
}

/// Logic 13 has a Browser in place of the Library, and selects tracks differently.
pub fn is_version_13_or_later() -> bool {
    version()
        .and_then(|v| v.split('.').next().and_then(|m| m.parse::<u32>().ok()))
        .is_some_and(|major| major >= 13)
}

pub fn project_window() -> Option<Element> {
    main_window(&app()?)
}

pub fn window_of(real: &str) -> Option<Element> {
    project_windows()
        .into_iter()
        .find(|w| project_path(w).is_some_and(|p| paths::real_path(&p) == real))
}

pub fn open_projects() -> Vec<String> {
    project_windows().iter().map(project_name).collect()
}
