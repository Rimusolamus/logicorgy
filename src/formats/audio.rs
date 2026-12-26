//! Levels, loudness (LUFS) and spectrum of an audio file: the server cannot hear what Logic plays, but it can measure a
//! bounce.

use core_foundation::base::TCFType;
use core_foundation::url::{CFURLRef, CFURL};
use std::collections::HashSet;
use std::f64::consts::PI;
use std::ffi::c_void;
use std::path::Path;

pub fn audio_seconds(path: &str) -> Option<f64> {
    #[link(name = "AudioToolbox", kind = "framework")]
    extern "C" {
        fn ExtAudioFileOpenURL(url: CFURLRef, out: *mut *mut c_void) -> i32;
        fn ExtAudioFileGetProperty(
            file: *mut c_void,
            property: u32,
            size: *mut u32,
            out: *mut c_void,
        ) -> i32;
        fn ExtAudioFileDispose(file: *mut c_void) -> i32;
    }
    #[repr(C)]
    #[derive(Default)]
    struct Format {
        sample_rate: f64,
        rest: [u32; 8],
    }
    const FILE_FORMAT: u32 = u32::from_be_bytes(*b"ffmt");
    const FILE_FRAMES: u32 = u32::from_be_bytes(*b"#frm");
    let url = CFURL::from_path(path, false)?;
    let mut file = std::ptr::null_mut();
    let (mut format, mut frames) = (Format::default(), 0i64);
    let good = unsafe {
        if ExtAudioFileOpenURL(url.as_concrete_TypeRef(), &mut file) != 0 {
            return None;
        }
        let read = |property: u32, size: usize, out: *mut c_void| {
            ExtAudioFileGetProperty(file, property, &mut (size as u32), out) == 0
        };
        let good = read(
            FILE_FORMAT,
            std::mem::size_of::<Format>(),
            (&raw mut format).cast(),
        ) && read(FILE_FRAMES, 8, (&raw mut frames).cast());
        ExtAudioFileDispose(file);
        good
    };
    let seconds = frames as f64 / format.sample_rate;
    (good && seconds.is_finite() && seconds > 0.0).then_some(seconds)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct StreamDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    channels: u32,
    byte_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    count: u32,
    buffer: AudioBuffer,
}

#[repr(C)]
struct SplitComplex {
    real: *mut f32,
    imaginary: *mut f32,
}

type ExtAudioFileRef = *mut c_void;

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn ExtAudioFileOpenURL(url: CFURLRef, out: *mut ExtAudioFileRef) -> i32;
    fn ExtAudioFileGetProperty(
        f: ExtAudioFileRef,
        id: u32,
        size: *mut u32,
        out: *mut c_void,
    ) -> i32;
    fn ExtAudioFileSetProperty(f: ExtAudioFileRef, id: u32, size: u32, data: *const c_void) -> i32;
    fn ExtAudioFileRead(f: ExtAudioFileRef, frames: *mut u32, buffers: *mut AudioBufferList)
        -> i32;
    fn ExtAudioFileDispose(f: ExtAudioFileRef) -> i32;
}

#[link(name = "Accelerate", kind = "framework")]
extern "C" {
    fn vDSP_maxmgv(a: *const f32, stride: isize, out: *mut f32, n: usize);
    fn vDSP_rmsqv(a: *const f32, stride: isize, out: *mut f32, n: usize);
    fn vDSP_meanv(a: *const f32, stride: isize, out: *mut f32, n: usize);
    fn vDSP_measqv(a: *const f32, stride: isize, out: *mut f32, n: usize);
    fn vDSP_create_fftsetup(log2n: usize, radix: i32) -> *mut c_void;
    fn vDSP_destroy_fftsetup(setup: *mut c_void);
    fn vDSP_hann_window(out: *mut f32, n: usize, flag: i32);
    fn vDSP_ctoz(c: *const f32, stride: isize, z: *const SplitComplex, z_stride: isize, n: usize);
    fn vDSP_fft_zrip(
        setup: *mut c_void,
        z: *const SplitComplex,
        stride: isize,
        log2n: usize,
        direction: i32,
    );
    fn vDSP_zvmags(
        z: *const SplitComplex,
        stride: isize,
        out: *mut f32,
        out_stride: isize,
        n: usize,
    );
}

