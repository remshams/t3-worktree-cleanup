//! The default branch is found and never deleted with a worktree.

use crate::support::{Fixture, OLD, commit, git};

#[test]
fn apply_keeps_the_default_branch() {
    let fixture = Fixture::new();
    let path = fixture.dir.path().join("t3/worktrees/demo/default");
    git(&fixture.root(), &["checkout", "--quiet", "--detach"]);
    git(
        &fixture.root(),
        &["worktree", "add", "--quiet", path.to_str().unwrap(), "main"],
    );
    fixture.thread("t1", &path, OLD);

    assert_eq!(fixture.plan()["worktrees"][0]["deleteBranch"], false);
    let (code, outcomes) = fixture.run(&["apply", path.to_str().unwrap()]);

    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert_eq!(outcomes[0]["branch"]["deleted"], false);
    assert_eq!(outcomes[0]["branch"]["note"], "default branch is kept");
    assert_eq!(git(&fixture.root(), &["branch", "--list", "main"]), "main");
}

#[test]
fn plan_keeps_the_branch_origin_head_points_to() {
    let fixture = Fixture::new();
    let trunk = fixture.worktree("trunk");
    git(&fixture.root(), &["remote", "set-head", "origin", "trunk"]);
    fixture.thread("t1", &trunk, OLD);

    assert_eq!(fixture.plan()["worktrees"][0]["deleteBranch"], false);
}

#[test]
fn dangling_origin_head_falls_back_to_main() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let squashed = fixture.worktree("squashed");
    commit(&squashed, "a.txt", "a\n");
    git(&root, &["merge", "--quiet", "--squash", "squashed"]);
    git(&root, &["commit", "--quiet", "-m", "squash"]);
    git(&root, &["push", "--quiet", "origin", "main"]);
    git(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/gone",
        ],
    );
    fixture.thread("t1", &squashed, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    // A one-commit squash has the same patch as the commit.
    assert_eq!(
        entry["qualifiedBy"],
        "merged into origin/main (patch check)"
    );
}

#[test]
fn dangling_origin_head_still_protects_its_branch() {
    let fixture = Fixture::new();
    let develop = fixture.worktree("develop");
    git(
        &fixture.root(),
        &["remote", "set-head", "origin", "develop"],
    );
    fixture.delete_remote_branch("develop");
    // A local branch with the remote's short name makes `--short` ambiguous.
    git(&fixture.root(), &["branch", "origin/develop", "develop"]);
    fixture.thread("t1", &develop, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["branch"], "develop");
    assert_eq!(entry["deleteBranch"], false);
}

#[test]
fn without_a_remote_the_configured_default_branch_is_kept() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let trunk = fixture.worktree("trunk");
    git(&root, &["remote", "remove", "origin"]);
    git(&root, &["config", "init.defaultBranch", "trunk"]);
    fixture.thread("t1", &trunk, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "candidate");
    assert_eq!(
        entry["qualifiedBy"],
        "merged into trunk (local, no remote; patch check)"
    );
    assert_eq!(entry["deleteBranch"], false);
}

#[test]
fn a_per_worktree_default_branch_is_kept_too() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let trunk = fixture.worktree("trunk");
    git(&root, &["remote", "remove", "origin"]);
    git(&root, &["config", "extensions.worktreeConfig", "true"]);
    git(
        &trunk,
        &["config", "--worktree", "init.defaultBranch", "trunk"],
    );
    fixture.thread("t1", &trunk, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(
        entry["qualifiedBy"],
        "merged into trunk (local, no remote; patch check)"
    );
    assert_eq!(entry["deleteBranch"], false);
}

#[test]
fn a_default_branch_set_only_for_the_main_worktree_is_kept() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let trunk = fixture.worktree("trunk");
    git(&root, &["remote", "remove", "origin"]);
    git(&root, &["config", "extensions.worktreeConfig", "true"]);
    git(
        &root,
        &["config", "--worktree", "init.defaultBranch", "trunk"],
    );
    fixture.thread("t1", &trunk, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(entry["status"], "candidate");
    assert_eq!(entry["deleteBranch"], false);
}
