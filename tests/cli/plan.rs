//! What `plan` lists: activity, filters, fetches, sizes and the T3 home.

use crate::support::{Fixture, OLD, commit, git, now, statuses, timestamp};
use rusqlite::params;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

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
