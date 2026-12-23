//! The syntect syntaxes that detect and highlight files.
//!
//! They come from two sets: two-face's embedded dump, and the ones in
//! `assets/syntaxes/` that two-face does not have, which `build.rs`
//! compiles. The sets stay apart because adding a syntax to two-face's set
//! relinks all of it, which takes about 200 ms at startup.

use std::sync::OnceLock;

use syntect::easy::HighlightLines;
use syntect::highlighting::Theme as SyntectTheme;
use syntect::parsing::{SyntaxReference, SyntaxSet};

/// Compressed syntect dump of `assets/syntaxes/`, produced by `build.rs`.
static VENDORED_DUMP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vendored.syntaxdump"));

static TWO_FACE: OnceLock<SyntaxSet> = OnceLock::new();
static VENDORED: OnceLock<SyntaxSet> = OnceLock::new();

/// A syntax and the set it belongs to: syntect highlights a syntax only
/// through its own set.
#[derive(Clone, Copy)]
pub struct Syntax {
    pub set: &'static SyntaxSet,
    pub reference: &'static SyntaxReference,
}

impl Syntax {
    /// The syntax named `name`, such as `Rust`.
    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::find(|set| set.find_syntax_by_name(name))
    }

    /// The syntax for `extension`, or for a whole file name such as
    /// `Gemfile`.
    pub(crate) fn for_extension(extension: &str) -> Option<Self> {
        Self::find(|set| set.find_syntax_by_extension(extension))
    }

    /// The syntax a file's first line names: a shebang or a modeline.
    pub(crate) fn for_first_line(line: &str) -> Option<Self> {
        Self::find(|set| set.find_syntax_by_first_line(line))
    }

    /// The syntax a code fence's language word names.
    pub(crate) fn for_token(token: &str) -> Option<Self> {
        Self::find(|set| set.find_syntax_by_token(token))
    }

    pub(crate) fn plain_text() -> Self {
        let set = two_face_set();
        Self {
            set,
            reference: set.find_syntax_plain_text(),
        }
    }

    /// A highlighter at the start of a file.
    pub(crate) fn highlighter(self, theme: &'static SyntectTheme) -> HighlightLines<'static> {
        HighlightLines::new(self.reference, theme)
    }

    fn find(
        lookup: impl Fn(&'static SyntaxSet) -> Option<&'static SyntaxReference>,
    ) -> Option<Self> {
        [two_face_set, vendored_set].into_iter().find_map(|set| {
            let set = set();
            lookup(set).map(|reference| Self { set, reference })
        })
    }
}

fn two_face_set() -> &'static SyntaxSet {
    TWO_FACE.get_or_init(two_face::syntax::extra_newlines)
}

fn vendored_set() -> &'static SyntaxSet {
    VENDORED.get_or_init(|| syntect::dumps::from_binary(VENDORED_DUMP))
}

#[cfg(test)]
mod tests {
    use super::*;
    use syntect::parsing::{ParseState, ScopeStack};

    /// The innermost scope of each `word` in `source`, in order.
    fn scopes(source: &str, words: &[&str]) -> Vec<String> {
        let syntax = Syntax::named("Blood").expect("Blood");
        let mut state = ParseState::new(syntax.reference);
        let mut stack = ScopeStack::new();
        let mut scopes = vec![String::new(); source.len() + 1];
        let mut offset = 0;
        for line in source.split_inclusive('\n') {
            let mut at = 0;
            for (column, op) in state.parse_line(line, syntax.set).expect("parse") {
                scopes[offset + at..offset + column].fill(innermost(&stack));
                stack.apply(&op).expect("scope");
                at = column;
            }
            scopes[offset + at..offset + line.len()].fill(innermost(&stack));
            offset += line.len();
        }
        let mut from = 0;
        words
            .iter()
            .map(|word| {
                let at = from + source[from..].find(word).expect("word in source");
                from = at + word.len();
                scopes[at].clone()
            })
            .collect()
    }

    fn innermost(stack: &ScopeStack) -> String {
        stack
            .as_slice()
            .last()
            .map(ToString::to_string)
            .unwrap_or_default()
    }

    #[test]
    fn blood_colors_items_types_and_calls() {
        assert_eq!(
            scopes(
                "/// Doc\n@derive(Copy)\npub fn greet(n: u64) -> Option<str> {\n    let x = 0xFFu8\n}\n",
                &[
                    "/// Doc", "derive", "Copy", "pub", "fn", "greet", "u64", "Option", "let",
                    "0xFFu8"
                ],
            ),
            [
                "comment.line.documentation.blood",
                "entity.name.attribute.blood",
                "entity.name.type.blood",
                "storage.modifier.blood",
                "storage.type.blood",
                "entity.name.function.blood",
                "support.type.primitive.blood",
                "entity.name.type.blood",
                "keyword.other.blood",
                "constant.numeric.blood",
            ]
        );
    }

    #[test]
    fn blood_strings_end_after_nested_interpolation() {
        assert_eq!(
            scopes(
                "let a = \"x ${f({ \"}\" })} // y\"\nlet b = r#\"q\" $n\"#\nlet c = \"\"\"\n  $n text\n  \"\"\"\nreturn\n",
                &[
                    "x ", "f", "}", "// y", "let", "$n", "let", "$n", "text", "return"
                ],
            ),
            [
                "string.quoted.double.blood",
                "entity.name.function.blood",
                "string.quoted.double.blood",
                "string.quoted.double.blood",
                "keyword.other.blood",
                "string.quoted.double.raw.blood",
                "keyword.other.blood",
                "variable.interpolation.blood",
                "string.quoted.triple.blood",
                "keyword.control.blood",
            ]
        );
    }
}
