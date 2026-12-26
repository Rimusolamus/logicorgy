use crate::macos::ax::Element;
use crate::shared::reply::number;
use serde_json::Value;

/// The fader's raw positions in dB, measured in Logic.
#[rustfmt::skip]
pub const FADER_LAW: &[f64] = &[
        f64::NEG_INFINITY, -95.0, -90.0, -85.0, -80.0, -75.0, -70.0, -65.0, -60.0, -58.0, -56.0, -54.0, -52.0,
        -50.0, -48.0, -46.0, -44.0, -42.0, -41.0, -40.0, -39.0, -38.0, -37.0, -36.0, -35.0, -34.0,
        -33.0, -32.0, -31.0, -30.0, -29.5, -29.0, -28.5, -28.0, -27.5, -27.0, -26.5, -26.0, -25.5,
        -25.0, -24.5, -24.0, -23.5, -23.0, -22.5, -22.0, -21.5, -21.0, -20.5, -20.0, -19.5, -19.0,
        -18.5, -18.0, -17.8, -17.6, -17.4, -17.2, -17.0, -16.8, -16.6, -16.4, -16.2, -16.0, -15.8,
        -15.6, -15.4, -15.2, -15.0, -14.8, -14.6, -14.4, -14.2, -14.0, -13.8, -13.6, -13.4, -13.2,
        -13.0, -12.8, -12.6, -12.4, -12.2, -12.0, -11.8, -11.6, -11.4, -11.2, -11.0, -10.8, -10.6,
        -10.4, -10.2, -10.0, -9.8, -9.6, -9.4, -9.2, -9.0, -8.8, -8.6, -8.4, -8.2, -8.0,
        -7.8, -7.6, -7.4, -7.2, -7.0, -6.8, -6.6, -6.4, -6.2, -6.0, -5.9, -5.8, -5.7,
        -5.6, -5.5, -5.4, -5.3, -5.2, -5.1, -5.0, -4.9, -4.8, -4.7, -4.6, -4.5, -4.4,
        -4.3, -4.2, -4.1, -4.0, -3.9, -3.8, -3.7, -3.6, -3.5, -3.4, -3.3, -3.2, -3.1,
        -3.0, -2.9, -2.8, -2.7, -2.6, -2.5, -2.4, -2.3, -2.2, -2.1, -2.0, -1.9, -1.8,
        -1.7, -1.6, -1.5, -1.4, -1.3, -1.2, -1.1, -1.0, -0.9, -0.8, -0.7, -0.6, -0.5,
        -0.4, -0.3, -0.2, -0.1, 0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8,
        0.9, 1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6, 1.7, 1.8, 1.9, 2.0, 2.1,
        2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 2.8, 2.9, 3.0, 3.1, 3.2, 3.3, 3.4,
        3.5, 3.6, 3.7, 3.8, 3.9, 4.0, 4.1, 4.2, 4.3, 4.4, 4.5, 4.6, 4.7,
        4.8, 4.9, 5.0, 5.1, 5.2, 5.3, 5.4, 5.5, 5.6, 5.7, 5.8, 5.9, 6.0,
];

pub fn fader_level(fader: &Element) -> Option<Value> {
    let [raw, max] = fader.numbers(["AXValue", "AXMaxValue"]);
    if max? as usize != FADER_LAW.len() - 1 {
        return None;
    }
    let db = *FADER_LAW.get(raw.filter(|r| *r >= 0.0)? as usize)?;
    Some(if db.is_infinite() {
        "-inf".into()
    } else {
        number(db)
    })
}

/// A raw fader position in dB. The displayed level is not refreshed when the strip is off screen: only the raw value and
/// the measured law are trusted.
pub fn fader_db(raw: f64) -> Value {
    if raw.is_nan() || raw < 0.0 {
        return Value::Null;
    }
    match FADER_LAW.get(raw as usize) {
        Some(db) if db.is_infinite() => "-inf".into(),
        Some(db) => number(*db),
        None => Value::Null,
    }
}

pub fn fader_position(db: f64) -> usize {
    if db.is_infinite() {
        return 0;
    }
    (1..FADER_LAW.len())
        .min_by(|a, b| {
            (FADER_LAW[*a] - db)
                .abs()
                .total_cmp(&(FADER_LAW[*b] - db).abs())
        })
        .unwrap_or(173)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_law_is_whole_and_rising() {
        assert_eq!(FADER_LAW[0], f64::NEG_INFINITY);
        assert_eq!(FADER_LAW.last(), Some(&6.0));
        assert!(FADER_LAW.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn fader_positions() {
        assert_eq!(fader_position(0.0), 173);
        assert_eq!(fader_position(6.0), 233);
        assert_eq!(fader_position(f64::NEG_INFINITY), 0);
        assert_eq!(fader_position(-96.0), 1);
        assert_eq!(fader_db(173.0), 0);
        assert_eq!(fader_db(0.0), "-inf");
        assert_eq!(fader_db(f64::NAN), Value::Null);
        assert_eq!(fader_db(234.0), Value::Null);
    }
}
