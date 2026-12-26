use crate::logic::menu_inventory::{index, search};
use crate::shared::reply::{base, fail, ok, put, Object, Outcome};
use crate::shared::{params, places};
use serde_json::{json, Value};

pub fn find_command(p: &Object) -> Outcome {
    let query = params::text(p, &["query", "q"]);
    if query.trim_matches(' ').is_empty() {
        return Err(fail("invalid_params", "find requires query: words that must ALL appear in the command name or its place (e.g. 'bounce place', 'marker create'); optional kind: menu | key_command, limit (default 25, max 80). Read-only: searches the inventory of 10,636 Logic commands (menus, right-clicks, key commands)."));
    }
    let kind = params::text(p, &["kind"]).to_lowercase();
    let limit = params::int(p, &["limit"]).unwrap_or(25).clamp(1, 80) as usize;
    let entries = index();
    if entries.is_empty() {
        return Err(fail(
            "index_not_found",
            format!(
                "the command inventory was not found at {}",
                places::menus_index().display()
            ),
        ));
    }
    let hits = search(entries, &query, &kind);
    let results: Vec<Value> = hits
        .iter()
        .take(limit)
        .map(|e| json!({"where": e.place, "path": e.path, "shortcut": e.shortcut}))
        .collect();
    let mut o = base("find");
    put(&mut o, "query", query);
    put(&mut o, "total", hits.len());
    put(&mut o, "inventory_entries", entries.len());
    put(&mut o, "results", results);
    put(&mut o, "note", "menu-bar paths go to `menu`, local menus to `local_menu`, right-click menus to `context_menu`; a Key Commands entry with a shortcut can be sent with `key_command`");
    Ok(ok(o))
}
