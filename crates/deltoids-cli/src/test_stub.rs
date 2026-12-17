//! Programs for tests to run in place of real tools such as `but` and `gh`.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The checked-in launcher every stub links to. It sources the file
/// next to the path it ran as, with `.sh` appended.
const LAUNCHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/test_stub.sh");

/// A program at `path` that runs the shell `body` with its arguments.
/// The executable is a symlink to the checked-in launcher, so no test
/// executes a file it wrote (writing then executing races with forked
/// children on Linux: rust-lang/rust#114554).
#[cfg(unix)]
pub(crate) fn stub_program(path: &Path, body: &str) -> PathBuf {
    let mut body_path = OsString::from(path.as_os_str());
    body_path.push(".sh");
    std::fs::write(&body_path, body).unwrap();
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => panic!("remove {}: {err}", path.display()),
    }
    std::os::unix::fs::symlink(LAUNCHER, path).unwrap();
    path.to_path_buf()
}
