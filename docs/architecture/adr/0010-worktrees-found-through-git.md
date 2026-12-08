# 0010: clean up worktrees that only git knows

## Status

Partially superseded by
[ADR 0011](0011-architecture-standard-and-ddd-subset.md); all other decisions
remain accepted.

## Date

2026-12-08

## Context

The tool only found worktrees through T3: threads with a worktree path and
orphaned folders in T3's worktrees directory. Worktrees created by other coding
agents, such as Claude Code in `.claude/worktrees/`, or by hand with
`git worktree add`, stayed on disk. So did T3 worktrees whose threads were
removed from the database.

Git already records every linked worktree in its main repository, and
`git worktree list --porcelain` prints them with their lock state. The tool
needs the repositories, not the worktree folders. Worktrees without threads
have no T3 activity, and someone may edit them by hand.

## Decision

The plan also covers the linked worktrees of every T3 project's repository,
including deleted and archived projects, and of each repository given with
`--repo`. A project root that isn't a git repository is skipped; a `--repo`
that can't be listed stops the tool. The main worktree, bare repositories, and
worktrees that are or contain a T3 project root or a `--repo` path are never
candidates. Each worktree reports an `origin`: `t3` when threads use
it or it's an orphan in T3's worktrees directory, `git` when only git lists it.
`--project` matches a git worktree by its T3 project or, for `--repo`, by the
main worktree's folder name or root. When several projects or `--repo` list one
repository, any of them matches. `project` and `projectRoot` come from the first
T3 project, or from `--repo` when no T3 project lists the repository.

This record supersedes one clause of [ADR 0004](0004-read-t3-state-locally.md):
"Read the state database with a read-only connection, in one query." The tool
reads threads and projects in two read-only queries. It also supersedes one
clause of [ADR 0002](0002-keep-the-tool-small.md) for worktrees that git lists:
"No orphan cleanup: folders that no thread references are left to the user."

Activity follows this order:

1. A worktree that T3 threads use keeps the thread activity from
   [ADR 0005](0005-own-cleanup-rule.md), even when git shows newer activity.
2. A worktree without threads that git lists takes the newest of the
   modification times of its HEAD reflog and index and HEAD's committer date.
   When none of them can be read, it counts as active now.
   The tool reads local changes with `git --no-optional-locks status`, so its
   own check doesn't refresh the index and count as activity.
3. An orphan without threads keeps the folder's modification time from
   [ADR 0007](0007-merged-work-and-orphans.md), because its git metadata is
   gone.

This record supersedes one clause of [ADR 0006](0006-delete-local-changes.md)
for worktrees with origin `git`: "Uncommitted and untracked changes no longer
make a worktree `skipped`." Such a worktree with uncommitted or untracked files
is skipped, and `apply --force` overrides that. Ignored files don't count. T3
worktrees keep the ADR 0006 rule.

Locked worktrees are skipped for every origin, and `--force` doesn't override
that, as `git worktree remove --force` doesn't either. A worktree that contains
a locked worktree is skipped the same way, because deleting it would delete the
locked one. So is a `git` worktree that contains any other linked worktree,
which may be recent or have changes; it qualifies once the inner one is gone.
T3 worktrees keep the ADR 0006 rule for unlocked inner worktrees. For the
worktrees skipped here, this supersedes another clause of ADR 0006: "A worktree
that is inactive for longer than `--older-than` is a candidate whatever its
working tree contains". Orphan detection and folder deletion stay limited to
T3's worktrees directory.

## Consequences

One run cleans up stale worktrees from any tool in the selected repositories.
Git activity misses edits made without running git, so a worktree that someone
only edits with an editor can turn inactive; the local-changes guard keeps it
unless forced. A T3 worktree used from a terminal after its threads went quiet
can still be deleted, with its uncommitted files, as before. Repositories that
neither T3 nor `--repo` names aren't searched; the tool doesn't scan
directories. Inactive git worktrees add their repository to the fetch, so a
`--repo` repository is fetched once like a T3 project.
