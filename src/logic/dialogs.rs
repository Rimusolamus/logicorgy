//! Logic's dialogs, sheets and alerts: found, described, and never answered on their own.

use crate::logic::menu_risk::{FORBIDDEN_DIALOG_PHRASES, FORBIDDEN_FRAGMENTS};
use crate::logic::windows;
use crate::logic::windows::{is_dialog_like, window_key, window_titles};
use crate::macos::ax::Element;
use crate::macos::search::{collect_limited, is_disabled};
use crate::shared::reply::{base, fail, object, put, unverified, Object, Reply};
use crate::shared::text::{canon, contains_ci};
use serde_json::{json, Value};

pub fn alert(app: &Element) -> Option<Element> {
    app.windows()
        .into_iter()
        .find(|w| w.text("AXSubrole") == "AXDialog" && w.description() == "alert")
}

pub fn alert_texts(alert: &Element) -> Vec<String> {
    alert
        .children_with_role("AXStaticText")
        .iter()
        .map(Element::value)
        .collect()
}

pub fn dialog_reply(dialog: &Element, command: &str, error: &str, hint: Option<&str>) -> Reply {
    let mut o = describe_dialog(dialog);
    o.extend(base(command));
    put(&mut o, "error", error);
    if let Some(hint) = hint {
        put(&mut o, "hint", hint);
    }
    unverified(o)
}

/// A rendering window or a question of Logic. A plug-in window left open (also an AXDialog) or a tool palette is neither.
pub fn logic_is_rendering(app: &Element) -> bool {
    app.windows()
        .iter()
        .any(|w| match w.text("AXSubrole").as_str() {
            "AXSystemDialog" => true,
            "AXDialog" => !windows::is_plugin_window(w) && windows::is_dialog_like(w),
            _ => false,
        })
        || !sheets(app).is_empty()
}

pub fn open_dialog(app: &Element) -> Option<Element> {
    alert(app)
        .or_else(|| sheets(app).pop())
        .or_else(|| app.windows().into_iter().find(windows::is_dialog_like))
}

pub fn already_open(dialog: &Element, command: &str) -> Reply {
    dialog_reply(
        dialog,
        command,
        "logic_dialog_open",
        Some("A Logic dialog is already open: read it and answer with `dialog` (it is never answered automatically), then call again."),
    )
}

pub fn open_dialog_refusal(app: &Element, command: &str) -> Option<Reply> {
    Some(already_open(&open_dialog(app)?, command))
}

pub fn open_question(app: &Element) -> Option<Object> {
    alert(app)
        .or_else(|| current_dialog(app, ""))
        .map(|d| describe_dialog(&d))
}

pub fn sheets_and_windows(app: &Element) -> Vec<Element> {
    let mut all = sheets(app);
    all.extend(app.windows());
    all
}

pub fn new_track_sheet(app: &Element) -> bool {
    sheets(app).iter().any(|s| s.description() == "New Track")
}

pub fn sheets(app: &Element) -> Vec<Element> {
    app.windows()
        .iter()
        .flat_map(|w| w.children_with_role("AXSheet"))
        .collect()
}

pub fn ui_changes(app: &Element, before: &[String], sheets_before: usize) -> Object {
    let mut o = Object::new();
    let now = window_titles(app);
    let only = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter()
            .filter(|w| !b.contains(w))
            .map(|w| w.split('|').next().unwrap_or(w).to_string())
            .collect()
    };
    let (opened, closed) = (only(&now, before), only(before, &now));
    if !opened.is_empty() {
        o.insert("windows_opened".into(), opened.into());
    }
    if !closed.is_empty() {
        o.insert("windows_closed".into(), closed.into());
    }
    let dialog = alert(app)
        .or_else(|| {
            let mut now = sheets(app);
            (now.len() > sheets_before).then(|| now.pop()).flatten()
        })
        .or_else(|| {
            app.windows()
                .into_iter()
                .find(|w| !before.contains(&window_key(w)) && is_dialog_like(w))
        });
    if let Some(d) = dialog {
        o.insert("dialog".into(), describe_dialog(&d).into());
    }
    o
}

