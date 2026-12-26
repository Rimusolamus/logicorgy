//! session_player: the editor of the virtual drummer, bass player or keyboard player.
//!
//! It is the "Session Player" group of the main window (Editors panel), shown when a Session Player region is selected.
//! Its sliders take a DIRECT write of their value; "Swing Type" changes at each press; "Regenerate" plays the part anew.

use crate::commands::regions::select;
use crate::logic::control_bar::panel_box;
use crate::logic::regions;
use crate::macos::ax::Element;
use crate::macos::search;
use crate::macos::search::{descendant, is_on};
use crate::macos::system::{pause, wait_for};
use crate::shared::reply::{
    base, fail, hinted, needs_confirmation, number, ok, opt_number, put, Object, Outcome, Reply,
};
use crate::shared::{params, text};
use serde_json::{json, Value};

fn editor_of(main: &Element) -> Option<Element> {
    search::collect_limited(main, 12, |e| e.is("AXGroup", "Session Player"))
        .into_iter()
        .next()
}

#[derive(Default)]
struct BottomPanel {
    editors_shown_by_us: bool,
    mixer_was_shown: bool,
}

pub fn session_player_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let request = Request::read(p)?;
    let mut panel = BottomPanel::default();
    let result = run(app, main, p, &request, &mut panel);
    if panel.editors_shown_by_us && params::boolean(p, &["keep_editor"]) != Some(true) {
        // The Editors panel shares the bottom of the window with the Mixer.
        let name = if panel.mixer_was_shown {
            "Mixer"
        } else {
            "Editors"
        };
        if let Some(b) = panel_box(main, name).filter(|b| is_on(b) != panel.mixer_was_shown) {
            b.press();
            pause(300);
        }
    }
    result
}

struct Request {
    region: String,
    param: String,
    swing_type: String,
    view: String,
    regenerate: bool,
    toggle: String,
}

impl Request {
    fn read(p: &Object) -> Outcome<Request> {
        let request = Request {
            region: params::text(p, &["region"]),
            param: params::text(p, &["param", "name"]),
            swing_type: params::text(p, &["swing_type"]),
            view: params::text(p, &["view"]),
            regenerate: params::boolean(p, &["regenerate"]).unwrap_or(false),
            toggle: params::text(p, &["toggle"]),
        };
        if request.writes() && !params::confirmed(p) {
            return Err(needs_confirmation("session_player changes the performance of the Session Player region: call again with confirmed: true"));
        }
        Ok(request)
    }

    fn writes(&self) -> bool {
        self.regenerate
            || [&self.param, &self.swing_type, &self.view, &self.toggle]
                .iter()
                .any(|t| !t.is_empty())
    }
}

fn select_region(app: &Element, main: &Element, p: &Object, region: &str) -> Option<Reply> {
    let mut selection = Object::new();
    put(&mut selection, "region", region);
    if let Some(index) = p.get("index") {
        put(&mut selection, "index", index.clone());
    } else {
        // With its editor open the region is there TWICE, in the Tracks area and in the editor: the first one is meant.
        let in_tracks_area = |e: &Element| {
            let mut node = Some(e.clone());
            for _ in 0..6 {
                let Some(n) = node else { return false };
                if n.description() == "Tracks contents" {
                    return true;
                }
                node = n.parent();
            }
            false
        };
        let matches: Vec<Element> = regions::all_regions(main)
            .into_iter()
            .filter(|r| regions::region_base_name(r) == region || r.description() == region)
            .collect();
        let in_tracks: Vec<usize> = (0..matches.len())
            .filter(|i| in_tracks_area(&matches[*i]))
            .collect();
        if let ([index], true) = (&in_tracks[..], matches.len() > 1) {
            put(&mut selection, "index", *index);
        }
    }
    let selected = select::select_command(app, main, &selection).unwrap_or_else(|refusal| refusal);
    pause(400);
    // The region being read twice, `select` may say its reading is wrong: the editor, checked later, tells the truth. A
    // name that is not found stays an error.
    let code = selected.body.get("error").and_then(Value::as_str);
    let is_refusal = matches!(
        code,
        Some("region_not_found" | "region_ambiguous" | "invalid_params")
    );
    (selected.is_error && is_refusal).then_some(selected)
}

