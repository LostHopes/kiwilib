//! `$EDITOR` resolution and child-process launch.
//!
//! Resolution order (SPEC §3.4 / research §5.0):
//! config `editor` → `$GIT_EDITOR` → git `core.editor` → `$VISUAL` → `$EDITOR`
//! → platform fallback (`vi` on Unix, `notepad` on Windows).
//!
//! Configured values are shell-split with a small POSIX-ish splitter supporting
//! single quotes, double quotes and backslash escapes. There is no shell
//! evaluation: the program and its arguments are passed directly to
//! `Command::new`, so pipes/redirection are not interpreted.
//!
//! Terminal suspend/resume is the app's job; this module only launches and
//! reports the exit status. kiwilib never writes note files while the editor
//! owns them (no-clobber rule).

use std::fmt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl EditorCommand {
    pub fn display(&self) -> String {
        let mut out = self.program.clone();
        for arg in &self.args {
            out.push(' ');
            out.push_str(arg);
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorError {
    NotConfigured,
    Spawn { program: String, message: String },
}

impl fmt::Display for EditorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditorError::NotConfigured => write!(
                f,
                "no editor found: set `editor` in kiwilib config, or $GIT_EDITOR / $VISUAL / $EDITOR"
            ),
            EditorError::Spawn { program, message } => {
                write!(f, "cannot launch editor `{program}`: {message}")
            }
        }
    }
}

impl std::error::Error for EditorError {}

/// Resolve the editor to use, honouring the documented precedence.
pub fn resolve_editor(configured: Option<&str>) -> Option<EditorCommand> {
    if let Some(command) = configured.and_then(parse_command) {
        return Some(command);
    }
    if let Some(command) = env_command("GIT_EDITOR") {
        return Some(command);
    }
    if let Some(command) = git_core_editor().and_then(|value| parse_command(&value)) {
        return Some(command);
    }
    for var in ["VISUAL", "EDITOR"] {
        if let Some(command) = env_command(var) {
            return Some(command);
        }
    }
    Some(EditorCommand {
        program: platform_fallback().to_string(),
        args: Vec::new(),
    })
}

fn env_command(var: &str) -> Option<EditorCommand> {
    std::env::var(var)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| parse_command(&value))
}

fn git_core_editor() -> Option<String> {
    let output = Command::new("git")
        .args(["config", "--get", "core.editor"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}

fn platform_fallback() -> &'static str {
    if cfg!(windows) { "notepad" } else { "vi" }
}

/// Shell-split a configured editor value. Quoting rules are documented in the
/// module docs; unterminated quotes simply consume the rest of the input.
pub fn split_command(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if ch == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        in_token = true;
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                c => {
                    current.push(c);
                    in_token = true;
                }
            },
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

fn parse_command(value: &str) -> Option<EditorCommand> {
    let mut tokens = split_command(value);
    if tokens.is_empty() {
        return None;
    }
    let program = tokens.remove(0);
    if program.trim().is_empty() {
        return None;
    }
    Some(EditorCommand {
        program,
        args: tokens,
    })
}

/// Launch the editor on `file` and wait for it to exit.
pub fn launch(editor: &EditorCommand, file: &Path) -> Result<ExitStatus, EditorError> {
    Command::new(&editor.program)
        .args(&editor.args)
        .arg(file)
        .status()
        .map_err(|err| EditorError::Spawn {
            program: editor.program.clone(),
            message: err.to_string(),
        })
}
