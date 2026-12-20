use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static CONFIG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortlyConfig {
    #[serde(default)]
    pub preferred_editor: Option<String>,
    #[serde(default)]
    pub preferred_terminal: Option<String>,
    #[serde(default = "default_auto_refresh")]
    pub auto_refresh_secs: u64,
    #[serde(default)]
    pub use_https: bool,
    #[serde(default)]
    pub pinned_ports: Vec<u16>,
    #[serde(default)]
    pub theme: Theme,
}

fn default_auto_refresh() -> u64 {
    2
}

impl Default for PortlyConfig {
    fn default() -> Self {
        Self {
            preferred_editor: None,
            preferred_terminal: None,
            auto_refresh_secs: 2,
            use_https: false,
            pinned_ports: Vec::new(),
            theme: Theme::Dark,
        }
    }
}

pub fn get_config_path() -> PathBuf {
    if let Some(mut dir) = dirs::config_dir() {
        dir.push("portly");
        dir.push("config.toml");
        dir
    } else {
        PathBuf::from(".portly.toml")
    }
}

fn try_load_config_from_path(path: &Path) -> Result<PortlyConfig, CoreError> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PortlyConfig::default());
        }
        Err(e) => {
            return Err(CoreError::ConfigRead {
                path: path.display().to_string(),
                reason: e.to_string(),
            });
        }
    };

    toml::from_str(&content).map_err(|e| CoreError::ConfigParse {
        path: path.display().to_string(),
        reason: e.to_string(),
    })
}

fn save_config_to_path(path: &Path, config: &PortlyConfig) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| CoreError::ActionFailed(format!("Failed to create config dir: {e}")))?;
    }

    let toml_str = toml::to_string_pretty(config)
        .map_err(|e| CoreError::ActionFailed(format!("Failed to serialize config: {e}")))?;

    fs::write(path, toml_str)
        .map_err(|e| CoreError::ActionFailed(format!("Failed to write config file: {e}")))?;

    Ok(())
}

/// Loads configuration from `path`, returning `Ok(PortlyConfig::default())` when
/// the file does not exist and an explicit error on I/O or TOML parse failures.
pub fn try_load_config_at(path: &Path) -> Result<PortlyConfig, CoreError> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    try_load_config_from_path(path)
}

/// Loads configuration from the default config path, returning an explicit error
/// if an existing config file cannot be read or parsed.
pub fn try_load_config() -> Result<PortlyConfig, CoreError> {
    let path = get_config_path();
    try_load_config_at(&path)
}

/// Read-only convenience loader that falls back to defaults on error (logging a warning)
/// without ever writing to disk. Use `try_load_config` whenever errors should be surfaced.
pub fn load_config() -> PortlyConfig {
    match try_load_config() {
        Ok(cfg) => cfg,
        Err(e) => {
            tracing::warn!("{e}");
            PortlyConfig::default()
        }
    }
}

/// Persists `config` to `path`, refusing to overwrite an existing unreadable or
/// invalid TOML config file so user settings are never silently destroyed.
pub fn save_config_at(path: &Path, config: &PortlyConfig) -> Result<(), CoreError> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Ensure any existing file is valid before overwriting it.
    let _ = try_load_config_from_path(path)?;
    save_config_to_path(path, config)
}

pub fn save_config(config: &PortlyConfig) -> Result<(), CoreError> {
    let path = get_config_path();
    save_config_at(&path, config)
}

/// Atomically loads, mutates, and persists the configuration under an in-process lock,
/// refusing to overwrite an existing unreadable or invalid config file.
pub fn update_config_at<F>(path: &Path, updater: F) -> Result<PortlyConfig, CoreError>
where
    F: FnOnce(&mut PortlyConfig),
{
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = try_load_config_from_path(path)?;
    updater(&mut cfg);
    save_config_to_path(path, &cfg)?;
    Ok(cfg)
}

pub fn update_config<F>(updater: F) -> Result<PortlyConfig, CoreError>
where
    F: FnOnce(&mut PortlyConfig),
{
    let path = get_config_path();
    update_config_at(&path, updater)
}

