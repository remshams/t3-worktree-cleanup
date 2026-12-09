//! End-to-end tests: a temporary T3 home with a minimal state database and real
//! git repositories with worktrees.
#![allow(
    clippy::disallowed_methods,
    reason = "the tests start git and the binary directly to build fixtures"
)]

use rusqlite::{Connection, params};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

const OLD: &str = "2026-01-01T00:00:00.000Z";

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Writes `content` to `file` in `dir` and commits it.
fn commit(dir: &Path, file: &str, content: &str) {
    std::fs::write(dir.join(file), content).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "--quiet", "-m", file]);
}

struct Fixture {
    dir: TempDir,
    db: Connection,
}

impl Fixture {
    /// A project `demo` cloned from a local origin, and an empty T3 database.
    fn new() -> Fixture {
        let dir = TempDir::new().unwrap();
        let origin = dir.path().join("origin.git");
        git(
            dir.path(),
            &[
                "init",
                "--quiet",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        git(
            dir.path(),
            &["clone", "--quiet", origin.to_str().unwrap(), "demo"],
        );
        let root = dir.path().join("demo");
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "user.name", "Test"]);
        git(
            &root,
            &["commit", "--quiet", "--allow-empty", "-m", "initial"],
        );
        git(&root, &["push", "--quiet", "origin", "main"]);
        git(&root, &["remote", "set-head", "origin", "main"]);

        std::fs::create_dir_all(dir.path().join("t3/userdata")).unwrap();
        let db = Connection::open(dir.path().join("t3/userdata/statev2.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE projection_projects (project_id TEXT, title TEXT, workspace_root TEXT);
             CREATE TABLE orchestration_v2_projection_threads (
               thread_id TEXT, project_id TEXT, title TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs (
               thread_id TEXT, requested_at TEXT, completed_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_messages (
               thread_id TEXT, role TEXT, updated_at TEXT);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO projection_projects VALUES ('p1', 'demo', ?1)",
            params![root.to_str().unwrap()],
        )
        .unwrap();
        Fixture { dir, db }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("demo")
    }

    /// Adds a worktree on a new branch and pushes it, so it has no unpushed commits.
    fn worktree(&self, name: &str) -> PathBuf {
        self.worktree_in("demo", name)
    }

    /// Like `worktree`, in T3's worktree folder `folder` instead of `demo`.
    fn worktree_in(&self, folder: &str, name: &str) -> PathBuf {
        let path = self.dir.path().join("t3/worktrees").join(folder).join(name);
        manual_worktree(&self.root(), &path);
        git(&path, &["push", "--quiet", "origin", name]);
        path
    }

    fn thread(&self, id: &str, worktree: &Path, created_at: &str) {
        let payload = serde_json::json!({ "worktreePath": worktree, "settledAt": created_at });
        self.db
            .execute(
                "INSERT INTO orchestration_v2_projection_threads VALUES (?1, 'p1', ?1, ?2, ?3)",
                params![id, created_at, payload.to_string()],
            )
            .unwrap();
    }

    fn run(&self, args: &[&str]) -> (i32, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_t3-worktree-cleanup"))
            .args(args)
            .arg("--base-dir")
            .arg(self.dir.path().join("t3"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let json = serde_json::from_str(&stdout).unwrap_or(Value::Null);
        assert_documented(&json);
        (output.status.code().unwrap(), json)
    }

    fn plan(&self) -> Value {
        let (code, plan) = self.run(&["plan"]);
        assert_eq!(code, 0);
        plan
    }
}

/// Fails when the output has a field that the agent skill doesn't name as
/// `` `field` `` or `` `field[]` ``, so new fields get documented where agents
/// read them.
fn assert_documented(value: &Value) {
    const SKILL: &str = include_str!("../skills/t3-worktree-cleanup/SKILL.md");
    match value {
        Value::Object(fields) => {
            for (field, value) in fields {
                assert!(
                    SKILL.contains(&format!("`{field}`"))
                        || SKILL.contains(&format!("`{field}[]`")),
                    "the output field `{field}` is missing from skills/t3-worktree-cleanup/SKILL.md"
                );
                assert_documented(value);
            }
        }
        Value::Array(items) => items.iter().for_each(assert_documented),
        _ => {}
    }
}

/// T3's timestamp format: UTC with milliseconds.
fn timestamp(at: jiff::Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn now() -> String {
    timestamp(jiff::Timestamp::now())
}

/// Worktrees or outcomes as (folder name, status) pairs.
fn statuses(items: &Value) -> Vec<(String, String)> {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            let path = w["path"].as_str().unwrap();
            let name = path.rsplit('/').next().unwrap().to_string();
            (name, w["status"].as_str().unwrap().to_string())
        })
        .collect()
}

#[test]
fn plan_lists_inactive_worktrees_and_counts_recent_ones() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    let fresh = fixture.worktree("fresh");
    fixture.thread("t1", &old, OLD);
    fixture.thread("t2", &fresh, &now());
    fixture.thread(
        "t3",
        &fixture.dir.path().join("t3/worktrees/demo/gone"),
        OLD,
    );

    let plan = fixture.plan();

    assert_eq!(
        statuses(&plan["worktrees"]),
        [("old".into(), "candidate".into())]
    );
    assert_eq!(plan["candidates"], 1);
    assert_eq!(plan["recent"], 1);
    let worktree = &plan["worktrees"][0];
    assert_eq!(worktree["project"], "demo");
    assert_eq!(worktree["branch"], "old");
    assert_eq!(worktree["deleteBranch"], true);
    assert_eq!(worktree["threads"][0]["id"], "t1");
}

#[test]
fn shared_worktree_uses_the_latest_activity_of_all_threads() {
    let fixture = Fixture::new();
    let shared = fixture.worktree("shared");
    fixture.thread("root", &shared, OLD);
    fixture.thread("fork", &shared, OLD);
    assert_eq!(
        statuses(&fixture.plan()["worktrees"]),
        [("shared".into(), "candidate".into())]
    );

    fixture.thread("second-root", &shared, &now());
    let plan = fixture.plan();
    assert_eq!(statuses(&plan["worktrees"]), []);
    assert_eq!(plan["recent"], 1);
}

#[test]
fn threads_that_spell_one_worktree_differently_share_it() {
    let fixture = Fixture::new();
    let shared = fixture.worktree("shared");
    fixture.thread("old", &shared, OLD);
    fixture.thread("new", &shared.join("..").join("shared"), &now());

    let plan = fixture.plan();

    assert_eq!(statuses(&plan["worktrees"]), []);
    assert_eq!(plan["recent"], 1);
}

#[test]
fn runs_and_user_messages_count_as_activity() {
    let fixture = Fixture::new();
    let by_run = fixture.worktree("by-run");
    let by_message = fixture.worktree("by-message");
    fixture.thread("run", &by_run, OLD);
    fixture.thread("message", &by_message, OLD);
    fixture
        .db
        .execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES ('run', ?1, NULL, ?2)",
            params![OLD, serde_json::json!({ "startedAt": now() }).to_string()],
        )
        .unwrap();
    fixture
        .db
        .execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES ('message', 'user', ?1)",
            params![now()],
        )
        .unwrap();

    assert_eq!(fixture.plan()["recent"], 2);
}

#[test]
fn plan_skips_only_worktrees_with_unpushed_commits() {
    let fixture = Fixture::new();
    let dirty = fixture.worktree("dirty");
    let unpushed = fixture.worktree("unpushed");
    std::fs::write(dirty.join("notes.txt"), "draft").unwrap();
    commit(&unpushed, "local.txt", "local");
    fixture.thread("t1", &dirty, OLD);
    fixture.thread("t2", &unpushed, OLD);

    let plan = fixture.plan();

    assert_eq!(plan["candidates"], 1);
    assert_eq!(plan["skipped"], 1);
    let worktrees = plan["worktrees"].as_array().unwrap();
    let status = |path: &Path| {
        let worktree = worktrees
            .iter()
            .find(|w| w["path"] == path.to_str().unwrap())
            .unwrap();
        (worktree["status"].clone(), worktree["reasons"].clone())
    };
    assert_eq!(status(&dirty), ("candidate".into(), serde_json::json!([])));
    assert_eq!(
        status(&unpushed),
        (
            "skipped".into(),
            serde_json::json!(["1 commit not on any remote and not merged into origin/main"])
        )
    );
}

#[test]
fn project_filter_matches_title_or_root() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    fixture.thread("t1", &old, OLD);

