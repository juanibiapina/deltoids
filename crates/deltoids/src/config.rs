//! Configuration loading for deltoids.
//!
//! Loads theme settings from `$XDG_CONFIG_HOME/deltoids/config.toml`.
//! Also provides syntax highlighting asset loading.

use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::env;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::OnceLock;

#[cfg(not(target_arch = "wasm32"))]
use serde::Deserialize;
use syntect::highlighting::Theme as SyntectTheme;
use syntect::parsing::{SyntaxReference, SyntaxSet};
#[cfg(not(target_arch = "wasm32"))]
use terminal_colorsaurus::{QueryOptions, ThemeMode, theme_mode};

/// Whether the surrounding terminal is light or dark.
///
/// Determines which built-in palette [`Theme::for_mode`] returns and is the
/// signal we use to pick a default syntax theme too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    Light,
    Dark,
}

/// Theme colors used by deltoids rendering.
///
/// All colors are stored as RGB tuples `(r, g, b)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Theme {
    /// Background for added diff lines.
    pub diff_added_bg: (u8, u8, u8),
    /// Background for emphasized (intraline) added regions.
    pub diff_added_emph_bg: (u8, u8, u8),
    /// Background for deleted diff lines.
    pub diff_deleted_bg: (u8, u8, u8),
    /// Background for emphasized (intraline) deleted regions.
    pub diff_deleted_emph_bg: (u8, u8, u8),
    /// Background for a definition whose lines changed (an added one uses
    /// `diff_added_bg`, a removed one `diff_deleted_bg`).
    pub definition_changed_bg: (u8, u8, u8),
    /// Separator line color (file headers).
    pub separator: (u8, u8, u8),
    /// Border color (breadcrumb boxes, inactive panes).
    pub border: (u8, u8, u8),
    /// Active border color (focused panes).
    pub border_active: (u8, u8, u8),
    /// Line number color.
    pub line_number: (u8, u8, u8),
    /// Muted text color (metadata, help).
    pub muted: (u8, u8, u8),
    /// Background color for selected items.
    pub selection_bg: (u8, u8, u8),
    /// Foreground for added status (staged column, `+N` counts, added files).
    pub status_added: (u8, u8, u8),
    /// Foreground for deleted status (worktree column, `-N` counts, deletes).
    pub status_deleted: (u8, u8, u8),
    /// Foreground for modified status (piped-diff fallback letter).
    pub status_modified: (u8, u8, u8),
    /// Foreground for partial-stage tint (name/dir yellow) and renames.
    pub status_partial: (u8, u8, u8),
    /// Foreground for copied status (piped-diff fallback letter).
    pub status_copied: (u8, u8, u8),
    /// Foreground for type-change status (piped-diff fallback letter).
    pub status_typechange: (u8, u8, u8),
    /// Registry name of the syntax theme used to color diff bodies and
    /// breadcrumbs. Resolved by [`Theme::load`] (`[theme]
    /// syntax_theme_light` or `syntax_theme_dark` key of the mode →
    /// `syntax_theme` key → mode default) and passed to
    /// [`crate::theme_by_name`] by the renderers. `default`/`for_mode` set the
    /// mode default so a plain `Theme::default()` stays self-consistent.
    pub syntax_theme_name: String,
}

