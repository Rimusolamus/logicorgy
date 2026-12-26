use crate::logic::strips::Instrument;
use crate::logic::{menus, plugin_window, strips};
use crate::macos::ax::Element;
use crate::macos::presence;
use crate::macos::search::descendants;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{fail, number, object, ok, unverified, with, Object, Outcome, Reply};
use crate::shared::text::segments;
use serde_json::json;
use std::time::{Duration, Instant};

fn same_name(a: &str, b: &str) -> bool {
    plugin_window::name_matches(a, b) || plugin_window::name_matches(b, a)
}

/// The slot aimed at by its rank (0 = the highest): it is THE one read back. -1 is the instrument slot.
struct Chosen {
    index: i64,
    element: Element,
}

fn loaded_names(slots: &[strips::Slot]) -> Vec<String> {
    slots.iter().filter_map(|s| s.name.clone()).collect()
}

/// An empty slot (the one asked, else the first below the last plug-in), or with `replace` the slot that holds that name.
fn choose_slot(
    slots: &[strips::Slot],
    wanted: Option<usize>,
    replace: &str,
) -> Outcome<Option<usize>> {
    let name = |i: usize| slots[i].name.as_deref();
    let holds = |i: usize| name(i).is_some_and(|n| same_name(replace, n));
    if replace.is_empty() {
        return match wanted {
            Some(i) => match name(i) {
                Some(held) => Err(fail("slot_occupied", format!("slot {i} holds '{held}': use replace: '<its name>' to replace it, or another slot"))),
                None => Ok(Some(i)),
            },
            None => {
                let below = slots
                    .iter()
                    .rposition(|s| s.name.is_some())
                    .map_or(0, |i| i + 1);
                Ok((below < slots.len()).then_some(below))
            }
        };
    }
    if let Some(i) = wanted {
        if holds(i) {
            return Ok(Some(i));
        }
        let inserts: Vec<String> = (0..slots.len())
            .filter_map(|j| Some(format!("{j}:{}", name(j)?)))
            .collect();
        return Err(fail(
            "slot_mismatch",
            format!(
                "slot {i} holds '{}', not '{replace}'. Inserts: {}",
                name(i).unwrap_or("nothing"),
                inserts.join(" ")
            ),
        ));
    }
    let matching: Vec<usize> = (0..slots.len()).filter(|i| holds(*i)).collect();
    if matching.len() > 1 {
        let ranks: Vec<String> = matching.iter().map(usize::to_string).collect();
        return Err(fail(
            "insert_ambiguous",
            format!(
                "{} inserts are named '{replace}' (slots {}): add slot",
                matching.len(),
                ranks.join(", ")
            ),
        ));
    }
    Ok(matching.first().copied())
}

fn choose_instrument(
    strip: &Element,
    slots: &[strips::Slot],
    wanted: Option<usize>,
    replace: &str,
) -> Outcome<Option<Chosen>> {
    if wanted.is_some() {
        return Err(fail(
            "invalid_params",
            "give `slot` (an audio effect) or `instrument: true`, not both",
        ));
    }
    let element = match strips::instrument(strip, slots) {
        Instrument::Empty => {
            if !replace.is_empty() {
                return Err(fail(
                    "slot_mismatch",
                    "the instrument slot is empty: nothing to replace",
                ));
            }
            strip
                .children()
                .into_iter()
                .find(|e| e.role() == "AXButton" && e.help().starts_with("Instrument slot"))
        }
        Instrument::Loaded(name) => {
            if replace.is_empty() || !same_name(replace, &name) {
                return Err(fail("slot_occupied", format!("the instrument slot holds '{name}': use replace: '{name}' to replace it (its sound is lost)")));
            }
            strips::instrument_element(strip, slots)
        }
        Instrument::Absent | Instrument::Unknown => {
            return Err(fail("instrument_not_found", "this strip has no readable instrument slot (not an instrument track, or out of view: make the Mixer taller)"));
        }
    };
    Ok(element.map(|element| Chosen { index: -1, element }))
}

