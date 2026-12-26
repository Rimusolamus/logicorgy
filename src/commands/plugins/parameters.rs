use crate::logic::menus::titled;
use crate::logic::plugin_table::{bisect, read_row, reread, rows, table, Kind, Row};
use crate::logic::plugin_window::{base, Menu, Target};
use crate::macos::ax::Element;
use crate::shared::params;
use crate::shared::reply::{fail, number, ok, opt_number, unverified, Object, Outcome, Reply};
use crate::shared::text::same;
use serde_json::Value;

pub fn list(window: &Element, target: &Target, filter: &str) -> Reply {
    let filter = filter.to_lowercase();
    let listed: Vec<Row> = if filter.is_empty() {
        table(window)
            .iter()
            .enumerate()
            .filter_map(|(i, k)| read_row(i, k))
            .collect()
    } else {
        rows(window, |n| n.to_lowercase().contains(&filter))
    };
    let mut out = base(target, Some(window));
    out.insert("param_count".into(), listed.len().into());
    out.insert(
        "params".into(),
        listed.iter().map(|r| Value::Object(r.json())).collect(),
    );
    ok(out)
}

pub fn options(row: &Row, target: &Target, window: &Element) -> Outcome {
    let mut out = base(target, Some(window));
    out.insert("param".into(), row.name.as_str().into());
    out.insert("kind".into(), row.kind.name().into());
    match (row.kind, &row.control) {
        (Kind::Radio, _) => drop(
            out.insert(
                "options".into(),
                row.radios
                    .iter()
                    .map(Element::title)
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ),
        (Kind::Popup, Some(popup)) => {
            let menu = Menu::open(popup).ok_or_else(|| {
                fail(
                    "menu_not_opened",
                    format!("the menu of '{}' did not open", row.name),
                )
            })?;
            let titles: Vec<String> = menu
                .items()
                .into_iter()
                .map(|i| i.0)
                .filter(|t| !t.is_empty())
                .collect();
            menu.cancel();
            out.insert("options".into(), titles.into());
            out.insert("value".into(), popup.value().into());
        }
        _ => {
            return Err(fail(
                "no_options",
                format!(
                    "'{}' is a {} row, it has no list of choices",
                    row.name,
                    row.kind.name()
                ),
            ))
        }
    }
    Ok(ok(out))
}

pub fn set(row: &Row, params: &Object, target: &Target, window: &Element) -> Outcome {
    let mut out = base(target, Some(window));
    out.insert("param".into(), row.name.as_str().into());
    out.insert("kind".into(), row.kind.name().into());
    out.insert("before".into(), row.json().into());
    let choice = || {
        let option = params::text(params, &["option", "value"]);
        if option.is_empty() {
            Err(fail(
                "invalid_params",
                format!("'{}' needs `option` (use `options` to list them)", row.name),
            ))
        } else {
            Ok(option)
        }
    };
    let (requested, observed, after, verified): (Value, Value, Option<Row>, bool) = match (
        row.kind,
        &row.control,
    ) {
        (Kind::Slider, Some(slider)) => {
            if let Some(wanted) = params::double(params, &["display", "display_value"]) {
                let display = row.display.as_ref().ok_or_else(|| {
                    fail(
                        "no_display",
                        format!(
                            "'{}' has no readable display text; use `value` (raw)",
                            row.name
                        ),
                    )
                })?;
                let result = bisect(slider, display, wanted);
                let verified = result.get("verified") == Some(&Value::Bool(true));
                out.extend(result);
                out.insert(
                    "after".into(),
                    reread(window, row, |_| true).map(|r| r.json()).into(),
                );
                return Ok(if verified { ok(out) } else { unverified(out) });
            }
            let value = params::double(params, &["value", "raw"])
                .ok_or_else(|| fail("invalid_params", format!("slider '{}' needs `value` (raw units, see min/max) or `display` (displayed unit)", row.name)))?;
            out.insert("ax_error".into(), slider.set_number(value).into());
            let tolerance = (value.abs() * 0.005).max(0.51);
            let read = |r: &Row| r.control.as_ref().and_then(|c| c.number("AXValue"));
            let near = |v: Option<f64>| v.is_some_and(|v| (v - value).abs() <= tolerance);
            let after = reread(window, row, |r| near(read(r)));
            let observed = after.as_ref().and_then(read);
            (number(value), opt_number(observed), after, near(observed))
        }
        (Kind::Popup, Some(popup)) => {
            let option = choice()?;
            if !Menu::open(popup).is_some_and(|m| m.pick(|items| titled(items, &option))) {
                return Err(fail(
                    "option_not_found",
                    format!(
                        "'{option}' is not a choice of '{}' (use `options`)",
                        row.name
                    ),
                ));
            }
            let read = |r: &Row| r.control.as_ref().map(Element::value).unwrap_or_default();
            let after = reread(window, row, |r| same(&read(r), &option));
            let observed = after.as_ref().map(read).unwrap_or_default();
            let verified = same(&observed, &option);
            (option.into(), observed.into(), after, verified)
        }
        (Kind::Radio, _) => {
            let option = choice()?;
            let radio = row
                .radios
                .iter()
                .find(|r| same(&r.title(), &option))
                .ok_or_else(|| {
                    fail(
                        "option_not_found",
                        format!(
                            "'{option}' is not a choice of '{}': {}",
                            row.name,
                            row.radios
                                .iter()
                                .map(Element::title)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    )
                })?;
            radio.press();
            let after = reread(window, row, |r| {
                r.chosen().is_some_and(|c| same(&c, &option))
            });
            let observed = after.as_ref().and_then(Row::chosen).unwrap_or_default();
            let verified = same(&observed, &option);
            (option.into(), observed.into(), after, verified)
        }
        (Kind::Checkbox, Some(checkbox)) => {
            let on = params::boolean(params, &["on", "value", "enabled"]).ok_or_else(|| {
                fail(
                    "invalid_params",
                    format!("checkbox '{}' needs `on` (true/false)", row.name),
                )
            })?;
            let read = |c: &Element| c.value() == "1";
            if read(checkbox) != on {
                checkbox.press();
            }
            let after = reread(window, row, |r| r.control.as_ref().map(read) == Some(on));
            let observed = after.as_ref().and_then(|r| r.control.as_ref()).map(read);
            (on.into(), observed.into(), after, observed == Some(on))
        }
        _ => {
            return Err(fail(
                "not_writable",
                format!(
                    "'{}' is a {} row: nothing to set",
                    row.name,
                    row.kind.name()
                ),
            ))
        }
    };
    out.insert("requested".into(), requested);
    out.insert("observed".into(), observed);
    out.insert("after".into(), after.map(|r| r.json()).into());
    Ok(if verified { ok(out) } else { unverified(out) })
}
