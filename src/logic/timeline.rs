use crate::logic::regions;
use crate::macos::ax::Element;
use crate::shared::reply::{fail, Reply};

/// Bar 1 = the start of bar 1. The fraction supposes 4 beats, 16 divisions, 3840 ticks a bar.
fn bar_position(bars: i64, beats: Option<i64>, divisions: Option<i64>, ticks: Option<i64>) -> f64 {
    let part = |n: Option<i64>, of: f64| (n.unwrap_or(1) - 1) as f64 / of;
    bars as f64 + part(beats, 4.0) + part(divisions, 16.0) + part(ticks, 3840.0)
}

/// "66 bars 2 beats 2 divisions 13 ticks": the position, whether it is a whole bar, and the text after it.
fn parse_place(text: &str) -> Option<(f64, bool, &str)> {
    fn unit<'a>(text: &'a str, name: &str) -> Option<(i64, &'a str)> {
        let digits = text.find(|c: char| !c.is_ascii_digit())?;
        let n = text[..digits].parse().ok()?;
        let rest = text[digits..].strip_prefix(' ')?.strip_prefix(name)?;
        Some((n, rest.strip_prefix('s').unwrap_or(rest)))
    }
    let (bars, mut rest) = unit(text, "bar")?;
    let parts = ["beat", "division", "tick"].map(|name| {
        let (n, after) = rest.strip_prefix(' ').and_then(|r| unit(r, name))?;
        rest = after;
        Some(n)
    });
    let whole = parts.iter().all(Option::is_none);
    Some((
        bar_position(bars, parts[0], parts[1], parts[2]),
        whole,
        rest,
    ))
}

/// Start, end, and whether both are whole bars, from "Region starts at 1 bar  and ends at 9 bars , …".
pub fn region_bounds(help: &str) -> Option<(f64, f64, bool)> {
    help.match_indices("starts at ").find_map(|(at, start)| {
        let (from, whole_start, rest) = parse_place(&help[at + start.len()..])?;
        let trimmed = rest.trim_start();
        if trimmed.len() == rest.len() {
            return None;
        }
        let (to, whole_end, rest) = parse_place(trimmed.strip_prefix("and ends at ")?)?;
        (rest.trim_start().starts_with(',') && to > from).then_some((
            from,
            to,
            whole_start && whole_end,
        ))
    })
}

/// x of bar 1 and pixels per bar, read on a region with whole-bar bounds (exact), else on any region (a project made of
/// imported audio has none on whole bars).
pub fn timeline_scale(main: &Element) -> Option<(f64, f64)> {
    let mut fallback = None;
    for region in regions::all_regions(main) {
        let Some((start, end, whole)) = region_bounds(&region.help()) else {
            continue;
        };
        let f = region.frame();
        if f.width <= 8.0 {
            continue;
        }
        let per_bar = f.width / (end - start);
        let scale = (f.x - (start - 1.0) * per_bar, per_bar);
        if whole {
            return Some(scale);
        }
        fallback = fallback.or(Some(scale));
    }
    fallback
}

pub fn bar_x(scale: (f64, f64), bar: f64) -> f64 {
    scale.0 + (bar - 1.0) * scale.1
}

pub fn region_span(region: &Element) -> String {
    let help = region.help();
    let span = help.split(" ,").next().unwrap_or_default();
    span.replace("  ", " ").trim().to_string()
}

pub fn no_scale(instead: &str) -> Reply {
    fail(
        "no_timeline_scale",
        format!("no visible region with whole-bar boundaries to measure the timeline: {instead}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_bounds_read_whole_and_fractional_bars() {
        let whole = "Region starts at 1 bar  and ends at 9 bars , MIDI region. An editable object…";
        assert_eq!(region_bounds(whole), Some((1.0, 9.0, true)));
        let audio = "Region starts at 1 bar  and ends at 66 bars 2 beats 2 divisions 13 ticks , Audio region. An editable object…";
        let (start, end, is_whole) = region_bounds(audio).unwrap();
        assert_eq!((start, is_whole), (1.0, false));
        assert!((end - 66.3156).abs() < 0.0005);
        assert_eq!(region_bounds("Audio region."), None);
        assert_eq!(
            region_bounds("Region starts at 9 bars  and ends at 2 bars , x"),
            None
        );
        assert_eq!(
            region_bounds("Region starts at 4 beats  and ends at 2 bars , x"),
            None
        );
    }
}
