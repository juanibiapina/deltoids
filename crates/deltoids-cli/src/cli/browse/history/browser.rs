//! Open a URL with the platform opener (`open` on macOS, `xdg-open`
//! elsewhere), as an argv with no shell. The TUI does not block on it.
//!
//! A thread waits for the opener and sends its result, which
//! [`Opening::poll`] reads. Stdin and stdout go to null. Stderr goes to
//! a temp file, so a browser that the opener starts holds no pipe of
//! the TUI. On Unix the name of the file goes when the opener starts.
//! A failure shows with the lines of that stderr.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[cfg(test)]
mod tests;

pub(super) struct Browser {
    program: OsString,
}

/// An opener that started, and its result once it ends.
pub(super) struct Opening {
    receiver: Receiver<Result<(), String>>,
}

impl Browser {
    /// Open URLs with `program`.
    pub(super) fn with_program(program: OsString) -> Self {
        Self { program }
    }

    /// Start the opener on `url`. A thread waits for it, so it leaves
    /// no zombie process, and [`Opening::poll`] gives its result.
    pub(super) fn open(&self, url: &str) -> Result<Opening, String> {
        let program = self.program.display().to_string();
        let (mut stderr, path) = stderr_file()
            .map_err(|err| format!("Cannot start {program}: no file for its stderr: {err}"))?;
        let spawned = stderr.try_clone().and_then(|file| {
            Command::new(&self.program)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(file)
                .spawn()
        });
        // On Unix the open files keep the data. Elsewhere the remove
        // after the read takes the file.
        let _ = fs::remove_file(&path);
        let mut child = spawned.map_err(|err| format!("Cannot start {program}: {err}"))?;
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = match child.wait() {
                Ok(status) => exit_result(&program, status, &read_all(&mut stderr)),
                Err(err) => Err(format!("Cannot wait for {program}: {err}")),
            };
            drop(stderr);
            let _ = fs::remove_file(&path);
            let _ = sender.send(result);
        });
        Ok(Opening { receiver })
    }
}

impl Opening {
    /// `None` while the opener runs. Then `Ok` when it exited with
    /// success, or why it failed.
    pub(super) fn poll(&self) -> Option<Result<(), String>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Ok(())),
        }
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

/// `Ok` for an opener that exited with success. Else each non-empty
/// line of its stderr, or its exit status when stderr is empty.
fn exit_result(program: &str, status: ExitStatus, stderr: &str) -> Result<(), String> {
    if status.success() {
        return Ok(());
    }
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return Err(format!("{program} failed with {status}"));
    }
    Err(lines.join("\n"))
}

/// A new file in the temp folder for the stderr of an opener, and its
/// path.
fn stderr_file() -> std::io::Result<(File, PathBuf)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        "deltoids-opener-{}-{}.stderr",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::temp_dir().join(name);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    Ok((file, path))
}

/// The text of `file` from its start. Empty when the read fails.
fn read_all(file: &mut File) -> String {
    let mut bytes = Vec::new();
    if file.rewind().is_ok() {
        let _ = file.read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
