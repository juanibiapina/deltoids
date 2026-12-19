//! The Status panel: the one side panel, drawn like `but status`.
//!
//! The uncommitted changes come first, under `╭┄ [uncommitted]`, as the
//! working tree's file tree. The branches follow ([`History`]): each
//! stack's branches with their commits, closed by the common base, then
//! the other branches. Both sections share one pane and one cursor.
//!
//! - The sections scroll as one list, with one scrollbar: the header,
//!   the file rows, the closing `┊` row, then the branch rows
//!   ([`reveal`] keeps the cursor's row in view).
//! - `j`/`k` past a section's last or first row move the cursor into the
//!   other section; `g`/`G` go to the top or bottom of the whole panel.
//! - The section under the cursor owns every other key and drives the
//!   main view, through its own [`Panel`].
//! - A branch's commit list, opened with `Enter` on a branch outside the
//!   stacks, covers the whole column until `Esc`.

use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use deltoids::Theme;
use deltoids::render_tui::rgb_to_color;

use super::files::{FilesMode, Snapshot};
use super::history::History;
use super::mode::{AppCommand, BackgroundWork, CommandTarget, DrawBudget};
use super::pane;
use super::panel::Panel;

/// One list section of the Status pane, drawn without chrome of its own.
pub(super) trait Section: Panel {
    /// Rows of its list.
    fn list_rows(&self) -> usize;

    /// Draw the list's rows from `first` on into `body`, without a
    /// scrollbar, keeping `first` as its scroll for clicks. The selected
    /// row is highlighted only when `cursor_here`.
    fn draw_list(&mut self, frame: &mut Frame<'_>, list: ListArea, theme: &Theme);

    /// Index in the list of the selected row.
    fn selected_row(&self) -> usize;

    /// Move the selection for `mouse`, an unmodified `ScrollDown` or
    /// `ScrollUp` over the panel, wherever the pointer is.
    fn wheel(&mut self, mouse: MouseEvent, height: usize);

    /// What the pane's title row shows at its right while the cursor is
    /// here.
    fn footer(&self, theme: &Theme) -> Option<Line<'static>>;

    /// Whether the list has a row to select.
    fn has_selectable(&self) -> bool;

    /// Whether no row to select lies past the selection, below it when
    /// `down`.
    fn at_edge(&self, down: bool) -> bool;

    /// Select the first row to select, or the last unless `from_top`, in
    /// a list `height` rows tall.
    fn enter(&mut self, from_top: bool, height: usize);
}

/// Where a [`Section`] draws its list.
pub(super) struct ListArea {
    pub(super) body: Rect,
    /// The first list row to show.
    pub(super) first: usize,
    pub(super) cursor_here: bool,
    pub(super) focused: bool,
}

/// The section the cursor is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Changes,
    Branches,
}

/// The graph column left of the file rows.
const GUTTER: u16 = 2;

pub(super) struct StatusPanel {
    changes: FilesMode,
    branches: Option<History>,
    cursor: Part,
    /// The first row on screen of the list both sections make.
    scroll: usize,
    /// The pane's body at the last draw.
    body: Rect,
    /// The file rows at the last draw.
    changes_body: Rect,
    /// The branch rows at the last draw.
    branches_body: Rect,
    main_rect: Rect,
}

impl StatusPanel {
    pub(super) fn new(changes: FilesMode, branches: Option<History>) -> Self {
        let mut status = Self {
            changes,
            branches,
            cursor: Part::Changes,
            scroll: 0,
            body: Rect::default(),
            changes_body: Rect::default(),
            branches_body: Rect::default(),
            main_rect: Rect::default(),
        };
        status.settle();
        status
    }

    pub(super) fn changes(&self) -> &FilesMode {
        &self.changes
    }

    pub(super) fn changes_mut(&mut self) -> &mut FilesMode {
        &mut self.changes
    }

