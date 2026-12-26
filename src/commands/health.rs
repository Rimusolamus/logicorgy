use crate::commands::compat;
use crate::logic::{app, dialogs, strips, tracks};
use crate::macos::ax::Element;
use crate::macos::{ax, system};
use crate::shared::reply::{ok, Object, Reply};
use objc2_foundation::{NSBundle, NSProcessInfo, NSString};
use serde_json::Value;

pub fn report() -> Reply {
    let mut problems: Vec<String> = Vec::new();
    let mut o = Object::new();
    o.insert("server".into(), env!("CARGO_PKG_NAME").into());
    o.insert("version".into(), env!("CARGO_PKG_VERSION").into());
    o.insert(
        "macos".into(),
        NSProcessInfo::processInfo()
            .operatingSystemVersionString()
            .to_string()
            .into(),
    );
    let trusted = ax::is_trusted();
    o.insert("accessibility_permission".into(), trusted.into());
    if !trusted {
        problems.push("Accessibility permission is missing: System Settings > Privacy & Security > Accessibility, allow the app that launches this server (your terminal or your MCP client), then restart it".into());
    }
    let can_post = system::can_post_events();
    o.insert("post_event_permission".into(), can_post.into());
    if !can_post {
        problems.push("mouse gestures and key_command need the permission to post events (same Accessibility entry); everything else works".into());
    }
    let locked = system::screen_is_locked();
    o.insert("screen_locked".into(), locked.into());
    let process = app::process();
    o.insert("logic_running".into(), process.is_some().into());
    match process {
        None => problems.push("Logic Pro is not running: open it with a project".into()),
        Some(process) => {
            let id = process
                .bundleIdentifier()
                .map(|s| s.to_string())
                .unwrap_or_default();
            o.insert(
                "logic_edition".into(),
                if id == "com.apple.mobilelogic" {
                    "Creator Studio"
                } else {
                    "Logic Pro"
                }
                .into(),
            );
            o.insert("logic_bundle_id".into(), id.into());
            if let Some(url) = process.bundleURL() {
                let version = NSBundle::bundleWithURL(&url)
                    .and_then(|b| {
                        b.objectForInfoDictionaryKey(&NSString::from_str(
                            "CFBundleShortVersionString",
                        ))
                    })
                    .and_then(|v| v.downcast::<NSString>().ok())
                    .map(|v| v.to_string());
                o.insert("logic_version".into(), version.unwrap_or_default().into());
                o.insert(
                    "logic_app".into(),
                    url.lastPathComponent()
                        .map(|s| s.to_string())
                        .unwrap_or_default()
                        .into(),
                );
            }
            if trusted {
                match app::app() {
                    Some(app) => project(&app, &mut o, &mut problems),
                    None => problems.push(
                        "Logic Pro is running but does not answer through Accessibility".into(),
                    ),
                }
            }
        }
    }
    o.insert("ready".into(), problems.is_empty().into());
    o.insert("problems".into(), problems.into());
    ok(o)
}

fn project(app: &Element, o: &mut Object, problems: &mut Vec<String>) {
    app.set_timeout(2.5);
    let menus: Vec<String> = app
        .element("AXMenuBar")
        .map(|b| b.children().iter().map(Element::title).collect())
        .unwrap_or_default();
    let english = ["File", "Edit", "Track"]
        .iter()
        .all(|m| menus.iter().any(|t| t == m));
    o.insert(
        "logic_menus".into(),
        menus
            .into_iter()
            .filter(|t| !t.is_empty() && t != "Apple")
            .collect::<Vec<_>>()
            .into(),
    );
    o.insert("logic_interface_english".into(), english.into());
    if !english {
        problems.push("Logic's interface is not in English: menu commands look for English titles (set Logic to English in System Settings > General > Language & Region > Applications)".into());
    }
    match app::main_window(app) {
        Some(main) => {
            app::skip_browser(&main);
            let title = main.title();
            if !title.ends_with(" - Tracks") {
                problems.push(format!(
                    "the front Logic window is '{title}', not a project's Tracks window"
                ));
            }
            o.insert("project_window".into(), title.into());
            o.insert(
                "tracks_visible".into(),
                tracks::track_headers(&main).len().into(),
            );
            o.insert(
                "mixer_strips".into(),
                strips::mixer_strips(app).len().into(),
            );
            // Once for each Logic version, so that an update is noticed before a command fails.
            if compat::unchecked_version().is_some() && dialogs::alert(app).is_none() {
                let mut check = compat::check(app, &main);
                check.retain(|k, _| {
                    ["compatible", "missing", "not_checked", "not_saved"].contains(&k.as_str())
                });
                if check["compatible"] == false {
                    problems.push("this Logic version is new to the server and lacks some of what it looks for: see new_logic_version.missing for the commands at risk".into());
                }
                o.insert("new_logic_version".into(), check.into());
            }
        }
        None => {
            o.insert("project_window".into(), Value::Null);
            if system::screen_is_locked() {
                problems.push("the Mac's screen is locked: macOS hides every window, so Logic cannot be read or driven, and an open project looks closed. Unlock it first".into());
                return;
            }
            problems.push(
                app::no_project_state().unwrap_or_else(|| {
                    "no project window: open or create a project in Logic".into()
                }),
            );
        }
    }
    if let Some(alert) = dialogs::alert(app) {
        o.insert(
            "logic_dialog_open".into(),
            dialogs::alert_texts(&alert).into(),
        );
        problems.push("a Logic alert is open and blocks menus: read it with dialog {} and let the user answer".into());
    }
}
