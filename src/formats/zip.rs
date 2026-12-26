use crate::macos::files::{move_without_replacing, random_hex};
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::{fs, io};

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub flags: u16,
    pub crc: u32,
    pub compressed: u64,
    pub size: u64,
    pub header_offset: u64,
}

impl Entry {
    pub fn is_directory(&self) -> bool {
        self.name.ends_with('/')
    }

    pub fn is_encrypted(&self) -> bool {
        self.flags & 1 == 1
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: String,
    pub hint: String,
}

fn failure(code: &str, hint: impl Into<String>) -> Failure {
    Failure {
        code: code.into(),
        hint: hint.into(),
    }
}

const MAX_ENTRY_SIZE: u64 = 4 << 30;

pub fn u16(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([d[at], d[at + 1]])
}

pub fn u32(d: &[u8], at: usize) -> u32 {
    u16(d, at) as u32 | (u16(d, at + 2) as u32) << 16
}

pub fn u64(d: &[u8], at: usize) -> u64 {
    u32(d, at) as u64 | (u32(d, at + 4) as u64) << 32
}

/// Up to "count" bytes from this place; fewer at the end of the file or when reading fails.
fn read_at(file: &mut File, offset: u64, count: u64) -> Vec<u8> {
    let mut out = Vec::new();
    if file.seek(SeekFrom::Start(offset)).is_ok() {
        let _ = file.take(count).read_to_end(&mut out);
    }
    out
}

pub fn entries(archive: &Path) -> Result<Vec<Entry>, Failure> {
    let damaged = |hint: &str| failure("zip_damaged", hint);
    let mut file = File::open(archive)
        .map_err(|_| failure("file_not_found", "the archive could not be opened"))?;
    let total = file.seek(SeekFrom::End(0)).unwrap_or(0);
    if total < 22 {
        return Err(failure(
            "not_a_zip",
            "the file is too short to be a zip archive",
        ));
    }
    let tail_length = total.min(65_557);
    let tail = read_at(&mut file, total - tail_length, tail_length);
    let end = (0..(tail.len() + 1).saturating_sub(22))
        .rev()
        .find(|i| u32(&tail, *i) == 0x0605_4b50)
        .ok_or_else(|| failure("not_a_zip", "no zip directory was found in the file"))?;
    let mut count = u16(&tail, end + 10) as u64;
    let mut directory_size = u32(&tail, end + 12) as u64;
    let mut directory_offset = u32(&tail, end + 16) as u64;
    // zip64: the real values are in a second record, named by a locator just before the end. Some services always write
    // it, even for 200 MB.
    if count == 0xFFFF || directory_size == 0xFFFF_FFFF || directory_offset == 0xFFFF_FFFF {
        if end < 20 || u32(&tail, end - 20) != 0x0706_4b50 {
            return Err(damaged("the zip64 locator of the archive is missing"));
        }
        let record_offset = u64(&tail, end - 20 + 8);
        if total < 56 || record_offset > total - 56 {
            return Err(damaged("the zip64 record points outside the file"));
        }
        let record = read_at(&mut file, record_offset, 56);
        if record.len() != 56 || u32(&record, 0) != 0x0606_4b50 {
            return Err(damaged("the zip64 record of the archive is damaged"));
        }
        count = u64(&record, 32);
        directory_size = u64(&record, 40);
        directory_offset = u64(&record, 48);
    }
    if count > 100_000
        || directory_size > 64_000_000
        || directory_offset > total
        || directory_size > total - directory_offset
    {
        return Err(damaged("the zip directory points outside the file"));
    }
    let directory = read_at(&mut file, directory_offset, directory_size);
    let mut out = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        if at + 46 > directory.len() || u32(&directory, at) != 0x0201_4b50 {
            return Err(damaged("the zip directory is damaged"));
        }
        let length = |field: usize| u16(&directory, at + field) as usize;
        let (name_length, extra_length, comment_length) = (length(28), length(30), length(32));
        let mut extra = at + 46 + name_length;
        let extra_end = extra + extra_length;
        if extra_end > directory.len() {
            return Err(damaged("the zip directory is damaged"));
        }
        let raw_name = &directory[at + 46..extra];
        let name = std::str::from_utf8(raw_name).map_or_else(
            |_| raw_name.iter().map(|b| *b as char).collect(), // Latin-1
            String::from,
        );
        // Zip64 extra field (id 1): size, compressed size, header place, in this order, and only for the values noted
        // 0xFFFFFFFF above.
        let mut values = [24, 20, 42].map(|field| u32(&directory, at + field) as u64);
        while extra + 4 <= extra_end {
            let (id, length) = (u16(&directory, extra), u16(&directory, extra + 2) as usize);
            let mut field = extra + 4;
            let field_end = field + length;
            if field_end > extra_end {
                break;
            }
            if id == 1 {
                for value in values.iter_mut().filter(|v| **v == 0xFFFF_FFFF) {
                    if field + 8 <= field_end {
                        *value = u64(&directory, field);
                        field += 8;
                    }
                }
            }
            extra = field_end;
        }
        let [size, compressed, header_offset] = values;
        if values.contains(&0xFFFF_FFFF) || header_offset >= total || compressed > total {
            return Err(damaged(&format!(
                "'{name}' has no readable size or place in the archive"
            )));
        }
        // Sizes come from the archive, so from anyone: bounded here, so that no later sum can overflow.
        if size > MAX_ENTRY_SIZE {
            return Err(failure("zip_entry_too_large", format!("'{name}' is announced as larger than 4 GB: unzip the archive yourself and give the folder")));
        }
        out.push(Entry {
            name,
            method: u16(&directory, at + 10),
            flags: u16(&directory, at + 8),
            crc: u32(&directory, at + 16),
            compressed,
            size,
            header_offset,
        });
        at = extra_end + comment_length;
    }
    Ok(out)
}

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *const c_void,
    zfree: *const c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

