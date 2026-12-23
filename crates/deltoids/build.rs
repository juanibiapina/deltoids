//! Build-time conversion of vendored themes and syntaxes into syntect dumps.
//!
//! The vendored `assets/themes/*.tmTheme` plists are parsed here with
//! syntect's `plist-load` feature (host-only build dependency) and written to
//! `$OUT_DIR/<name>.themedump` as compressed syntect dumps. At runtime both
//! native and wasm builds `include_bytes!` and `from_binary` these dumps via
//! `dump-load` (enabled by `parsing`/`default-onig`), so no plist parser or
//! oniguruma is pulled into the wasm build.
//!
//! The `assets/syntaxes/*.sublime-syntax` files become one syntax set in
//! `$OUT_DIR/vendored.syntaxdump` the same way.

use std::path::Path;

use syntect::dumps::dump_binary;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSetBuilder;

fn main() {
    convert_theme("assets/themes/tokyonight.tmTheme", "tokyonight.themedump");
    convert_syntaxes("assets/syntaxes", "vendored.syntaxdump");
}

fn convert_syntaxes(src: &str, dump_name: &str) {
    println!("cargo:rerun-if-changed={src}");

    let mut builder = SyntaxSetBuilder::new();
    builder
        .add_from_folder(src, true)
        .unwrap_or_else(|e| panic!("failed to parse vendored syntaxes in {src}: {e}"));
    write_dump(&dump_binary(&builder.build()), dump_name);
}

fn convert_theme(src: &str, dump_name: &str) {
    println!("cargo:rerun-if-changed={src}");

    let theme = ThemeSet::get_theme(src)
        .unwrap_or_else(|e| panic!("failed to parse vendored theme {src}: {e}"));
    write_dump(&dump_binary(&theme), dump_name);
}

fn write_dump(dump: &[u8], dump_name: &str) {
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR set by cargo");
    let dest = Path::new(&out_dir).join(dump_name);
    std::fs::write(&dest, dump)
        .unwrap_or_else(|e| panic!("failed to write dump {}: {e}", dest.display()));
}
