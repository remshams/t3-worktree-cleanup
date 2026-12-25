//! What `apply` deletes, skips and reports.

use crate::support::{
    Fixture, OLD, commit, git, manual_worktree, now, orphan, statuses, stray_orphan,
};
use rusqlite::params;

#[test]
fn apply_deletes_the_worktree_and_its_branch() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    fixture.thread("t1", &old, OLD);
    let sha = git(&fixture.root(), &["rev-parse", "old"]);

    let (code, outcomes) = fixture.run(&["apply", old.to_str().unwrap()]);

    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(outcomes[0]["branch"]["name"], "old");
    assert_eq!(
        outcomes[0]["branch"]["repository"],
        std::fs::canonicalize(fixture.root())
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_eq!(outcomes[0]["branch"]["sha"], sha.as_str());
    assert_eq!(outcomes[0]["branch"]["deleted"], true);
    assert!(!old.exists());
    assert_eq!(git(&fixture.root(), &["branch", "--list", "old"]), "");
}

#[test]
fn apply_deletes_a_worktree_named_through_a_symlink() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    let link = fixture.dir.path().join("link");
    std::os::unix::fs::symlink(&old, &link).unwrap();
    fixture.thread("t1", &link, OLD);
    let canonical = std::fs::canonicalize(&old).unwrap();

    let (code, outcomes) = fixture.run(&["apply", link.to_str().unwrap()]);

    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(outcomes[0]["path"], canonical.to_str().unwrap());
    assert!(!old.exists());
    let worktrees = git(&fixture.root(), &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("old"), "{worktrees}");
}

#[test]
fn apply_deletes_uncommitted_and_untracked_files() {
    let fixture = Fixture::new();
    let dirty = fixture.worktree("dirty");
    std::fs::write(dirty.join("tracked.txt"), "committed").unwrap();
    git(&dirty, &["add", "tracked.txt"]);
    git(&dirty, &["commit", "--quiet", "-m", "tracked"]);
    git(&dirty, &["push", "--quiet", "origin", "dirty"]);
    std::fs::write(dirty.join("tracked.txt"), "modified").unwrap();
    std::fs::write(dirty.join("staged.txt"), "staged").unwrap();
    git(&dirty, &["add", "staged.txt"]);
    std::fs::write(dirty.join("untracked.txt"), "draft").unwrap();
    fixture.thread("t1", &dirty, OLD);

    let (code, outcomes) = fixture.run(&["apply", dirty.to_str().unwrap()]);

    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(outcomes[0]["branch"]["deleted"], true);
    assert!(!dirty.exists());
}

