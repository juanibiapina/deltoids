//! Shell tests: global key handling, routing to the mode, divider drag,
//! sidebar resize, and reload timing. Driven against the [`Mode`]
//! interface via a recording mock, so they describe shell behaviour
//! independent of `FilesMode`.

use crate::cli::browse::watch::ChangeReceiver;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use deltoids::{ColorMode, Theme};

use super::mode::{CommandTarget, CustomRun};
use super::*;

#[derive(Default)]
struct Recorder {
    keys: Vec<KeyCode>,
    mouse: usize,
    reloads: usize,
    read_failures: usize,
    stable_reads: usize,
    watch_failures: usize,
    reserve_actions: bool,
    refresh_requested: bool,
    /// The state that `change_state` reports for the repository.
    repo_state: Option<u64>,
    /// The `scan_tree` argument of each `change_state` call.
    scans: Vec<bool>,
}

struct RecordingMode {
    rec: Rc<RefCell<Recorder>>,
    target: Option<CommandTarget>,
    /// Stands in for a mode with an open text editor.
    capturing: bool,
    /// Stands in for a mode with nothing left for `Esc` to back out of.
    esc_at_top: bool,
}

impl RecordingMode {
    fn new() -> (Self, Rc<RefCell<Recorder>>) {
        let rec = Rc::new(RefCell::new(Recorder::default()));
        (
            Self {
                rec: rec.clone(),
                target: None,
                capturing: false,
                esc_at_top: false,
            },
            rec,
        )
    }
}

impl Mode for RecordingMode {
    fn build(&mut self, _theme: &Theme, _diff_width: usize) {}

    fn draw(
        &mut self,
        _frame: &mut ratatui::Frame<'_>,
        _left: Rect,
        _right: Rect,
        _theme: &Theme,
        _budget: DrawBudget,
    ) {
    }

    fn handle_key(&mut self, key: KeyCode, _height: usize) -> AppCommand {
        self.rec.borrow_mut().keys.push(key);
        if key == KeyCode::Esc && self.esc_at_top {
            return AppCommand::EscapeAtTop;
        }
        AppCommand::Continue
    }

    fn captures_text_input(&self) -> bool {
        self.capturing
    }

    fn reserves_key(&self, key: KeyCode) -> bool {
        self.rec.borrow().reserve_actions && matches!(key, KeyCode::Char(' ' | 'd' | 'a'))
    }

    fn take_refresh_request(&mut self) -> bool {
        std::mem::take(&mut self.rec.borrow_mut().refresh_requested)
    }

    fn handle_mouse(&mut self, _mouse: MouseEvent, _height: usize) -> AppCommand {
        self.rec.borrow_mut().mouse += 1;
        AppCommand::Continue
    }

    fn watch(&mut self) -> Result<Option<ChangeReceiver>, String> {
        let mut rec = self.rec.borrow_mut();
        if rec.watch_failures > 0 {
            rec.watch_failures -= 1;
            return Err("watch installation failed".into());
        }
        Ok(None)
    }

    fn should_reload(&self, _paths: &[PathBuf]) -> bool {
        true
    }

    fn retry_reload(&self) -> bool {
        false
    }

    fn reload(&mut self, _viewport: Viewport, _theme: &Theme) -> Result<bool, String> {
        let mut rec = self.rec.borrow_mut();
        rec.reloads += 1;
        if rec.read_failures > 0 {
            rec.read_failures -= 1;
            return Err("read lost a race".into());
        }
        if rec.stable_reads > 0 {
            rec.stable_reads -= 1;
            return Ok(false);
        }
        Ok(true)
    }

    fn command_target(&self) -> Option<CommandTarget> {
        self.target.clone()
    }

    fn change_state(&self, scan_tree: bool) -> Option<u64> {
        let mut rec = self.rec.borrow_mut();
        rec.scans.push(scan_tree);
        rec.repo_state
    }
}

#[path = "tests/focus.rs"]
mod focus;

type Rec = Rc<RefCell<Recorder>>;

fn one_mode() -> (RecordingMode, Rec) {
    RecordingMode::new()
}

