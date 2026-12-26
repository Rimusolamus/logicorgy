use crate::catalog::recipes;
use crate::catalog::registry::{find, unknown_command, Spec, COMMANDS, DOMAINS};
use crate::logic::menu_inventory;
use crate::shared::params;
use crate::shared::reply::{fail, ok, Object, Outcome, Reply};
use serde_json::{json, Value};

pub fn row(spec: &Spec, full: bool) -> Object {
    let mut o = Object::new();
    o.insert("command".into(), spec.name.as_str().into());
    o.insert("summary".into(), spec.summary.as_str().into());
    o.insert("changes_project".into(), spec.changes.into());
    o.insert("needs_confirmed".into(), spec.needs_confirmed.into());
    if full {
        o.insert("usage".into(), spec.usage.as_str().into());
        o.insert("operations".into(), spec.operations.clone().into());
    }
    o
}

fn commands_of(domain: &str) -> impl Iterator<Item = &'static Spec> + '_ {
    COMMANDS.iter().filter(move |c| c.domain == domain)
}

fn help(body: Value) -> Reply {
    let mut o = body.as_object().cloned().unwrap_or_default();
    o.insert("tool".into(), "logic".into());
    o.insert("command".into(), "help".into());
    ok(o)
}

pub fn help_command(p: &Object) -> Outcome {
    let command = params::text(p, &["command", "name"]).to_lowercase();
    let domain = params::text(p, &["domain", "topic"]).to_lowercase();
    if ["recipes", "recipe", "workflows"].contains(&domain.as_str()) || p.contains_key("recipe") {
        return recipes::report(&params::text(p, &["recipe", "id"]));
    }
    if domain == "operations" {
        return Ok(operations_report());
    }
    if !command.is_empty() {
        let spec = find(&command).ok_or_else(|| unknown_command(&command, ""))?;
        let mut o = row(spec, true);
        o.insert("domain".into(), spec.domain.as_str().into());
        o.insert("tool".into(), "logic".into());
        return Ok(ok(o));
    }
    if !domain.is_empty() {
        let Some((id, title)) = DOMAINS.iter().find(|d| d.0 == domain) else {
            return Err(fail(
                "invalid_params",
                format!(
                    "domain must be one of: {}",
                    DOMAINS.map(|d| d.0).join(" | ")
                ),
            ));
        };
        let commands: Vec<Value> = commands_of(id).map(|c| row(c, true).into()).collect();
        return Ok(help(
            json!({"domain": id, "title": title, "commands": commands}),
        ));
    }
    let domains: Vec<Value> = DOMAINS.iter().map(|(id, title)| {
        json!({"domain": id, "title": title, "commands": commands_of(id).map(|c| row(c, false).into()).collect::<Vec<Value>>()})
    }).collect();
    Ok(help(
        json!({"count": COMMANDS.len(), "operations": operation_count(), "domains": domains, "rules": RULES}),
    ))
}

const RULES: [&str; 9] = [
    "call logic {command: 'name', params: {…}}; help {command: 'name'} gives the parameters",
    "verified: true means Logic showed the expected state after the action",
    "commands marked needs_confirmed take confirmed: true (a real JSON true) for anything that changes the project; their plain reads stay free",
    "what stays free: reading, transport, playhead, panels, control-bar switches, selection, plug-in windows",
    "a Logic dialog is never answered automatically: read it with dialog {}, then press a named button",
    "indexes are 0-based: track 0 is the first track, slot 0 the top insert slot",
    "start with health {}, then project {} and tracks {}",
    "help {topic: 'recipes'} gives the usual order of calls for common jobs",
    "help {topic: 'operations'} lists what each command can do, one name per operation, and how they are counted",
];

fn operation_count() -> usize {
    COMMANDS.iter().map(|c| c.operations.len()).sum()
}

const OPERATION_RULE: &str = "one operation is one distinct request: one thing Logic does, or one thing it tells. Reading a control and setting it are two operations, as in other servers; an option that only changes how (dry_run, a format, a path, a value) adds nothing; a generic command counts once whatever the number of targets it reaches (panel, control_bar, menu, region_set, MMC messages): the name of a target is never counted";

/// One name per distinct request, so that the count compares with other servers'.
fn operations_report() -> Reply {
    let domains: Vec<Value> = DOMAINS.iter().map(|(id, title)| json!({
        "domain": id,
        "title": title,
        "operations": commands_of(id).map(|c| c.operations.len()).sum::<usize>(),
        "commands": commands_of(id).map(|c| json!({"command": c.name, "operations": c.operations})).collect::<Vec<_>>(),
    })).collect();
    let controls = COMMANDS
        .iter()
        .filter(|c| c.operations.iter().any(|o| o == "read"))
        .count();
    let mut o = json!({
        "topic": "operations", "count": operation_count(), "commands": COMMANDS.len(),
        "count_once_per_control": operation_count() - controls, "domains": domains, "rule": OPERATION_RULE,
        "count_once_per_control_note": "the same list when reading a control and setting it are counted once",
        "note": "an operation is called as logic {command, params}: help {command: 'name'} gives the parameters of each",
    });
    let index = menu_inventory::command_index();
    let count = |prefixes: &[&str]| {
        index
            .iter()
            .filter(|e| prefixes.iter().any(|p| e.place.starts_with(p)))
            .count()
    };
    let (bar, keys) = (
        count(&["Logic Pro menu bar", "Barre de menus de Logic Pro"]),
        count(&["Key Commands"]),
    );
    if !index.is_empty() {
        o["beyond"] = json!({
            "logic_inventory_entries": index.len(), "menu_bar_items": bar, "key_commands": keys,
            "local_and_right_click_menu_items": index.len() - bar - keys,
            "note": "what has no operation of its own is still within reach: find searches this inventory of Logic's menu items and key commands, and menu, local_menu, context_menu and key_command press one by its name. These are not counted as operations",
        });
    }
    help(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::registry;
    use crate::shared::reply::object;
    use std::collections::HashSet;

    #[test]
    fn help_answers() {
        let p = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(help_command(&p(json!({}))).unwrap().body["count"], 91);
        assert_eq!(
            help_command(&p(json!({"command": "Bounce"}))).unwrap().body["command"],
            "bounce"
        );
        assert_eq!(
            help_command(&p(json!({"domain": "zzz"}))).unwrap_err().body["error"],
            "invalid_params"
        );
        assert_eq!(operation_count(), 194);
    }

    #[test]
    fn every_command_declares_its_operations() {
        for c in registry::COMMANDS.iter() {
            let distinct: HashSet<&String> = c.operations.iter().collect();
            assert_eq!(distinct.len(), c.operations.len(), "{}", c.name);
            // "read" is the reading of what the same command writes, and a command that writes only with some parameters
            // also reads: neither has a single operation.
            let reads = c.operations.iter().any(|o| o == "read")
                || matches!(c.confirm, registry::Confirm::WhenGiven(_));
            let least = if reads { 2 } else { 1 };
            assert!(c.operations.len() >= least, "{}", c.name);
        }
        let ask = |v: Value| help_command(&object(v)).unwrap().body;
        let total: usize = registry::COMMANDS.iter().map(|c| c.operations.len()).sum();
        assert_eq!(ask(json!({}))["operations"], total);
        let listed = ask(json!({"topic": "operations"}));
        assert_eq!(listed["count"], total);
        let by_domain = listed["domains"].as_array().unwrap();
        let sum: u64 = by_domain
            .iter()
            .filter_map(|d| d["operations"].as_u64())
            .sum();
        assert_eq!(sum, total as u64);
    }
}
