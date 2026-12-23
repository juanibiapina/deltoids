pub mod config;
#[cfg(feature = "blob-resolve")]
pub mod content;
pub mod definitions;
mod engine;
#[cfg(feature = "blob-resolve")]
pub mod git;
mod highlight;
mod hunk_header;
mod intraline;
mod language;
mod line_map;
mod markdown;
pub mod parse;
pub mod render;
#[cfg(feature = "html")]
pub mod render_html;
#[cfg(feature = "ratatui")]
pub mod render_tui;
pub mod reverse;
mod scope;
mod symbols;
pub mod symlink;
mod syntax;
mod syntaxes;

#[cfg(not(target_arch = "wasm32"))]
pub use config::ThemeSettings;
pub use config::{
    ColorMode, SyntaxAssets, TOKYO_NIGHT_THEME_NAME, Theme, theme_by_name, theme_names,
};
pub use definitions::{
    Aspects, DefinitionChange, DefinitionDiff, DefinitionKind, Place, Status, TopLevelChange,
    Visibility,
};
pub use intraline::{EmphKind, EmphSection, LineEmphasis, compute_subhunk_emphasis};
pub use language::Language;
pub use line_map::LineMap;
pub use markdown::{BlockChange, BlockContent, MarkdownBlock, MarkdownDiff, MarkdownItem};
pub use scope::{Diff, DiffLine, Hunk, HunkRun, LineKind, ScopeNode};
pub use symbols::Symbols;
pub use symlink::SymlinkView;
pub use syntaxes::Syntax;