impl Default for Theme {
    fn default() -> Self {
        // Tokyo Night inspired RGB values, with the dark diff backgrounds of
        // delta 0.23.0 (`src/color.rs`).
        Self {
            diff_added_bg: (0x00, 0x28, 0x00),        // #002800
            diff_added_emph_bg: (0x00, 0x60, 0x00),   // #006000
            diff_deleted_bg: (0x3f, 0x00, 0x01),      // #3f0001
            diff_deleted_emph_bg: (0x90, 0x10, 0x11), // #901011
            definition_changed_bg: (55, 48, 34),      // #373022
            separator: (122, 162, 247),               // #7aa2f7
            border: (122, 162, 247),                  // #7aa2f7
            border_active: (255, 150, 108),           // #ff966c
            line_number: (122, 162, 247),             // #7aa2f7
            muted: (86, 95, 137),                     // #565f89
            selection_bg: (45, 63, 118),              // #2d3f76
            status_added: (158, 206, 106),            // #9ece6a
            status_deleted: (247, 118, 142),          // #f7768e
            status_modified: (247, 118, 142),         // #f7768e
            status_partial: (224, 175, 104),          // #e0af68
            status_copied: (125, 207, 255),           // #7dcfff
            status_typechange: (187, 154, 247),       // #bb9af7
            syntax_theme_name: default_syntax_theme_name(ColorMode::Dark).to_string(),
        }
    }
}

impl Theme {
    /// Built-in palette for the given [`ColorMode`].
    ///
    /// `Dark` returns the same RGBs as [`Theme::default`]. `Light` returns a
    /// pastel-on-cream palette inspired by delta's defaults.
    pub fn for_mode(mode: ColorMode) -> Self {
        match mode {
            ColorMode::Dark => Self::default(),
            ColorMode::Light => Self {
                diff_added_bg: (0xd0, 0xff, 0xd0),
                diff_added_emph_bg: (0xa0, 0xef, 0xa0),
                diff_deleted_bg: (0xff, 0xe0, 0xe0),
                diff_deleted_emph_bg: (0xff, 0xc0, 0xc0),
                definition_changed_bg: (0xff, 0xf4, 0xd0),
                // Chrome accents stay the saturated Tokyo Night blue/orange;
                // they read on cream as well as on the dark default.
                separator: (122, 162, 247),
                border: (122, 162, 247),
                border_active: (255, 150, 108),
                line_number: (122, 162, 247),
                muted: (113, 121, 158),
                selection_bg: (212, 222, 252),
                // Status foregrounds match the dark palette; they read on
                // cream as well as on the dark default.
                status_added: (158, 206, 106),
                status_deleted: (247, 118, 142),
                status_modified: (247, 118, 142),
                status_partial: (224, 175, 104),
                status_copied: (125, 207, 255),
                status_typechange: (187, 154, 247),
                syntax_theme_name: default_syntax_theme_name(ColorMode::Light).to_string(),
            },
        }
    }

    /// Load theme by combining config file, terminal detection, and built-in palettes.
    ///
    /// Resolution order for the palette:
    ///   1. `[theme] mode = "light"|"dark"` in `$XDG_CONFIG_HOME/deltoids/config.toml`.
    ///   2. `mode = "auto"` (default): query the terminal via
    ///      [`terminal_colorsaurus`].
    ///   3. Fall back to [`ColorMode::Dark`].
    ///
    /// Per-field hex overrides in the same `[theme]` section then patch the
    /// chosen palette.
    ///
    /// The mode also sets the default syntax theme, as
    /// [`SyntaxAssets::load_for_mode`] does. So after this call,
    /// [`SyntaxAssets::load`] sends no second terminal query.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load() -> Self {
        ThemeSettings::load().theme()
    }
}

/// The `[theme]` section of `config.toml` and the color mode it resolves
/// to: what [`Theme::load`] reads before it builds the [`Theme`].
#[cfg(not(target_arch = "wasm32"))]
pub struct ThemeSettings {
    mode: ColorMode,
    config: ThemeConfig,
}

#[cfg(not(target_arch = "wasm32"))]
impl ThemeSettings {
    /// Read `config.toml` and resolve the color mode, as [`Theme::load`]
    /// does. The terminal query runs here, and only for `mode = "auto"`.
    pub fn load() -> Self {
        let text = read_user_config().unwrap_or_default();
        settings_from_config(&SYNTAX_THEME, &text, detect_color_mode)
    }