    pub(super) fn branches(&self) -> Option<&History> {
        self.branches.as_ref()
    }

    pub(super) fn branches_mut(&mut self) -> Option<&mut History> {
        self.branches.as_mut()
    }

    /// Show `changes` and `branches` in place of the current ones, with
    /// the cursor on the first change, or on the first branch without
    /// changes.
    pub(super) fn replace(&mut self, changes: FilesMode, branches: Option<History>) {
        self.changes = changes;
        self.branches = branches;
        self.cursor = Part::Changes;
        self.scroll = 0;
        self.settle();
    }

    /// The review `Enter` in the branches asked for since the last call.
    pub(super) fn take_review_request(&mut self) -> Option<Snapshot> {
        self.branches.as_mut()?.take_review_request()
    }

    /// Put the cursor on the first change, keys on the side panel.
    pub(super) fn focus_changes(&mut self) {
        self.set_cursor(Part::Changes, true);
        self.focus_main(false);
    }

    /// Move the cursor off a section with nothing to select, when the
    /// other has something.
    pub(super) fn settle(&mut self) {
        let other = self.other();
        if !self.has_selectable(self.cursor) && self.has_selectable(other) {
            self.set_cursor(other, true);
        }
    }

    fn other(&self) -> Part {
        match self.cursor {
            Part::Changes => Part::Branches,
            Part::Branches => Part::Changes,
        }
    }

    fn has_selectable(&self, part: Part) -> bool {
        self.section_ref(part).is_some_and(Section::has_selectable)
    }

    fn section(&mut self, part: Part) -> Option<&mut dyn Section> {
        match part {
            Part::Changes => Some(&mut self.changes),
            Part::Branches => self.branches.as_mut().map(|h| h as &mut dyn Section),
        }
    }

    fn section_ref(&self, part: Part) -> Option<&dyn Section> {
        match part {
            Part::Changes => Some(&self.changes),
            Part::Branches => self.branches.as_ref().map(|h| h as &dyn Section),
        }
    }

    /// The panel that owns keys and the main view: the commit list while
    /// it covers the column, else the section under the cursor.
    fn current(&mut self) -> &mut dyn Panel {
        let to_branches = self.cursor == Part::Branches || self.drilled_in();
        match &mut self.branches {
            Some(branches) if to_branches => branches,
            _ => &mut self.changes,
        }
    }

    fn current_ref(&self) -> &dyn Panel {
        match (self.cursor, &self.branches) {
            (_, Some(branches)) if branches.drilled_in() => branches,
            (Part::Branches, Some(branches)) => branches,
            _ => &self.changes,
        }
    }

    pub(super) fn drilled_in(&self) -> bool {
        self.branches.as_ref().is_some_and(History::drilled_in)
    }

    /// Move the cursor into `part`, on its first row or its last.
    fn set_cursor(&mut self, part: Part, from_top: bool) {
        let height = self.body.height as usize;
        if let Some(section) = self.section(part) {
            section.enter(from_top, height);
        }
        let old = self.cursor;
        self.cursor = part;
        if old != part
            && let Some(section) = self.section(old)
        {
            section.focus_main(false);
        }
    }

    /// Move the cursor into `part`, keeping that section's selection.
    fn jump(&mut self, part: Part) {
        if let Some(section) = self.section(self.cursor) {
            section.focus_main(false);
        }
        self.cursor = part;
    }

    /// Whether the cursor is in the branches.
    #[cfg(test)]
    pub(super) fn cursor_in_branches(&self) -> bool {
        self.cursor == Part::Branches
    }

