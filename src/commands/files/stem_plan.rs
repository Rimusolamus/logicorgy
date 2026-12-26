//! The files of a set of stems, found and named without changing anything.

use crate::formats::stem_names::{self, extension_list};
use crate::formats::zip::{self, Entry, Failure};
use crate::macos::paths::{
    composed, expand_tilde, extension, last_component, parent_folder, without_extension,
};
use crate::shared::params::{self, array_param};
use crate::shared::reply::{fail, Object, Outcome, Reply};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct StemPlan {
    pub files: Vec<String>,
    pub tracks: Vec<String>,
    /// Name of the zip or of the folder: a tempo may be written there.
    pub source_name: String,
    pub archive: Option<PathBuf>,
    /// Same order as `files`; empty without an archive.
    pub entries: Vec<Entry>,
    pub folder: String,
}

pub fn refused(f: Failure) -> Reply {
    fail(&f.code, f.hint)
}

fn invalid(hint: &str) -> Reply {
    fail("invalid_params", hint)
}

fn all_distinct(names: &[String]) -> bool {
    let distinct: HashSet<String> = names.iter().map(|n| composed(&n.to_lowercase())).collect();
    distinct.len() == names.len()
}

impl StemPlan {
    pub fn read(params: &Object) -> Outcome<StemPlan> {
        let mut plan = match array_param(params.get("paths")) {
            Some(list) => StemPlan::from_list(&list)?,
            None => StemPlan::from_path(params)?,
        };
        let count = plan.files.len();
        if count == 0 {
            return Err(fail(
                "no_stems_found",
                format!("no audio file ({}) was found there", extension_list()),
            ));
        }
        if count > stem_names::LIMIT {
            return Err(fail("too_many_files", format!("{count} audio files: a set of stems has {} at most. Give the files you want with paths: [...]", stem_names::LIMIT)));
        }
        plan.tracks = stem_names::track_names(&plan.files);
        Ok(plan)
    }

    fn from_list(list: &[Value]) -> Outcome<StemPlan> {
        let paths: Option<Vec<String>> =
            list.iter().map(|v| v.as_str().map(expand_tilde)).collect();
        let files = paths
            .filter(|l| !l.is_empty())
            .ok_or_else(|| invalid("paths must be a list of absolute audio file paths"))?;
        for path in &files {
            let on_disk = Path::new(path);
            if !path.starts_with('/') || !on_disk.exists() || on_disk.is_dir() {
                return Err(fail("file_not_found", format!("no audio file at {path}")));
            }
            if !stem_names::is_audio(path) {
                return Err(fail(
                    "unsupported_format",
                    format!(
                        "{} is not an audio file this command imports ({})",
                        last_component(path),
                        extension_list()
                    ),
                ));
            }
        }
        let names: Vec<String> = files.iter().map(|f| last_component(f)).collect();
        if !all_distinct(&names) {
            return Err(invalid(
                "two files of paths share the same name: each stem needs its own name",
            ));
        }
        let folder = parent_folder(&files[0]);
        Ok(StemPlan {
            source_name: last_component(&folder),
            files,
            folder,
            ..StemPlan::default()
        })
    }

    fn from_path(params: &Object) -> Outcome<StemPlan> {
        let path = expand_tilde(&params::text(params, &["path"]));
        if !path.starts_with('/') {
            return Err(invalid("import_stems requires path (a .zip of stems or a folder of audio files) or paths (a list of audio files)"));
        }
        let on_disk = Path::new(&path);
        if !on_disk.exists() {
            return Err(fail("file_not_found", format!("nothing at {path}")));
        }
        if on_disk.is_dir() {
            return Ok(StemPlan::from_folder(path));
        }
        if extension(&path).to_lowercase() == "zip" {
            let into = expand_tilde(&params::text(params, &["into"]));
            return StemPlan::from_archive(path, into);
        }
        if stem_names::is_audio(&path) {
            return Err(invalid("path is a single audio file: use import_audio for one file, or give a folder, a .zip, or paths: [...]"));
        }
        Err(fail(
            "unsupported_format",
            "path must be a folder of audio files or a .zip archive of them",
        ))
    }

