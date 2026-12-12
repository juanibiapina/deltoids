//! The drop popup: confirms dropping a commit in a GitButler workspace.
//!
//! `d` on a commit opens it over the main view. `Enter` drops the commit
//! and its changes through [`Vcs::drop_commit`], and `Esc` cancels. A
//! failed drop keeps the popup open and shows the error until the next
//! key.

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
const WIDTH: u16 = 80;
const MIN_HEIGHT: u16 = 6;

pub(super) struct DropPopup {
    /// The commit selected when `d` was pressed.
    commit: git::Commit,
    /// Why the last drop failed, until the next key.
    error: Option<String>,
}

/// What a key did to the popup.
pub(super) enum DropKey {
    /// Keep the popup open.
    Stay,
    /// Close it. `dropped` when the commit was dropped.
    Close { dropped: bool },
}

impl DropPopup {
    pub(super) fn open(commit: &git::Commit) -> Self {
        Self {
            commit: commit.clone(),
            error: None,
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent, vcs: &Vcs) -> DropKey {
        self.error = None;
        match key.code {
            KeyCode::Esc => DropKey::Close { dropped: false },
            KeyCode::Enter => match vcs.drop_commit(&self.commit.id) {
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
        let mut lines: Vec<Line<'static>> = wrap_text(&self.commit.summary, width)
            .into_iter()
            .map(Line::from)
            .collect();
        lines.push(Line::default());
        lines.extend(
            wrap_text(NOTE, width)
                .into_iter()
                .map(|row| Line::from(Span::styled(row, muted))),
        );
        if let Some(err) = &self.error {
            lines.push(Line::default());
            lines.extend(
                wrap_text(err, width)
                    .into_iter()
                    .map(|row| Line::from(Span::styled(row, error))),
            );
        }
        let rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
        let height = rows.saturating_add(2).max(MIN_HEIGHT);
        let popup = centered_columns(area, WIDTH, height);
        let title = panel_title(&format!("Drop {}", self.commit.short_id));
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