fn shell() -> Shell {
    let mut s = Shell::new(Preference::seeded(200), 200, "TokyoNight".to_string());
    // Skip the startup loading frame.
    s.built = true;
    s
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn mouse(kind: MouseEventKind, col: u16, row: u16) -> MouseEvent {
    MouseEvent::new(kind, col, row, KeyModifiers::NONE)
}

#[test]
fn completed_action_refreshes_the_active_mode_immediately() {
    let (mut mode, files) = one_mode();
    let mut s = shell();
    files.borrow_mut().refresh_requested = true;
    let start = Instant::now();
    s.poll_background(&mut mode);
    s.reload_if_due(&mut mode, Viewport::default(), &Theme::default())
        .unwrap();
    assert_eq!(
        files.borrow().reloads,
        1,
        "completed action was not refreshed after {:?}; scheduled timeout={:?}",
        start.elapsed(),
        s.poll_timeout()
    );
}

#[test]
fn reserved_mode_actions_beat_custom_commands() {
    let (mut mode, files) = one_mode();
    let mut s = shell();
    s.commands = vec![
        custom_command('a', "touch unwanted", false),
        custom_command('d', "touch unwanted", false),
    ];
    files.borrow_mut().reserve_actions = true;
    for key in ['a', 'd'] {
        assert_eq!(
            s.handle_key(&mut mode, KeyCode::Char(key), 20),
            AppCommand::Continue
        );
    }
    assert_eq!(
        files.borrow().keys,
        vec![KeyCode::Char('a'), KeyCode::Char('d')]
    );
}

#[test]
fn modal_input_blocks_divider_drags() {
    let mut s = shell();
    let (mut mode, _) = RecordingMode::new();
    mode.capturing = true;
    s.left_rect = Rect::new(0, 0, 50, 20);
    s.handle_mouse(
        &mut mode,
        mouse(MouseEventKind::Down(MouseButton::Left), 49, 3),
        20,
    );
    assert!(!s.dragging_divider);
}

#[test]
fn q_quits() {
    let (mut mode, _) = one_mode();
    let mut s = shell();
    assert_eq!(
        s.handle_key(&mut mode, KeyCode::Char('q'), 4),
        AppCommand::Quit
    );
}

#[test]
fn esc_with_nothing_to_back_out_of_quits() {
    let (mut mode, files_rec) = one_mode();
    mode.esc_at_top = true;
    let mut s = shell();
    assert_eq!(s.handle_key(&mut mode, KeyCode::Esc, 4), AppCommand::Quit);
    assert_eq!(files_rec.borrow().keys, vec![KeyCode::Esc]);
}

#[test]
fn esc_with_nothing_to_back_out_of_continues_when_quit_on_esc_is_off() {
    let (mut mode, files_rec) = one_mode();
    mode.esc_at_top = true;
    let mut s = shell();
    s.quit_on_esc = false;
    assert_eq!(
        s.handle_key(&mut mode, KeyCode::Esc, 4),
        AppCommand::Continue
    );
    assert_eq!(files_rec.borrow().keys, vec![KeyCode::Esc]);
}

#[test]
fn esc_that_backs_out_of_something_continues() {
    let (mut mode, files_rec) = one_mode();
    let mut s = shell();
    assert_eq!(
        s.handle_key(&mut mode, KeyCode::Esc, 4),
        AppCommand::Continue
    );
    assert_eq!(files_rec.borrow().keys, vec![KeyCode::Esc]);
}

#[test]
fn draw_budget_follows_input_idle() {
    let mut s = shell();
    // Seeded idle: the first frame draws in full.
    assert_eq!(s.take_draw_budget(), DrawBudget::Full);

    // A non-empty burst (active navigation) makes the next frame Fast and
    // shortens the poll so the settled frame lands quickly.
    s.note_input(false);
    assert_eq!(s.take_draw_budget(), DrawBudget::Fast);
    assert_eq!(s.poll_timeout(), SETTLE_TIMEOUT);

    // An empty burst (settled) returns to Full and the idle poll timeout.
    s.note_input(true);
    assert_eq!(s.take_draw_budget(), DrawBudget::Full);
    assert_eq!(s.poll_timeout(), POLL_TIMEOUT);
}

#[test]
fn question_mark_toggles_help_and_help_swallows_keys() {
    let (mut mode, files_rec) = one_mode();
    mode.esc_at_top = true;
    let mut s = shell();
    s.handle_key(&mut mode, KeyCode::Char('?'), 4);
    assert!(s.help.is_some());

    // While help is up, Esc closes the popup and does not reach the
    // active mode.
    let cmd = s.handle_key(&mut mode, KeyCode::Esc, 4);
    assert_eq!(cmd, AppCommand::Continue);
    assert!(s.help.is_none());
    assert!(files_rec.borrow().keys.is_empty());
}

#[test]
fn t_opens_theme_picker_and_picking_applies_and_closes() {
    let (mut mode, files_rec) = one_mode();
    let mut s = shell();
    // `t` opens the modal picker; the key does not reach the active mode.
    s.handle_key(&mut mode, KeyCode::Char('t'), 4);
    assert!(s.theme_picker.is_some());
    assert!(files_rec.borrow().keys.is_empty());

    // Navigation is swallowed by the modal picker.
    let cmd = s.handle_key(&mut mode, KeyCode::Char('j'), 4);
    assert_eq!(cmd, AppCommand::Continue);
    assert!(files_rec.borrow().keys.is_empty());

    // Enter applies the cursor theme, bubbles SetSyntaxTheme, and closes.
    let cmd = s.handle_key(&mut mode, KeyCode::Enter, 4);
    match cmd {
        AppCommand::SetSyntaxTheme(name) => {
            assert_eq!(name, s.syntax_theme);
        }
        other => panic!("expected SetSyntaxTheme, got {other:?}"),
    }
    assert!(s.theme_picker.is_none());
}

#[test]
fn a_new_theme_draws_in_full_and_the_picker_opens_on_its_syntax_theme() {
    let (mut mode, _) = one_mode();
    let mut s = shell();
    s.note_input(false);
    let mut theme = Theme::default();

    s.set_theme(&mut theme, Theme::for_mode(ColorMode::Light));

    assert_eq!(theme, Theme::for_mode(ColorMode::Light));
    assert_eq!(s.take_draw_budget(), DrawBudget::Full);
    s.handle_key(&mut mode, KeyCode::Char('t'), 4);
    assert_eq!(
        s.handle_key(&mut mode, KeyCode::Enter, 4),
        AppCommand::SetSyntaxTheme("GitHub")
    );
}

#[test]
fn esc_closes_theme_picker_without_applying() {
    let (mut mode, _) = one_mode();
    mode.esc_at_top = true;
    let mut s = shell();
    s.handle_key(&mut mode, KeyCode::Char('t'), 4);
    assert!(s.theme_picker.is_some());
    let before = s.syntax_theme.clone();
    let cmd = s.handle_key(&mut mode, KeyCode::Esc, 4);
    assert_eq!(cmd, AppCommand::Continue);
    assert!(s.theme_picker.is_none());
    assert_eq!(s.syntax_theme, before, "Esc must not change the theme");
}

#[test]
fn q_quits_even_with_the_help_popup_open() {
    let (mut mode, _) = one_mode();
    let mut s = shell();
    s.handle_key(&mut mode, KeyCode::Char('?'), 4);
    assert!(s.help.is_some());
    assert_eq!(
        s.handle_key(&mut mode, KeyCode::Char('q'), 4),
        AppCommand::Quit
    );
}

#[test]
fn brackets_route_to_the_mode() {
    let (mut mode, rec) = one_mode();
    let mut s = shell();
    s.handle_key(&mut mode, KeyCode::Char(']'), 4);
    s.handle_key(&mut mode, KeyCode::Char('['), 4);
    assert_eq!(
        rec.borrow().keys,
        vec![KeyCode::Char(']'), KeyCode::Char('[')]
    );
}

#[test]
fn resize_keys_change_sidebar_width() {
    let (mut mode, _) = one_mode();
    let mut s = shell();
    let initial = s.sidebar_pref.effective(200);
    s.handle_key(&mut mode, KeyCode::Char('>'), 4);
    assert!(s.sidebar_pref.effective(200) > initial);
    s.handle_key(&mut mode, KeyCode::Char('<'), 4);
    assert_eq!(s.sidebar_pref.effective(200), initial);
}

#[test]
fn divider_drag_resizes_and_release_ends() {
    let (mut mode, files_rec) = one_mode();
    let mut s = shell();
    s.left_rect = Rect::new(0, 0, 38, 20); // divider at cols 37 / 38
    assert!(s.is_on_divider(37));
    assert!(s.is_on_divider(38));
    assert!(!s.is_on_divider(5));

    s.handle_mouse(
        &mut mode,
        mouse(MouseEventKind::Down(MouseButton::Left), 37, 5),
        18,
    );
    assert!(s.dragging_divider);
    // The mode never saw the divider press.
    assert_eq!(files_rec.borrow().mouse, 0);

    s.handle_mouse(
        &mut mode,
        mouse(MouseEventKind::Drag(MouseButton::Left), 50, 5),
        18,
    );
    assert_eq!(s.sidebar_pref.effective(200), 51);

    s.handle_mouse(
        &mut mode,
        mouse(MouseEventKind::Up(MouseButton::Left), 50, 5),
        18,
    );
    assert!(!s.dragging_divider);
}

#[test]
fn non_divider_mouse_routes_to_active_mode() {
    let (mut mode, files_rec) = one_mode();
    let mut s = shell();
    s.left_rect = Rect::new(0, 0, 38, 20);
    s.handle_mouse(&mut mode, mouse(MouseEventKind::ScrollDown, 50, 5), 18);
    assert_eq!(files_rec.borrow().mouse, 1);
}

#[test]
fn apply_events_coalesces_repeated_resize_keys() {
    let (mut mode, _) = one_mode();
    let mut s = shell();
    let vp = Viewport::default();
    let initial = s.sidebar_pref.effective(200);
    let burst = vec![
        Event::Key(key(KeyCode::Char('>'))),
        Event::Key(key(KeyCode::Char('>'))),
        Event::Key(key(KeyCode::Char('>'))),
        Event::Key(key(KeyCode::Char('>'))),
    ];
    s.apply_events(&mut mode, burst, vp).unwrap();
    // One step per burst, not one per repeat.
    assert_eq!(s.sidebar_pref.effective(200), initial + 4);
}

#[test]
fn loading_frame_shows_sidebar_title_and_message() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::{Constraint, Direction, Layout};

    let theme = Theme::default();
    let mut term = Terminal::new(TestBackend::new(60, 10)).unwrap();
    term.draw(|f| {
        let area = f.area();
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(28), Constraint::Min(10)])
            .split(area);
        draw_loading(f, cols[0], cols[1], &theme);
    })
    .unwrap();
    let text: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(
        text.contains("Loading"),
        "loading message missing: {text:?}"
    );
    assert!(
        text.starts_with(" Loading "),
        "sidebar title missing: {text:?}"
    );
}

