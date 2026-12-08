//! Deletes the worktrees the user confirmed, or every inactive one, if they
//! still qualify.

use crate::git;
use crate::plan::{Plan, Status, Worktree};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OutcomeStatus {
    Deleted,
    Skipped,
    Failed,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchOutcome {
    pub name: String,
    /// Commit the branch pointed to. `git branch <name> <sha>` restores it
    /// until git garbage-collects the commits.
    pub sha: Option<String>,
    pub deleted: bool,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub path: PathBuf,
    pub status: OutcomeStatus,
    pub reasons: Vec<String>,
    pub branch: Option<BranchOutcome>,
    /// Why `git fetch` failed for the worktree's repository, so the checks used
    /// the local refs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_error: Option<String>,
}

/// Deletes `paths`, or every inactive worktree of the plan when `paths` is
/// empty.
pub fn apply(plan: &Plan, paths: &[PathBuf], force: bool) -> Vec<Outcome> {
    if paths.is_empty() {
        return plan
            .worktrees
            .iter()
            .filter(|worktree| worktree.status != Status::Recent)
            .map(|worktree| apply_found(plan, worktree, force))
            .collect();
    }
    paths
        .iter()
        .map(
            |path| match plan.worktrees.iter().find(|w| same_path(&w.path, path)) {
                None => outcome(
                    path,
                    OutcomeStatus::Failed,
                    "not a T3 worktree matching the selection",
                ),
                Some(worktree) => apply_found(plan, worktree, force),
            },
        )
        .collect()
}

fn apply_found(plan: &Plan, worktree: &Worktree, force: bool) -> Outcome {
    Outcome {
        // Orphans aren't fetched.
        fetch_error: plan
            .fetch_error(&worktree.project_root)
            .filter(|_| !worktree.orphaned)
            .map(str::to_string),
        ..apply_one(worktree, force)
    }
}

fn apply_one(worktree: &Worktree, force: bool) -> Outcome {
    match worktree.status {
        Status::Recent => {
            return outcome(
                &worktree.path,
                OutcomeStatus::Skipped,
                "active within the selected period",
            );
        }
        Status::Skipped if !force || !worktree.forceable => {
            return Outcome {
                path: worktree.path.clone(),
                status: OutcomeStatus::Skipped,
                reasons: worktree.reasons.clone(),
                branch: None,
                fetch_error: None,
            };
        }
        _ => {}
    }
    if worktree.orphaned {
        return delete_orphan(worktree);
    }
    let repo = &worktree.project_root;
    let sha = worktree
        .branch
        .as_deref()
        .and_then(|branch| git::branch_sha(repo, branch).ok());
    if let Err(error) = git::remove_worktree(repo, &worktree.path) {
        return outcome(&worktree.path, OutcomeStatus::Failed, &error.to_string());
    }
    let branch = worktree.branch.clone().map(|name| {
        let result = if worktree.delete_branch {
            git::delete_branch(repo, &name).map_err(|error| error.to_string())
        } else {
            Err("default branch is kept".to_string())
        };
        BranchOutcome {
            deleted: result.is_ok(),
            note: result.err(),
            name,
            sha,
        }
    });
    Outcome {
        path: worktree.path.clone(),
        status: OutcomeStatus::Deleted,
        // A forced deletion keeps the reasons it was skipped for.
        reasons: worktree.reasons.clone(),
        branch,
        fetch_error: None,
    }
}

/// Deletes the folder, then lets the main repository, if it still exists,
/// forget the worktree. A failed prune is added to the reasons but doesn't
/// fail the path.
fn delete_orphan(worktree: &Worktree) -> Outcome {
    if let Err(error) = fs::remove_dir_all(&worktree.path) {
        return outcome(&worktree.path, OutcomeStatus::Failed, &error.to_string());
    }
    let repo = &worktree.project_root;
    let mut reasons = worktree.reasons.clone();
    if git::is_repository(repo)
        && let Err(error) = git::prune_worktrees(repo)
    {
        reasons.push(error.to_string());
    }
    Outcome {
        path: worktree.path.clone(),
        status: OutcomeStatus::Deleted,
        reasons,
        branch: None,
        fetch_error: None,
    }
}

fn outcome(path: &Path, status: OutcomeStatus, reason: &str) -> Outcome {
    Outcome {
        path: path.to_path_buf(),
        status,
        reasons: vec![reason.to_string()],
        branch: None,
        fetch_error: None,
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonical(a) == canonical(b)
}
