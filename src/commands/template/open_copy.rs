use crate::commands::call::Runner;
use crate::commands::template::run::{set_tempo, start_playing, summary_line};
use crate::commands::template::sheet::TemplateInfo;
use crate::logic::app::project_window;
use crate::logic::{app, controls, dialogs, regions};
use crate::macos::ax::Element;
use crate::macos::files::copy_item;
use crate::macos::search::all_texts;
use crate::macos::{paths, system};
use crate::shared::clock::{elapsed, tenths};
use crate::shared::params;
use crate::shared::params::text_or;
use crate::shared::reply::{
    fail, number, object, ok, reply_of, unverified, Object, Outcome, Reply,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub fn destination(p: &Object, title: &str) -> Outcome<PathBuf> {
    let refuse = |hint: &str| Err(fail("invalid_params", hint));
    let folder = PathBuf::from(paths::expand_tilde(&text_or(p, &["in"], "~/Music/Logic")));
    if !folder.is_absolute() {
        return refuse("in must be a folder path");
    }
    if !folder.is_dir() {
        return Err(fail(
            "folder_not_found",
            format!("no folder at {}", folder.display()),
        ));
    }
    let asked = params::text(p, &["save_as"]);
    let asked = asked.trim();
    let base = if asked.is_empty() {
        title
    } else {
        asked.strip_suffix(".logicx").unwrap_or(asked)
    };
    if base.is_empty() || base.contains(['/', ':']) {
        return refuse("save_as must be a plain project name");
    }
    // A broken link counts as taken too.
    let is_taken = |path: &Path| path.symlink_metadata().is_ok();
    let first = folder.join(format!("{base}.logicx"));
    if !is_taken(&first) {
        return Ok(first);
    }
    if !asked.is_empty() {
        return Err(fail(
            "file_exists",
            format!("{} already exists: choose another save_as", first.display()),
        ));
    }
    (2..1000)
        .map(|n| folder.join(format!("{base} {n}.logicx")))
        .find(|path| !is_taken(path))
        .ok_or_else(|| {
            fail(
                "file_exists",
                format!("{} already exists: choose another save_as", first.display()),
            )
        })
}

fn window_showing(path: &Path) -> Option<Element> {
    let wanted = paths::real_path(&path.to_string_lossy());
    project_window()
        .filter(|w| app::project_path(w).is_some_and(|shown| paths::real_path(&shown) == wanted))
}

pub fn open_copy(
    chosen: &TemplateInfo,
    model: &Path,
    destination: &Path,
    tempo: Option<i64>,
    play: bool,
    unsaved: &str,
    runner: Runner,
) -> Outcome {
    let started = Instant::now();
    let now = || tenths(started);
    let path = destination.to_string_lossy().into_owned();
    copy_item(model, destination).map_err(|e| {
        fail(
            "copy_failed",
            format!("the template could not be copied to {path}: {e}"),
        )
    })?;
    let mut o = object(
        json!({"tool": "logic", "command": "template", "template": chosen.slug, "title": chosen.title, "path": path}),
    );
    let mut steps = Object::new();
    steps.insert("copied".into(), now());
    let opened = reply_of((runner.bare)(
        "project",
        &object(json!({"action": "open", "path": path, "confirmed": true})),
    ));
    steps.insert("opened".into(), now());

    // "Do you want to save the changes…" about the current project: the answer was given in advance.
    let mut answered = false;
    let question = app::app()
        .filter(|_| !unsaved.is_empty())
        .and_then(|app| dialogs::alert(&app).map(|alert| (app, alert)))
        .filter(|(_, alert)| {
            all_texts(alert)
                .iter()
                .any(|t| t.contains("save the changes"))
        });
    if let Some((app, alert)) = question {
        let titles: &[&str] = if unsaved == "save" {
            &["Save"]
        } else {
            &["Don’t Save", "Don't Save"]
        };
        if controls::press_named_button(&alert, titles) {
            answered = true;
            system::wait_for(80, 150, || {
                (dialogs::alert(&app).is_none() && window_showing(destination).is_some())
                    .then_some(())
            });
            steps.insert("question_answered".into(), now());
            let said = if unsaved == "save" {
                "saved (Save)"
            } else {
                "changes discarded (Don’t Save)"
            };
            o.insert("previous_project".into(), said.into());
        }
    }
    if (opened.is_error && !answered) || open_question_pending() {
        // Logic asks something (a project to close or save…): returned as it is, never answered here.
        let mut r = opened.body;
        r.insert("command".into(), "template".into());
        r.insert("template".into(), chosen.slug.as_str().into());
        r.insert("path".into(), path.into());
        r.insert("seconds_at".into(), steps.into());
        r.insert("hint".into(), "Logic asks something before opening the copy: answer with dialog; the project then opens (set the tempo with tempo {bpm} and start with transport {action: 'play'} yourself). Next time give unsaved: 'save' | 'discard' to template: the question about the current project is then answered as you said, in the same call.".into());
        return Err(Reply {
            body: r,
            is_error: true,
        });
    }
    if window_showing(destination).is_none() {
        o.insert("seconds_at".into(), steps.into());
        o.insert("hint".into(), "the copy was handed to Logic but its window does not read as the main window yet: call project {}".into());
        return Err(unverified(o));
    }
    let mut verified = true;
    if let Some(tempo) = tempo {
        let set = set_tempo(runner, tempo);
        steps.insert("tempo_set".into(), now());
        o.insert("tempo".into(), tempo.into());
        if set.is_error {
            verified = false;
            o.insert(
                "tempo_note".into(),
                format!("the tempo could not be set: call tempo {{bpm: {tempo}, confirmed: true}}")
                    .into(),
            );
        }
    } else if let Some(own) = chosen.tempo {
        o.insert("tempo".into(), own.into());
    }
    let seen = regions::region_snapshot();
    o.insert("tracks".into(), seen.track_count.into());
    o.insert("regions".into(), seen.regions.len().into());
    let ready = elapsed(started);
    steps.insert("ready".into(), number(ready));
    if play {
        let playing = start_playing(runner);
        steps.insert("playing".into(), now());
        o.insert("playing".into(), playing.into());
        verified &= playing;
    }
    o.insert("seconds_at".into(), steps.into());
    o.insert("seconds".into(), number(ready));
    o.insert(
        "line".into(),
        summary_line(&format!("{} tracks", seen.track_count), ready, verified),
    );
    o.insert("next".into(), "ask for one change now (make the kick drier, another tempo, mute a part): the project is yours".into());
    if verified {
        Ok(ok(o))
    } else {
        Err(unverified(o))
    }
}

fn open_question_pending() -> bool {
    app::app().is_some_and(|app| dialogs::alert(&app).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let folder =
                std::env::temp_dir().join(format!("logicorgy-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            Scratch(folder)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_copy_never_overwrites() {
        let folder = Scratch::new("copy");
        let model = folder.0.join("model.logicx");
        std::fs::create_dir(&model).unwrap();
        std::fs::write(model.join("data"), "model").unwrap();
        let ask = |extra: Value| {
            let mut p = object(extra);
            p.insert("in".into(), folder.0.to_string_lossy().into());
            destination(&p, "Song")
        };
        let first = ask(json!({})).unwrap();
        assert_eq!(first, folder.0.join("Song.logicx"));
        copy_item(&model, &first).unwrap();
        std::fs::write(first.join("data"), "mine").unwrap();
        assert_eq!(ask(json!({})).unwrap(), folder.0.join("Song 2.logicx"));
        let taken = ask(json!({"save_as": "Song.logicx"})).unwrap_err();
        assert_eq!(taken.body["error"], "file_exists");
        assert!(copy_item(&model, &first).is_err());
        assert_eq!(std::fs::read(first.join("data")).unwrap(), b"mine");
        assert_eq!(std::fs::read(model.join("data")).unwrap(), b"model");
        for name in ["a/b", "a:b", ".logicx"] {
            assert!(ask(json!({"save_as": name})).is_err(), "{name}");
        }
        let nowhere = destination(&object(json!({"in": "/no/such/folder"})), "Song");
        assert_eq!(nowhere.unwrap_err().body["error"], "folder_not_found");
    }
}