    /// Keys while the side panel has focus. Moves across sections here;
    /// everything else goes to the section under the cursor.
    fn handle_side_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        match key {
            KeyCode::Char('g') | KeyCode::Home => self.set_cursor(self.first_part(), true),
            KeyCode::Char('G') | KeyCode::End => self.set_cursor(self.last_part(), false),
            KeyCode::Char('j') | KeyCode::Down if self.crosses(true) => {
                self.set_cursor(Part::Branches, true);
            }
            KeyCode::Char('k') | KeyCode::Up if self.crosses(false) => {
                self.set_cursor(Part::Changes, false);
            }
            _ => return self.current().handle_key(key, height),
        }
        AppCommand::Continue
    }

    /// The section that holds the panel's first row to select.
    fn first_part(&self) -> Part {
        if self.has_selectable(Part::Changes) {
            Part::Changes
        } else {
            Part::Branches
        }
    }

    /// The section that holds the panel's last row to select.
    fn last_part(&self) -> Part {
        if self.has_selectable(Part::Branches) {
            Part::Branches
        } else {
            Part::Changes
        }
    }

    /// Whether a move down (or up) leaves the cursor's section for the
    /// one below (or above).
    fn crosses(&self, down: bool) -> bool {
        let (from, to) = if down {
            (Part::Changes, Part::Branches)
        } else {
            (Part::Branches, Part::Changes)
        };
        self.cursor == from
            && self.section_ref(from).is_none_or(|s| s.at_edge(down))
            && self.has_selectable(to)
    }

    /// One unmodified wheel event over the side: a move down (or up)
    /// from the cursor, into the other section past the edge.
    fn wheel(&mut self, mouse: MouseEvent, down: bool, height: usize) {
        if self.crosses(down) {
            let part = if down { Part::Branches } else { Part::Changes };
            self.set_cursor(part, down);
        } else if let Some(section) = self.section(self.cursor) {
            section.wheel(mouse, height);
        }
    }

    /// The section whose rows lie under `position`.
    fn part_at(&self, position: Position) -> Option<Part> {
        let changes = Rect {
            x: self.changes_body.x.saturating_sub(GUTTER),
            width: self.changes_body.width + GUTTER,
            ..self.changes_body
        };
        if changes.contains(position) {
            Some(Part::Changes)
        } else if self.branches_body.contains(position) {
            Some(Part::Branches)
        } else {
            None
        }
    }

    /// `╭┄ [uncommitted]`, with `(no changes)` on a clean tree.
    fn header(&self, theme: &Theme) -> Line<'static> {
        let mut spans = vec![
            Span::raw("╭┄ ["),
            Span::styled(
                "uncommitted",
                Style::default().fg(rgb_to_color(theme.status_modified)),
            ),
            Span::raw("]"),
        ];
        if let Some(note) = self.changes.section_note() {
            let muted = Style::default().fg(rgb_to_color(theme.muted));
            spans.extend([Span::raw(" "), Span::styled(note, muted)]);
        }
        Line::from(spans)
    }

    /// The rows of the cursor's section in the panel's list: the
    /// cursor's row, from the header on while the cursor is on the first
    /// row to select, so the header shows along with it.
    fn cursor_rows(&self, file_rows: usize) -> Range<usize> {
        let start = match self.cursor {
            Part::Changes => 1,
            Part::Branches => file_rows + 2,
        };
        let section = self.section_ref(self.cursor);
        let row = start + section.map_or(0, Section::selected_row);
        let first = self.cursor == Part::Changes || self.first_part() == Part::Branches;
        let at_top = first && section.is_some_and(|s| s.at_edge(false));
        if at_top { 0..row + 1 } else { row..row + 1 }
    }

    /// Draw both sections into the pane's `body`, as one list scrolled
    /// to keep the cursor's row in view.
    fn draw_sections(
        &mut self,
        frame: &mut Frame<'_>,
        body: Rect,
        scrollbar_x: u16,
        focused: bool,
        theme: &Theme,
    ) {
        self.body = body;
        let file_rows = self.changes.list_rows();
        let branch_rows = self.branches.as_ref().map_or(1, Section::list_rows);
        let branches_start = file_rows + 2;
        let total = branches_start + branch_rows;
        let height = body.height as usize;
        let cursor_rows = self.cursor_rows(file_rows);
        self.scroll = reveal(self.scroll, height, cursor_rows.clone(), total);
        let window = self.scroll..self.scroll + height;
        // The screen rows of the panel's rows `rows`, clipped to the window.
        let place = |rows: Range<usize>| {
            let start = rows.start.max(window.start);
            let end = rows.end.min(window.end).max(start);
            let y = body.y + (start - window.start) as u16;
            (start, y, (end - start) as u16)
        };

        let buffer = frame.buffer_mut();
        if window.contains(&0) {
            buffer.set_line(body.x, body.y, &self.header(theme), body.width);
        }
        let (_, gutter_y, gutter_height) = place(1..branches_start);
        for y in gutter_y..gutter_y + gutter_height {
            buffer.set_string(body.x, y, "┊", Style::default());
        }
        let (start, y, height) = place(1..file_rows + 1);
        self.changes_body = Rect {
            x: body.x + GUTTER.min(body.width),
            y,
            width: body.width.saturating_sub(GUTTER),
            height,
        };
        let list = ListArea {
            body: self.changes_body,
            first: start - 1,
            cursor_here: self.cursor == Part::Changes,
            focused,
        };
        self.changes.draw_list(frame, list, theme);
        let (start, y, height) = place(branches_start..total);
        self.branches_body = Rect { y, height, ..body };
        let list = ListArea {
            body: self.branches_body,
            first: start - branches_start,
            cursor_here: self.cursor == Part::Branches,
            focused,
        };
        match self.branches.as_mut() {
            Some(branches) => branches.draw_list(frame, list, theme),
            None => {
                let muted = Style::default().fg(rgb_to_color(theme.muted));
                let message = Paragraph::new("Not a git repository.").style(muted);
                frame.render_widget(message, self.branches_body);
            }
        }
        let cursor_row = cursor_rows.end - 1;
        pane::draw_scrollbar_beside(frame, body, scrollbar_x, total, cursor_row, focused, theme);
    }
}

