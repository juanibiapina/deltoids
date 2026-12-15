//! Custom key commands: user-configured keybindings that run a shell
//! command against the file and line under the cursor. They come from the
//! `[[commands]]` array of `config.toml` (loaded by [`super::settings`]).
//! Each command binds a single `key` to a shell `command` template. The
//! template's `{{filename}}` token expands to the shell-quoted absolute
//! path of the file, and `{{line}}` to the line in it (see [`expand`]).
//!
//! Two run modes (chosen per command by the `subprocess` flag):
//! - background (default): the shell dispatches the command and keeps
//!   rendering, never touching the terminal (no flicker).
//! - subprocess (`subprocess = true`): the TUI suspends, hands the
//!   terminal to the child (an inline editor), then restores.
//!
//! The command also gets the target as environment variables (see
//! [`prepare`]): `DELTOIDS_FILE` always, `DELTOIDS_LINE` and
//! `DELTOIDS_COMMIT` only when the target has them, so a script can tell
//! "no line" from line 1.
//!
//! This module owns narrowing, placeholder expansion, and the environment;
//! the run paths live in [`super::suspend`] and routing in [`super`].

use super::mode::{CommandTarget, CustomRun};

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

/// The run of `command` on `target`: its expanded shell line and the
/// environment that names the target.
pub(super) fn prepare(command: &CustomCommand, target: &CommandTarget) -> CustomRun {
    let mut env = vec![("DELTOIDS_FILE", target.path.to_string_lossy().into_owned())];
    if let Some(line) = target.line {
        env.push(("DELTOIDS_LINE", line.to_string()));
    }
    if let Some(commit) = &target.commit {
        env.push(("DELTOIDS_COMMIT", commit.clone()));
    }
    CustomRun {
        command: expand(&command.command, target),
        env,
        subprocess: command.subprocess,
    }
}

/// Expand a command template against `target`.
///
/// Two placeholders: `{{filename}}` (lazygit's spelling) becomes the
/// shell-quoted absolute path so paths with spaces survive `sh -c`, and
/// `{{line}}` the line number, `1` when the target has no line. This is
/// literal substitution, not a template engine: other `{{...}}` tokens
/// are left verbatim.
pub(super) fn expand(template: &str, target: &CommandTarget) -> String {
    template
        .replace("{{filename}}", &shell_quote(&target.path.to_string_lossy()))
        .replace("{{line}}", &target.line.unwrap_or(1).to_string())
}

/// Single-quote a string for a POSIX shell, escaping embedded quotes.
pub(super) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn file(path: &str) -> CommandTarget {
        CommandTarget {
            path: PathBuf::from(path),
            line: None,
            commit: None,
        }
    }

    fn ask(subprocess: bool) -> CustomCommand {
        CustomCommand {
            key: 'p',
            command: "dev herdr ask {{filename}}".to_string(),
            subprocess,
            description: String::new(),
        }
    }

    #[test]
    fn prepare_expands_the_template_and_keeps_the_run_mode() {
        let run = prepare(&ask(true), &file("/tmp/a.txt"));
        assert_eq!(run.command, "dev herdr ask '/tmp/a.txt'");
        assert!(run.subprocess);
    }

    #[test]
    fn a_file_without_a_line_or_commit_sets_only_its_path() {
        let run = prepare(&ask(false), &file("/tmp/a.txt"));
        assert_eq!(run.env, vec![("DELTOIDS_FILE", "/tmp/a.txt".to_string())]);
    }

    #[test]
    fn a_line_and_a_commit_set_every_variable() {
        let target = CommandTarget {
            line: Some(12),
            commit: Some("1a2b3c".to_string()),
            ..file("/tmp/my file.txt")
        };
        let run = prepare(&ask(false), &target);
        assert_eq!(
            run.env,
            vec![
                ("DELTOIDS_FILE", "/tmp/my file.txt".to_string()),
                ("DELTOIDS_LINE", "12".to_string()),
                ("DELTOIDS_COMMIT", "1a2b3c".to_string()),
            ]
        );
    }

    #[test]
    fn expand_replaces_line_with_the_target_line() {
        let target = CommandTarget {
            line: Some(12),
            ..file("/tmp/a.txt")
        };
        let out = expand("nvim +{{line}} {{filename}}", &target);
        assert_eq!(out, "nvim +12 '/tmp/a.txt'");
    }

    #[test]
    fn expand_uses_line_one_without_a_line() {
        let out = expand("code -g {{filename}}:{{line}}", &file("/tmp/a.txt"));
        assert_eq!(out, "code -g '/tmp/a.txt':1");
    }

    #[test]
    fn expand_replaces_and_shell_quotes_filename() {
        let out = expand("nvim {{filename}}", &file("/tmp/a.txt"));
        assert_eq!(out, "nvim '/tmp/a.txt'");
    }

    #[test]
    fn expand_keeps_path_with_space_as_one_argument() {
        let out = expand("nvim {{filename}}", &file("/tmp/my file.txt"));
        assert_eq!(out, "nvim '/tmp/my file.txt'");
    }

    #[test]
    fn expand_escapes_embedded_single_quote() {
        let out = expand("cat {{filename}}", &file("/tmp/it's.txt"));
        assert_eq!(out, "cat '/tmp/it'\\''s.txt'");
    }

    #[test]
    fn expand_passes_through_without_placeholder() {
        let out = expand("echo hi", &file("/tmp/a.txt"));
        assert_eq!(out, "echo hi");
    }

    #[test]
    fn expand_leaves_unknown_tokens_verbatim() {
        let out = expand("echo {{other}}", &file("/tmp/a.txt"));
        assert_eq!(out, "echo {{other}}");
    }
}
