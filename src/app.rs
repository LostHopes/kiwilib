//! App entry point: CLI parse, config load, vault selection, and TUI event loop.

use std::env;
use std::fmt;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::config::{self, ConfigError};
use crate::editor;
use crate::index;
use crate::ui::{self, Action, App};
use crate::watcher;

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

#[derive(Debug, Default)]
struct CliArgs {
    vault: Option<PathBuf>,
    local: bool,
}

/// Parse CLI arguments: `--vault <path>` and `--local`.
fn parse_cli(args: &[String]) -> Result<CliArgs, AppError> {
    let mut out = CliArgs::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--vault" => {
                if i + 1 >= args.len() {
                    return Err(usage_error("missing value for --vault"));
                }
                out.vault = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--local" => {
                out.local = true;
                i += 1;
            }
            "--help" | "-h" => {
                return Err(AppError {
                    message: "Usage: kiwilib [--vault <path>] [--local]".to_string(),
                    exit_code: 0,
                });
            }
            _ => {
                i += 1;
            }
        }
    }
    Ok(out)
}

pub fn run() -> Result<(), AppError> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cli = parse_cli(&args)?;

    let launch_dir = env::current_dir().map_err(|err| AppError {
        message: format!("failed to get current directory: {err}"),
        exit_code: 1,
    })?;
    let loaded =
        config::load_config_for_launch(&launch_dir).map_err(|err: ConfigError| AppError {
            message: format!("config error: {err}"),
            exit_code: 1,
        })?;

    // Vault selection precedence: --vault > launch-dir local vault > global latest-vault record > none.
    let choice = config::resolve_vault_choice(
        cli.vault.as_deref(),
        loaded.local_vault.as_deref(),
        loaded.global_vault.as_deref(),
    );

    let mut app = if let Some(path_str) = choice.value.clone() {
        let path = PathBuf::from(&path_str);
        if !path.is_dir() {
            // Invalid/missing vault path: show picker with error (spec §3.1 / §5).
            let msg = format!(
                "Vault path does not exist or is not a directory: {} (source: {})",
                path.display(),
                choice.source.label()
            );
            let mut app =
                App::new_picker(loaded.config.clone(), loaded.clone(), cli.local, Some(msg));
            // Pre-fill the picker input with the bad path so user can edit/re-pick.
            app.overlay = Some(ui::Overlay::Picker {
                input: path.display().to_string(),
                selected: 0,
                entries: Vec::new(),
                message: Some(format!(
                    "Vault path missing/invalid: {} (source: {}). Enter a valid vault path.",
                    path.display(),
                    choice.source.label()
                )),
            });
            app
        } else {
            // Open vault.
            let idx = index::open_vault(&path).map_err(|err| AppError {
                message: format!("failed to index vault {}: {err}", path.display()),
                exit_code: 1,
            })?;
            // Record latest vault on successful open (decision 12), including --vault/auto-open.
            if let Err(err) = config::record_latest_vault(&path) {
                return Err(AppError {
                    message: format!("config error: {err}"),
                    exit_code: 1,
                });
            }
            // If --local was explicitly requested and we have a selected vault, also write local config.
            // (Spec: --local writes .kiwilib/config.toml inside the chosen vault for picker saves;
            // for --vault we still honor --local as an explicit request to write local config.)
            if cli.local
                && let Err(err) = config::save_vault_local(&path)
            {
                return Err(AppError {
                    message: format!("config error: {err}"),
                    exit_code: 1,
                });
            }
            let debounce = Duration::from_millis(loaded.config.watch_debounce_ms.max(50));
            let (watcher_handle, watcher_error) = match watcher::spawn(&path, debounce) {
                Ok(w) => (Some(w), None),
                Err(err) => (None, Some(err)),
            };
            App::new_with_vault(
                path,
                loaded.config.clone(),
                loaded.clone(),
                idx,
                watcher_handle,
                watcher_error,
                cli.local,
            )
        }
    } else {
        // No vault selected: first run / no latest vault => picker.
        App::new_picker(
            loaded.config.clone(),
            loaded.clone(),
            cli.local,
            Some("No vault selected. Enter a vault directory path.".to_string()),
        )
    };

    run_tui(&mut app)
}

fn run_tui(app: &mut App) -> Result<(), AppError> {
    let mut terminal = init_terminal().map_err(|err| AppError {
        message: format!("failed to initialize terminal: {err}"),
        exit_code: 1,
    })?;

    let result = event_loop(&mut terminal, app);

    restore_terminal(&mut terminal);

    result
}

fn init_terminal() -> io::Result<Terminal<CrosstermBackend<Stdout>>> {
    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<Stdout>>) {
    let _ = terminal::disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        LeaveAlternateScreen
    );
    let _ = terminal.show_cursor();
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
) -> Result<(), AppError> {
    loop {
        terminal
            .draw(|frame| ui::draw(frame, app))
            .map_err(|err| AppError {
                message: format!("terminal draw error: {err}"),
                exit_code: 1,
            })?;

        if event::poll(Duration::from_millis(100)).map_err(|err| AppError {
            message: format!("terminal event error: {err}"),
            exit_code: 1,
        })? {
            let ev = event::read().map_err(|err| AppError {
                message: format!("terminal event read error: {err}"),
                exit_code: 1,
            })?;
            let action = app.handle_event(ev);
            match action {
                Action::None => {}
                Action::Quit => break,
                Action::OpenEditor(path) => {
                    open_editor(terminal, app, &path)?;
                }
            }
        }

        app.tick();
    }
    Ok(())
}

fn open_editor(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    path: &Path,
) -> Result<(), AppError> {
    let cmd = editor::resolve_editor(app.config.editor.as_deref()).ok_or_else(|| AppError {
        message: "no editor configured".to_string(),
        exit_code: 1,
    });
    let cmd = match cmd {
        Ok(c) => c,
        Err(_) => {
            app.set_status(
                "No editor found: set `editor` in kiwilib config, or $GIT_EDITOR / $VISUAL / $EDITOR".to_string(),
                true,
            );
            return Ok(());
        }
    };

    // Suspend TUI.
    restore_terminal(terminal);

    let status = editor::launch(&cmd, path);

    // Re-init TUI no matter what.
    *terminal = init_terminal().map_err(|err| AppError {
        message: format!("failed to restore terminal after editor: {err}"),
        exit_code: 1,
    })?;

    match status {
        Ok(exit) => {
            if !exit.success() {
                app.set_status(format!("Editor exited with status {exit}"), true);
            } else {
                app.set_status(format!("Edited {}", path.display()), false);
            }
        }
        Err(err) => {
            app.set_status(err.to_string(), true);
        }
    }

    // Reload changed file + index (no-clobber: trust disk).
    app.reload_after_editor_exit(path);
    Ok(())
}