/// The plug-in menu is the one that offers "Dynamics" or "No Plug-in": a submenu can open on its own under the mouse.
fn plugin_menu(app: &Element, opener: &Element, instrument: bool) -> Option<Element> {
    let open_menus = |root: &Element, depth: usize| {
        descendants(root, depth, |e| {
            e.role() == "AXMenu" && menus::is_on_screen(e)
        })
    };
    let mut candidates = Vec::new();
    let mut node = Some(opener.clone());
    for _ in 0..8 {
        let Some(current) = node else { break };
        candidates.extend(open_menus(&current, 2));
        node = current.parent();
    }
    candidates.extend(open_menus(app, 3));
    candidates.into_iter().find(|menu| {
        let titles = menus::item_titles(menu);
        let offers = |title: &str| titles.iter().any(|t| t == title);
        offers("Dynamics") || offers("No Plug-in") || instrument && offers("AU Instruments")
    })
}

enum MenuFailure {
    Final(String),
    Retry(String),
}

fn pick_plugin(root: &Element, path: &[String], configuration: &str) -> Result<(), MenuFailure> {
    let walk = || {
        let mut current = root.clone();
        for (i, segment) in path.iter().enumerate() {
            let last = i == path.len() - 1;
            let item = menus::menu_item(&current, segment).ok_or_else(|| {
                let mut offered = menus::item_titles(&current);
                offered.truncate(30);
                MenuFailure::Final(format!(
                    "'{segment}' not in the menu; offered: {}",
                    offered.join(", ")
                ))
            })?;
            if last && item.child_with_role("AXMenu").is_none() {
                item.press();
                return Ok(());
            }
            let sub = menus::open_submenu(&item).ok_or_else(|| {
                MenuFailure::Retry(format!("submenu of '{segment}' did not open"))
            })?;
            if !last {
                current = sub;
                continue;
            }
            // The last level is the channel configuration (Stereo, Mono, Mono->Stereo, Dual Mono).
            let offered = menus::item_titles(&sub);
            let wanted = if !configuration.is_empty() {
                configuration
            } else if offered.iter().any(|c| c == "Stereo") {
                "Stereo"
            } else if let [only] = &offered[..] {
                only
            } else {
                ""
            };
            let leaf = (!wanted.is_empty())
                .then(|| menus::menu_item(&sub, wanted))
                .flatten()
                .ok_or_else(|| {
                    MenuFailure::Final(format!(
                        "choose configuration among: {}",
                        offered.join(", ")
                    ))
                })?;
            leaf.press();
        }
        Ok(())
    };
    let result = walk();
    if result.is_err() {
        root.perform("AXCancel");
    }
    result
}