    fn from_folder(path: String) -> StemPlan {
        let names: Vec<String> = fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| stem_names::is_audio(n))
            .collect();
        StemPlan {
            files: stem_names::ordered(&names)
                .iter()
                .map(|n| format!("{path}/{n}"))
                .collect(),
            source_name: last_component(&path),
            folder: path,
            ..StemPlan::default()
        }
    }

    fn from_archive(path: String, into: String) -> Outcome<StemPlan> {
        let audio: Vec<Entry> = zip::entries(Path::new(&path))
            .map_err(refused)?
            .into_iter()
            .filter(|e| {
                !e.is_directory()
                    && !e.name.starts_with("__MACOSX/")
                    && stem_names::is_audio(&e.name)
            })
            .collect();
        // Only the last part of a name is used: a path in the archive cannot leave the folder.
        let flat: Vec<String> = audio.iter().map(|e| last_component(&e.name)).collect();
        if !all_distinct(&flat) {
            return Err(invalid("two files of the archive share the same name in different folders: unzip it yourself and give the folder"));
        }
        let folder = if into.starts_with('/') {
            into
        } else {
            without_extension(&path)
        };
        let order = stem_names::ordered(&flat);
        Ok(StemPlan {
            files: order.iter().map(|n| format!("{folder}/{n}")).collect(),
            entries: order
                .iter()
                .filter_map(|n| flat.iter().position(|f| f == n))
                .map(|i| audio[i].clone())
                .collect(),
            source_name: without_extension(&last_component(&path)),
            archive: Some(path.into()),
            folder,
            ..StemPlan::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::tempo_map;
    use crate::shared::reply::object;
    use crate::testing::{zip64, Scratch};
    use serde_json::json;

    fn plan(v: Value) -> Outcome<StemPlan> {
        StemPlan::read(&object(v))
    }

    #[test]
    fn plan_from_a_folder() {
        let dir = Scratch::new();
        for name in ["1 Drums.wav", "0 Vocals.wav", "notes.txt", ".hidden.wav"] {
            fs::write(dir.0.join(name), [1, 2, 3]).unwrap();
        }
        let plan = plan(json!({"path": dir.0})).unwrap();
        let names: Vec<String> = plan.files.iter().map(|f| last_component(f)).collect();
        assert_eq!(names, ["0 Vocals.wav", "1 Drums.wav"]);
        assert_eq!(plan.tracks, ["Vocals", "Drums"]);
    }

    fn code(v: Value) -> Value {
        plan(v).unwrap_err().body["error"].clone()
    }

    #[test]
    fn plan_refusals() {
        let dir = Scratch::new();
        let inside = |name: &str| dir.0.join(name);
        assert_eq!(code(json!({"path": dir.0})), "no_stems_found");
        assert_eq!(code(json!({"path": inside("absent")})), "file_not_found");
        assert_eq!(code(json!({})), "invalid_params");
        fs::write(inside("one.wav"), [1]).unwrap();
        assert_eq!(code(json!({"path": inside("one.wav")})), "invalid_params");
        assert_eq!(
            code(json!({"paths": [inside("one.wav"), inside("absent.wav")]})),
            "file_not_found"
        );
        for i in 0..40 {
            fs::write(inside(&format!("s{i}.wav")), [1]).unwrap();
        }
        assert_eq!(code(json!({"path": dir.0})), "too_many_files");
    }

    #[test]
    fn plan_from_an_archive_stays_in_its_folder() {
        let dir = Scratch::new();
        let archive = dir.0.join("Song Stems (123BPM).zip");
        let files: [(&str, &[u8]); 3] = [
            ("../../1 Bass.wav", &[9, 8, 7]),
            ("/etc/0 Drums.wav", &[1, 2]),
            ("__MACOSX/._0 Drums.wav", &[0]),
        ];
        fs::write(&archive, zip64(&files, None, None)).unwrap();
        let found = plan(json!({"path": archive})).unwrap();
        let folder = dir.0.join("Song Stems (123BPM)");
        assert_eq!(Path::new(&found.folder), folder);
        assert_eq!(found.tracks, ["Drums", "Bass"]);
        assert_eq!(Path::new(&found.files[0]), folder.join("0 Drums.wav"));
        assert_eq!(Path::new(&found.files[1]), folder.join("1 Bass.wav"));
        assert_eq!(found.entries[0].size, 2);
        assert_eq!(tempo_map::bpm(&found.source_name), Some(123.0));
        let twice: [(&str, &[u8]); 2] = [("a/x.wav", &[1]), ("b/X.wav", &[2])];
        fs::write(&archive, zip64(&twice, None, None)).unwrap();
        assert_eq!(code(json!({"path": archive})), "invalid_params");
    }
}
