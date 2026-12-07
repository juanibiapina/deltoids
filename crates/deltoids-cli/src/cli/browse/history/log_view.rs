//! The branch log in the main view: the selected branch's pull request
//! header and commits, scrolled by keys and the wheel.

use crossterm::event::{KeyCode, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

use deltoids::Theme;

use super::super::pane;
use super::super::scroll::SCROLL_STEP_LARGE;

/// Scroll state of the branch log. History builds the lines; this keeps
/// where they start on screen.
#[derive(Debug, Default)]
pub(super) struct LogView {
    /// First line on screen.
    scroll: usize,
    /// Lines at the last draw.
    len: usize,
}

impl LogView {
    /// Back to the top, for a new selection.
    pub(super) fn reset(&mut self) {
        self.scroll = 0;
    }

    /// Scroll for `key` in a pane `height` rows tall: j/k and arrows one
    /// line, J/K `SCROLL_STEP_LARGE`, PgDn/PgUp a page, g/Home top,
    /// G/End bottom. Clamps against the line count of the last draw, so a
    /// burst of keys before the next draw stops at the last line. Other
    /// keys do nothing.
    pub(super) fn handle_key(&mut self, key: KeyCode, height: usize) {
        let page = height.max(1);
        let max = self.max_scroll(page);
        self.scroll = match key {
            KeyCode::Char('j') | KeyCode::Down => self.scroll.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll.saturating_sub(1),
            KeyCode::Char('J') => self.scroll.saturating_add(SCROLL_STEP_LARGE),
            KeyCode::Char('K') => self.scroll.saturating_sub(SCROLL_STEP_LARGE),
            KeyCode::PageDown => self.scroll.saturating_add(page),
            KeyCode::PageUp => self.scroll.saturating_sub(page),
            KeyCode::Char('g') | KeyCode::Home => 0,
            KeyCode::Char('G') | KeyCode::End => max,
            _ => return,
        }
        .min(max);
    }

    /// Scroll one line for a wheel event in a pane `height` rows tall.
    /// Other mouse events do nothing.
    pub(super) fn handle_mouse(&mut self, mouse: MouseEvent, height: usize) {
        match mouse.kind {
            MouseEventKind::ScrollDown => self.handle_key(KeyCode::Down, height),
            MouseEventKind::ScrollUp => self.handle_key(KeyCode::Up, height),
            _ => {}
        }
    }

    /// Draw `lines` in `area` with `chrome`, from the scroll clamped
    /// against `lines.len()` and the body height.
    pub(super) fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        chrome: pane::Chrome,
        mut lines: Vec<Line<'static>>,
        theme: &Theme,
    ) {
        self.len = lines.len();
        let height = pane::body_height(area).max(1);
        self.scroll = self.scroll.min(self.max_scroll(height));
        lines.drain(..self.scroll);
        let body = pane::draw(frame, area, chrome, theme);
        frame.render_widget(Paragraph::new(lines), body);
    }

    /// The largest scroll in a pane `height` rows tall. It puts the last
    /// line on the bottom row, and is 0 when the log fits, as `max_scroll`
    /// in `files/diff_pane.rs` does.
    fn max_scroll(&self, height: usize) -> usize {
        self.len.saturating_sub(height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const WIDTH: u16 = 30;
    const HEIGHT: u16 = 10;
    const LINES: usize = 40;

    fn area() -> Rect {
        Rect::new(0, 0, WIDTH, HEIGHT)
    }

    fn page() -> usize {
        pane::body_height(area())
    }

    /// Draw a log of `LINES` lines and return the number of the first
    /// one on screen.
    fn first_line(view: &mut LogView) -> usize {
        let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
        let lines: Vec<Line<'static>> = (0..LINES)
            .map(|i| Line::from(format!("line {i}")))
            .collect();
        terminal
            .draw(|frame| {
                let chrome = pane::Chrome::new(Line::from("Log"), false);
                view.draw(frame, area(), chrome, lines, &Theme::default());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .find_map(|row| {
                let (_, rest) = row.split_once("line ")?;
                rest.split_whitespace().next()?.parse().ok()
            })
            .expect("a log line on screen")
    }

    /// A view drawn once and then scrolled by `keys`.
    fn scrolled(keys: &[KeyCode]) -> LogView {
        let mut view = LogView::default();
        first_line(&mut view);
        for &key in keys {
            view.handle_key(key, page());
        }
        view
    }

    #[test]
    fn reset_returns_to_the_top() {
        let mut view = scrolled(&[KeyCode::Char('J'), KeyCode::Char('J')]);
        assert_eq!(first_line(&mut view), 2 * SCROLL_STEP_LARGE);

        view.reset();

        assert_eq!(first_line(&mut view), 0);
    }

    #[test]
    fn page_down_and_up_move_one_page() {
        let mut view = scrolled(&[KeyCode::PageDown]);
        assert_eq!(first_line(&mut view), page());

        view.handle_key(KeyCode::PageUp, page());

        assert_eq!(first_line(&mut view), 0);
    }

    #[test]
    fn g_and_home_go_to_the_top_and_capital_g_and_end_to_the_bottom() {
        let bottom = LINES - page();
        for end in [KeyCode::Char('G'), KeyCode::End] {
            let mut view = scrolled(&[end]);
            assert_eq!(first_line(&mut view), bottom, "{end:?}");
        }
        for top in [KeyCode::Char('g'), KeyCode::Home] {
            let mut view = scrolled(&[KeyCode::End, top]);
            assert_eq!(first_line(&mut view), 0, "{top:?}");
        }
    }
}