const fn four_cc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const FILE_FORMAT: u32 = four_cc(b"ffmt");
const CLIENT_FORMAT: u32 = four_cc(b"cfmt");
const FILE_LENGTH: u32 = four_cc(b"#frm");
const LINEAR_PCM: u32 = four_cc(b"lpcm");
const FLOAT_PACKED: u32 = 1 | 8;

#[derive(Debug, Clone, Default)]
pub struct Levels {
    /// Per channel, dBFS.
    pub peak_db: Vec<f64>,
    pub rms_db: Vec<f64>,
    pub dc_offset: Vec<f64>,
    pub clipped_samples: usize,
    pub lufs: Option<f64>,
    pub silent_start_seconds: f64,
    pub silent_end_seconds: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    pub name: &'static str,
    pub low: f64,
    pub high: f64,
    pub db: f64,
}

const BAND_EDGES: [(&str, f64, f64); 7] = [
    ("sub (20-60 Hz)", 20.0, 60.0),
    ("bass (60-250 Hz)", 60.0, 250.0),
    ("low mids (250-500 Hz)", 250.0, 500.0),
    ("mids (500 Hz-2 kHz)", 500.0, 2000.0),
    ("high mids (2-4 kHz)", 2000.0, 4000.0),
    ("presence (4-6 kHz)", 4000.0, 6000.0),
    ("air (6-20 kHz)", 6000.0, 20000.0),
];

pub const MAX_SAMPLES: i64 = 96_000_000;

pub fn db(linear: f64) -> f64 {
    if linear > 0.0 {
        20.0 * linear.log10()
    } else {
        f64::NEG_INFINITY
    }
}

struct AudioFile(ExtAudioFileRef);

impl Drop for AudioFile {
    fn drop(&mut self) {
        unsafe { ExtAudioFileDispose(self.0) };
    }
}

fn check(status: i32) -> Result<(), String> {
    if status == 0 {
        return Ok(());
    }
    Err(format!(
        "The operation couldn’t be completed. (com.apple.coreaudio.avfaudio error {status}.)"
    ))
}

impl AudioFile {
    fn open(path: &Path) -> Result<AudioFile, String> {
        let url = CFURL::from_path(path, false).ok_or("the path is not valid")?;
        let mut file: ExtAudioFileRef = std::ptr::null_mut();
        check(unsafe { ExtAudioFileOpenURL(url.as_concrete_TypeRef(), &mut file) })?;
        Ok(AudioFile(file))
    }

    fn property<T: Default>(&self, id: u32) -> Result<T, String> {
        let (mut value, mut size) = (T::default(), std::mem::size_of::<T>() as u32);
        check(unsafe {
            ExtAudioFileGetProperty(self.0, id, &mut size, (&mut value as *mut T).cast())
        })?;
        Ok(value)
    }

    fn length(&self) -> Result<i64, String> {
        self.property(FILE_LENGTH)
    }
}

pub fn length(path: &Path) -> Result<i64, String> {
    AudioFile::open(path)?.length()
}

/// Channels, sample rate, bit depth or 0, "PCM" | "compressed".
pub type Samples = (Vec<Vec<f32>>, f64, i64, String);

