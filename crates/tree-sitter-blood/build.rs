//! Compiles the vendored parser. On wasm, `cc` reads the compiler and the
//! sysroot from the environment (see `crates/deltoids-wasm/AGENTS.md`).

fn main() {
    let mut build = cc::Build::new();
    build.std("c11").include("src").warnings(false);
    for file in ["src/parser.c", "src/scanner.c"] {
        println!("cargo:rerun-if-changed={file}");
        build.file(file);
    }
    build.compile("tree-sitter-blood");
}