    /// The settings of the `config.toml` body `text`, which falls back to
    /// the defaults when it does not parse. `detect` is the terminal query,
    /// and it runs only when the config sets no explicit mode.
    pub fn from_toml(text: &str, detect: impl FnOnce() -> Option<ColorMode>) -> Self {
        let (explicit, config) = parse_theme_config(text).unwrap_or_default();
        Self {
            mode: load_color_mode(explicit, detect),
            config,
        }
    }

    /// The settings of an empty `config.toml` in `mode`.
    pub fn for_mode(mode: ColorMode) -> Self {
        Self {
            mode,
            config: ThemeConfig::default(),
        }
    }

    /// The theme of these settings. It sends no terminal query.
    pub fn theme(&self) -> Theme {
        self.theme_with_syntax(&resolve_syntax_theme_from(&self.config, self.mode))
    }

    /// The theme that a start in the mode of the syntax theme `name` gives,
    /// with `name`. The `syntax_theme_light` key makes `name` light, and the
    /// `syntax_theme_dark` key makes it dark. Else the lightness of its
    /// background decides. A theme with no background keeps the mode. The
    /// mode stays for the next pick, and no terminal query runs.
    pub fn pick(&mut self, name: &str) -> Theme {
        self.mode = self.mode_of(name).unwrap_or(self.mode);
        self.theme_with_syntax(name)
    }

    fn mode_of(&self, name: &str) -> Option<ColorMode> {
        if self.config.syntax_theme_light.as_deref() == Some(name) {
            Some(ColorMode::Light)
        } else if self.config.syntax_theme_dark.as_deref() == Some(name) {
            Some(ColorMode::Dark)
        } else {
            mode_of_syntax_theme(name)
        }
    }

    /// The theme of these settings with the syntax theme `name` in place of
    /// the configured one. It sends no terminal query.
    fn theme_with_syntax(&self, name: &str) -> Theme {
        let mut theme = resolve_theme(self.mode, &self.config);
        theme.syntax_theme_name = name.to_string();
        theme
    }
}

/// The mode that the background of the syntax theme `name` suits, or
/// `None` when the theme sets no opaque background (the ANSI themes).
#[cfg(not(target_arch = "wasm32"))]
fn mode_of_syntax_theme(name: &str) -> Option<ColorMode> {
    let background = theme_by_name(Some(name))
        .settings
        .background
        .filter(|color| color.a == u8::MAX)?;
    let luminance = 0.2126 * f32::from(background.r)
        + 0.7152 * f32::from(background.g)
        + 0.0722 * f32::from(background.b);
    Some(if luminance > 127.5 {
        ColorMode::Light
    } else {
        ColorMode::Dark
    })
}

/// [`ThemeSettings::load`] without the file read and the terminal query:
/// `detect` runs only when the config sets no explicit mode. The mode also
/// fills the `syntax_theme` slot when it is empty.
#[cfg(not(target_arch = "wasm32"))]
fn settings_from_config(
    syntax_theme: &OnceLock<SyntectTheme>,
    text: &str,
    detect: impl FnOnce() -> Option<ColorMode>,
) -> ThemeSettings {
    let settings = ThemeSettings::from_toml(text, detect);
    syntax_theme_in(syntax_theme, || settings.mode);
    settings
}

/// The selected syntax-theme name for [`Theme::load`]: the first of the
/// `[theme] syntax_theme_light` or `syntax_theme_dark` key of `mode` and the
/// `syntax_theme` key that the registry ([`theme_names`]) knows, else the
/// light/dark mode default, so a typo degrades to the next name rather than a
/// broken theme. Split out from config IO so it is unit-testable.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_syntax_theme_from(overlay: &ThemeConfig, mode: ColorMode) -> String {
    let for_mode = match mode {
        ColorMode::Light => &overlay.syntax_theme_light,
        ColorMode::Dark => &overlay.syntax_theme_dark,
    };
    [for_mode, &overlay.syntax_theme]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .find(|name| theme_names().contains(name))
        .unwrap_or(default_syntax_theme_name(mode))
        .to_string()
}

