//! Command-line arguments.

use clap::{Args, Parser, Subcommand};
use jiff::SignedDuration;
use std::path::PathBuf;

/// Delete T3 Code worktrees whose threads have been inactive for a while.
///
/// Run `plan` to preview, then `apply` with the paths to delete. Both print JSON
/// and run `git fetch --all --prune` once per repository first. Uncommitted, untracked
/// and ignored files, including nested repositories, are deleted with the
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
    /// Delete the given worktrees if they still qualify.
    Apply {
        #[command(flatten)]
        selection: SelectionArgs,
        /// Also delete worktrees with unmerged commits, and orphaned worktrees with
        /// unknown files or a missing repository.
        #[arg(long)]
        force: bool,
        /// Worktree paths from `plan`.
        #[arg(required = true)]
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