fn target(path: &str, line: Option<usize>) -> CommandTarget {
    CommandTarget {
        path: PathBuf::from(path),
        line,
        commit: None,
    }
}

#[test]
fn custom_key_expands_the_line_under_the_cursor() {
    let (mut mode, _) = RecordingMode::new();
    mode.target = Some(target("/tmp/a.txt", Some(12)));
    let mut s = shell();
    s.commands = vec![custom_command('e', "nvim +{{line}} {{filename}}", true)];

    let cmd = s.handle_key(&mut mode, KeyCode::Char('e'), 4);
    assert_eq!(
        cmd,
        AppCommand::Run(CustomRun {
            command: "nvim +12 '/tmp/a.txt'".to_string(),
            env: vec![
                ("DELTOIDS_FILE", "/tmp/a.txt".to_string()),
                ("DELTOIDS_LINE", "12".to_string()),
            ],
            subprocess: true,
        })
    );
}

fn custom_command(key: char, command: &str, subprocess: bool) -> CustomCommand {
    CustomCommand {
        key,
        command: command.to_string(),
        subprocess,
        description: String::new(),
    }
}

#[test]
fn custom_key_with_a_target_returns_run() {
    let (mut mode, files_rec) = RecordingMode::new();
    mode.target = Some(target("/tmp/a.txt", None));
    let mut s = shell();
    s.commands = vec![custom_command('e', "nvim {{filename}}", false)];

    let cmd = s.handle_key(&mut mode, KeyCode::Char('e'), 4);
    assert_eq!(
        cmd,
        AppCommand::Run(CustomRun {
            command: "nvim '/tmp/a.txt'".to_string(),
            env: vec![("DELTOIDS_FILE", "/tmp/a.txt".to_string())],
            subprocess: false,
        })
    );
    // The key never reached the mode's own handler.
    assert!(files_rec.borrow().keys.is_empty());
}

