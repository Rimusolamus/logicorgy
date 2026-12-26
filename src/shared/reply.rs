//! The shape of every answer: what was observed, never what was hoped for.

use serde_json::{json, Map, Value};

pub const TOOL: &str = "logic";

pub fn object(v: Value) -> Object {
    match v {
        Value::Object(o) => o,
        _ => Object::new(),
    }
}

pub fn reply_of(outcome: Outcome) -> Reply {
    outcome.unwrap_or_else(|refusal| refusal)
}

/// `more` wins over what `o` already holds.
pub fn with(mut o: Object, more: Value) -> Object {
    o.extend(object(more));
    o
}

/// An unverified answer stops the caller as a refusal does.
pub fn accepted(outcome: Outcome) -> Outcome {
    match outcome {
        Ok(reply) if reply.is_error => Err(reply),
        other => other,
    }
}

pub fn base(command: &str) -> Object {
    let mut o = Object::new();
    o.insert("tool".into(), "logic".into());
    o.insert("command".into(), command.into());
    o
}

pub fn put(o: &mut Object, key: &str, value: impl Into<Value>) {
    o.insert(key.into(), value.into());
}

pub fn hinted(mut o: Object, hint: impl Into<String>) -> Reply {
    put(&mut o, "hint", hint.into());
    unverified(o)
}

pub fn needs_confirmation(hint: impl Into<String>) -> Reply {
    fail("confirmation_required", hint)
}

pub fn merged(base: &Object, over: Value) -> Object {
    let mut o = base.clone();
    o.extend(object(over));
    o
}

pub fn is_true(p: &Object, key: &str) -> bool {
    p.get(key) == Some(&Value::Bool(true))
}

pub type Object = Map<String, Value>;

#[derive(Debug, Clone)]
pub struct Reply {
    pub body: Object,
    pub is_error: bool,
}

/// `Err` carries a refusal, so commands can use `?`.
pub type Outcome<T = Reply> = Result<T, Reply>;

pub fn ok(mut body: Object) -> Reply {
    body.insert("success".into(), true.into());
    body.entry("verified").or_insert(Value::Bool(true));
    Reply {
        body,
        is_error: false,
    }
}

pub fn unverified(mut body: Object) -> Reply {
    body.insert("success".into(), false.into());
    body.insert("verified".into(), false.into());
    Reply {
        body,
        is_error: true,
    }
}

pub fn fail(code: &str, hint: impl Into<String>) -> Reply {
    let mut body = Object::new();
    body.insert("tool".into(), "logic".into());
    body.insert("error".into(), code.into());
    body.insert("hint".into(), hint.into().into());
    unverified(body)
}

impl Reply {
    pub fn into_result(self) -> Value {
        json!({"content": [{"type": "text", "text": Value::Object(self.body).to_string()}], "isError": self.is_error})
    }
}

/// Whole numbers are written without a fraction; NaN and infinities become null.
pub fn number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        Value::from(v as i64)
    } else {
        Value::from(v)
    }
}

pub fn opt_number(v: Option<f64>) -> Value {
    v.map_or(Value::Null, number)
}

pub fn unverified_with(mut o: Object, fields: Value) -> Outcome {
    o.extend(object(fields));
    Ok(unverified(o))
}

pub fn refusal_info(r: &Reply) -> (String, String) {
    let text = |key: &str, default: &str| {
        r.body
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string()
    };
    (text("error", "refused"), text("hint", ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_and_refusals() {
        let o = with(object(json!({"a": 1, "b": 1})), json!({"b": 2}));
        assert_eq!((o["a"].as_i64(), o["b"].as_i64()), (Some(1), Some(2)));
        assert!(accepted(Ok(unverified(Object::new()))).is_err());
        assert!(accepted(Ok(ok(Object::new()))).is_ok());
    }

    #[test]
    fn a_refusal_is_quoted() {
        assert_eq!(refusal_info(&fail("a", "b")), ("a".into(), "b".into()));
    }
}
