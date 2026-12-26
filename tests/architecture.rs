//! The layers of `src`, each allowed to know only those before it, and no two modules that need each other.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const LAYERS: [&str; 7] = [
    "shared", "macos", "formats", "catalog", "logic", "commands", "server",
];

fn source_files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// "logic::strips" for src/logic/strips.rs, "logic" for src/logic/mod.rs.
fn module_name(root: &Path, file: &Path) -> String {
    let relative = file.strip_prefix(root).unwrap().with_extension("");
    let parts: Vec<_> = relative
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    parts.join("::").trim_end_matches("::mod").to_string()
}

/// Every path after `crate::`, the groups in braces spelled out.
fn paths_used(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in source.match_indices("crate::") {
        spell_out("", &source[at + "crate::".len()..], &mut found);
    }
    found
}

/// Reads one path and returns what follows it.
fn spell_out<'a>(before: &str, text: &'a str, found: &mut Vec<String>) -> &'a str {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .unwrap_or(text.len());
    let path = format!("{before}{}", &text[..end]);
    let mut rest = &text[end..];
    if !(path.ends_with("::") && rest.starts_with('{')) {
        found.push(path);
        return rest;
    }
    loop {
        rest = rest[1..].trim_start();
        if !rest.starts_with('}') {
            rest = spell_out(&path, rest, found).trim_start();
        }
        if !rest.starts_with(',') {
            return rest.strip_prefix('}').unwrap_or(rest);
        }
    }
}

/// What each module uses, tests included.
fn dependencies() -> BTreeMap<String, BTreeSet<String>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    source_files(&root, &mut files);
    let names: BTreeSet<String> = files.iter().map(|f| module_name(&root, f)).collect();
    let module_of = |path: &str| {
        let mut path = path.trim_end_matches("::");
        while !names.contains(path) {
            path = path.rsplit_once("::")?.0;
        }
        Some(path.to_string())
    };
    files
        .iter()
        .map(|file| {
            let name = module_name(&root, file);
            let used = paths_used(&fs::read_to_string(file).unwrap())
                .iter()
                .filter_map(|p| module_of(p))
                .filter(|m| *m != name && m != "testing")
                .collect();
            (name, used)
        })
        .collect()
}

fn layer(module: &str) -> Option<usize> {
    let top = module.split("::").next()?;
    LAYERS.iter().position(|l| *l == top)
}

#[test]
fn a_layer_only_knows_those_before_it() {
    let mut wrong = Vec::new();
    for (module, used) in dependencies() {
        if module == "main" || module == "testing" {
            continue;
        }
        let own = layer(&module).unwrap_or_else(|| panic!("{module} belongs to no layer"));
        wrong.extend(
            used.iter()
                .filter(|u| layer(u).is_none_or(|l| l > own))
                .map(|u| format!("{module} uses {u}")),
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn no_module_needs_itself_through_others() {
    let mut left = dependencies();
    // Taking away what needs nothing, or what nothing needs, again and again, leaves the circles.
    loop {
        let needed: BTreeSet<&String> = left.values().flatten().collect();
        let free: Vec<String> = left
            .iter()
            .filter(|(module, used)| {
                !needed.contains(module) || used.iter().all(|u| !left.contains_key(u))
            })
            .map(|(module, _)| module.clone())
            .collect();
        if free.is_empty() {
            break;
        }
        left.retain(|module, _| !free.contains(module));
    }
    let circles: Vec<String> = left
        .iter()
        .map(|(module, used)| {
            let still: Vec<&str> = used
                .iter()
                .filter(|u| left.contains_key(*u))
                .map(String::as_str)
                .collect();
            format!("{module} -> {}", still.join(", "))
        })
        .collect();
    assert!(circles.is_empty(), "{}", circles.join("\n"));
}