#[test]
fn custom_key_preserves_subprocess_flag() {
    let (mut mode, _) = RecordingMode::new();
    mode.target = Some(target("/tmp/a.txt", None));
    let mut s = shell();
    s.commands = vec![custom_command('E', "nvim {{filename}}", true)];

    let cmd = s.handle_key(&mut mode, KeyCode::Char('E'), 4);
    assert_eq!(
        cmd,
        AppCommand::Run(CustomRun {
            command: "nvim '/tmp/a.txt'".to_string(),
            env: vec![("DELTOIDS_FILE", "/tmp/a.txt".to_string())],
            subprocess: true,
        })
    );
}

#[test]
fn custom_key_with_no_selection_is_noop() {
    // The default mock mode has no selected path.
    let (mut mode, files_rec) = one_mode();
    let mut s = shell();
    s.commands = vec![custom_command('e', "nvim {{filename}}", false)];

    let cmd = s.handle_key(&mut mode, KeyCode::Char('e'), 4);
    assert_eq!(cmd, AppCommand::Continue);
    // Silent no-op: the key is consumed, not routed to the mode.
    assert!(files_rec.borrow().keys.is_empty());
}

#[test]
fn unconfigured_key_routes_to_mode() {
    let (mut mode, files_rec) = one_mode();
    let mut s = shell();
    s.commands = vec![custom_command('e', "nvim {{filename}}", false)];
    s.handle_key(&mut mode, KeyCode::Char('x'), 4);
    assert_eq!(files_rec.borrow().keys, vec![KeyCode::Char('x')]);
}

