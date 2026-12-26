use objc2::msg_send;
use objc2::rc::Retained;
use objc2_foundation::{NSString, NSURL};
use std::path::{Component, PathBuf};

/// Symbolic links resolved ("/tmp" and "/private/tmp" are the same place).
pub fn real_path(path: &str) -> String {
    std::fs::canonicalize(path)
        .map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned())
}

/// The path simply normalised when nothing is there.
pub fn canonical_path(path: &str) -> String {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real.to_string_lossy().into_owned();
    }
    let whole = std::env::current_dir().unwrap_or_default().join(path);
    let mut out = PathBuf::new();
    for part in whole.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()),
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}

pub fn lexically_clean(path: &str) -> String {
    let mut out = PathBuf::from("/");
    let full = std::env::current_dir().unwrap_or_default().join(path);
    for part in full.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(p) => out.push(p),
            _ => {}
        }
    }
    out.to_string_lossy().into_owned()
}

macro_rules! path_part {
    ($(#[$doc:meta])* $name:ident, $selector:ident) => {
        $(#[$doc])*
        pub fn $name(path: &str) -> String {
            let path = NSString::from_str(path);
            let out: Retained<NSString> = unsafe { msg_send![&*path, $selector] };
            out.to_string()
        }
    };
}

path_part!(last_component, lastPathComponent);

path_part!(extension, pathExtension);

path_part!(without_extension, stringByDeletingPathExtension);

path_part!(parent_folder, stringByDeletingLastPathComponent);

path_part!(expand_tilde, stringByExpandingTildeInPath);

path_part!(
    /// Accents in one piece: file names arrive in either form, and Rust compares bytes.
    composed,
    precomposedStringWithCanonicalMapping
);

/// False when "part" is empty, as in Foundation.
pub fn contains_ignoring_case(text: &str, part: &str) -> bool {
    let (text, part) = (NSString::from_str(text), NSString::from_str(part));
    unsafe { msg_send![&*text, localizedCaseInsensitiveContainsString: &*part] }
}

pub fn compare_like_finder(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (NSString::from_str(a), NSString::from_str(b));
    let order: isize = unsafe { msg_send![&*a, localizedStandardCompare: &*b] };
    order.cmp(&0)
}

pub fn equal_ignoring_case(a: &str, b: &str) -> bool {
    let (a, b) = (NSString::from_str(a), NSString::from_str(b));
    let order: isize = unsafe { msg_send![&*a, caseInsensitiveCompare: &*b] };
    order == 0
}

pub fn base_name(file: &str) -> String {
    without_extension(&last_component(file))
}

/// ".." and "." removed, "/private/tmp" written "/tmp", as macOS writes paths.
pub fn standardized(path: &str) -> PathBuf {
    NSURL::fileURLWithPath(&NSString::from_str(path))
        .URLByStandardizingPath()
        .and_then(|u| u.path())
        .map_or_else(|| path.into(), |s| s.to_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::places;
    use std::path::Path;

    #[test]
    fn paths_are_expanded_and_standardized() {
        let home = places::user_home();
        assert_eq!(Path::new(&expand_tilde("~/Desktop/")), home.join("Desktop"));
        assert_eq!(expand_tilde("/a/~b"), "/a/~b");
        assert_eq!(lexically_clean("/a/./b/../c/"), "/a/c");
    }

    #[test]
    fn accents_compare_in_either_form() {
        assert_eq!(composed("e\u{301}te\u{301}"), "\u{e9}t\u{e9}");
    }

    #[test]
    fn paths_are_standardized() {
        assert_eq!(standardized("/a/b/../c/./d.wav"), Path::new("/a/c/d.wav"));
        assert!(expand_tilde("~/x.wav").ends_with("/x.wav"));
        assert!(!expand_tilde("~/x.wav").starts_with('~'));
        assert_eq!(expand_tilde("x~/y"), "x~/y");
    }
}
