//! Reading a command's parameters. Agents send "3" for 3 or "true" for true: accepted, except for confirmations.

use crate::shared::reply::{fail, Object, Outcome, Reply};
use serde_json::Value;

/// The parameters of a call. `params` may be missing (they are then laid flat beside `command`) or arrive as a JSON text.
pub fn given(call: &Value) -> Outcome<Object> {
    let refusal = || {
        fail(
            "invalid_params",
            "params must be an object like {\"track\": 0}",
        )
    };
    match call.get("params") {
        None => {
            let mut flat = call.as_object().cloned().unwrap_or_default();
            flat.remove("command");
            Ok(flat)
        }
        Some(Value::Null) => Ok(Object::new()),
        Some(Value::Object(o)) => Ok(o.clone()),
        Some(Value::String(s)) => serde_json::from_str(s).map_err(|_| refusal()),
        Some(_) => Err(refusal()),
    }
}

/// An empty text counts as given.
pub fn text_or(p: &Object, keys: &[&str], default: &str) -> String {
    let given = keys
        .iter()
        .filter_map(|k| p.get(*k))
        .any(|v| matches!(v, Value::String(_) | Value::Bool(_) | Value::Number(_)));
    if given {
        text(p, keys)
    } else {
        default.into()
    }
}

pub fn text(p: &Object, keys: &[&str]) -> String {
    for value in keys.iter().filter_map(|k| p.get(*k)) {
        match value {
            Value::String(s) => return s.clone(),
            Value::Bool(b) => return b.to_string(),
            Value::Number(n) => {
                return match n.as_f64() {
                    Some(d) if d.fract() == 0.0 && d.abs() < 1e15 => (d as i64).to_string(),
                    _ => n.to_string(),
                }
            }
            _ => {}
        }
    }
    String::new()
}

pub fn int(p: &Object, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .filter_map(|k| p.get(*k))
        .find_map(|value| match value {
            Value::Number(n) => n.as_i64().or_else(|| {
                n.as_f64()
                    .filter(|d| d.fract() == 0.0 && d.abs() < 1e15)
                    .map(|d| d as i64)
            }),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        })
}

/// A decimal comma is accepted.
pub fn double(p: &Object, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .filter_map(|k| p.get(*k))
        .find_map(|value| match value {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s
                .trim()
                .replace(',', ".")
                .parse()
                .ok()
                .filter(|d: &f64| d.is_finite()),
            _ => None,
        })
}

pub fn boolean(p: &Object, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .filter_map(|k| p.get(*k))
        .find_map(|value| match value {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => match n.as_i64() {
                Some(0) => Some(false),
                Some(1) => Some(true),
                _ => None,
            },
            Value::String(s) => match s.trim().to_lowercase().as_str() {
                "true" | "on" | "yes" | "1" => Some(true),
                "false" | "off" | "no" | "0" => Some(false),
                _ => None,
            },
            _ => None,
        })
}

/// Only a real JSON `true` is an agreement.
pub fn confirmed(p: &Object) -> bool {
    p.get("confirmed") == Some(&Value::Bool(true))
}

pub fn unknown(p: &Object, usage: &str) -> Vec<String> {
    let words: Vec<&str> = usage
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .collect();
    let mut out: Vec<String> = p
        .keys()
        .filter(|k| *k != "confirmed" && !words.contains(&k.as_str()))
        .cloned()
        .collect();
    out.sort();
    out
}

/// "list" when the action is not given.
pub fn action_name(p: &Object) -> String {
    let action = text(p, &["action"]);
    if action.is_empty() && p.get("action") != Some(&Value::from("")) {
        return "list".into();
    }
    action.to_lowercase()
}

/// An index that is present but unreadable or negative is an error, never a silent 0.
pub fn index_param(params: &Object) -> (Option<usize>, Option<Reply>) {
    if !params.contains_key("index") {
        return (None, None);
    }
    match int(params, &["index"]).and_then(|i| usize::try_from(i).ok()) {
        Some(i) => (Some(i), None),
        None => (
            None,
            Some(fail("invalid_params", "index must be an integer >= 0")),
        ),
    }
}