/// The first row on screen in a view `height` rows tall over `total`
/// rows, moved from `scroll` just enough to show `rows`, or their end
/// when they do not fit, and no further than the last row.
fn reveal(scroll: usize, height: usize, rows: Range<usize>, total: usize) -> usize {
    let mut scroll = scroll;
    if rows.end > scroll + height {
        scroll = rows.end.saturating_sub(height);
    }
    if rows.start < scroll {
        scroll = rows.start.max(rows.end.saturating_sub(height));
    }
    scroll.min(total.saturating_sub(height))
}

impl Panel for StatusPanel {
    fn label(&self) -> String {
        match &self.branches {
            Some(branches) if branches.drilled_in() => branches.label(),
            _ => "Status".to_string(),
        }
    }

    fn draw_side(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        title: Line<'static>,
        focused: bool,
        theme: &Theme,
    ) {
        if self.drilled_in() {
            let branches = self.branches.as_mut().expect("drilled in");
            branches.draw_side(frame, area, title, focused, theme);
            return;
        }
        let footer = self
            .section_ref(self.cursor)
            .and_then(|section| section.footer(theme));
        let badges = self.changes.section_badges(theme);
        let chrome = pane::Chrome::new(title, focused)
            .badges(badges)
            .footer(footer);
        let body = pane::draw(frame, area, chrome, theme);
        let scrollbar_x = area.right().saturating_sub(1);
        self.draw_sections(frame, body, scrollbar_x, focused, theme);
    }

    fn draw_main(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        focused: bool,
        theme: &Theme,
        budget: DrawBudget,
    ) {
        self.main_rect = area;
        self.current()
            .draw_main(frame, area, focused, theme, budget);
    }

    fn focus_main(&mut self, main: bool) {
        self.current().focus_main(main);
    }

    fn main_focused(&self) -> bool {
        self.current_ref().main_focused()
    }

