//! TOML configuration: global + launch-directory local, field-by-field merge,
//! vault-selection precedence and the latest-vault record.
//!
//! # Paths
//!
//! - Global: `$HOME/.config/kiwilib/config.toml`
//! - Local (for *loading*): `.kiwilib/config.toml` in the launch directory.
//! - Local save target for the vault picker (`--local`): `<vault>/.kiwilib/config.toml`.
//!
//! The task for phases 1–2 defines the launch-directory local file as the file
//! used for config loading. A `vault` value inside the chosen vault's own
//! `.kiwilib/config.toml` is *not* a selection input (it only becomes a loading
//! input when kiwilib is launched from inside that vault, where it *is* the
//! launch-directory local file). This is flagged in the implementation report as
//! a spec ambiguity (SPEC §3.1/decision 3 talk about "local inside the vault").
//!
//! # Error presentation (chosen)
//!
//! Invalid configuration is a **blocking pre-TUI error**: the message is written
//! to stderr and the process exits with a non-zero code before any terminal mode
//! change. SPEC §3.1 explicitly allows either a blocking screen or a non-zero
//! exit; this is the documented pick.
//!
//! # Unknown keys
//!
//! Unknown top-level scalar keys are errors naming the file and key. Values that
//! are tables (or arrays of tables) are treated as future-versioned sections and
//! ignored (SPEC §3.1 / decision 11). The V1 schema defines no nested section of
//! its own, so the ignore rule only ever applies to sections written by a future
//! kiwilib version.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Default watcher debounce, SPEC §3.1.
pub const DEFAULT_WATCH_DEBOUNCE_MS: u64 = 300;

/// Effective settings after merge + defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub vault: Option<String>,
    pub editor: Option<String>,
    pub vim_navigation: bool,
    pub watch_debounce_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            vault: None,
            editor: None,
            vim_navigation: true,
            watch_debounce_ms: DEFAULT_WATCH_DEBOUNCE_MS,
        }
    }
}

/// One file's parsed settings with "unset" tracked per field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartialConfig {
    pub vault: Option<String>,
    pub editor: Option<String>,
    pub vim_navigation: Option<bool>,
    pub watch_debounce_ms: Option<u64>,
}

impl PartialConfig {
    /// Merge two partials, preferring `self` (the higher-precedence file) per field.
    pub fn merge_over(self, lower: PartialConfig) -> PartialConfig {
        PartialConfig {
            vault: self.vault.or(lower.vault),
            editor: self.editor.or(lower.editor),
            vim_navigation: self.vim_navigation.or(lower.vim_navigation),
            watch_debounce_ms: self.watch_debounce_ms.or(lower.watch_debounce_ms),
        }
    }

    /// Fill unset fields with built-in defaults.
    pub fn into_config(self) -> Config {
        let defaults = Config::default();
        Config {
            vault: self.vault,
            editor: self.editor,
            vim_navigation: self.vim_navigation.unwrap_or(defaults.vim_navigation),
            watch_debounce_ms: self.watch_debounce_ms.unwrap_or(defaults.watch_debounce_ms),
        }
    }
}

/// Which source supplied the `vault` selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultSource {
    Cli,
    LocalConfig,
    GlobalConfig,
    None,
}

impl VaultSource {
    pub fn label(self) -> &'static str {
        match self {
            VaultSource::Cli => "--vault",
            VaultSource::LocalConfig => "launch-directory local config",
            VaultSource::GlobalConfig => "global config (latest vault)",
            VaultSource::None => "none",
        }
    }
}

/// Result of applying the single vault-selection rule (SPEC §3.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultChoice {
    pub value: Option<String>,
    pub source: VaultSource,
}

/// Apply the vault-location precedence: `--vault` > launch-local `vault` >
/// global latest-vault record > none.
pub fn resolve_vault_choice(
    cli_vault: Option<&Path>,
    local_vault: Option<&str>,
    global_vault: Option<&str>,
) -> VaultChoice {
    if let Some(path) = cli_vault {
        return VaultChoice {
            value: Some(path.to_string_lossy().into_owned()),
            source: VaultSource::Cli,
        };
    }
    if let Some(v) = local_vault.map(str::trim).filter(|v| !v.is_empty()) {
        return VaultChoice {
            value: Some(v.to_string()),
            source: VaultSource::LocalConfig,
        };
    }
    if let Some(v) = global_vault.map(str::trim).filter(|v| !v.is_empty()) {
        return VaultChoice {
            value: Some(v.to_string()),
            source: VaultSource::GlobalConfig,
        };
    }
    VaultChoice {
        value: None,
        source: VaultSource::None,
    }
}