    for project in ["demo", "p1", fixture.root().to_str().unwrap()] {
        let (_, plan) = fixture.run(&["plan", "--project", project]);
        assert_eq!(plan["candidates"], 1, "--project {project}");
    }
    let (_, plan) = fixture.run(&["plan", "--project", "other"]);
    assert_eq!(plan["candidates"], 0);
}

#[test]
fn older_than_sets_the_cutoff() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    let yesterday = timestamp(jiff::Timestamp::now() - jiff::SignedDuration::from_hours(30));
    fixture.thread("t1", &old, &yesterday);

    assert_eq!(fixture.run(&["plan"]).1["candidates"], 0);
    assert_eq!(
        fixture.run(&["plan", "--older-than", "1d"]).1["candidates"],
        1
    );
    assert_eq!(
        fixture.run(&["plan", "--older-than", "36h"]).1["candidates"],
        0
    );
}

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

#[test]
fn missing_database_is_an_error() {
    let dir = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_t3-worktree-cleanup"))
        .args(["plan", "--base-dir"])
        .arg(dir.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot open T3 state database"));
}

#[test]
fn plan_reports_the_size_on_disk() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    std::fs::create_dir(old.join("data")).unwrap();
    std::fs::write(old.join("data/blob"), vec![0u8; 5000]).unwrap();
    git(&old, &["add", "data"]);
    git(&old, &["commit", "--quiet", "-m", "blob"]);
    git(&old, &["push", "--quiet", "origin", "old"]);
    fixture.thread("t1", &old, OLD);
    let git_file = std::fs::metadata(old.join(".git")).unwrap().len();

    let plan = fixture.plan();

    assert_eq!(plan["worktrees"][0]["sizeBytes"], 5000 + git_file);
    assert_eq!(plan["candidateBytes"], 5000 + git_file);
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
fn base_dir_defaults_to_t3code_home_then_home() {
    let fixture = Fixture::new();
    let old = fixture.worktree("old");
    fixture.thread("t1", &old, OLD);
    let t3_home = fixture.dir.path().join("t3");
    let home = TempDir::new().unwrap();
    std::os::unix::fs::symlink(&t3_home, home.path().join(".t3")).unwrap();
    let plan = |command: &mut Command| -> Value {
        let output = command.arg("plan").output().unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let binary = env!("CARGO_BIN_EXE_t3-worktree-cleanup");

    let from_t3_home = plan(Command::new(binary).env("T3CODE_HOME", &t3_home));
    let from_home = plan(
        Command::new(binary)
            .env_remove("T3CODE_HOME")
            .env("HOME", home.path()),
    );

    assert_eq!(from_t3_home["candidates"], 1);
    assert_eq!(from_home["candidates"], 1);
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
fn project_filter_keeps_activity_from_other_projects() {
    let fixture = Fixture::new();
    let shared = fixture.worktree("shared");
    fixture.thread("t1", &shared, OLD);
    fixture
        .db
        .execute(
            "INSERT INTO projection_projects VALUES ('p2', 'other', '/elsewhere')",
            [],
        )
        .unwrap();
    let payload = serde_json::json!({ "worktreePath": shared });
    fixture
        .db
        .execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t2', 'p2', 't2', ?1, ?2)",
            params![now(), payload.to_string()],
        )
        .unwrap();

    let (_, plan) = fixture.run(&["plan", "--project", "demo"]);

    assert_eq!(plan["candidates"], 0);
    assert_eq!(plan["recent"], 1);
}

impl Fixture {
    fn origin(&self) -> PathBuf {
        self.dir.path().join("origin.git")
    }

    /// Deletes `branch` on the origin only, as a merged PR does, so the local
    /// clone keeps a stale `origin/<branch>` until it fetches with `--prune`.
    fn delete_remote_branch(&self, branch: &str) {
        git(&self.origin(), &["branch", "-D", branch]);
    }

    /// The plan's worktree or the outcome with `path`.
    fn entry<'a>(items: &'a Value, path: &Path) -> &'a Value {
        items
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["path"] == path.to_str().unwrap())
            .unwrap_or_else(|| panic!("{} not in {items:#}", path.display()))
    }
}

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
fn failed_fetch_uses_local_refs_and_is_reported() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let old = fixture.worktree("old");
    fixture.thread("t1", &old, OLD);
    let gone = fixture.dir.path().join("moved.git");
    git(
        &root,
        &["remote", "set-url", "origin", gone.to_str().unwrap()],
    );

    let plan = fixture.plan();

    assert_eq!(plan["candidates"], 1);
    let failure = &plan["fetchFailures"][0];
    assert_eq!(failure["repository"], root.to_str().unwrap());
    assert!(failure["error"].as_str().unwrap().contains("git fetch"));
    let (code, outcomes) = fixture.run(&["apply", old.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(outcomes[0]["status"], "deleted");
    assert!(
        outcomes[0]["fetchError"]
            .as_str()
            .unwrap()
            .contains("git fetch")
    );
}

/// Deletes the worktree's metadata in the main repository, so its `.git` file
/// points nowhere.
fn orphan(fixture: &Fixture, worktree: &Path) {
    let name = worktree.file_name().unwrap().to_str().unwrap();
    std::fs::remove_dir_all(fixture.root().join(".git/worktrees").join(name)).unwrap();
}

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

/// An orphaned worktree of the project `vanished`, whose main repository
/// doesn't exist.
fn stray_orphan(fixture: &Fixture) -> PathBuf {
    let stray = fixture.dir.path().join("t3/worktrees/vanished/stray");
    std::fs::create_dir_all(&stray).unwrap();
    let git_dir = fixture.dir.path().join("vanished/.git/worktrees/stray");
    std::fs::write(stray.join(".git"), format!("gitdir: {}", git_dir.display())).unwrap();
    stray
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
fn recent_worktrees_are_not_fetched() {
    let fixture = Fixture::new();
    let fresh = fixture.worktree("fresh");
    fixture.thread("t1", &fresh, &now());
    let gone = fixture.dir.path().join("moved.git");
    git(
        &fixture.root(),
        &["remote", "set-url", "origin", gone.to_str().unwrap()],
    );

    assert_eq!(fixture.plan()["fetchFailures"], serde_json::json!([]));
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
fn unrelated_history_is_skipped_but_forceable() {
    let fixture = Fixture::new();
    let unrelated = fixture.worktree("unrelated");
    git(&unrelated, &["checkout", "--quiet", "--orphan", "fresh"]);
    commit(&unrelated, "a.txt", "a\n");
    fixture.thread("t1", &unrelated, OLD);

    let entry = &fixture.plan()["worktrees"][0];

    assert_eq!(
        entry["reasons"],
        serde_json::json!(["1 commit not on any remote and not merged into origin/main"])
    );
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
fn branches_on_other_remotes_are_fetched_too() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let backup = fixture.dir.path().join("backup.git");
    git(
        fixture.dir.path(),
        &["init", "--quiet", "--bare", backup.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "add", "backup", backup.to_str().unwrap()],
    );
    let saved = fixture.worktree("saved");
    commit(&saved, "a.txt", "a\n");
    git(&saved, &["push", "--quiet", "backup", "saved"]);
    git(&root, &["fetch", "--quiet", "backup"]);
    git(&backup, &["branch", "-D", "saved"]);
    fixture.thread("t1", &saved, OLD);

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

/// Adds a linked worktree on a new branch, outside T3's folders, with no thread.
fn manual_worktree(repo: &Path, path: &Path) -> PathBuf {
    let branch = path.file_name().unwrap().to_str().unwrap();
    git(
        repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            branch,
            path.to_str().unwrap(),
        ],
    );
    path.to_path_buf()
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
