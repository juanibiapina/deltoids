use super::*;
use std::cell::Cell;

#[test]
fn syntax_assets_after_theme_load_send_no_terminal_query() {
    let slot = OnceLock::new();
    theme_from_config(&slot, None, &ThemeConfig::default(), || {
        Some(ColorMode::Light)
    });

    let later_queries = Cell::new(0);
    syntax_theme_from_config(&slot, || {
        later_queries.set(later_queries.get() + 1);
        None
    });

    assert_eq!(later_queries.get(), 0);
}

#[test]
fn syntax_assets_use_the_mode_that_theme_load_found() {
    let slot = OnceLock::new();
    let theme = theme_from_config(&slot, None, &ThemeConfig::default(), || {
        Some(ColorMode::Light)
    });

    // A lost second reply falls back to dark.
    let assets_theme = syntax_theme_from_config(&slot, || None);

    assert_eq!(
        assets_theme.settings,
        theme_by_name(Some(&theme.syntax_theme_name)).settings
    );
}

#[test]
fn fixed_mode_sends_no_terminal_query() {
    for mode in [ColorMode::Light, ColorMode::Dark] {
        let slot = OnceLock::new();
        let queries = Cell::new(0);
        let detect = || {
            queries.set(queries.get() + 1);
            None
        };

        theme_from_config(&slot, Some(mode), &ThemeConfig::default(), detect);
        syntax_theme_from_config(&slot, detect);

        assert_eq!(queries.get(), 0, "{mode:?}");
    }
}

#[test]
fn assets_loaded_for_a_mode_are_shared_with_later_loads() {
    let for_mode = SyntaxAssets::load_for_mode(ColorMode::Dark).syntax_theme;

    assert!(std::ptr::eq(for_mode, SyntaxAssets::load().syntax_theme));
}

#[test]
fn parse_hex_color_parses_with_hash() {
    assert_eq!(parse_hex_color(&Some("#2a4556".into())), Some((42, 69, 86)));
}

#[test]
fn parse_hex_color_parses_without_hash() {
    assert_eq!(parse_hex_color(&Some("2a4556".into())), Some((42, 69, 86)));
}

#[test]
fn parse_hex_color_returns_none_for_invalid() {
    assert_eq!(parse_hex_color(&Some("invalid".into())), None);
    assert_eq!(parse_hex_color(&Some("#12".into())), None);
    assert_eq!(parse_hex_color(&None), None);
}

#[test]
fn for_mode_dark_matches_default() {
    assert_eq!(Theme::for_mode(ColorMode::Dark), Theme::default());
}

#[test]
fn resolve_color_mode_uses_explicit_mode_when_set() {
    assert_eq!(
        resolve_color_mode(Some(ColorMode::Light), None),
        ColorMode::Light
    );
}

#[test]
fn resolve_color_mode_falls_back_to_dark_when_nothing_known() {
    assert_eq!(resolve_color_mode(None, None), ColorMode::Dark);
}

#[test]
fn resolve_color_mode_uses_detected_mode_when_no_explicit() {
    assert_eq!(
        resolve_color_mode(None, Some(ColorMode::Light)),
        ColorMode::Light
    );
}

#[test]
fn resolve_color_mode_explicit_beats_detected() {
    assert_eq!(
        resolve_color_mode(Some(ColorMode::Dark), Some(ColorMode::Light)),
        ColorMode::Dark
    );
}

#[test]
fn resolve_theme_applies_field_overrides_on_top_of_palette() {
    let overlay = ThemeConfig {
        diff_added_bg: Some("#112233".into()),
        status_added: Some("#445566".into()),
        ..Default::default()
    };
    let theme = resolve_theme(ColorMode::Light, "GitHub", &overlay);
    // Override wins for the specified fields.
    assert_eq!(theme.diff_added_bg, (0x11, 0x22, 0x33));
    assert_eq!(theme.status_added, (0x44, 0x55, 0x66));
    // Other fields retain the light palette.
    let light = Theme::for_mode(ColorMode::Light);
    assert_eq!(theme.diff_deleted_bg, light.diff_deleted_bg);
    assert_eq!(theme.separator, light.separator);
    assert_eq!(theme.status_deleted, light.status_deleted);
    assert_eq!(theme.status_partial, light.status_partial);
}

