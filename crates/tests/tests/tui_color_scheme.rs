//! The TUI follows the terminal's light/dark switch (DEC mode 2031).
//!
//! The harness plays the terminal over a pty: it answers the color
//! queries (OSC 10/11), DA1, and the 2031 mode request, and sends the
//! 2031 change report only while the TUI has the mode enabled, as Herdr
//! does.
#![cfg(unix)]

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const DARK_ADDED_BG: &str = "48;2;0;40;0";
const LIGHT_ADDED_BG: &str = "48;2;208;255;208";
/// A foreground that GitHub, the light default syntax theme, gives the
/// fixture's code and Monokai Extended, the dark default, does not. Taken
/// from `deltoids pager` on the fixture diff with `mode = "light"` and
/// with `mode = "dark"`.
const LIGHT_SYNTAX_FG: &str = "38;2;167;29;93";
/// Titles of the help popup, the theme picker, and the discard dialog.
/// None of them may open: a color report read as keys would open them.
const POPUP_TITLES: [&str; 3] = ["─Help", "Syntax theme", "Discard changes"];
const HELP_TITLE: &str = "─Help";
const WAIT: Duration = Duration::from_secs(10);
const ROWS: u16 = 40;
const COLS: u16 = 120;

const ORIGINAL: &str = "fn greet(name: &str) -> String {\n    let greeting = \"hello\";\n    format!(\"{greeting}, {name}\")\n}\n";
const UPDATED: &str = "fn greet(name: &str) -> String {\n    let greeting = \"hi\";\n    format!(\"{greeting}, {name}\")\n}\n";

fn deltoids_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target")
        .join("debug")
        .join("deltoids")
}

/// Which queries the harness answers, as different terminals do.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Profile {
    /// Answers nothing.
    Silent,
    /// Answers DA1 only.
    Da1Only,
    /// Answers OSC 10/11 and DA1, not DECRQM.
    ColorsNoDecrqm,
    /// Answers DECRQM for 2031 with status 0 (mode not recognized).
    NoMode2031,
    /// Supports 2031, as Herdr and Ghostty do.
    #[default]
    Mode2031,
}

impl Profile {
    fn answers(self, query: Query) -> bool {
        match self {
            Profile::Silent => false,
            Profile::Da1Only => matches!(query, Query::DeviceAttributes),
            Profile::ColorsNoDecrqm => !matches!(query, Query::ReportingStatus),
            Profile::NoMode2031 | Profile::Mode2031 => true,
        }
    }
}

/// What the harness has seen of the TUI's output, and the colors it
/// answers with.
#[derive(Default)]
struct Screen {
    profile: Profile,
    /// Write each reply's ESC alone, then the rest 30 ms later.
    split_replies: bool,
    output: Vec<u8>,
    scanned: usize,
    light: bool,
    reporting: bool,
    background_answered_at: Option<usize>,
}

#[derive(Clone, Copy)]
enum Query {
    Foreground,
    Background,
    DeviceAttributes,
    ReportingStatus,
    EnableReporting,
    DisableReporting,
}

enum Scan {
    Incomplete,
    Skip(usize),
    Found(Query, usize),
}

const FIXED_QUERIES: [(&[u8], Query); 5] = [
    (b"\x1b[c", Query::DeviceAttributes),
    (b"\x1b[0c", Query::DeviceAttributes),
    (b"\x1b[?2031$p", Query::ReportingStatus),
    (b"\x1b[?2031h", Query::EnableReporting),
    (b"\x1b[?2031l", Query::DisableReporting),
];

const COLOR_QUERIES: [(&[u8], Query); 2] = [
    (b"\x1b]10;?", Query::Foreground),
    (b"\x1b]11;?", Query::Background),
];

/// Match a query at the start of `buf`, which starts with ESC.
fn scan(buf: &[u8]) -> Scan {
    for (pattern, query) in FIXED_QUERIES {
        if buf.starts_with(pattern) {
            return Scan::Found(query, pattern.len());
        }
        if pattern.starts_with(buf) {
            return Scan::Incomplete;
        }
    }
    for (prefix, query) in COLOR_QUERIES {
        if buf.starts_with(prefix) {
            return scan_terminator(&buf[prefix.len()..], query, prefix.len());
        }
        if prefix.starts_with(buf) {
            return Scan::Incomplete;
        }
    }
    Scan::Skip(1)
}

