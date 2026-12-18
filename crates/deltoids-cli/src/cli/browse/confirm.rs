//! The confirmation popup that Files and History share: a title, intro
//! lines, choice rows with "Cancel" last, a line about the selected row,
//! a note, and an error from the last attempt.
//!
//! The popup only reads keys. It returns [`ConfirmKey::Choose`] for the
//! chosen row, the caller runs the action, and on failure the caller
//! calls [`ConfirmPopup::fail`] to show why until the next key. A popup
//! without choice rows has no "Cancel" row: `Enter` confirms and `Esc`
//! cancels. Both keys close a [`ConfirmPopup::notice`], which has nothing
//! to confirm.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use deltoids::Theme;
use deltoids::render_tui::{pane_block_with_title_line, pane_border_color, rgb_to_color};

use super::comment_view::centered_columns;
use super::panel::panel_title;
use super::text::wrap_text;

const WIDTH: u16 = 80;

#[derive(Debug)]
pub(in crate::cli::browse) struct ConfirmPopup {
    title: String,
    /// The word after `Enter` in the keys footer. `None` in a notice.
    verb: Option<&'static str>,
    /// Lines above the rows; `true` draws one muted.
    intro: Vec<(String, bool)>,
    /// The rows above "Cancel". Empty: no rows and no "Cancel".
    choices: Vec<Choice>,
    /// Shown in place of the selected row's detail while set.
    status: Option<String>,
    /// A muted line under the rows. It tells about the action, so an
    /// error hides it: the action did not run.
    note: Option<String>,
    /// Index into the choices, or `choices.len()` for "Cancel".
    selected: usize,
    /// Why the last action failed, until the next key.
    error: Option<String>,
}

/// One row of the popup.
#[derive(Debug)]
pub(in crate::cli::browse) struct Choice {
    pub(in crate::cli::browse) label: String,
    /// Shown under the rows while this row is selected.
    pub(in crate::cli::browse) detail: String,
    /// An unavailable row is crossed out, and `Enter` on it does nothing.
    pub(in crate::cli::browse) available: bool,
}

/// What a key did to the popup.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::cli::browse) enum ConfirmKey {
    /// Keep the popup open.
    Stay,
    /// Close it and run nothing.
    Close,
    /// Run the choice at this index of the choices, or confirm a popup
    /// without rows with `Choose(0)`.
    Choose(usize),
}

impl ConfirmPopup {
    /// An empty popup titled `title`, whose footer reads `Enter <verb>`.
    pub(in crate::cli::browse) fn new(title: impl Into<String>, verb: &'static str) -> Self {
        Self {
            title: title.into(),
            verb: Some(verb),
            intro: Vec::new(),
            choices: Vec::new(),
            status: None,
            note: None,
            selected: 0,
            error: None,
        }
    }

    /// A popup titled `title` with nothing to confirm.
    pub(in crate::cli::browse) fn notice(title: impl Into<String>) -> Self {
        Self {
            verb: None,
            ..Self::new(title, "")
        }
    }

    /// Add an intro line in the normal style.
    pub(in crate::cli::browse) fn intro(mut self, text: impl Into<String>) -> Self {
        self.intro.push((text.into(), false));
        self
    }

    /// Add a muted intro line.
    pub(in crate::cli::browse) fn muted(mut self, text: impl Into<String>) -> Self {
        self.intro.push((text.into(), true));
        self
    }

    /// Show `text`, muted, under the rows.
    pub(in crate::cli::browse) fn note(mut self, text: impl Into<String>) -> Self {
        self.note = Some(text.into());
        self
    }

    /// Show `text` in place of the selected row's detail.
    pub(in crate::cli::browse) fn status(mut self, text: impl Into<String>) -> Self {
        self.status = Some(text.into());
        self
    }

    /// Show `text` while the action runs, and nothing on `None`.
    pub(in crate::cli::browse) fn set_status(&mut self, text: Option<&str>) {
        self.status = text.map(str::to_string);
    }

    /// Set the rows above "Cancel", and select the first available one,
    /// or "Cancel" when none is.
    pub(in crate::cli::browse) fn choices(mut self, choices: Vec<Choice>) -> Self {
        self.selected = choices
            .iter()
            .position(|choice| choice.available)
            .unwrap_or(choices.len());
        self.choices = choices;
        self
    }

