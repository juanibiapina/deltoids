//! Run helpers for custom commands: the background (no-terminal) path and
//! the foreground (suspend/restore) path.
//!
//! The focus CPU probe verifies foreground terminal sequencing and the
//! restored screen. Parsing, expansion, and routing live in
//! [`super::command`] and the shell.

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use super::command::shell_quote;
use super::terminal::{pop_key_flags, push_key_flags};
use super::{BrowseTerminal, buffered_backend};
use crossterm::cursor;
use crossterm::event::{
    DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;

/// Run `command` with `env` in the background without touching the
/// terminal.
///
/// stdin and stdout are null and stderr is captured, so the child can
/// never scribble on our alt screen (that would corrupt it / cause
/// flicker). Blocks the loop until the child exits, which is fine for
/// dispatch-and-return commands. A nonzero exit is an error that carries
/// the last nonempty line of stderr, or the exit code without one.
pub(super) fn run_background(command: &str, env: &[(&str, String)]) -> Result<(), String> {
    let output = Command::new("sh")
        .arg("-c")
        .arg(command)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("failed to run command: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let last_line = stderr.lines().map(str::trim).rfind(|line| !line.is_empty());
    Err(match (last_line, output.status.code()) {
        (Some(line), _) => line.to_string(),
        (None, Some(code)) => format!("exited with {code}"),
        (None, None) => "was stopped by a signal".to_string(),
    })
}

/// The shell line that opens `path` in `$EDITOR`. It runs through the
/// shell, so `EDITOR="code --wait"` works. With `$EDITOR` unset or
/// blank, an error: no other variable or fallback editor is read.
pub(super) fn editor_command(path: &Path) -> Result<String, String> {
    let editor = std::env::var("EDITOR").unwrap_or_default();
    if editor.trim().is_empty() {
        return Err("$EDITOR is not set: set it to open the message in an editor".to_string());
    }
    Ok(format!("{editor} {}", shell_quote(&path.to_string_lossy())))
}

/// Run an [`editor_command`] in the foreground. A non-zero exit is an
/// error.
pub(super) fn edit(terminal: &mut BrowseTerminal, command: &str) -> Result<(), String> {
    if run_foreground(terminal, command, &[])?.success() {
        Ok(())
    } else {
        Err("The editor exited with an error".to_string())
    }
}

/// Suspend the TUI, hand the terminal to `command` (inherited stdio), then
/// restore and force a full repaint. Returns the child's exit status.
///
/// The repaint recreates the `Terminal` rather than calling
/// `Terminal::clear()`: on this ratatui version `clear()` issues an
/// `ESC[6n` cursor query that busy-spins forever on macOS. A fresh
/// `Terminal` has empty buffers, so the next `draw` repaints every cell,
/// identical to the startup path.
pub(super) fn run_foreground(
    terminal: &mut BrowseTerminal,
    command: &str,
    env: &[(&str, String)],
) -> Result<ExitStatus, String> {
    leave_tui()?;
    let status = Command::new("sh")
        .arg("-c")
        .arg(command)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    enter_tui()?;
    // Recreate the terminal so the next draw repaints every cell without
    // the cursor-query hang of `Terminal::clear()`.
    *terminal = Terminal::new(buffered_backend())
        .map_err(|err| format!("failed to restore screen: {err}"))?;
    status.map_err(|err| format!("failed to run command: {err}"))
}

/// Leave the TUI: same teardown as `TerminalSession::drop`, in place.
fn leave_tui() -> Result<(), String> {
    pop_key_flags();
    disable_raw_mode().map_err(|err| format!("failed to disable raw mode: {err}"))?;
    execute!(
        io::stdout(),
        DisableFocusChange,
        DisableMouseCapture,
        LeaveAlternateScreen,
        cursor::Show
    )
    .map_err(|err| format!("failed to leave screen: {err}"))?;
    io::stdout()
        .flush()
        .map_err(|err| format!("failed to flush: {err}"))?;
    Ok(())
}

/// Re-enter the TUI: same setup as `TerminalSession::enter`.
fn enter_tui() -> Result<(), String> {
    enable_raw_mode().map_err(|err| format!("failed to enable raw mode: {err}"))?;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        cursor::Hide,
        EnableMouseCapture,
        EnableFocusChange
    )
    .map_err(|err| format!("failed to re-enter screen: {err}"))?;
    push_key_flags();
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::run_background;

    #[test]
    fn a_failing_command_reports_its_last_stderr_line() {
        let result = run_background("echo first >&2; echo boom >&2; echo >&2; exit 1", &[]);
        assert_eq!(result, Err("boom".to_string()));
    }

    #[test]
    fn a_failing_command_without_stderr_reports_its_exit_code() {
        assert_eq!(
            run_background("exit 3", &[]),
            Err("exited with 3".to_string())
        );
    }

    #[test]
    fn a_succeeding_command_is_ok_whatever_it_prints() {
        assert_eq!(run_background("echo note; echo warning >&2", &[]), Ok(()));
    }

    #[test]
    fn the_command_runs_with_its_environment() {
        let env = [("DELTOIDS_FILE", "/tmp/a b".to_string())];
        let result = run_background("echo \"$DELTOIDS_FILE\" >&2; exit 1", &env);
        assert_eq!(result, Err("/tmp/a b".to_string()));
    }
}