    fn handle_key(&mut self, key: KeyCode, height: usize) -> AppCommand {
        if self.drilled_in() || self.main_focused() || self.captures_text_input() {
            return self.current().handle_key(key, height);
        }
        self.handle_side_key(key, height)
    }

    fn handle_key_event(&mut self, key: KeyEvent, height: usize) -> AppCommand {
        // An open editor sees every modifier: `Alt+Enter` is not `Enter`.
        if self.captures_text_input() {
            return self.current().handle_key_event(key, height);
        }
        if !key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        {
            return self.handle_key(key.code, height);
        }
        self.current().handle_key_event(key, height)
    }

    fn escape(&mut self) -> bool {
        self.current().escape()
    }

    /// The wheel over the side moves the cursor through both sections,
    /// as `j`/`k` do. Any other event over a section's rows moves the
    /// cursor there first.
    fn handle_mouse(&mut self, mouse: MouseEvent, height: usize) -> AppCommand {
        let position = Position::new(mouse.column, mouse.row);
        if self.drilled_in()
            || self.main_rect.contains(position)
            || mouse.kind == MouseEventKind::Moved
        {
            return self.current().handle_mouse(mouse, height);
        }
        let down = match mouse.kind {
            MouseEventKind::ScrollDown => Some(true),
            MouseEventKind::ScrollUp => Some(false),
            _ => None,
        };
        let modified = mouse
            .modifiers
            .intersects(KeyModifiers::SHIFT | KeyModifiers::CONTROL);
        if let Some(down) = down.filter(|_| !modified) {
            self.wheel(mouse, down, height);
            return AppCommand::Continue;
        }
        let Some(part) = self.part_at(position) else {
            return AppCommand::Continue;
        };
        if part != self.cursor && self.has_selectable(part) {
            self.jump(part);
        }
        self.current().handle_mouse(mouse, height)
    }

    fn background(&mut self, active: bool) -> BackgroundWork {
        let mut work = self.changes.background(active);
        if let Some(branches) = self.branches.as_mut() {
            let more = branches.background(active);
            work.changed |= more.changed | branches.show_reviews();
            work.pending |= more.pending;
        }
        work
    }

    fn reserves_key(&self, key: KeyCode) -> bool {
        self.current_ref().reserves_key(key)
    }

    fn captures_text_input(&self) -> bool {
        self.current_ref().captures_text_input()
    }

    fn report_copy(&mut self, result: Result<(), String>) {
        self.current().report_copy(result);
    }

    fn report_command(&mut self, result: Result<(), String>) {
        self.current().report_command(result);
    }

    fn report_edit(&mut self, result: Result<(), String>) {
        self.current().report_edit(result);
    }

    fn command_target(&self) -> Option<CommandTarget> {
        self.current_ref().command_target()
    }
}

#[cfg(test)]
mod tests {
    use super::reveal;

    #[test]
    fn the_view_holds_while_the_rows_are_in_it() {
        assert_eq!(reveal(5, 10, 7..8, 40), 5);
        assert_eq!(reveal(5, 10, 14..15, 40), 5);
    }

    #[test]
    fn the_view_moves_the_least_to_show_the_rows() {
        assert_eq!(reveal(5, 10, 15..16, 40), 6);
        assert_eq!(reveal(5, 10, 3..4, 40), 3);
    }

    #[test]
    fn rows_from_the_header_bring_it_into_view() {
        assert_eq!(reveal(5, 10, 0..2, 40), 0);
        assert_eq!(reveal(5, 10, 0..9, 40), 0);
    }

    #[test]
    fn rows_taller_than_the_view_show_their_end() {
        assert_eq!(reveal(0, 10, 0..15, 40), 5);
    }

    #[test]
    fn the_view_stops_at_the_last_row() {
        assert_eq!(reveal(30, 10, 31..32, 35), 25);
        assert_eq!(reveal(0, 10, 0..1, 4), 0);
    }
}
