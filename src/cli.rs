//! Command-line arguments.

use clap::{Args, Parser, Subcommand};
use jiff::SignedDuration;
use std::path::PathBuf;

/// Delete T3 Code worktrees whose threads have been inactive for a while, and
/// other inactive git worktrees of the same repositories.
///
/// Worktrees that T3 threads use are inactive when their threads are. Linked
/// worktrees of T3's project repositories, and of repositories given with
/// `--repo`, that no thread uses take their activity from git: the newest of
/// their HEAD reflog, their index and HEAD's commit. Their uncommitted and
/// untracked files keep them unless `apply --force` is given. Locked worktrees
/// are always kept.
///
/// Run `plan` to preview, then `apply` with the paths to delete, or `apply`
/// without paths to delete every worktree that qualifies. Both print JSON
/// and run `git fetch --all --prune` once per repository first. Uncommitted, untracked
/// and ignored files, including nested repositories, are deleted with a T3
/// worktree. Worktrees with commits that no remote branch has and that aren't
/// rebase- or squash-merged into the remote default branch, or matched there
/// by subject and author, are skipped unless `apply --force` is given. Without
/// a remote, the patch and tree checks use the local default branch, and only
/// a detached HEAD can pass the subject match. Commits in nested
/// repositories and submodules don't count. Orphaned worktrees, whose git
/// metadata is gone, qualify when the main repository has every file's content.
/// Deleting a worktree also deletes its local branch, except the default branch.
#[derive(Debug, Parser)]
#[command(version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List inactive worktrees and whether they can be deleted.
    Plan(SelectionArgs),
    /// Delete the given worktrees, or every inactive one, if they still qualify.
    ///
    /// Without paths, acts on every worktree older than the cutoff: it deletes
    /// every candidate and reports the skipped ones. With `--force` and no
    /// paths, it deletes every worktree older than the cutoff, including skipped
    /// and orphaned ones, unless its checks failed. Recent worktrees are never
    /// deleted.
    Apply {
        #[command(flatten)]
        selection: SelectionArgs,
        /// Also delete worktrees with unmerged commits, and orphaned worktrees with
        /// unknown files or a missing repository. Worktrees whose checks failed
        /// are still skipped. The result keeps the reasons each forced deletion
        /// was skipped for, and the branch name and SHA to restore it.
        #[arg(long)]
        force: bool,
        /// Worktree paths from `plan`. Without paths, every worktree older than
        /// the cutoff.
        paths: Vec<PathBuf>,
    },
}

#[derive(Debug, Args)]
pub struct SelectionArgs {
    /// Minimum inactivity, as days or hours: 4d, 36h.
    #[arg(long, default_value = "4d", value_parser = parse_age)]
    pub older_than: SignedDuration,
    /// Only this project, by title, id or root path. Repeatable.
    #[arg(long = "project")]
    pub projects: Vec<String>,
    /// Also clean up the linked worktrees of this git repository. Repeatable.
    /// The repositories of T3 projects are always included.
    #[arg(long = "repo")]
    pub repositories: Vec<PathBuf>,
    /// T3 home directory. Defaults to $T3CODE_HOME, then ~/.t3.
    #[arg(long)]
    pub base_dir: Option<PathBuf>,
}

fn parse_age(value: &str) -> Result<SignedDuration, String> {
    let invalid = || format!("expected a number followed by d or h, got {value:?}");
    let (number, unit): (&str, fn(i64) -> SignedDuration) = if let Some(n) = value.strip_suffix('d')
    {
        (n, |days| SignedDuration::from_hours(days * 24))
    } else if let Some(n) = value.strip_suffix('h') {
        (n, SignedDuration::from_hours)
    } else {
        return Err(invalid());
    };
    Ok(unit(i64::from(
        number.parse::<u32>().map_err(|_| invalid())?,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_days_and_hours() {
        assert_eq!(parse_age("4d"), Ok(SignedDuration::from_hours(96)));
        assert_eq!(parse_age("36h"), Ok(SignedDuration::from_hours(36)));
    }

    #[test]
    fn rejects_other_formats() {
        for value in ["", "4", "d", "4w", "-d", "-4d", "1.5d", "4ü"] {
            assert!(parse_age(value).is_err(), "{value:?} should be rejected");
        }
    }
}
