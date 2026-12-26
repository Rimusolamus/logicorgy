use crate::commands::sounds::disk_scan::{library_disk_scan, save_library_inventory};
use crate::logic::browser::{
    begin_browser13, browser13_apply_tag, browser13_choose, browser13_close_names, browser13_count,
    browser13_exact_row, browser13_name_filter, browser13_names, browser13_parts,
    browser13_remove_filter, browser13_tags, end_browser13, TagGroup, BROWSER13_GROUP_NAMES,
};
use crate::logic::tracks::selected_headers;
use crate::macos::ax::Element;
use crate::shared::params;
use crate::shared::reply::{fail, merged, object, ok, unverified, Object, Outcome};
use crate::shared::text::same;
use serde_json::{json, Value};

fn tag_rows(groups: &[TagGroup]) -> Vec<Value> {
    groups
        .iter()
        .map(|(group, tags)| json!({"group": group, "tags": tags}))
        .collect()
}

/// Logic 13 has no folders but TAGS (Instruments: Bass, Piano…; Genre: House…). A path is made of tags, preceded if needed
/// by their group ("Genre/House"), then a tag (its sounds are listed) or the name of a sound. A segment that is neither (a
/// Logic 12 folder) is ignored and reported.
pub fn library13_command(
    app: &Element,
    main: &Element,
    params: &Object,
    segments: &[String],
    wants_load: bool,
    scan_mode: Option<&str>,
) -> Outcome {
    let read_only = segments.is_empty() && scan_mode.is_none();
    let session = begin_browser13(app, main, wants_load, !read_only)?;
    let mut ours: Vec<String> = Vec::new();
    let mut o = object(json!({"tool": "logic", "command": "library", "logic": "13 (Browser)"}));
    if !session.removed_filters.is_empty() {
        o.insert(
            "browser_filters_removed".into(),
            session.removed_filters.clone().into(),
        );
    }
    if session.opened_by_us {
        o.insert(
            "panel_note".into(),
            "the Browser was hidden: it was shown for this call and hidden again".into(),
        );
    }
    let mut question_open = false;
    let zone = &session.zone;
    let result = match scan_mode {
        Some(mode) => {
            let mut found = library13_scan(zone, params);
            if mode == "both" {
                found.insert("disk".into(), library_disk_scan(params).into());
            }
            if params::boolean(params, &["save"]) == Some(true) {
                let saved = save_library_inventory(&found, "library-panel.json");
                found.insert("saved_to".into(), saved.into());
            }
            o.extend(found);
            o.insert("scan".into(), mode.into());
            Ok(ok(o))
        }
        None if segments.is_empty() => {
            let groups = browser13_tags(zone, None, None).0;
            let parts = browser13_parts(zone);
            let active: Vec<&String> = parts.filters.iter().map(|(t, _)| t).collect();
            Ok(ok(merged(
                &o,
                json!({
                    "category": "Instruments", "items": browser13_count(&parts), "first": browser13_names(zone, limit(params).min(50)),
                    "active_filters": active, "tags": tag_rows(&groups),
                    "note": "read only. Logic 13 files sounds by tags, not folders: library {path: 'Bass'} or {path: 'Genre/House'} lists the sounds with that tag (several tags combine: 'Bass/House'); a last segment that is a sound name tells whether it exists, and with load: true, confirmed: true loads it on the selected track",
                }),
            )))
        }
        None => {
            let place = Place { app, main, zone };
            library13_path(
                &place,
                params,
                segments,
                wants_load,
                o,
                &mut ours,
                &mut question_open,
            )
        }
    };
    // With a question of Logic open, nothing more is touched.
    if !question_open {
        end_browser13(app, main, &session, &ours);
    }
    result
}

pub fn limit(params: &Object) -> usize {
    params::int(params, &["limit"])
        .unwrap_or(200)
        .clamp(1, 20000) as usize
}

struct Place<'a> {
    app: &'a Element,
    main: &'a Element,
    zone: &'a Element,
}

