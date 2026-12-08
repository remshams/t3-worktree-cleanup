//! Groups threads by worktree and decides which worktrees may be deleted.

use crate::git;
use crate::store::{ProjectRow, ThreadRow, WorktreeFolder};
use anyhow::Context;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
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
    pub origin: Origin,
    pub project: String,
    /// The worktree's repository, canonicalized: its T3 project's root, or for
    /// an orphaned worktree the main repository its `.git` file names when that
    /// still exists. For a worktree only git knows outside T3's projects, the
    /// repository's main worktree.
    pub repository: PathBuf,
    pub status: Status,
    pub reasons: Vec<String>,
    /// Why a candidate loses no work, for example `merged into origin/main (patch check)`.
    pub qualified_by: Option<String>,
    /// The worktree's `.git` file points to git metadata that no longer exists.
    pub orphaned: bool,
    /// Why the worktree is kept even with `--force`, see `keep_reason`.
    #[serde(skip)]
    pub kept: Option<String>,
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
        let roots: BTreeSet<PathBuf> = projects
            .iter()
            .map(|project| &project.root)
            .chain(&selection.repositories)
            .map(|root| canonical(root))
            .collect();
        let t3_folders: BTreeSet<PathBuf> = folders.iter().map(|f| canonical(&f.path)).collect();
        let used: BTreeSet<PathBuf> = threads
            .iter()
            .map(|t| canonical(&t.worktree_path))
            .collect();
        let unused = unused_orphans(&threads, &used, folders);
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
                    .filter(|w| selected(&w.project, "", &w.repository)),
            )
            .chain(
                listed
                    .iter()
                    .filter(|(path, _)| !used.contains(*path) && path.is_dir())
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
            let path = canonical(&worktree.path);
            !roots.iter().any(|root| root.starts_with(&path))
        });
        for worktree in &mut worktrees {
            worktree.kept = keep_reason(&listed, &canonical(&worktree.path), worktree.origin);
            // Only folders in T3's worktrees directory count as orphans, so a
            // stale checkout elsewhere is never deleted with `remove_dir_all`.
            worktree.orphaned &= t3_folders.contains(&canonical(&worktree.path));
            if worktree.orphaned {
                worktree.repository = orphan_repository(&worktree.path, &worktree.repository);
            }
        }
        let repositories: BTreeSet<PathBuf> = worktrees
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
    project == title || project == id || canonical(Path::new(project)) == canonical(root)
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
    root: PathBuf,
}

