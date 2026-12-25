//! Which commits count as merged: the remote branch, patch, tree and subject checks.

use crate::support::{Fixture, OLD, commit, git};
use serde_json::Value;
use std::path::PathBuf;

#[test]
fn plan_names_the_check_that_qualified_a_candidate() {
    let fixture = Fixture::new();
    let pushed = fixture.worktree("pushed");
    fixture.thread("t1", &pushed, OLD);

    let plan = fixture.plan();

    let entry = Fixture::entry(&plan["worktrees"], &pushed);
    let repository = std::fs::canonicalize(fixture.root()).unwrap();
    assert_eq!(entry["status"], "candidate");
    assert_eq!(entry["reasons"], serde_json::json!([]));
    assert_eq!(entry["qualifiedBy"], "all commits are on a remote branch");
    assert_eq!(entry["repository"], repository.to_str().unwrap());
    assert_eq!(entry["orphaned"], false);
    assert_eq!(plan["fetchFailures"], serde_json::json!([]));
}

#[test]
fn rebase_merged_branch_is_a_candidate_after_its_remote_branch_is_deleted() {
    let fixture = Fixture::new();
    let root = fixture.root();
    commit(&root, "file.txt", "one\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    let rebased = fixture.worktree("rebased");
    commit(&rebased, "file.txt", "two\n");
    git(&rebased, &["push", "--quiet", "origin", "rebased"]);
    // Rebase merge onto a newer main, then a later change to the same line.
    commit(&root, "other.txt", "other\n");
    git(&root, &["cherry-pick", "rebased"]);
    commit(&root, "file.txt", "three\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    fixture.delete_remote_branch("rebased");
    fixture.thread("t1", &rebased, OLD);

    let plan = fixture.plan();

    let entry = Fixture::entry(&plan["worktrees"], &rebased);
    assert_eq!(entry["status"], "candidate");
    assert_eq!(
        entry["qualifiedBy"],
        "merged into origin/main (patch check)"
    );
    assert_eq!(
        git(&root, &["branch", "--remotes", "--list", "origin/rebased"]),
        ""
    );
}

#[test]
fn squash_merged_branch_is_a_candidate_and_the_check_writes_no_objects() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let squashed = fixture.worktree("squashed");
    commit(&squashed, "a.txt", "a\n");
    commit(&squashed, "b.txt", "b\n");
    git(&squashed, &["push", "--quiet", "origin", "squashed"]);
    git(&root, &["merge", "--quiet", "--squash", "squashed"]);
    git(&root, &["commit", "--quiet", "-m", "squash"]);
    commit(&root, "later.txt", "later\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    fixture.delete_remote_branch("squashed");
    fixture.thread("t1", &squashed, OLD);
    let objects = || git(&root, &["count-objects"]);
    let before = objects();

    let plan = fixture.plan();

    let entry = Fixture::entry(&plan["worktrees"], &squashed);
    assert_eq!(entry["status"], "candidate");
    assert_eq!(entry["qualifiedBy"], "merged into origin/main (tree check)");
    assert_eq!(objects(), before);
}

#[test]
fn diverged_branch_stays_skipped_without_origin_head() {
    let fixture = Fixture::new();
    let root = fixture.root();
    commit(&root, "file.txt", "one\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    let diverged = fixture.worktree("diverged");
    commit(&diverged, "file.txt", "branch\n");
    commit(&root, "file.txt", "main\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    git(&root, &["remote", "set-head", "origin", "--delete"]);
    fixture.thread("t1", &diverged, OLD);

    let plan = fixture.plan();

    let entry = Fixture::entry(&plan["worktrees"], &diverged);
    assert_eq!(entry["status"], "skipped");
    assert_eq!(
        entry["reasons"],
        serde_json::json!(["1 commit not on any remote and not merged into origin/main"])
    );
    assert_eq!(entry["qualifiedBy"], Value::Null);
}

#[test]
fn unpushed_commits_without_a_default_branch_are_skipped() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let local = fixture.worktree("local");
    commit(&local, "a.txt", "a\n");
    commit(&local, "b.txt", "b\n");
    // After the fetch, the origin has neither HEAD nor `main` or `master`.
    let origin = fixture.origin();
    git(&origin, &["branch", "-m", "main", "trunk"]);
    git(&origin, &["symbolic-ref", "HEAD", "refs/heads/none"]);
    git(&root, &["remote", "set-head", "origin", "--delete"]);
    fixture.thread("t1", &local, OLD);

    let plan = fixture.plan();

    let entry = &plan["worktrees"][0];
    assert_eq!(
        entry["reasons"],
        serde_json::json!(["2 commits not on any remote"])
    );
}

#[test]
fn unrelated_history_is_skipped_but_forceable() {
    let fixture = Fixture::new();
    let unrelated = fixture.worktree("unrelated");
    git(&unrelated, &["checkout", "--quiet", "--orphan", "fresh"]);
    commit(&unrelated, "a.txt", "a\n");
    fixture.thread("t1", &unrelated, OLD);

    let sha = git(&unrelated, &["rev-parse", "HEAD"]);
    let reasons = serde_json::json!(["1 commit not on any remote and not merged into origin/main"]);

    let (code, outcomes) = fixture.run(&["apply", unrelated.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "skipped");
    assert_eq!(outcomes[0]["reasons"], reasons);
    assert!(unrelated.exists());

    let (code, outcomes) = fixture.run(&["apply", "--force", unrelated.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(outcomes[0]["reasons"], reasons);
    assert_eq!(outcomes[0]["branch"]["name"], "fresh");
    assert_eq!(outcomes[0]["branch"]["sha"], sha.as_str());
    assert_eq!(outcomes[0]["branch"]["deleted"], true);
    assert!(!unrelated.exists());
}

#[test]
fn changes_in_a_merge_commit_fail_the_patch_check() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let merging = fixture.worktree("merging");
    commit(&merging, "a.txt", "a\n");
    commit(&root, "x.txt", "x\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    // Merge main into the branch with a change of the merge commit's own.
    git(&merging, &["fetch", "--quiet"]);
    git(
        &merging,
        &["merge", "--quiet", "--no-ff", "--no-commit", "origin/main"],
    );
    std::fs::write(merging.join("evil.txt"), "only in the merge\n").unwrap();
    git(&merging, &["add", "evil.txt"]);
    git(&merging, &["commit", "--quiet", "-m", "merge main"]);
    // Rebase merge: main gets the branch's own commit but not the merge.
    git(&root, &["cherry-pick", "merging~1"]);
    git(&root, &["push", "--quiet", "origin", "main"]);
    fixture.delete_remote_branch("merging");
    fixture.thread("t1", &merging, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn a_local_branch_named_like_the_upstream_does_not_shadow_it() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let local = fixture.worktree("local");
    commit(&local, "a.txt", "a\n");
    // A local `origin/main` that already holds the work.
    git(&root, &["branch", "origin/main", "local"]);
    fixture.thread("t1", &local, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn a_whitespace_only_difference_fails_the_patch_check() {
    let fixture = Fixture::new();
    let root = fixture.root();
    commit(&root, "greeting.py", "x = 'hello'\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    let spaced = fixture.worktree("spaced");
    commit(&spaced, "greeting.py", "x = 'hello world'\n");
    git(&spaced, &["push", "--quiet", "origin", "spaced"]);
    // Upstream got the same change without the space.
    commit(&root, "greeting.py", "x = 'helloworld'\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    fixture.delete_remote_branch("spaced");
    fixture.thread("t1", &spaced, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn shallow_clone_without_a_merge_base_fails_the_check() {
    let fixture = Fixture::new();
    let root = fixture.root();
    commit(&root, "b.txt", "b\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    let origin = format!("file://{}", fixture.origin().display());
    git(
        fixture.dir.path(),
        &["clone", "--quiet", "--depth", "1", &origin, "shallow"],
    );
    let shallow = fixture.dir.path().join("shallow");
    git(&shallow, &["config", "user.email", "test@example.com"]);
    git(&shallow, &["config", "user.name", "Test"]);
    let topic = fixture.dir.path().join("t3/worktrees/demo/topic");
    git(
        &shallow,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "topic",
            topic.to_str().unwrap(),
        ],
    );
    commit(&topic, "c.txt", "c\n");
    // Rewrite main so its new tip doesn't descend from the shallow boundary.
    git(&root, &["reset", "--quiet", "--hard", "HEAD~1"]);
    commit(&root, "d.txt", "d\n");
    git(&root, &["push", "--quiet", "--force", "origin", "main"]);
    git(&shallow, &["fetch", "--quiet"]);
    fixture.thread("t1", &topic, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
    assert!(
        entry["reasons"][0]
            .as_str()
            .unwrap()
            .starts_with("shallow clone without a merge base"),
        "{entry:#}"
    );
}

#[test]
fn submodule_changes_count_even_when_gitmodules_ignores_them() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let gitmodules = "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n\tignore = all\n";
    commit(&root, ".gitmodules", gitmodules);
    git(&root, &["push", "--quiet", "origin", "main"]);
    let pointer = fixture.worktree("pointer");
    // A submodule pointer change that no remote has.
    let sha = git(&root, &["rev-parse", "HEAD"]);
    let gitlink = format!("160000,{sha},sub");
    git(
        &pointer,
        &["update-index", "--add", "--cacheinfo", &gitlink],
    );
    git(&pointer, &["commit", "--quiet", "-m", "pointer"]);
    fixture.thread("t1", &pointer, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn submodule_changes_count_even_when_config_ignores_them() {
    let fixture = Fixture::new();
    let root = fixture.root();
    git(&root, &["config", "diff.ignoreSubmodules", "all"]);
    let pointer = fixture.worktree("pointer");
    // A submodule pointer change that no remote has.
    let sha = git(&root, &["rev-parse", "HEAD"]);
    let gitlink = format!("160000,{sha},sub");
    git(
        &pointer,
        &["update-index", "--add", "--cacheinfo", &gitlink],
    );
    git(&pointer, &["commit", "--quiet", "-m", "pointer"]);
    fixture.thread("t1", &pointer, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn without_a_remote_the_local_default_branch_is_the_upstream() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let same = fixture.worktree("same");
    let ahead = fixture.worktree("ahead");
    commit(&ahead, "a.txt", "a\n");
    commit(&ahead, "b.txt", "b\n");
    git(&root, &["remote", "remove", "origin"]);
    fixture.thread("t1", &same, OLD);
    fixture.thread("t2", &ahead, OLD);

    let plan = fixture.plan();

    let same = Fixture::entry(&plan["worktrees"], &same);
    assert_eq!(same["status"], "candidate");
    assert_eq!(
        same["qualifiedBy"],
        "merged into main (local, no remote; patch check)"
    );
    assert_eq!(same["deleteBranch"], true);
    assert_eq!(
        Fixture::entry(&plan["worktrees"], &ahead)["reasons"],
        serde_json::json!(["2 commits not merged into main (local, no remote)"])
    );
}

/// A branch whose pushed commit was merged into main with a merge commit,
/// while the local commit has the same subject but another patch, and main
/// changed the same line later, so the patch and tree checks fail.
fn reworded_branch(fixture: &Fixture) -> PathBuf {
    let root = fixture.root();
    let reworded = fixture.worktree("reworded");
    commit(&reworded, "a.txt", "pushed\n");
    git(&reworded, &["push", "--quiet", "origin", "reworded"]);
    std::fs::write(reworded.join("a.txt"), "local\n").unwrap();
    git(
        &reworded,
        &["commit", "--quiet", "--amend", "-a", "--no-edit"],
    );
    git(&root, &["fetch", "--quiet"]);
    git(
        &root,
        &[
            "merge",
            "--quiet",
            "--no-ff",
            "-m",
            "merge",
            "origin/reworded",
        ],
    );
    commit(&root, "a.txt", "later\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    fixture.thread("t1", &reworded, OLD);
    reworded
}

#[test]
fn subject_match_qualifies_a_branch_whose_remote_branch_is_merged() {
    let fixture = Fixture::new();
    let reworded = reworded_branch(&fixture);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["path"], reworded.to_str().unwrap());
    assert_eq!(entry["status"], "candidate");
    assert_eq!(
        entry["qualifiedBy"],
        "merged into origin/main (subject match)"
    );
}

#[test]
fn subject_match_needs_the_remote_branch() {
    let fixture = Fixture::new();
    reworded_branch(&fixture);
    fixture.delete_remote_branch("reworded");

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn subject_match_ignores_a_remote_branch_pushed_before_any_work() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let early = fixture.worktree("early");
    commit(&early, "a.txt", "branch\n");
    commit(&root, "a.txt", "main\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    fixture.thread("t1", &early, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

/// A detached HEAD with a commit whose subject main has from another author
/// email than `author`, with a conflicting change.
fn detached_with_upstream_author(fixture: &Fixture, author: &str) -> PathBuf {
    let root = fixture.root();
    let detached = fixture.worktree("detached");
    git(&detached, &["checkout", "--quiet", "--detach"]);
    commit(&detached, "a.txt", "local\n");
    std::fs::write(root.join("a.txt"), "upstream\n").unwrap();
    git(&root, &["add", "a.txt"]);
    git(
        &root,
        &["commit", "--quiet", "-m", "a.txt", "--author", author],
    );
    git(&root, &["push", "--quiet", "origin", "main"]);
    fixture.thread("t1", &detached, OLD);
    detached
}

#[test]
fn subject_match_alone_qualifies_a_detached_head() {
    let fixture = Fixture::new();
    detached_with_upstream_author(&fixture, "Other <TEST@example.com>");

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "candidate");
    assert_eq!(
        entry["qualifiedBy"],
        "merged into origin/main (subject match)"
    );
}

#[test]
fn subject_match_needs_the_same_author_email() {
    let fixture = Fixture::new();
    detached_with_upstream_author(&fixture, "Other <other@example.com>");

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn subject_match_of_a_named_branch_ignores_commits_only_the_default_branch_has() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let reworded = reworded_branch(&fixture);
    // Unpushed work whose subject an unrelated commit on main shares.
    commit(&reworded, "fix.txt", "local fix\n");
    commit(&root, "fix.txt", "other fix\n");
    git(&root, &["push", "--quiet", "origin", "main"]);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn subject_match_needs_a_match_for_merge_commits_too() {
    let fixture = Fixture::new();
    let detached = detached_with_upstream_author(&fixture, "Test <test@example.com>");
    let tree = git(&detached, &["rev-parse", "HEAD^{tree}"]);
    let side = git(
        &detached,
        &["commit-tree", &tree, "-p", "HEAD", "-m", "side"],
    );
    git(
        &detached,
        &["merge", "--quiet", "--no-ff", "-m", "merge side", &side],
    );

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn without_a_remote_a_detached_head_can_pass_the_subject_match() {
    let fixture = Fixture::new();
    detached_with_upstream_author(&fixture, "Test <test@example.com>");
    git(&fixture.root(), &["remote", "remove", "origin"]);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(
        entry["qualifiedBy"],
        "merged into main (local, no remote; subject match)"
    );
}

#[test]
fn subject_match_ignores_default_branch_commits_merged_into_the_remote_branch() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let updated = fixture.worktree("updated");
    commit(&updated, "a.txt", "a\n");
    git(&updated, &["push", "--quiet", "origin", "updated"]);
    commit(&root, "fix.txt", "main fix\n");
    git(&root, &["push", "--quiet", "origin", "main"]);
    // "Update branch" on the host: main merged into the remote branch only.
    git(&updated, &["fetch", "--quiet"]);
    git(
        &updated,
        &["merge", "--quiet", "--no-ff", "-m", "update", "origin/main"],
    );
    git(&updated, &["push", "--quiet", "origin", "updated"]);
    git(&updated, &["reset", "--quiet", "--hard", "HEAD~1"]);
    git(&root, &["fetch", "--quiet"]);
    git(
        &root,
        &[
            "merge",
            "--quiet",
            "--no-ff",
            "-m",
            "merge",
            "origin/updated",
        ],
    );
    git(&root, &["push", "--quiet", "origin", "main"]);
    // Unpushed work whose subject only main's unrelated commit shares.
    commit(&updated, "fix.txt", "local fix\n");
    fixture.thread("t1", &updated, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}

#[test]
fn subject_match_compares_subjects_in_utf8_whatever_the_log_encoding() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let detached = fixture.worktree("detached");
    git(&detached, &["checkout", "--quiet", "--detach"]);
    std::fs::write(detached.join("a.txt"), "local\n").unwrap();
    git(&detached, &["add", "a.txt"]);
    git(&detached, &["commit", "--quiet", "-m", "Fix é"]);
    std::fs::write(root.join("a.txt"), "upstream\n").unwrap();
    git(&root, &["add", "a.txt"]);
    git(&root, &["commit", "--quiet", "-m", "Fix ê"]);
    git(&root, &["push", "--quiet", "origin", "main"]);
    git(&root, &["config", "i18n.logOutputEncoding", "ISO-8859-1"]);
    fixture.thread("t1", &detached, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "skipped");
}