#[test]
fn global_builtins_beat_colliding_custom_binding() {
    let (mut mode, _) = RecordingMode::new();
    mode.target = Some(target("/tmp/a.txt", None));
    let mut s = shell();
    // Bind the same keys as the `q` quit and `>` resize globals.
    s.commands = vec![
        custom_command('q', "echo q", false),
        custom_command('>', "echo widen", false),
    ];
    // `q` still quits.
    assert_eq!(
        s.handle_key(&mut mode, KeyCode::Char('q'), 4),
        AppCommand::Quit
    );
    // `>` still widens the sidebar, does not run the custom command.
    let initial = s.sidebar_pref.effective(200);
    let cmd = s.handle_key(&mut mode, KeyCode::Char('>'), 4);
    assert_eq!(cmd, AppCommand::Continue);
    assert!(s.sidebar_pref.effective(200) > initial);
}

#[test]
fn apply_events_quit_short_circuits() {
    let (mut mode, files_rec) = one_mode();
    let mut s = shell();
    let vp = Viewport::default();
    let burst = vec![
        Event::Key(key(KeyCode::Char('j'))),
        Event::Key(key(KeyCode::Char('q'))),
        Event::Key(key(KeyCode::Char('j'))),
    ];
    assert_eq!(
        s.apply_events(&mut mode, burst, vp).unwrap(),
        AppCommand::Quit
    );
    // Only the first j reached the mode.
    assert_eq!(files_rec.borrow().keys, vec![KeyCode::Char('j')]);
}

#[test]
fn capturing_mode_receives_every_key_including_globals() {
    let (mut mode, files_rec) = RecordingMode::new();
    mode.target = Some(target("/tmp/a.txt", None));
    mode.capturing = true;
    let mut s = shell();
    // A custom binding that would otherwise shadow the mode's own keys.
    s.commands = vec![custom_command('e', "nvim {{filename}}", false)];

    for code in [
        KeyCode::Char('q'),
        KeyCode::Char('?'),
        KeyCode::Char('<'),
        KeyCode::Char('>'),
        KeyCode::Char('e'),
        KeyCode::Esc,
    ] {
        assert_eq!(
            s.handle_key(&mut mode, code, 4),
            AppCommand::Continue,
            "{code:?} must not act as a global while a mode captures input"
        );
    }

    assert_eq!(files_rec.borrow().keys.len(), 6);
    assert!(s.help.is_none(), "the help popup never opened");
}