/// Read the user's `[theme]` config, returning `(explicit_mode, overlay)`.
///
/// Returns `None` if the file is missing, unreadable, or fails to parse so
/// the caller can fall back to defaults silently.
#[cfg(not(target_arch = "wasm32"))]
fn read_user_theme_config() -> Option<(Option<ColorMode>, ThemeConfig)> {
    parse_theme_config(&read_user_config()?)
}

/// The text of the user's `config.toml`, or `None` when it is missing or
/// unreadable.
#[cfg(not(target_arch = "wasm32"))]
fn read_user_config() -> Option<String> {
    let path = config_file_path()?;
    fs::read_to_string(&path).ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn load_color_mode(
    explicit: Option<ColorMode>,
    detect: impl FnOnce() -> Option<ColorMode>,
) -> ColorMode {
    if let Some(mode) = explicit {
        mode
    } else {
        resolve_color_mode(None, detect())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_color_mode(explicit: Option<ColorMode>, detected: Option<ColorMode>) -> ColorMode {
    explicit.or(detected).unwrap_or(ColorMode::Dark)
}

#[cfg(not(target_arch = "wasm32"))]
fn detect_color_mode() -> Option<ColorMode> {
    theme_mode(QueryOptions::default()).ok().map(|m| match m {
        ThemeMode::Light => ColorMode::Light,
        ThemeMode::Dark => ColorMode::Dark,
    })
}

// Delta's defaults for syntax themes. Available on both targets so
// `Theme::default`/`Theme::for_mode` can set the mode default name.
const DEFAULT_DARK_SYNTAX_THEME: &str = "Monokai Extended";
const DEFAULT_LIGHT_SYNTAX_THEME: &str = "GitHub";

static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
static SYNTAX_THEME: OnceLock<SyntectTheme> = OnceLock::new();

/// Loaded syntax highlighting assets.
pub struct SyntaxAssets {
    pub syntax_set: &'static SyntaxSet,
    pub syntax_theme: &'static SyntectTheme,
}

impl SyntaxAssets {
    /// Load the bundled syntaxes and the default syntax theme.
    ///
    /// The theme follows `[theme] mode` (or terminal detection when mode is
    /// `auto`): Monokai Extended for dark, GitHub for light. When
    /// [`Theme::load`] or [`SyntaxAssets::load_for_mode`] ran first, the
    /// theme of that mode stays, and no terminal query runs.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load() -> Self {
        let syntax_set = SYNTAX_SET.get_or_init(bundled_syntax_set);

        let syntax_theme = syntax_theme_from_config(&SYNTAX_THEME, detect_color_mode);

        Self {
            syntax_set,
            syntax_theme,
        }
    }

    /// Load the bundled syntaxes and the dark default theme, with no
    /// filesystem access on wasm.
    #[cfg(target_arch = "wasm32")]
    pub fn load() -> Self {
        let syntax_set = SYNTAX_SET.get_or_init(bundled_syntax_set);

        let syntax_theme = syntax_theme_in(&SYNTAX_THEME, || ColorMode::Dark);

        Self {
            syntax_set,
            syntax_theme,
        }
    }

    /// Load the bundled syntaxes and the default syntax theme of `mode`,
    /// with no terminal query.
    ///
    /// The first load in the process sets the default syntax theme, and each
    /// later load returns it. When you know the mode, call this before the
    /// first [`SyntaxAssets::load`]. Then no load queries the terminal, which
    /// matters in raw mode, where the reply arrives as input.
    pub fn load_for_mode(mode: ColorMode) -> Self {
        Self {
            syntax_set: SYNTAX_SET.get_or_init(bundled_syntax_set),
            syntax_theme: syntax_theme_in(&SYNTAX_THEME, || mode),
        }
    }

    pub fn syntax_for_name(&self, name: Option<&str>) -> &'static SyntaxReference {
        name.and_then(|name| self.syntax_set.find_syntax_by_name(name))
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text())
    }
}

