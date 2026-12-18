//! Open a URL with the platform opener (`open` on macOS, `xdg-open`
//! elsewhere), as an argv with no shell. The TUI does not block on it.
//! A thread reaps the child, and its stdio goes to null.

use std::ffi::OsString;
use std::process::{Command, Stdio};

#[cfg(test)]
mod tests;

pub(super) struct Browser {
    program: OsString,
}

impl Browser {
    /// Open URLs with `program`.
    pub(super) fn with_program(program: OsString) -> Self {
        Self { program }
    }

    /// Start the opener on `url`. A thread waits for it, so it leaves
    /// no zombie process.
    pub(super) fn open(&self, url: &str) -> Result<(), String> {
        let mut child = Command::new(&self.program)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("Cannot start {}: {err}", self.program.display()))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

impl Default for Browser {
    fn default() -> Self {
        Self::with_program(OsString::from(opener(std::env::consts::OS)))
    }
}

/// The program that opens a URL on the system `os`, named as
/// `std::env::consts::OS` names it.
fn opener(os: &str) -> &'static str {
    if os == "macos" { "open" } else { "xdg-open" }
}
