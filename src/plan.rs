//! Builds the cleanup plan: groups threads by worktree, adds the worktrees git
//! lists and orphaned folders, and assesses each inactive one with the rule.

use crate::git;
use crate::path::CanonicalPath;
use crate::rule::{self, Verdict};
use crate::store::{ProjectRow, ThreadRow, WorktreeFolder};
use anyhow::Context;
use jiff::{SignedDuration, Timestamp};
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Selection {
    pub older_than: SignedDuration,
    pub projects: Vec<String>,
    /// Repositories besides T3's projects whose linked worktrees the plan covers.
    pub repositories: Vec<PathBuf>,
}

/// How the plan found a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// T3 threads use it, or it's an orphan in T3's worktrees directory.
    T3,
    /// Only `git worktree list` knows it, so git's own records give its activity.
    Git,
}

/// What the cleanup rule decided for a worktree.
#[derive(Debug)]
pub enum Assessment {
    /// Active within the selected period.
    Recent,
    /// Inactive, and its commits, or an orphan's files, exist elsewhere. Local
    /// changes are deleted. `qualified_by` names the check that showed it, for
    /// example `merged into origin/main (patch check)`.
    Candidate { qualified_by: String },
    /// Inactive, but deleting it may lose commits or files that exist nowhere
    /// else, the worktree is kept, or a check failed. Not `forceable` in the
    /// last two cases.
    Skipped { reason: String, forceable: bool },
}

/// The `status` an assessment prints as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Candidate,
    Skipped,
    Recent,
}

impl Assessment {
    fn status(&self) -> Status {
        match self {
            Assessment::Recent => Status::Recent,
            Assessment::Candidate { .. } => Status::Candidate,
            Assessment::Skipped { .. } => Status::Skipped,
        }
    }

    /// Why the worktree was skipped; empty otherwise.
    pub fn reasons(&self) -> Vec<String> {
        match self {
            Assessment::Skipped { reason, .. } => vec![reason.clone()],
            _ => Vec::new(),
        }
    }
}

/// Prints as the `status`, `reasons` and `qualifiedBy` fields of a worktree.
impl Serialize for Assessment {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let qualified_by = match self {
            Assessment::Candidate { qualified_by } => Some(qualified_by),
            _ => None,
        };
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("status", &self.status())?;
        map.serialize_entry("reasons", &self.reasons())?;
        map.serialize_entry("qualifiedBy", &qualified_by)?;
        map.end()
    }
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
    pub origin: Origin,
    pub project: String,
    /// The worktree's repository, canonicalized: its T3 project's root, or for
    /// an orphaned worktree the main repository its `.git` file names when that
    /// still exists. For a worktree only git knows outside T3's projects, the
    /// repository's main worktree.
    pub repository: CanonicalPath,
    #[serde(flatten)]
    pub assessment: Assessment,
    /// The worktree's `.git` file points to git metadata that no longer exists.
    pub orphaned: bool,
    /// Why the worktree is kept even with `--force`, see `keep_reason`.
    #[serde(skip)]
    pub kept: Option<String>,
    pub last_activity_at: Timestamp,
    pub size_bytes: u64,
    /// Branch checked out in the worktree; `None` for a detached HEAD, an
    /// orphan, a kept or recent worktree, or when git can't tell.
    pub branch: Option<String>,
    /// Whether deleting the worktree also deletes `branch`.
    pub delete_branch: bool,
    pub threads: Vec<Thread>,
}