/// Choosing a plug-in in the "list" menu of a loaded slot replaces it.
pub fn insert_command(app: &Element, params: &Object) -> Outcome {
    let path = segments(&params::text(params, &["path", "plugin"]));
    let replace = params::text(params, &["replace"]);
    let configuration = params::text(params, &["configuration"]);
    let Some(leaf_name) = path.last() else {
        return Err(fail(
            "invalid_params",
            "insert requires path: 'Dynamics > Compressor' or 'Audio Units > Maker > Plugin'",
        ));
    };
    if !params::confirmed(params) {
        let what = if replace.is_empty() {
            String::new()
        } else {
            format!(" (REPLACES '{replace}')")
        };
        return Err(fail(
            "confirmation_required",
            format!("insert changes the strip's plug-ins{what}: call again with confirmed: true"),
        ));
    }
    let strips = strips::mixer_strips(app);
    let index = chosen_strip(params, &strips)?;
    let strip = Strip {
        app,
        first: &strips[index],
        index,
        name: strips[index].description(),
    };
    let before = loaded_names(&strips::insert_slots(&strip.now()));
    let slots = strips::insert_slots(strip.first);
    let wanted_slot = chosen_slot(params, slots.len())?;
    let instrument = params::boolean(params, &["instrument"]) == Some(true);
    let chosen = if instrument {
        choose_instrument(strip.first, &slots, wanted_slot, &replace)?
    } else {
        choose_slot(&slots, wanted_slot, &replace)?.map(|i| Chosen {
            index: i as i64,
            element: slots[i].element.clone(),
        })
    };
    let target = chosen.and_then(|c| {
        let opener = if replace.is_empty() {
            c.element.clone()
        } else {
            c.element
                .children()
                .into_iter()
                .find(|e| e.description() == "list")?
        };
        Some((c.index, opener))
    });
    let (chosen_index, opener) = target.ok_or_else(|| {
        fail(
            "slot_not_found",
            if replace.is_empty() {
                format!("no empty audio insert slot visible on this strip (inserts: {before:?})")
            } else {
                format!("no insert named '{replace}' on this strip (inserts: {before:?})")
            },
        )
    })?;
    let insertion = Insertion {
        strip,
        plugin: leaf_name,
        replace: &replace,
        instrument,
        slot: chosen_index,
        before,
    };
    let mut last_error = String::new();
    for attempt in 1..=2 {
        let started = Instant::now();
        presence::keyboard_is_quiet();
        let waited = quarter_seconds(started.elapsed());
        let windows_before = app.windows();
        opener.press();
        let Some(root) = wait_for(20, 100, || plugin_menu(app, &opener, instrument)) else {
            last_error = format!("the plug-in menu did not open (attempt {attempt}, waited {waited:?} s for a quiet keyboard)");
            continue;
        };
        match pick_plugin(&root, &path, &configuration) {
            Ok(()) => {}
            Err(MenuFailure::Final(why)) => {
                last_error = why;
                break;
            }
            Err(MenuFailure::Retry(why)) => {
                last_error = why;
                continue;
            }
        }
        let (done, after) = insertion.wait_for_result(&windows_before);
        return Ok(insertion.report(done, after, waited));
    }
    Err(fail("insert_failed", last_error))
}

fn chosen_strip(params: &Object, strips: &[Element]) -> Outcome<usize> {
    let name = params::text(params, &["strip", "name"]);
    if name.is_empty() {
        return params::int(params, &["track", "index"])
            .and_then(|t| usize::try_from(t).ok())
            .filter(|t| *t < strips.len())
            .ok_or_else(|| fail("invalid_params", "insert requires strip (exact name) or track (mixer index); the mixer must be shown (panel {name: Mixer})"));
    }
    let hits: Vec<usize> = (0..strips.len())
        .filter(|i| strips[*i].description() == name)
        .collect();
    let code = match hits[..] {
        [only] => return Ok(only),
        [] => "strip_not_found",
        _ => "strip_name_ambiguous",
    };
    Err(fail(
        code,
        format!(
            "{} mixer strips named '{name}': use track (mixer index) instead",
            hits.len()
        ),
    ))
}

fn chosen_slot(params: &Object, count: usize) -> Outcome<Option<usize>> {
    let Some(n) = params::int(params, &["slot"]) else {
        return Ok(None);
    };
    match usize::try_from(n) {
        Ok(slot) if slot < count => Ok(Some(slot)),
        _ => Err(fail(
            "slot_out_of_range",
            format!("slot {n} is out of range: {count} insert slots on this strip (0 = top)"),
        )),
    }
}

/// Logic REBUILDS the strip after an insert (the old element is empty): a fresh one is read each time.
struct Strip<'a> {
    app: &'a Element,
    first: &'a Element,
    index: usize,
    name: String,
}

impl Strip<'_> {
    fn now(&self) -> Element {
        let now = strips::mixer_strips(self.app);
        let mut same = now.iter().filter(|s| s.description() == self.name);
        match (same.next(), same.next()) {
            (Some(only), None) => only.clone(),
            _ => now.get(self.index).unwrap_or(self.first).clone(),
        }
    }
}

