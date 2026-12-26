use crate::logic::app;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSString;

/// As a double click in the Finder would do it, but Logic stays behind.
pub fn hand_to_logic(app_path: &str, file: Option<&str>) -> Result<(), String> {
    let run = std::process::Command::new("/usr/bin/open")
        .args(["-g", "-a", app_path])
        .args(file)
        .output()
        .map_err(|e| e.to_string())?;
    if run.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&run.stderr).trim().to_string())
    }
}

pub fn bundle_identifiers() -> Vec<String> {
    let forced = std::env::var("LOGIC_PRO_BUNDLE_ID")
        .ok()
        .filter(|s| !s.is_empty());
    let mut ids: Vec<String> = forced.into_iter().collect();
    for id in ["com.apple.mobilelogic", "com.apple.logic10"] {
        if !ids.iter().any(|i| i == id) {
            ids.push(id.into());
        }
    }
    ids
}

/// Where Logic is installed, running or not.
pub fn installed_app() -> Option<String> {
    running_app_path().or_else(|| {
        let workspace = NSWorkspace::sharedWorkspace();
        bundle_identifiers().iter().find_map(|id| {
            workspace
                .URLForApplicationWithBundleIdentifier(&NSString::from_str(id))?
                .path()
                .map(|p| p.to_string())
        })
    })
}

pub fn running_app_path() -> Option<String> {
    app::process()?.bundleURL()?.path().map(|p| p.to_string())
}
