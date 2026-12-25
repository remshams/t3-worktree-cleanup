//! Worktrees found through git instead of a thread, and `--repo`.

use crate::support::{Fixture, OLD, commit, git, manual_worktree, statuses};
use rusqlite::params;
use std::path::Path;
use std::process::Command;

#[test]
fn a_git_worktree_is_kept_while_another_worktree_is_inside_it() {
    let fixture = Fixture::new();
    let root = fixture.root();
    std::fs::write(root.join(".git/info/exclude"), "nested/\n").unwrap();
    let parent = manual_worktree(&root, &fixture.dir.path().join("parent"));
    age_git_records(&parent);
    let child = manual_worktree(&root, &parent.join("nested/child"));
    let used = fixture.worktree("used");
    fixture.thread("t1", &used, OLD);
    manual_worktree(&root, &used.join("nested/inside-used"));

    let (_, outcomes) = fixture.run(&["apply", "--older-than", "1d", "--force"]);
    let survived = child.exists();
    let reason = format!(
        "contains the worktree {}",
        child.canonicalize().unwrap().display()
    );
    std::fs::remove_dir_all(&child).unwrap();
    let (_, plan) = fixture.run(&["plan", "--older-than", "1d"]);

    assert!(survived);
    let kept = Fixture::entry(&outcomes, &parent);
    assert_eq!(kept["status"], "skipped");
    assert_eq!(kept["reasons"], serde_json::json!([reason]));
    assert_eq!(Fixture::entry(&outcomes, &used)["status"], "deleted");
    assert_eq!(
        Fixture::entry(&plan["worktrees"], &parent)["status"],
        "candidate"
    );
}

/// Sets the modification time of `file` in the worktree's git directory.
fn touch_git_file(worktree: &Path, file: &str, stamp: &str) {
    let git_dir = git(worktree, &["rev-parse", "--absolute-git-dir"]);
    let status = Command::new("touch")
        .args(["-t", stamp])
        .arg(Path::new(&git_dir).join(file))
        .status()
        .unwrap();
    assert!(status.success());
}

/// Makes git's records of the worktree look a year old: its reflog, its index
/// and HEAD's commit.
fn age_git_records(worktree: &Path) {
    let output = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(["commit", "--quiet", "--allow-empty", "-m", "old"])
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(output.status.success());
    for file in ["logs/HEAD", "index"] {
        touch_git_file(worktree, file, "202601010000");
    }
}

#[test]
fn worktree_without_threads_is_found_through_git() {
    let fixture = Fixture::new();
    let manual = manual_worktree(&fixture.root(), &fixture.dir.path().join("manual"));
    git(&manual, &["push", "--quiet", "origin", "manual"]);

    let fresh = fixture.plan();
    let (_, inactive) = fixture.run(&["plan", "--older-than", "0h"]);

    assert_eq!(fresh["recent"], 1);
    assert_eq!(fresh["worktrees"], serde_json::json!([]));
    let entry = Fixture::entry(&inactive["worktrees"], &manual);
    assert_eq!(entry["origin"], "git");
    assert_eq!(entry["project"], "demo");
    assert_eq!(entry["status"], "candidate");
    assert_eq!(entry["threads"], serde_json::json!([]));
    assert_eq!(entry["repository"], fixture.root().to_str().unwrap());
}

#[test]
fn worktrees_with_threads_keep_their_thread_activity() {
    let fixture = Fixture::new();
    let used = fixture.worktree("used");
    fixture.thread("t1", &used, OLD);

    let plan = fixture.plan();

    assert_eq!(plan["recent"], 0);
    assert_eq!(Fixture::entry(&plan["worktrees"], &used)["origin"], "t3");
}

#[test]
fn reflog_index_and_commit_each_count_as_git_activity() {
    let fixture = Fixture::new();
    let manual = manual_worktree(&fixture.root(), &fixture.dir.path().join("manual"));
    let recent = || fixture.run(&["plan", "--older-than", "1d"]).1["recent"].clone();

    age_git_records(&manual);
    assert_eq!(recent(), 0);
    for file in ["logs/HEAD", "index"] {
        touch_git_file(&manual, file, "209901010000");
        assert_eq!(recent(), 1, "{file}");
        touch_git_file(&manual, file, "202601010000");
    }
    git(
        &manual,
        &["commit", "--quiet", "--allow-empty", "-m", "new"],
    );
    touch_git_file(&manual, "logs/HEAD", "202601010000");
    touch_git_file(&manual, "index", "202601010000");
    assert_eq!(recent(), 1);
}

