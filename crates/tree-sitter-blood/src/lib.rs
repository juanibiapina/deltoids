//! The [Blood](https://github.com/anomalyco/blood) grammar for tree-sitter.
//!
//! No crate publishes it, so its generated C sources live here. See
//! `README.md` for where they come from and how to update them.

use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_blood() -> *const ();
}

/// The tree-sitter [`LanguageFn`] for this grammar.
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_blood) };

#[cfg(test)]
mod tests {
    #[test]
    fn parses_with_the_external_scanner() {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&super::LANGUAGE.into()).unwrap();
        let source = "fn greet(name: str) -> str { \"hi $name // ${name.len()}\" }\n";
        let tree = parser.parse(source, None).unwrap();
        assert!(!tree.root_node().has_error());
    }
}