#[link(name = "z")]
extern "C" {
    fn zlibVersion() -> *const c_char;
    fn inflateInit2_(
        stream: *mut ZStream,
        window_bits: c_int,
        version: *const c_char,
        size: c_int,
    ) -> c_int;
    fn inflate(stream: *mut ZStream, flush: c_int) -> c_int;
    fn inflateEnd(stream: *mut ZStream) -> c_int;
    fn crc32(crc: c_ulong, bytes: *const u8, count: c_uint) -> c_ulong;
}

const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_BUF_ERROR: c_int = -5;
const CHUNK: usize = 1 << 18;

/// Raw deflate. zlib keeps a pointer to the stream, so it never moves.
struct Inflater(Box<ZStream>);

impl Inflater {
    fn new() -> Option<Inflater> {
        let mut stream: Box<ZStream> = Box::new(unsafe { std::mem::zeroed() });
        let size = std::mem::size_of::<ZStream>() as c_int;
        let status = unsafe { inflateInit2_(&mut *stream, -15, zlibVersion(), size) };
        (status == Z_OK).then_some(Inflater(stream))
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.0.next_in = bytes.as_ptr();
        self.0.avail_in = bytes.len() as c_uint;
    }

    /// Status and number of bytes written. The bytes given to "feed" must still be there.
    unsafe fn step(&mut self, out: &mut [u8]) -> (c_int, usize) {
        self.0.next_out = out.as_mut_ptr();
        self.0.avail_out = out.len() as c_uint;
        let status = inflate(&mut *self.0, 0);
        (status, out.len() - self.0.avail_out as usize)
    }
}

impl Drop for Inflater {
    fn drop(&mut self) {
        unsafe { inflateEnd(&mut *self.0) };
    }
}

/// The temporary file of an extraction: removed unless it was put in place.
struct Partial<'a> {
    file: File,
    path: PathBuf,
    entry: &'a Entry,
    shown: String,
    checksum: c_ulong,
    written: u64,
}

impl Partial<'_> {
    fn emit(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.checksum = unsafe { crc32(self.checksum, bytes.as_ptr(), bytes.len() as c_uint) };
        self.written += bytes.len() as u64;
        if self.written > self.entry.size {
            return Err(failure(
                "zip_damaged",
                format!("'{}' is larger than the archive says", self.entry.name),
            ));
        }
        self.file.write_all(bytes).map_err(|e| {
            failure(
                "write_failed",
                format!("writing {} failed (disk full?): {e}", self.shown),
            )
        })
    }
}

