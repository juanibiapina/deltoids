//! Custom key commands: user-configured keybindings that run a shell
//! command against the currently-selected file. They come from the
//! `[[commands]]` array of `config.toml` (loaded by [`super::settings`]).
//! Each command binds a single `key` to a shell `command` template. The
//! template's `{{filename}}` token expands to the shell-quoted absolute
//! path of the selected file (see [`expand`]).
//!
//! Two run modes (chosen per command by the `subprocess` flag):
//! - background (default): the shell dispatches the command and keeps
//!   rendering, never touching the terminal (no flicker).
//! - subprocess (`subprocess = true`): the TUI suspends, hands the
//!   terminal to the child (an inline editor), then restores.
//!
//! This module owns narrowing and placeholder expansion; the run paths
//! live in [`super::suspend`] and routing in [`super`].

use std::path::Path;

use serde::Deserialize;

/// One configured custom command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CustomCommand {
    /// The single key that triggers the command.
    pub(super) key: char,
    /// The shell command template (e.g. `"nvim {{filename}}"`).
    pub(super) command: String,
    /// `true` to suspend the TUI and run in the foreground; `false`
    /// (default) to dispatch in the background without touching the
    /// terminal.
    pub(super) subprocess: bool,
    /// Human description for the help popup.
    pub(super) description: String,
}

/// A raw `[[commands]]` table before narrowing `key` to a single char.
#[derive(Debug, Deserialize)]
pub(super) struct RawCommand {
    key: String,
    command: String,
    #[serde(default)]
    subprocess: bool,
    #[serde(default)]
    description: Option<String>,
}

/// Narrow raw `[[commands]]` tables to single-key custom commands.
pub(super) fn custom_commands(raw: Vec<RawCommand>) -> Vec<CustomCommand> {
    raw.into_iter()
        .filter_map(|raw| {
            let mut chars = raw.key.chars();
            let key = chars.next()?;
            if chars.next().is_some() {
                // Multi-char key: drop in v1.
                return None;
            }
            Some(CustomCommand {
                key,
                command: raw.command,
                subprocess: raw.subprocess,
                description: raw.description.unwrap_or_default(),
            })
        })
        .collect()
}

/// Expand a command template against the selected `file`.
///
/// v1 recognises exactly one placeholder, `{{filename}}` (lazygit's
/// spelling), replaced with the shell-quoted absolute path so paths with
/// spaces survive `sh -c`. This is literal substitution, not a template
/// engine: other `{{...}}` tokens are left verbatim.
pub(super) fn expand(template: &str, file: &Path) -> String {
    template.replace("{{filename}}", &shell_quote(&file.to_string_lossy()))
}

/// Single-quote a string for a POSIX shell, escaping embedded quotes.
pub(super) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn expand_replaces_and_shell_quotes_filename() {
        let out = expand("nvim {{filename}}", &PathBuf::from("/tmp/a.txt"));
        assert_eq!(out, "nvim '/tmp/a.txt'");
    }

    #[test]
    fn expand_keeps_path_with_space_as_one_argument() {
        let out = expand("nvim {{filename}}", &PathBuf::from("/tmp/my file.txt"));
        assert_eq!(out, "nvim '/tmp/my file.txt'");
    }

    #[test]
    fn expand_escapes_embedded_single_quote() {
        let out = expand("cat {{filename}}", &PathBuf::from("/tmp/it's.txt"));
        assert_eq!(out, "cat '/tmp/it'\\''s.txt'");
    }

    #[test]
    fn expand_passes_through_without_placeholder() {
        let out = expand("echo hi", &PathBuf::from("/tmp/a.txt"));
        assert_eq!(out, "echo hi");
    }

    #[test]
    fn expand_leaves_unknown_tokens_verbatim() {
        let out = expand("echo {{other}}", &PathBuf::from("/tmp/a.txt"));
        assert_eq!(out, "echo {{other}}");
    }
}
