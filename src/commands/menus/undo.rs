use crate::logic::front::{active_pid, FrontGuard};
use crate::logic::{app, dialogs, menus, windows};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, with, Object, Outcome};
use serde_json::{json, Value};
use std::time::Instant;

/// Without `confirmed`, only says what would be undone.
pub fn undo_command(app: &Element, command: &str, params: &Object) -> Outcome {
    let edit = EditMenu::find(app, command)?;
    let word = edit.word();
    let mut steps = 1;
    if params.contains_key("steps") {
        steps = params::double(params, &["steps"])
            .filter(|n| n.fract() == 0.0 && (1.0..=20.0).contains(n))
            .ok_or_else(|| fail("invalid_params", "steps must be an integer from 1 to 20"))?
            as usize;
    }
    let started = Instant::now();
    let activate = params::boolean(params, &["activate"]) == Some(true);
    let logic_pid = app.pid().unwrap_or(0);
    let mut o = object(json!({"tool": "logic", "command": command}));
    if activate && presence::user_is_busy() {
        return Err(fail("user_busy", "the user is typing or clicking: Logic is not brought to the front now. Try again in a moment."));
    }
    let mut front = FrontGuard::new(active_pid(app, logic_pid), logic_pid);
    if activate {
        front.arm();
        app::focus(app);
        pause(400);
        // A greyed item can be the state of the menu's last opening.
        if edit.step().is_none_or(|(_, title)| title == word) {
            edit.refresh(started);
        }
        let in_front = active_pid(app, logic_pid) == Some(logic_pid);
        o.insert("logic_frontmost".into(), in_front.into());
    }
    let Some((_, first)) = edit.step() else {
        // Read from behind, the titles are those of the menu's last opening: "Can't Undo" may be stale.
        return Err(if activate {
            fail(
                &format!("nothing_to_{command}"),
                format!(
                    "Logic has nothing to {command} now (Edit menu, read open: {})",
                    edit.state()
                ),
            )
        } else {
            fail(&format!("{command}_state_unknown"), format!("Logic's Edit menu, read in the background, says {}, but that may be out of date: call again with activate: true to read it fresh", edit.state()))
        });
    };
    if !params::confirmed(params) {
        let mut hint = format!("nothing done: call again with confirmed: true to {command} it");
        if first == word {
            hint += &if activate {
                format!(". Logic's Edit menu still says only '{word}' after coming to the front: the step's name could not be read")
            } else {
                format!(". Logic is in the background, so its menu only says '{word}': add activate: true to read what exactly would be {command}ne")
            };
        }
        return Ok(ok(with(o, json!({"next": first, "hint": hint}))));
    }
    let (before, sheets_before) = (windows::window_titles(app), dialogs::sheets(app).len());
    let mut done: Vec<String> = Vec::new();
    let mut unread = false;
    for _ in 0..steps {
        let Some((item, title)) = edit.step() else {
            break;
        };
        let was = edit.titles();
        if activate && presence::key_pressed_since(started) {
            o.insert(
                "stopped".into(),
                "the user started typing: no further step was taken".into(),
            );
            break;
        }
        if item.perform("AXPress") != 0 {
            break;
        }
        done.push(title);
        // The titles follow a step with a delay of 1.5 s at most.
        let changed = wait_for(if activate { 4 } else { 10 }, 150, || {
            if activate && dialogs::alert(app).is_none() {
                edit.refresh(started);
            }
            (edit.titles() != was).then_some(())
        })
        .is_some();
        if dialogs::alert(app).is_some() {
            break;
        }
        // Never several presses in the dark.
        if !changed {
            unread = true;
            break;
        }
    }
    let count = done.len();
    let last = done.last().cloned().unwrap_or_else(|| word.into());
    o.insert("pressed".into(), done.into());
    o.insert("now".into(), edit.state());
    o.extend(dialogs::ui_changes(app, &before, sheets_before));
    if count == steps {
        if unread {
            o.insert("verified".into(), false.into());
            o.insert("note".into(), if activate {
                format!("pressed, but the Edit menu read the same before and after: two steps in a row with the same name ('{last}') cannot be told apart this way. Read the project to check (tracks, select, the Piano Roll…)")
            } else {
                format!("pressed, but the Edit menu titles did not change (in the background Logic only shows a generic '{word}'; two identical steps in a row also look the same): this step could not be read back. Check the project, or use activate: true.")
            }.into());
        }
        return Ok(ok(o));
    }
    Ok(unverified(with(
        o,
        json!({"hint": format!("{count} of {steps} steps pressed: Logic had nothing more to {command}, it asked a question, or the menu titles could not be read back after a step (use activate: true for several steps)")}),
    )))
}

/// Undo and Redo are the first two items of the Edit menu. They are renamed at each step ("Undo Drag"…) and are plain "Undo"
/// and "Redo" while Logic is in the background: an item is taken by its place, and its title must start with its word.
struct EditMenu<'a> {
    app: &'a Element,
    undoes: bool,
    item: Element,
    menu: Element,
}

impl EditMenu<'_> {
    fn find<'a>(app: &'a Element, command: &str) -> Outcome<EditMenu<'a>> {
        let bar = app
            .element("AXMenuBar")
            .ok_or_else(|| fail("menu_bar_not_found", "Logic's menu bar is not reachable"))?;
        let (item, menu) = menus::find_titled(&menus::menu_items(&bar), "Edit")
            .and_then(|e| menus::submenu_of(&e).map(|m| (e, m)))
            .ok_or_else(|| fail("menu_not_found", "Logic's Edit menu is not reachable"))?;
        Ok(EditMenu {
            app,
            undoes: command == "undo",
            item,
            menu,
        })
    }

    fn word(&self) -> &'static str {
        if self.undoes {
            "Undo"
        } else {
            "Redo"
        }
    }

    fn step(&self) -> Option<(Element, String)> {
        let item = menus::menu_items(&self.menu)
            .into_iter()
            .nth(usize::from(!self.undoes))?;
        let (word, title) = (self.word(), item.title());
        let is_the_step =
            (title == word || title.starts_with(&format!("{word} "))) && !title.ends_with('…');
        (is_the_step && item.flag("AXEnabled") == Some(true)).then_some((item, title))
    }

    fn titles(&self) -> [String; 2] {
        let items = menus::menu_items(&self.menu);
        [0, 1].map(|i| items.get(i).map(Element::title).unwrap_or_default())
    }

    fn state(&self) -> Value {
        let [undo, redo] = self.titles();
        json!({"undo": undo, "redo": redo})
    }

    /// Logic only updates the names of its steps while the menu is OPEN: opened for an instant, then closed.
    fn refresh(&self, started: Instant) {
        if presence::key_pressed_since(started) {
            return;
        }
        self.item.press();
        let bare = self.titles();
        wait_for(6, 60, || (self.titles() != bare).then_some(()));
        self.menu.perform("AXCancel");
        pause(120);
        // Still open, it would capture the user's keys: closed again.
        let focused = self.app.element("AXFocusedUIElement");
        if focused.is_some_and(|e| e.role() == "AXMenuItem") {
            self.menu.perform("AXCancel");
            pause(120);
        }
    }
}