/// Everything the UI needs to show which config file(s) were loaded.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    pub sources: Vec<PathBuf>,
    pub global_path: PathBuf,
    pub local_path: PathBuf,
    pub global_loaded: bool,
    pub local_loaded: bool,
    /// Raw `vault` value from the global config (latest-vault record), if set.
    pub global_vault: Option<String>,
    /// Raw `vault` value from the launch-directory local config, if set.
    pub local_vault: Option<String>,
}

impl LoadedConfig {
    /// Human-readable loaded-source label for the status line and help overlay.
    pub fn source_label(&self) -> String {
        if self.sources.is_empty() {
            return "defaults (no config files)".to_string();
        }
        let mut parts = Vec::with_capacity(self.sources.len());
        for path in &self.sources {
            let mut label = path.display().to_string();
            if self.local_loaded && *path == self.local_path {
                label.push_str(" (local, effective)");
            }
            parts.push(label);
        }
        parts.join(", ")
    }
}

/// Config load/validation error. Always names the file, and the key when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    Read {
        path: PathBuf,
        message: String,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    UnknownKey {
        path: PathBuf,
        key: String,
    },
    InvalidValue {
        path: PathBuf,
        key: String,
        message: String,
    },
    Write {
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Read { path, message } => {
                write!(f, "cannot read config {}: {message}", path.display())
            }
            ConfigError::Parse { path, message } => {
                write!(f, "invalid TOML in config {}: {message}", path.display())
            }
            ConfigError::UnknownKey { path, key } => write!(
                f,
                "unknown config key `{key}` in {} (V1 knows: vault, editor, vim_navigation, watch_debounce_ms)",
                path.display()
            ),
            ConfigError::InvalidValue { path, key, message } => {
                write!(
                    f,
                    "invalid value for `{key}` in {}: {message}",
                    path.display()
                )
            }
            ConfigError::Write { path, message } => {
                write!(f, "cannot write config {}: {message}", path.display())
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// Resolve `$HOME` (falling back to `$USERPROFILE` on Windows). `dirs`-free.
pub fn home_dir() -> Option<PathBuf> {
    for var in ["HOME", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(var)
            && !value.is_empty()
        {
            return Some(PathBuf::from(value));
        }
    }
    None
}

/// `$HOME/.config/kiwilib/config.toml`, or `None` when no home directory exists.
pub fn global_config_path() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".config").join("kiwilib").join("config.toml"))
}

/// `.kiwilib/config.toml` in the given launch directory.
pub fn launch_local_config_path(launch_dir: &Path) -> PathBuf {
    launch_dir.join(".kiwilib").join("config.toml")
}

/// `.kiwilib/config.toml` inside the chosen vault (picker `--local` save target).
pub fn vault_local_config_path(vault: &Path) -> PathBuf {
    vault.join(".kiwilib").join("config.toml")
}

/// Parse one config file's text. Pure; covered by tests/config.rs.
pub fn parse_config_str(text: &str, path: &Path) -> Result<PartialConfig, ConfigError> {
    let table: toml::Table = text
        .parse()
        .map_err(|err: toml::de::Error| ConfigError::Parse {
            path: path.to_path_buf(),
            message: err.to_string(),
        })?;

    let mut partial = PartialConfig::default();
    for (key, value) in &table {
        match key.as_str() {
            "vault" => {
                partial.vault = Some(expect_string(value, path, key)?);
            }
            "editor" => {
                partial.editor = Some(expect_string(value, path, key)?);
            }
            "vim_navigation" => {
                partial.vim_navigation = Some(expect_bool(value, path, key)?);
            }
            "watch_debounce_ms" => {
                partial.watch_debounce_ms = Some(expect_u64(value, path, key)?);
            }
            _ => {
                if is_section_like(value) {
                    // Future-versioned section: unknown keys inside are ignored.
                    continue;
                }
                return Err(ConfigError::UnknownKey {
                    path: path.to_path_buf(),
                    key: key.clone(),
                });
            }
        }
    }
    Ok(partial)
}

fn is_section_like(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(_) => true,
        toml::Value::Array(items) => items
            .iter()
            .all(|item| matches!(item, toml::Value::Table(_))),
        _ => false,
    }
}

fn expect_string(value: &toml::Value, path: &Path, key: &str) -> Result<String, ConfigError> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| ConfigError::InvalidValue {
            path: path.to_path_buf(),
            key: key.to_string(),
            message: "expected a string".to_string(),
        })
}

