//! tempo_event: the tempo map, through the Tempo List window.

use crate::commands::menus::local;
use crate::logic::control_bar;
use crate::logic::lists::{
    all_read, delete_by_list_menu, delete_row, list_row, list_rows, list_window, note_unread,
    position_parts, slider_cells, step_list_value, undrawn_count, ListRow, LIST_MOVE_LIMIT,
};
use crate::logic::own_windows::close_window;
use crate::macos::ax::Element;
use crate::macos::search::find_described;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{
    base, fail, hinted, needs_confirmation, number, object, ok, put, Object, Outcome, Reply,
};
use crate::shared::text::spaced;
use serde_json::{json, Value};

/// A tempo as the Tempo List shows it: whole part, then four decimals of one digit each.
fn tempo_digits(bpm: f64) -> (i64, [i64; 4]) {
    let scaled = (bpm * 10000.0).round() as i64;
    let fraction = scaled % 10000;
    (
        scaled / 10000,
        [
            fraction / 1000,
            fraction / 100 % 10,
            fraction / 10 % 10,
            fraction % 10,
        ],
    )
}

/// 123 and not 123.0, 123.63 and not 123.6300.
pub fn tempo_text(bpm: f64) -> String {
    if bpm == bpm.round() {
        return (bpm as i64).to_string();
    }
    format!("{bpm:.4}").trim_end_matches('0').to_string()
}

struct TempoInfo {
    /// Its place in the Tempo List, from 0.
    index: usize,
    row: Element,
    position: Vec<i64>,
    bpm_text: String,
}

impl TempoInfo {
    fn bpm(&self) -> Option<f64> {
        self.bpm_text.parse().ok()
    }
}

fn tempo_info(index: usize, r: ListRow) -> Option<TempoInfo> {
    let mut described = r.cells.iter().filter(|c| !c.is_empty());
    let (position, bpm) = (described.next()?, described.next()?);
    Some(TempoInfo {
        index,
        position: position_parts(position),
        bpm_text: bpm.replace(',', "."),
        row: r.element,
    })
}

fn tempo_events(window: &Element) -> Vec<TempoInfo> {
    list_rows(window)
        .into_iter()
        .enumerate()
        .filter_map(|(index, r)| tempo_info(index, r))
        .collect()
}

fn event_at(window: &Element, index: usize) -> Option<TempoInfo> {
    tempo_info(index, list_row(window, index)?)
}

enum Action {
    List,
    Create(f64),
    Set(f64),
    Move(i64),
    Delete,
}

fn read_action(p: &Object) -> Outcome<(String, i64, Action)> {
    let invalid = |hint: &str| fail("invalid_params", hint);
    let name = params::action_name(p);
    if !["list", "create", "set", "move", "delete"].contains(&name.as_str()) {
        return Err(invalid("tempo_event action: list (default) | create {bar, bpm} | set {bar, bpm} | move {bar, to_bar} | delete {bar}; bpm = 5..990, up to 4 decimals; bar = the bar where the tempo event starts; all but list need confirmed: true"));
    }
    if name == "list" {
        return Ok((name, 0, Action::List));
    }
    if !params::confirmed(p) {
        return Err(needs_confirmation(format!(
            "tempo_event {name} changes the project tempo map: call again with confirmed: true"
        )));
    }
    let bar_of = |key: &str| params::int(p, &[key]).filter(|b| (1..=9999).contains(b));
    let bar = bar_of("bar").ok_or_else(|| invalid("bar must be 1..9999"))?;
    let bpm = || {
        params::double(p, &["bpm"])
            .filter(|v| (5.0..=990.0).contains(v))
            .map(|v| (v * 10000.0).round() / 10000.0)
            .ok_or_else(|| invalid("bpm must be a number from 5 to 990 (up to 4 decimals)"))
    };
    let action = match name.as_str() {
        "create" => Action::Create(bpm()?),
        "set" => Action::Set(bpm()?),
        "move" => {
            let to = bar_of("to_bar")
                .filter(|t| *t != bar)
                .ok_or_else(|| invalid("to_bar must be 1..9999 and differ from bar"))?;
            if (to - bar).abs() > LIST_MOVE_LIMIT {
                return Err(invalid(&format!("a tempo event moves at most {LIST_MOVE_LIMIT} bars per call (one step per write): move it in several calls")));
            }
            Action::Move(to)
        }
        _ => Action::Delete,
    };
    Ok((name, bar, action))
}

