//! Minimal app entry point (phase 1–2): CLI parse, config load, vault
//! selection (latest vault / `--vault`), and vault index open.

use std::env;
use std::fmt;
use std::path::PathBuf;

use crate::config::{self, ConfigError};
use crate::index;

/// Error returned by [`run`]; `main` prints it and exits with the code.
#[derive(Debug)]
pub struct AppError {
    pub message: String,
    pub exit_code: i32,
}

impl AppError {
    pub fn exit_code(&self) -> i32 {
        self.exit_code
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for AppError {}

fn usage_error(message: &str) -> AppError {
    AppError {
        message: message.to_string(),
        exit_code: 2,
    }
}

/// Parse CLI arguments: `--vault <path>`. Unknown args are ignored (v1).
fn parse_cli(args: &[String]) -> Result<Option<PathBuf>, AppError> {
    let mut vault: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--vault" {
            if i + 1 >= args.len() {
                return Err(usage_error("missing value for --vault"));
            }
            vault = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(vault)
}

pub fn run() -> Result<(), AppError> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cli_vault = parse_cli(&args)?;

    // Load global + launch-directory local config (missing files are fine).
    let launch_dir = env::current_dir().map_err(|err| AppError {
        message: format!("failed to get current directory: {err}"),
        exit_code: 1,
    })?;
    let loaded =
        config::load_config_for_launch(&launch_dir).map_err(|err: ConfigError| AppError {
            message: format!("config error: {err}"),
            exit_code: 1,
        })?;

    // Vault-selection precedence: --vault > local config vault > global vault.
    let choice =
        config::resolve_vault_choice(cli_vault.as_deref(), loaded.config.vault.as_deref(), None);

    if let Some(path) = choice.value {
        let path = PathBuf::from(path);
        if !path.is_dir() {
            return Err(AppError {
                message: format!(
                    "vault path does not exist or is not a directory: {}",
                    path.display()
                ),
                exit_code: 1,
            });
        }
        // Open the vault index (phase 1–2 core). Watcher/EDITOR integration
        // is added in later phases; for now we just open and drop it.
        index::open_vault(&path).map_err(|err| AppError {
            message: format!("failed to index vault {path:?}: {err}"),
            exit_code: 1,
        })?;
    }
    Ok(())
}