fn expect_bool(value: &toml::Value, path: &Path, key: &str) -> Result<bool, ConfigError> {
    value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
        path: path.to_path_buf(),
        key: key.to_string(),
        message: "expected a boolean".to_string(),
    })
}

fn expect_u64(value: &toml::Value, path: &Path, key: &str) -> Result<u64, ConfigError> {
    value
        .as_integer()
        .and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| ConfigError::InvalidValue {
            path: path.to_path_buf(),
            key: key.to_string(),
            message: "expected a non-negative integer".to_string(),
        })
}

fn load_partial(path: &Path) -> Result<Option<PartialConfig>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(text) => parse_config_str(&text, path).map(Some),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ConfigError::Read {
            path: path.to_path_buf(),
            message: err.to_string(),
        }),
    }
}

/// Load global + launch-directory local config and merge field-by-field.
///
/// Missing files are fine (defaults apply). The returned `LoadedConfig` names
/// exactly which files existed and were loaded.
pub fn load_config(global_path: &Path, local_path: &Path) -> Result<LoadedConfig, ConfigError> {
    let global = load_partial(global_path)?;
    let local = load_partial(local_path)?;

    let global_loaded = global.is_some();
    let local_loaded = local.is_some();

    let mut sources = Vec::new();
    if global_loaded {
        sources.push(global_path.to_path_buf());
    }
    if local_loaded {
        sources.push(local_path.to_path_buf());
    }

    let global_vault = global
        .as_ref()
        .and_then(|p| p.vault.clone())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let local_vault = local
        .as_ref()
        .and_then(|p| p.vault.clone())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    let merged = local
        .clone()
        .unwrap_or_default()
        .merge_over(global.clone().unwrap_or_default());

    Ok(LoadedConfig {
        config: merged.into_config(),
        sources,
        global_path: global_path.to_path_buf(),
        local_path: local_path.to_path_buf(),
        global_loaded,
        local_loaded,
        global_vault,
        local_vault,
    })
}

/// Convenience wrapper using `$HOME` and the given launch directory.
pub fn load_config_for_launch(launch_dir: &Path) -> Result<LoadedConfig, ConfigError> {
    let global =
        global_config_path().unwrap_or_else(|| PathBuf::from("~/.config/kiwilib/config.toml"));
    let local = launch_local_config_path(launch_dir);
    load_config(&global, &local)
}

/// Update `vault` in the global config, preserving every other field.
///
/// Creates parent directories and writes via a sibling temp file + rename so a
/// crash never leaves a half-written config. Missing file => new minimal file.
pub fn save_latest_vault(global_path: &Path, vault: &Path) -> Result<(), ConfigError> {
    update_vault_field(global_path, vault)
}

/// Record the latest vault in the default global config path.
pub fn record_latest_vault(vault: &Path) -> Result<(), ConfigError> {
    let global =
        global_config_path().unwrap_or_else(|| PathBuf::from("~/.config/kiwilib/config.toml"));
    save_latest_vault(&global, vault)
}

/// Picker `--local` save: write `vault` into `<vault>/.kiwilib/config.toml`.
///
/// The caller must *also* call [`save_latest_vault`] (decision 12: every
/// successful open updates the global latest-vault record, including `--local`).
pub fn save_vault_local(vault: &Path) -> Result<(), ConfigError> {
    let path = vault_local_config_path(vault);
    update_vault_field(&path, vault)
}

fn update_vault_field(path: &Path, vault: &Path) -> Result<(), ConfigError> {
    let mut table = match fs::read_to_string(path) {
        Ok(text) => text
            .parse::<toml::Table>()
            .map_err(|err| ConfigError::Parse {
                path: path.to_path_buf(),
                message: err.to_string(),
            })?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(err) => {
            return Err(ConfigError::Read {
                path: path.to_path_buf(),
                message: err.to_string(),
            });
        }
    };

    table.insert(
        "vault".to_string(),
        toml::Value::String(vault.to_string_lossy().into_owned()),
    );

    let serialized = toml::to_string_pretty(&table).map_err(|err| ConfigError::Write {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| ConfigError::Write {
            path: path.to_path_buf(),
            message: err.to_string(),
        })?;
    }

    // Sibling temp file + rename: atomic on the same filesystem.
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, serialized).map_err(|err| ConfigError::Write {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        ConfigError::Write {
            path: path.to_path_buf(),
            message: err.to_string(),
        }
    })?;
    Ok(())
}
