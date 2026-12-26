//! Recipes tell an agent the order of the calls, why, and when to stop; they do nothing by themselves. Resources are
//! common readings under a `logic://` address, served by the same commands.

use crate::shared::reply::{fail, ok, Outcome};
use serde_json::{json, Value};
use std::sync::LazyLock;

static RECIPES: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/recipes.json")).expect("embedded JSON is valid")
});

static RESOURCES: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/resources.json"))
        .expect("embedded JSON is valid")
});

pub fn report(id: &str) -> Outcome {
    let wanted = id.trim().to_lowercase();
    let mut o = if wanted.is_empty() {
        let list: Vec<Value> = RECIPES
            .iter()
            .map(|r| json!({"id": r["id"], "title": r["title"], "when": r["when"]}))
            .collect();
        json!({"count": list.len(), "recipes": list, "note": "a recipe changes nothing: it is the order of calls for a common job. help {topic: 'recipes', recipe: '<id>'} gives its steps"})
    } else {
        RECIPES
            .iter()
            .find(|r| r["id"] == wanted.as_str())
            .cloned()
            .ok_or_else(|| {
                let known: Vec<&str> = RECIPES.iter().filter_map(|r| r["id"].as_str()).collect();
                fail(
                    "unknown_recipe",
                    format!("no recipe '{wanted}'. Recipes: {}", known.join(", ")),
                )
            })?
    };
    o["tool"] = "logic".into();
    o["command"] = "help".into();
    o["topic"] = "recipes".into();
    Ok(ok(o.as_object().cloned().unwrap_or_default()))
}

pub fn resources() -> Value {
    RESOURCES.iter().map(|r| json!({"uri": r["uri"], "name": r["name"], "description": r["description"], "mimeType": r["mimeType"]})).collect()
}

pub fn resource_arguments(uri: &str) -> Option<Value> {
    let wanted = uri.trim().to_lowercase();
    if let Some(id) = wanted
        .strip_prefix("logic://recipes/")
        .filter(|id| !id.is_empty())
    {
        return Some(json!({"command": "help", "params": {"topic": "recipes", "recipe": id}}));
    }
    let wanted = wanted.strip_suffix('/').unwrap_or(&wanted);
    RESOURCES
        .iter()
        .find(|r| r["uri"] == wanted)
        .map(|r| r["serve"].clone())
}

pub fn known_uris() -> String {
    RESOURCES
        .iter()
        .filter_map(|r| r["uri"].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::registry;

    #[test]
    fn every_step_and_resource_names_a_command() {
        for r in RECIPES.iter() {
            for step in r["steps"].as_array().unwrap() {
                let name = step["command"].as_str().unwrap();
                assert!(registry::find(name).is_some(), "{name} in {}", r["id"]);
            }
        }
        for r in RESOURCES.iter() {
            assert!(registry::find(r["serve"]["command"].as_str().unwrap()).is_some());
        }
    }

    #[test]
    fn addresses() {
        assert_eq!(
            resource_arguments("logic://Mixer/").unwrap()["command"],
            "mixer"
        );
        assert_eq!(
            resource_arguments("logic://recipes/bounce_ready").unwrap()["params"]["recipe"],
            "bounce_ready"
        );
        assert!(resource_arguments("logic://nope").is_none());
        assert!(report("nope").is_err());
    }
}
