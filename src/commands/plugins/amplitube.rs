//! AmpliTube 5: its settings, through its presets.
//!
//! AmpliTube shows Logic only 16 parameters without a name. But the preset Logic saves for it (.aupreset) holds the whole
//! state as XML, in the format of its library's .at5p files. This command only writes NEW presets, which `preset` then loads.

use crate::commands::plugins::preset;
use crate::formats::amplitube::{amp_apply, amp_controls, amp_locate, amp_program, amp_replace};
use crate::macos::paths::composed;
use crate::shared::reply::{fail, object, ok, Object, Outcome};
use crate::shared::{params, places};
use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::propertylist;
use core_foundation::string::CFString;
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};

fn amp_preset_folder() -> PathBuf {
    places::user_home().join("Library/Audio/Presets/IK Multimedia/AmpliTube 5")
}

fn amp_library_folder() -> PathBuf {
    places::user_home().join("Documents/IK Multimedia/AmpliTube 5/Presets")
}

fn names_with(names: impl Iterator<Item = String>, extension: &str) -> Vec<String> {
    let mut out: Vec<String> = names
        .filter_map(|n| n.strip_suffix(extension).map(String::from))
        .collect();
    out.sort();
    out
}

fn amp_library() -> Vec<String> {
    fn walk(folder: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&entry.path(), &format!("{name}/"), out);
            } else {
                out.push(name);
            }
        }
    }
    let mut files = Vec::new();
    let root = amp_library_folder();
    walk(&root.canonicalize().unwrap_or(root), "", &mut files);
    names_with(files.into_iter(), ".at5p")
}

type Plist = Vec<(CFString, CFType)>;

const STATE: &str = "jucePluginState";

fn read_plist(path: &Path) -> Option<Plist> {
    let data = CFData::from_buffer(&std::fs::read(path).ok()?);
    let (list, _) = propertylist::create_with_data(data, 0).ok()?;
    let list = unsafe { CFType::wrap_under_create_rule(list) };
    if !list.instance_of::<CFDictionary>() {
        return None;
    }
    let dictionary: CFDictionary =
        unsafe { CFDictionary::wrap_under_get_rule(list.as_CFTypeRef() as CFDictionaryRef) };
    let (keys, values) = dictionary.get_keys_and_values();
    keys.into_iter()
        .zip(values)
        .map(|(k, v)| unsafe {
            let key = CFType::wrap_under_get_rule(k).downcast::<CFString>()?;
            Some((key, CFType::wrap_under_get_rule(v)))
        })
        .collect()
}

fn plugin_state(list: &Plist) -> Option<Vec<u8>> {
    let (_, state) = list.iter().find(|(k, _)| *k == STATE)?;
    state.downcast::<CFData>().map(|d| d.bytes().to_vec())
}

fn set_entry(list: &mut Plist, key: &str, value: CFType) {
    list.retain(|(k, _)| *k != key);
    list.push((CFString::new(key), value));
}

fn write_new_plist(path: &Path, list: &Plist) -> Result<(), String> {
    const XML_FORMAT: propertylist::CFPropertyListFormat = 100;
    let dictionary = CFDictionary::from_CFType_pairs(list);
    let data = propertylist::create_data(dictionary.as_CFTypeRef(), XML_FORMAT)
        .map_err(|e| e.description().to_string())?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(data.bytes()))
        .map_err(|e| e.to_string())
}

struct Source {
    xml: String,
    plist: Plist,
    state: Vec<u8>,
    from: String,
}

/// A preset saved in Logic, else one of AmpliTube's library (its path, or its name when unique) in a saved one's envelope.
fn source(name: &str, saved: &[String]) -> Outcome<Source> {
    let name = &composed(name);
    let own = saved.iter().find(|s| composed(s) == *name);
    let candidates = own.map_or(saved, std::slice::from_ref);
    let shell = candidates.iter().find_map(|n| {
        let plist = read_plist(&amp_preset_folder().join(format!("{n}.aupreset")))?;
        let state = plugin_state(&plist)?;
        let xml = amp_locate(&state)?.3;
        Some(Source {
            xml,
            plist,
            state,
            from: "saved".into(),
        })
    });
    let shell = shell.ok_or_else(|| fail("no_saved_preset", "save any AmpliTube 5 sound once with preset_save: it is the envelope the other presets are written in"))?;
    if own.is_some() {
        return Ok(shell);
    }
    let library = amp_library();
    let last = |path: &str| composed(path.rsplit('/').next().unwrap_or(path));
    let mut hits: Vec<&String> = library.iter().filter(|p| composed(p) == *name).collect();
    if hits.is_empty() {
        hits = library.iter().filter(|p| last(p) == *name).collect();
    }
    let hit = match hits.as_slice() {
        [one] => *one,
        [] => {
            return Err(fail(
                "preset_not_found",
                format!("'{name}' is neither a saved preset nor in the AmpliTube library (see amplitube {{}})"),
            ))
        }
        several => {
            let names: Vec<&str> = several.iter().take(20).map(|s| s.as_str()).collect();
            return Err(fail(
                "preset_ambiguous",
                format!("several presets have this name: {}", names.join(", ")),
            ));
        }
    };
    let path = amp_library_folder().join(format!("{hit}.at5p"));
    let title = hit.rsplit('/').next().unwrap_or(hit);
    let xml = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| amp_program(&text, &shell.xml, title, &path.to_string_lossy()))
        .ok_or_else(|| fail("preset_unreadable", format!("'{hit}' could not be read")))?;
    Ok(Source {
        xml,
        from: format!("library: {hit}"),
        ..shell
    })
}