impl Drop for Partial<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Writes one file of the archive at "destination", which must not exist. The content goes through a temporary file: nothing
/// appears under the final name until the size and the CRC are right.
pub fn extract(entry: &Entry, archive: &Path, destination: &Path) -> Result<(), Failure> {
    let name = &entry.name;
    if entry.is_encrypted() {
        return Err(failure(
            "zip_encrypted",
            format!(
                "'{name}' is password-protected: unzip the archive yourself and give the folder"
            ),
        ));
    }
    if entry.method != 0 && entry.method != 8 {
        return Err(failure("zip_method_not_supported", format!("'{name}' uses a compression this command does not read: unzip the archive in the Finder and give the folder")));
    }
    let exists = || {
        failure(
            "file_exists",
            format!(
                "{} already exists: nothing is overwritten",
                destination.display()
            ),
        )
    };
    if fs::symlink_metadata(destination).is_ok() {
        return Err(exists());
    }
    let mut input = File::open(archive)
        .map_err(|_| failure("file_not_found", "the archive could not be opened"))?;
    let header = read_at(&mut input, entry.header_offset, 30);
    if header.len() != 30 || u32(&header, 0) != 0x0403_4b50 {
        return Err(failure(
            "zip_damaged",
            format!("'{name}' has no valid header in the archive"),
        ));
    }
    let content = entry.header_offset + 30 + u16(&header, 26) as u64 + u16(&header, 28) as u64;
    let _ = input.seek(SeekFrom::Start(content));

    let folder = destination.parent().unwrap_or(Path::new("/"));
    let path = folder.join(format!(".logicorgy-{}.part", random_hex(32)));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| {
            failure(
                "write_failed",
                format!("nothing can be written in {}", folder.display()),
            )
        })?;
    let shown = destination
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut output = Partial {
        file,
        path,
        entry,
        shown,
        checksum: 0,
        written: 0,
    };

    let mut data = Vec::with_capacity(CHUNK);
    let mut remaining = entry.compressed;
    let mut next = |data: &mut Vec<u8>| {
        data.clear();
        let read = (&mut input)
            .take(remaining.min(CHUNK as u64))
            .read_to_end(data);
        remaining -= data.len() as u64;
        read.is_ok() && !data.is_empty()
    };
    if entry.method == 0 {
        while next(&mut data) {
            output.emit(&data)?;
        }
    } else {
        let mut inflater = Inflater::new()
            .ok_or_else(|| failure("zip_damaged", "the decompressor could not start"))?;
        let mut buffer = vec![0u8; CHUNK];
        let mut status = Z_OK;
        while status != Z_STREAM_END && next(&mut data) {
            inflater.feed(&data);
            loop {
                let produced;
                (status, produced) = unsafe { inflater.step(&mut buffer) };
                if ![Z_OK, Z_STREAM_END, Z_BUF_ERROR].contains(&status) {
                    return Err(failure(
                        "zip_damaged",
                        format!("'{name}' could not be decompressed (the archive is damaged)"),
                    ));
                }
                output.emit(&buffer[..produced])?;
                let more = inflater.0.avail_in > 0 || inflater.0.avail_out == 0;
                if status == Z_STREAM_END || !more || status == Z_BUF_ERROR && produced == 0 {
                    break;
                }
            }
        }
    }
    if output.written != entry.size || output.checksum as u32 != entry.crc {
        return Err(failure(
            "zip_damaged",
            format!("'{name}' did not come out whole (size or checksum differs): nothing was kept"),
        ));
    }
    match move_without_replacing(&output.path, destination) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(exists()),
        Err(e) => Err(failure(
            "write_failed",
            format!("{} could not be put in place: {e}", output.shown),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{zip64, Scratch};

    fn code<T>(result: Result<T, Failure>) -> String {
        result.err().map(|f| f.code).unwrap_or_default()
    }

    #[test]
    fn zip64_archive_is_listed_and_extracted() {
        let dir = Scratch::new();
        let archive = dir.0.join("made.zip");
        let drums: Vec<u8> = (0..5000).map(|i| (i % 251) as u8).collect();
        let files: [(&str, &[u8]); 2] = [("0 Drums.wav", &drums), ("1 Bass.wav", &[9, 8, 7])];
        fs::write(&archive, zip64(&files, None, None)).unwrap();
        let found = entries(&archive).unwrap();
        assert_eq!(found[0].name, "0 Drums.wav");
        assert_eq!(found[1].name, "1 Bass.wav");
        assert_eq!((found[0].size, found[1].size), (5000, 3));
        let out = dir.0.join("drums.wav");
        extract(&found[0], &archive, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), drums);
        assert_eq!(code(extract(&found[1], &archive, &out)), "file_exists");
        assert_eq!(fs::read(&out).unwrap(), drums);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn deflated_archive_made_by_the_system_is_extracted() {
        let dir = Scratch::new();
        let text = "kick snare hat ".repeat(40_000).into_bytes();
        let source = dir.0.join("loop.wav");
        fs::write(&source, &text).unwrap();
        let archive = dir.0.join("made.zip");
        let status = std::process::Command::new("/usr/bin/zip")
            .args(["-j", "-q"])
            .args([&archive, &source])
            .status();
        if !status.is_ok_and(|s| s.success()) {
            return; // /usr/bin/zip is not available here
        }
        let found = entries(&archive).unwrap();
        assert_eq!(found[0].method, 8);
        let out = dir.0.join("out.wav");
        extract(&found[0], &archive, &out).unwrap();
        assert!(fs::read(&out).unwrap() == text);
    }

    #[test]
    fn damaged_or_hostile_archives_are_refused() {
        let dir = Scratch::new();
        let archive = dir.0.join("bad.zip");
        let listed = |data: &[u8]| {
            fs::write(&archive, data).unwrap();
            code(entries(&archive))
        };
        assert_eq!(listed(&[1, 2, 3]), "not_a_zip");
        assert_eq!(listed(&[0; 4000]), "not_a_zip");
        let small: [(&str, &[u8]); 1] = [("a.wav", &[1, 2, 3])];
        assert_eq!(
            listed(&zip64(&small, Some(u64::MAX - 5), None)),
            "zip_entry_too_large"
        );
        assert_eq!(
            listed(&zip64(&small, None, Some(u64::MAX - 10))),
            "zip_damaged"
        );
        let content: Vec<u8> = (0..200).collect();
        let whole = zip64(&[("a.wav", &content)], None, None);
        assert_ne!(listed(&whole[..whole.len() - 30]), "");
        let mut broken = whole;
        broken[40] ^= 0xFF;
        assert_eq!(listed(&broken), "");
        let entry = entries(&archive).unwrap().remove(0);
        let out = dir.0.join("broken.wav");
        assert_eq!(code(extract(&entry, &archive, &out)), "zip_damaged");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}
