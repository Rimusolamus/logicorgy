use crate::commands::regions::region_menu::{press_region_menu_item, region_items};
use crate::commands::regions::select;
use crate::logic::regions;
use crate::logic::regions::{RegionInfo, RegionSnapshot};
use crate::macos::ax::Element;
use crate::macos::search::descendants;
use crate::macos::system::{pause, wait_for};
use crate::shared::params;
use crate::shared::reply::{accepted, fail, object, ok, unverified, with, Object, Outcome};
use serde_json::{json, Value};

pub fn stem_split_command(app: &Element, main: &Element, params: &Object) -> Outcome {
    let name = params::text(params, &["region", "name"]);
    if name.is_empty() {
        return Err(fail(
            "invalid_params",
            "stem_split requires region (exact audio region name)",
        ));
    }
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "stem_split adds stem tracks (Separate All Stems): call again with confirmed: true",
        ));
    }
    let count = region_items(main, &name).len();
    if count != 1 {
        return Err(fail(
            if count == 0 {
                "region_not_found"
            } else {
                "region_ambiguous"
            },
            format!("{count} regions named '{name}'"),
        ));
    }
    let before = regions::region_snapshot();
    // With several regions selected, Logic 13 greys "Stem Splitter…" (a first split leaves its stems selected).
    accepted(select::select_command(
        app,
        main,
        &object(json!({"region": name})),
    ))?;
    let pressed = region_items(main, &name)
        .first()
        .is_some_and(|target| press_region_menu_item(target, "Stem Splitter…"));
    if !pressed {
        return Err(fail("menu_item_not_found", "'Stem Splitter…' was not found, or is disabled, in the region's context menu (Logic 13: Processing > Stem Splitter…; Logic disables it on some regions)"));
    }
    let sheet = wait_for(30, 100, || main.child_with_role("AXSheet"))
        .ok_or_else(|| fail("sheet_not_found", "the Stem Splitter sheet did not appear"))?;
    let checked: Vec<String> = descendants(&sheet, 8, |e| {
        e.role() == "AXCheckBox"
            && e.flag("AXEnabled") == Some(true)
            && e.flag("AXValue") == Some(true)
    })
    .iter()
    .map(Element::description)
    .collect();
    let apply = descendants(&sheet, 8, |e| e.is("AXButton", "Apply"))
        .into_iter()
        .next()
        .ok_or_else(|| {
            fail(
                "apply_not_found",
                "the Stem Splitter sheet has no Apply button",
            )
        })?;
    apply.press();
    // Logic sometimes groups two stems: one fewer is accepted.
    let enough = checked.len().saturating_sub(1).max(1);
    let added = stems_once_split(&before, &name, enough);
    let rows: Vec<Value> = added
        .iter()
        .map(|r| json!({"name": r.name, "track_index": r.track_index}))
        .collect();
    let requested = checked.len();
    let o = object(
        json!({"tool": "logic", "command": "stem_split", "region": name, "stems_requested": checked, "stem_regions": rows}),
    );
    if added.is_empty() {
        return Ok(unverified(with(
            o,
            json!({"hint": "no stem region read yet (still processing?): check on screen"}),
        )));
    }
    if added.len() < enough {
        let hint = format!("{} stem region(s) read for {requested} stems requested: still processing, or some stems are empty", added.len());
        return Ok(unverified(with(o, json!({"hint": hint}))));
    }
    Ok(ok(o))
}

fn stems_once_split(before: &RegionSnapshot, name: &str, enough: usize) -> Vec<RegionInfo> {
    let mut added = Vec::new();
    for _ in 0..120 {
        pause(500);
        added = regions::new_regions(before, &regions::region_snapshot());
        added.retain(|r| r.kind == "audio" && r.name.starts_with(&format!("{name} (")));
        if added.len() >= enough {
            break;
        }
    }
    added
}
