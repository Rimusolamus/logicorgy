use crate::shared::places;
use crate::shared::reply::{object, Object};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct TemplateInfo {
    pub slug: String,
    /// The model project; None for a template made of steps only.
    pub project: Option<PathBuf>,
    /// A template of steps: additive commands played in the open project (markers, vocal track, bus…).
    pub steps: Vec<Object>,
    pub title: String,
    pub phrase: String,
    pub summary: String,
    pub tempo: Option<i64>,
    pub tracks: Option<i64>,
    /// For the open project: a MIDI file (beside the model) and the patch to load on the track it creates.
    pub into_midi: Option<PathBuf>,
    pub into_patch: Option<String>,
    pub genre: String,
    /// "beat", "track", "pad", "bass"…; aliases are other words for it.
    pub part: String,
    pub aliases: Vec<String>,
}

/// The whole name first (slug, title or phrase). Else a part alone ("pad"): when several genres have it, the genre
/// comes from the genre given, else from the name of the open project ("Afro House Beat 2"). Never at random: on a tie,
/// the answer says which genres to choose from.
pub fn template_pick(
    all: &[TemplateInfo],
    wanted: &str,
    genre: &str,
    project_name: &str,
) -> (Option<TemplateInfo>, String) {
    let refuse = |why: String| (None, why);
    let found = |t: &TemplateInfo| (Some(t.clone()), String::new());
    let key = template_key(wanted);
    if key.is_empty() {
        return refuse("give the name of a template".into());
    }
    let named = |k: &str| -> Vec<&TemplateInfo> {
        all.iter()
            .filter(|t| {
                template_key(&t.slug) == k
                    || template_key(&t.title) == k
                    || (!t.phrase.is_empty() && template_key(&t.phrase) == k)
            })
            .collect()
    };
    let slugs = |list: &[&TemplateInfo]| -> String {
        let slugs: Vec<&str> = list.iter().map(|t| t.slug.as_str()).collect();
        slugs.join(", ")
    };
    let mut hits = named(&key);
    if hits.is_empty() && !genre.is_empty() {
        hits = named(&(template_key(genre) + &key));
    }
    match hits[..] {
        [] => {}
        [one] => return found(one),
        _ => {
            return refuse(format!(
                "several templates are named '{wanted}': {}",
                slugs(&hits)
            ))
        }
    }
    let parts: Vec<&TemplateInfo> = all
        .iter()
        .filter(|t| {
            !t.part.is_empty()
                && std::iter::once(&t.part)
                    .chain(&t.aliases)
                    .any(|w| template_key(w) == key)
        })
        .collect();
    match parts[..] {
        [] => {
            let available = if all.is_empty() {
                "none".into()
            } else {
                slugs(&all.iter().collect::<Vec<_>>())
            };
            return refuse(format!(
                "no template is named '{wanted}'. Available: {available}"
            ));
        }
        [one] => return found(one),
        _ => {}
    }
    let mut wanted_genre = template_key(genre);
    if wanted_genre.is_empty() {
        let project = template_key(project_name);
        wanted_genre = parts
            .iter()
            .map(|t| template_key(&t.genre))
            .filter(|g| !g.is_empty() && project.starts_with(g.as_str()))
            .max_by_key(String::len)
            .unwrap_or_default();
    }
    let of_genre: Vec<&&TemplateInfo> = parts
        .iter()
        .filter(|t| !wanted_genre.is_empty() && template_key(&t.genre) == wanted_genre)
        .collect();
    if let [one] = of_genre[..] {
        return found(one);
    }
    let genres: BTreeSet<&str> = parts
        .iter()
        .map(|t| t.genre.as_str())
        .filter(|g| !g.is_empty())
        .collect();
    let genres: Vec<&str> = genres.into_iter().collect();
    refuse(format!(
        "'{wanted}' exists for several genres: give genre, one of {}",
        genres.join(", ")
    ))
}