/// The file as floats, channel by channel. Stops at max_seconds, or at MAX_SAMPLES if that comes first.
pub fn read(path: &Path, max_seconds: f64) -> Result<Samples, String> {
    let file = AudioFile::open(path)?;
    let format: StreamDescription = file.property(FILE_FORMAT)?;
    let rate = format.sample_rate;
    let count = format.channels_per_frame.max(1) as usize;
    let frames = file
        .length()?
        .min((max_seconds * rate) as i64)
        .min(MAX_SAMPLES / count as i64);
    if frames <= 0 {
        return Err("the file holds no audio".into());
    }
    let frame_size = 4 * count as u32;
    let client = StreamDescription {
        sample_rate: rate,
        format_id: LINEAR_PCM,
        format_flags: FLOAT_PACKED,
        bytes_per_packet: frame_size,
        frames_per_packet: 1,
        bytes_per_frame: frame_size,
        channels_per_frame: count as u32,
        bits_per_channel: 32,
        reserved: 0,
    };
    check(unsafe {
        ExtAudioFileSetProperty(
            file.0,
            CLIENT_FORMAT,
            std::mem::size_of::<StreamDescription>() as u32,
            (&client as *const StreamDescription).cast(),
        )
    })?;
    const CHUNK: usize = 65_536;
    let frames = frames as usize;
    let mut channels = vec![Vec::with_capacity(frames); count];
    let mut chunk = vec![0f32; CHUNK * count];
    let mut done = 0;
    while done < frames {
        let mut n = CHUNK.min(frames - done) as u32;
        let mut buffers = AudioBufferList {
            count: 1,
            buffer: AudioBuffer {
                channels: count as u32,
                byte_size: n * frame_size,
                data: chunk.as_mut_ptr().cast(),
            },
        };
        check(unsafe { ExtAudioFileRead(file.0, &mut n, &mut buffers) })?;
        if n == 0 {
            break;
        }
        let n = n as usize;
        for (c, channel) in channels.iter_mut().enumerate() {
            channel.extend(chunk[..n * count].iter().skip(c).step_by(count));
        }
        done += n;
    }
    let is_pcm = format.format_id == LINEAR_PCM;
    Ok((
        channels,
        rate,
        if is_pcm {
            format.bits_per_channel.into()
        } else {
            0
        },
        if is_pcm { "PCM" } else { "compressed" }.into(),
    ))
}

fn measure(f: unsafe extern "C" fn(*const f32, isize, *mut f32, usize), samples: &[f32]) -> f64 {
    let mut out = 0f32;
    unsafe { f(samples.as_ptr(), 1, &mut out, samples.len()) };
    out.into()
}

pub fn levels(channels: &[Vec<f32>], sample_rate: f64) -> Levels {
    let mut out = Levels::default();
    for samples in channels {
        out.peak_db.push(db(measure(vDSP_maxmgv, samples)));
        out.rms_db.push(db(measure(vDSP_rmsqv, samples)));
        out.dc_offset.push(measure(vDSP_meanv, samples));
        // Clipping: beyond full scale (float files), or two samples in a row at full scale. A lone peak at 0 dBFS
        // (a normalised bounce) is not clipping.
        let mut run = 0;
        for x in samples {
            let a = x.abs();
            if a > 1.0 {
                out.clipped_samples += 1;
                run = 0;
            } else if a >= 0.9999 {
                run += 1;
                out.clipped_samples += match run {
                    1 => 0,
                    2 => 2,
                    _ => 1,
                };
            } else {
                run = 0;
            }
        }
    }
    // Silence at both ends: the first and the last sample above -60 dBFS on any channel.
    let loud = |x: &f32| x.abs() > 0.001;
    let count = channels.first().map_or(0, Vec::len);
    let first = channels
        .iter()
        .filter_map(|s| s.iter().position(loud))
        .min();
    let last = channels
        .iter()
        .filter_map(|s| s.iter().rposition(loud))
        .max();
    match (first, last) {
        (Some(first), Some(last)) => {
            out.silent_start_seconds = first as f64 / sample_rate;
            out.silent_end_seconds = (count as f64 - 1.0 - last as f64) / sample_rate;
        }
        _ => out.silent_start_seconds = count as f64 / sample_rate,
    }
    out.lufs = integrated_loudness(channels, sample_rate);
    out
}

