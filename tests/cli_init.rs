//! End-to-end test for `journaltui init <dir>`.
//!
//! We call the library entry point directly (no subprocess) — fast, and
//! avoids depending on a built binary. The contract under test comes from
//! `SPEC.md §4`.

use std::fs;
use std::process::Command;

use journaltui::cli::run_init;
use pretty_assertions::assert_eq;
use tempfile::tempdir;

#[test]
fn init_creates_files_and_commits_them() {
    let parent = tempdir().unwrap();
    let target = parent.path().join("newjournal");

    run_init(&target).expect("init runs cleanly");

    // Files present.
    assert!(target.join("journal.md").exists(), "journal.md missing");
    assert!(target.join(".gitignore").exists(), ".gitignore missing");
    // journal.md starts empty.
    let body = fs::read_to_string(target.join("journal.md")).unwrap();
    assert!(body.is_empty(), "journal.md should be empty, got {body:?}");

    // Git repo initialized and has exactly one commit with subject `init`.
    let log = run_git(&target, &["log", "--format=%s", "HEAD"]);
    assert_eq!(log, "init");

    // `.gitignore` is tracked (i.e., included in the init commit).
    let tree = run_git(&target, &["ls-tree", "--name-only", "HEAD"]);
    let tracked: Vec<&str> = tree.lines().collect();
    assert!(tracked.contains(&"journal.md"), "{tracked:?}");
    assert!(tracked.contains(&".gitignore"), "{tracked:?}");
}

#[test]
fn init_refuses_non_empty_directory() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("preexisting.txt"), "hi").unwrap();
    let err = run_init(dir.path()).unwrap_err();
    assert!(
        format!("{err}").contains("exists and is not empty"),
        "unexpected error: {err}"
    );
}

#[test]
fn init_succeeds_on_empty_existing_dir() {
    let dir = tempdir().unwrap();
    // The tempdir is created empty — this path should be accepted.
    run_init(dir.path()).expect("empty existing dir must be accepted");
    assert!(dir.path().join("journal.md").exists());
}

#[test]
fn init_creates_the_directory_if_missing() {
    let parent = tempdir().unwrap();
    let target = parent.path().join("nested").join("path").join("journal");
    run_init(&target).unwrap();
    assert!(target.is_dir());
    assert!(target.join("journal.md").exists());
}

fn run_git(cwd: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}
