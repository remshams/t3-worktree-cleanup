//! Orphaned worktrees, whose git metadata is missing.

use crate::support::{Fixture, OLD, commit, git, now, orphan, stray_orphan};
use rusqlite::params;
use std::path::Path;

#[test]
fn orphan_whose_files_are_all_in_the_repository_is_a_candidate() {
    let fixture = Fixture::new();
    let lost = fixture.worktree("lost");
    commit(&lost, ".gitignore", "*.log\n");
    commit(&lost, "file.txt", "content\n");
    std::os::unix::fs::symlink("file.txt", lost.join("link")).unwrap();
    git(&lost, &["add", "link"]);
    git(&lost, &["commit", "--quiet", "-m", "link"]);
    git(&lost, &["push", "--quiet", "origin", "lost"]);
    std::fs::write(lost.join("debug.log"), "ignored").unwrap();
    orphan(&fixture, &lost);
    fixture.thread("t1", &lost, OLD);
    // A worktree whose folder is gone, which `git worktree prune` forgets.
    let stale = fixture.worktree("stale");
    std::fs::remove_dir_all(&stale).unwrap();

    let plan = fixture.plan();

    assert_eq!(
        (plan["candidates"].clone(), plan["recent"].clone()),
        (1.into(), 0.into())
    );
    let entry = Fixture::entry(&plan["worktrees"], &lost);
    assert_eq!(entry["status"], "candidate");
    assert_eq!(entry["orphaned"], true);
    assert_eq!(
        entry["qualifiedBy"],
        format!(
            "orphaned worktree; every file exists in {}",
            fixture.root().display()
        )
    );
    let (code, outcomes) = fixture.run(&["apply", lost.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(outcomes[0]["reasons"], serde_json::json!([]));
    assert!(!lost.exists());
    let worktrees = git(&fixture.root(), &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("stale"), "{worktrees}");
}

#[test]
fn unused_orphan_with_unknown_files_is_skipped() {
    let fixture = Fixture::new();
    // The folder name differs from the project title, which comes from `used`.
    let used = fixture.worktree_in("checkouts", "used");
    fixture.thread("t1", &used, &now());
    let unused = fixture.worktree_in("checkouts", "unused");
    commit(&unused, "file.txt", "content\n");
    git(&unused, &["push", "--quiet", "origin", "unused"]);
    for name in ["a", "b", "c", "d", "e", "f"] {
        std::fs::write(unused.join(format!("{name}.new")), name).unwrap();
    }
    git(&unused, &["init", "--quiet", "nested"]);
    orphan(&fixture, &unused);

    let (_, plan) = fixture.run(&["plan", "--older-than", "0h"]);

    let entry = Fixture::entry(&plan["worktrees"], &unused);
    assert_eq!(entry["status"], "skipped");
    assert_eq!(entry["project"], "demo");
    assert_eq!(entry["threads"], serde_json::json!([]));
    assert_eq!(
        entry["reasons"][0],
        format!(
            "orphaned worktree; 7 of 8 files not in {}: a.new, b.new, c.new, d.new, e.new and 2 more",
            fixture.root().display()
        )
    );
    let (_, plan) = fixture.run(&["plan", "--older-than", "0h", "--project", "other"]);
    assert_eq!(plan["skipped"], 0);
    let (_, plan) = fixture.run(&["plan"]);
    assert_eq!(plan["recent"], 2);
}

#[test]
fn orphan_without_its_repository_is_undecided_until_forced() {
    let fixture = Fixture::new();
    let stray = stray_orphan(&fixture);
    std::fs::write(stray.join("work.txt"), "work").unwrap();

    let (_, plan) = fixture.run(&["plan", "--older-than", "0h"]);

    let entry = Fixture::entry(&plan["worktrees"], &stray);
    assert_eq!(entry["status"], "skipped");
    assert_eq!(entry["project"], "vanished");
    let vanished = fixture.dir.path().join("vanished");
    assert_eq!(entry["repository"], vanished.to_str().unwrap());
    assert_eq!(
        entry["reasons"],
        serde_json::json!(["undecided: orphaned worktree whose main repository no longer exists"])
    );
    assert!(entry["sizeBytes"].as_u64().unwrap() > 0);
    let path = stray.to_str().unwrap();
    let (_, outcomes) = fixture.run(&["apply", "--older-than", "0h", path]);
    assert_eq!(outcomes[0]["status"], "skipped");
    let (code, outcomes) = fixture.run(&["apply", "--older-than", "0h", "--force", path]);
    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert!(!stray.exists());
}

#[test]
fn orphan_uses_the_repository_its_git_file_names() {
    let fixture = Fixture::new();
    let lost = fixture.worktree("lost");
    orphan(&fixture, &lost);
    fixture
        .db
        .execute(
            "INSERT INTO projection_projects VALUES ('p2', 'moved', '/moved')",
            [],
        )
        .unwrap();
    let payload = serde_json::json!({ "worktreePath": lost });
    fixture
        .db
        .execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t1', 'p2', 't1', ?1, ?2)",
            params![OLD, payload.to_string()],
        )
        .unwrap();

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "candidate");
    assert_eq!(entry["repository"], fixture.root().to_str().unwrap());
}

