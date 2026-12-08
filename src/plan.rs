//! Groups threads by worktree and decides which worktrees may be deleted.

use crate::git;
use crate::store::ThreadRow;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Selection {
    pub older_than: SignedDuration,
    pub projects: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Inactive, and its commits, or an orphan's files, exist elsewhere. Local
    /// changes are deleted.
    Candidate,
    /// Inactive, but deleting it may lose commits or files that exist nowhere else.
    Skipped,
    /// Active within the selected period.
    Recent,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub settled_at: Option<String>,
    pub last_activity_at: Timestamp,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    pub path: PathBuf,
    pub project: String,
    pub project_root: PathBuf,
    pub status: Status,
    pub reasons: Vec<String>,
    /// Why a candidate loses no work, for example `merged into origin/main (patch check)`.
    pub qualified_by: Option<String>,
    /// The worktree's `.git` file points to git metadata that no longer exists.
    pub orphaned: bool,
    /// False when the safety checks failed, so `--force` can't override the skip.
    #[serde(skip)]
    pub forceable: bool,
    pub last_activity_at: Timestamp,
    pub size_bytes: u64,
    /// Branch checked out in the worktree; `None` for a detached HEAD.
    pub branch: Option<String>,
    /// Whether deleting the worktree also deletes `branch`.
    pub delete_branch: bool,
    pub threads: Vec<Thread>,
}

/// A repository whose `git fetch` failed, so its checks used the local refs.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchFailure {
    pub repository: PathBuf,
    pub error: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub cutoff: Timestamp,
    pub candidates: usize,
    pub candidate_bytes: u64,
    pub skipped: usize,
    pub recent: usize,
    pub fetch_failures: Vec<FetchFailure>,
    /// Candidates and skipped worktrees, least recently active first.
    pub worktrees: Vec<Worktree>,
}

impl Plan {
    /// Evaluates the worktrees of `threads`, plus orphaned `folders` from T3's
    /// worktrees directory that no thread uses.
    pub fn build(
        threads: Vec<ThreadRow>,
        folders: Vec<PathBuf>,
        selection: &Selection,
        now: Timestamp,
    ) -> Plan {
        let cutoff = now - selection.older_than;
        let unused = unused_orphans(&threads, folders);
        let mut groups: BTreeMap<PathBuf, Vec<ThreadRow>> = BTreeMap::new();
        for thread in threads {
            groups
                .entry(thread.worktree_path.clone())
                .or_default()
                .push(thread);
        }
        let selected = |title: &str, id: &str, root: &Path| {
            selection.projects.is_empty()
                || selection
                    .projects
                    .iter()
                    .any(|project| matches(project, title, id, root))
        };
        // Filter whole worktrees, so threads of other projects still count as activity.
        groups.retain(|_, threads| {
            threads
                .iter()
                .any(|t| selected(&t.project_title, &t.project_id, &t.project_root))
        });
        let mut worktrees: Vec<Worktree> = groups
            .into_iter()
            // Paths T3 or the user already removed stay in the database.
            .filter(|(path, _)| path.is_dir())
            .map(|(path, threads)| from_threads(path, threads))
            .chain(
                unused
                    .into_iter()
                    .filter(|w| selected(&w.project, "", &w.project_root)),
            )
            .collect();
        let repositories: BTreeSet<PathBuf> = worktrees
            .iter()
            .filter(|w| !w.orphaned && w.last_activity_at <= cutoff)
            .map(|w| w.project_root.clone())
            .collect();
        let fetch_failures = fetch(&repositories);
        for worktree in &mut worktrees {
            if worktree.last_activity_at <= cutoff {
                evaluate(worktree);
            }
        }
        worktrees.sort_by_key(|worktree| worktree.last_activity_at);
        let count = |status| worktrees.iter().filter(|w| w.status == status).count();
        let (candidates, skipped, recent) = (
            count(Status::Candidate),
            count(Status::Skipped),
            count(Status::Recent),
        );
        let candidate_bytes = worktrees
            .iter()
            .filter(|worktree| worktree.status == Status::Candidate)
            .map(|worktree| worktree.size_bytes)
            .sum();
        Plan {
            cutoff,
            candidates,
            candidate_bytes,
            skipped,
            recent,
            fetch_failures,
            worktrees,
        }
    }

    /// The plan as printed by `plan`: recent worktrees are only counted.
    pub fn without_recent(mut self) -> Plan {
        self.worktrees
            .retain(|worktree| worktree.status != Status::Recent);
        self
    }