#[test]
fn parse_theme_config_extracts_light_mode() {
    let toml = r#"
        [theme]
        mode = "light"
    "#;
    let (mode, _overlay) = parse_theme_config(toml).expect("valid TOML");
    assert_eq!(mode, Some(ColorMode::Light));
}

#[test]
fn parse_theme_config_extracts_dark_mode() {
    let toml = r#"
        [theme]
        mode = "dark"
    "#;
    let (mode, _overlay) = parse_theme_config(toml).expect("valid TOML");
    assert_eq!(mode, Some(ColorMode::Dark));
}

#[test]
fn parse_theme_config_treats_auto_as_no_explicit_mode() {
    let toml = r#"
        [theme]
        mode = "auto"
    "#;
    let (mode, _overlay) = parse_theme_config(toml).expect("valid TOML");
    assert_eq!(mode, None);
}

#[test]
fn parse_theme_config_returns_none_when_mode_absent() {
    let toml = r##"
        [theme]
        diff_added_bg = "#112233"
    "##;
    let (mode, overlay) = parse_theme_config(toml).expect("valid TOML");
    assert_eq!(mode, None);
    assert_eq!(overlay.diff_added_bg.as_deref(), Some("#112233"));
}

#[test]
fn parse_theme_config_rejects_unknown_mode() {
    let toml = r#"
        [theme]
        mode = "sepia"
    "#;
    assert!(parse_theme_config(toml).is_none());
}

#[test]
fn light_mode_uses_light_syntax_theme_fallback() {
    assert_eq!(default_syntax_theme_name(ColorMode::Light), "GitHub");
}

#[test]
fn dark_mode_uses_dark_syntax_theme_fallback() {
    assert_eq!(
        default_syntax_theme_name(ColorMode::Dark),
        "Monokai Extended"
    );
}

#[test]
fn for_mode_light_uses_light_diff_backgrounds() {
    let theme = Theme::for_mode(ColorMode::Light);
    assert_eq!(theme.diff_added_bg, (0xd0, 0xff, 0xd0));
    assert_eq!(theme.diff_added_emph_bg, (0xa0, 0xef, 0xa0));
    assert_eq!(theme.diff_deleted_bg, (0xff, 0xe0, 0xe0));
    assert_eq!(theme.diff_deleted_emph_bg, (0xff, 0xc0, 0xc0));
}

#[test]
fn default_theme_has_expected_values() {
    let theme = Theme::default();
    assert_eq!(theme.diff_added_bg, (32, 48, 59));
    assert_eq!(theme.diff_deleted_bg, (55, 34, 44));
    assert_eq!(theme.separator, (122, 162, 247));
    assert_eq!(theme.border, (122, 162, 247));
    assert_eq!(theme.status_added, (158, 206, 106));
    assert_eq!(theme.status_deleted, (247, 118, 142));
    assert_eq!(theme.status_partial, (224, 175, 104));
    assert_eq!(theme.status_copied, (125, 207, 255));
    assert_eq!(theme.status_typechange, (187, 154, 247));
}

#[test]
fn rgb_to_ansi_fg_produces_correct_sequence() {
    assert_eq!(rgb_to_ansi_fg(122, 162, 247), "\x1b[38;2;122;162;247m");
}

#[test]
fn rgb_to_ansi_bg_produces_correct_sequence() {
    assert_eq!(rgb_to_ansi_bg(32, 48, 59), "\x1b[48;2;32;48;59m");
}

#[test]
fn registry_lists_vendored_and_bundled_themes() {
    let names = theme_names();
    assert!(
        names.contains(&TOKYO_NIGHT_THEME_NAME),
        "registry must include the vendored Tokyo Night, got {names:?}"
    );
    // The bundled themes we rely on for defaults.
    assert!(names.contains(&"GitHub"));
    assert!(names.contains(&"Monokai Extended"));
    // Sorted and unique.
    let mut sorted = names.to_vec();
    sorted.sort_unstable();
    assert_eq!(names, sorted.as_slice());
}

#[test]
fn tokyo_night_loads_from_vendored_dump() {
    let theme = theme_by_name(Some(TOKYO_NIGHT_THEME_NAME));
    assert_eq!(theme.name.as_deref(), Some("TokyoNight"));
    // Background from assets/themes/tokyonight.tmTheme: #1a1b26.
    let bg = theme
        .settings
        .background
        .expect("tokyonight has a background");
    assert_eq!((bg.r, bg.g, bg.b), (0x1a, 0x1b, 0x26));
}

