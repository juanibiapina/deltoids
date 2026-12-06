use super::opener;

#[test]
fn macos_opens_urls_with_open_and_other_systems_with_xdg_open() {
    for (os, program) in [
        ("macos", "open"),
        ("linux", "xdg-open"),
        ("freebsd", "xdg-open"),
    ] {
        assert_eq!(opener(os), program, "{os}");
    }
}
