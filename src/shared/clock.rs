use crate::shared::reply::{number, Object};
use serde_json::Value;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

extern "C" {
    fn localtime_r(time: *const i64, out: *mut [u64; 8]) -> *mut [u64; 8];
    fn strftime(out: *mut u8, max: usize, format: *const i8, time: *const [u64; 8]) -> usize;
}

/// Local time, "2026-01-31 18:05:09".
pub fn stamp() -> String {
    local_time(now_seconds() as i64)
}

pub fn stamp_of(time: Option<SystemTime>) -> Value {
    time.map_or(Value::Null, |t| {
        let seconds = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        local_time(seconds as i64).into()
    })
}

pub fn local_time(seconds: i64) -> String {
    let (mut parts, mut out) = ([0u64; 8], [0u8; 32]);
    let length = unsafe {
        localtime_r(&seconds, &mut parts);
        strftime(
            out.as_mut_ptr(),
            out.len(),
            c"%Y-%m-%d %H:%M:%S".as_ptr(),
            &parts,
        )
    };
    String::from_utf8_lossy(&out[..length]).into_owned()
}

pub fn elapsed(started: Instant) -> f64 {
    rounded(started.elapsed().as_secs_f64(), 1)
}

pub fn tenths(started: Instant) -> Value {
    number(elapsed(started))
}

/// "2026-01-31T09-05-07Z": a UTC date that can stand in a file name.
pub fn file_stamp(seconds: u64) -> String {
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}-{:02}-{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub struct Stopwatch {
    start: Instant,
    pub steps: Object,
}

impl Stopwatch {
    pub fn new() -> Stopwatch {
        Stopwatch {
            start: Instant::now(),
            steps: Object::new(),
        }
    }

    pub fn mark(&mut self, label: &str) {
        let seconds = (self.start.elapsed().as_secs_f64() * 10.0).round() / 10.0;
        self.steps.insert(label.into(), number(seconds));
    }
}

pub fn rounded(value: f64, decimals: i32) -> f64 {
    let scale = 10f64.powi(decimals);
    (value * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_have_one_shape() {
        let s = stamp();
        assert_eq!(
            (s.len(), &s[4..5], &s[10..11], &s[13..14]),
            (19, "-", " ", ":")
        );
    }

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(file_stamp(0), "1970-01-01T00-00-00Z");
        assert_eq!(file_stamp(951_782_400), "2000-02-29T00-00-00Z");
        assert_eq!(file_stamp(1_767_225_599), "2025-12-31T23-59-59Z");
    }
}