#[test]
fn distinct_names_resolve_to_distinct_themes() {
    let tokyo = theme_by_name(Some(TOKYO_NIGHT_THEME_NAME));
    let github = theme_by_name(Some("GitHub"));
    assert_ne!(
        tokyo.settings.background, github.settings.background,
        "Tokyo Night and GitHub should differ in background"
    );
}

#[test]
fn syntax_theme_precedence_falls_back_to_mode_default() {
    // No key: dark → Monokai Extended, light → GitHub.
    assert_eq!(
        resolve_syntax_theme_from(&ThemeConfig::default(), ColorMode::Dark),
        "Monokai Extended"
    );
    assert_eq!(
        resolve_syntax_theme_from(&ThemeConfig::default(), ColorMode::Light),
        "GitHub"
    );
}

#[test]
fn syntax_theme_precedence_unknown_names_degrade() {
    // An unknown explicit key falls through to the mode default.
    let name = resolve_syntax_theme_from(&syntax_theme_key("Nope"), ColorMode::Light);
    assert_eq!(name, "GitHub");
}

#[test]
fn parse_theme_config_extracts_syntax_theme_key() {
    let toml = r#"
        [theme]
        syntax_theme = "TokyoNight"
    "#;
    let (_mode, overlay) = parse_theme_config(toml).expect("valid TOML");
    assert_eq!(overlay.syntax_theme.as_deref(), Some("TokyoNight"));
}

#[test]
fn unknown_and_none_fall_back_to_default() {
    // Byte-identical to the pre-registry global default, so unspecified /
    // unknown themes never drift the TUI/pager/serve output.
    let default = default_syntax_theme();
    assert_eq!(theme_by_name(None).settings, default.settings);
    assert_eq!(
        theme_by_name(Some("no-such-theme-xyz")).settings,
        default.settings
    );
}

fn loaded_syntax_theme(toml: &str, detected: Option<ColorMode>) -> String {
    loaded_theme(toml, detected).syntax_theme_name
}

fn loaded_theme(toml: &str, detected: Option<ColorMode>) -> Theme {
    let (explicit, overlay) = parse_theme_config(toml).expect("a valid config");
    theme_from_config(&OnceLock::new(), explicit, &overlay, || detected)
}

#[test]
fn a_pair_key_beats_syntax_theme_for_its_mode() {
    let toml = r#"
        [theme]
        syntax_theme = "TokyoNight"
        syntax_theme_light = "Solarized (light)"
    "#;

    assert_eq!(
        loaded_syntax_theme(toml, Some(ColorMode::Light)),
        "Solarized (light)"
    );
}

#[test]
fn a_pair_picks_the_name_of_each_mode() {
    let toml = r#"
        [theme]
        syntax_theme_light = "Solarized (light)"
        syntax_theme_dark = "Solarized (dark)"
    "#;

    assert_eq!(
        loaded_syntax_theme(toml, Some(ColorMode::Light)),
        "Solarized (light)"
    );
    assert_eq!(
        loaded_syntax_theme(toml, Some(ColorMode::Dark)),
        "Solarized (dark)"
    );
}

#[test]
fn an_unknown_pair_name_degrades_to_syntax_theme_then_the_mode_default() {
    let with_syntax_theme = r#"
        [theme]
        syntax_theme = "TokyoNight"
        syntax_theme_light = "Nope"
    "#;
    let pair_only = r#"
        [theme]
        syntax_theme_light = "Nope"
    "#;

    assert_eq!(
        loaded_syntax_theme(with_syntax_theme, Some(ColorMode::Light)),
        "TokyoNight"
    );
    assert_eq!(
        loaded_syntax_theme(pair_only, Some(ColorMode::Light)),
        "GitHub"
    );
}

fn syntax_theme_key(name: &str) -> ThemeConfig {
    ThemeConfig {
        syntax_theme: Some(name.to_string()),
        ..ThemeConfig::default()
    }
}

#[test]
fn the_mode_without_a_pair_key_uses_syntax_theme_then_its_default() {
    let with_syntax_theme = r#"
        [theme]
        syntax_theme = "TokyoNight"
        syntax_theme_light = "Solarized (light)"
    "#;
    let pair_only = r#"
        [theme]
        syntax_theme_light = "Solarized (light)"
    "#;

    assert_eq!(
        loaded_syntax_theme(with_syntax_theme, Some(ColorMode::Dark)),
        "TokyoNight"
    );
    assert_eq!(
        loaded_syntax_theme(pair_only, Some(ColorMode::Dark)),
        "Monokai Extended"
    );
}