/// 1 = the same signal on both sides, 0 = nothing in common, below 0 = they cancel each other in mono. `None` unless
/// there are two channels and neither is silent.
pub fn stereo_correlation(channels: &[Vec<f32>]) -> Option<f64> {
    let [left, right] = channels else {
        return None;
    };
    let (mut both, mut left_power, mut right_power) = (0.0, 0.0, 0.0);
    for (l, r) in left.iter().zip(right) {
        let (l, r) = (f64::from(*l), f64::from(*r));
        both += l * r;
        left_power += l * l;
        right_power += r * r;
    }
    let power = (left_power * right_power).sqrt();
    (power > 0.0).then(|| (both / power).clamp(-1.0, 1.0))
}

fn biquad(x: &[f32], b: [f64; 3], a: [f64; 3]) -> Vec<f32> {
    let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
    x.iter()
        .map(|x0| {
            let x0 = f64::from(*x0);
            let y0 = b[0] * x0 + b[1] * x1 + b[2] * x2 - a[1] * y1 - a[2] * y2;
            (x2, x1, y2, y1) = (x1, x0, y1, y0);
            y0 as f32
        })
        .collect()
}

/// ITU-R BS.1770: K weighting (high shelf then high pass), blocks of 400 ms overlapping by 75 %, absolute gate at -70 LUFS
/// then relative gate at -10 LU. Beyond stereo each channel is weighted by its place, unknown here: None rather than wrong.
fn integrated_loudness(channels: &[Vec<f32>], fs: f64) -> Option<f64> {
    let count = channels.first()?.len();
    let block = (0.4 * fs) as usize;
    if channels.len() > 2 || count < block {
        return None;
    }
    let (f0, gain, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (PI * f0 / fs).tan();
    let vh = 10f64.powf(gain / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf_b = [
        (vh + vb * k / q + k * k) / a0,
        2.0 * (k * k - vh) / a0,
        (vh - vb * k / q + k * k) / a0,
    ];
    let shelf_a = [1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    let (f1, q1) = (38.13547087602444, 0.5003270373238773);
    let k1 = (PI * f1 / fs).tan();
    let a1 = 1.0 + k1 / q1 + k1 * k1;
    let high_a = [
        1.0,
        2.0 * (k1 * k1 - 1.0) / a1,
        (1.0 - k1 / q1 + k1 * k1) / a1,
    ];
    let weighted: Vec<Vec<f32>> = channels
        .iter()
        .map(|c| biquad(&biquad(c, shelf_b, shelf_a), [1.0, -2.0, 1.0], high_a))
        .collect();
    let hop = ((0.1 * fs) as usize).max(1);
    let energies: Vec<f64> = (0..=count - block)
        .step_by(hop)
        .map(|start| {
            weighted
                .iter()
                .map(|s| measure(vDSP_measqv, &s[start..start + block]))
                .sum()
        })
        .collect();
    let loudness = |energy: f64| -0.691 + 10.0 * energy.max(1e-12).log10();
    let mean_above = |gate: f64, from: &[f64]| -> Option<(f64, Vec<f64>)> {
        let kept: Vec<f64> = from
            .iter()
            .copied()
            .filter(|e| loudness(*e) > gate)
            .collect();
        (!kept.is_empty()).then(|| (kept.iter().sum::<f64>() / kept.len() as f64, kept))
    };
    let (mean, above_absolute) = mean_above(-70.0, &energies)?;
    let (mean, _) = mean_above(loudness(mean) - 10.0, &above_absolute)?;
    Some(loudness(mean))
}

/// Mean spectrum of the mono sum (Welch: half-overlapping Hann windows of size points, a power of two; 8192 is the usual
/// value). Power per bin, from 0 to half the sample rate; empty when the file is shorter than one window.
pub fn average_spectrum(channels: &[Vec<f32>], size: usize) -> Vec<f64> {
    let count = channels.first().map_or(0, Vec::len);
    if count < size || !size.is_power_of_two() || size < 4 {
        return Vec::new();
    }
    let mut mono = vec![0f32; count];
    for samples in channels {
        mono.iter_mut().zip(samples).for_each(|(m, x)| *m += x);
    }
    let scale = 1.0 / channels.len() as f32;
    mono.iter_mut().for_each(|m| *m *= scale);

    let (log2n, half) = (size.trailing_zeros() as usize, size / 2);
    let setup = unsafe { vDSP_create_fftsetup(log2n, 0) };
    if setup.is_null() {
        return Vec::new();
    }
    let mut window = vec![0f32; size];
    const HANN_NORM: i32 = 2;
    unsafe { vDSP_hann_window(window.as_mut_ptr(), size, HANN_NORM) };
    let mut power = vec![0f64; half];
    let (mut real, mut imaginary, mut magnitudes) =
        (vec![0f32; half], vec![0f32; half], vec![0f32; half]);
    // 600 windows at most, spread over the whole file: a stable spectrum, fast even on a long file.
    let hop = half.max((count - size) / 600);
    let mut frames = 0;
    for start in (0..=count - size).step_by(hop) {
        let chunk: Vec<f32> = mono[start..start + size]
            .iter()
            .zip(&window)
            .map(|(x, w)| x * w)
            .collect();
        let split = SplitComplex {
            real: real.as_mut_ptr(),
            imaginary: imaginary.as_mut_ptr(),
        };
        unsafe {
            vDSP_ctoz(chunk.as_ptr(), 2, &split, 1, half);
            vDSP_fft_zrip(setup, &split, 1, log2n, 1);
            vDSP_zvmags(&split, 1, magnitudes.as_mut_ptr(), 1, half);
        }
        power
            .iter_mut()
            .zip(&magnitudes)
            .for_each(|(p, m)| *p += f64::from(*m));
        frames += 1;
    }
    unsafe { vDSP_destroy_fftsetup(setup) };
    power.iter().map(|p| p / f64::from(frames)).collect()
}

fn bin_width(spectrum: &[f64], sample_rate: f64) -> f64 {
    sample_rate / 2.0 / spectrum.len().max(1) as f64
}

/// Energy of each band, in dB relative to the whole energy between 20 Hz and 20 kHz.
pub fn bands(spectrum: &[f64], sample_rate: f64) -> Vec<Band> {
    if spectrum.is_empty() {
        return Vec::new();
    }
    let width = bin_width(spectrum, sample_rate);
    let energy = |low: f64, high: f64| -> f64 {
        let from = ((low / width) as usize).max(1);
        let to = ((high / width) as usize).min(spectrum.len() - 1);
        spectrum.get(from..=to).map_or(0.0, |s| s.iter().sum())
    };
    let total = energy(20.0, 20000.0).max(1e-20);
    BAND_EDGES
        .iter()
        .map(|(name, low, high)| Band {
            name,
            low: *low,
            high: *high,
            db: 10.0 * (energy(*low, *high).max(1e-20) / total).log10(),
        })
        .collect()
}

/// In Hz: the higher, the brighter.
pub fn centroid(spectrum: &[f64], sample_rate: f64) -> f64 {
    let width = bin_width(spectrum, sample_rate);
    let (mut weighted, mut total) = (0.0, 0.0);
    for (i, p) in spectrum.iter().enumerate() {
        let f = i as f64 * width;
        if f >= 20.0 {
            weighted += f * p;
            total += p;
        }
    }
    if total > 0.0 {
        weighted / total
    } else {
        0.0
    }
}

/// Frequencies well above their neighbourhood (a third of an octave), as (frequency, excess in dB); 9 dB is the usual threshold.
pub fn resonances(spectrum: &[f64], sample_rate: f64, threshold_db: f64) -> Vec<(f64, f64)> {
    if spectrum.len() <= 64 {
        return Vec::new();
    }
    let width = bin_width(spectrum, sample_rate);
    let mut found: Vec<(f64, f64)> = Vec::new();
    let last = (spectrum.len() - 2).min((12000.0 / width) as usize);
    for i in ((60.0 / width) as usize).max(1)..last {
        if spectrum[i] <= spectrum[i - 1] || spectrum[i] < spectrum[i + 1] {
            continue;
        }
        let f = i as f64 * width;
        let low = ((f / 1.26 / width) as usize).max(1);
        let high = ((f * 1.26 / width) as usize).min(spectrum.len() - 1);
        let guard_bins = (high.saturating_sub(low) / 10).max(2);
        let (mut sum, mut n) = (0.0, 0);
        for (j, p) in spectrum.iter().enumerate().take(high + 1).skip(low) {
            if j.abs_diff(i) > guard_bins {
                sum += p;
                n += 1;
            }
        }
        if n > 4 {
            let excess = 10.0 * (spectrum[i].max(1e-20) / (sum / f64::from(n)).max(1e-20)).log10();
            if excess >= threshold_db {
                found.push((f, excess));
            }
        }
    }
    // The strongest first, leaving out those within a semitone or so of one already kept.
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for candidate in found {
        if kept.len() < 6
            && !kept
                .iter()
                .any(|k| (k.0 / candidate.0).log2().abs() < 1.0 / 24.0)
        {
            kept.push(candidate);
        }
    }
    kept.sort_by(|a, b| a.0.total_cmp(&b.0));
    kept
}

/// Share of the file that is nearly silent: blocks of 100 ms whose mean level (all channels) is under below_db.
pub fn silence_ratio(channels: &[Vec<f32>], sample_rate: f64, below_db: f64) -> f64 {
    let count = channels.first().map_or(0, Vec::len);
    if count == 0 {
        return 1.0;
    }
    let block = ((0.1 * sample_rate) as usize).max(1);
    let threshold = 10f64.powf(below_db / 10.0);
    let (mut quiet, mut total) = (0, 0);
    for start in (0..count).step_by(block) {
        let end = count.min(start + block);
        let sum: f64 = channels
            .iter()
            .map(|s| measure(vDSP_measqv, &s[start..end]))
            .sum();
        if sum / (channels.len() as f64) < threshold {
            quiet += 1;
        }
        total += 1;
    }
    f64::from(quiet) / f64::from(total)
}

/// The count strongest local maxima, as (frequency, dB relative to the strongest), one per third of an octave.
pub fn peaks(spectrum: &[f64], sample_rate: f64, count: usize) -> Vec<(f64, f64)> {
    if spectrum.len() <= 8 {
        return Vec::new();
    }
    let width = bin_width(spectrum, sample_rate);
    let from = ((20.0 / width) as usize).max(2);
    let to = (spectrum.len() - 2).min((20000.0 / width) as usize);
    if to <= from {
        return Vec::new();
    }
    let mut maxima: Vec<(f64, f64)> = (from..=to)
        .filter(|i| spectrum[*i] > spectrum[i - 1] && spectrum[*i] >= spectrum[i + 1])
        .map(|i| (i as f64 * width, spectrum[i]))
        .collect();
    maxima.sort_by(|a, b| b.1.total_cmp(&a.1));
    let Some(top) = maxima.first().map(|m| m.1).filter(|t| *t > 0.0) else {
        return Vec::new();
    };
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for candidate in maxima {
        if kept.len() < count
            && !kept
                .iter()
                .any(|k| (k.0 / candidate.0).log2().abs() < 1.0 / 3.0)
        {
            kept.push(candidate);
        }
    }
    // More than 40 dB under the strongest it is no longer a peak of the sound but computing noise.
    kept.into_iter()
        .map(|(f, p)| (f, 10.0 * (p / top).log10()))
        .filter(|(_, db)| *db >= -40.0)
        .collect()
}

/// Width at half power (-3 dB) of the peak at frequency, in Hz.
pub fn width_hz(spectrum: &[f64], frequency: f64, sample_rate: f64) -> f64 {
    let width = bin_width(spectrum, sample_rate);
    if spectrum.len() < 3 {
        return width;
    }
    let end = spectrum.len() - 2;
    let center = ((frequency / width).round() as usize).max(1).min(end);
    let half = spectrum[center] / 2.0;
    let (mut low, mut high) = (center, center);
    while low > 1 && spectrum[low - 1] > half {
        low -= 1;
    }
    while high < end && spectrum[high + 1] > half {
        high += 1;
    }
    (high - low + 1) as f64 * width
}

/// The peaks that form a harmonic series (at least three whole multiples of one fundamental, within 1.5 %): notes being
/// played, not resonances to cut. Positions in frequencies.
pub fn harmonic_members(frequencies: &[f64]) -> HashSet<usize> {
    let mut members = HashSet::new();
    for f0 in frequencies.iter().filter(|f| **f > 30.0) {
        let hits: Vec<usize> = (0..frequencies.len())
            .filter(|i| {
                let ratio = frequencies[*i] / f0;
                let k = ratio.round();
                (1.0..=16.0).contains(&k) && (ratio - k).abs() / k < 0.015
            })
            .collect();
        if hits.len() >= 3 {
            members.extend(hits);
        }
    }
    members
}

pub fn character_guess(bands: &[Band], centroid: f64, crest_db: f64) -> String {
    let share = |prefix: &str| {
        let db = bands
            .iter()
            .find(|b| b.name.starts_with(prefix))
            .map_or(-200.0, |b| b.db);
        10f64.powf(db / 10.0)
    };
    let lows = share("sub") + share("bass");
    let mids = share("low mids") + share("mids") + share("high mids");
    let highs = share("presence") + share("air");
    let percussive = |above: f64| crest_db.is_finite() && crest_db > above;
    let guess = if lows > 0.75 {
        if percussive(12.0) {
            "low and percussive (kick, sub drop)"
        } else {
            "low and sustained (bass, sub)"
        }
    } else if highs > 0.4 || centroid > 5000.0 {
        if percussive(12.0) {
            "bright and percussive (hats, cymbals, percussion)"
        } else {
            "bright and sustained (air, noise, strings)"
        }
    } else if mids > 0.6 {
        if percussive(14.0) {
            "mid-range and percussive (snare, plucks, drums)"
        } else {
            "mid-range and sustained (vocal, keys, guitar)"
        }
    } else {
        "full range (a mix, or several sources)"
    };
    guess.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{sine, Scratch, Seeded, RATE};
    use std::fs;

    #[test]
    fn length_of_an_audio_file() {
        let dir = Scratch::new();
        let path = dir.0.join("half a second.wav");
        let data = vec![0u8; 8000]; // 4000 mono frames of 16 bits at 8 kHz
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + data.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend([16, 0, 0, 0, 1, 0, 1, 0]);
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(data);
        fs::write(&path, wav).unwrap();
        assert_eq!(audio_seconds(&path.to_string_lossy()), Some(0.5));
        assert_eq!(audio_seconds("/etc/hosts"), None);
    }

    fn near(a: f64, b: f64, accuracy: f64) {
        assert!((a - b).abs() <= accuracy, "{a} is not {b}");
    }

    #[test]
    fn levels_and_loudness_of_a_known_sine() {
        let tone = sine(1000.0, 10f64.powf(-6.0 / 20.0), 3.0);
        let l = levels(&[tone.clone(), tone], RATE);
        near(l.peak_db[0], -6.0, 0.05);
        near(l.rms_db[0], -9.01, 0.05);
        near(l.lufs.unwrap(), -6.0, 0.2);
        assert_eq!(l.clipped_samples, 0);
        near(l.silent_start_seconds, 0.0, 0.001);
    }

    #[test]
    fn silence_has_no_loudness_and_is_all_silent() {
        let quiet = [vec![0f32; RATE as usize]];
        let l = levels(&quiet, RATE);
        assert_eq!(l.lufs, None);
        assert!(l.peak_db[0].is_infinite());
        assert_eq!(silence_ratio(&quiet, RATE, -60.0), 1.0);
    }

    #[test]
    fn clipping_and_silent_edges_are_counted() {
        let mut signal = vec![0f32; RATE as usize];
        signal.extend(sine(220.0, 1.6, 1.0).iter().map(|x| x.clamp(-1.0, 1.0)));
        signal.extend(vec![0f32; RATE as usize / 2]);
        let l = levels(&[signal], RATE);
        assert!(l.clipped_samples > 1000);
        near(l.silent_start_seconds, 1.0, 0.01);
        near(l.silent_end_seconds, 0.5, 0.01);
    }

    #[test]
    fn correlation_of_two_channels() {
        let tone = sine(1000.0, 0.5, 1.0);
        let quieter: Vec<f32> = tone.iter().map(|x| x * 0.3).collect();
        let inverted: Vec<f32> = tone.iter().map(|x| -x).collect();
        near(
            stereo_correlation(&[tone.clone(), quieter]).unwrap(),
            1.0,
            1e-6,
        );
        near(
            stereo_correlation(&[tone.clone(), inverted]).unwrap(),
            -1.0,
            1e-6,
        );
        near(
            stereo_correlation(&[tone.clone(), sine(1500.0, 0.5, 1.0)]).unwrap(),
            0.0,
            0.01,
        );
        assert_eq!(
            stereo_correlation(&[tone.clone(), vec![0.0; tone.len()]]),
            None
        );
        assert_eq!(stereo_correlation(&[tone]), None);
    }

    #[test]
    fn a_resonance_is_found_in_noise() {
        let (mut random, mut previous) = (Seeded(7), 0.0);
        let signal: Vec<f32> = (0..(RATE * 4.0) as usize)
            .map(|n| {
                previous = 0.97 * previous + 0.03 * random.next();
                (2.4 * previous + 0.05 * (2.0 * PI * 3000.0 * n as f64 / RATE).sin()) as f32
            })
            .collect();
        let spectrum = average_spectrum(&[signal], 8192);
        assert_eq!(spectrum.len(), 4096);
        let found = resonances(&spectrum, RATE, 9.0);
        assert!(
            found.iter().any(|r| (r.0 - 3000.0).abs() < 20.0),
            "{found:?}"
        );
        assert_eq!(bands(&spectrum, RATE).len(), 7);
        assert!(centroid(&spectrum, RATE) < 3000.0);
    }

    #[test]
    fn a_pure_tone_has_one_peak_at_its_frequency() {
        let spectrum = average_spectrum(&[sine(1000.0, 0.5, 1.0)], 8192);
        let found = peaks(&spectrum, RATE, 5);
        near(found[0].0, 1000.0, 6.0);
        assert_eq!(found[0].1, 0.0);
        assert!(width_hz(&spectrum, 1000.0, RATE) < 30.0);
        near(centroid(&spectrum, RATE), 1000.0, 10.0);
    }

    #[test]
    fn guards_from_the_second_review() {
        let mut lone = sine(1000.0, 0.5, 0.5);
        lone[100] = 1.0;
        assert_eq!(levels(&[lone.clone()], RATE).clipped_samples, 0);
        lone[101] = 1.0;
        assert_eq!(levels(&[lone], RATE).clipped_samples, 2);
        assert_eq!(
            harmonic_members(&[220.0, 440.0, 661.0, 3000.0]),
            HashSet::from([0, 1, 2])
        );
        assert!(harmonic_members(&[300.0, 1700.0, 5100.0]).is_empty());
        let tone = sine(1000.0, 0.5, 1.0);
        assert_eq!(
            integrated_loudness(&[tone.clone(), tone.clone(), tone], RATE),
            None
        );
    }
}