pub fn amplitube_command(params: &Object) -> Outcome {
    let entries = std::fs::read_dir(amp_preset_folder());
    let files = entries.into_iter().flatten().flatten();
    let saved = names_with(
        files.map(|e| e.file_name().to_string_lossy().into_owned()),
        ".aupreset",
    );
    let filter = params::text(params, &["filter"]).to_lowercase();
    let passes = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
    let read = params::text(params, &["read"]);
    if !read.is_empty() {
        let s = source(&read, &saved)?;
        let controls: Vec<String> = amp_controls(&s.xml)
            .iter()
            .filter(|c| !c.path.is_empty() && passes(&c.full_name()))
            .map(|c| format!("{}={}", c.full_name(), c.value))
            .collect();
        return Ok(ok(object(json!({
            "tool": "logic", "command": "amplitube", "preset": read, "source": s.from, "count": controls.len(), "controls": controls,
        }))));
    }
    let from = params::text(params, &["from"]);
    if from.is_empty() {
        let mut library = amp_library();
        library.retain(|n| passes(n));
        return Ok(ok(object(json!({
            "tool": "logic", "command": "amplitube", "saved": saved, "library_count": library.len(), "library": library,
        }))));
    }
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "amplitube writes a new preset file: call again with confirmed: true",
        ));
    }
    let name = params::text(params, &["save_as"]).trim().to_string();
    if name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', ':'])
        || preset::is_preset_menu_command(&name)
    {
        return Err(fail("invalid_params", "save_as needs a plain preset name"));
    }
    let target = amp_preset_folder().join(format!("{name}.aupreset"));
    if target.exists() {
        return Err(fail(
            "file_exists",
            format!("a preset named '{name}' already exists: this command never overwrites one"),
        ));
    }
    let s = source(&from, &saved)?;
    let (xml, changed) = amp_apply(&params::text(params, &["set"]), &s.xml)?;
    let state = amp_replace(&s.state, &xml)
        .filter(|state| amp_locate(state).is_some_and(|at| at.3 == xml))
        .ok_or_else(|| {
            fail(
                "preset_unreadable",
                "the preset could not be rebuilt: nothing written",
            )
        })?;
    let mut plist = s.plist;
    set_entry(&mut plist, STATE, CFData::from_buffer(&state).as_CFType());
    set_entry(&mut plist, "name", CFString::new(&name).as_CFType());
    write_new_plist(&target, &plist).map_err(|why| fail("not_written", why))?;
    if read_plist(&target).as_ref().and_then(plugin_state) != Some(state) {
        return Err(fail("not_written", "the preset file did not read back"));
    }
    Ok(ok(object(json!({
        "tool": "logic", "command": "amplitube", "saved_as": name, "source": s.from, "changed": changed, "path": target.to_string_lossy(),
        "next": format!("load it with preset {{track, slot, name: '{name}', confirmed: true}}"),
    }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_the_users() {
        let home = places::user_home();
        assert!(amp_preset_folder().starts_with(home.join("Library/Audio/Presets")));
        assert!(amp_library_folder().starts_with(home.join("Documents")));
    }

    fn state(xml: &str) -> Vec<u8> {
        let size = xml.len() + 2;
        assert!(size < 256);
        let mut out = b"State\0\x01\x01PresetData\0\x01".to_vec();
        out.extend([size as u8, 8]);
        out.extend(xml.as_bytes());
        out.extend(b"\nPanels\0\x07");
        out
    }

    const XML: &str = "<?xml version=\"1.0\" ?><Program Version=\"2\" PresetName=\"Old\" PresetPath=\"/a\"><AmpA Bypass=\"0\" Model=\"18f9-x\"><Amp Treble=\"8.8\" Bass=\"5\" /></AmpA><AmpB Bypass=\"1\"><Amp Bass=\"4\" /></AmpB></Program>";

    #[test]
    fn a_property_list_is_written_once_and_read_back() {
        let path =
            std::env::temp_dir().join(format!("logic-mcp-amp-{}.aupreset", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut list: Plist = vec![(CFString::new("name"), CFString::new("Old").as_CFType())];
        set_entry(
            &mut list,
            STATE,
            CFData::from_buffer(&state(XML)).as_CFType(),
        );
        set_entry(&mut list, "name", CFString::new("New").as_CFType());
        write_new_plist(&path, &list).unwrap();
        let back = read_plist(&path).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(plugin_state(&back), Some(state(XML)));
        assert!(write_new_plist(&path, &list).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