pub fn template_key(s: &str) -> String {
    const DIACRITIC_INSENSITIVE: usize = 128;
    let lower = NSString::from_str(&s.to_lowercase());
    let folded: Retained<NSString> = unsafe {
        msg_send![&*lower, stringByFoldingWithOptions: DIACRITIC_INSENSITIVE, locale: None::<&AnyObject>]
    };
    folded
        .to_string()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub fn templates_on_disk() -> Vec<TemplateInfo> {
    templates_in(&places::templates())
}

/// A <slug>.logicx and, beside it, an optional <slug>.json (title, phrase, summary, tempo, tracks…).
fn templates_in(dir: &Path) -> Vec<TemplateInfo> {
    let slugs: BTreeSet<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".logicx")
                .or(name.strip_suffix(".json"))
                .map(String::from)
        })
        .collect();
    slugs
        .into_iter()
        .filter_map(|slug| {
            let project = Some(dir.join(format!("{slug}.logicx"))).filter(|p| p.exists());
            let sheet = std::fs::read(dir.join(format!("{slug}.json")))
                .ok()
                .and_then(|data| serde_json::from_slice(&data).ok())
                .map(object)
                .unwrap_or_default();
            let info = read_sheet(dir, slug, project, &sheet);
            (info.project.is_some() || info.into_midi.is_some() || !info.steps.is_empty())
                .then_some(info)
        })
        .collect()
}

fn read_sheet(dir: &Path, slug: String, project: Option<PathBuf>, sheet: &Object) -> TemplateInfo {
    let text = |key: &str| sheet.get(key).and_then(Value::as_str).map(String::from);
    let int = |key: &str| {
        sheet
            .get(key)
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|d| d as i64)))
    };
    let mut info = TemplateInfo {
        title: text("title").unwrap_or_else(|| slug.clone()),
        slug,
        project,
        phrase: text("phrase").unwrap_or_default(),
        summary: text("summary").unwrap_or_default(),
        tempo: int("tempo"),
        tracks: int("tracks"),
        genre: text("genre").unwrap_or_default(),
        part: text("part").unwrap_or_default(),
        ..TemplateInfo::default()
    };
    // A list with one wrong item is no list at all: nothing of it is used.
    if let Some(Value::Array(steps)) = sheet.get("steps") {
        info.steps = steps
            .iter()
            .map(|s| s.as_object().cloned())
            .collect::<Option<_>>()
            .unwrap_or_default();
    }
    if let Some(Value::Array(aliases)) = sheet.get("aliases") {
        info.aliases = aliases
            .iter()
            .map(|a| a.as_str().map(String::from))
            .collect::<Option<_>>()
            .unwrap_or_default();
    }
    let into = sheet.get("into").and_then(Value::as_object);
    let midi = into
        .and_then(|i| i.get("midi"))
        .and_then(Value::as_str)
        .filter(|m| !m.contains('/'))
        .map(|m| dir.join(m))
        .filter(|f| f.exists());
    if midi.is_some() {
        info.into_midi = midi;
        info.into_patch = into
            .and_then(|i| i.get("patch"))
            .and_then(Value::as_str)
            .map(String::from);
    }
    info
}