pub fn set_theme(theme: Theme) -> Result<PortlyConfig, CoreError> {
    update_config(|cfg| {
        cfg.theme = theme;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before UNIX_EPOCH")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "portly_invalid_cfg_test_{label}_{}_{}",
                std::process::id(),
                unique
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_missing_and_empty_config_return_defaults() {
        let dir = TempDirGuard::new("missing_empty");
        let missing = dir.path().join("does_not_exist.toml");
        let cfg = try_load_config_at(&missing).expect("missing file should load defaults");
        assert_eq!(cfg.theme, Theme::Dark);
        assert_eq!(cfg.auto_refresh_secs, 2);
        assert!(cfg.pinned_ports.is_empty());

        let empty = dir.path().join("empty.toml");
        fs::write(&empty, "   \n").expect("write empty config");
        let empty_cfg = try_load_config_at(&empty).expect("empty file should load defaults");
        assert_eq!(empty_cfg.theme, Theme::Dark);
        assert!(empty_cfg.pinned_ports.is_empty());
    }

    #[test]
    fn test_invalid_theme_returns_config_parse_and_refuses_overwrite() {
        let dir = TempDirGuard::new("invalid_theme");
        let path = dir.path().join("config.toml");
        let original = concat!(
            "preferred_editor = \"zed\"\n",
            "preferred_terminal = \"ghostty\"\n",
            "pinned_ports = [3000, 8080]\n",
            "theme = \"Light\"\n",
        );
        fs::write(&path, original).expect("write invalid config");

        let load_err = try_load_config_at(&path).expect_err("invalid theme must return Err");
        assert!(
            matches!(load_err, CoreError::ConfigParse { ref path, ref reason }
                if path.ends_with("config.toml") && reason.contains("Light")),
            "expected ConfigParse mentioning Light, got: {load_err:?}"
        );

        let update_err = update_config_at(&path, |cfg| {
            cfg.pinned_ports.push(9000);
        })
        .expect_err("update_config_at must refuse to overwrite invalid config");
        assert!(matches!(update_err, CoreError::ConfigParse { .. }));

        let save_err = save_config_at(&path, &PortlyConfig::default())
            .expect_err("save_config_at must refuse to overwrite invalid config");
        assert!(matches!(save_err, CoreError::ConfigParse { .. }));

        // Exact original file bytes must remain completely untouched on disk.
        let after = fs::read_to_string(&path).expect("read config after refused writes");
        assert_eq!(
            after, original,
            "invalid config.toml must remain byte-for-byte intact"
        );
    }

    #[test]
    fn test_malformed_toml_syntax_returns_config_parse_and_stays_intact() {
        let dir = TempDirGuard::new("malformed_syntax");
        let path = dir.path().join("config.toml");
        let original = "pinned_ports = [3000, 8080\n";
        fs::write(&path, original).expect("write malformed TOML");

        assert!(matches!(
            try_load_config_at(&path),
            Err(CoreError::ConfigParse { .. })
        ));
        assert!(matches!(
            update_config_at(&path, |cfg| cfg.use_https = true),
            Err(CoreError::ConfigParse { .. })
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn test_unreadable_config_returns_config_read_and_refuses_overwrite() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDirGuard::new("unreadable");
        let path = dir.path().join("config.toml");
        let original = "pinned_ports = [3000]\n";
        fs::write(&path, original).expect("write config");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("chmod 000");

        // Skip permission assertion if running as root (UID 0 bypasses mode 000).
        let is_root = fs::read_to_string(&path).is_ok();
        if !is_root {
            assert!(matches!(
                try_load_config_at(&path),
                Err(CoreError::ConfigRead { .. })
            ));
            assert!(matches!(
                update_config_at(&path, |cfg| cfg.use_https = true),
                Err(CoreError::ConfigRead { .. })
            ));
            assert!(matches!(
                save_config_at(&path, &PortlyConfig::default()),
                Err(CoreError::ConfigRead { .. })
            ));
        }

        // Restore permissions so Drop cleans up and we can verify contents.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("restore chmod");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
}