fn library13_path(
    place: &Place,
    params: &Object,
    segments: &[String],
    wants_load: bool,
    mut o: Object,
    ours: &mut Vec<String>,
    question_open: &mut bool,
) -> Outcome {
    let Place { app, main, zone } = *place;
    o.insert("requested".into(), segments.join("/").into());
    let (sound, ignored) = match follow_path(app, zone, segments, ours) {
        Followed::Group(group) => {
            let tags = browser13_tags(zone, None, Some(group))
                .0
                .into_iter()
                .next()
                .map(|(_, tags)| tags)
                .unwrap_or_default();
            return Ok(ok(merged(
                &o,
                json!({"kind": "tag_group", "group": group, "tags": tags, "filters_applied": ours}),
            )));
        }
        Followed::Filters { sound, ignored } => (sound, ignored),
    };
    if !ignored.is_empty() {
        o.insert("ignored_segments".into(), ignored.clone().into());
        o.insert(
            "path_note".into(),
            "not tags of the Logic 13 Browser (Logic 12 folder names?): ignored".into(),
        );
    }
    o.insert("filters_applied".into(), ours.clone().into());

    let Some(name) = sound else {
        if !wants_load {
            return Ok(ok(filtered_sounds(zone, params, &o)));
        }
        return Err(fail(
            "not_a_patch",
            format!(
                "'{}' names tags, not a sound: nothing loaded",
                segments.join("/")
            ),
        ));
    };
    find_sound(app, zone, name, &ignored, ours)?;
    if !wants_load {
        return Ok(ok(merged(
            &o,
            json!({"kind": "patch", "name": name, "exists": true, "loadable": true, "loaded": false,
                "note": "the sound exists; it was not selected (selecting it would load it). Add load: true and confirmed: true to load it on the selected track"}),
        )));
    }
    let selected = selected_headers(main);
    let [target] = selected.as_slice() else {
        return Err(fail(
            "selection_not_single",
            format!(
                "{} tracks are selected: select exactly one (track_select) before loading a sound",
                selected.len()
            ),
        ));
    };
    let focused =
        browser13_choose(app, zone, name, "library").inspect_err(|_| *question_open = true)?;
    let after = selected_headers(main)
        .into_iter()
        .next()
        .map(|h| h.name)
        .unwrap_or_default();
    let o = merged(
        &o,
        json!({"kind": "patch", "name": name, "loaded": focused, "track_before": target.name, "track_after": after,
            "verify_source": "browser_row_marked_focused",
            "note": "the sound replaced the instrument and plug-ins of the selected track; Logic renames the track after the sound when it still had its default name"}),
    );
    Ok(if focused {
        ok(o)
    } else {
        unverified(merged(
            &o,
            json!({"hint": "the sound was chosen in the Browser but its row did not read back as the track's sound: check the track"}),
        ))
    })
}

enum Followed<'a> {
    Group(&'static str),
    Filters {
        sound: Option<&'a str>,
        ignored: Vec<String>,
    },
}

fn follow_path<'a>(
    app: &Element,
    zone: &Element,
    segments: &'a [String],
    ours: &mut Vec<String>,
) -> Followed<'a> {
    let mut group: Option<&'static str> = None;
    let mut ignored: Vec<String> = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        let is_last = i + 1 == segments.len();
        if let Some(g) = BROWSER13_GROUP_NAMES.iter().find(|g| same(g, segment)) {
            if is_last {
                return Followed::Group(g);
            }
            group = Some(g);
            continue;
        }
        let found = |ignored| Followed::Filters {
            sound: Some(segment.as_str()),
            ignored,
        };
        // The last segment is first looked for as an exact NAME, which takes a second: as a tag it unfolds the eight groups.
        if is_last && group.is_none() && browser13_name_filter(app, zone, segment) {
            if browser13_exact_row(zone, segment).0.is_some() {
                ours.push(segment.clone());
                return found(ignored);
            }
            browser13_remove_filter(zone, segment);
        }
        if let Some(shown) = browser13_apply_tag(zone, segment, group.take()) {
            ours.push(shown);
        } else if is_last {
            return found(ignored);
        } else {
            ignored.push(segment.clone());
        }
    }
    Followed::Filters {
        sound: None,
        ignored,
    }
}