    /// The fetch error of `repository`, if its fetch failed.
    pub fn fetch_error(&self, repository: &Path) -> Option<&str> {
        self.fetch_failures
            .iter()
            .find(|failure| failure.repository == repository)
            .map(|failure| failure.error.as_str())
    }
}

fn matches(project: &str, title: &str, id: &str, root: &Path) -> bool {
    let canonical = fs::canonicalize(project).unwrap_or_else(|_| PathBuf::from(project));
    project == title || project == id || canonical == root
}

/// Fetches every repository in parallel and returns the failures.
fn fetch(repositories: &BTreeSet<PathBuf>) -> Vec<FetchFailure> {
    std::thread::scope(|scope| {
        let fetches: Vec<_> = repositories
            .iter()
            .map(|repository| (repository, scope.spawn(|| git::fetch(repository))))
            .collect();
        fetches
            .into_iter()
            .filter_map(|(repository, fetch)| {
                let error = fetch.join().expect("git fetch thread panicked").err()?;
                Some(FetchFailure {
                    repository: repository.clone(),
                    error: format!("{error:#}"),
                })
            })
            .collect()
    })
}

fn is_orphaned(path: &Path) -> bool {
    git::linked_git_dir(path).is_some_and(|git_dir| !git_dir.exists())
}

