//! A choice popup over the main view: lines of text, then "Cancel" and
//! the choices, with "Cancel" selected first. A failure of the chosen
//! action shows under the choices.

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

/// The popup's keys, drawn in its bottom border.
const KEYS: &str = "Enter run · j/k move · Esc cancel";
const WIDTH: u16 = 80;

pub(super) struct ChoicePopup {
    title: String,
    /// The text above the rows.
    intro: Vec<String>,
    /// The rows under "Cancel".
    choices: Vec<String>,
    /// A line for each choice, shown under the rows while it is selected.
    details: Vec<String>,
    /// A line under the rows, hidden while a failure shows.
    note: Option<String>,
    /// The selected row: 0 for "Cancel", then each choice.
    selected: usize,
    /// Why the last action failed, until the next key.
    error: Option<String>,
}

/// What a key did to the popup.
pub(super) enum ChoiceKey {
    /// Keep the popup open.
    Stay,
    /// Close it and run nothing.
    Close,
    /// Run the choice at this index of the choices.
    Choose(usize),
}

impl ChoicePopup {
    /// The popup titled `title`, with "Cancel" selected.
    pub(super) fn new(title: String, intro: Vec<String>, choices: Vec<String>) -> Self {
        Self {
            title,
            intro,
            choices,
            details: Vec::new(),
            note: None,
            selected: 0,
            error: None,
        }
    }

    /// Show `details[i]` under the rows while choice `i` is selected.
    pub(super) fn with_details(mut self, details: Vec<String>) -> Self {
        self.details = details;
        self
    }

    /// Show `note` under the rows, except while a failure shows.
    pub(super) fn with_note(mut self, note: String) -> Self {
        self.note = Some(note);
        self
    }

    /// `j`/`k` move between the rows, `Enter` chooses the selected row
    /// or cancels, and `Esc` cancels.
    pub(super) fn handle_key(&mut self, key: KeyCode) -> ChoiceKey {
        self.error = None;
        let last = self.choices.len();
        match key {
            KeyCode::Char('j') | KeyCode::Down => self.selected = (self.selected + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Esc => return ChoiceKey::Close,
            KeyCode::Enter => {
                return match self.selected.checked_sub(1) {
                    None => ChoiceKey::Close,
                    Some(index) => ChoiceKey::Choose(index),
                };
            }
            _ => {}
        }
        ChoiceKey::Stay
    }

    /// Leave only "Cancel", selected.
    pub(super) fn clear_choices(&mut self) {
        self.choices.clear();
        self.details.clear();
        self.selected = 0;
    }

    /// Show why the action failed. The popup stays open.
    pub(super) fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    /// Draw the popup centered over `area`, as tall as its wrapped text.
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        // Two border columns and one column of padding on each side.
        let width = usize::from(WIDTH.min(area.width).saturating_sub(4));
        let mut lines: Vec<Line<'static>> = self
            .intro
            .iter()
            .flat_map(|text| wrapped(text, "", width, Style::default()))
            .collect();
        lines.push(Line::default());
        let selected_bg = Style::default().bg(rgb_to_color(theme.selection_bg));
        let rows = std::iter::once("Cancel").chain(self.choices.iter().map(String::as_str));
        for (index, row) in rows.enumerate() {
            let (marker, style) = if index == self.selected {
                ("› ", selected_bg)
            } else {
                ("  ", Style::default())
            };
            lines.extend(wrapped(row, marker, width, style));
        }
        let detail = self
            .selected
            .checked_sub(1)
            .and_then(|i| self.details.get(i));
        if let Some(detail) = detail {
            lines.push(Line::default());
            lines.extend(wrapped(detail, "", width, Style::default()));
        }
        if let Some(note) = self.note.as_ref().filter(|_| self.error.is_none()) {
            lines.push(Line::default());
            lines.extend(wrapped(note, "", width, Style::default()));
        }
        if let Some(error) = &self.error {
            lines.push(Line::default());
            let red = Style::default().fg(rgb_to_color(theme.status_deleted));
            for line in error.lines() {
                lines.extend(wrapped(line, "", width, red));
            }
        }
        let height = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        let popup = centered_columns(area, WIDTH, height);
        let title = panel_title(&self.title);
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
