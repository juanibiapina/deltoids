//! A theme change in a running TUI: each frame after it draws in the
//! colors of the new theme, also when the syntax theme name stays.

use super::test_support::*;
use crate::cli::browse::test_screen::{self, LEFT, RIGHT, WIDTH};
use deltoids::render_tui::rgb_to_color;
use deltoids::{ColorMode, Theme};
use ratatui::buffer::Buffer;
use ratatui::style::Color;

/// The light palette under the dark start's syntax theme name.
fn light_with_same_syntax_theme() -> Theme {
    Theme {
        syntax_theme_name: theme().syntax_theme_name,
        ..Theme::for_mode(ColorMode::Light)
    }
}

#[test]
fn a_new_palette_with_the_same_syntax_theme_redraws_the_diff_in_it() {
    let mut state = make_state(&[resolved("a.rs")]);
    let dark = theme();
    test_screen::settled_with(&mut state, &dark);
    let light = light_with_same_syntax_theme();

    let diff = backgrounds(&test_screen::settled_with(&mut state, &light), RIGHT..WIDTH);

    assert!(
        diff.contains(&rgb_to_color(light.diff_added_bg))
            && !diff.contains(&rgb_to_color(dark.diff_added_bg)),
        "{diff:?}"
    );
}

#[test]
fn a_new_palette_redraws_the_sidebar_in_it() {
    let mut state = make_state(&[resolved("a.rs")]);
    let dark = theme();
    test_screen::settled_with(&mut state, &dark);
    let light = light_with_same_syntax_theme();

    let sidebar = backgrounds(&test_screen::settled_with(&mut state, &light), 0..LEFT - 1);

    assert!(
        sidebar.contains(&rgb_to_color(light.selection_bg))
            && !sidebar.contains(&rgb_to_color(dark.selection_bg)),
        "{sidebar:?}"
    );
}

fn backgrounds(buffer: &Buffer, columns: std::ops::Range<u16>) -> Vec<Color> {
    let mut colors: Vec<Color> = columns
        .flat_map(|x| (0..buffer.area.height).map(move |y| buffer[(x, y)].bg))
        .collect();
    colors.sort_by_key(|color| format!("{color:?}"));
    colors.dedup();
    colors
}