/// Never the project window nor a plug-in's, even by title: their controls act at once.
pub fn current_dialog(app: &Element, titled: &str) -> Option<Element> {
    if !titled.is_empty() {
        let mut candidates = sheets(app);
        candidates.extend(app.windows().into_iter().filter(|w| {
            is_dialog_like(w) || w.text("AXSubrole") == "AXDialog" && w.description() == "alert"
        }));
        return candidates
            .into_iter()
            .find(|w| contains_ci(&w.title(), titled));
    }
    alert(app)
        .or_else(|| sheets(app).pop())
        .or_else(|| app.windows().into_iter().find(is_dialog_like))
}

#[derive(Debug, Clone)]
pub struct DialogControl {
    pub element: Element,
    /// field, checkbox, radio, popup, slider or button.
    pub kind: String,
    pub label: String,
    pub value: String,
}

pub fn dialog_controls(dialog: &Element) -> Vec<DialogControl> {
    const SKIPPED_BUTTONS: [&str; 9] = [
        "AXCloseButton",
        "AXZoomButton",
        "AXMinimizeButton",
        "AXFullScreenButton",
        "AXIncrementArrow",
        "AXDecrementArrow",
        "AXIncrementPage",
        "AXDecrementPage",
        "AXSortButton",
    ];
    let all: Vec<(Element, [String; 5])> = collect_limited(dialog, 12, |_| true)
        .into_iter()
        .map(|e| {
            let facts = e.texts(["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXValue"]);
            (e, facts)
        })
        .collect();
    let mut statics: Option<Vec<((f64, f64), &str)>> = None;
    let mut out = Vec::new();
    for (e, [role, subrole, title, description, value]) in &all {
        let kind = match role.as_str() {
            "AXTextField" | "AXTextArea" | "AXComboBox" => "field",
            "AXCheckBox" => "checkbox",
            "AXRadioButton" => "radio",
            "AXPopUpButton" => "popup",
            "AXSlider" => "slider",
            "AXButton" => "button",
            _ => continue,
        };
        let is_button = kind == "button";
        if is_button && SKIPPED_BUTTONS.contains(&subrole.as_str()) {
            continue;
        }
        let mut label = if title.is_empty() { description } else { title }.as_str();
        if label.is_empty() {
            if is_button {
                continue;
            }
            // The nearest fixed text on the left, on the same line ("Save As: " before its field).
            let (x, y) = e.position();
            label = statics
                .get_or_insert_with(|| {
                    all.iter()
                        .filter(|(_, f)| f[0] == "AXStaticText" && !f[4].is_empty())
                        .map(|(e, f)| (e.position(), f[4].as_str()))
                        .collect()
                })
                .iter()
                .rev()
                .filter(|((sx, sy), _)| (sy - y).abs() < 14.0 && *sx < x)
                .max_by(|a, b| a.0 .0.total_cmp(&b.0 .0))
                .map_or("", |(_, text)| *text);
        }
        out.push(DialogControl {
            element: e.clone(),
            kind: kind.into(),
            label: label
                .trim_matches(|c: char| c == ':' || c.is_whitespace())
                .into(),
            value: if is_button {
                String::new()
            } else {
                value.clone()
            },
        });
        if out.len() >= 160 {
            break;
        }
    }
    out
}