pub fn tempo_event_command(app: &Element, main: &Element, p: &Object) -> Outcome {
    let (name, bar, action) = read_action(p)?;
    let find_list = || list_window(app, " - Tempo");
    let already_open = find_list();
    let opened_by_us = already_open.is_none();
    let list = match already_open {
        Some(list) => list,
        None => {
            // The bar's Edit menu is only complete with Logic in front: the LOCAL Edit menu of the Tracks area is used.
            let menu = object(
                json!({"menu": "Edit", "area": "tracks", "path": "Tempo > Show Tempo List", "confirmed": true}),
            );
            let opened = local::local_menu_command(app, main, &menu)?;
            if opened.is_error {
                return Ok(opened);
            }
            wait_for(30, 100, find_list)
                .ok_or_else(|| fail("window_not_found", "the Tempo List window did not open"))?
        }
    };
    let result = run(app, main, &list, &name, bar, action);
    if opened_by_us {
        close_window(&list);
    }
    result
}

fn listing(list: &Element) -> Vec<Value> {
    tempo_events(list)
        .iter()
        .map(|e| {
            json!({
                "bar": e.position.first().copied().unwrap_or(0),
                "position": spaced(&e.position),
                "bpm": number(e.bpm().unwrap_or(0.0)),
            })
        })
        .collect()
}

fn rows_at(list: &Element, bar: i64) -> Vec<usize> {
    tempo_events(list)
        .iter()
        .filter(|e| e.position.first() == Some(&bar))
        .map(|e| e.index)
        .collect()
}

fn only_row_at(list: &Element, bar: i64) -> Outcome<usize> {
    match rows_at(list, bar).as_slice() {
        [row] => Ok(*row),
        rows => Err(fail(
            "event_not_found",
            format!("{} tempo events start in bar {bar} (see list)", rows.len()),
        )),
    }
}

/// Sliders of a row: cell 0 = position, cell 1 = tempo (the first ones = whole part, the last four = the decimals).
fn sliders(event: &TempoInfo, cell: usize) -> Vec<Element> {
    slider_cells(&event.row)
        .into_iter()
        .nth(cell)
        .unwrap_or_default()
}

/// Whole part, then each decimal, digit by digit, and all read again. Up to three passes: the table is rebuilt after each
/// write, and when Logic is late one step looks like a stop. A pass that is already right costs nothing.
fn set_bpm(list: &Element, row: usize, bpm: f64) -> bool {
    let (whole, decimals) = tempo_digits(bpm);
    let event = || event_at(list, row);
    let reached = || {
        event()
            .and_then(|e| e.bpm())
            .is_some_and(|v| (v - bpm).abs() < 0.00005)
    };
    for pass in 0..3 {
        if pass > 0 {
            pause(400);
        }
        step_list_value(whole, 1200, 90.0, &|| {
            let e = event()?;
            let value = e.bpm_text.split('.').next()?.parse().ok()?;
            Some((sliders(&e, 1).into_iter().next()?, value))
        });
        for (place, digit) in decimals.into_iter().enumerate() {
            // Counted from the end: the whole part has two or three sliders, as the tempo has two or three digits.
            step_list_value(digit, 12, 10.0, &|| {
                let mut all = sliders(&event()?, 1);
                if all.len() < 5 {
                    return None;
                }
                let slider = all.swap_remove(all.len() - 4 + place);
                let value = slider.value().parse().ok()?;
                Some((slider, value))
            });
        }
        if reached() {
            return true;
        }
    }
    reached()
}