pub fn listing(t: &TemplateInfo) -> Value {
    let mut o = json!({"name": t.slug, "title": t.title});
    for (key, text) in [
        ("phrase", &t.phrase),
        ("summary", &t.summary),
        ("genre", &t.genre),
        ("part", &t.part),
    ] {
        if !text.is_empty() {
            o[key] = text.as_str().into();
        }
    }
    for (key, value) in [("tempo", t.tempo), ("tracks", t.tracks)] {
        if let Some(value) = value {
            o[key] = value.into();
        }
    }
    let modes: Vec<&str> = [
        (t.project.is_some(), "new project"),
        (t.into_midi.is_some(), "into: 'current'"),
        (!t.steps.is_empty(), "steps in the open project"),
    ]
    .into_iter()
    .filter_map(|(has, mode)| has.then_some(mode))
    .collect();
    o["modes"] = modes.into();
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(wanted: &str, genre: &str, project: &str) -> Option<String> {
        template_pick(&all(), wanted, genre, project)
            .0
            .map(|t| t.slug)
    }

    fn all() -> Vec<TemplateInfo> {
        vec![
            t(
                "afro-house-beat",
                "afro house beat",
                "afro house",
                "beat",
                &[],
            ),
            t(
                "afro-house-pad",
                "afro house pad",
                "afro house",
                "pad",
                &["nappe"],
            ),
            t(
                "afro-house-bass",
                "afro house bass",
                "afro house",
                "bass",
                &[],
            ),
            t("techno-beat", "techno beat", "techno", "beat", &[]),
            t("techno-pad", "techno pad", "techno", "pad", &["nappe"]),
            t("markers", "markers", "", "", &[]),
        ]
    }

    fn t(slug: &str, phrase: &str, genre: &str, part: &str, aliases: &[&str]) -> TemplateInfo {
        TemplateInfo {
            slug: slug.into(),
            title: slug.into(),
            phrase: phrase.into(),
            genre: genre.into(),
            part: part.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            ..TemplateInfo::default()
        }
    }

    #[test]
    fn a_full_name_wins() {
        assert_eq!(pick("Afro House Pad", "", "").unwrap(), "afro-house-pad");
        assert_eq!(pick("markers", "", "Techno Beat").unwrap(), "markers");
    }

    #[test]
    fn a_part_alone_takes_the_genre_of_the_open_project() {
        assert_eq!(
            pick("nappe", "", "Afro House Beat 2").unwrap(),
            "afro-house-pad"
        );
        assert_eq!(pick("pad", "", "Techno Beat.logicx").unwrap(), "techno-pad");
        assert_eq!(pick("bass", "", "My Song").unwrap(), "afro-house-bass");
    }

    #[test]
    fn a_given_genre_wins_over_the_project_name() {
        assert_eq!(
            pick("nappe", "techno", "Afro House Beat").unwrap(),
            "techno-pad"
        );
        assert_eq!(pick("pad", "Afro House", "").unwrap(), "afro-house-pad");
    }

    #[test]
    fn no_guess_when_the_genre_is_unknown() {
        let (chosen, problem) = template_pick(&all(), "nappe", "", "My Song");
        assert!(chosen.is_none());
        assert!(
            problem.contains("afro house") && problem.contains("techno"),
            "{problem}"
        );
        assert_eq!(pick("beat", "", ""), None);
        assert_eq!(pick("choir", "", "Afro House Beat"), None);
        assert_eq!(pick("  ", "", ""), None);
    }

    #[test]
    fn keys_ignore_case_accents_and_punctuation() {
        assert_eq!(template_key("Été — Hip-Hop 2"), "etehiphop2");
    }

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
    fn templates_are_read_from_their_folder() {
        let folder = Scratch::new("templates");
        let put = |name: &str, text: &str| std::fs::write(folder.0.join(name), text).unwrap();
        std::fs::create_dir(folder.0.join("beat.logicx")).unwrap();
        put(
            "beat.json",
            r#"{"title": "Beat", "tempo": 92, "genre": "hip-hop", "part": "beat", "into": {"midi": "beat.mid", "patch": "Kit"}}"#,
        );
        put("beat.mid", "x");
        put("alone.json", r#"{"title": "No template"}"#);
        put("outside.json", r#"{"into": {"midi": "../beat.mid"}}"#);
        put(
            "steps.json",
            r#"{"steps": [{"command": "marker"}], "aliases": ["sections"]}"#,
        );
        let found = templates_in(&folder.0);
        let slugs: Vec<&str> = found.iter().map(|t| t.slug.as_str()).collect();
        assert_eq!(slugs, ["beat", "steps"]);
        assert_eq!(found[0].into_patch.as_deref(), Some("Kit"));
        assert_eq!(
            listing(&found[0]),
            json!({"name": "beat", "title": "Beat", "tempo": 92, "genre": "hip-hop", "part": "beat", "modes": ["new project", "into: 'current'"]})
        );
        assert_eq!(found[1].title, "steps");
        assert_eq!(
            listing(&found[1])["modes"],
            json!(["steps in the open project"])
        );
    }
}
