//! A theme swap in a running TUI: each frame after it draws in the colors
//! of the new theme.

use super::test_support::*;
use super::*;
use crate::cli::browse::sidebar_width::Preference;
use crate::cli::browse::test_screen::{self, LEFT, PANE_HEIGHT, RIGHT, WIDTH};
use crate::cli::browse::theme_swap::LiveTheme;
use crate::cli::browse::{AppCommand, Shell};
use deltoids::render_tui::rgb_to_color;
use deltoids::{ColorMode, ThemeSettings};
use ratatui::buffer::Buffer;
use ratatui::style::Color;

#[test]
fn a_new_palette_with_the_same_syntax_theme_redraws_the_diff_in_it() {
    let mut state = make_state(&[resolved("a.rs")]);
    let first = theme();
    test_screen::settled_with(&mut state, &first);
    let next = Theme {
        diff_added_bg: (0x20, 0x30, 0x3b),
        diff_deleted_bg: (0x37, 0x22, 0x2c),
        ..theme()
    };

    let backgrounds = right_backgrounds(&test_screen::settled_with(&mut state, &next));

    assert!(
        backgrounds.contains(&rgb_to_color(next.diff_added_bg))
            && !backgrounds.contains(&rgb_to_color(first.diff_added_bg)),
        "{backgrounds:?}"
    );
}

#[test]
fn a_new_theme_redraws_the_sidebar_in_it() {
    let mut state = make_state(&[resolved("a.rs")]);
    let dark = theme();
    test_screen::settled_with(&mut state, &dark);
    let light = Theme::for_mode(ColorMode::Light);

    let backgrounds = left_backgrounds(&test_screen::settled_with(&mut state, &light));

    assert!(
        backgrounds.contains(&rgb_to_color(light.selection_bg))
            && !backgrounds.contains(&rgb_to_color(dark.selection_bg)),
        "{backgrounds:?}"
    );
}

#[test]
fn picking_tokyo_night_in_a_light_start_draws_it_in_dark_mode() {
    let mut theme = LiveTheme::new(ThemeSettings::from_toml("", || Some(ColorMode::Light)));
    let mut shell = shell_on(&theme);
    let mut state = make_state(&[resolved("a.rs")]);

    pick(&mut shell, &mut state, &mut theme, "TokyoNight");

    let frame = test_screen::settled_with(&mut state, &theme);
    let (diff, sidebar) = (right_backgrounds(&frame), left_backgrounds(&frame));
    assert!(
        diff.contains(&Color::Rgb(0x00, 0x28, 0x00)) && sidebar.contains(&Color::Rgb(45, 63, 118)),
        "diff: {diff:?}, sidebar: {sidebar:?}"
    );
}

/// The `[theme]` section of a user who pairs Solarized with the terminal.
const SOLARIZED_PAIR: &str = r#"
[theme]
mode = "auto"
syntax_theme_light = "Solarized (light)"
syntax_theme_dark = "Solarized (dark)"
"#;

#[test]
fn picking_the_light_theme_in_a_dark_start_draws_the_frame_of_a_light_start() {
    let mut theme = LiveTheme::new(ThemeSettings::from_toml(SOLARIZED_PAIR, || {
        Some(ColorMode::Dark)
    }));
    let mut shell = shell_on(&theme);
    let mut state = make_state(&[resolved("a.rs")]);
    test_screen::settled_with(&mut state, &theme);

    pick(&mut shell, &mut state, &mut theme, "Solarized (light)");

    let light_start = LiveTheme::new(ThemeSettings::from_toml(SOLARIZED_PAIR, || {
        Some(ColorMode::Light)
    }));
    assert_eq!(
        test_screen::settled_with(&mut state, &theme),
        test_screen::settled_with(&mut make_state(&[resolved("a.rs")]), &light_start)
    );
}

