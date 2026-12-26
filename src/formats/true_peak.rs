//! True peak (ITU-R BS.1770, annex 2): the level the sound reaches between its samples, once converted.

use std::f64::consts::PI;

#[link(name = "Accelerate", kind = "framework")]
extern "C" {
    fn vDSP_maxmgv(a: *const f32, stride: isize, out: *mut f32, n: usize);
    fn vDSP_conv(
        signal: *const f32,
        signal_stride: isize,
        filter: *const f32,
        filter_stride: isize,
        out: *mut f32,
        out_stride: isize,
        n: usize,
        taps: usize,
    );
}

const TAPS: usize = 32;
const CHUNK: usize = 4096;

/// The highest level of any channel, linear, sampled at 192 kHz or more.
pub fn true_peak(channels: &[Vec<f32>], sample_rate: f64) -> f64 {
    let oversampling = match sample_rate {
        r if r < 96_000.0 => 4,
        r if r < 192_000.0 => 2,
        _ => 1,
    };
    let filters: Vec<[f32; TAPS]> = (1..oversampling)
        .map(|k| interpolator(f64::from(k) / f64::from(oversampling)))
        .collect();
    let highest = channels.iter().map(|c| magnitude(c)).fold(0.0, f32::max);
    channels
        .iter()
        .fold(highest, |peak, c| peak_between(c, &filters, peak))
        .into()
}

/// Weights that give the value at `at` (0 to 1) between the two middle samples of `TAPS`: a windowed sinc.
fn interpolator(at: f64) -> [f32; TAPS] {
    let half = TAPS as f64 / 2.0;
    let weights: [f64; TAPS] = std::array::from_fn(|i| {
        let x = i as f64 - (half - 1.0) - at;
        (PI * x).sin() / (PI * x) * (0.5 + 0.5 * (PI * x / half).cos())
    });
    let sum: f64 = weights.iter().sum();
    weights.map(|w| (w / sum) as f32)
}

fn magnitude(samples: &[f32]) -> f32 {
    let mut out = 0f32;
    unsafe { vDSP_maxmgv(samples.as_ptr(), 1, &mut out, samples.len()) };
    out
}

/// The highest of `peak` and of the values between the samples.
fn peak_between(samples: &[f32], filters: &[[f32; TAPS]], mut peak: f32) -> f32 {
    // No value between samples can exceed the samples around it by more than this: quiet passages are skipped.
    let gain = filters
        .iter()
        .map(|f| f.iter().map(|w| w.abs()).sum::<f32>())
        .fold(0.0, f32::max);
    let mut window = Vec::with_capacity(CHUNK + TAPS);
    let mut between = [0f32; CHUNK];
    for start in (0..samples.len()).step_by(CHUNK) {
        let count = CHUNK.min(samples.len() - start);
        // Silence before the first sample and after the last one.
        let before = TAPS / 2 - 1;
        window.clear();
        window.resize(before.saturating_sub(start), 0.0);
        let end = samples.len().min(start + count + TAPS / 2);
        window.extend(&samples[start.saturating_sub(before)..end]);
        window.resize(count + TAPS - 1, 0.0);
        if magnitude(&window) * gain <= peak {
            continue;
        }
        for filter in filters {
            unsafe {
                vDSP_conv(
                    window.as_ptr(),
                    1,
                    filter.as_ptr(),
                    1,
                    between.as_mut_ptr(),
                    1,
                    count,
                    TAPS,
                );
            }
            peak = peak.max(magnitude(&between[..count]));
        }
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{sine, RATE};

    fn quarter_rate_tone(seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE) as usize)
            .map(|n| (PI / 2.0 * n as f64 + PI / 4.0).sin() as f32)
            .collect()
    }

    fn near(a: f64, b: f64, accuracy: f64) {
        assert!((a - b).abs() <= accuracy, "{a} is not {b}");
    }

    #[test]
    fn a_tone_whose_samples_miss_its_crests() {
        let tone = quarter_rate_tone(0.5);
        near(magnitude(&tone).into(), 0.5f64.sqrt(), 0.0001);
        // Its sudden start rings a little above 1.
        let steady = true_peak(std::slice::from_ref(&tone), RATE);
        assert!((0.995..1.1).contains(&steady), "{steady}");
        let faded: Vec<f32> = tone
            .iter()
            .enumerate()
            .map(|(i, x)| x * (i.min(tone.len() - 1 - i) as f32 / 4800.0).min(1.0))
            .collect();
        near(true_peak(&[faded], RATE), 1.0, 0.005);
    }

    #[test]
    fn a_slow_tone_and_the_loudest_channel() {
        near(true_peak(&[sine(100.0, 0.5, 0.5)], RATE), 0.5, 0.001);
        let both = [sine(100.0, 0.2, 0.5), sine(100.0, 0.8, 0.5)];
        near(true_peak(&both, RATE), 0.8, 0.001);
        assert_eq!(true_peak(&[vec![0.0; 100]], RATE), 0.0);
        assert_eq!(true_peak(&[], RATE), 0.0);
    }

    #[test]
    fn a_crest_is_found_wherever_it_falls_in_a_chunk() {
        for at in [
            0,
            1,
            20,
            CHUNK - 17,
            CHUNK - 1,
            CHUNK,
            CHUNK + 1,
            2 * CHUNK - 1,
        ] {
            let mut signal = vec![0f32; 2 * CHUNK + 40];
            signal[at] = 0.5;
            signal[at + 1] = 0.5;
            // Half-way between two equal samples alone in silence: 0.5 * 2 * sinc(1/2).
            near(true_peak(&[signal], RATE), 2.0 / PI, 0.01);
        }
    }
}
