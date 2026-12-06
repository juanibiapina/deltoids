//! The theme of the running TUI, and the swap that the `t` picker asks for.

use std::ops::Deref;

use deltoids::{Theme, ThemeSettings};

use super::Shell;

/// The theme that the TUI draws with, and the settings that build it again
/// for another syntax theme.
pub(super) struct LiveTheme {
    settings: ThemeSettings,
    theme: Theme,
}

impl LiveTheme {
    pub(super) fn new(settings: ThemeSettings) -> Self {
        Self {
            theme: settings.theme(),
            settings,
        }
    }

    /// Swap in the theme of the syntax theme `name`.
    pub(super) fn pick(&mut self, shell: &mut Shell, name: &str) {
        let next = self.settings.theme_with_syntax(name);
        shell.set_theme(&mut self.theme, next);
    }
}

impl Deref for LiveTheme {
    type Target = Theme;

    fn deref(&self) -> &Theme {
        &self.theme
    }
}
