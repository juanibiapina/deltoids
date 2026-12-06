use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn all_key_rows() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    KEY_SECTIONS.iter().flat_map(|s| s.rows.iter())
}

fn is_mouse_gesture(binding: &str) -> bool {
    let binding = binding.to_lowercase();
    ["click", "wheel", "drag", "point"]
        .iter()
        .any(|word| binding.contains(word))
}

fn commands() -> Vec<CustomCommand> {
    vec![
        CustomCommand {
            key: 'e',
            command: "dev tmux edit {{filename}}".into(),
            subprocess: false,
            description: "edit in a tmux pane".into(),
        },
        CustomCommand {
            key: 'E',
            command: "nvim {{filename}}".into(),
            subprocess: true,
            description: "edit inline".into(),
        },
    ]
}

/// Draw `popup` on a `width` x `height` terminal; one string per row.
fn draw(popup: &mut HelpPopup, width: u16, height: u16, commands: &[CustomCommand]) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|frame| popup.draw(frame, frame.area(), &theme, commands))
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

fn screen(width: u16, height: u16, commands: &[CustomCommand]) -> Vec<String> {
    draw(&mut HelpPopup::default(), width, height, commands)
}

/// Screen column where `title` starts, if it is drawn as a title row.
fn title_column(screen: &[String], title: &str) -> Option<usize> {
    screen.iter().find_map(|row| {
        let at = row.find(title)?;
        Some(row[..at].chars().count())
    })
}

#[test]
fn help_keys_document_clear_all_comments() {
    let clear = all_key_rows()
        .find(|(k, _)| *k == "D")
        .expect("help popup must document the clear-all binding");
    assert!(clear.1.contains("clear"));
}

#[test]
fn help_keys_document_q_as_a_quit_key() {
    let quit = all_key_rows()
        .find(|(_, d)| d.contains("quit"))
        .expect("help popup must document the quit binding");
    assert_eq!(quit.0, "q");
}

#[test]
fn the_branches_help_lists_each_lane_action_key() {
    let branches = KEY_SECTIONS
        .iter()
        .find(|s| s.title == "Branches")
        .expect("help popup must have a Branches section");
    assert_eq!(
        branches.rows,
        [
            ("r", "edit the commit's message / rename the lane"),
            ("m", "merge or move the lane / move the commit"),
            ("d", "discard / unapply / uncommit lane or commit"),
            ("o", "open the lane's pull request in the browser"),
        ]
    );
}

#[test]
fn mouse_gestures_live_only_in_the_mouse_section() {
    for (binding, _) in all_key_rows() {
        assert!(
            !is_mouse_gesture(binding),
            "{binding:?} is a mouse gesture listed among the keys"
        );
    }
    for (binding, _) in MOUSE_SECTION.rows {
        assert!(
            is_mouse_gesture(binding),
            "{binding:?} is a key listed in the mouse section"
        );
    }
}

#[test]
fn custom_commands_get_a_section_before_mouse() {
    let sections = help_sections(&commands());
    let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles[titles.len() - 2..], [CUSTOM_TITLE, "Mouse"]);
    let custom = &sections[sections.len() - 2];
    assert_eq!(
        custom.rows,
        [
            ("e".to_string(), "edit in a tmux pane".to_string()),
            ("E".to_string(), "edit inline (subprocess)".to_string()),
        ]
    );
}

#[test]
fn no_custom_commands_means_no_custom_section() {
    let sections = help_sections(&[]);
    assert!(sections.iter().all(|s| s.title != CUSTOM_TITLE));
    assert_eq!(sections.last().unwrap().title, "Mouse");
}

#[test]
fn a_tall_terminal_shows_one_column() {
    let screen = screen(100, 80, &commands());
    let general = title_column(&screen, "General").expect("General drawn");
    let mouse = title_column(&screen, "Mouse").expect("Mouse drawn");
    assert_eq!(general, mouse);
}

#[test]
fn a_wide_short_terminal_flows_sections_into_columns() {
    let screen = screen(220, 45, &commands());
    for section in help_sections(&commands()) {
        assert!(
            title_column(&screen, &section.title).is_some(),
            "{} is cut off",
            section.title
        );
    }
    let general = title_column(&screen, "General").unwrap();
    let mouse = title_column(&screen, "Mouse").unwrap();
    assert!(mouse > general, "Mouse should sit in a later column");
}

#[test]
fn a_short_narrow_terminal_scrolls_to_the_mouse_section() {
    let mut popup = HelpPopup::default();
    let first = draw(&mut popup, 100, 30, &[]);
    assert!(title_column(&first, "General").is_some());
    assert!(title_column(&first, "Mouse").is_none());
    assert!(
        first[3].contains("j/k to scroll"),
        "title hints at scrolling"
    );

    assert_eq!(popup.handle_key(KeyCode::Char('G')), HelpKey::Stay);
    let last = draw(&mut popup, 100, 30, &[]);
    assert!(title_column(&last, "Mouse").is_some());
    assert!(last.iter().any(|row| row.contains("Drag the divider")));

    popup.handle_key(KeyCode::Char('g'));
    let top = draw(&mut popup, 100, 30, &[]);
    assert_eq!(top, first);
}

#[test]
fn scrolling_stops_at_the_last_row() {
    let mut popup = HelpPopup::default();
    draw(&mut popup, 100, 30, &[]);
    popup.handle_key(KeyCode::Char('G'));
    let bottom = draw(&mut popup, 100, 30, &[]);
    popup.handle_key(KeyCode::Char('j'));
    assert_eq!(draw(&mut popup, 100, 30, &[]), bottom);
    popup.handle_key(KeyCode::Char('k'));
    assert_ne!(
        draw(&mut popup, 100, 30, &[]),
        bottom,
        "one k moves back up"
    );
}

#[test]
fn question_mark_and_esc_close_the_popup() {
    let mut popup = HelpPopup::default();
    assert_eq!(popup.handle_key(KeyCode::Char('?')), HelpKey::Close);
    assert_eq!(popup.handle_key(KeyCode::Esc), HelpKey::Close);
}

#[test]
fn other_keys_keep_the_popup_open() {
    let mut popup = HelpPopup::default();
    assert_eq!(popup.handle_key(KeyCode::Char('x')), HelpKey::Stay);
    assert_eq!(popup.handle_key(KeyCode::Char('j')), HelpKey::Stay);
}