pub fn read_index(params: &Object) -> Outcome<Option<usize>> {
    match index_param(params) {
        (_, Some(error)) => Err(error),
        (index, None) => Ok(index),
    }
}

pub fn float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
    .filter(|d: &f64| d.is_finite())
}

pub fn whole_number(value: Option<&Value>) -> Option<i64> {
    float(value)
        .filter(|d| d.abs() < 1e9)
        .map(|d| d.round() as i64)
}

/// Some clients write nested objects as JSON text.
pub fn object_param(value: Option<&Value>) -> Option<Object> {
    match value? {
        Value::Object(o) => Some(o.clone()),
        Value::String(s) => serde_json::from_str(s).ok(),
        _ => None,
    }
}

pub fn array_param(value: Option<&Value>) -> Option<Vec<Value>> {
    match value? {
        Value::Array(a) => Some(a.clone()),
        Value::String(s) => serde_json::from_str(s).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(v: Value) -> Object {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn params_come_in_three_shapes() {
        let track = |v: Value| given(&v).unwrap()["track"].clone();
        assert_eq!(track(json!({"command": "open", "params": {"track": 1}})), 1);
        assert_eq!(track(json!({"command": "open", "track": 1})), 1);
        assert_eq!(
            track(json!({"command": "open", "params": "{\"track\": 1}"})),
            1
        );
        assert!(given(&json!({"params": [1]})).is_err());
    }

    #[test]
    fn loose_forms_are_read() {
        let p = object(json!({"a": "3", "b": 3.0, "c": "2,5", "d": "on", "e": 1e20}));
        assert_eq!(int(&p, &["a"]), Some(3));
        assert_eq!(int(&p, &["b"]), Some(3));
        assert_eq!(int(&p, &["e"]), None);
        assert_eq!(int(&p, &["missing", "a"]), Some(3));
        assert_eq!(double(&p, &["c"]), Some(2.5));
        assert_eq!(boolean(&p, &["d"]), Some(true));
        assert_eq!(text(&p, &["b"]), "3");
    }

    #[test]
    fn a_text_is_not_a_confirmation() {
        assert!(confirmed(&object(json!({"confirmed": true}))));
        assert!(!confirmed(&object(json!({"confirmed": "true"}))));
        assert!(!confirmed(&object(json!({"confirmed": 1}))));
    }

    #[test]
    fn unknown_parameters_are_named() {
        let p = object(json!({"track": 0, "slott": 1, "confirmed": true}));
        assert_eq!(unknown(&p, "params {track, slot}"), ["slott"]);
    }

    #[test]
    fn an_unreadable_index_is_an_error() {
        let read = |v: Value| index_param(&object(v));
        assert!(matches!(read(json!({})), (None, None)));
        assert!(matches!(read(json!({"index": "2"})), (Some(2), None)));
        assert!(matches!(read(json!({"index": -1})), (None, Some(_))));
        assert!(matches!(read(json!({"index": "x"})), (None, Some(_))));
    }

    #[test]
    fn numbers_from_the_caller_are_never_infinite() {
        let n = |v: Value| float(Some(&v));
        assert_eq!(n(json!("123,63")), Some(123.63));
        assert_eq!(n(json!(4)), Some(4.0));
        assert_eq!(n(json!("nan")), None);
        assert_eq!(n(json!("inf")), None);
        assert_eq!(float(None), None);
        assert_eq!(whole_number(Some(&json!(1e30))), None);
        assert_eq!(whole_number(Some(&json!("4"))), Some(4));
    }

    #[test]
    fn analysis_given_as_text_is_read() {
        let text = json!("{\"bpm\": 123.6, \"key\": \"Db minor\"}");
        assert_eq!(object_param(Some(&text)).unwrap()["key"], "Db minor");
        assert_eq!(object_param(Some(&json!("not json"))), None);
        assert_eq!(array_param(Some(&json!("[1, 2]"))).unwrap().len(), 2);
    }

    #[test]
    fn absurd_numbers_are_refused() {
        let int = |v: Value| int(&object(json!({"n": v})), &["n"]);
        assert_eq!(int(json!(1e20)), None);
        assert_eq!(int(json!(2.5)), None);
        assert_eq!(int(json!(64.0)), Some(64));
    }
}