#[test]
fn apply_skips_unpushed_commits_unless_forced() {
    let fixture = Fixture::new();
    let unpushed = fixture.worktree("unpushed");
    commit(&unpushed, "local.txt", "local");
    fixture.thread("t1", &unpushed, OLD);

    let (code, outcomes) = fixture.run(&["apply", unpushed.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "skipped");
    assert!(unpushed.exists());

    let sha = git(&unpushed, &["rev-parse", "HEAD"]);
    let (code, outcomes) = fixture.run(&["apply", "--force", unpushed.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(
        outcomes[0]["reasons"],
        serde_json::json!(["1 commit not on any remote and not merged into origin/main"])
    );
    assert_eq!(outcomes[0]["branch"]["name"], "unpushed");
    assert_eq!(outcomes[0]["branch"]["sha"], sha.as_str());
    assert!(!unpushed.exists());
}

#[test]
fn apply_without_paths_deletes_every_candidate() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    fixture.thread("t1", &old, OLD);
    let unpushed = fixture.worktree("unpushed");
    commit(&unpushed, "local.txt", "local");
    fixture.thread("t2", &unpushed, OLD);
    let fresh = fixture.worktree("fresh");
    fixture.thread("t3", &fresh, &now());

    let (code, outcomes) = fixture.run(&["apply"]);

    assert_eq!(code, 0);
    assert_eq!(
        statuses(&outcomes),
        [
            ("old".into(), "deleted".into()),
            ("unpushed".into(), "skipped".into())
        ]
    );
    assert!(!old.exists());
    assert!(unpushed.exists());
    assert!(fresh.exists());
}

#[test]
fn apply_without_paths_or_candidates_does_nothing() {
    let fixture = Fixture::new();
    let fresh = fixture.worktree("fresh");
    fixture.thread("t1", &fresh, &now());

    let (code, outcomes) = fixture.run(&["apply"]);

    assert_eq!(code, 0);
    assert_eq!(outcomes, serde_json::json!([]));
    assert!(fresh.exists());
}

#[test]
fn apply_without_paths_honours_the_project_filter() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    fixture.thread("t1", &old, OLD);

    let (code, outcomes) = fixture.run(&["apply", "--project", "other"]);
    assert_eq!(code, 0);
    assert_eq!(outcomes, serde_json::json!([]));
    assert!(old.exists());

    let (code, outcomes) = fixture.run(&["apply", "--force", "--project", "demo"]);
    assert_eq!(code, 0);
    assert_eq!(statuses(&outcomes), [("old".into(), "deleted".into())]);
    assert!(!old.exists());
}

#[test]
fn apply_force_without_paths_deletes_every_inactive_worktree() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    fixture.thread("t1", &old, OLD);
    let unpushed = fixture.worktree("unpushed");
    commit(&unpushed, "local.txt", "local");
    fixture.thread("t2", &unpushed, OLD);
    let sha = git(&unpushed, &["rev-parse", "HEAD"]);
    let lost = fixture.worktree("lost");
    std::fs::write(lost.join("draft.txt"), "draft").unwrap();
    orphan(&fixture, &lost);
    fixture.thread("t3", &lost, OLD);
    let stray = stray_orphan(&fixture);
    let fresh = fixture.worktree("fresh");
    commit(&fresh, "local.txt", "local");
    fixture.thread("t4", &fresh, &now());

    // `stray` takes its activity from the folder's modification time, so it and
    // `fresh` stay recent until `--older-than 0h`.
    let (code, outcomes) = fixture.run(&["apply", "--force", "--older-than", "1h"]);

    assert_eq!(code, 0);
    assert_eq!(
        statuses(&outcomes),
        [
            ("lost".into(), "deleted".into()),
            ("old".into(), "deleted".into()),
            ("unpushed".into(), "deleted".into())
        ]
    );
    assert_eq!(
        Fixture::entry(&outcomes, &unpushed)["reasons"],
        serde_json::json!(["1 commit not on any remote and not merged into origin/main"])
    );
    assert_eq!(
        Fixture::entry(&outcomes, &unpushed)["branch"]["sha"],
        sha.as_str()
    );
    assert!(
        Fixture::entry(&outcomes, &lost)["reasons"][0]
            .as_str()
            .unwrap()
            .contains("draft.txt")
    );
    assert!(!old.exists() && !unpushed.exists() && !lost.exists());
    assert!(fresh.exists());
    let worktrees = git(&fixture.root(), &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("lost"), "{worktrees}");

    let (code, outcomes) = fixture.run(&["apply", "--force", "--older-than", "0h"]);
    assert_eq!(code, 0);
    assert_eq!(
        statuses(&outcomes),
        [
            ("stray".into(), "deleted".into()),
            ("fresh".into(), "deleted".into())
        ]
    );
    assert_eq!(
        Fixture::entry(&outcomes, &stray)["reasons"],
        serde_json::json!(["undecided: orphaned worktree whose main repository no longer exists"])
    );
    assert!(!stray.exists() && !fresh.exists());
}

#[test]
fn apply_rechecks_activity_and_rejects_unknown_paths() {
    let fixture = Fixture::new();
    let fresh = fixture.worktree("fresh");
    fixture.thread("t1", &fresh, &now());

    let (code, outcomes) = fixture.run(&["apply", fresh.to_str().unwrap(), "/nowhere"]);

    assert_eq!(code, 1);
    assert_eq!(outcomes[0]["status"], "skipped");
    assert_eq!(
        outcomes[0]["reasons"][0],
        "active within the selected period"
    );
    assert_eq!(outcomes[1]["status"], "failed");
    assert!(fresh.exists());
}

