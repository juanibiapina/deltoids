use super::*;

fn fixture() -> (tempfile::TempDir, Fixture, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("a.txt"), original()).unwrap();
    fs::write(dir.path().join("b.txt"), "different\n").unwrap();
    fs::write(dir.path().join(".gitignore"), "ignored/\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "base");
    let wrapper = Repo::discover_at(dir.path()).unwrap();
    (dir, repo, wrapper)
}

fn original() -> String {
    (0..30).map(|n| format!("line {n}\n")).collect()
}

fn snapshot(repo: &Repo) -> WorkingTreeSnapshot {
    repo.working_tree_snapshot().unwrap()
}

#[test]
fn clean_unborn_and_detached() {
    let (dir, repo, wrapper) = fixture();
    let clean = snapshot(&wrapper);
    assert!(clean.patch.is_empty());
    assert!(clean.stages.is_empty());
    repo.git(&["checkout", "-q", "--detach"]);
    fs::write(dir.path().join("a.txt"), "detached edit\n").unwrap();
    assert!(!snapshot(&wrapper).patch.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    let wrapper = Repo::discover_at(dir.path()).unwrap();
    assert_eq!(
        snapshot(&wrapper).stages[0].unstaged,
        Some(StageChange::Untracked)
    );
    stage_all(&repo);
    assert_eq!(
        snapshot(&wrapper).stages[0].staged,
        Some(StageChange::Added)
    );
}

#[test]
fn staging_columns_survive_net_cancellation_and_external_index_writes() {
    let (dir, _repo, wrapper) = fixture();
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    let unstaged = snapshot(&wrapper);
    assert_eq!(unstaged.stages[0].staged, None);
    assert_eq!(unstaged.stages[0].unstaged, Some(StageChange::Modified));
    git_cli(dir.path(), &["add", "a.txt"]);
    let index = dir.path().join(".git/index");
    let before = fs::read(&index).unwrap();
    let modified = fs::metadata(&index).unwrap().modified().unwrap();
    let staged = snapshot(&wrapper);
    assert_eq!(staged.patch, unstaged.patch);
    assert_eq!(staged.stages[0].staged, Some(StageChange::Modified));
    assert_eq!(staged.stages[0].unstaged, None);
    assert_eq!(fs::read(&index).unwrap(), before);
    assert_eq!(fs::metadata(&index).unwrap().modified().unwrap(), modified);

    fs::write(dir.path().join("a.txt"), original()).unwrap();
    let cancelled = snapshot(&wrapper);
    assert!(cancelled.patch.is_empty());
    assert_eq!(cancelled.stages[0].staged, Some(StageChange::Modified));
    assert_eq!(cancelled.stages[0].unstaged, Some(StageChange::Modified));
    git_cli(dir.path(), &["reset", "-q", "HEAD", "--", "a.txt"]);
    assert!(snapshot(&wrapper).stages.is_empty());
}

#[test]
fn additions_deletions_and_recreation() {
    let (dir, repo, wrapper) = fixture();
    fs::create_dir(dir.path().join("ignored")).unwrap();
    fs::write(dir.path().join("ignored/file"), "ignored\n").unwrap();
    fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    let untracked = snapshot(&wrapper);
    assert_eq!(untracked.stages.len(), 1);
    assert_eq!(untracked.stages[0].unstaged, Some(StageChange::Untracked));
    stage_all(&repo);
    fs::write(dir.path().join("new.txt"), "new and edited\n").unwrap();
    let edited = snapshot(&wrapper);
    assert_eq!(edited.stages[0].staged, Some(StageChange::Added));
    assert_eq!(edited.stages[0].unstaged, Some(StageChange::Modified));
    fs::remove_file(dir.path().join("new.txt")).unwrap();
    assert_eq!(
        snapshot(&wrapper).stages[0].unstaged,
        Some(StageChange::Deleted)
    );
    git_cli(dir.path(), &["rm", "-q", "a.txt"]);
    fs::write(dir.path().join("a.txt"), "replacement\n").unwrap();
    let recreated = snapshot(&wrapper);
    let status = recreated.stages.iter().find(|s| s.path == "a.txt").unwrap();
    assert_eq!(status.staged, Some(StageChange::Deleted));
    assert_eq!(status.unstaged, Some(StageChange::Untracked));
}

#[test]
fn intent_to_add_files_show_as_new_files() {
    let (dir, _repo, wrapper) = fixture();
    fs::write(dir.path().join("f.txt"), "hi\n").unwrap();
    fs::write(dir.path().join("e.txt"), "").unwrap();
    fs::write(dir.path().join("gone.txt"), "gone\n").unwrap();
    git_cli(dir.path(), &["add", "-N", "f.txt", "e.txt", "gone.txt"]);
    fs::remove_file(dir.path().join("gone.txt")).unwrap();
    git_cli(dir.path(), &["rm", "-q", "--cached", "b.txt"]);
    git_cli(dir.path(), &["add", "-N", "b.txt"]);

    let snapshot = snapshot(&wrapper);

    let f = file_section(&snapshot.patch, "f.txt").expect("f.txt listed");
    assert!(f.contains("new file mode 100644"), "{f}");
    assert!(f.contains("+hi\n"), "{f}");
    let e = file_section(&snapshot.patch, "e.txt").expect("e.txt listed");
    assert!(e.contains("new file mode 100644"), "{e}");
    assert!(file_section(&snapshot.patch, "gone.txt").is_none());
    assert!(file_section(&snapshot.patch, "b.txt").is_none());
    let stages: Vec<_> = snapshot
        .stages
        .iter()
        .map(|s| (s.path.as_str(), s.staged, s.unstaged))
        .collect();
    assert_eq!(
        stages,
        [
            (
                "b.txt",
                Some(StageChange::Deleted),
                Some(StageChange::Added)
            ),
            ("e.txt", None, Some(StageChange::Added)),
            ("f.txt", None, Some(StageChange::Added)),
            ("gone.txt", None, Some(StageChange::Deleted)),
        ]
    );
}

#[test]
fn renames_in_each_column_ignore_diff_rename_configuration() {
    for config in ["true", "false", "copies"] {
        for (stage, edit) in [(false, false), (false, true), (true, false), (true, true)] {
            let (dir, repo, wrapper) = fixture();
            repo.git(&["config", "diff.renames", config]);
            fs::rename(dir.path().join("a.txt"), dir.path().join("new.txt")).unwrap();
            if edit {
                fs::write(dir.path().join("new.txt"), original() + "edit\n").unwrap();
            }
            if stage {
                stage_all(&repo);
            }
            let snapshot = snapshot(&wrapper);
            assert_eq!(snapshot.stages.len(), 1, "{config} {stage} {edit}");
            assert_eq!(snapshot.stages[0].path, "new.txt");
            assert_eq!(
                snapshot.stages[0].staged,
                stage.then_some(StageChange::Renamed)
            );
            assert_eq!(
                snapshot.stages[0].unstaged,
                (!stage).then_some(StageChange::Renamed)
            );
        }
    }
}

#[test]
fn chained_rename_preserves_the_existing_intermediate_status_key() {
    let (dir, repo, wrapper) = fixture();
    fs::rename(dir.path().join("a.txt"), dir.path().join("middle.txt")).unwrap();
    stage_all(&repo);
    fs::rename(dir.path().join("middle.txt"), dir.path().join("final.txt")).unwrap();
    let snapshot = snapshot(&wrapper);
    assert_eq!(snapshot.stages[0].path, "middle.txt");
    assert_eq!(snapshot.stages[0].staged, Some(StageChange::Renamed));
    assert_eq!(snapshot.stages[0].unstaged, Some(StageChange::Renamed));
}

#[test]
fn case_only_rename_uses_index_case_rules() {
    let (dir, repo, wrapper) = fixture();
    repo.git(&["config", "core.ignorecase", "true"]);
    fs::rename(dir.path().join("a.txt"), dir.path().join("temp.txt")).unwrap();
    fs::rename(dir.path().join("temp.txt"), dir.path().join("A.txt")).unwrap();
    snapshot(&wrapper);
}

#[cfg(unix)]
#[test]
fn type_change_and_binary_content() {
    let (dir, repo, wrapper) = fixture();
    fs::remove_file(dir.path().join("a.txt")).unwrap();
    std::os::unix::fs::symlink("b.txt", dir.path().join("a.txt")).unwrap();
    assert_eq!(
        snapshot(&wrapper).stages[0].unstaged,
        Some(StageChange::TypeChanged)
    );
    stage_all(&repo);
    assert_eq!(
        snapshot(&wrapper).stages[0].staged,
        Some(StageChange::TypeChanged)
    );
    fs::write(dir.path().join("b.txt"), b"\0binary\xff").unwrap();
    assert!(snapshot(&wrapper).patch.contains("Binary files"));
}

#[test]
fn submodule_and_filtered_content() {
    let dir = tempfile::tempdir().unwrap();
    setup_submodule_bump(dir.path());
    snapshot(&Repo::discover_at(dir.path()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    commit_filtered(dir.path(), "secret.txt", "hello\n");
    fs::write(dir.path().join("secret.txt"), "hello\nworld\n").unwrap();
    snapshot(&Repo::discover_at(dir.path()).unwrap());
}

#[test]
fn conflicts_preserve_existing_column_mapping() {
    let (dir, _repo, wrapper) = fixture();
    git_cli(dir.path(), &["checkout", "-qb", "other"]);
    fs::write(dir.path().join("a.txt"), "other\n").unwrap();
    git_cli(dir.path(), &["commit", "-qam", "other"]);
    git_cli(dir.path(), &["checkout", "-q", "-"]);
    fs::write(dir.path().join("a.txt"), "main\n").unwrap();
    git_cli(dir.path(), &["commit", "-qam", "main"]);
    let merge = std::process::Command::new("git")
        .args(["merge", "other"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(!merge.status.success());
    assert!(snapshot(&wrapper).stages.is_empty());
}

#[test]
fn damaged_head_is_not_an_empty_baseline() {
    let (dir, repo, wrapper) = fixture();
    let name = repo.git(&["symbolic-ref", "HEAD"]);
    fs::write(dir.path().join(".git").join(&name), "not-an-object-id\n").unwrap();
    let error = wrapper.working_tree_snapshot().unwrap_err();
    assert!(error.contains(&name), "{error}");
}

#[test]
fn many_changed_files_pair_both_columns() {
    let (dir, repo, wrapper) = fixture();
    for n in 0..1000 {
        fs::write(dir.path().join(format!("file-{n:04}")), "base\n").unwrap();
    }
    stage_all(&repo);
    commit_index(&repo, "many files");
    for n in 0..1000 {
        fs::write(dir.path().join(format!("file-{n:04}")), "base\nstaged\n").unwrap();
    }
    stage_all(&repo);
    for n in 0..1000 {
        fs::write(
            dir.path().join(format!("file-{n:04}")),
            "base\nstaged\nunstaged\n",
        )
        .unwrap();
    }
    let snapshot = snapshot(&wrapper);
    assert_eq!(snapshot.stages.len(), 1000);
    assert!(
        snapshot
            .stages
            .iter()
            .all(|s| s.staged == Some(StageChange::Modified)
                && s.unstaged == Some(StageChange::Modified))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn non_utf8_paths_are_paired_before_lossy_conversion() {
    use std::os::unix::ffi::OsStrExt;
    let (dir, repo, wrapper) = fixture();
    let name = std::ffi::OsStr::from_bytes(b"bad-\xff");
    fs::write(dir.path().join(name), "base\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "byte path");
    fs::write(dir.path().join(name), "staged\n").unwrap();
    stage_all(&repo);
    fs::write(dir.path().join(name), "unstaged\n").unwrap();
    let snapshot = snapshot(&wrapper);
    assert_eq!(snapshot.stages[0].staged, Some(StageChange::Modified));
    assert_eq!(snapshot.stages[0].unstaged, Some(StageChange::Modified));
}

fn patch_paths(patch: &str) -> Vec<&str> {
    patch
        .lines()
        .filter_map(|line| line.strip_prefix("diff --git a/"))
        .collect()
}

#[test]
fn split_patches_cover_only_files_with_both_columns() {
    let (dir, repo, wrapper) = fixture();
    let staged_text = original().replace("line 1\n", "line 1 staged\n");
    fs::write(dir.path().join("a.txt"), &staged_text).unwrap();
    fs::write(dir.path().join("b.txt"), "staged only\n").unwrap();
    stage_all(&repo);
    fs::write(
        dir.path().join("a.txt"),
        staged_text.replace("line 20\n", "line 20 unstaged\n"),
    )
    .unwrap();
    fs::write(dir.path().join("new.txt"), "untracked\n").unwrap();

    let snapshot = snapshot(&wrapper);

    assert_eq!(patch_paths(&snapshot.staged_patch), ["a.txt b/a.txt"]);
    assert_eq!(patch_paths(&snapshot.unstaged_patch), ["a.txt b/a.txt"]);
    assert!(snapshot.staged_patch.contains("+line 1 staged\n"));
    assert!(!snapshot.staged_patch.contains("unstaged"));
    assert!(snapshot.unstaged_patch.contains("-line 20\n"));
    assert!(snapshot.unstaged_patch.contains("+line 20 unstaged\n"));
    assert!(!snapshot.unstaged_patch.contains("+line 1 staged"));
}

#[test]
fn split_patches_are_empty_without_files_with_both_columns() {
    let (dir, repo, wrapper) = fixture();
    fs::write(dir.path().join("a.txt"), "staged\n").unwrap();
    stage_all(&repo);
    fs::write(dir.path().join("b.txt"), "unstaged\n").unwrap();
    let snapshot = snapshot(&wrapper);
    assert!(snapshot.staged_patch.is_empty());
    assert!(snapshot.unstaged_patch.is_empty());
}

#[test]
fn split_patches_keep_a_staged_rename_with_an_unstaged_edit() {
    let (dir, repo, wrapper) = fixture();
    fs::rename(dir.path().join("a.txt"), dir.path().join("new.txt")).unwrap();
    stage_all(&repo);
    fs::write(dir.path().join("new.txt"), original() + "edit\n").unwrap();
    let snapshot = snapshot(&wrapper);
    assert!(
        snapshot
            .staged_patch
            .contains("rename from a.txt\nrename to new.txt")
    );
    assert_eq!(patch_paths(&snapshot.unstaged_patch), ["new.txt b/new.txt"]);
    assert!(snapshot.unstaged_patch.contains("+edit\n"));
}

#[test]
fn an_absent_index_blob_lists_every_file() {
    let (dir, repo, wrapper) = fixture();
    fs::write(dir.path().join("good.txt"), "good\n").unwrap();
    fs::write(dir.path().join("bad.txt"), "bad\n").unwrap();
    stage_all(&repo);
    commit_index(&repo, "two files");
    fs::write(dir.path().join("good.txt"), "good edit\n").unwrap();
    let cacheinfo = format!("100644,{ABSENT},bad.txt");
    repo.git(&["update-index", "--cacheinfo", &cacheinfo]);

    let snapshot = snapshot(&wrapper);
    assert!(
        snapshot.patch.contains("+good edit\n"),
        "{}",
        snapshot.patch
    );
    for patch in [&snapshot.staged_patch, &snapshot.unstaged_patch] {
        let bad = file_section(patch, "bad.txt").expect("bad.txt listed");
        assert!(!bad.contains("@@"), "{bad}");
    }
    assert!(snapshot.unreadable.is_empty());
}

#[cfg(unix)]
#[test]
fn an_unreadable_untracked_file_lists_every_file() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, _repo, wrapper) = fixture();
    fs::write(dir.path().join("a.txt"), "edit\n").unwrap();
    let new = dir.path().join("new.txt");
    fs::write(&new, "secret\n").unwrap();
    fs::set_permissions(&new, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read(&new).is_ok();
    let result = wrapper.working_tree_snapshot();
    fs::set_permissions(&new, fs::Permissions::from_mode(0o644)).unwrap();
    if readable {
        return;
    }

    let snapshot = result.unwrap();
    let section = file_section(&snapshot.patch, "new.txt").expect("new.txt listed");
    assert!(
        section.contains("--- /dev/null\n+++ b/new.txt\n"),
        "{section}"
    );
    assert!(!section.contains("@@"), "{section}");
    assert!(snapshot.patch.contains("+edit\n"));
    let reason = &snapshot.unreadable["new.txt"];
    assert!(reason.contains("Permission denied"), "{reason}");
}
