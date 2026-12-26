use crate::logic::{app, menus};
use crate::macos::ax::Element;
use crate::macos::search;
use crate::macos::search::{descendant, find_described};
use crate::macos::system::pause;
use crate::shared::reply::{fail, put, Object, Outcome};
use std::time::Instant;

/// Farthest a list row moves in one call: one step per write, and each step reads the list again.
pub const LIST_MOVE_LIMIT: i64 = 128;

pub struct ListRow {
    pub element: Element,
    pub cells: Vec<String>,
}

impl ListRow {
    /// Logic draws only the rows in view, and the newest one late: the others come without their position and value.
    pub fn is_drawn(&self) -> bool {
        self.cells.iter().filter(|c| !c.is_empty()).count() >= 2
    }
}

pub fn list_window(app: &Element, suffix: &str) -> Option<Element> {
    app.windows().into_iter().find(|w| {
        let [title, subrole] = w.texts(["AXTitle", "AXSubrole"]);
        title.ends_with(suffix) && subrole == "AXStandardWindow"
    })
}

/// Every row, in the order of the table: a list longer than its window is scrolled through, then put back. A row that could
/// not be read keeps its place, not drawn.
pub fn list_rows(window: &Element) -> Vec<ListRow> {
    let mut rows = rows_in_view(window);
    let Some(bar) = scroll_bar(window).filter(|_| first_undrawn(&rows).is_some()) else {
        return rows;
    };
    let start = bar.number("AXValue");
    while let Some(missing) = first_undrawn(&rows) {
        let now = rows_around(window, &bar, missing, &rows);
        if now.len() != rows.len() {
            rows = now;
            break;
        }
        let found = now[missing].is_drawn();
        for (row, new) in rows.iter_mut().zip(now) {
            if !row.is_drawn() {
                *row = new;
            }
        }
        if !found {
            break;
        }
    }
    if let Some(start) = start {
        bar.set_number(start);
    }
    rows
}

/// One row, brought into view when needed: only a row in view has the sliders that change it.
pub fn list_row(window: &Element, index: usize) -> Option<ListRow> {
    let mut rows = rows_in_view(window);
    if !rows.get(index)?.is_drawn() {
        rows = rows_around(window, &scroll_bar(window)?, index, &rows);
    }
    rows.into_iter().nth(index).filter(ListRow::is_drawn)
}

pub fn undrawn_count(rows: &[ListRow]) -> usize {
    rows.iter().filter(|r| !r.is_drawn()).count()
}

/// For a listing: says that rows are missing from it.
pub fn note_unread(o: &mut Object, unread: usize) {
    if unread > 0 {
        put(o, "unread_rows", unread);
        put(o, "unread_note", "Logic did not give the text of these rows, even scrolled into view: they exist but are missing here");
    }
}

/// For a change: refused when part of the list is unknown.
pub fn all_read(unread: usize) -> Outcome<()> {
    if unread == 0 {
        return Ok(());
    }
    Err(fail(
        "list_not_read",
        format!("Logic did not give the text of {unread} row(s) of the list: nothing was changed. Make the list window taller, or call again"),
    ))
}

fn first_undrawn(rows: &[ListRow]) -> Option<usize> {
    rows.iter().position(|r| !r.is_drawn())
}

fn scroll_bar(window: &Element) -> Option<Element> {
    let holds_table = |e: &Element| e.child_with_role("AXTable").is_some();
    let area = descendant(window, 6, |e| e.role() == "AXScrollArea" && holds_table(e))?;
    area.children_with_role("AXScrollBar")
        .into_iter()
        .find(|b| b.size().1 > b.size().0)
}

/// Scrolls so that the row `index` is in the middle, and reads again.
fn rows_around(window: &Element, bar: &Element, index: usize, rows: &[ListRow]) -> Vec<ListRow> {
    let in_view = rows.len() - undrawn_count(rows);
    bar.set_number(scroll_value(index, in_view, rows.len()));
    let mut now = Vec::new();
    for _ in 0..8 {
        pause(60);
        now = rows_in_view(window);
        if now.get(index).is_none_or(ListRow::is_drawn) {
            break;
        }
    }
    now
}

/// The scroll bar's value, 0 to 1, that puts a row in the middle of the `in_view` rows shown.
fn scroll_value(index: usize, in_view: usize, count: usize) -> f64 {
    let hidden = count.saturating_sub(in_view).max(1) as f64;
    ((index as f64 - in_view as f64 / 2.0) / hidden).clamp(0.0, 1.0)
}

