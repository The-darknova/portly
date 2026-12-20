use crate::error::CoreError;
use std::path::Path;
use std::process::Command;

pub fn build_browser_url(port: u16, use_https: bool) -> String {
    let scheme = if use_https { "https" } else { "http" };
    format!("{scheme}://localhost:{port}")
}

/// Resolves whether to open a URL over HTTPS by honoring an explicit protocol
/// override (`"https"` or `"http"`) and falling back to the saved `use_https` preference.
pub fn resolve_use_https(protocol_override: Option<&str>, config_use_https: bool) -> bool {
    match protocol_override.map(str::trim) {
        Some(proto) if proto.eq_ignore_ascii_case("https") => true,
        Some(proto) if proto.eq_ignore_ascii_case("http") => false,
        _ => config_use_https,
    }
}

pub fn open_in_browser(port: u16, use_https: bool) -> Result<(), CoreError> {
    let url = build_browser_url(port, use_https);

    // On Linux, prefer desktop browser handoff (omarchy-launch-browser or xdg-open)
    #[cfg(target_os = "linux")]
    {
        if which::which("omarchy-launch-browser").is_ok()
            && Command::new("omarchy-launch-browser")
                .arg(&url)
                .spawn()
                .is_ok()
        {
            return Ok(());
        }

        if which::which("xdg-open").is_ok() && Command::new("xdg-open").arg(&url).spawn().is_ok() {
            return Ok(());
        }

        if which::which("gio").is_ok() && Command::new("gio").args(["open", &url]).spawn().is_ok() {
            return Ok(());
        }

        for browser in [
            "google-chrome-stable",
            "google-chrome",
            "zen-browser",
            "firefox",
            "chromium",
            "brave",
        ] {
            if which::which(browser).is_ok() && Command::new(browser).arg(&url).spawn().is_ok() {
                return Ok(());
            }
        }
    }

    // Detached open fallback for all platforms
    if open::that_detached(&url).is_ok() {
        return Ok(());
    }

    open::that(&url)
        .map_err(|e| CoreError::ActionFailed(format!("Failed to open browser URL: {e}")))
}

pub fn open_directory_in_file_manager<P: AsRef<Path>>(path: P) -> Result<(), CoreError> {
    let p = path.as_ref();
    if !p.exists() {
        return Err(CoreError::ActionFailed(format!(
            "Path does not exist: {}",
            p.display()
        )));
    }
    open::that(p).map_err(|e| CoreError::ActionFailed(format!("Failed to reveal directory: {e}")))
}

pub fn open_directory_in_terminal<P: AsRef<Path>>(
    path: P,
    preferred_terminal: Option<&str>,
) -> Result<(), CoreError> {
    let p = path.as_ref();
    if !p.exists() {
        return Err(CoreError::ActionFailed(format!(
            "Path does not exist: {}",
            p.display()
        )));
    }
    crate::os::open_terminal_in_path_impl(p, preferred_terminal)
}

pub fn open_directory_in_editor<P: AsRef<Path>>(
    path: P,
    preferred_editor: Option<&str>,
) -> Result<(), CoreError> {
    let p = path.as_ref();
    if !p.exists() {
        return Err(CoreError::ActionFailed(format!(
            "Path does not exist: {}",
            p.display()
        )));
    }

    if let Some(ed) = preferred_editor
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
    {
        if which::which(ed).is_ok() && Command::new(ed).arg(p).spawn().is_ok() {
            return Ok(());
        }
    }

    // Default editor hierarchy: cursor -> code -> zed -> subl
    let editors = ["cursor", "code", "zed", "subl"];
    for ed in editors {
        if which::which(ed).is_ok() && Command::new(ed).arg(p).spawn().is_ok() {
            return Ok(());
        }
    }

    Err(CoreError::ActionFailed(
        "No supported code editor found in PATH".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_browser_url() {
        assert_eq!(build_browser_url(3000, false), "http://localhost:3000");
        assert_eq!(build_browser_url(18080, true), "https://localhost:18080");
    }

    #[test]
    fn test_resolve_use_https_respects_overrides_and_config_default() {
        assert!(resolve_use_https(None, true));
        assert!(!resolve_use_https(None, false));
        assert!(resolve_use_https(Some("https"), false));
        assert!(resolve_use_https(Some("HTTPS"), false));
        assert!(!resolve_use_https(Some("http"), true));
        assert!(!resolve_use_https(Some("HTTP"), true));
        assert!(resolve_use_https(Some(""), true));
    }
}
