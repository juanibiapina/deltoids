# tree-sitter-blood

The [Blood](https://github.com/anomalyco/blood) grammar for tree-sitter, as a
Rust crate. The C files in `src/` are copies; do not edit them.

| File | Source |
| --- | --- |
| `src/parser.c`, `src/tree_sitter/*.h` | [`anomalyco/tree-sitter-blood`](https://github.com/anomalyco/tree-sitter-blood) at `5386830613` |
| `src/scanner.c` | `editors/tree-sitter/src/scanner.c` in [`anomalyco/blood`](https://github.com/anomalyco/blood) at `55ee7b51` |

The scanner comes from the Blood repository because it has a fix that the
mirror did not have yet. Both commits have the same `grammar.js`, which
`parser.c` is generated from.

## Update

1. Copy `src/parser.c`, `src/scanner.c`, and `src/tree_sitter/*.h` from the
   mirror, and write its commit in the table above.
2. Copy the changes in Blood's `editors/textmate/blood.tmLanguage.json` to
   `crates/deltoids/assets/syntaxes/blood.sublime-syntax`, which colors the
   code.
3. Run `cargo test --workspace`.
