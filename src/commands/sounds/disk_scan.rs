use crate::logic::installation::installed_app;
use crate::shared::reply::{object, Object};
use crate::shared::{params, places};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

fn disk_roots() -> Vec<(String, String)> {
    let mut roots = Vec::new();
    if let Some(app) = installed_app() {
        for folder in ["Patches", "UniversalPatches", "Library.bundle/Patches"] {
            roots.push((
                format!("Logic Pro app: {folder}"),
                format!("{app}/Contents/Resources/{folder}"),
            ));
        }
    }
    roots.push((
        "this Mac".into(),
        "/Library/Application Support/Logic/Patches".into(),
    ));
    let user = places::user_home().join("Music/Audio Music Apps/Patches");
    roots.push(("user".into(), user.to_string_lossy().into_owned()));
    roots.retain(|(_, path)| Path::new(path).exists());
    roots
}

/// Relative to the folder, in alphabetical order. Links are not followed.
fn patch_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let relative = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            if relative.ends_with(".patch") {
                out.push(relative.clone());
            }
            if is_dir {
                walk(&entry.path(), &format!("{relative}/"), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", &mut out);
    out
}

/// The patch's name, its folder, and the first two levels of that folder.
fn split_patch(relative: &str) -> (&str, &str, String) {
    let (folder, file) = relative.rsplit_once('/').unwrap_or(("", relative));
    let top: Vec<&str> = folder.split('/').take(2).collect();
    let top = top.join("/");
    let top = if top.is_empty() { "(root)".into() } else { top };
    (file.strip_suffix(".patch").unwrap_or(file), folder, top)
}

fn is_in_folder(folder: &str, wanted: &str) -> bool {
    let (folder, wanted) = (folder.to_lowercase(), wanted.to_lowercase());
    wanted.is_empty() || folder == wanted || folder.starts_with(&format!("{wanted}/"))
}

pub fn library_disk_scan(params: &Object) -> Object {
    scan_roots(&disk_roots(), params)
}

fn scan_roots(roots: &[(String, String)], params: &Object) -> Object {
    let wanted = params::text(params, &["find", "search"]).trim().to_string();
    let folder = params::text(params, &["folder"])
        .trim_matches(['/', ' '])
        .to_string();
    let limit = params::int(params, &["limit"])
        .unwrap_or(200)
        .clamp(1, 20000) as usize;
    let keep_all = params::boolean(params, &["save"]) == Some(true);
    let searching = !wanted.is_empty() || !folder.is_empty();
    let needle = wanted.to_lowercase();
    let (mut rows, mut matches, mut inventory) = (Vec::new(), Vec::new(), Vec::new());
    let (mut total, mut matched) = (0, 0);
    for (label, path) in roots {
        let mut by_top: BTreeMap<String, usize> = BTreeMap::new();
        let files = patch_files(Path::new(path));
        for relative in &files {
            let (name, inside, top) = split_patch(relative);
            *by_top.entry(top).or_default() += 1;
            if keep_all {
                inventory.push(json!({"name": name, "folder": inside, "root": label}));
            }
            if searching && name.to_lowercase().contains(&needle) && is_in_folder(inside, &folder) {
                matched += 1;
                if matches.len() < limit {
                    matches.push(json!({"name": name, "folder": inside, "root": label, "file": format!("{path}/{relative}")}));
                }
            }
        }
        total += files.len();
        rows.push(if searching {
            json!({"root": label, "patches": files.len()})
        } else {
            let by_folder: Vec<Value> = by_top
                .iter()
                .map(|(f, n)| json!({"folder": f, "patches": n}))
                .collect();
            json!({"root": label, "path": path, "patches": files.len(), "by_folder": by_folder})
        });
    }
    let mut o = object(json!({
        "source": "disk", "roots": rows, "patches_on_disk": total,
        "note": "patch files found on this Mac. The Library panel is the reference for what can be loaded: it files patches under its own categories, hides those whose sounds are not installed, and a file name here may sit under another category there. Use library {path} or instrument {name} to load",
    }));
    if searching {
        if matched > matches.len() {
            o.insert(
                "truncated".into(),
                format!(
                    "{matched} matches, {} listed: raise limit or narrow find / folder",
                    matches.len()
                )
                .into(),
            );
        }
        o.insert("matches".into(), matches.into());
        o.insert("matched".into(), matched.into());
    } else {
        o.insert("hint".into(), "add find: 'text' (in the patch name) and/or folder: 'Instrument/Synthesizer' to list patches; save: true writes the whole inventory to a file".into());
    }
    if keep_all {
        let content =
            object(json!({"source": "disk", "count": inventory.len(), "patches": inventory}));
        o.insert(
            "saved_to".into(),
            save_library_inventory(&content, "library-disk.json").into(),
        );
    }
    o
}

pub fn save_library_inventory(content: &Object, name: &str) -> Option<String> {
    let folder = places::home();
    std::fs::create_dir_all(&folder).ok()?;
    let (path, draft) = (folder.join(name), folder.join(format!("{name}.tmp")));
    std::fs::write(&draft, Value::Object(content.clone()).to_string()).ok()?;
    std::fs::rename(&draft, &path).ok()?;
    Some(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_are_counted_and_found_on_disk() {
        let root = std::env::temp_dir().join(format!("logic-mcp-library-{}", std::process::id()));
        for p in [
            "Instrument/Bass/Sub/Deep Bass.patch",
            "Instrument/Bass/Warm.patch",
            "Audio/Voice.patch",
            "Loose.patch",
        ] {
            std::fs::create_dir_all(root.join(p)).unwrap();
        }
        let roots = [("test".to_string(), root.to_string_lossy().into_owned())];
        let all = scan_roots(&roots, &Object::new());
        assert_eq!(all["patches_on_disk"], 4);
        assert_eq!(
            all["roots"][0]["by_folder"],
            json!([{"folder": "(root)", "patches": 1}, {"folder": "Audio", "patches": 1}, {"folder": "Instrument/Bass", "patches": 2}])
        );
        let found = scan_roots(
            &roots,
            &object(json!({"folder": "/instrument/bass/", "find": "BASS"})),
        );
        assert_eq!(found["matched"], 1);
        assert_eq!(found["matches"][0]["folder"], "Instrument/Bass/Sub");
        let cut = scan_roots(&roots, &object(json!({"folder": "Instrument", "limit": 1})));
        assert_eq!(
            (&cut["matched"], cut["matches"].as_array().unwrap().len()),
            (&json!(2), 1)
        );
        assert!(cut.contains_key("truncated"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
