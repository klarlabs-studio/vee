use super::*;

/// A review that cannot be read is not the same as one of other content: the
/// answer must not go on without it.
#[test]
fn an_unreadable_review_is_an_error_not_other_content() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.email=vee@example.com",
                "-c",
                "user.name=Vee test"
            ])
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("a.rs"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    let head = vee_git::head_oid(root).unwrap();
    let file = SnapshotFile {
        path: "a.rs".into(),
        mode: 0o100_644,
        content_digest: vee_core::digest(b"one\n"),
        status: "present".into(),
    };
    let change = |base: &str| {
        ChangeSet::from_entries(
            Some(base.into()),
            Some(head.clone()),
            "base_and_worktree",
            vec![file.clone()],
        )
    };
    assert!(patch(root, &change(&head), &file, &file, b"one\n").is_ok());
    let gone = change("0123456789012345678901234567890123456789");
    assert!(patch(root, &gone, &file, &file, b"one\n").is_err());
}
