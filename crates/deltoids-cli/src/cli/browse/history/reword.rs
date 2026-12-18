//! The reword popup: a commit's message, edited inside the TUI.
//!
//! `r` on a commit opens it over the main view, prefilled with the
//! commit's message. `Enter` saves through [`Vcs::reword`], `Shift+Enter`
//! adds a line, `Esc` cancels, and `Ctrl+g` hands the message to
//! `$EDITOR` and brings the result back. Every other key goes to the
//! textarea. A failed save keeps the text and shows the error.
//!
//! In GitButler mode, `r` on an applied lane opens it prefilled with the
//! name of the lane. `Enter` renames the lane through
//! [`Vcs::rename_lane`]. The name stays on one line, with no `$EDITOR`.
//! When the lane was pushed or has a pull request, the popup says that
//! the remote branch keeps the old name.
//!
//! A terminal reports `Shift+Enter` apart from `Enter` only with the
//! kitty keyboard protocol, which [`super::super::terminal`] asks for.

use std::fs;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui_textarea::{CursorMove, TextArea};

use deltoids::render_tui::{pane_block_with_title_line, pane_border_color, rgb_to_color};
use deltoids::{Theme, git};

use super::super::comment_view::centered_columns;
use super::super::panel::panel_title;
use super::super::text::wrap_text;
use super::super::vcs::{LanePush, Vcs};

/// The popup's keys, drawn in its bottom border.
const KEYS: &str = "Enter save · Shift+Enter newline · Ctrl+g $EDITOR · Esc cancel";
/// The keys of the popup that renames a lane.
const NAME_KEYS: &str = "Enter rename · Esc cancel";
/// Room for 72-column lines, borders, and padding.
const WIDTH: u16 = 80;
const MIN_HEIGHT: u16 = 8;

pub(super) struct RewordPopup {
    /// What the popup edits.
    subject: Subject,
    editor: TextArea<'static>,
    /// Why the last save or `$EDITOR` run failed, until the next key.
    error: Option<String>,
}

/// What a reword popup edits.
enum Subject {
    /// The message of the commit selected when `r` was pressed.
    Commit(git::Commit),
    /// The name of the applied GitButler lane selected when `r` was
    /// pressed, and what a rename leaves on its push remote.
    Lane {
        name: String,
        push: Result<LanePush, String>,
    },
}

/// What a key did to the popup.
pub(super) enum RewordKey {
    /// Keep the popup open.
    Stay,
    /// Close it. `saved` when a reword was written.
    Close { saved: bool },
    /// Run `$EDITOR` on this file, then call [`RewordPopup::report_edit`].
    Edit(PathBuf),
}

impl RewordPopup {
    pub(super) fn open(commit: &git::Commit) -> Self {
        let mut popup = Self {
            subject: Subject::Commit(commit.clone()),
            editor: TextArea::default(),
            error: None,
        };
        popup.set_text(commit.message.trim_end());
        popup
    }

    /// The popup that renames the lane `name`, prefilled with the name.
    /// `push` tells whether the lane was pushed, read when the popup
    /// opens.
    pub(super) fn rename(name: &str, push: Result<LanePush, String>) -> Self {
        let mut popup = Self {
            subject: Subject::Lane {
                name: name.to_string(),
                push,
            },
            editor: TextArea::default(),
            error: None,
        };
        popup.set_text(name);
        popup
    }

    /// Edit `text`, with the cursor at the end of its first line.
    fn set_text(&mut self, text: &str) {
        let mut editor = TextArea::new(text.lines().map(str::to_string).collect());
        editor.set_cursor_line_style(Style::default());
        editor.move_cursor(CursorMove::End);
        self.editor = editor;
    }

    fn text(&self) -> String {
        self.editor.lines().join("\n")
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent, vcs: &Vcs) -> RewordKey {
        self.error = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // A lane name is one line, with no `$EDITOR`.
        let message = matches!(self.subject, Subject::Commit(_));
        match key.code {
            KeyCode::Esc => return RewordKey::Close { saved: false },
            KeyCode::Enter if key.modifiers == KeyModifiers::SHIFT && message => {
                self.editor.insert_newline();
            }
            KeyCode::Enter if key.modifiers.is_empty() => return self.save(vcs),
            // The textarea adds a line on any `Enter` and on `Ctrl+m`.
            // Here only `Shift+Enter` adds a line, and only in the popup of a commit.
            KeyCode::Enter => {}
            KeyCode::Char('m') if ctrl => {}
            KeyCode::Char('g') if ctrl && message => return self.edit(),
            KeyCode::Char('g') if ctrl => {}
            _ => {
                self.editor.input(key);
            }
        }
        RewordKey::Stay
    }

    /// Write the message, unless it is empty or unchanged. A reword with
    /// the same message still rewrites the commits above it. A lane goes
    /// to [`Self::save_name`] instead.
    fn save(&mut self, vcs: &Vcs) -> RewordKey {
        let commit = match &self.subject {
            Subject::Commit(commit) => commit,
            Subject::Lane { name, .. } => {
                let name = name.clone();
                return self.save_name(vcs, &name);
            }
        };
        let text = self.text();
        let message = text.trim_end();
        if message.trim().is_empty() {
            self.error = Some("The message is empty".to_string());
            return RewordKey::Stay;
        }
        if message == commit.message.trim_end() {
            return RewordKey::Close { saved: false };
        }
        let result = vcs.reword(&commit.id, message);
        self.outcome(result)
    }