/// A repository whose `git fetch` failed, so its checks used the local refs.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchFailure {
    pub repository: CanonicalPath,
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
    /// worktrees directory that no thread uses, plus the linked worktrees of
    /// `projects` and the selected repositories that no thread uses. Fails
    /// when a selected repository can't be listed.
    pub fn build(
        threads: Vec<ThreadRow>,
        folders: Vec<WorktreeFolder>,
        projects: &[ProjectRow],
        selection: &Selection,
        now: Timestamp,
    ) -> anyhow::Result<Plan> {
        let cutoff = now - selection.older_than;
        let listed = linked_worktrees(projects, &selection.repositories)?;
        let roots: BTreeSet<CanonicalPath> = projects
            .iter()
            .map(|project| &project.root)
            .chain(&selection.repositories)
            .map(|root| CanonicalPath::new(root))
            .collect();
        let t3_folders: BTreeSet<CanonicalPath> = folders
            .iter()
            .map(|f| CanonicalPath::new(&f.path))
            .collect();
        let used: BTreeSet<CanonicalPath> = threads
            .iter()
            .map(|t| CanonicalPath::new(&t.worktree_path))
            .collect();
        let unused = unused_orphans(&threads, &used, folders);
        let mut groups: BTreeMap<PathBuf, Vec<ThreadRow>> = BTreeMap::new();
        for thread in threads {
            groups
                .entry(thread.worktree_path.clone())
                .or_default()
                .push(thread);
        }
        let selected = |title: &str, id: &str, root: &CanonicalPath| {
            selection.projects.is_empty()
                || selection
                    .projects
                    .iter()
                    .any(|project| matches(project, title, id, root))
        };
        // Filter whole worktrees, so threads of other projects still count as activity.
        groups.retain(|_, threads| {
            threads.iter().any(|t| {
                selected(
                    &t.project_title,
                    &t.project_id,
                    &CanonicalPath::new(&t.project_root),
                )
            })
        });
        let mut worktrees: Vec<Worktree> = groups
            .into_iter()
            // Paths T3 or the user already removed stay in the database.
            .filter(|(path, _)| path.is_dir())
            .map(|(path, threads)| from_threads(path, threads))
            .chain(
                unused
                    .into_iter()
                    .filter(|w| selected(&w.project, "", &w.repository)),
            )
            .chain(
                listed
                    .iter()
                    .filter(|(path, _)| !used.contains(*path) && path.as_path().is_dir())
                    .filter(|(_, w)| {
                        w.projects
                            .iter()
                            .any(|p| selected(&p.title, &p.id, &p.root))
                    })
                    .map(|(path, w)| from_git(path, w, now)),
            )
            .collect();
        // A project root or `--repo` path may be, or sit inside, a linked worktree.
        worktrees.retain(|worktree| {
            let path = CanonicalPath::new(&worktree.path);
            !roots.iter().any(|root| root.starts_with(&path))
        });
        for worktree in &mut worktrees {
            let path = CanonicalPath::new(&worktree.path);
            worktree.kept = keep_reason(&listed, &path, worktree.origin);
            // Only folders in T3's worktrees directory count as orphans, so a
            // stale checkout elsewhere is never deleted with `remove_dir_all`.
            worktree.orphaned &= t3_folders.contains(&path);
            if worktree.orphaned {
                worktree.repository = orphan_repository(&worktree.path, &worktree.repository);
            }
        }
        let repositories: BTreeSet<CanonicalPath> = worktrees
            .iter()
            .filter(|w| !w.orphaned && w.kept.is_none() && w.last_activity_at <= cutoff)
            .map(|w| w.repository.clone())
            .collect();
        let fetch_failures = fetch(&repositories);
        for worktree in &mut worktrees {
            if worktree.last_activity_at <= cutoff {
                evaluate(worktree);
            }
        }
        worktrees.sort_by_key(|worktree| worktree.last_activity_at);
        let count = |status| {
            worktrees
                .iter()
                .filter(|w| w.assessment.status() == status)
                .count()
        };
        let (candidates, skipped, recent) = (
            count(Status::Candidate),
            count(Status::Skipped),
            count(Status::Recent),
        );
        let candidate_bytes = worktrees
            .iter()
            .filter(|worktree| worktree.assessment.status() == Status::Candidate)
            .map(|worktree| worktree.size_bytes)
            .sum();
        Ok(Plan {
            cutoff,
            candidates,
            candidate_bytes,
            skipped,
            recent,
            fetch_failures,
            worktrees,
        })
    }

    /// The plan as printed by `plan`: recent worktrees are only counted.
    pub fn without_recent(mut self) -> Plan {
        self.worktrees
            .retain(|worktree| worktree.assessment.status() != Status::Recent);
        self
    }

    /// The fetch error of `repository`, if its fetch failed.
    pub fn fetch_error(&self, repository: &CanonicalPath) -> Option<&str> {
        self.fetch_failures
            .iter()
            .find(|failure| failure.repository == *repository)
            .map(|failure| failure.error.as_str())
    }
}

