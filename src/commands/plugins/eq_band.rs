use crate::commands::plugins::window;
use crate::shared::params;
use crate::shared::reply::{fail, object, ok, unverified, Object, Outcome};
use serde_json::{json, Value};

/// Low to high, with the start of their parameters' names.
const EQ_BANDS: [(&str, &str); 8] = [
    ("low_cut", "Low Cut"),
    ("low_shelf", "Low Shelf"),
    ("peak1", "Peak 1"),
    ("peak2", "Peak 2"),
    ("peak3", "Peak 3"),
    ("peak4", "Peak 4"),
    ("high_shelf", "High Shelf"),
    ("high_cut", "High Cut"),
];

fn eq_band(text: &str) -> Option<(&'static str, &'static str)> {
    let wanted = text
        .to_lowercase()
        .replace(' ', "_")
        .replace("peak_", "peak");
    let rank = wanted.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    EQ_BANDS
        .into_iter()
        .find(|b| b.0 == wanted)
        .or_else(|| rank.and_then(|i| EQ_BANDS.get(i).copied()))
}

type Write = (String, &'static str, Value);

fn eq_writes(key: &str, label: &str, params: &Object) -> Outcome<Vec<Write>> {
    let mut writes = Vec::new();
    let is_cut = key.ends_with("_cut");
    if let Some(on) = params::boolean(params, &["on"]) {
        writes.push((format!("{label} On/Off"), "on", on.into()));
    }
    if let Some(hz) = params::double(params, &["frequency", "hz"]) {
        writes.push((format!("{label} Frequency"), "display", hz.into()));
    }
    if let Some(db) = params::double(params, &["gain", "db"]) {
        if is_cut {
            return Err(fail(
                "invalid_params",
                format!("{label} is a filter: it has a slope, not a gain"),
            ));
        }
        writes.push((format!("{label} Gain"), "display", db.into()));
    }
    if let Some(q) = params::double(params, &["q"]) {
        writes.push((format!("{label} Q-Factor"), "display", q.into()));
    }
    let slope = params::text(params, &["slope"]);
    if !slope.is_empty() {
        if !is_cut {
            return Err(fail(
                "invalid_params",
                "only low_cut and high_cut have a slope",
            ));
        }
        writes.push((format!("{label} Slope"), "option", slope.into()));
    }
    Ok(writes)
}

pub fn eq_band_command(params: &Object) -> Outcome {
    let (key, label) = eq_band(&params::text(params, &["band"])).ok_or_else(|| {
        fail("invalid_params", format!("eq_band needs band: {} (or 1…8, low to high), with track + slot (or window) of a Channel EQ", EQ_BANDS.map(|b| b.0).join(" | ")))
    })?;
    let address: Object = params
        .iter()
        .filter(|(k, _)| {
            ["track", "slot", "window", "plugin", "strip", "insert"].contains(&k.as_str())
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let writes = eq_writes(key, label, params)?;
    let mut o = object(json!({"tool": "logic", "command": "eq_band", "band": key}));
    if writes.is_empty() {
        let mut read = address;
        read.insert("filter".into(), label.into());
        let listed = window::plugin_command("params", &read)?;
        if listed.is_error {
            return Ok(listed);
        }
        let field = |key: &str| listed.body.get(key).cloned();
        o.insert("plugin".into(), field("plugin").unwrap_or(Value::Null));
        o.insert("params".into(), field("params").unwrap_or(json!([])));
        o.insert(
            "note".into(),
            "read only: give on, frequency (Hz), gain (dB), q or slope, with confirmed: true"
                .into(),
        );
        return Ok(ok(o));
    }
    if !params::confirmed(params) {
        return Err(fail(
            "confirmation_required",
            "eq_band changes the equaliser: call again with confirmed: true",
        ));
    }
    let mut changes: Vec<Value> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    for (param, key, value) in writes {
        let mut set = address.clone();
        set.insert("param".into(), param.as_str().into());
        set.insert(key.into(), value);
        set.insert("confirmed".into(), true.into());
        let read = window::plugin_command("set", &set).unwrap_or_else(|refusal| refusal);
        let is_true = |key: &str| read.body.get(key) == Some(&Value::Bool(true));
        let text = |key: &str| read.body.get(key).and_then(Value::as_str).unwrap_or("");
        let (success, verified, error) = (is_true("success"), is_true("verified"), text("error"));
        let mut row = object(json!({"param": param, "success": success, "verified": verified}));
        for side in ["after", "before"] {
            if let Some(state) = read.body.get(side).and_then(Value::as_object) {
                let shown = state.get("display").or_else(|| state.get("value"));
                row.insert(side.into(), shown.cloned().unwrap_or(Value::Null));
            }
        }
        if !success || !verified {
            let hint = Some(text("hint"))
                .filter(|h| !h.is_empty())
                .unwrap_or(error);
            problems.push(format!("{param}: {hint}"));
        }
        if !o.contains_key("plugin") {
            let plugin = read.body.get("plugin").cloned();
            o.insert("plugin".into(), plugin.unwrap_or(Value::Null));
        }
        changes.push(row.into());
        if !success && ["param_not_found", "slot_empty", "window_not_opened"].contains(&error) {
            break;
        }
    }
    o.insert("changes".into(), changes.into());
    if problems.is_empty() {
        return Ok(ok(o));
    }
    o.insert("hint".into(), problems.join(" ; ").into());
    Ok(unverified(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_by_name_or_rank() {
        assert_eq!(eq_band("Peak 2"), Some(("peak2", "Peak 2")));
        assert_eq!(eq_band("low shelf"), Some(("low_shelf", "Low Shelf")));
        assert_eq!(eq_band("8"), Some(("high_cut", "High Cut")));
        assert_eq!(eq_band("0"), None);
        assert_eq!(eq_band("9"), None);
        assert_eq!(eq_band(""), None);
    }

    #[test]
    fn a_filter_has_a_slope_and_no_gain() {
        let writes = |key, label, v: Value| eq_writes(key, label, &object(v));
        assert!(writes("low_cut", "Low Cut", json!({"gain": 3})).is_err());
        assert!(writes("peak1", "Peak 1", json!({"slope": "12 dB/Oct"})).is_err());
        let list = writes(
            "peak1",
            "Peak 1",
            json!({"db": "-2,5", "hz": 300, "on": true}),
        )
        .unwrap();
        let names: Vec<&str> = list.iter().map(|w| w.0.as_str()).collect();
        assert_eq!(names, ["Peak 1 On/Off", "Peak 1 Frequency", "Peak 1 Gain"]);
        assert_eq!(list[2].2, -2.5);
    }
}