fn run(
    app: &Element,
    main: &Element,
    list: &Element,
    name: &str,
    bar: i64,
    action: Action,
) -> Outcome {
    let mut o = base("tempo_event");
    put(&mut o, "action", name);
    let unread = undrawn_count(&list_rows(list));
    if let Action::List = action {
        note_unread(&mut o, unread);
        let events = listing(list);
        put(&mut o, "count", events.len());
        put(&mut o, "events", events);
        return Ok(ok(o));
    }
    all_read(unread)?;
    put(&mut o, "before", listing(list));
    let finish = |mut o: Object, problem: Option<String>| -> Reply {
        put(&mut o, "after", listing(list));
        match problem {
            None => ok(o),
            Some(hint) => hinted(o, hint),
        }
    };
    match action {
        Action::List => unreachable!("answered above"),
        Action::Create(bpm) => {
            if !rows_at(list, bar).is_empty() {
                return Err(fail(
                    "event_exists",
                    format!("a tempo event already starts in bar {bar}: use set"),
                ));
            }
            let Some(create) = find_described(list, 4, "AXButton", "Create new Tempo Event") else {
                return Err(fail(
                    "control_not_found",
                    "the 'Create new Tempo Event' button was not found",
                ));
            };
            let playhead = control_bar::Playhead::read(main);
            let (reached, position) = control_bar::goto_bar(main, bar, 1);
            if !reached {
                playhead.restore();
                return Err(fail(
                    "goto_failed",
                    control_bar::not_reached(bar, &position),
                ));
            }
            let count = tempo_events(list).len();
            create.press();
            wait_for(20, 150, || {
                (tempo_events(list).len() == count + 1).then_some(())
            });
            playhead.restore();
            let Ok(row) = only_row_at(list, bar) else {
                return Ok(finish(
                    o,
                    Some(format!("no new tempo event at bar {bar} in the Tempo List")),
                ));
            };
            let good = set_bpm(list, row, bpm);
            Ok(finish(
                o,
                (!good).then(|| {
                    format!(
                        "the event was created but its tempo did not read back as exactly {}",
                        tempo_text(bpm)
                    )
                }),
            ))
        }
        Action::Set(bpm) => {
            let row = only_row_at(list, bar)?;
            let good = set_bpm(list, row, bpm);
            Ok(finish(
                o,
                (!good)
                    .then(|| format!("the tempo did not read back as exactly {}", tempo_text(bpm))),
            ))
        }
        Action::Move(to_bar) => {
            let row = only_row_at(list, bar)?;
            if row == 0 {
                return Err(fail(
                    "refused",
                    "the first tempo event is the project tempo: it is not moved",
                ));
            }
            // No other event on the way: the order of the rows does not change, so the row is followed by its rank.
            let before = tempo_events(list);
            let way = bar.min(to_bar)..=bar.max(to_bar);
            let blocker = before.iter().enumerate().find(|(i, e)| {
                *i != row && way.contains(&e.position.first().copied().unwrap_or(0))
            });
            if let Some((_, blocker)) = blocker {
                return Err(fail("event_in_the_way", format!("the tempo event at {} is on the way between bar {bar} and bar {to_bar}: move or delete it first", spaced(&blocker.position))));
            }
            let reached = step_list_value(to_bar, LIST_MOVE_LIMIT + 8, 90.0, &|| {
                let event = event_at(list, row)?;
                Some((
                    sliders(&event, 0).into_iter().next()?,
                    *event.position.first()?,
                ))
            });
            let after = tempo_events(list);
            let others_same = after.len() == before.len()
                && before.iter().zip(&after).enumerate().all(|(i, (b, a))| {
                    b.bpm_text == a.bpm_text && (i == row || b.position == a.position)
                });
            let problem = if reached != Some(to_bar) {
                Some(format!(
                    "the tempo event stopped at bar {}",
                    reached.map_or("?".into(), |b| b.to_string())
                ))
            } else {
                (!others_same)
                    .then(|| "another tempo event changed: compare before / after".to_string())
            };
            Ok(finish(o, problem))
        }
        Action::Delete => {
            let row = only_row_at(list, bar)?;
            let events = tempo_events(list);
            if row == 0 || events.len() <= 1 {
                return Err(fail("refused", "the first tempo event is the project tempo: it is never deleted (use tempo {bpm})"));
            }
            let shorter = || (tempo_events(list).len() == events.len() - 1).then_some(());
            let by_row = event_at(list, row).is_some_and(|e| delete_row(&e.row))
                && wait_for(8, 100, shorter).is_some();
            let mut problem = None;
            if !by_row {
                problem = delete_by_list_menu(app, list, row);
                if problem.is_none() && wait_for(15, 100, shorter).is_none() {
                    problem = Some("the Tempo List did not lose one row".into());
                }
                put(&mut o, "via", "Edit > Delete of the Tempo List");
            }
            Ok(finish(o, problem))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_digits_for_the_tempo_list() {
        assert_eq!(tempo_digits(123.63), (123, [6, 3, 0, 0]));
        assert_eq!(tempo_digits(98.0625).1, [0, 6, 2, 5]);
        assert_eq!(tempo_digits(124.0).1, [0, 0, 0, 0]);
        assert_eq!(tempo_digits(141.9999), (141, [9, 9, 9, 9]));
        assert_eq!(tempo_text(123.0), "123");
        assert_eq!(tempo_text(123.63), "123.63");
        assert_eq!(tempo_text(98.0625), "98.0625");
    }

    #[test]
    fn actions_are_checked_first() {
        let read = |v: Value| {
            read_action(v.as_object().unwrap())
                .map(|(name, bar, _)| (name, bar))
                .map_err(|r| r.body["error"].as_str().unwrap().to_string())
        };
        assert_eq!(read(json!({})), Ok(("list".into(), 0)));
        assert_eq!(
            read(json!({"action": "delete", "bar": 4})),
            Err("confirmation_required".into())
        );
        assert_eq!(
            read(json!({"action": "set", "bar": 4, "bpm": 4, "confirmed": true})),
            Err("invalid_params".into())
        );
        assert_eq!(
            read(json!({"action": "move", "bar": 4, "to_bar": 400, "confirmed": true})),
            Err("invalid_params".into())
        );
        assert_eq!(
            read(json!({"action": "move", "bar": 4, "to_bar": 9, "confirmed": true})),
            Ok(("move".into(), 4))
        );
    }
}