fn matches(project: &str, title: &str, id: &str, root: &CanonicalPath) -> bool {
    project == title || project == id || CanonicalPath::new(Path::new(project)) == *root
}

/// Fetches every repository in parallel and returns the failures.
fn fetch(repositories: &BTreeSet<CanonicalPath>) -> Vec<FetchFailure> {
    std::thread::scope(|scope| {
        let fetches: Vec<_> = repositories
            .iter()
            .map(|repository| (repository, scope.spawn(|| git::fetch(repository.as_path()))))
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

/// A linked worktree that git lists, with the projects it belongs to.
struct ListedWorktree {
    locked: Option<String>,
    /// Every T3 project and `--repo` that lists it. The plan shows the first;
    /// `--project` matches any of them.
    projects: Vec<Project>,
}

#[derive(Clone)]
struct Project {
    title: String,
    /// Empty for a `--repo` repository.
    id: String,
    /// T3's project root, else the main worktree or the bare repository.
    root: CanonicalPath,
}

/// The linked worktrees of the T3 projects' repositories and of
/// `repositories`, by canonical path. Project roots that aren't git
/// repositories are skipped; for `repositories` that's an error.
fn linked_worktrees(
    projects: &[ProjectRow],
    repositories: &[PathBuf],
) -> anyhow::Result<BTreeMap<CanonicalPath, ListedWorktree>> {
    let mut listed = BTreeMap::new();
    for project in projects {
        if let Ok(listing) = git::list_worktrees(&project.root) {
            add_listing(&mut listed, listing, Some(project));
        }
    }
    for repository in repositories {
        let listing = git::list_worktrees(repository).with_context(|| {
            format!(
                "cannot list the worktrees of --repo {}",
                repository.display()
            )
        })?;
        add_listing(&mut listed, listing, None);
    }
    Ok(listed)
}

/// Adds the worktrees of one repository. Without a T3 project, the main
/// worktree's folder name is the project.
fn add_listing(
    listed: &mut BTreeMap<CanonicalPath, ListedWorktree>,
    (main, linked): (PathBuf, Vec<git::LinkedWorktree>),
    project: Option<&ProjectRow>,
) {
    let main = CanonicalPath::new(&main);
    let project = project.map_or_else(
        || Project {
            title: folder_name(main.as_path()),
            id: String::new(),
            root: main.clone(),
        },
        |p| Project {
            title: p.title.clone(),
            id: p.id.clone(),
            root: CanonicalPath::new(&p.root),
        },
    );
    for worktree in linked {
        listed
            .entry(CanonicalPath::new(&worktree.path))
            .or_insert_with(|| ListedWorktree {
                locked: worktree.locked,
                projects: Vec::new(),
            })
            .projects
            .push(project.clone());
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A worktree no thread uses. Its activity comes from git's records; when
/// they can't be read, it counts as active `now`.
fn from_git(path: &CanonicalPath, listed: &ListedWorktree, now: Timestamp) -> Worktree {
    let mut worktree = from_threads(path.as_path().to_path_buf(), Vec::new());
    worktree.origin = Origin::Git;
    let project = &listed.projects[0];
    worktree.project = project.title.clone();
    worktree.repository = project.root.clone();
    worktree.last_activity_at = git::last_activity(path.as_path()).unwrap_or(now);
    worktree
}

fn is_orphaned(path: &Path) -> bool {
    git::linked_git_dir(path).is_some_and(|git_dir| !git_dir.exists())
}

/// Orphaned worktree folders that no thread uses. They take their project from
/// a thread whose worktree sits in the same project folder, and their activity
/// from the folder's modification time.
fn unused_orphans(
    threads: &[ThreadRow],
    used: &BTreeSet<CanonicalPath>,
    folders: Vec<WorktreeFolder>,
) -> Vec<Worktree> {
    folders
        .into_iter()
        .filter(|folder| {
            !used.contains(&CanonicalPath::new(&folder.path)) && is_orphaned(&folder.path)
        })
        .map(|folder| {
            let project_dir = CanonicalPath::new(&folder.project_dir);
            let sibling = threads
                .iter()
                .find(|t| CanonicalPath::new(&t.worktree_path).starts_with(&project_dir));
            let (project, repository) = sibling.map_or_else(
                || (folder.project, CanonicalPath::default()),
                |t| (t.project_title.clone(), CanonicalPath::new(&t.project_root)),
            );
            let modified = fs::metadata(&folder.path).and_then(|meta| meta.modified());
            let path = CanonicalPath::new(&folder.path).as_path().to_path_buf();
            let mut worktree = from_threads(path, Vec::new());
            worktree.project = project;
            worktree.repository = repository;
            worktree.last_activity_at = modified
                .ok()
                .and_then(|time| Timestamp::try_from(time).ok())
                .unwrap_or_default();
            worktree
        })
        .collect()
}

/// The main repository of an orphaned worktree: the one its `.git` file names,
/// else `fallback`, its project's repository. Neither may exist any more.
fn orphan_repository(orphan: &Path, fallback: &CanonicalPath) -> CanonicalPath {
    match git::main_repository(orphan) {
        // Canonical, as a relative `gitdir:` path goes through the orphan,
        // which `apply` deletes before it prunes.
        Some(named) if git::is_repository(&named) || !git::is_repository(fallback.as_path()) => {
            CanonicalPath::new(&named)
        }
        _ => fallback.clone(),
    }
}

/// A recent worktree; `evaluate` decides the status of inactive ones.
fn from_threads(path: PathBuf, threads: Vec<ThreadRow>) -> Worktree {
    let last_activity_at = threads
        .iter()
        .map(|thread| thread.activity_at)
        .max()
        .unwrap_or_default();
    let (project, repository) = threads
        .first()
        .map(|t| (t.project_title.clone(), CanonicalPath::new(&t.project_root)))
        .unwrap_or_default();
    let orphaned = is_orphaned(&path);
    Worktree {
        origin: Origin::T3,
        project,
        repository,
        assessment: Assessment::Recent,
        orphaned,
        kept: None,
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

fn evaluate(worktree: &mut Worktree) {
    worktree.size_bytes = dir_size(&worktree.path);
    if let Some(reason) = &worktree.kept {
        worktree.assessment = Assessment::Skipped {
            reason: reason.clone(),
            forceable: false,
        };
        return;
    }
    let inspection = rule::inspect(
        &worktree.path,
        worktree.repository.as_path(),
        worktree.orphaned,
        worktree.origin == Origin::T3,
    );
    worktree.branch = inspection.branch;
    worktree.delete_branch = inspection.delete_branch;
    worktree.assessment = match inspection.verdict {
        Ok(Verdict::Safe(qualified_by)) => Assessment::Candidate { qualified_by },
        Ok(Verdict::Unsafe(reason)) => Assessment::Skipped {
            reason,
            forceable: true,
        },
        Err(error) => Assessment::Skipped {
            reason: format!("{error:#}"),
            forceable: false,
        },
    };
}

/// Why the worktree at `path` is kept even with `--force`: git locked it, or
/// deleting it would also delete a linked worktree inside it. In a T3 worktree
/// only a locked one inside counts, as T3 worktrees lose what they contain.
fn keep_reason(
    listed: &BTreeMap<CanonicalPath, ListedWorktree>,
    path: &CanonicalPath,
    origin: Origin,
) -> Option<String> {
    listed
        .iter()
        .filter(|(other, _)| other.starts_with(path))
        .find_map(|(other, worktree)| {
            let lock = worktree.locked.as_deref();
            if other == path {
                return lock.map(|reason| match reason {
                    "" => "locked".into(),
                    reason => format!("locked: {reason}"),
                });
            }
            let inner = match lock {
                Some(_) => "locked worktree",
                None if origin == Origin::Git && other.as_path().is_dir() => "worktree",
                None => return None,
            };
            Some(format!(
                "contains the {inner} {}",
                other.as_path().display()
            ))
        })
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
            repositories: Vec::new(),
        };

        let plan = Plan::build(vec![thread], Vec::new(), &[], &selection, now).unwrap();

        assert_eq!(plan.recent, 0);
    }
}