    /// `j`/`k` move between the rows, `Enter` chooses the selected row,
    /// and `Esc` closes. Every key clears the error.
    pub(in crate::cli::browse) fn handle_key(&mut self, key: KeyCode) -> ConfirmKey {
        self.error = None;
        let cancel = self.choices.len();
        match key {
            KeyCode::Char('j') | KeyCode::Down => self.selected = (self.selected + 1).min(cancel),
            KeyCode::Char('k') | KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Esc => return ConfirmKey::Close,
            KeyCode::Enter if self.verb.is_none() => return ConfirmKey::Close,
            KeyCode::Enter if self.choices.is_empty() => return ConfirmKey::Choose(0),
            KeyCode::Enter => {
                return match self.choices.get(self.selected) {
                    None => ConfirmKey::Close,
                    Some(choice) if choice.available => ConfirmKey::Choose(self.selected),
                    Some(_) => ConfirmKey::Stay,
                };
            }
            _ => {}
        }
        ConfirmKey::Stay
    }

    /// Show why the action failed. The popup stays open.
    pub(in crate::cli::browse) fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    /// Draw the popup centered over `area`, as tall as its wrapped lines.
    pub(in crate::cli::browse) fn draw(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        // Two border columns and one column of padding on each side.
        let width = usize::from(WIDTH.min(area.width).saturating_sub(4));
        let muted = Style::default().fg(rgb_to_color(theme.muted));
        let sections = [
            self.intro
                .iter()
                .flat_map(|(text, dim)| {
                    wrapped(text, "", width, if *dim { muted } else { Style::default() })
                })
                .collect(),
            self.rows(width, theme),
            self.detail()
                .map(|text| wrapped(text, "", width, Style::default()))
                .unwrap_or_default(),
            self.note
                .as_deref()
                .filter(|_| self.error.is_none())
                .map(|note| wrapped(note, "", width, muted))
                .unwrap_or_default(),
            self.error
                .as_deref()
                .map(|error| {
                    let red = Style::default().fg(rgb_to_color(theme.status_deleted));
                    error
                        .lines()
                        .flat_map(|line| wrapped(line, "", width, red))
                        .collect()
                })
                .unwrap_or_default(),
        ];
        let mut lines: Vec<Line<'static>> = Vec::new();
        for section in sections.into_iter().filter(|section| !section.is_empty()) {
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.extend(section);
        }
        let height = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        let popup = centered_columns(area, WIDTH, height);
        let keys = match self.verb {
            None => " Enter close ".to_string(),
            Some(verb) if self.choices.is_empty() => format!(" Enter {verb} · Esc cancel "),
            Some(verb) => format!(" Enter {verb} · j/k move · Esc cancel "),
        };
        let footer = Line::from(Span::styled(keys, muted));
        let block = pane_block_with_title_line(
            panel_title(&self.title),
            pane_border_color(true, theme),
            Some(footer),
        );
        let inner = block.inner(popup).inner(Margin {
            vertical: 0,
            horizontal: 1,
        });
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// The choice rows and "Cancel", or nothing for a popup without rows.
    fn rows(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        if self.choices.is_empty() {
            return Vec::new();
        }
        let crossed = Style::default()
            .fg(rgb_to_color(theme.muted))
            .add_modifier(Modifier::CROSSED_OUT);
        let rows = self
            .choices
            .iter()
            .map(|choice| (choice.label.as_str(), choice.available))
            .chain([("Cancel", true)]);
        rows.enumerate()
            .flat_map(|(index, (label, available))| {
                let mut style = if available { Style::default() } else { crossed };
                let marker = if index == self.selected {
                    style = style.bg(rgb_to_color(theme.selection_bg));
                    "› "
                } else {
                    "  "
                };
                wrapped(label, marker, width, style)
            })
            .collect()
    }

    /// The line under the rows: the status, or the selected row's detail.
    /// A popup with rows always has it, empty on "Cancel", so moving does
    /// not change the popup's height.
    fn detail(&self) -> Option<&str> {
        if let Some(status) = &self.status {
            return Some(status);
        }
        if self.choices.is_empty() {
            return None;
        }
        Some(
            self.choices
                .get(self.selected)
                .map_or("", |choice| choice.detail.as_str()),
        )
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn choice(label: &str, available: bool) -> Choice {
        Choice {
            label: label.into(),
            detail: format!("{label} detail"),
            available,
        }
    }

    fn menu(choices: Vec<Choice>) -> ConfirmPopup {
        ConfirmPopup::new("Confirm", "choose")
            .intro("Subject")
            .choices(choices)
    }

    /// The popup's rows as text, trimmed, with the blank rows outside
    /// the popup removed.
    fn screen(popup: &ConfirmPopup) -> Vec<String> {
        let (width, height) = (60, 24);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| popup.draw(frame, frame.area(), &Theme::default()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim()
                    .to_string()
            })
            .filter(|row| !row.is_empty())
            .collect()
    }

    fn selected_row(popup: &ConfirmPopup) -> String {
        screen(popup)
            .into_iter()
            .find(|row| row.contains('›'))
            .expect("a selected row")
    }

    #[test]
    fn the_first_available_row_starts_selected() {
        let popup = menu(vec![choice("Gone", false), choice("All", true)]);

        assert!(selected_row(&popup).contains("› All"));
    }

    #[test]
    fn cancel_starts_selected_when_no_row_is_available() {
        let mut popup = menu(vec![choice("All", false)]);

        assert!(selected_row(&popup).contains("› Cancel"));
        assert_eq!(popup.handle_key(KeyCode::Enter), ConfirmKey::Close);
    }

    #[test]
    fn moving_to_cancel_keeps_the_height() {
        let mut popup = menu(vec![choice("All", true)]);
        let before = screen(&popup).len();

        popup.handle_key(KeyCode::Char('j'));

        assert!(selected_row(&popup).contains("› Cancel"));
        assert_eq!(screen(&popup).len(), before);
    }

    #[test]
    fn enter_chooses_an_available_row_and_stays_on_an_unavailable_one() {
        let mut popup = menu(vec![choice("All", true), choice("Gone", false)]);

        assert_eq!(popup.handle_key(KeyCode::Enter), ConfirmKey::Choose(0));
        popup.handle_key(KeyCode::Down);
        assert_eq!(popup.handle_key(KeyCode::Enter), ConfirmKey::Stay);
        assert_eq!(popup.handle_key(KeyCode::Esc), ConfirmKey::Close);
    }

    #[test]
    fn moving_stops_at_both_ends() {
        let mut popup = menu(vec![choice("All", true), choice("Some", true)]);

        popup.handle_key(KeyCode::Char('k'));
        assert!(selected_row(&popup).contains("› All"));
        for _ in 0..5 {
            popup.handle_key(KeyCode::Char('j'));
        }
        assert!(selected_row(&popup).contains("› Cancel"));
    }

    #[test]
    fn enter_confirms_a_popup_without_rows() {
        let mut popup = ConfirmPopup::new("Drop abc", "drop").intro("Subject");

        assert!(!screen(&popup).iter().any(|row| row.contains("Cancel")));
        assert_eq!(popup.handle_key(KeyCode::Enter), ConfirmKey::Choose(0));
    }

    #[test]
    fn enter_and_esc_close_a_notice() {
        let mut popup = ConfirmPopup::notice("Done").intro("Subject");

        let rows = screen(&popup);
        assert!(rows.iter().any(|row| row.contains("Enter close")));
        assert!(!rows.iter().any(|row| row.contains("cancel")));
        assert_eq!(popup.handle_key(KeyCode::Enter), ConfirmKey::Close);
        assert_eq!(popup.handle_key(KeyCode::Esc), ConfirmKey::Close);
    }

    #[test]
    fn an_error_shows_until_the_next_key() {
        let mut popup = ConfirmPopup::new("Drop abc", "drop")
            .intro("Subject")
            .note("Undo it");

        popup.fail("first line\nsecond line".into());
        let rows = screen(&popup);
        assert!(!rows.iter().any(|row| row.contains("Undo it")));
        assert!(rows.iter().any(|row| row.contains("first line")));
        assert!(rows.iter().any(|row| row.contains("second line")));

        popup.handle_key(KeyCode::Char('x'));
        let rows = screen(&popup);
        assert!(!rows.iter().any(|row| row.contains("first line")));
        assert!(rows.iter().any(|row| row.contains("Undo it")));
    }

    #[test]
    fn the_status_replaces_the_selected_rows_detail() {
        let popup = menu(vec![choice("All", true)]);
        assert!(screen(&popup).iter().any(|row| row.contains("All detail")));

        let popup = menu(vec![choice("All", true)]).status("Checking…");
        let rows = screen(&popup);
        assert!(rows.iter().any(|row| row.contains("Checking…")));
        assert!(!rows.iter().any(|row| row.contains("All detail")));
    }

    #[test]
    fn the_footer_names_the_move_keys_only_with_rows() {
        let with_rows = screen(&menu(vec![choice("All", true)]));
        assert!(with_rows.iter().any(|row| row.contains("j/k move")));

        let without = screen(&ConfirmPopup::new("Drop abc", "drop").intro("Subject"));
        assert!(
            without
                .iter()
                .any(|row| row.contains("Enter drop · Esc cancel"))
        );
        assert!(!without.iter().any(|row| row.contains("j/k move")));
    }
}
