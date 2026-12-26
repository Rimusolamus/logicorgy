//! Places on disk and environment settings, so that no path of one Mac hides in a command.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn setting(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn user_home() -> PathBuf {
    setting("HOME").unwrap_or_else(|| "/".into())
}

/// Data folder: templates, menu inventory, journal, checks of each Logic version.
pub fn home() -> PathBuf {
    setting("LOGICORGY_HOME")
        .unwrap_or_else(|| user_home().join("Library/Application Support/logicorgy"))
}

pub fn desktop() -> PathBuf {
    user_home().join("Desktop")
}

/// Where `sequence` lays its MIDI file while Logic imports it: Logic's file panel shows neither ~/Library nor a new
/// folder in Music.
pub fn midi_import() -> PathBuf {
    setting("LOGICORGY_TRANSIT").unwrap_or_else(|| desktop().join("logicorgy (import)"))
}

pub fn menus_index() -> PathBuf {
    setting("LOGICORGY_MENUS_INDEX").unwrap_or_else(|| home().join("menus-index.json"))
}

pub fn templates() -> PathBuf {
    setting("LOGICORGY_TEMPLATES").unwrap_or_else(|| home().join("Templates"))
}

pub fn staging_name(kind: &str) -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("logicorgy-{kind}-{seconds}")
}

pub fn debug_log() -> Option<PathBuf> {
    setting("LOGICORGY_DEBUG")
}

/// One mouse gesture at a time, between calls and between the servers of several clients.
pub fn gesture_lock() -> PathBuf {
    std::env::temp_dir().join("logicorgy-gesture.lock")
}