fn tenth(v: Option<f64>) -> Value {
    v.map_or(Value::Null, |v| number((v * 10.0).round() / 10.0))
}

struct Editor(Element);

impl Editor {
    fn all(&self, role: &str) -> Vec<Element> {
        search::descendants(&self.0, 9, |e| {
            let [r, description] = e.texts(["AXRole", "AXDescription"]);
            r == role && !description.is_empty()
        })
    }

    fn sliders(&self) -> Vec<Element> {
        let mut all = self.all("AXSlider");
        all.retain(|s| !["Horizontal Zoom", "Vertical Zoom"].contains(&s.description().as_str()));
        all
    }

    fn named(&self, role: &str, name: &str) -> Option<Element> {
        self.all(role)
            .into_iter()
            .find(|e| text::canon(&e.description()) == text::canon(name))
    }

    fn button(&self, name: &str) -> Option<Element> {
        descendant(&self.0, 9, |e| e.is("AXButton", name))
    }

    fn shown_view(&self) -> Option<String> {
        self.all("AXRadioButton")
            .iter()
            .find(|r| is_on(r))
            .map(Element::description)
    }

    fn regions(&self) -> Vec<String> {
        search::descendants(&self.0, 8, |e| {
            let [role, description] = e.texts(["AXRole", "AXDescription"]);
            role == "AXLayoutItem" && description != "cycle region"
        })
        .iter()
        .map(Element::description)
        .collect()
    }

    fn snapshot(&self) -> Object {
        let sliders: Vec<Value> = self
            .sliders()
            .iter()
            .map(|s| {
                let [value, min, max] = s.numbers(["AXValue", "AXMinValue", "AXMaxValue"]);
                json!({"param": s.description(), "value": tenth(value), "min": opt_number(min), "max": opt_number(max)})
            })
            .collect();
        let buttons: Vec<Value> = self
            .all("AXButton")
            .iter()
            .map(|b| b.texts(["AXDescription", "AXValue"]))
            .filter(|[_, value]| !value.is_empty())
            .map(|[name, value]| json!({"name": name, "value": value}))
            .collect();
        let toggles: Vec<Value> = self
            .all("AXCheckBox")
            .iter()
            .map(|b| b.texts(["AXDescription", "AXValue"]))
            .filter(|[name, _]| name != "Horizontal Auto Zoom")
            .map(|[name, value]| json!({"name": name, "on": value == "1"}))
            .collect();
        let mut o = Object::new();
        put(&mut o, "regions", self.regions());
        put(&mut o, "sliders", sliders);
        put(&mut o, "buttons", buttons);
        put(&mut o, "toggles", toggles);
        put(&mut o, "view", self.shown_view().unwrap_or_default());
        o
    }
}

#[derive(Default)]
struct Progress {
    done: Vec<&'static str>,
    problems: Vec<String>,
}

impl Progress {
    fn note(&mut self, what: &'static str, good: bool, problem: impl FnOnce() -> String) {
        if good {
            self.done.push(what);
        } else {
            self.problems.push(problem());
        }
    }

    /// Before any write a missing control is a plain refusal; after one, a problem in an unverified answer.
    fn missing(&mut self, code: &str, message: String) -> Outcome<()> {
        if self.done.is_empty() {
            return Err(fail(code, message));
        }
        self.problems.push(message);
        Ok(())
    }
}

