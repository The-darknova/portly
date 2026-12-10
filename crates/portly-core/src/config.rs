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

fn load_config_from_path(path: &Path) -> PortlyConfig {
    if !path.exists() {
        return PortlyConfig::default();
    }

    match fs::read_to_string(path) {
        Ok(content) => match toml::from_str(&content) {
            Ok(cfg) => cfg,
            Err(e) => {
                tracing::warn!("Failed to parse config file at {:?}: {}", path, e);
                PortlyConfig::default()
            }
        },
        Err(e) => {
            tracing::warn!("Failed to read config file at {:?}: {}", path, e);
            PortlyConfig::default()
        }
    }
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

pub fn load_config() -> PortlyConfig {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = get_config_path();
    load_config_from_path(&path)
}

pub fn save_config(config: &PortlyConfig) -> Result<(), CoreError> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = get_config_path();
    save_config_to_path(&path, config)
}

/// Atomically loads, mutates, and persists the configuration under an in-process lock
/// so concurrent partial updates (such as theme toggles and port pinning) do not clobber each other.
pub fn update_config_at<F>(path: &Path, updater: F) -> Result<PortlyConfig, CoreError>
where
    F: FnOnce(&mut PortlyConfig),
{
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = load_config_from_path(path);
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