/// The default syntax theme of `mode` in `slot`. Only the first call fills
/// the slot, so `mode` runs at most once.
fn syntax_theme_in(
    slot: &OnceLock<SyntectTheme>,
    mode: impl FnOnce() -> ColorMode,
) -> &SyntectTheme {
    slot.get_or_init(|| registry_theme(default_syntax_theme_name(mode())))
}

/// [`SyntaxAssets::load`] without the terminal query: when `slot` is empty,
/// read the config mode, and run `detect` only for `auto`.
#[cfg(not(target_arch = "wasm32"))]
fn syntax_theme_from_config(
    slot: &OnceLock<SyntectTheme>,
    detect: impl FnOnce() -> Option<ColorMode>,
) -> &SyntectTheme {
    syntax_theme_in(slot, || {
        let (explicit, _) = read_user_theme_config().unwrap_or_default();
        load_color_mode(explicit, detect)
    })
}

// ---------------------------------------------------------------------------
// Syntax-theme registry
//
// One name-keyed registry of syntect themes from two-face's embedded dumps
// plus the vendored Tokyo Night converted to a dump by
// `build.rs`. Every renderer resolves its theme through [`theme_by_name`] as
// an explicit input; `None` / unknown fall back to today's global default so
// behaviour is byte-identical until a caller passes a real name.
// ---------------------------------------------------------------------------

/// Registry key for the vendored Tokyo Night theme. Matches the `name` field
/// inside `assets/themes/tokyonight.tmTheme`.
pub const TOKYO_NIGHT_THEME_NAME: &str = "TokyoNight";

/// Compressed syntect dump of the vendored Tokyo Night theme, produced by
/// `build.rs` from `assets/themes/tokyonight.tmTheme`. Loaded with
/// `from_binary` (dump-load) on both targets.
static TOKYO_NIGHT_DUMP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tokyonight.themedump"));

fn tokyo_night_theme() -> SyntectTheme {
    syntect::dumps::from_binary(TOKYO_NIGHT_DUMP)
}

struct ThemeRegistry {
    themes: HashMap<&'static str, SyntectTheme>,
    names: Vec<&'static str>,
}

static THEME_REGISTRY: OnceLock<ThemeRegistry> = OnceLock::new();

fn theme_registry() -> &'static ThemeRegistry {
    THEME_REGISTRY.get_or_init(build_theme_registry)
}

fn build_theme_registry() -> ThemeRegistry {
    let set = two_face::theme::extra();
    let mut themes: HashMap<&'static str, SyntectTheme> =
        two_face::theme::EmbeddedLazyThemeSet::theme_names()
            .iter()
            .map(|name| (name.as_name(), set.get(*name).clone()))
            .collect();

    // `or_insert_with` so a same-named
    // upstream theme (if any) does not get clobbered silently.
    themes
        .entry(TOKYO_NIGHT_THEME_NAME)
        .or_insert_with(tokyo_night_theme);

    let mut names: Vec<&'static str> = themes.keys().copied().collect();
    names.sort_unstable();
    ThemeRegistry { themes, names }
}

/// A registry theme the code names itself, such as a mode default.
fn registry_theme(name: &str) -> SyntectTheme {
    theme_registry()
        .themes
        .get(name)
        .cloned()
        .expect("default syntax themes are in the registry")
}

/// Today's global default syntax theme: the value the renderers used before
/// the theme became an explicit parameter. `theme_by_name(None)` returns this,
/// so unspecified/unknown themes are byte-identical to prior behaviour.
fn default_syntax_theme() -> &'static SyntectTheme {
    SyntaxAssets::load().syntax_theme
}

/// Resolve a syntax theme by registry name. `None` or an unknown name falls
/// back to [`default_syntax_theme`] (the mode default on native,
/// Monokai Extended on wasm), so callers that do not select a theme keep the
/// prior colors exactly.
pub fn theme_by_name(name: Option<&str>) -> &'static SyntectTheme {
    if let Some(name) = name
        && let Some(theme) = theme_registry().themes.get(name)
    {
        return theme;
    }
    default_syntax_theme()
}

