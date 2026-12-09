//! The cleanup rule: whether deleting an inactive worktree loses work, and
//! which branch may be deleted with it. These domain services ask git about the
//! worktree and its repository.

use crate::git;
use std::path::Path;

/// What the rule found for one worktree.
pub struct Inspection {
    /// `Err` when a check failed.
    pub verdict: anyhow::Result<Verdict>,
    /// Branch checked out in the worktree; `None` for a detached HEAD or an
    /// orphan.
    pub branch: Option<String>,
    /// Whether deleting the worktree may also delete `branch`.
    pub delete_branch: bool,
}

/// Inspects the inactive worktree at `path`. An orphan's files are compared
/// with `repository`; other worktrees need their commits elsewhere and, when
/// it isn't a T3 worktree, no uncommitted or untracked files.
pub fn inspect(path: &Path, repository: &Path, orphaned: bool, t3_worktree: bool) -> Inspection {
    if orphaned {
        return Inspection {
            verdict: orphan_verdict(path, repository),
            branch: None,
            delete_branch: false,
        };
    }
    let branch = git::current_branch(path).ok().flatten();
    let delete_branch = branch
        .as_deref()
        .is_some_and(|branch| !is_protected(repository, path, branch));
    let verdict = commit_verdict(path, branch.as_deref()).and_then(|verdict| {
        // T3's worktrees lose their local changes, as ADR 0006 records.
        if t3_worktree {
            Ok(verdict)
        } else {
            local_changes_verdict(path, verdict)
        }
    });
    Inspection {
        verdict,
        branch,
        delete_branch,
    }
}

/// Whether deleting a worktree loses work: `Safe` with the check that showed
/// it doesn't, or `Unsafe` with the reason it would.
pub enum Verdict {
    Safe(String),
    Unsafe(String),
}

/// Someone may edit a worktree without T3 threads by hand, so its uncommitted
/// and untracked files keep it unless forced.
fn local_changes_verdict(path: &Path, verdict: Verdict) -> anyhow::Result<Verdict> {
    let changes = git::local_changes(path)?;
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
    /// The branch's own name, without `origin/`.
    branch: String,
    local: bool,
}

impl DefaultBranch {
    fn find(path: &Path) -> anyhow::Result<Option<DefaultBranch>> {
        if git::has_remote(path)? {
            return Ok(git::default_branch(path).map(|branch| DefaultBranch {
                reference: format!("refs/remotes/origin/{branch}"),
                name: format!("origin/{branch}"),
                branch,
                local: false,
            }));
        }
        Ok(git::local_default_branch(path).map(|branch| DefaultBranch {
            reference: format!("refs/heads/{branch}"),
            name: branch.clone(),
            branch,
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
fn orphan_verdict(path: &Path, repository: &Path) -> anyhow::Result<Verdict> {
    if !git::is_repository(repository) {
        return Ok(Verdict::Unsafe(
            "undecided: orphaned worktree whose main repository no longer exists".into(),
        ));
    }
    let (total, unknown) = git::unknown_files(&repository.join(".git"), path)?;
    if unknown.is_empty() {
        return Ok(Verdict::Safe(format!(
            "orphaned worktree; every file exists in {}",
            repository.display()
        )));
    }
    Ok(Verdict::Unsafe(format!(
        "orphaned worktree; {} of {total} files not in {}: {}",
        unknown.len(),
        repository.display(),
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

/// Whether `branch` must survive deletion. It asks `DefaultBranch::find`, as
/// the merge checks do, so a change to how they pick the branch they merge into
/// can't leave that branch deletable. Today the other clauses also cover each
/// branch `find` returns; they add the cases it skips. The local default
/// branch counts as the main checkout or the worktree resolves it, since a
/// per-worktree `init.defaultBranch` can differ between them.
fn is_protected(repo: &Path, worktree: &Path, branch: &str) -> bool {
    // A failed lookup keeps the branch.
    let merge_target = match DefaultBranch::find(worktree) {
        Ok(target) => target.is_some_and(|target| target.branch == branch),
        Err(_) => true,
    };
    merge_target
        || ["main", "master"].contains(&branch)
        // `origin/HEAD` protects its branch even when `origin` no longer has it.
        || git::remote_head(repo).as_deref() == Some(branch)
        || [repo, worktree]
            .iter()
            .any(|dir| git::local_default_branch(dir).as_deref() == Some(branch))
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
}