fn scan_terminator(rest: &[u8], query: Query, prefix_len: usize) -> Scan {
    if rest.is_empty() || rest == b"\x1b" {
        Scan::Incomplete
    } else if rest.starts_with(b"\x07") {
        Scan::Found(query, prefix_len + 1)
    } else if rest.starts_with(b"\x1b\\") {
        Scan::Found(query, prefix_len + 2)
    } else {
        Scan::Skip(1)
    }
}

impl Screen {
    /// Answer every complete query written since the last call.
    fn answer_queries(&mut self) -> Vec<Vec<u8>> {
        let mut replies = Vec::new();
        while let Some(esc) = self.output[self.scanned..].iter().position(|&b| b == 0x1b) {
            let start = self.scanned + esc;
            match scan(&self.output[start..]) {
                Scan::Incomplete => {
                    self.scanned = start;
                    return replies;
                }
                Scan::Skip(len) => self.scanned = start + len,
                Scan::Found(query, len) => {
                    self.scanned = start + len;
                    replies.push(self.answer(query));
                }
            }
        }
        self.scanned = self.output.len();
        replies
    }

    fn answer(&mut self, query: Query) -> Vec<u8> {
        if !self.profile.answers(query) {
            return Vec::new();
        }
        if self.profile == Profile::NoMode2031 && matches!(query, Query::ReportingStatus) {
            return b"\x1b[?2031;0$y".to_vec();
        }
        self.reply(query)
    }

    fn reply(&mut self, query: Query) -> Vec<u8> {
        match query {
            Query::Foreground => {
                let channel = if self.light { "1f1f" } else { "cccc" };
                format!("\x1b]10;rgb:{channel}/{channel}/{channel}\x1b\\").into_bytes()
            }
            Query::Background => {
                self.background_answered_at.get_or_insert(self.output.len());
                let rgb = if self.light {
                    "fafa/fafa/fafa"
                } else {
                    "1a1a/1b1b/2626"
                };
                format!("\x1b]11;rgb:{rgb}\x1b\\").into_bytes()
            }
            Query::DeviceAttributes => b"\x1b[?62;22c".to_vec(),
            Query::ReportingStatus => {
                let status = if self.reporting { 1 } else { 2 };
                format!("\x1b[?2031;{status}$y").into_bytes()
            }
            Query::EnableReporting => {
                self.reporting = true;
                Vec::new()
            }
            Query::DisableReporting => {
                self.reporting = false;
                Vec::new()
            }
        }
    }
}

/// `deltoids tui` on a pty, with the harness as its terminal.
struct Terminal {
    child: Child,
    master: Arc<Mutex<File>>,
    screen: Arc<Mutex<Screen>>,
    _dirs: Vec<tempfile::TempDir>,
}