/// The linked worktrees of the T3 projects' repositories and of
/// `repositories`, by canonical path. Project roots that aren't git
/// repositories are skipped; for `repositories` that's an error.
fn linked_worktrees(
    projects: &[ProjectRow],
    repositories: &[PathBuf],
) -> anyhow::Result<BTreeMap<PathBuf, ListedWorktree>> {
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
    listed: &mut BTreeMap<PathBuf, ListedWorktree>,
    (main, linked): (PathBuf, Vec<git::LinkedWorktree>),
    project: Option<&ProjectRow>,
) {
    let main = canonical(&main);
    let project = project.map_or_else(
        || Project {
            title: folder_name(&main),
            id: String::new(),
            root: main.clone(),
        },
        |p| Project {
            title: p.title.clone(),
            id: p.id.clone(),
            root: canonical(&p.root),
        },
    );
    for worktree in linked {
        listed
            .entry(canonical(&worktree.path))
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
fn from_git(path: &Path, listed: &ListedWorktree, now: Timestamp) -> Worktree {
    let mut worktree = from_threads(path.to_path_buf(), Vec::new());
    worktree.origin = Origin::Git;
    let project = &listed.projects[0];
    worktree.project = project.title.clone();
    worktree.repository = project.root.clone();
    worktree.last_activity_at = git::last_activity(path).unwrap_or(now);
    worktree
}

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn is_orphaned(path: &Path) -> bool {
    git::linked_git_dir(path).is_some_and(|git_dir| !git_dir.exists())
}

/// Orphaned worktree folders that no thread uses. They take their project from
/// a thread whose worktree sits in the same project folder, and their activity
/// from the folder's modification time.
fn unused_orphans(
    threads: &[ThreadRow],
    used: &BTreeSet<PathBuf>,
    folders: Vec<WorktreeFolder>,
) -> Vec<Worktree> {
    folders
        .into_iter()
        .filter(|folder| !used.contains(&canonical(&folder.path)) && is_orphaned(&folder.path))
        .map(|folder| {
            let project_dir = canonical(&folder.project_dir);
            let sibling = threads
                .iter()
                .find(|t| canonical(&t.worktree_path).starts_with(&project_dir));
            let (project, repository) = sibling.map_or_else(
                || (folder.project, PathBuf::new()),
                |t| (t.project_title.clone(), t.project_root.clone()),
            );
            let modified = fs::metadata(&folder.path).and_then(|meta| meta.modified());
            let mut worktree = from_threads(canonical(&folder.path), Vec::new());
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
fn orphan_repository(orphan: &Path, fallback: &Path) -> PathBuf {
    let repository = match git::main_repository(orphan) {
        Some(named) if git::is_repository(&named) || !git::is_repository(fallback) => named,
        _ => fallback.to_path_buf(),
    };
    // A relative `gitdir:` path goes through the orphan, which `apply` deletes
    // before it prunes.
    canonical(&repository)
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
        .map(|t| (t.project_title.clone(), canonical(&t.project_root)))
        .unwrap_or_default();
    let orphaned = is_orphaned(&path);
    Worktree {
        origin: Origin::T3,
        project,
        repository,
        status: Status::Recent,
        reasons: Vec::new(),
        qualified_by: None,
        orphaned,
        kept: None,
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
    let verdict = if let Some(reason) = &worktree.kept {
        Err(anyhow::anyhow!(reason.clone()))
    } else if worktree.orphaned {
        orphan_verdict(worktree)
    } else {
        worktree.branch = git::current_branch(&worktree.path).ok().flatten();
        worktree.delete_branch = worktree
            .branch
            .as_deref()
            .is_some_and(|branch| !is_protected(&worktree.repository, &worktree.path, branch));
        commit_verdict(&worktree.path, worktree.branch.as_deref())
            .and_then(|verdict| local_changes_verdict(worktree, verdict))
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

/// Why the worktree at `path` is kept even with `--force`: git locked it, or
/// deleting it would also delete a linked worktree inside it. In a T3 worktree
/// only a locked one inside counts, as T3 worktrees lose what they contain.
fn keep_reason(
    listed: &BTreeMap<PathBuf, ListedWorktree>,
    path: &Path,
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
                None if origin == Origin::Git && other.is_dir() => "worktree",
                None => return None,
            };
            Some(format!("contains the {inner} {}", other.display()))
        })
}

/// Someone may edit a worktree without T3 threads by hand, so its uncommitted
/// and untracked files keep it unless forced. T3's worktrees lose them.
fn local_changes_verdict(worktree: &Worktree, verdict: Verdict) -> anyhow::Result<Verdict> {
    if worktree.origin == Origin::T3 {
        return Ok(verdict);
    }
    let changes = git::local_changes(&worktree.path)?;
    if changes == 0 {
        return Ok(verdict);
    }
    let reason = format!(
        "{} with uncommitted or untracked changes",
        count(changes, "file")
    );
    Ok(Verdict::Unsafe(match verdict {
        Verdict::Safe(_) => reason,
        Verdict::Unsafe(commits) => format!("{commits}; {reason}"),
    }))
}

/// Whether HEAD's commits exist outside the worktree: on a remote branch, or
/// merged into the default branch by a rebase or squash merge, or by commits
/// with the same subjects. Without a remote, the local default branch stands in
/// for the remote one. Uncommitted, untracked and ignored files don't count.
fn commit_verdict(path: &Path, branch: Option<&str>) -> anyhow::Result<Verdict> {
    let unpushed = git::unpushed_commits(path)?;
    if unpushed == 0 {
        return Ok(Verdict::Safe("all commits are on a remote branch".into()));
    }
    let Some(default_branch) = DefaultBranch::find(path)? else {
        return Ok(Verdict::Unsafe(format!(
            "{} not on any remote",
            count(unpushed, "commit")
        )));
    };
    if git::shallow_without_merge_base(path, &default_branch.reference)? {
        anyhow::bail!(
            "shallow clone without a merge base with {}, so merges can't be checked",
            default_branch.name
        );
    }
    if let Some(check) = merge_check(path, branch, &default_branch.reference)? {
        return Ok(Verdict::Safe(default_branch.merged_by(check)));
    }
    Ok(Verdict::Unsafe(if default_branch.local {
        let missing = git::missing_commits(path, &default_branch.reference)?;
        format!(
            "{} not merged into {}",
            count(missing, "commit"),
            default_branch.label()
        )
    } else {
        format!(
            "{} not on any remote and not merged into {}",
            count(unpushed, "commit"),
            default_branch.name
        )
    }))
}

/// The default branch that merged work lands in: `origin/<default>`, or the local
/// default branch when the repository has no remote.
struct DefaultBranch {
    /// The full ref name, so a local branch called `origin/<branch>` can't
    /// shadow the remote one.
    reference: String,
    name: String,
    local: bool,
}

impl DefaultBranch {
    fn find(path: &Path) -> anyhow::Result<Option<DefaultBranch>> {
        if git::has_remote(path)? {
            return Ok(git::default_branch(path).map(|branch| DefaultBranch {
                reference: format!("refs/remotes/origin/{branch}"),
                name: format!("origin/{branch}"),
                local: false,
            }));
        }
        Ok(git::local_default_branch(path).map(|branch| DefaultBranch {
            reference: format!("refs/heads/{branch}"),
            name: branch,
            local: true,
        }))
    }

    fn label(&self) -> String {
        if self.local {
            format!("{} (local, no remote)", self.name)
        } else {
            self.name.clone()
        }
    }

    fn merged_by(&self, check: &str) -> String {
        if self.local {
            format!("merged into {} (local, no remote; {check})", self.name)
        } else {
            format!("merged into {} ({check})", self.name)
        }
    }
}

/// The first merge check that shows HEAD's commits are in `upstream`. The
/// subject match covers commits a rebase changed before they were merged. A
/// named branch also needs its remote branch merged into `upstream`, so
/// without a remote only a detached HEAD can pass it.
fn merge_check(
    path: &Path,
    branch: Option<&str>,
    upstream: &str,
) -> anyhow::Result<Option<&'static str>> {
    let unmatched = git::unmatched_commits(path, upstream)?;
    if unmatched.is_empty() {
        return Ok(Some("patch check"));
    }
    if git::tree_merged(path, upstream)? {
        return Ok(Some("tree check"));
    }
    // A named branch matches against its merged remote branch, so an unpushed
    // commit can't match an unrelated one on the default branch.
    let merged = match branch {
        Some(branch) => git::branch_subjects_merged(path, branch, upstream, &unmatched)?,
        None => git::subjects_merged(path, upstream, &unmatched)?,
    };
    Ok(merged.then_some("subject match"))
}

fn count(n: usize, noun: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{plural}")
}

/// Unknown files listed by name, up to this many.
const LISTED_FILES: usize = 5;

/// Whether the main repository has the content of every file in an orphaned
/// worktree.
fn orphan_verdict(worktree: &Worktree) -> anyhow::Result<Verdict> {
    let root = &worktree.repository;
    if !git::is_repository(root) {
        return Ok(Verdict::Unsafe(
            "undecided: orphaned worktree whose main repository no longer exists".into(),
        ));
    }
    let (total, unknown) = git::unknown_files(&root.join(".git"), &worktree.path)?;
    if unknown.is_empty() {
        return Ok(Verdict::Safe(format!(
            "orphaned worktree; every file exists in {}",
            root.display()
        )));
    }
    Ok(Verdict::Unsafe(format!(
        "orphaned worktree; {} of {total} files not in {}: {}",
        unknown.len(),
        root.display(),
        list_files(&unknown)
    )))
}

/// The first `LISTED_FILES` paths and how many more there are.
fn list_files(paths: &[String]) -> String {
    let mut listed = paths[..paths.len().min(LISTED_FILES)].join(", ");
    if paths.len() > LISTED_FILES {
        listed += &format!(" and {} more", paths.len() - LISTED_FILES);
    }
    listed
}

/// Whether `branch` must survive deletion. The local default branch counts as
/// the main checkout or the worktree resolves it, since a per-worktree
/// `init.defaultBranch` can differ between them.
fn is_protected(repo: &Path, worktree: &Path, branch: &str) -> bool {
    // `origin/HEAD` protects its branch even when `origin` no longer has it.
    ["main", "master"].contains(&branch)
        || git::remote_head(repo).as_deref() == Some(branch)
        || [repo, worktree]
            .iter()
            .any(|dir| git::local_default_branch(dir).as_deref() == Some(branch))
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
    fn lists_up_to_five_files_and_counts_the_rest() {
        let paths = |n: usize| (1..=n).map(|i| format!("f{i}")).collect::<Vec<_>>();

        assert_eq!(list_files(&paths(5)), "f1, f2, f3, f4, f5");
        assert_eq!(list_files(&paths(6)), "f1, f2, f3, f4, f5 and 1 more");
    }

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