/// Orphaned worktree folders that no thread uses. They take their project from
/// a thread whose worktree sits in the same project folder, and their activity
/// from the folder's modification time.
fn unused_orphans(threads: &[ThreadRow], folders: Vec<PathBuf>) -> Vec<Worktree> {
    let canonical = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let used: BTreeSet<PathBuf> = threads
        .iter()
        .map(|t| canonical(&t.worktree_path))
        .collect();
    folders
        .into_iter()
        .map(|folder| canonical(&folder))
        .filter(|folder| !used.contains(folder) && is_orphaned(folder))
        .map(|path| {
            let sibling = threads
                .iter()
                .find(|t| canonical(&t.worktree_path).parent() == path.parent());
            let project = sibling.map_or_else(
                || file_name(path.parent().unwrap_or(&path)),
                |t| t.project_title.clone(),
            );
            let project_root = sibling.map_or_else(
                || repository_root(&path).unwrap_or_default(),
                |t| t.project_root.clone(),
            );
            let modified = fs::metadata(&path).and_then(|meta| meta.modified());
            let last_activity_at = modified
                .ok()
                .and_then(|time| Timestamp::try_from(time).ok())
                .unwrap_or_default();
            let mut worktree = from_threads(path, Vec::new());
            (worktree.project, worktree.project_root) = (project, project_root);
            worktree.last_activity_at = last_activity_at;
            worktree
        })
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The main repository an orphaned worktree's `.git` file names, derived from
/// its `<repo>/.git/worktrees/<name>` path. The repository may no longer exist.
fn repository_root(orphan: &Path) -> Option<PathBuf> {
    let git_dir = git::linked_git_dir(orphan)?;
    let worktrees = git_dir.parent()?;
    let dot_git = worktrees.parent()?;
    (worktrees.file_name()? == "worktrees" && dot_git.file_name()? == ".git")
        .then(|| dot_git.parent().map(Path::to_path_buf))
        .flatten()
}

/// A recent worktree; `evaluate` decides the status of inactive ones.
fn from_threads(path: PathBuf, threads: Vec<ThreadRow>) -> Worktree {
    let last_activity_at = threads
        .iter()
        .map(|thread| thread.activity_at)
        .max()
        .unwrap_or_default();
    let (project, project_root) = threads
        .first()
        .map(|t| (t.project_title.clone(), t.project_root.clone()))
        .unwrap_or_default();
    Worktree {
        project,
        project_root,
        status: Status::Recent,
        reasons: Vec::new(),
        qualified_by: None,
        orphaned: is_orphaned(&path),
        forceable: false,
        last_activity_at,
        size_bytes: 0,
        branch: None,
        delete_branch: false,
        threads: threads
            .iter()
            .map(|thread| Thread {
                id: thread.thread_id.clone(),
                title: thread.title.clone(),
                settled_at: thread.settled_at.clone(),
                last_activity_at: thread.activity_at,
            })
            .collect(),
        path,
    }
}

/// Whether deleting a worktree loses work: `Safe` with the check that showed
/// it doesn't, or `Unsafe` with the reason it would.
enum Verdict {
    Safe(String),
    Unsafe(String),
}

fn evaluate(worktree: &mut Worktree) {
    worktree.size_bytes = dir_size(&worktree.path);
    let verdict = if worktree.orphaned {
        orphan_verdict(worktree)
    } else {
        worktree.branch = git::current_branch(&worktree.path).ok().flatten();
        worktree.delete_branch = worktree
            .branch
            .as_deref()
            .is_some_and(|branch| !is_protected(&worktree.project_root, branch));
        commit_verdict(&worktree.path)
    };
    (worktree.status, worktree.forceable) = match verdict {
        Ok(Verdict::Safe(check)) => {
            worktree.qualified_by = Some(check);
            (Status::Candidate, true)
        }
        Ok(Verdict::Unsafe(reason)) => {
            worktree.reasons = vec![reason];
            (Status::Skipped, true)
        }
        Err(error) => {
            worktree.reasons = vec![format!("{error:#}")];
            (Status::Skipped, false)
        }
    };
}

/// Whether HEAD's commits exist outside the worktree: on a remote branch, or
/// merged into the remote default branch by a rebase or squash merge.
/// Uncommitted, untracked and ignored files don't count.
fn commit_verdict(path: &Path) -> anyhow::Result<Verdict> {
    let unpushed = git::unpushed_commits(path)?;
    if unpushed == 0 {
        return Ok(Verdict::Safe("all commits are on a remote branch".into()));
    }
    let noun = if unpushed == 1 { "commit" } else { "commits" };
    let Some(branch) = git::default_branch(path) else {
        return Ok(Verdict::Unsafe(format!(
            "{unpushed} {noun} not on any remote"
        )));
    };
    let upstream = format!("origin/{branch}");
    if git::patch_merged(path, &upstream)? {
        return Ok(Verdict::Safe(format!(
            "merged into {upstream} (patch check)"
        )));
    }
    if git::tree_merged(path, &upstream)? {
        return Ok(Verdict::Safe(format!(
            "merged into {upstream} (tree check)"
        )));
    }
    Ok(Verdict::Unsafe(format!(
        "{unpushed} {noun} not on any remote and not merged into {upstream}"
    )))
}

/// Unknown files listed by name, up to this many.
const LISTED_FILES: usize = 5;

/// Whether the main repository has the content of every file in an orphaned
/// worktree. Points `project_root` at the repository it checked.
fn orphan_verdict(worktree: &mut Worktree) -> anyhow::Result<Verdict> {
    let Some(root) = repository_root(&worktree.path)
        .into_iter()
        .chain([worktree.project_root.clone()])
        .find(|root| root.join(".git").is_dir())
    else {
        return Ok(Verdict::Unsafe(
            "undecided: orphaned worktree whose main repository no longer exists".into(),
        ));
    };
    worktree.project_root = root.clone();
    let (total, unknown) = git::unknown_files(&root.join(".git"), &worktree.path)?;
    if unknown.is_empty() {
        return Ok(Verdict::Safe(format!(
            "orphaned worktree; every file exists in {}",
            root.display()
        )));
    }
    let mut listed = unknown[..unknown.len().min(LISTED_FILES)].join(", ");
    if unknown.len() > LISTED_FILES {
        listed += &format!(" and {} more", unknown.len() - LISTED_FILES);
    }
    Ok(Verdict::Unsafe(format!(
        "orphaned worktree; {} of {total} files not in {}: {listed}",
        unknown.len(),
        root.display()
    )))
}

fn is_protected(repo: &Path, branch: &str) -> bool {
    ["main", "master"].contains(&branch) || git::default_branch(repo).as_deref() == Some(branch)
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => dir_size(&entry.path()),
            _ => entry.metadata().map(|m| m.len()).unwrap_or(0),
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_exactly_at_the_cutoff_is_inactive() {
        let dir = tempfile::TempDir::new().unwrap();
        let now = Timestamp::now();
        let thread = ThreadRow {
            thread_id: "t1".into(),
            title: "t1".into(),
            project_id: "p1".into(),
            project_title: "demo".into(),
            project_root: dir.path().into(),
            worktree_path: dir.path().into(),
            settled_at: None,
            activity_at: now - SignedDuration::from_hours(96),
        };
        let selection = Selection {
            older_than: SignedDuration::from_hours(96),
            projects: Vec::new(),
        };

        let plan = Plan::build(vec![thread], Vec::new(), &selection, now);

        assert_eq!(plan.recent, 0);
    }
}