fn run(
    app: &Element,
    main: &Element,
    p: &Object,
    request: &Request,
    panel: &mut BottomPanel,
) -> Outcome {
    let region = &request.region;
    let mut o = base("session_player");
    if !region.is_empty() {
        if let Some(refusal) = select_region(app, main, p, region) {
            return Err(refusal);
        }
    }
    let mut editor = editor_of(main);
    if editor.is_none() {
        if let Some(editors) = panel_box(main, "Editors").filter(|b| !is_on(b)) {
            panel.mixer_was_shown = panel_box(main, "Mixer").is_some_and(|b| is_on(&b));
            panel.editors_shown_by_us = true;
            editors.press();
            editor = wait_for(15, 100, || editor_of(main));
            put(&mut o, "note", "the Editors panel was shown for this command and the bottom of the window is put back as it was afterwards (keep_editor: true leaves the editor shown)");
        }
    }
    let Some(editor) = editor.map(Editor) else {
        return Err(fail("editor_not_found", "the Session Player editor is not shown: give region: '<exact name of a Session Player region>' (it is selected, and the Editors panel shows its editor), or select such a region first"));
    };
    if !region.is_empty() {
        let shown = editor.regions();
        let is_it = |r: &String| {
            r.strip_prefix(region.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(','))
        };
        if !shown.iter().any(is_it) {
            return Err(fail("editor_shows_another_region", format!("the Session Player editor shows {shown:?}, not '{region}': nothing written. Is it a Session Player region?")));
        }
    }
    if !request.writes() {
        o.extend(editor.snapshot());
        return Ok(ok(o));
    }

    // Everything that can be checked without writing is checked BEFORE the first write.
    let target = params::double(p, &["value"]);
    if !request.param.is_empty() && target.is_none() {
        return Err(fail(
            "invalid_params",
            "param needs value (a number; see session_player {} for each slider's min and max)",
        ));
    }
    let on = params::boolean(p, &["on"]);
    if !request.toggle.is_empty() && on.is_none() {
        return Err(fail("invalid_params", "toggle needs on: true | false"));
    }
    let mut progress = Progress::default();
    if !request.view.is_empty() {
        set_view(&editor, &request.view, &mut progress)?;
    }
    if let Some(target) = target.filter(|_| !request.param.is_empty()) {
        set_slider(&editor, &request.param, target, &mut progress, &mut o)?;
    }
    if !request.swing_type.is_empty() {
        set_swing_type(&editor, &request.swing_type, &mut progress, &mut o)?;
    }
    if let Some(on) = on.filter(|_| !request.toggle.is_empty()) {
        set_toggle(&editor, &request.toggle, on, &mut progress)?;
    }
    if request.regenerate {
        if let Some(button) = editor.button("Regenerate") {
            button.press();
            pause(500);
            progress.done.push("regenerate");
            put(&mut o, "verified", false);
            put(&mut o, "note_regenerate", "Regenerate pressed: the new performance cannot be read back through Accessibility, listen to it");
        } else {
            progress.missing(
                "control_not_found",
                "no 'Regenerate' button in this view of the Session Player editor".into(),
            )?;
        }
    }
    put(&mut o, "done", progress.done);
    for (key, value) in editor.snapshot() {
        o.entry(key).or_insert(value);
    }
    if progress.problems.is_empty() {
        Ok(ok(o))
    } else {
        Ok(hinted(o, progress.problems.join(" ; ")))
    }
}

fn set_view(editor: &Editor, view: &str, progress: &mut Progress) -> Outcome<()> {
    let Some(radio) = editor.named("AXRadioButton", view) else {
        let views: Vec<String> = editor
            .all("AXRadioButton")
            .iter()
            .map(Element::description)
            .collect();
        return Err(fail(
            "invalid_params",
            format!("view must be one of: {}", views.join(" | ")),
        ));
    };
    if !is_on(&radio) {
        radio.press();
        pause(500);
    }
    let shown = editor
        .shown_view()
        .is_some_and(|v| text::canon(&v) == text::canon(view));
    progress.note("view", shown, || {
        format!("the editor view did not read back as '{view}'")
    });
    Ok(())
}

