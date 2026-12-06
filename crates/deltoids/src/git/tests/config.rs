use super::*;

#[test]
fn a_config_section_lists_its_keys_in_file_order() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    repo.git(&["config", "deltoids.tui.vcs", "gitbutler"]);
    repo.git(&["config", "deltoids.tui.quitOnEsc", "false"]);
    repo.git(&["config", "deltoids.other.vcs", "git"]);

    assert_eq!(
        open(dir.path()).local_config_section("deltoids", "tui"),
        vec![
            ("vcs".to_string(), "gitbutler".to_string()),
            ("quitOnEsc".to_string(), "false".to_string()),
        ]
    );
}

#[test]
fn a_config_section_leaves_out_the_keys_of_an_included_file() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    let included = dir.path().join(".git/included");
    fs::write(&included, "[deltoids \"tui\"]\n\tvcs = gitbutler\n").unwrap();
    repo.git(&["config", "include.path", included.to_str().unwrap()]);

    assert_eq!(
        open(dir.path()).local_config_section("deltoids", "tui"),
        vec![]
    );
}