/// All registry theme names, sorted. Backs the frontends' theme pickers.
pub fn theme_names() -> &'static [&'static str] {
    &theme_registry().names
}

/// The registry's `&'static` spelling of `name`, or `""` when unknown.
///
/// Lets a `Copy` cache key (e.g. the TUI's `CacheEpoch`) carry the theme
/// identity without owning a `String`: two epochs compare equal iff they
/// name the same registry theme. Unknown names collapse to `""`, which is
/// harmless because selection is always constrained to registry names.
pub fn theme_name_key(name: &str) -> &'static str {
    theme_names()
        .iter()
        .copied()
        .find(|candidate| *candidate == name)
        .unwrap_or("")
}

/// The bundled syntax set used for both highlighting and stable language
/// detection: two-face's embedded syntect dumps.
pub(crate) fn bundled_syntax_set() -> SyntaxSet {
    two_face::syntax::extra_newlines()
}

fn default_syntax_theme_name(mode: ColorMode) -> &'static str {
    match mode {
        ColorMode::Light => DEFAULT_LIGHT_SYNTAX_THEME,
        ColorMode::Dark => DEFAULT_DARK_SYNTAX_THEME,
    }
}

/// Resolve a [`Theme`] from a resolved color mode and user overrides.
///
/// Pure: takes whatever mode the caller has already resolved and patches
/// per-field hex overrides on top of the chosen built-in palette. The impure
/// orchestration (file IO, terminal probing) lives in [`Theme::load`].
#[cfg(not(target_arch = "wasm32"))]
fn resolve_theme(mode: ColorMode, overlay: &ThemeConfig) -> Theme {
    let base = Theme::for_mode(mode);
    apply_overlay(base, overlay)
}

#[cfg(not(target_arch = "wasm32"))]
fn apply_overlay(base: Theme, overlay: &ThemeConfig) -> Theme {
    Theme {
        diff_added_bg: parse_hex_color(&overlay.diff_added_bg).unwrap_or(base.diff_added_bg),
        diff_added_emph_bg: parse_hex_color(&overlay.diff_added_emph_bg)
            .unwrap_or(base.diff_added_emph_bg),
        diff_deleted_bg: parse_hex_color(&overlay.diff_deleted_bg).unwrap_or(base.diff_deleted_bg),
        diff_deleted_emph_bg: parse_hex_color(&overlay.diff_deleted_emph_bg)
            .unwrap_or(base.diff_deleted_emph_bg),
        definition_changed_bg: parse_hex_color(&overlay.definition_changed_bg)
            .unwrap_or(base.definition_changed_bg),
        separator: parse_hex_color(&overlay.separator).unwrap_or(base.separator),
        border: parse_hex_color(&overlay.border).unwrap_or(base.border),
        border_active: parse_hex_color(&overlay.border_active).unwrap_or(base.border_active),
        line_number: parse_hex_color(&overlay.line_number).unwrap_or(base.line_number),
        muted: parse_hex_color(&overlay.muted).unwrap_or(base.muted),
        selection_bg: parse_hex_color(&overlay.selection_bg).unwrap_or(base.selection_bg),
        status_added: parse_hex_color(&overlay.status_added).unwrap_or(base.status_added),
        status_deleted: parse_hex_color(&overlay.status_deleted).unwrap_or(base.status_deleted),
        status_modified: parse_hex_color(&overlay.status_modified).unwrap_or(base.status_modified),
        status_partial: parse_hex_color(&overlay.status_partial).unwrap_or(base.status_partial),
        status_copied: parse_hex_color(&overlay.status_copied).unwrap_or(base.status_copied),
        status_typechange: parse_hex_color(&overlay.status_typechange)
            .unwrap_or(base.status_typechange),
        // Carried through unchanged; [`Theme::load`] overwrites it with the
        // fully-resolved name (key of the mode → `syntax_theme` → mode
        // default).
        syntax_theme_name: base.syntax_theme_name,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default, Deserialize)]
