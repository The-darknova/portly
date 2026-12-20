use crate::error::CoreError;
use fs4::fs_std::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static CONFIG_LOCK: Mutex<()> = Mutex::new(());
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    if let Some(dir) = std::env::var_os("PORTLY_CONFIG_DIR").filter(|v| !v.is_empty()) {
        let mut path = PathBuf::from(dir);
        path.push("config.toml");
        return path;
    }
    if let Some(mut dir) = dirs::config_dir() {
        dir.push("portly");
        dir.push("config.toml");
        dir
    } else {
        PathBuf::from(".portly.toml")
    }
}

struct ConfigFileLock {
    file: fs::File,
}

impl Drop for ConfigFileLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn lock_path_for(path: &Path) -> PathBuf {
    let mut lock_os = path.as_os_str().to_os_string();
    lock_os.push(".lock");
    PathBuf::from(lock_os)
}

fn acquire_exclusive_lock(path: &Path) -> Result<ConfigFileLock, CoreError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                CoreError::ActionFailed(format!("Failed to create config dir: {e}"))
            })?;
        }
    }

    let lock_path = lock_path_for(path);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| CoreError::ActionFailed(format!("Failed to open config lockfile: {e}")))?;
    file.lock_exclusive().map_err(|e| {
        CoreError::ActionFailed(format!("Failed to acquire exclusive config lock: {e}"))
    })?;
    Ok(ConfigFileLock { file })
}

fn try_acquire_shared_lock(path: &Path) -> Option<ConfigFileLock> {
    let lock_path = lock_path_for(path);
    if !lock_path.exists() {
        return None;
    }
    let file = OpenOptions::new().read(true).open(&lock_path).ok()?;
    file.lock_shared().ok()?;
    Some(ConfigFileLock { file })
}

fn replace_file_atomically(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const MAX_ATTEMPTS: usize = 20;
        const ERROR_ACCESS_DENIED: i32 = 5;
        const ERROR_SHARING_VIOLATION: i32 = 32;
        const ERROR_LOCK_VIOLATION: i32 = 33;

        let mut attempt = 0;
        loop {
            match fs::rename(src, dst) {
                Ok(()) => return Ok(()),
                Err(e)
                    if attempt + 1 < MAX_ATTEMPTS
                        && (e.kind() == std::io::ErrorKind::PermissionDenied
                            || matches!(
                                e.raw_os_error(),
                                Some(
                                    ERROR_ACCESS_DENIED
                                        | ERROR_SHARING_VIOLATION
                                        | ERROR_LOCK_VIOLATION
                                )
                            )) =>
                {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        }
    }

    #[cfg(not(windows))]
    {
        fs::rename(src, dst)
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
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)
        .map_err(|e| CoreError::ActionFailed(format!("Failed to create config dir: {e}")))?;

    let toml_str = toml::to_string_pretty(config)
        .map_err(|e| CoreError::ActionFailed(format!("Failed to serialize config: {e}")))?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");

    let mut tmp_path = None;
    let mut tmp_file = None;
    for _ in 0..32 {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let candidate = parent.join(format!(
            ".{file_name}.{}.{}.{}.tmp",
            std::process::id(),
            seq,
            nanos
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => {
                tmp_path = Some(candidate);
                tmp_file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(CoreError::ActionFailed(format!(
                    "Failed to create temporary config file: {e}"
                )));
            }
        }
    }

    let (tmp_path, mut file) = match (tmp_path, tmp_file) {
        (Some(p), Some(f)) => (p, f),
        _ => {
            return Err(CoreError::ActionFailed(
                "Failed to allocate unique temporary config file".to_string(),
            ));
        }
    };

    let write_result = (|| -> std::io::Result<()> {
        file.write_all(toml_str.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(e) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::ActionFailed(format!(
            "Failed to write temporary config file: {e}"
        )));
    }

    if let Err(e) = replace_file_atomically(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::ActionFailed(format!(
            "Failed to replace config file atomically: {e}"
        )));
    }

    Ok(())
}

/// Loads configuration from `path`, returning `Ok(PortlyConfig::default())` when
/// the file does not exist and an explicit error on I/O or TOML parse failures.
pub fn try_load_config_at(path: &Path) -> Result<PortlyConfig, CoreError> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _file_lock = try_acquire_shared_lock(path);
    try_load_config_from_path(path)
}

/// Loads configuration from the default config path, returning an explicit error
/// if an existing config file cannot be read or parsed.
pub fn try_load_config() -> Result<PortlyConfig, CoreError> {
    let path = get_config_path();
    try_load_config_at(&path)
}

/// Read-only convenience loader that falls back to defaults on error (logging a warning)
/// without ever writing to disk. Use `try_load_config_at` whenever errors should be surfaced.
pub fn load_config_at(path: &Path) -> PortlyConfig {
    match try_load_config_at(path) {
        Ok(cfg) => cfg,
        Err(e) => {
            tracing::warn!("{e}");
            PortlyConfig::default()
        }
    }
}

/// Read-only convenience loader that falls back to defaults on error (logging a warning)
/// without ever writing to disk. Use `try_load_config` whenever errors should be surfaced.
pub fn load_config() -> PortlyConfig {
    let path = get_config_path();
    load_config_at(&path)
}

/// Persists `config` to `path` under both an in-process mutex and an OS advisory file lock,
/// refusing to overwrite an existing unreadable or invalid TOML config file so user settings
/// are never silently destroyed.
pub fn save_config_at(path: &Path, config: &PortlyConfig) -> Result<(), CoreError> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _file_lock = acquire_exclusive_lock(path)?;
    // Ensure any existing file is valid before overwriting it.
    let _ = try_load_config_from_path(path)?;
    save_config_to_path(path, config)
}