#[test]
fn picking_the_dark_theme_in_a_light_start_draws_the_frame_of_a_dark_start() {
    let mut theme = LiveTheme::new(ThemeSettings::from_toml(SOLARIZED_PAIR, || {
        Some(ColorMode::Light)
    }));
    let mut shell = shell_on(&theme);
    let mut state = make_state(&[resolved("a.rs")]);
    test_screen::settled_with(&mut state, &theme);

    pick(&mut shell, &mut state, &mut theme, "Solarized (dark)");

    let dark_start = LiveTheme::new(ThemeSettings::from_toml(SOLARIZED_PAIR, || {
        Some(ColorMode::Dark)
    }));
    assert_eq!(
        test_screen::settled_with(&mut state, &theme),
        test_screen::settled_with(&mut make_state(&[resolved("a.rs")]), &dark_start)
    );
}

#[test]
fn picking_a_theme_with_no_background_color_keeps_the_mode() {
    let mut theme = LiveTheme::new(ThemeSettings::from_toml(SOLARIZED_PAIR, || {
        Some(ColorMode::Light)
    }));
    let mut shell = shell_on(&theme);
    let mut state = make_state(&[resolved("a.rs")]);

    pick(&mut shell, &mut state, &mut theme, "ansi");

    let diff = right_backgrounds(&test_screen::settled_with(&mut state, &theme));
    assert!(diff.contains(&Color::Rgb(0xd0, 0xff, 0xd0)), "{diff:?}");
}

#[test]
fn picking_a_light_theme_that_the_config_does_not_name_draws_it_in_light_mode() {
    let mut theme = LiveTheme::new(ThemeSettings::from_toml(SOLARIZED_PAIR, || {
        Some(ColorMode::Dark)
    }));
    let mut shell = shell_on(&theme);
    let mut state = make_state(&[resolved("a.rs")]);

    pick(&mut shell, &mut state, &mut theme, "GitHub");

    let diff = right_backgrounds(&test_screen::settled_with(&mut state, &theme));
    assert!(diff.contains(&Color::Rgb(0xd0, 0xff, 0xd0)), "{diff:?}");
}

#[test]
fn the_config_key_of_a_theme_beats_its_background() {
    let config = r#"
        [theme]
        syntax_theme_light = "TokyoNight"
    "#;
    let mut theme = LiveTheme::new(ThemeSettings::from_toml(config, || Some(ColorMode::Dark)));
    let mut shell = shell_on(&theme);
    let mut state = make_state(&[resolved("a.rs")]);

    pick(&mut shell, &mut state, &mut theme, "TokyoNight");

    let diff = right_backgrounds(&test_screen::settled_with(&mut state, &theme));
    assert!(diff.contains(&Color::Rgb(0xd0, 0xff, 0xd0)), "{diff:?}");
}

/// A shell whose picker opens on the syntax theme of `theme`.
fn shell_on(theme: &Theme) -> Shell {
    Shell::new(
        Preference::seeded(200),
        200,
        theme.syntax_theme_name.clone(),
    )
}

/// Pick `name` in the `t` picker, and swap the theme as the event loop
/// does.
fn pick(shell: &mut Shell, state: &mut FilesMode, theme: &mut LiveTheme, name: &str) {
    let index = deltoids::theme_names()
        .iter()
        .position(|candidate| *candidate == name)
        .expect("a registry theme");
    shell.handle_key(state, KeyCode::Char('t'), PANE_HEIGHT);
    shell.handle_key(state, KeyCode::Char('g'), PANE_HEIGHT);
    for _ in 0..index {
        shell.handle_key(state, KeyCode::Char('j'), PANE_HEIGHT);
    }
    let AppCommand::SetSyntaxTheme(picked) = shell.handle_key(state, KeyCode::Enter, PANE_HEIGHT)
    else {
        panic!("Enter picks the theme under the cursor");
    };
    theme.pick(shell, picked);
}

/// Every background color in the right pane.
fn right_backgrounds(buffer: &Buffer) -> Vec<Color> {
    backgrounds(buffer, RIGHT..WIDTH)
}

/// Every background color in the left column.
fn left_backgrounds(buffer: &Buffer) -> Vec<Color> {
    backgrounds(buffer, 0..LEFT - 1)
}

fn backgrounds(buffer: &Buffer, columns: std::ops::Range<u16>) -> Vec<Color> {
    let mut colors: Vec<Color> = columns
        .flat_map(|x| (0..buffer.area.height).map(move |y| buffer[(x, y)].bg))
        .collect();
    colors.sort_by_key(|color| format!("{color:?}"));
    colors.dedup();
    colors
}