#[test]
fn checking_local_changes_does_not_count_as_activity() {
    let fixture = Fixture::new();
    let manual = manual_worktree(&fixture.root(), &fixture.dir.path().join("manual"));
    commit(&manual, "tracked.txt", "content");
    age_git_records(&manual);
    // A changed modification time makes `git status` want to refresh the index.
    std::fs::write(manual.join("tracked.txt"), "content").unwrap();

    let first = fixture.run(&["plan", "--older-than", "1d"]).1;
    let second = fixture.run(&["plan", "--older-than", "1d"]).1;

    assert_eq!(first["recent"], 0);
    assert_eq!(second["recent"], 0);
}

#[test]
fn local_changes_keep_a_worktree_without_threads_unless_forced() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let dirty = manual_worktree(&root, &fixture.dir.path().join("dirty"));
    git(&dirty, &["push", "--quiet", "origin", "dirty"]);
    std::fs::write(dirty.join("notes.txt"), "draft").unwrap();
    let ignored = manual_worktree(&root, &fixture.dir.path().join("ignored"));
    git(&ignored, &["push", "--quiet", "origin", "ignored"]);
    std::fs::write(root.join(".git/info/exclude"), "*.log\n").unwrap();
    std::fs::write(ignored.join("build.log"), "output").unwrap();
    let unpushed = manual_worktree(&root, &fixture.dir.path().join("unpushed"));
    commit(&unpushed, "a.txt", "a");
    std::fs::write(unpushed.join("b.txt"), "b").unwrap();
    std::fs::write(unpushed.join("c.txt"), "c").unwrap();

    let (_, plan) = fixture.run(&["plan", "--older-than", "0h"]);
    let (_, kept) = fixture.run(&["apply", "--older-than", "0h"]);
    let survived = dirty.exists() && unpushed.exists() && !ignored.exists();
    let (code, forced) = fixture.run(&["apply", "--older-than", "0h", "--force"]);

    let reasons = |path| Fixture::entry(&plan["worktrees"], path)["reasons"].clone();
    assert_eq!(
        reasons(&dirty),
        serde_json::json!(["1 file with uncommitted or untracked changes"])
    );
    assert_eq!(
        reasons(&unpushed),
        serde_json::json!([
            "1 commit not on any remote and not merged into origin/main; \
             2 files with uncommitted or untracked changes"
        ])
    );
    assert_eq!(
        Fixture::entry(&plan["worktrees"], &ignored)["status"],
        "candidate"
    );
    assert!(survived);
    assert_eq!(Fixture::entry(&kept, &dirty)["status"], "skipped");
    assert_eq!(code, 0);
    assert_eq!(Fixture::entry(&forced, &dirty)["status"], "deleted");
    assert!(!dirty.exists() && !unpushed.exists());
}

#[test]
fn local_changes_do_not_keep_a_t3_worktree() {
    let fixture = Fixture::new();
    let used = fixture.worktree("used");
    std::fs::write(used.join("notes.txt"), "draft").unwrap();
    fixture.thread("t1", &used, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "candidate");
}

#[test]
fn repo_adds_the_worktrees_of_another_repository() {
    let fixture = Fixture::new();
    let other = fixture.dir.path().join("other");
    let origin = fixture.origin();
    git(
        fixture.dir.path(),
        &["clone", "--quiet", origin.to_str().unwrap(), "other"],
    );
    let side = manual_worktree(&other, &fixture.dir.path().join("side"));
    let from_bare = fixture.dir.path().join("from-bare");
    git(
        &origin,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            from_bare.to_str().unwrap(),
            "main",
        ],
    );
    let args = [
        "plan",
        "--older-than",
        "0h",
        "--repo",
        other.to_str().unwrap(),
        "--repo",
        origin.to_str().unwrap(),
    ];

    let (_, plan) = fixture.run(&args);
    let (_, filtered) = fixture.run(&[&args[..], &["--project", "other"]].concat());

    let entry = Fixture::entry(&plan["worktrees"], &side);
    assert_eq!(entry["origin"], "git");
    assert_eq!(entry["project"], "other");
    assert_eq!(entry["status"], "candidate");
    assert_eq!(
        Fixture::entry(&plan["worktrees"], &from_bare)["project"],
        "origin.git"
    );
    assert_eq!(plan["worktrees"].as_array().unwrap().len(), 2);
    assert_eq!(
        statuses(&filtered["worktrees"]),
        [("side".into(), "candidate".into())]
    );
}