#[test]
fn apply_reports_git_failures_and_continues() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let stuck = fixture.worktree_in("readonly", "stuck");
    let old = fixture.worktree("old");
    // git can't remove a folder from a read-only parent.
    let parent = stuck.parent().unwrap();
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o555)).unwrap();
    fixture.thread("t1", &stuck, OLD);
    fixture.thread("t2", &old, OLD);

    let (code, outcomes) = fixture.run(&["apply", stuck.to_str().unwrap(), old.to_str().unwrap()]);

    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, 1);
    assert_eq!(outcomes[0]["status"], "failed");
    assert_eq!(outcomes[1]["status"], "deleted");
}

#[test]
fn locked_worktrees_are_skipped_even_when_forced() {
    let fixture = Fixture::new();
    let locked = fixture.worktree("locked");
    let bare = fixture.worktree("bare");
    git(
        &fixture.root(),
        &[
            "worktree",
            "lock",
            "--reason",
            "on a USB disk",
            locked.to_str().unwrap(),
        ],
    );
    git(
        &fixture.root(),
        &["worktree", "lock", bare.to_str().unwrap()],
    );
    fixture.thread("t1", &locked, OLD);
    fixture.thread("t2", &bare, OLD);

    let (code, outcomes) = fixture.run(&["apply", "--force"]);

    assert_eq!(code, 0);
    let reasons = |path| Fixture::entry(&outcomes, path)["reasons"].clone();
    assert_eq!(
        reasons(&locked),
        serde_json::json!(["locked: on a USB disk"])
    );
    assert_eq!(reasons(&bare), serde_json::json!(["locked"]));
    assert_eq!(
        statuses(&outcomes),
        [
            ("bare".into(), "skipped".into()),
            ("locked".into(), "skipped".into())
        ]
    );
    assert!(locked.exists() && bare.exists());
}

#[test]
fn a_worktree_holding_a_locked_worktree_is_never_deleted() {
    let fixture = Fixture::new();
    let root = fixture.root();
    std::fs::write(root.join(".git/info/exclude"), "nested/\n").unwrap();
    let parent = fixture.worktree("parent");
    fixture.thread("t1", &parent, OLD);
    let child = manual_worktree(&root, &parent.join("nested/child"));
    git(&root, &["worktree", "lock", child.to_str().unwrap()]);

    let (code, outcomes) = fixture.run(&["apply", "--older-than", "0h", "--force"]);

    assert_eq!(code, 0);
    let reasons = |path| Fixture::entry(&outcomes, path)["reasons"].clone();
    assert_eq!(
        reasons(&parent),
        serde_json::json!([format!(
            "contains the locked worktree {}",
            child.canonicalize().unwrap().display()
        )])
    );
    assert_eq!(reasons(&child), serde_json::json!(["locked"]));
    assert!(child.exists());
}

#[test]
fn force_does_not_override_failed_checks() {
    let fixture = Fixture::new();
    let broken = fixture.dir.path().join("t3/worktrees/demo/broken");
    std::fs::create_dir_all(&broken).unwrap();
    // The metadata exists but isn't a git directory, so the checks fail.
    std::fs::write(
        broken.join(".git"),
        format!("gitdir: {}", fixture.dir.path().display()),
    )
    .unwrap();
    fixture.thread("t1", &broken, OLD);

    for args in [
        vec!["apply", "--force", broken.to_str().unwrap()],
        vec!["apply", "--force"],
    ] {
        let (code, outcomes) = fixture.run(&args);

        assert_eq!(code, 0);
        assert_eq!(outcomes[0]["status"], "skipped");
        assert!(
            outcomes[0]["reasons"][0]
                .as_str()
                .unwrap()
                .contains("git rev-list")
        );
        assert!(broken.exists());
    }
}

#[test]
fn a_thread_worktree_that_is_a_project_root_is_never_deleted() {
    let fixture = Fixture::new();
    let used = fixture.worktree("used");
    fixture.thread("t1", &used, OLD);
    fixture
        .db
        .execute(
            "INSERT INTO projection_projects VALUES ('p2', 'used', ?1)",
            params![used.to_str().unwrap()],
        )
        .unwrap();

    let (_, outcomes) = fixture.run(&["apply", "--force"]);

    assert_eq!(outcomes, serde_json::json!([]));
    assert!(used.exists());
}