/// For each cell, the description of its first descendant that has one ("4 1 1 1", "Marker 1").
fn rows_in_view(window: &Element) -> Vec<ListRow> {
    let Some(table) = descendant(window, 6, |e| e.role() == "AXTable") else {
        return Vec::new();
    };
    table
        .children_with_role("AXRow")
        .into_iter()
        .map(|row| ListRow {
            cells: row
                .children_with_role("AXCell")
                .iter()
                .map(|cell| {
                    descendant(cell, 2, |e| e != cell && !e.description().is_empty())
                        .map(|e| e.description().trim().to_string())
                        .unwrap_or_default()
                })
                .collect(),
            element: row,
        })
        .collect()
}

pub fn position_parts(text: &str) -> Vec<i64> {
    text.split(' ').filter_map(|p| p.parse().ok()).collect()
}

pub fn slider_cells(row: &Element) -> Vec<Vec<Element>> {
    row.children_with_role("AXCell")
        .iter()
        .map(|c| search::descendants(c, 2, |e| e.role() == "AXSlider"))
        .filter(|sliders| !sliders.is_empty())
        .collect()
}

/// A row's custom "Delete" action (its name holds "Name:Delete").
pub fn delete_row(row: &Element) -> bool {
    row.actions()
        .iter()
        .find(|a| a.contains("Name:Delete"))
        .is_some_and(|a| row.perform(a) == 0)
}

/// Selects a row ALONE, then presses Delete in the list's OWN Edit menu: Logic 13.0.1 accepts the row's Delete action and
/// does nothing. Says what went wrong.
pub fn delete_by_list_menu(app: &Element, window: &Element, index: usize) -> Option<String> {
    let Some(row) = list_row(window, index) else {
        return Some("the row is no longer in the list".into());
    };
    row.element.set_flag("AXSelected", true);
    pause(200);
    let selected: Vec<usize> = rows_in_view(window)
        .iter()
        .enumerate()
        .filter(|(_, r)| r.element.flag("AXSelected") == Some(true))
        .map(|(i, _)| i)
        .collect();
    if selected != [index] {
        return Some("the row could not be selected alone: nothing was deleted".into());
    }
    let Some(edit) = find_described(window, 4, "AXMenuButton", "Edit") else {
        return Some("the list has no Edit menu: nothing was deleted".into());
    };
    app::focus(app);
    window.perform("AXRaise");
    edit.press();
    let Some(menu) = menus::visible_menu(&edit, app) else {
        return Some("the list's Edit menu did not open: nothing was deleted".into());
    };
    let Some(item) = menus::menu_item(&menu, "Delete").filter(|i| i.text("AXEnabled") != "0")
    else {
        menu.perform("AXCancel");
        return Some("Delete is not offered in the list's Edit menu: nothing was deleted".into());
    };
    item.press();
    None
}

/// Brings a slider to `target`. A write moves it by ONE step, and the row is rebuilt after each: `locate` finds it again.
/// Returns the last value read.
pub fn step_list_value(
    target: i64,
    limit: i64,
    seconds: f64,
    locate: &dyn Fn() -> Option<(Element, i64)>,
) -> Option<i64> {
    let value = || locate().map(|(_, v)| v);
    let start = Instant::now();
    let mut last = None;
    for _ in 0..limit {
        if start.elapsed().as_secs_f64() > seconds {
            break;
        }
        let Some((slider, now)) = locate() else {
            return last;
        };
        last = Some(now);
        if now == target {
            return last;
        }
        slider.set_number(target as f64);
        pause(25);
        if value() != Some(now) {
            continue;
        }
        // The table is sometimes rebuilt late: read five more times before calling it stuck.
        let moved = (0..5).any(|_| {
            pause(120);
            value().is_some_and(|v| v != now)
        });
        if !moved {
            locate()
                .map_or(slider, |(s, _)| s)
                .set_number(target as f64);
            pause(200);
            if value() == Some(now) {
                return Some(now);
            }
        }
    }
    value().or(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_scrolled_to_the_middle() {
        assert_eq!(scroll_value(0, 20, 100), 0.0);
        assert_eq!(scroll_value(50, 20, 100), 0.5);
        assert_eq!(scroll_value(99, 20, 100), 1.0);
        assert_eq!(scroll_value(3, 5, 5), 0.5);
    }

    #[test]
    fn positions() {
        assert_eq!(position_parts("4 1 1 1"), [4, 1, 1, 1]);
        assert_eq!(position_parts("4 x  2"), [4, 2]);
        assert!(position_parts("").is_empty());
    }
}