struct Insertion<'a> {
    strip: Strip<'a>,
    /// The last title of the menu path; "No Plug-in" removes what is there.
    plugin: &'a str,
    replace: &'a str,
    instrument: bool,
    slot: i64,
    before: Vec<String>,
}

impl Insertion<'_> {
    fn is_removal(&self) -> bool {
        self.plugin.to_lowercase() == "no plug-in"
    }

    /// The slot aimed at is read until it shows the expected result. An empty reading (strip being rebuilt) does not count.
    fn wait_for_result(&self, windows_before: &[Element]) -> (bool, Vec<String>) {
        let mut after = self.before.clone();
        for _ in 0..12 {
            pause(200);
            let strip = self.strip.now();
            let slots = strips::insert_slots(&strip);
            let done = if self.instrument {
                match strips::instrument(&strip, &slots) {
                    Instrument::Loaded(name) => !self.is_removal() && same_name(self.plugin, &name),
                    Instrument::Empty => self.is_removal(),
                    _ => false,
                }
            } else if slots.is_empty() {
                false
            } else {
                after = loaded_names(&slots);
                if self.is_removal() {
                    is_one_fewer(&self.before, &after, self.replace)
                } else {
                    let grown = usize::from(self.replace.is_empty());
                    self.holds_plugin(&slots, windows_before)
                        && after.len() == self.before.len() + grown
                }
            };
            if done {
                return (true, after);
            }
        }
        (false, after)
    }

    fn holds_plugin(&self, slots: &[strips::Slot], windows_before: &[Element]) -> bool {
        let slot = usize::try_from(self.slot).ok().and_then(|i| slots.get(i));
        let Some(shown) = slot.and_then(|s| s.name.as_deref()) else {
            return false;
        };
        // A short Mixer hides the names: the window Logic opens for the new plug-in tells.
        same_name(self.plugin, shown)
            || shown == "audio plug-in"
                && plugin_window::opened_since(
                    self.strip.app,
                    windows_before,
                    &self.strip.name,
                    self.plugin,
                )
    }

    fn report(&self, done: bool, after: Vec<String>, waited: f64) -> Reply {
        let (plugin, replace, slot) = (self.plugin, self.replace, self.slot);
        let mut o = object(json!({
            "tool": "logic", "command": "insert", "strip": self.strip.name, "slot": slot, "track": self.strip.index,
            "inserts_before": self.before, "inserts_after": after, "keyboard_wait_s": number(waited),
            "replaced": (!replace.is_empty()).then_some(replace),
        }));
        if self.is_removal() {
            o.insert("removed".into(), done.into());
        }
        if self.instrument {
            o = with(o, json!({"instrument": true, "slot": null}));
        }
        if done {
            return ok(o);
        }
        let hint = if self.is_removal() {
            format!(
                "the strip does not read as one '{replace}' fewer: read it again before retrying"
            )
        } else {
            format!("'{plugin}' was not read in slot {slot} after the menu: read the strip again before retrying")
        };
        unverified(with(o, json!({"hint": hint})))
    }
}

fn is_one_fewer(before: &[String], after: &[String], name: &str) -> bool {
    let of_that_name = |list: &[String]| list.iter().filter(|n| same_name(name, n)).count();
    after.len() + 1 == before.len() && of_that_name(after) + 1 == of_that_name(before)
}

fn quarter_seconds(d: Duration) -> f64 {
    (d.as_secs_f64() * 4.0).floor() / 4.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_takes_one_of_that_name() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let before = list(&["Compressor", "Channel EQ", "Compressor"]);
        assert!(is_one_fewer(
            &before,
            &list(&["Channel EQ", "Compressor"]),
            "Compressor"
        ));
        assert!(!is_one_fewer(
            &before,
            &list(&["Compressor", "Compressor"]),
            "Compressor"
        ));
        assert!(!is_one_fewer(&before, &before, "Compressor"));
    }
}
