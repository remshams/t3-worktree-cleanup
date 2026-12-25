//! The temporary T3 home and git repositories the end-to-end tests run on.

use rusqlite::{Connection, params};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

pub const OLD: &str = "2026-01-01T00:00:00.000Z";

pub fn git(dir: &Path, args: &[&str]) -> String {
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
pub fn commit(dir: &Path, file: &str, content: &str) {
    std::fs::write(dir.join(file), content).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "--quiet", "-m", file]);
}

/// The CLI with `home` as its home folder, so that a test never reaches the real
/// `~/.t3`. Start the binary only through this function.
pub fn cli(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_t3-worktree-cleanup"));
    command.env("HOME", home).env_remove("T3CODE_HOME");
    command
}

pub struct Fixture {
    pub dir: TempDir,
    pub db: Connection,
}

impl Fixture {
    /// A project `demo` cloned from a local origin, and an empty T3 database.
    pub fn new() -> Fixture {
        // The CLI prints canonical paths, and the temp folder can be behind a symlink.
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let dir = TempDir::new_in(temp).unwrap();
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

    pub fn root(&self) -> PathBuf {
        self.dir.path().join("demo")
    }

    /// Adds a worktree on a new branch and pushes it, so it has no unpushed commits.
    pub fn worktree(&self, name: &str) -> PathBuf {
        self.worktree_in("demo", name)
    }

    /// Like `worktree`, in T3's worktree folder `folder` instead of `demo`.
    pub fn worktree_in(&self, folder: &str, name: &str) -> PathBuf {
        let path = self.dir.path().join("t3/worktrees").join(folder).join(name);
        manual_worktree(&self.root(), &path);
        git(&path, &["push", "--quiet", "origin", name]);
        path
    }

    pub fn thread(&self, id: &str, worktree: &Path, created_at: &str) {
        let payload = serde_json::json!({ "worktreePath": worktree, "settledAt": created_at });
        self.db
            .execute(
                "INSERT INTO orchestration_v2_projection_threads VALUES (?1, 'p1', ?1, ?2, ?3)",
                params![id, created_at, payload.to_string()],
            )
            .unwrap();
    }

    pub fn run(&self, args: &[&str]) -> (i32, Value) {
        let output = cli(self.dir.path())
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

    pub fn plan(&self) -> Value {
        let (code, plan) = self.run(&["plan"]);
        assert_eq!(code, 0);
        plan
    }

    pub fn origin(&self) -> PathBuf {
        self.dir.path().join("origin.git")
    }

    /// Deletes `branch` on the origin only, as a merged PR does, so the local
    /// clone keeps a stale `origin/<branch>` until it fetches with `--prune`.
    pub fn delete_remote_branch(&self, branch: &str) {
        git(&self.origin(), &["branch", "-D", branch]);
    }

    /// The plan's worktree or the outcome with `path`.
    pub fn entry<'a>(items: &'a Value, path: &Path) -> &'a Value {
        items
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["path"] == path.to_str().unwrap())
            .unwrap_or_else(|| panic!("{} not in {items:#}", path.display()))
    }
}

/// Fails when the output has a field that the agent skill doesn't name as
/// `` `field` `` or `` `field[]` ``, so new fields get documented where agents
/// read them.
fn assert_documented(value: &Value) {
    const SKILL: &str = include_str!("../../skills/t3-worktree-cleanup/SKILL.md");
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
pub fn timestamp(at: jiff::Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn now() -> String {
    timestamp(jiff::Timestamp::now())
}

/// Worktrees or outcomes as (folder name, status) pairs.
pub fn statuses(items: &Value) -> Vec<(String, String)> {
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

/// Deletes the worktree's metadata in the main repository, so its `.git` file
/// points nowhere.
pub fn orphan(fixture: &Fixture, worktree: &Path) {
    let name = worktree.file_name().unwrap().to_str().unwrap();
    std::fs::remove_dir_all(fixture.root().join(".git/worktrees").join(name)).unwrap();
}

/// An orphaned worktree of the project `vanished`, whose main repository
/// doesn't exist.
pub fn stray_orphan(fixture: &Fixture) -> PathBuf {
    let stray = fixture.dir.path().join("t3/worktrees/vanished/stray");
    std::fs::create_dir_all(&stray).unwrap();
    let git_dir = fixture.dir.path().join("vanished/.git/worktrees/stray");
    std::fs::write(stray.join(".git"), format!("gitdir: {}", git_dir.display())).unwrap();
    stray
}

/// Adds a linked worktree on a new branch, outside T3's folders, with no thread.
pub fn manual_worktree(repo: &Path, path: &Path) -> PathBuf {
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