pub fn save_config(config: &PortlyConfig) -> Result<(), CoreError> {
    let path = get_config_path();
    save_config_at(&path, config)
}

/// Atomically loads, mutates, and persists the configuration under both an in-process
/// mutex and an OS advisory file lock so concurrent threads and processes do not lose updates,
/// while refusing to overwrite an existing unreadable or invalid config file.
pub fn update_config_at<F>(path: &Path, updater: F) -> Result<PortlyConfig, CoreError>
where
    F: FnOnce(&mut PortlyConfig),
{
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _file_lock = acquire_exclusive_lock(path)?;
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
    use std::sync::Arc;
    use std::thread;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before UNIX_EPOCH")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "portly_config_test_{label}_{}_{}",
                std::process::id(),
                unique
            ));
            fs::create_dir_all(&path).expect("failed to create temp test dir");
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

    #[test]
    fn test_concurrent_multithreaded_config_updates_preserve_all_fields() {
        let dir = TempDirGuard::new("threads");
        let cfg_path = Arc::new(dir.path().join("config.toml"));

        save_config_at(
            &cfg_path,
            &PortlyConfig {
                preferred_editor: Some("keepme".to_string()),
                preferred_terminal: Some("keepterm".to_string()),
                auto_refresh_secs: 2,
                use_https: false,
                pinned_ports: Vec::new(),
                theme: Theme::Dark,
            },
        )
        .expect("initial save should succeed");

        let mut handles = Vec::new();
        for i in 1..=20u16 {
            let path = Arc::clone(&cfg_path);
            handles.push(thread::spawn(move || {
                update_config_at(&path, |cfg| {
                    let port = 3000 + i;
                    if !cfg.pinned_ports.contains(&port) {
                        cfg.pinned_ports.push(port);
                    }
                })
                .expect("pin update should succeed");
            }));
        }

        {
            let path = Arc::clone(&cfg_path);
            handles.push(thread::spawn(move || {
                update_config_at(&path, |cfg| {
                    cfg.use_https = true;
                })
                .expect("https update should succeed");
            }));
        }
        {
            let path = Arc::clone(&cfg_path);
            handles.push(thread::spawn(move || {
                update_config_at(&path, |cfg| {
                    cfg.auto_refresh_secs = 5;
                })
                .expect("refresh update should succeed");
            }));
        }
        {
            let path = Arc::clone(&cfg_path);
            handles.push(thread::spawn(move || {
                update_config_at(&path, |cfg| {
                    cfg.theme = Theme::Light;
                })
                .expect("theme update should succeed");
            }));
        }

        for h in handles {
            h.join().expect("worker thread should not panic");
        }

        let final_cfg = load_config_at(&cfg_path);
        assert_eq!(final_cfg.preferred_editor.as_deref(), Some("keepme"));
        assert_eq!(final_cfg.preferred_terminal.as_deref(), Some("keepterm"));
        assert!(final_cfg.use_https);
        assert_eq!(final_cfg.auto_refresh_secs, 5);
        assert_eq!(final_cfg.theme, Theme::Light);

        let mut pins = final_cfg.pinned_ports;
        pins.sort_unstable();
        let expected_pins: Vec<u16> = (3001..=3020).collect();
        assert_eq!(pins, expected_pins);

        // Verify no leftover .tmp files exist in the config directory.
        let stray_tmps: Vec<_> = fs::read_dir(dir.path())
            .expect("read config dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            stray_tmps.is_empty(),
            "found stray temp files: {stray_tmps:?}"
        );
    }
}
