//! A theme swap in a running TUI: each frame after it draws in the colors
//! of the new theme.

use super::test_support::*;
use super::*;
use crate::cli::browse::test_screen::{self, RIGHT, WIDTH};
use deltoids::render_tui::rgb_to_color;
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

/// Every background color in the right pane.
fn right_backgrounds(buffer: &Buffer) -> Vec<Color> {
    let mut colors: Vec<Color> = (RIGHT..WIDTH)
        .flat_map(|x| (0..buffer.area.height).map(move |y| buffer[(x, y)].bg))
        .collect();
    colors.sort_by_key(|color| format!("{color:?}"));
    colors.dedup();
    colors
}
