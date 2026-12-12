//! The drop popup: confirms dropping a commit, or one file's changes
//! from a commit, in a GitButler workspace.
//!
//! `d` on a commit opens it over the main view, and so does `d` on a
//! file in a commit's review. `Enter` drops the commit and its changes
//! through [`Vcs::drop_commit`], or the file's changes through
//! [`Vcs::drop_file`], and `Esc` cancels. A failed drop keeps the popup
//! open and shows the error until the next key.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use deltoids::render_tui::{pane_block_with_title_line, pane_border_color, rgb_to_color};
use deltoids::{Theme, git};

use super::super::comment_view::centered_columns;
use super::super::panel::panel_title;
use super::super::text::wrap_text;
use super::super::vcs::Vcs;

/// The popup's keys, drawn in its bottom border.
const KEYS: &str = "Enter drop · Esc cancel";
const NOTE: &str = "Drops the commit and its changes. but undo brings it back.";
const FILE_NOTE: &str = "Drops the file's changes from the commit. but undo brings them back.";
const WIDTH: u16 = 80;

pub(super) struct DropPopup {
    /// The commit selected when `d` was pressed.
    commit: git::Commit,
    /// The file to drop from the commit, or `None` for the whole commit.
    path: Option<String>,
    /// Why the last drop failed, until the next key.
    error: Option<String>,
}

/// What a key did to the popup.
pub(super) enum DropKey {
    /// Keep the popup open.
    Stay,
    /// Close it. `dropped` when the commit or the file was dropped.
    Close { dropped: bool },
}

impl DropPopup {
    pub(super) fn open(commit: &git::Commit) -> Self {
        Self {
            commit: commit.clone(),
            path: None,
            error: None,
        }
    }

    /// The popup that drops `path`'s changes from `commit`.
    pub(super) fn file(commit: &git::Commit, path: &str) -> Self {
        Self {
            path: Some(path.to_string()),
            ..Self::open(commit)
        }
    }

    pub(super) fn drops_file(&self) -> bool {
        self.path.is_some()
    }

    fn drop(&self, vcs: &Vcs) -> Result<(), String> {
        match &self.path {
            Some(path) => vcs.drop_file(&self.commit.id, path),
            None => vcs.drop_commit(&self.commit.id),
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent, vcs: &Vcs) -> DropKey {
        self.error = None;
        match key.code {
            KeyCode::Esc => DropKey::Close { dropped: false },
            KeyCode::Enter => match self.drop(vcs) {
                Ok(()) => DropKey::Close { dropped: true },
                Err(err) => {
                    self.error = Some(err);
                    DropKey::Stay
                }
            },
            _ => DropKey::Stay,
        }
    }

    /// Draw the popup centered over `area`, as tall as its wrapped rows.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let width = usize::from(WIDTH.min(area.width).saturating_sub(4));
        let muted = Style::default().fg(rgb_to_color(theme.muted));
        let error = Style::default().fg(rgb_to_color(theme.status_deleted));
        let wrapped = |text: &str, style: Style| {
            wrap_text(text, width)
                .into_iter()
                .map(move |row| Line::from(Span::styled(row, style)))
        };
        let (title, body, note) = match &self.path {
            Some(path) => (
                format!("Drop file from {}", self.commit.short_id),
                wrapped(path, Style::default())
                    .chain(wrapped(&self.commit.summary, muted))
                    .collect(),
                FILE_NOTE,
            ),
            None => (
                format!("Drop {}", self.commit.short_id),
                wrapped(&self.commit.summary, Style::default()).collect(),
                NOTE,
            ),
        };
        let mut lines: Vec<Line<'static>> = body;
        lines.push(Line::default());
        lines.extend(wrapped(note, muted));
        if let Some(err) = &self.error {
            lines.push(Line::default());
            lines.extend(wrapped(err, error));
        }
        let rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
        let height = rows.saturating_add(2);
        let popup = centered_columns(area, WIDTH, height);
        let title = panel_title(&title);
        let footer = Line::from(Span::styled(format!(" {KEYS} "), muted));
        let block = pane_block_with_title_line(title, pane_border_color(true, theme), Some(footer));
        let inner = block.inner(popup).inner(Margin {
            vertical: 0,
            horizontal: 1,
        });
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