fn set_slider(
    editor: &Editor,
    param: &str,
    target: f64,
    progress: &mut Progress,
    o: &mut Object,
) -> Outcome<()> {
    let sliders = editor.sliders();
    let found = sliders
        .iter()
        .find(|s| text::canon(&s.description()) == text::canon(param))
        .and_then(|s| {
            let [value, low, high] = s.numbers(["AXValue", "AXMinValue", "AXMaxValue"]);
            Some((s, value, low?, high?))
        })
        .filter(|(_, _, low, high)| (*low..=*high).contains(&target));
    let Some((slider, before, low, high)) = found else {
        let known: Vec<String> = sliders
            .iter()
            .map(|s| {
                let [low, high] = s.numbers(["AXMinValue", "AXMaxValue"]);
                format!(
                    "{} [{:?}…{:?}]",
                    s.description(),
                    low.unwrap_or(0.0),
                    high.unwrap_or(0.0)
                )
            })
            .collect();
        return progress.missing("param_not_found", format!("no slider named '{param}' accepts {target:?} in this view. Sliders: {} (other views: view: 'Details' | 'Manual')", known.join(", ")));
    };
    let label = slider.description();
    slider.set_number(target);
    pause(400);
    let after = editor
        .sliders()
        .iter()
        .find(|s| s.description() == label)
        .and_then(|s| s.number("AXValue"));
    put(o, "param", label);
    put(o, "before", tenth(before));
    put(o, "after", tenth(after));
    let tolerance = ((high - low) * 0.006).max(0.0001);
    let good = after.is_some_and(|a| (a - target).abs() <= tolerance);
    progress.note("param", good, || {
        let shown = after.map_or("nan".into(), |a| format!("{:?}", (a * 10.0).round() / 10.0));
        format!("the slider read back {shown} instead of {target:?}")
    });
    Ok(())
}

/// The button changes at each press: stops at the wanted value, or back at the first one (that value does not exist, and
/// nothing has changed).
fn set_swing_type(
    editor: &Editor,
    wanted: &str,
    progress: &mut Progress,
    o: &mut Object,
) -> Outcome<()> {
    let button = || editor.button("Swing Type");
    let Some(first) = button() else {
        return progress.missing(
            "control_not_found",
            "no 'Swing Type' button in this view of the Session Player editor".into(),
        );
    };
    let is_wanted = |v: &str| text::canon(v) == text::canon(wanted);
    let mut seen = vec![first.value()];
    let mut now = seen[0].clone();
    while !is_wanted(&now) && seen.len() <= 8 {
        let Some(b) = button() else { break };
        b.press();
        pause(350);
        now = button().map(|b| b.value()).unwrap_or_default();
        seen.push(now.clone());
        if now == seen[0] {
            break;
        }
    }
    put(o, "swing_type", now.as_str());
    progress.note("swing_type", is_wanted(&now), || {
        seen.sort();
        seen.dedup();
        format!(
            "Swing Type has no value '{wanted}' (values seen: {}); it reads '{now}'",
            seen.join(" | ")
        )
    });
    Ok(())
}

fn set_toggle(editor: &Editor, name: &str, on: bool, progress: &mut Progress) -> Outcome<()> {
    let checkbox = || editor.named("AXCheckBox", name);
    let Some(shown) = checkbox() else {
        let known: Vec<String> = editor
            .all("AXCheckBox")
            .iter()
            .map(Element::description)
            .collect();
        return progress.missing(
            "param_not_found",
            format!(
                "no checkbox named '{name}' in this view. Checkboxes: {}",
                known.join(", ")
            ),
        );
    };
    if is_on(&shown) != on {
        shown.press();
        pause(400);
    }
    let good = checkbox().is_some_and(|b| is_on(&b) == on);
    progress.note("toggle", good, || {
        let state = if on { "on" } else { "off" };
        format!("'{name}' did not read back as {state}")
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_control_refuses_only_before_the_first_write() {
        let mut progress = Progress::default();
        assert!(progress.missing("param_not_found", "x".into()).is_err());
        progress.note("view", true, String::new);
        assert!(progress.missing("param_not_found", "x".into()).is_ok());
        assert_eq!(progress.problems, ["x"]);
    }

    #[test]
    fn writes_need_a_confirmation() {
        let read = |v: Value| Request::read(v.as_object().unwrap()).is_ok();
        assert!(read(json!({"region": "Drums"})));
        assert!(!read(json!({"param": "Swing", "value": 10})));
        assert!(!read(json!({"regenerate": true, "confirmed": "true"})));
        assert!(read(json!({"regenerate": true, "confirmed": true})));
    }
}