    /// Rename the lane `name` to the text, unless the text is empty or
    /// the same name.
    fn save_name(&mut self, vcs: &Vcs, name: &str) -> RewordKey {
        let text = self.text();
        let new = text.trim();
        if new.is_empty() {
            self.error = Some("The name is empty".to_string());
            return RewordKey::Stay;
        }
        if new == name {
            return RewordKey::Close { saved: false };
        }
        let result = vcs.rename_lane(name, new);
        self.outcome(result)
    }

    /// Close the popup after a write, or keep it open with the error.
    fn outcome(&mut self, result: Result<(), String>) -> RewordKey {
        match result {
            Ok(()) => RewordKey::Close { saved: true },
            Err(err) => {
                self.error = Some(err);
                RewordKey::Stay
            }
        }
    }

    /// The file `$EDITOR` edits, outside the repository. Editors know
    /// the name `COMMIT_EDITMSG` as a commit message. The pid and the
    /// short id keep two deltoids apart.
    fn message_file(&self) -> PathBuf {
        let id = match &self.subject {
            Subject::Commit(commit) => &commit.short_id,
            Subject::Lane { .. } => unreachable!("a lane name never goes to $EDITOR"),
        };
        let dir = format!("deltoids-{}-{id}", std::process::id());
        std::env::temp_dir().join(dir).join("COMMIT_EDITMSG")
    }

    /// `Ctrl+g`: write the message for `$EDITOR`.
    fn edit(&mut self) -> RewordKey {
        let path = self.message_file();
        let written = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&path, format!("{}\n", self.text())));
        match written {
            Ok(()) => RewordKey::Edit(path),
            Err(err) => {
                self.error = Some(format!("Could not write the message: {err}"));
                RewordKey::Stay
            }
        }
    }

    /// The outcome of the `$EDITOR` run [`RewordKey::Edit`] asked for:
    /// on success the file's text replaces the popup's, else the popup
    /// keeps its text and shows the error.
    pub(super) fn report_edit(&mut self, result: Result<(), String>) {
        let path = self.message_file();
        let text = result.and_then(|()| {
            fs::read_to_string(&path).map_err(|err| format!("Could not read the message: {err}"))
        });
        match text {
            Ok(text) => self.set_text(text.trim_end()),
            Err(err) => self.error = Some(err),
        }
        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// The lines above a lane's name: what a rename to the text leaves
    /// on the push remote. None for a commit, and none while the text is
    /// empty or the old name.
    fn notice(&self) -> Vec<String> {
        let Subject::Lane { name, push } = &self.subject else {
            return Vec::new();
        };
        let text = self.text();
        let new = text.trim();
        if new.is_empty() || new == name {
            return Vec::new();
        }
        match push {
            Ok(push) => left_behind(name, push, new),
            Err(err) => vec![format!("Cannot read the push state: {err}")],
        }
    }

    /// Draw the popup centered over `area`, as tall as the notice, the
    /// message and an error row.
    pub(super) fn draw(&mut self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        // Two border columns and one column of padding on each side.
        let width = usize::from(WIDTH.min(area.width).saturating_sub(4));
        let notice: Vec<Line<'static>> = self
            .notice()
            .iter()
            .flat_map(|line| wrap_text(line, width))
            .map(Line::from)
            .collect();
        let notice_rows = u16::try_from(notice.len()).unwrap_or(u16::MAX);
        let lines = u16::try_from(self.editor.lines().len()).unwrap_or(u16::MAX);
        let height = lines
            .saturating_add(notice_rows)
            .saturating_add(3)
            .max(MIN_HEIGHT);
        let popup = centered_columns(area, WIDTH, height);
        let (title, keys) = match &self.subject {
            Subject::Commit(commit) => (format!("Reword {}", commit.short_id), KEYS),
            Subject::Lane { name, .. } => (format!("Rename {name}"), NAME_KEYS),
        };
        let title = panel_title(&title);
        let footer = Line::from(Span::styled(
            format!(" {keys} "),
            Style::default().fg(rgb_to_color(theme.muted)),
        ));
        let block = pane_block_with_title_line(title, pane_border_color(true, theme), Some(footer));
        let inner = block.inner(popup).inner(Margin {
            vertical: 0,
            horizontal: 1,
        });
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        let error: Vec<String> = self
            .error
            .iter()
            .flat_map(|err| err.lines())
            .flat_map(|line| wrap_text(line, inner.width as usize))
            .collect();
        // The message keeps at least one row; the error takes the rest.
        let error_rows = u16::try_from(error.len()).unwrap_or(u16::MAX).max(1);
        let [notice_area, text_area, error_area] = Layout::vertical([
            Constraint::Length(notice_rows),
            Constraint::Min(1),
            Constraint::Length(error_rows),
        ])
        .areas(inner);
        frame.render_widget(Paragraph::new(notice), notice_area);
        frame.render_widget(&self.editor, text_area);
        let style = Style::default().fg(rgb_to_color(theme.status_deleted));
        let error: Vec<Line<'static>> = error.into_iter().map(Line::from).collect();
        frame.render_widget(Paragraph::new(error).style(style), error_area);
    }
}

/// What a rename of the lane `old` to `new` leaves on the push remote:
/// nothing for a lane that was never pushed and has no pull request.
fn left_behind(old: &str, push: &LanePush, new: &str) -> Vec<String> {
    if !push.pushed && push.pr.is_none() {
        return Vec::new();
    }
    let remote = &push.remote;
    let mut lines = vec![format!(
        "The remote branch {remote}/{old} stays. The next push creates {remote}/{new}. Delete {remote}/{old} yourself."
    )];
    if let Some(pr) = push.pr {
        lines.push(format!("PR #{pr} likely stays on {old}."));
    }
    lines
}