#[test]
fn idle_mode_does_not_reload_and_rescan_work_is_consumed_once() {
    let (mut mode, files) = one_mode();
    let mut shell = shell();
    shell.armed = true;
    let theme = Theme::default();
    let viewport = Viewport::default();
    for _ in 0..1000 {
        shell.drain_watchers(&mut mode);
        shell.reload_if_due(&mut mode, viewport, &theme).unwrap();
    }
    assert_eq!(files.borrow().reloads, 0);

    let dir = tempfile::tempdir().unwrap();
    crate::test_git::TestRepo::init(dir.path());
    let repo = deltoids::git::Repo::discover_at(dir.path()).unwrap();
    let watcher = watch::ChangeWatcher::start(&repo, None).unwrap().unwrap();
    let receiver = watcher.receiver();
    receiver.request_rescan();
    shell.receiver = Some(receiver);
    shell.drain_watchers(&mut mode);
    shell.dirty_since = Some(Instant::now() - DEBOUNCE_DELAY);
    shell.reload_if_due(&mut mode, viewport, &theme).unwrap();
    shell.drain_watchers(&mut mode);
    shell.reload_if_due(&mut mode, viewport, &theme).unwrap();
    assert_eq!(files.borrow().reloads, 1);
}

#[test]
fn transient_read_retries_without_another_event_and_stops_after_success() {
    let (mut mode, files) = one_mode();
    files.borrow_mut().read_failures = 1;
    let mut shell = shell();
    shell.dirty_since = Some(Instant::now() - DEBOUNCE_DELAY);
    let theme = Theme::default();
    let viewport = Viewport::default();
    shell.reload_if_due(&mut mode, viewport, &theme).unwrap();
    assert!(shell.reload_error.is_some());
    shell.reload_retry_at = Some(Instant::now());
    shell.reload_if_due(&mut mode, viewport, &theme).unwrap();
    assert!(shell.reload_error.is_none());
    assert!(shell.reload_retry_at.is_none());
    shell.reload_if_due(&mut mode, viewport, &theme).unwrap();
    assert_eq!(files.borrow().reloads, 2);
}

#[test]
fn watcher_failure_is_visible_and_installation_retries_without_scanning() {
    let (mut mode, files) = one_mode();
    files.borrow_mut().watch_failures = 1;
    let mut shell = shell();
    shell.arm(&mut mode);
    assert!(shell.watch_error.is_some());
    assert!(!shell.poll_timeout().is_zero());
    shell.watch_retry_at = Some(Instant::now());
    shell.drain_watchers(&mut mode);
    assert!(shell.watch_error.is_none());
    assert!(shell.armed);
    assert_eq!(files.borrow().reloads, 0);
}

/// A shell with a running watcher on a repository that tracks `a.txt`,
/// kept in the returned directory.
fn watched_shell() -> (Shell, watch::ChangeWatcher, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let test_repo = crate::test_git::TestRepo::init(dir.path());
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    test_repo.stage_all();
    test_repo.commit("first");
    let repo = deltoids::git::Repo::discover_at(dir.path()).unwrap();
    let watcher = watch::ChangeWatcher::start(&repo, None).unwrap().unwrap();
    let mut shell = shell();
    shell.armed = true;
    shell.receiver = Some(watcher.receiver());
    (shell, watcher, dir)
}

#[test]
fn the_refresh_check_scans_the_tree_only_while_no_watcher_runs() {
    let (mut mode, files) = one_mode();
    shell().change_state(&mut mode);
    let (mut watched, _watcher, _dir) = watched_shell();
    watched.change_state(&mut mode);
    assert_eq!(files.borrow().scans, vec![true, false]);
}

