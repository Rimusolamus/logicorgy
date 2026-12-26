//! Files written by a command: nothing here can replace an existing file.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::NSString;
use std::ffi::{c_char, c_void, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::SystemTime;
use std::{fs, io};

/// Also true for a broken link: nothing is ever written over it.
pub fn is_taken(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// NSFileManager refuses an existing destination and copies packages whole, also across volumes. rename(2) would replace.
fn file_manager(copy: bool, from: &Path, to: &Path) -> Result<(), String> {
    let text = |p: &Path| NSString::from_str(&p.to_string_lossy());
    let (from, to) = (text(from), text(to));
    let mut error: *mut AnyObject = std::ptr::null_mut();
    unsafe {
        let manager: Retained<AnyObject> = msg_send![class!(NSFileManager), defaultManager];
        let done: bool = if copy {
            msg_send![&*manager, copyItemAtPath: &*from, toPath: &*to, error: &mut error]
        } else {
            msg_send![&*manager, moveItemAtPath: &*from, toPath: &*to, error: &mut error]
        };
        if done {
            return Ok(());
        }
        if error.is_null() {
            return Err("unknown error".into());
        }
        let text: Retained<NSString> = msg_send![error, localizedDescription];
        Err(text.to_string())
    }
}

pub fn copy_item(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<(), String> {
    file_manager(true, from.as_ref(), to.as_ref())
}

pub fn move_item(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<(), String> {
    file_manager(false, from.as_ref(), to.as_ref())
}

pub fn last_write(path: &Path) -> Option<SystemTime> {
    fn walk(dir: &Path, seen: &mut usize, newest: &mut Option<SystemTime>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            *seen += 1;
            if *seen > 4000 {
                return;
            }
            let Ok(meta) = entry.metadata() else { continue };
            *newest = (*newest).max(meta.modified().ok());
            if meta.is_dir() {
                walk(&entry.path(), seen, newest);
            }
        }
    }
    let mut newest = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    walk(path, &mut 0, &mut newest);
    newest
}

pub fn random_hex(digits: usize) -> String {
    extern "C" {
        fn arc4random_buf(buffer: *mut c_void, count: usize);
    }
    let mut bytes = vec![0u8; digits];
    unsafe { arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    bytes.iter().map(|b| format!("{:x}", b & 0x0F)).collect()
}

/// Bytes free for something the user asked for (macOS counts what it can purge); "None" when unknown.
pub fn free_space(folder: &str) -> Option<u64> {
    #[link(name = "Foundation", kind = "framework")]
    extern "C" {
        static NSURLVolumeAvailableCapacityForImportantUsageKey: &'static NSString;
    }
    let url = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(folder));
    let mut value: *mut AnyObject = std::ptr::null_mut();
    let none: *mut *mut AnyObject = std::ptr::null_mut();
    let bytes: i64 = unsafe {
        let key = NSURLVolumeAvailableCapacityForImportantUsageKey;
        let found: bool = msg_send![&*url, getResourceValue: &mut value, forKey: key, error: none];
        if !found || value.is_null() {
            return None;
        }
        msg_send![&*value, longLongValue]
    };
    u64::try_from(bytes).ok().filter(|b| *b > 0)
}

const W_OK: i32 = 2;
const RENAME_EXCL: u32 = 4;
const CROSS_DEVICE: i32 = 18;
const INVALID: i32 = 22;
const NOT_SUPPORTED: i32 = 45;

extern "C" {
    fn access(path: *const c_char, mode: i32) -> i32;
    fn renamex_np(from: *const c_char, to: *const c_char, flags: u32) -> i32;
}

fn c_path(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

pub fn is_writable_folder(path: &Path) -> bool {
    path.is_dir() && c_path(path).is_ok_and(|p| unsafe { access(p.as_ptr(), W_OK) } == 0)
}

pub fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// -1 when the file is not there.
pub fn size_of(path: &Path) -> i64 {
    fs::metadata(path).map_or(-1, |m| m.len() as i64)
}

/// Moves a file and fails if anything already has the new name (`fs::rename` would replace it).
pub fn move_without_replacing(from: &Path, to: &Path) -> io::Result<()> {
    let (c_from, c_to) = (c_path(from)?, c_path(to)?);
    if unsafe { renamex_np(c_from.as_ptr(), c_to.as_ptr(), RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if !matches!(
        error.raw_os_error(),
        Some(CROSS_DEVICE | INVALID | NOT_SUPPORTED)
    ) {
        return Err(error);
    }
    // Another disk, or one that cannot rename exclusively.
    let mut source = fs::File::open(from)?;
    let mut copy = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    if let Err(e) = io::copy(&mut source, &mut copy).and_then(|_| copy.sync_all()) {
        let _ = fs::remove_file(to); // our own unfinished copy
        return Err(e);
    }
    fs::remove_file(from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn a_move_never_overwrites() {
        let dir = Scratch::new();
        let path = |n: &str| dir.0.join(n).to_string_lossy().into_owned();
        fs::create_dir_all(path("a.logicx")).unwrap();
        fs::create_dir_all(path("b.logicx")).unwrap();
        assert!(move_item(path("a.logicx"), path("b.logicx")).is_err());
        assert!(move_item(path("a.logicx"), path("c.logicx")).is_ok());
        assert!(is_taken(&path("c.logicx")) && !is_taken(&path("a.logicx")));
    }

    #[test]
    fn a_move_never_replaces_a_file_nor_a_link() {
        let dir = Scratch::new();
        let (from, to, link) = (dir.0.join("a"), dir.0.join("b"), dir.0.join("c"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        std::os::unix::fs::symlink(dir.0.join("nowhere"), &link).unwrap();
        assert!(move_without_replacing(&from, &to).is_err());
        assert!(move_without_replacing(&from, &link).is_err());
        assert_eq!(fs::read(&to).unwrap(), b"old");
        move_without_replacing(&from, &dir.0.join("d")).unwrap();
        assert!(!from.exists());
        assert!(free_space(&dir.0.to_string_lossy()).is_some());
    }

    #[test]
    fn a_move_never_replaces() {
        let scratch = Scratch::new();
        let dir = &scratch.0;
        let (a, b) = (dir.join("a.wav"), dir.join("b.wav"));
        fs::write(&a, "new").unwrap();
        fs::write(&b, "old").unwrap();
        assert!(move_without_replacing(&a, &b).is_err());
        assert_eq!(fs::read_to_string(&b).unwrap(), "old");
        assert_eq!(fs::read_to_string(&a).unwrap(), "new");
        fs::remove_file(&b).unwrap();
        move_without_replacing(&a, &b).unwrap();
        assert_eq!(names_in(dir), ["b.wav"]);
        assert_eq!(size_of(&b), 3);
    }
}