struct ConfigFile {
    theme: Option<ThemeConfig>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default, Deserialize)]
struct ThemeConfig {
    /// `"light"`, `"dark"`, or `"auto"` (default).
    mode: Option<String>,
    /// Registry name of the syntax theme (e.g. `"TokyoNight"`, `"GitHub"`).
    /// Takes precedence over the mode default.
    syntax_theme: Option<String>,
    /// Registry name of the syntax theme in light mode. Takes precedence over
    /// `syntax_theme`.
    syntax_theme_light: Option<String>,
    /// Registry name of the syntax theme in dark mode. Takes precedence over
    /// `syntax_theme`.
    syntax_theme_dark: Option<String>,
    diff_added_bg: Option<String>,
    diff_added_emph_bg: Option<String>,
    diff_deleted_bg: Option<String>,
    diff_deleted_emph_bg: Option<String>,
    definition_changed_bg: Option<String>,
    separator: Option<String>,
    border: Option<String>,
    border_active: Option<String>,
    line_number: Option<String>,
    muted: Option<String>,
    selection_bg: Option<String>,
    status_added: Option<String>,
    status_deleted: Option<String>,
    status_modified: Option<String>,
    status_partial: Option<String>,
    status_copied: Option<String>,
    status_typechange: Option<String>,
}

/// Parse a deltoids `config.toml` body into `(explicit_mode, overlay)`.
///
/// `explicit_mode` is `Some` only when the user wrote `mode = "light"` or
/// `mode = "dark"`; `mode = "auto"`, missing, or absent `[theme]` all yield
/// `None` so the caller can fall back to detection.
///
/// Returns `None` on TOML parse failure or unknown mode strings, letting the
/// caller decide whether to ignore the file or surface an error.
#[cfg(not(target_arch = "wasm32"))]
fn parse_theme_config(text: &str) -> Option<(Option<ColorMode>, ThemeConfig)> {
    let config: ConfigFile = toml::from_str(text).ok()?;
    let overlay = config.theme.unwrap_or_default();
    let mode = match overlay.mode.as_deref() {
        None | Some("auto") => None,
        Some("light") => Some(ColorMode::Light),
        Some("dark") => Some(ColorMode::Dark),
        Some(_) => return None,
    };
    Some((mode, overlay))
}

/// Path to the deltoids `config.toml`, following XDG resolution
/// (`$XDG_CONFIG_HOME/deltoids/config.toml`, falling back to
/// `~/.config/deltoids/config.toml`). `None` when no config home can be
/// resolved. Exposed so the CLI reads the same file for its own sections
/// (e.g. `[[commands]]`) without duplicating the resolution logic.
#[cfg(not(target_arch = "wasm32"))]
pub fn config_file_path() -> Option<PathBuf> {
    let config_home = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;

    Some(config_home.join("deltoids").join("config.toml"))
}

/// Parse a hex color string like "#2a4556" into an RGB tuple.
#[cfg(not(target_arch = "wasm32"))]
fn parse_hex_color(s: &Option<String>) -> Option<(u8, u8, u8)> {
    let s = s.as_ref()?;
    let s = s.strip_prefix('#').unwrap_or(s);

    if s.len() != 6 {
        return None;
    }

    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;

    Some((r, g, b))
}

/// Convert RGB tuple to ANSI foreground escape sequence.
pub fn rgb_to_ansi_fg(r: u8, g: u8, b: u8) -> String {
    format!("\x1b[38;2;{};{};{}m", r, g, b)
}

/// Convert RGB tuple to ANSI background escape sequence.
pub fn rgb_to_ansi_bg(r: u8, g: u8, b: u8) -> String {
    format!("\x1b[48;2;{};{};{}m", r, g, b)
}

#[cfg(test)]
mod tests;
