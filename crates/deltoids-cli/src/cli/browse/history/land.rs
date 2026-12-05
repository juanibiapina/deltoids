//! The land popup: `m` on a GitButler lane shows the `but merge`
//! command that lands it, and where the land goes.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use deltoids::Theme;
use deltoids::render_tui::{pane_block_with_title_line, pane_border_color, rgb_to_color};

use super::super::comment_view::centered_columns;
use super::super::panel::panel_title;
use super::super::text::wrap_text;
use super::super::vcs::{LandTarget, Vcs};

/// The popup's keys, drawn in its bottom border.
const KEYS: &str = "Enter run · j/k move · Esc cancel";
const WIDTH: u16 = 80;

pub(super) struct LandPopup {
    branch: String,
    /// Where the land goes, read when the popup opened.
    target: Result<LandTarget, String>,
    /// The commands under "Cancel", by whether each lands the whole
    /// stack.
    whole_stack: Vec<bool>,
    /// The selected row: 0 for "Cancel", then each command.
    selected: usize,
    /// Why the last land failed, until the next key.
    error: Option<String>,
}

/// What a key did to the popup.
pub(super) enum LandKey {
    /// Keep the popup open.
    Stay,
    /// Close it and run nothing.
    Close,
    /// Run the land of `branch`, alone or with its whole stack.
    Run { branch: String, whole_stack: bool },
}

impl LandPopup {
    /// The popup for `branch`, with "Cancel" selected. A lane that
    /// shares its stack can also land the whole stack.
    pub(super) fn open(branch: &str, stacked: bool, target: Result<LandTarget, String>) -> Self {
        let whole_stack = if stacked {
            vec![false, true]
        } else {
            vec![false]
        };
        Self {
            branch: branch.to_string(),
            target,
            whole_stack,
            selected: 0,
            error: None,
        }
    }

    /// "Cancel", then each command.
    fn rows(&self) -> Vec<String> {
        let commands = self
            .whole_stack
            .iter()
            .map(|&whole_stack| Vcs::land_command(&self.branch, whole_stack));
        std::iter::once("Cancel".to_string())
            .chain(commands)
            .collect()
    }

    /// `j`/`k` move between the rows, `Enter` runs the selected command
    /// or cancels, and `Esc` cancels.
    pub(super) fn handle_key(&mut self, key: KeyCode) -> LandKey {
        self.error = None;
        let last = self.whole_stack.len();
        match key {
            KeyCode::Char('j') | KeyCode::Down => self.selected = (self.selected + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Esc => return LandKey::Close,
            KeyCode::Enter => {
                return match self.selected.checked_sub(1) {
                    None => LandKey::Close,
                    Some(index) => LandKey::Run {
                        branch: self.branch.clone(),
                        whole_stack: self.whole_stack[index],
                    },
                };
            }
            _ => {}
        }
        LandKey::Stay
    }

    /// Show why the land failed. The popup stays open.
    pub(super) fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    /// Draw the popup centered over `area`, as tall as its wrapped text.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        // Two border columns and one column of padding on each side.
        let width = usize::from(WIDTH.min(area.width).saturating_sub(4));
        let mut lines: Vec<Line<'static>> = self
            .where_it_lands()
            .iter()
            .flat_map(|text| wrapped(text, "", width, Style::default()))
            .collect();
        lines.push(Line::default());
        let selected_bg = Style::default().bg(rgb_to_color(theme.selection_bg));
        for (index, row) in self.rows().iter().enumerate() {
            let (marker, style) = if index == self.selected {
                ("› ", selected_bg)
            } else {
                ("  ", Style::default())
            };
            lines.extend(wrapped(row, marker, width, style));
        }
        if let Some(error) = &self.error {
            lines.push(Line::default());
            let red = Style::default().fg(rgb_to_color(theme.status_deleted));
            lines.extend(wrapped(error, "", width, red));
        }
        let height = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        let popup = centered_columns(area, WIDTH, height);
        let title = panel_title(&format!("Land {}", self.branch));
        let footer = Line::from(Span::styled(
            format!(" {KEYS} "),
            Style::default().fg(rgb_to_color(theme.muted)),
        ));
        let block = pane_block_with_title_line(title, pane_border_color(true, theme), Some(footer));
        let inner = block.inner(popup).inner(Margin {
            vertical: 0,
            horizontal: 1,
        });
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// The target, and whether the land pushes.
    fn where_it_lands(&self) -> Vec<String> {
        match &self.target {
            Ok(target) => vec![
                format!("Target: {}", target.branch),
                match &target.remote {
                    Some(remote) => format!("This land pushes to {remote}"),
                    None => "This land stays local and pushes nothing".to_string(),
                },
            ],
            Err(err) => vec![format!("Cannot read the target: {err}")],
        }
    }
}

/// `text` wrapped to `width` columns, with `first` before its first line
/// and as many spaces before each other line. The prefix goes on after
/// the wrap, because the wrap trims leading spaces.
fn wrapped(text: &str, first: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let indent = " ".repeat(first.chars().count());
    wrap_text(text, width.saturating_sub(indent.len()))
        .into_iter()
        .enumerate()
        .map(|(at, line)| {
            let prefix = if at == 0 { first } else { &indent };
            Line::from(Span::styled(format!("{prefix}{line}"), style))
        })
        .collect()
}
