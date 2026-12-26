use crate::macos::files::random_hex;
use std::f64::consts::PI;
use std::fs;
use std::path::PathBuf;

pub const RATE: f64 = 48000.0;

pub fn sine(hz: f64, peak: f64, seconds: f64) -> Vec<f32> {
    (0..(seconds * RATE) as usize)
        .map(|n| (peak * (2.0 * PI * hz * n as f64 / RATE).sin()) as f32)
        .collect()
}

/// The same noise at every run.
pub struct Seeded(pub u64);

impl Seeded {
    pub fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Scratch {
        let dir = std::env::temp_dir().join(format!("logicorgy-stems-{}", random_hex(24)));
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |c, b| {
        (0..8).fold(c ^ *b as u32, |c, _| {
            if c & 1 == 1 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            }
        })
    })
}

/// As some services stream their archives: 0xFFFFFFFF in the table, the real sizes in the zip64 field, files stored
/// uncompressed.
pub fn zip64(
    files: &[(&str, &[u8])],
    announced_size: Option<u64>,
    record_offset: Option<u64>,
) -> Vec<u8> {
    const UNKNOWN: u32 = u32::MAX;
    fn le16(out: &mut Vec<u8>, values: &[u16]) {
        values.iter().for_each(|v| out.extend(v.to_le_bytes()));
    }
    fn le32(out: &mut Vec<u8>, values: &[u32]) {
        values.iter().for_each(|v| out.extend(v.to_le_bytes()));
    }
    fn le64(out: &mut Vec<u8>, values: &[u64]) {
        values.iter().for_each(|v| out.extend(v.to_le_bytes()));
    }
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, bytes) in files {
        let (offset, size) = (out.len() as u64, bytes.len() as u64);
        out.extend(b"PK\x03\x04");
        le16(&mut out, &[45, 0x0808, 0, 0, 0]);
        le32(&mut out, &[0, UNKNOWN, UNKNOWN]);
        le16(&mut out, &[name.len() as u16, 0]);
        out.extend(name.as_bytes());
        out.extend(*bytes);
        central.extend(b"PK\x01\x02");
        le16(&mut central, &[45, 45, 0x0808, 0, 0, 0]);
        le32(&mut central, &[crc(bytes), UNKNOWN, UNKNOWN]);
        le16(&mut central, &[name.len() as u16, 28, 0, 0, 0]);
        le32(&mut central, &[0, UNKNOWN]);
        central.extend(name.as_bytes());
        le16(&mut central, &[1, 24]);
        le64(
            &mut central,
            &[announced_size.unwrap_or(size), size, offset],
        );
    }
    let directory_offset = out.len() as u64;
    out.extend(&central);
    let record = out.len() as u64;
    let count = files.len() as u64;
    out.extend(b"PK\x06\x06");
    le64(&mut out, &[44]);
    le16(&mut out, &[45, 45]);
    le32(&mut out, &[0, 0]);
    le64(
        &mut out,
        &[count, count, central.len() as u64, directory_offset],
    );
    out.extend(b"PK\x06\x07");
    le32(&mut out, &[0]);
    le64(&mut out, &[record_offset.unwrap_or(record)]);
    le32(&mut out, &[1]);
    out.extend(b"PK\x05\x06");
    le16(&mut out, &[0xFFFF; 4]);
    le32(&mut out, &[UNKNOWN; 2]);
    le16(&mut out, &[0]);
    out
}