pub fn describe_dialog(dialog: &Element) -> Object {
    let texts: Vec<String> = collect_limited(dialog, 10, |e| e.role() == "AXStaticText")
        .iter()
        .map(Element::value)
        .filter(|v| !v.is_empty())
        .take(40)
        .collect();
    let (buttons, controls): (Vec<_>, Vec<_>) = dialog_controls(dialog)
        .into_iter()
        .partition(|c| c.kind == "button");
    let buttons: Vec<Value> = buttons
        .iter()
        .map(|c| {
            if is_disabled(&c.element) {
                json!({"title": c.label, "enabled": false})
            } else {
                json!({"title": c.label})
            }
        })
        .collect();
    let controls: Vec<Value> = controls
        .iter()
        .take(80)
        .map(|c| json!({"kind": c.kind, "label": c.label, "value": c.value}))
        .collect();
    let [role, description, title] = dialog.texts(["AXRole", "AXDescription", "AXTitle"]);
    let kind = if role == "AXSheet" {
        "sheet"
    } else if description == "alert" {
        "alert"
    } else {
        "dialog"
    };
    object(
        json!({"open": true, "title": title, "kind": kind, "texts": texts, "buttons": buttons, "controls": controls}),
    )
}

/// " ('the first text of the dialog')", or nothing.
pub fn first_words(dialog: &Element, limit: usize) -> String {
    let described = describe_dialog(dialog);
    let first = described
        .get("texts")
        .and_then(|t| t.get(0))
        .or(described.get("title"))
        .and_then(Value::as_str);
    let said: String = first.unwrap_or("").chars().take(limit).collect();
    if said.is_empty() {
        said
    } else {
        format!(" ('{said}')")
    }
}

/// The MESSAGE of a dialog: title and fixed texts, without the lists of a file panel (a "Downloads" folder in the sidebar is not
/// a download).
fn dialog_message_text(dialog: &Element) -> String {
    fn walk(e: &Element, depth: usize, out: &mut Vec<String>) {
        const SKIP: [&str; 6] = [
            "AXOutline",
            "AXBrowser",
            "AXTable",
            "AXList",
            "AXScrollArea",
            "AXSplitGroup",
        ];
        let role = e.role();
        if role == "AXStaticText" {
            out.push(e.value());
        }
        if depth < 8 && !SKIP.contains(&role.as_str()) {
            e.children()
                .iter()
                .take(80)
                .for_each(|k| walk(k, depth + 1, out));
        }
    }
    let mut out = vec![dialog.title()];
    walk(dialog, 0, &mut out);
    out.join(" ")
}

/// What a dialog's message, button or option touches on the forbidden list: left to the user.
fn forbidden_in_dialog(text: &str) -> Option<String> {
    let text = canon(text);
    FORBIDDEN_FRAGMENTS
        .iter()
        .find(|(f, _)| text.contains(f))
        .map(|(f, why)| format!("this dialog is about '{f}' ({why}): to be answered by the user"))
        .or_else(|| {
            FORBIDDEN_DIALOG_PHRASES
                .iter()
                .find(|x| text.contains(*x))
                .map(|x| format!("this dialog mentions '{x}': to be answered by the user"))
        })
}

pub fn dialog_refusal(dialog: &Element, also: &[&str]) -> Option<Reply> {
    let text = format!("{} {}", dialog_message_text(dialog), also.join(" "));
    forbidden_in_dialog(&text).map(|hint| fail("forbidden_dialog", hint))
}

pub fn alert_report(app: &Element, stage: &str, command: &str, extra: &Object) -> Option<Reply> {
    let alert = alert(app)?;
    let buttons: Vec<String> = alert
        .children_with_role("AXButton")
        .iter()
        .map(Element::title)
        .filter(|t| !t.is_empty())
        .collect();
    let mut reply = fail("logic_dialog_open", "A Logic alert is open: read it and answer with dialog {action: 'press', button, confirmed: true} (it is never answered automatically), then call again.");
    reply.body.extend(object(json!({
        "command": command, "stage": stage, "dialog_text": alert_texts(&alert), "dialog_buttons": buttons,
    })));
    reply.body.extend(extra.clone());
    Some(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_left_to_the_user() {
        assert!(forbidden_in_dialog("Move the files to the Trash?").is_some());
        assert!(forbidden_in_dialog("Download additional content").is_some());
        assert!(forbidden_in_dialog("Save changes before closing? Don\u{2019}t Save").is_none());
    }
}