#[test]
fn syntax_theme_alone_applies_in_both_modes() {
    let toml = r#"
        [theme]
        syntax_theme = "TokyoNight"
    "#;

    for mode in [ColorMode::Light, ColorMode::Dark] {
        assert_eq!(
            loaded_syntax_theme(toml, Some(mode)),
            "TokyoNight",
            "{mode:?}"
        );
    }
}

#[test]
fn a_failed_detection_picks_the_dark_name() {
    let toml = r#"
        [theme]
        syntax_theme_light = "Solarized (light)"
        syntax_theme_dark = "Solarized (dark)"
    "#;

    assert_eq!(loaded_syntax_theme(toml, None), "Solarized (dark)");
}

#[test]
fn one_terminal_query_picks_both_the_palette_and_the_syntax_theme() {
    let (explicit, overlay) = parse_theme_config(
        r#"
        [theme]
        syntax_theme_light = "Solarized (light)"
        syntax_theme_dark = "Solarized (dark)"
    "#,
    )
    .expect("a valid config");
    let queries = Cell::new(0);

    let theme = theme_from_config(&OnceLock::new(), explicit, &overlay, || {
        queries.set(queries.get() + 1);
        Some(ColorMode::Light)
    });

    assert_eq!(queries.get(), 1);
    assert_eq!(theme.diff_added_bg, (0xd0, 0xff, 0xd0));
    assert_eq!(theme.syntax_theme_name, "Solarized (light)");
}

/// Added, added emphasis, deleted and deleted emphasis backgrounds.
fn diff_backgrounds(theme: &Theme) -> [(u8, u8, u8); 4] {
    [
        theme.diff_added_bg,
        theme.diff_added_emph_bg,
        theme.diff_deleted_bg,
        theme.diff_deleted_emph_bg,
    ]
}

#[test]
fn tokyo_night_keeps_the_tokyo_night_diff_colors_in_dark_mode() {
    let toml = r#"
        [theme]
        syntax_theme_dark = "TokyoNight"
    "#;

    let theme = loaded_theme(toml, Some(ColorMode::Dark));

    assert_eq!(
        diff_backgrounds(&theme),
        [(32, 48, 59), (44, 90, 102), (55, 34, 44), (113, 49, 55)]
    );
}

#[test]
fn dark_themes_other_than_tokyo_night_get_the_delta_dark_diff_colors() {
    let solarized = r#"
        [theme]
        syntax_theme_dark = "Solarized (dark)"
    "#;
    let delta_dark = [
        (0x00, 0x28, 0x00),
        (0x00, 0x60, 0x00),
        (0x3f, 0x00, 0x01),
        (0x90, 0x10, 0x11),
    ];

    for toml in [solarized, ""] {
        let theme = loaded_theme(toml, Some(ColorMode::Dark));
        assert_eq!(
            diff_backgrounds(&theme),
            delta_dark,
            "{}",
            theme.syntax_theme_name
        );
    }
}

#[test]
fn light_mode_keeps_the_light_diff_colors_for_every_theme() {
    let light = [
        (0xd0, 0xff, 0xd0),
        (0xa0, 0xef, 0xa0),
        (0xff, 0xe0, 0xe0),
        (0xff, 0xc0, 0xc0),
    ];

    for name in ["TokyoNight", "Solarized (light)", "GitHub"] {
        let toml = format!("[theme]\nsyntax_theme_light = \"{name}\"");
        let theme = loaded_theme(&toml, Some(ColorMode::Light));
        assert_eq!(diff_backgrounds(&theme), light, "{name}");
    }
}

#[test]
fn a_hex_override_beats_the_delta_dark_diff_colors() {
    let toml = r##"
        [theme]
        syntax_theme_dark = "Solarized (dark)"
        diff_added_bg = "#112233"
    "##;

    let theme = loaded_theme(toml, Some(ColorMode::Dark));

    assert_eq!(
        diff_backgrounds(&theme),
        [
            (0x11, 0x22, 0x33),
            (0x00, 0x60, 0x00),
            (0x3f, 0x00, 0x01),
            (0x90, 0x10, 0x11),
        ]
    );
}