#[test]
fn two_refresh_checks_of_a_quiet_repo_give_the_same_state() {
    let (mut mode, files) = one_mode();
    files.borrow_mut().repo_state = Some(7);
    let (mut shell, _watcher, _dir) = watched_shell();
    let first = shell.change_state(&mut mode);
    assert_eq!(shell.change_state(&mut mode), first);
    assert_eq!(files.borrow().reloads, 0);
}

/// On Linux, the backend drops its callback on its own thread after the
/// watcher drops, so the error can arrive after a check.
#[test]
fn a_watcher_error_taken_by_the_refresh_check_shows_on_screen() {
    let (mut mode, _) = one_mode();
    let (mut shell, watcher, _dir) = watched_shell();
    shell.take_draw_budget();
    drop(watcher);
    let deadline = Instant::now() + Duration::from_secs(3);
    shell.change_state(&mut mode);
    while shell.watch_error.is_none() {
        assert!(Instant::now() < deadline, "the watcher error was not seen");
        std::thread::sleep(Duration::from_millis(10));
        shell.change_state(&mut mode);
    }
    assert!(shell.needs_redraw());
}

#[test]
fn a_watcher_event_queued_without_focus_changes_the_refresh_state_and_reloads_nothing() {
    let (mut mode, files) = one_mode();
    let (mut shell, _watcher, dir) = watched_shell();
    shell.focused = Some(false);
    for (name, text) in [("a.txt", "two\n"), ("new.txt", "new\n")] {
        let before = shell.change_state(&mut mode);
        std::fs::write(dir.path().join(name), text).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while shell.change_state(&mut mode) == before {
            assert!(Instant::now() < deadline, "{name} was not seen");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert_eq!(files.borrow().reloads, 0);
}

/// A shell whose refresh timer is due on every tick.
fn timed_shell() -> Shell {
    let mut shell = shell();
    shell.refresh_timer = Some(refresh::RefreshTimer::new(Duration::ZERO));
    shell.take_draw_budget();
    shell
}

/// One pass of the loop for the timer: a tick, then a reload when due.
fn tick(shell: &mut Shell, mode: &mut RecordingMode) {
    shell.tick_refresh(mode);
    shell
        .reload_if_due(mode, Viewport::default(), &Theme::default())
        .unwrap();
}

#[test]
fn a_timer_tick_on_a_changed_repo_reloads_and_draws_one_frame_with_or_without_focus() {
    for focused in [None, Some(true), Some(false)] {
        let (mut mode, files) = one_mode();
        let mut shell = timed_shell();
        shell.focused = focused;
        files.borrow_mut().repo_state = Some(1);
        tick(&mut shell, &mut mode);
        files.borrow_mut().repo_state = Some(2);
        tick(&mut shell, &mut mode);
        assert_eq!(files.borrow().reloads, 1, "focus: {focused:?}");
        assert!(shell.needs_redraw(), "focus: {focused:?}");
        shell.take_draw_budget();
        assert!(!shell.needs_redraw(), "focus: {focused:?}");
    }
}

#[test]
fn a_timer_tick_on_an_unchanged_repo_neither_reloads_nor_draws() {
    for focused in [None, Some(false)] {
        let (mut mode, files) = one_mode();
        let mut shell = timed_shell();
        shell.focused = focused;
        files.borrow_mut().repo_state = Some(1);
        for _ in 0..3 {
            tick(&mut shell, &mut mode);
        }
        assert_eq!(files.borrow().scans.len(), 3, "focus: {focused:?}");
        assert_eq!(files.borrow().reloads, 0, "focus: {focused:?}");
        assert!(!shell.needs_redraw(), "focus: {focused:?}");
    }
}

#[test]
fn a_timer_reload_with_nothing_new_to_show_leaves_no_frame_without_focus() {
    let (mut mode, files) = one_mode();
    let mut shell = timed_shell();
    shell.focused = Some(false);
    files.borrow_mut().repo_state = Some(1);
    tick(&mut shell, &mut mode);
    let resize = || vec![Event::Resize(120, 40)];
    shell
        .apply_events(&mut mode, resize(), Viewport::default())
        .unwrap();
    files.borrow_mut().repo_state = Some(2);
    files.borrow_mut().stable_reads = 1;
    tick(&mut shell, &mut mode);
    assert_eq!(files.borrow().reloads, 1);
    assert!(!shell.needs_redraw(), "a resize before the reload");
    shell
        .apply_events(&mut mode, resize(), Viewport::default())
        .unwrap();
    assert!(!shell.needs_redraw(), "a resize after the reload");
}

#[test]
fn with_the_refresh_timer_on_focus_and_keys_still_reload_a_dirty_mode() {
    for input in [Event::FocusGained, Event::Key(key(KeyCode::Char('j')))] {
        let (mut mode, files) = one_mode();
        let mut shell = timed_shell();
        shell.focused = Some(false);
        files.borrow_mut().repo_state = Some(1);
        tick(&mut shell, &mut mode);
        shell.dirty_since = Some(Instant::now());
        shell
            .apply_events(&mut mode, vec![input.clone()], Viewport::default())
            .unwrap();
        tick(&mut shell, &mut mode);
        assert_eq!(files.borrow().reloads, 1, "{input:?}");
    }
}

#[test]
fn after_a_watcher_reload_the_next_timer_tick_reloads_nothing() {
    let (mut mode, files) = one_mode();
    let (mut shell, _watcher, dir) = watched_shell();
    shell.refresh_timer = Some(refresh::RefreshTimer::new(Duration::ZERO));
    files.borrow_mut().repo_state = Some(1);
    shell.tick_refresh(&mut mode);
    std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while files.borrow().reloads == 0 {
        assert!(Instant::now() < deadline, "the watcher did not reload");
        std::thread::sleep(Duration::from_millis(10));
        shell.drain_watchers(&mut mode);
        shell
            .reload_if_due(&mut mode, Viewport::default(), &Theme::default())
            .unwrap();
    }
    tick(&mut shell, &mut mode);
    assert_eq!(files.borrow().reloads, 1);
}

#[test]
fn without_a_refresh_interval_no_tick_reads_or_reloads_the_repo() {
    let (mut mode, files) = one_mode();
    let mut shell = shell();
    shell.take_draw_budget();
    shell.focused = Some(false);
    for repo_state in [1, 2] {
        files.borrow_mut().repo_state = Some(repo_state);
        tick(&mut shell, &mut mode);
    }
    assert_eq!(files.borrow().scans, Vec::<bool>::new());
    assert_eq!(files.borrow().reloads, 0);
    assert!(!shell.needs_redraw());
}

#[test]
fn r_turns_the_refresh_timer_on_for_a_pane_without_focus() {
    let (mut mode, files) = one_mode();
    let mut shell = shell();
    shell.take_draw_budget();
    files.borrow_mut().repo_state = Some(1);
    shell.handle_key(&mut mode, KeyCode::Char('R'), 4);
    shell.focused = Some(false);
    tick(&mut shell, &mut mode);
    assert_eq!(files.borrow().scans.len(), 1);
}

#[test]
fn r_turns_a_running_refresh_timer_off() {
    let (mut mode, files) = one_mode();
    let mut shell = timed_shell();
    files.borrow_mut().repo_state = Some(1);
    shell.handle_key(&mut mode, KeyCode::Char('R'), 4);
    shell.focused = Some(false);
    tick(&mut shell, &mut mode);
    assert_eq!(files.borrow().scans, Vec::<bool>::new());
}

#[test]
fn r_turns_the_refresh_timer_back_on_at_the_configured_interval() {
    let (mut mode, files) = one_mode();
    let mut shell = timed_shell();
    shell.refresh_interval = Duration::ZERO;
    files.borrow_mut().repo_state = Some(1);
    shell.handle_key(&mut mode, KeyCode::Char('R'), 4);
    shell.handle_key(&mut mode, KeyCode::Char('R'), 4);
    tick(&mut shell, &mut mode);
    tick(&mut shell, &mut mode);
    assert_eq!(files.borrow().scans.len(), 2);
}

#[test]
fn the_refresh_timer_waits_for_the_build() {
    let (mut mode, files) = one_mode();
    let mut shell = timed_shell();
    shell.built = false;
    shell.tick_refresh(&mut mode);
    assert_eq!(files.borrow().scans, Vec::<bool>::new());
}
