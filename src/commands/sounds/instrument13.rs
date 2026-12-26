use crate::logic::browser::{
    begin_browser13, browser13_choose, browser13_close_names, browser13_exact_row,
    browser13_name_filter, browser13_parts, browser13_remove_filter, browser13_row, end_browser13,
};
use crate::macos::ax::Element;
use crate::macos::system::pause;
use crate::shared::reply::{fail, merged, object, ok, unverified, Outcome};
use serde_json::json;

/// The caller has selected the track, alone.
pub fn instrument_browser13(
    app: &Element,
    main: &Element,
    name: &str,
    track_before: &str,
    selected_track_names: impl Fn() -> Vec<String>,
) -> Outcome {
    let session = begin_browser13(app, main, true, true)?;
    let zone = &session.zone;
    let give_up = |code: &str, hint: String| {
        end_browser13(app, main, &session, &[]);
        Err(fail(code, hint))
    };
    let switch_to = |category: &str| {
        let parts = browser13_parts(zone);
        let found = parts.category(category);
        if let Some(b) = found {
            b.press();
            pause(400);
        }
        found.is_some()
    };
    if !browser13_name_filter(app, zone, name) {
        return give_up(
            "library_unavailable",
            format!("the Logic 13 Browser did not offer its 'Name Contains' search for '{name}'"),
        );
    }
    let (mut row, seen) = browser13_exact_row(zone, name);
    let mut category = "Instruments";
    if row.is_none() {
        // An AUDIO patch ("Natural Vocal") is under "Effects".
        browser13_remove_filter(zone, name);
        if switch_to("Effects") {
            if browser13_name_filter(app, zone, name) {
                row = browser13_exact_row(zone, name).0;
                if row.is_some() {
                    category = "Effects";
                } else {
                    browser13_remove_filter(zone, name);
                }
            }
            if row.is_none() {
                switch_to("Instruments");
            }
        }
    }
    if row.is_none() {
        let near = if seen.is_empty() {
            browser13_close_names(app, zone, name)
        } else {
            seen
        };
        let cleared = if session.removed_filters.is_empty() {
            String::new()
        } else {
            format!(
                " (Browser filters removed before searching: {})",
                session.removed_filters.join(", ")
            )
        };
        return give_up("patch_not_found", format!("no instrument sound named '{name}' in the Logic 13 Browser. Closest results: {}{cleared}", near.join(", ")));
    }
    // The sound is ALREADY the Browser's selection (just loaded on another track): Logic 13 then ignores that it is chosen
    // again, even after clearing the selection. A category round trip makes it forget. Nothing is loaded on the way.
    let stuck = browser13_exact_row(zone, name)
        .0
        .is_some_and(|r| r.flag("AXSelected") == Some(true) && !browser13_row(&r).1);
    if stuck {
        browser13_remove_filter(zone, name);
        switch_to(if category == "Instruments" {
            "Effects"
        } else {
            "Instruments"
        });
        switch_to(category);
        if !browser13_name_filter(app, zone, name) || browser13_exact_row(zone, name).0.is_none() {
            return give_up("library_unavailable", format!("'{name}' was already the Browser's selection; after switching category to make Logic forget it, the sound could not be found again: nothing loaded"));
        }
    }
    let focused = browser13_choose(app, zone, name, "instrument")?;
    let track_after = selected_track_names()
        .into_iter()
        .next()
        .unwrap_or_default();
    end_browser13(app, main, &session, &[name.to_string()]);
    let mut o = object(json!({
        "tool": "logic", "command": "instrument", "requested": name, "exact_matches": 1, "browser_category": category,
        "track_before": track_before, "track_after": track_after, "logic": "13 (Browser)", "verify_source": "browser_row_marked_focused",
    }));
    if !session.removed_filters.is_empty() {
        o.insert(
            "browser_filters_removed".into(),
            session.removed_filters.into(),
        );
    }
    if stuck {
        o.insert("browser_note".into(), "this sound was already the Browser's selection: a category round trip made Logic take it again".into());
    }
    Ok(if focused {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": "the sound was chosen in the Browser but its row did not read back as the track's sound"}),
        ))
    })
}