fn open_pty() -> (OwnedFd, OwnedFd) {
    let mut master = 0;
    let mut slave = 0;
    let mut size = winsize(ROWS);
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    assert_eq!(rc, 0, "openpty failed");
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn winsize(rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows,
        ws_col: COLS,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(repo)
        .env("HOME", repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

/// A repository with one committed Rust file and an uncommitted edit that
/// removes one line and adds one.
fn fixture_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    std::fs::write(repo.path().join("greet.rs"), ORIGINAL).unwrap();
    git(repo.path(), &["add", "greet.rs"]);
    git(repo.path(), &["commit", "-q", "-m", "init"]);
    std::fs::write(repo.path().join("greet.rs"), UPDATED).unwrap();
    repo
}

fn config_home(config: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("deltoids")).unwrap();
    std::fs::write(home.path().join("deltoids").join("config.toml"), config).unwrap();
    home
}

fn spawn_tui(slave: &OwnedFd, repo: &Path, home: &Path) -> Child {
    let stdio = || Stdio::from(slave.try_clone().unwrap());
    let mut command = Command::new(deltoids_binary());
    command
        .arg("tui")
        .current_dir(repo)
        .env("TERM", "xterm-256color")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .stdin(stdio())
        .stdout(stdio())
        .stderr(stdio());
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn().unwrap()
}

/// Copy the TUI's output into `screen` and answer its queries.
fn pump(mut reader: File, screen: Arc<Mutex<Screen>>, master: Arc<Mutex<File>>) {
    let mut buf = [0u8; 8192];
    loop {
        let read = match reader.read(&mut buf) {
            Ok(0) => return,
            Ok(read) => read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        let (replies, split) = {
            let mut screen = screen.lock().unwrap();
            screen.output.extend_from_slice(&buf[..read]);
            (screen.answer_queries(), screen.split_replies)
        };
        for reply in replies {
            write_reply(&master, &reply, split);
        }
    }
}

/// Write one reply. A split reply arrives as its ESC, then the rest 30 ms
/// later, longer than any keyboard wait for a lone Escape.
fn write_reply(master: &Mutex<File>, reply: &[u8], split: bool) {
    if reply.is_empty() {
        return;
    }
    if split {
        let _ = master.lock().unwrap().write_all(&reply[..1]);
        thread::sleep(Duration::from_millis(30));
        let _ = master.lock().unwrap().write_all(&reply[1..]);
    } else {
        let _ = master.lock().unwrap().write_all(reply);
    }
}

impl Terminal {
    fn start(config: &str) -> Self {
        Self::start_as(config, Profile::Mode2031)
    }

    fn start_as(config: &str, profile: Profile) -> Self {
        let repo = fixture_repo();
        let home = config_home(config);
        let (master, slave) = open_pty();
        let child = spawn_tui(&slave, repo.path(), home.path());
        drop(slave);
        let master = File::from(master);
        let reader = master.try_clone().unwrap();
        let master = Arc::new(Mutex::new(master));
        let screen = Arc::new(Mutex::new(Screen {
            profile,
            ..Screen::default()
        }));
        let (pump_screen, pump_master) = (Arc::clone(&screen), Arc::clone(&master));
        thread::spawn(move || pump(reader, pump_screen, pump_master));
        Self {
            child,
            master,
            screen,
            _dirs: vec![repo, home],
        }
    }

    fn send(&self, bytes: &[u8]) {
        self.master.lock().unwrap().write_all(bytes).unwrap();
    }

    fn output_len(&self) -> usize {
        self.screen.lock().unwrap().output.len()
    }

    fn output_from(&self, from: usize) -> String {
        String::from_utf8_lossy(&self.screen.lock().unwrap().output[from..]).into_owned()
    }

    /// The offset of the first `needle` written at or after `from`, waiting
    /// up to [`WAIT`].
    fn wait_for(&self, from: usize, needle: &str) -> Option<usize> {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if let Some(at) = self.output_from(from).find(needle) {
                return Some(from + at);
            }
            thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// Switch the terminal's theme. The terminal reports the change only
    /// while the TUI has 2031 enabled. Returns the output offset at the
    /// switch.
    fn switch(&self, light: bool) -> usize {
        let (offset, reporting) = {
            let mut screen = self.screen.lock().unwrap();
            screen.light = light;
            (screen.output.len(), screen.reporting)
        };
        if reporting {
            let report: &[u8] = if light {
                b"\x1b[?997;2n"
            } else {
                b"\x1b[?997;1n"
            };
            self.send(report);
        }
        offset
    }

    /// Change the pty size by one row, so the TUI draws a whole frame.
    /// Returns the output offset before the resize.
    fn force_redraw(&self) -> usize {
        let offset = self.output_len();
        let master = self.master.lock().unwrap();
        let size = winsize(ROWS - 1);
        unsafe {
            libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size);
            libc::kill(-(self.child.id() as i32), libc::SIGWINCH);
        }
        offset
    }

    /// Wait for `needle` after `from`. On a timeout, force a redraw and
    /// fail with the backgrounds of the redrawn frame.
    fn expect(&self, from: usize, needle: &str, what: &str) -> usize {
        if let Some(at) = self.wait_for(from, needle) {
            return at;
        }
        let redraw = self.force_redraw();
        thread::sleep(Duration::from_secs(2));
        panic!(
            "{what}: no {needle:?} within {WAIT:?}. Backgrounds of the frame redrawn after a resize: {:?}",
            backgrounds(&self.output_from(redraw))
        );
    }

    /// Wait until the TUI has written nothing for `quiet`.
    fn wait_quiet(&self, quiet: Duration) {
        let mut len = self.output_len();
        let mut since = Instant::now();
        while since.elapsed() < quiet {
            thread::sleep(Duration::from_millis(1));
            let now = self.output_len();
            if now != len {
                len = now;
                since = Instant::now();
            }
        }
    }

    /// Send `bytes` and return the time until the TUI writes output.
    fn time_redraw(&self, bytes: &[u8]) -> Duration {
        let before = self.output_len();
        let start = Instant::now();
        self.send(bytes);
        while self.output_len() == before {
            assert!(start.elapsed() < WAIT, "no redraw after {bytes:?}");
            thread::sleep(Duration::from_millis(1));
        }
        start.elapsed()
    }

    /// Open the help popup and return the offset after its title.
    fn open_help(&self) -> usize {
        self.wait_quiet(Duration::from_millis(100));
        let from = self.output_len();
        self.send(b"?");
        let at = self.expect(from, HELP_TITLE, "help popup");
        self.wait_quiet(Duration::from_millis(100));
        at
    }

    fn assert_running(&mut self) {
        assert!(
            self.child.try_wait().unwrap().is_none(),
            "deltoids exited: a key or reply was read as Escape"
        );
    }

    fn quit(&mut self) {
        self.send(b"q");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert_eq!(status.code(), Some(0), "deltoids exited with {status}");
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("deltoids did not exit within 5s of `q`");
    }

    fn assert_no_popup(&self, from: usize) {
        let output = self.output_from(from);
        for title in POPUP_TITLES {
            assert!(
                !output.contains(title),
                "{title:?} opened: a color report arrived as keys"
            );
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Every distinct `48;2;r;g;b` background in `output`.
fn backgrounds(output: &str) -> BTreeSet<String> {
    output
        .split("48;2;")
        .skip(1)
        .map(|rest| {
            let rgb: Vec<&str> = rest.split([';', 'm']).take(3).collect();
            format!("48;2;{}", rgb.join(";"))
        })
        .collect()
}

#[test]
fn auto_mode_follows_the_terminal_theme() {
    let mut terminal = Terminal::start("");
    let dark = terminal.expect(0, DARK_ADDED_BG, "first dark frame");
    let answered = terminal.screen.lock().unwrap().background_answered_at;
    assert!(
        answered.is_some_and(|at| at < dark),
        "the dark frame came before the background query was answered"
    );

    let to_light = terminal.switch(true);
    terminal.expect(to_light, LIGHT_ADDED_BG, "light palette after the switch");
    terminal.expect(
        to_light,
        LIGHT_SYNTAX_FG,
        "light syntax theme after the switch",
    );

    let to_dark = terminal.switch(false);
    terminal.expect(to_dark, DARK_ADDED_BG, "dark palette after switching back");

    terminal.assert_no_popup(to_light);
    terminal.quit();
}

#[test]
fn explicit_mode_ignores_the_terminal_theme() {
    let mut terminal = Terminal::start("[theme]\nmode = \"dark\"\n");
    terminal.expect(0, DARK_ADDED_BG, "first dark frame");
    assert!(
        !terminal.output_from(0).contains("\x1b[?2031h"),
        "explicit mode enabled 2031"
    );

    let to_light = terminal.switch(true);
    thread::sleep(Duration::from_secs(1));
    let redraw = terminal.force_redraw();
    terminal.expect(redraw, DARK_ADDED_BG, "dark frame after the redraw");
    assert!(
        !terminal.output_from(to_light).contains(LIGHT_ADDED_BG),
        "explicit dark mode followed the terminal to light"
    );
    terminal.quit();
}

#[test]
fn subprocess_command_hands_off_color_reports() {
    let mut terminal = Terminal::start(
        "[[commands]]\nkey = \"x\"\ncommand = \"printf CHILD-RAN\"\nsubprocess = true\n",
    );
    let dark = terminal.expect(0, DARK_ADDED_BG, "first dark frame");
    terminal.send(b"x");
    let child_ran = terminal.expect(dark, "CHILD-RAN", "subprocess output");
    let before_child = terminal.output_from(0)[..child_ran].to_string();
    let enabled = before_child.rfind("\x1b[?2031h");
    let disabled = before_child.rfind("\x1b[?2031l");
    assert!(
        disabled.is_some() && disabled > enabled,
        "the TUI did not turn 2031 off before the child ran"
    );
    terminal.expect(child_ran, "\x1b[?2031h", "2031 re-enabled after the child");

    let to_light = terminal.switch(true);
    terminal.expect(to_light, LIGHT_ADDED_BG, "light palette after the child");
    terminal.quit();
}

/// Escape and `?` both close the help popup. Time how long each takes
/// to redraw, five rounds each.
fn time_help_closes(terminal: &Terminal) -> (Vec<Duration>, Vec<Duration>) {
    let (mut escapes, mut questions) = (Vec::new(), Vec::new());
    for _ in 0..5 {
        terminal.open_help();
        escapes.push(terminal.time_redraw(b"\x1b"));
        terminal.open_help();
        questions.push(terminal.time_redraw(b"?"));
    }
    (escapes, questions)
}

/// Escape closes the help popup as fast as `?` does, and no Escape waits
/// for a color reply the terminal never sends.
fn escape_is_immediate(profile: Profile) {
    let mut terminal = Terminal::start_as("", profile);
    terminal.expect(0, DARK_ADDED_BG, "first frame");
    // The sidebar redraws on its own shortly after the first frame.
    terminal.wait_quiet(Duration::from_millis(500));
    let (escapes, questions) = time_help_closes(&terminal);
    let slowest = *escapes.iter().max().unwrap();
    let gap = escapes
        .iter()
        .min()
        .unwrap()
        .saturating_sub(*questions.iter().min().unwrap());
    eprintln!("{profile:?}: Escape {escapes:?}, `?` {questions:?}, gap {gap:?}");
    terminal.assert_running();
    if matches!(profile, Profile::Silent | Profile::Da1Only) {
        assert!(
            !terminal.output_from(0).contains("\x1b[?2031$p"),
            "{profile:?}: probed 2031 on a terminal that did not answer the color query"
        );
    }
    assert!(
        slowest < Duration::from_millis(250),
        "{profile:?}: slowest Escape took {slowest:?}"
    );
    assert!(
        gap < Duration::from_millis(10),
        "{profile:?}: Escape is {gap:?} slower than `?`"
    );
    terminal.quit();
}

#[test]
fn escape_is_immediate_on_silent() {
    escape_is_immediate(Profile::Silent);
}

#[test]
fn escape_is_immediate_on_da1_only() {
    escape_is_immediate(Profile::Da1Only);
}

#[test]
fn escape_is_immediate_on_colors_no_decrqm() {
    escape_is_immediate(Profile::ColorsNoDecrqm);
}

#[test]
fn escape_is_immediate_on_no_mode_2031() {
    escape_is_immediate(Profile::NoMode2031);
}

#[test]
fn escape_is_immediate_on_mode_2031() {
    escape_is_immediate(Profile::Mode2031);
}

/// A reply split right after its ESC stays a reply. Escape quits the TUI,
/// so a reply ESC read as a key ends it.
#[test]
fn split_color_replies_stay_replies() {
    let mut terminal = Terminal::start("");
    terminal.expect(0, DARK_ADDED_BG, "first dark frame");
    let enabled = terminal.expect(0, "\x1b[?2031h", "2031 enabled");
    // colorsaurus rejects split replies at startup; split only the TUI's.
    terminal.wait_quiet(Duration::from_millis(300));
    terminal.screen.lock().unwrap().split_replies = true;

    let to_light = terminal.switch(true);
    terminal.expect(to_light, LIGHT_ADDED_BG, "light palette after the switch");
    let to_dark = terminal.switch(false);
    terminal.expect(to_dark, DARK_ADDED_BG, "dark palette after switching back");

    terminal.assert_no_popup(enabled);
    terminal.assert_running();
    terminal.quit();
}