fn filtered_sounds(zone: &Element, params: &Object, o: &Object) -> Object {
    let names = browser13_names(zone, limit(params));
    let count = browser13_count(&browser13_parts(zone)).unwrap_or(names.len());
    let contents: Vec<Value> = names
        .iter()
        .map(|n| json!({"name": n, "kind": "patch"}))
        .collect();
    let mut r = merged(
        o,
        json!({"kind": "tag", "count": count, "contents": contents}),
    );
    if count > names.len() {
        r.insert(
            "truncated".into(),
            format!(
                "{count} sounds, {} listed: raise limit or add a tag",
                names.len()
            )
            .into(),
        );
    }
    r
}

/// Leaves the Browser filtered on the sound, or takes its name out of the filters.
fn find_sound(
    app: &Element,
    zone: &Element,
    name: &str,
    ignored: &[String],
    ours: &mut Vec<String>,
) -> Outcome<()> {
    // Already filtered when the loop found it as it is.
    if ours.last().map(String::as_str) != Some(name) {
        if !browser13_name_filter(app, zone, name) {
            return Err(fail(
                "library_unavailable",
                format!(
                    "the Logic 13 Browser did not offer its 'Name Contains' search for '{name}'"
                ),
            ));
        }
        ours.push(name.into());
    }
    let (row, seen) = browser13_exact_row(zone, name);
    if row.is_some() {
        return Ok(());
    }
    browser13_remove_filter(zone, name);
    ours.pop();
    let near = if seen.is_empty() {
        browser13_close_names(app, zone, name)
    } else {
        seen
    };
    let under = if ours.is_empty() {
        String::new()
    } else {
        format!(" with the tags {}", ours.join(", "))
    };
    let skipped = if ignored.is_empty() {
        String::new()
    } else {
        format!(" (ignored, not Browser tags: {})", ignored.join(", "))
    };
    Err(fail(
        "path_not_found",
        format!(
            "no sound named '{name}'{under} in the Logic 13 Browser{skipped}. Close names: {}",
            near.join(", ")
        ),
    ))
}

/// Every instrument sound (about 16 s for 4,109) and the tags. The sounds of each tag only on demand: 2 s per tag.
fn library13_scan(zone: &Element, params: &Object) -> Object {
    const ALL: usize = 20000;
    let limit = if params::int(params, &["limit"]).is_none() {
        5000
    } else {
        limit(params)
    };
    let all = browser13_names(zone, ALL);
    let groups = browser13_tags(zone, None, None).0;
    let mut asked: Vec<String> = params
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    if asked.is_empty() && params::boolean(params, &["by_tag"]) == Some(true) {
        asked = groups
            .iter()
            .find(|(g, _)| g == "Instruments")
            .map(|(_, tags)| tags.clone())
            .unwrap_or_default();
    }
    let mut o = object(json!({
        "source": "panel", "category": "Instruments", "sounds": all.len(), "names": &all[..all.len().min(limit)], "tags": tag_rows(&groups),
    }));
    if all.len() > limit {
        o.insert(
            "truncated".into(),
            format!("{} sounds, {limit} names listed: raise limit", all.len()).into(),
        );
    }
    if asked.is_empty() {
        o.insert("note".into(), "read in the Logic 13 Browser, never selecting a sound: nothing was loaded. Add tags: ['Bass', 'Piano'] (or by_tag: true for every tag of the 'Instruments' group, about 3 minutes) to list the sounds of each tag".into());
        return o;
    }
    let mut tree = Object::new();
    let (mut paths, mut failed, mut truncated) = (Vec::new(), Vec::new(), false);
    for tag in asked {
        let Some(shown) = browser13_apply_tag(zone, &tag, None) else {
            failed.push(tag);
            continue;
        };
        let names = browser13_names(zone, ALL);
        browser13_remove_filter(zone, &shown);
        for n in &names {
            if paths.len() < limit {
                paths.push(format!("{shown}/{n}"));
            } else {
                truncated = true;
            }
        }
        tree.insert(shown, json!({"patches": names.len()}));
    }
    o.extend(object(json!({
        "tree": tree, "patch_paths": paths, "complete": !truncated && failed.is_empty(),
        "note": "read in the Logic 13 Browser tag by tag, never selecting a sound: nothing was loaded. A sound can carry several tags",
    })));
    if truncated {
        o.insert(
            "truncated".into(),
            format!("stopped at limit {limit} paths: raise it to read more").into(),
        );
    }
    if !failed.is_empty() {
        o.insert("tags_not_applied".into(), failed.into());
    }
    o
}