#[test]
fn orphan_falls_back_to_the_project_root() {
    let fixture = Fixture::new();
    let moved = fixture.dir.path().join("t3/worktrees/demo/moved");
    std::fs::create_dir_all(&moved).unwrap();
    let git_dir = fixture.dir.path().join("elsewhere/.git/worktrees/moved");
    std::fs::write(moved.join(".git"), format!("gitdir: {}", git_dir.display())).unwrap();
    fixture.thread("t1", &moved, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "candidate");
    assert_eq!(entry["repository"], fixture.root().to_str().unwrap());
}

#[test]
fn orphan_git_file_outside_a_dot_git_directory_names_no_repository() {
    let fixture = Fixture::new();
    // Both paths lead back to the `demo` repository, but neither is
    // `.git/worktrees/<name>`.
    for (name, git_dir) in [
        ("bare", "bare/worktrees/odd"),
        ("module", ".git/modules/odd"),
    ] {
        let odd = fixture.dir.path().join("t3/worktrees/odd").join(name);
        std::fs::create_dir_all(&odd).unwrap();
        let git_dir = fixture.root().join(git_dir);
        std::fs::write(odd.join(".git"), format!("gitdir: {}", git_dir.display())).unwrap();

        let (_, plan) = fixture.run(&["plan", "--older-than", "0h"]);

        let entry = Fixture::entry(&plan["worktrees"], &odd);
        assert_eq!(entry["status"], "skipped", "{name}");
        assert_eq!(entry["repository"], "", "{name}");
    }
}

#[test]
fn orphans_get_no_fetch_error() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    let lost = fixture.worktree("lost");
    orphan(&fixture, &lost);
    fixture.thread("t1", &old, OLD);
    fixture.thread("t2", &lost, OLD);
    let gone = fixture.dir.path().join("moved.git");
    git(
        &fixture.root(),
        &["remote", "set-url", "origin", gone.to_str().unwrap()],
    );

    let (_, outcomes) = fixture.run(&["apply", lost.to_str().unwrap(), old.to_str().unwrap()]);

    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(outcomes[0].get("fetchError"), None);
    assert!(outcomes[1]["fetchError"].is_string());
}

/// A folder whose `.git` file names the missing `<demo>/.git/worktrees/<name>`.
fn stale_checkout(fixture: &Fixture, path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    let name = path.file_name().unwrap();
    let git_dir = fixture.root().join(".git/worktrees").join(name);
    std::fs::write(path.join(".git"), format!("gitdir: {}", git_dir.display())).unwrap();
}

#[test]
fn stale_checkout_outside_the_t3_worktrees_dir_is_never_deleted() {
    let fixture = Fixture::new();
    let outside = fixture.dir.path().join("elsewhere/checkout");
    stale_checkout(&fixture, &outside);
    fixture.thread("t1", &outside, OLD);

    let (code, outcomes) = fixture.run(&["apply", "--force", outside.to_str().unwrap()]);

    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "skipped");
    assert!(outside.exists());
}

#[test]
fn symlinks_in_the_t3_worktrees_dir_are_ignored() {
    let fixture = Fixture::new();
    let target = fixture.dir.path().join("elsewhere/target");
    stale_checkout(&fixture, &target);
    let link = fixture.dir.path().join("t3/worktrees/demo/link");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let (_, plan) = fixture.run(&["plan", "--older-than", "0h"]);

    assert_eq!(plan["worktrees"], serde_json::json!([]));
}

#[test]
fn orphan_file_names_with_newlines_or_leading_spaces_stay_intact() {
    let fixture = Fixture::new();
    let odd = fixture.worktree("odd");
    commit(&odd, "a", "known a\n");
    commit(&odd, "b", "known b\n");
    git(&odd, &["push", "--quiet", "origin", "odd"]);
    std::fs::write(odd.join("a\nb"), "unique").unwrap();
    std::fs::write(odd.join(" a"), "unique too").unwrap();
    std::fs::write(odd.join("\"a\""), "quoted").unwrap();
    std::fs::write(odd.join("a\r"), "carriage return").unwrap();
    orphan(&fixture, &odd);
    fixture.thread("t1", &odd, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
    assert!(
        entry["reasons"][0]
            .as_str()
            .unwrap()
            .starts_with("orphaned worktree; 4 of 6 files"),
        "{entry:#}"
    );
}

#[test]
fn orphan_with_a_relative_git_dir_is_pruned_after_deletion() {
    let fixture = Fixture::new();
    let relative = fixture.worktree("relative");
    std::fs::write(
        relative.join(".git"),
        "gitdir: ../../../../demo/.git/worktrees/relative\n",
    )
    .unwrap();
    orphan(&fixture, &relative);
    fixture.thread("t1", &relative, OLD);
    let stale = fixture.worktree("stale");
    std::fs::remove_dir_all(&stale).unwrap();

    let plan = fixture.plan();
    let (_, outcomes) = fixture.run(&["apply", relative.to_str().unwrap()]);

    let root = std::fs::canonicalize(fixture.root()).unwrap();
    assert_eq!(plan["worktrees"][0]["repository"], root.to_str().unwrap());
    assert_eq!(outcomes[0]["status"], "deleted");
    let worktrees = git(&fixture.root(), &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("stale"), "{worktrees}");
}