#[test]
fn deleted_branch_of_a_repo_worktree_restores_in_the_reported_repository() {
    let fixture = Fixture::new();
    let origin = fixture.origin();
    git(
        fixture.dir.path(),
        &["clone", "--quiet", origin.to_str().unwrap(), "other"],
    );
    let other = fixture.dir.path().join("other");
    let side = manual_worktree(&other, &fixture.dir.path().join("side"));
    let sha = git(&other, &["rev-parse", "side"]);

    let (code, outcomes) = fixture.run(&[
        "apply",
        "--older-than",
        "0h",
        "--repo",
        other.to_str().unwrap(),
        side.to_str().unwrap(),
    ]);

    assert_eq!(code, 0);
    let branch = &outcomes[0]["branch"];
    assert_eq!(branch["deleted"], true);
    let repository = Path::new(branch["repository"].as_str().unwrap());
    assert_eq!(repository, std::fs::canonicalize(&other).unwrap());
    git(repository, &["branch", "side", &sha]);
    assert_eq!(git(&other, &["rev-parse", "side"]), sha);
}

#[test]
fn repo_that_is_not_a_repository_is_an_error() {
    let fixture = Fixture::new();
    let nowhere = fixture.dir.path().join("nowhere");
    std::fs::create_dir(&nowhere).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_t3-worktree-cleanup"))
        .args(["plan", "--repo", nowhere.to_str().unwrap(), "--base-dir"])
        .arg(fixture.dir.path().join("t3"))
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot list the worktrees of --repo")
    );
}

#[test]
fn project_filter_matches_every_project_of_a_git_worktree() {
    let fixture = Fixture::new();
    let root = fixture.root();
    std::fs::create_dir(root.join("app")).unwrap();
    fixture
        .db
        .execute(
            "INSERT INTO projection_projects VALUES ('p2', 'app', ?1)",
            params![root.join("app").to_str().unwrap()],
        )
        .unwrap();
    manual_worktree(&root, &fixture.dir.path().join("manual"));

    let (_, plan) = fixture.run(&["plan", "--older-than", "0h", "--project", "p2"]);

    assert_eq!(
        statuses(&plan["worktrees"]),
        [("manual".into(), "candidate".into())]
    );
    assert_eq!(plan["worktrees"][0]["project"], "demo");
}

#[test]
fn project_roots_that_are_not_repositories_are_skipped() {
    let fixture = Fixture::new();
    fixture
        .db
        .execute(
            "INSERT INTO projection_projects VALUES ('p2', 'plain', '/nowhere')",
            [],
        )
        .unwrap();

    let plan = fixture.plan();

    assert_eq!(plan["worktrees"], serde_json::json!([]));
}

#[test]
fn a_linked_worktree_holding_a_project_root_or_repo_is_never_deleted() {
    let fixture = Fixture::new();
    let project = manual_worktree(&fixture.root(), &fixture.dir.path().join("project"));
    std::fs::create_dir(project.join("app")).unwrap();
    let given = manual_worktree(&fixture.root(), &fixture.dir.path().join("given"));
    manual_worktree(&fixture.root(), &fixture.dir.path().join("other"));
    fixture
        .db
        .execute(
            "INSERT INTO projection_projects VALUES ('p2', 'project', ?1)",
            params![project.join("app").to_str().unwrap()],
        )
        .unwrap();

    let (_, plan) = fixture.run(&[
        "plan",
        "--older-than",
        "0h",
        "--repo",
        given.to_str().unwrap(),
    ]);

    assert_eq!(
        statuses(&plan["worktrees"]),
        [("other".into(), "candidate".into())]
    );
}

#[test]
fn a_worktree_without_readable_git_records_counts_as_active() {
    let fixture = Fixture::new();
    let unborn = fixture.dir.path().join("unborn");
    git(
        &fixture.root(),
        &[
            "worktree",
            "add",
            "--quiet",
            "--orphan",
            "-b",
            "unborn",
            unborn.to_str().unwrap(),
        ],
    );
    let git_dir = git(&unborn, &["rev-parse", "--absolute-git-dir"]);
    std::fs::remove_file(Path::new(&git_dir).join("index")).unwrap();

    let plan = fixture.plan();

    assert_eq!(plan["recent"], 1);
    assert_eq!(plan["worktrees"], serde_json::json!([]));
}
