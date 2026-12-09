---
name: t3-worktree-cleanup
description: Find and delete T3 Code worktrees whose threads have been inactive for days, including worktrees shared by several threads, and other inactive git worktrees of the same or named repositories. Use when the user asks to clean up, prune or free disk space from T3 or git worktrees, or asks which worktrees can be deleted.
---

# T3 worktree cleanup

`t3-worktree-cleanup` deletes T3 Code worktrees and their local branches when no
thread using the worktree has had activity for a given period. It also deletes
inactive linked worktrees of T3's project repositories, and of repositories
passed with `--repo`, that no thread uses. Always preview,
show the user what will be deleted and get explicit confirmation before `apply`.

## 1. Preview

```sh
t3-worktree-cleanup plan [--older-than 4d] [--project <title|id|root>]... [--repo <path>]...
```

Add `--base-dir <dir>` when T3 doesn't use `$T3CODE_HOME` or `~/.t3`. For
another machine, run the same command there, for example `ssh <host>
t3-worktree-cleanup plan`.

The output is JSON:

- `cutoff`: worktrees last active at or before this time are inactive.
- `candidates`, `candidateBytes`, `skipped`, `recent`: counts and the disk space
  candidates use. Recent worktrees are only counted.
- `fetchFailures[]`: repositories whose `git fetch --prune` failed, with
  `repository` and `error`. Their checks used the local refs, which may be
  stale.
- `worktrees[]`: `path` (with symlinks resolved), `origin` (`t3` or `git`),
  `project`, `repository` (the path git runs in for the worktree's repository:
  the T3 project root, which can sit inside a checkout, the main worktree or a
  bare repository; empty for an orphan whose repository is unknown), `status`
  (`candidate` or `skipped`), `reasons`, `qualifiedBy`, `orphaned`,
  `lastActivityAt`, `sizeBytes`, `branch`, `deleteBranch` and `threads[]` with
  `id`, `title`, `settledAt` and `lastActivityAt`.

`qualifiedBy` says why a candidate loses no commits: `all commits are on a
remote branch`, `merged into origin/<default> (patch check)` for rebase merges,
`(tree check)` for squash merges, `(subject match)` when a merged commit has
the same subject and author email as each remaining commit, or,
for an orphan, that every file exists in the main repository. In a repository
without a remote, the checks run against the local default branch and read, for
example, `merged into main (local, no remote; patch check)`.

The subject match is weaker evidence than the other checks. An unrelated
commit with the same subject and author also matches, so the changes may never
have landed. A named branch matches only against the first-parent commits of
its own `origin/<branch>` that HEAD lacks, and that branch must be merged into
the default branch. If that remote branch was rebased onto the default branch
and force-pushed, those commits include default-branch commits. A detached
HEAD matches against the default branch.

An orphaned worktree (`orphaned: true`) is a folder whose git metadata is gone.
It may have no threads.

A worktree with `origin: "git"` has no threads; only `git worktree list` knows
it. For a `--repo` repository that no T3 project lists, its `project` is the
main worktree's folder name; otherwise it is the T3 project's title. Its
`lastActivityAt` is the newest of its HEAD reflog, its index and HEAD's commit,
so edits made without running git don't count. Uncommitted or untracked files
make it `skipped`. Locked worktrees, and worktrees that
contain one, are `skipped` whatever their origin, and `--force` doesn't
override that. The same holds for a `git` worktree that contains another linked
worktree: delete the inner one first, then run `plan` again.

## 2. Show the user

Present a table with one row per worktree: project, worktree folder name,
branch, last activity, size, number of threads and thread titles. List skipped
worktrees separately with their reasons. State the total size of the candidates.

Tell the user that:

- the worktree's local branch is deleted too, unless `deleteBranch` is false;
- worktrees with `origin: "git"` may come from another agent or from the user
  working by hand; list them separately;
- the listed threads can't recreate their worktree afterwards, so continuing
  that work needs a new thread;
- uncommitted, untracked and ignored files (such as `.env`) in a deleted
  worktree are lost, including nested git repositories and submodules with
  their unpushed commits, and for `t3` worktrees the linked worktrees inside
  them;
- skipped worktrees have commits that are neither on a remote nor merged,
  have uncommitted or untracked files (`origin: "git"` only), or are orphans
  with files the repository lacks or without a repository (`undecided`).
  `--force` would delete them, unless the reason is a failed git check, a
  lock or a worktree inside, which `--force` can't override;
- if `fetchFailures` isn't empty, the merge checks for those repositories used
  stale refs;
- candidates qualified by `subject match` rest on matching commit subjects and
  authors, not patches. List them separately so the user can check them.

Ask which worktrees to delete. Never pass `--force` unless the user explicitly
asks to delete skipped worktrees. For an undecided orphan, show its size and
path and let the user decide.

## 3. Apply

Pass the same `--older-than`, `--project`, `--repo` and `--base-dir` options as
the preview, and either exactly the confirmed paths or, when the user confirmed
every candidate, no paths:

```sh
t3-worktree-cleanup apply [options] <path>...           # the confirmed paths
t3-worktree-cleanup apply [options]                     # every candidate
t3-worktree-cleanup apply [options] --force <path>...   # only confirmed skipped ones
t3-worktree-cleanup apply [options] --force             # everything older than the cutoff
```

`apply` without paths deletes every candidate and reports the skipped ones.
`apply --force` without paths deletes every worktree older than the cutoff,
including skipped and orphaned ones, losing their unmerged commits and unknown
files; only locked worktrees and ones that contain them, `git` worktrees that
contain another worktree, worktrees whose git checks failed and recent ones
stay. Use it only
when the user explicitly asks to delete everything older than the cutoff.
Write confirmed paths out literally. Never build the list with a shell variable
or filter that can come out empty: `apply` with an empty list deletes every
candidate, and `apply --force` everything older than the cutoff.

Without paths, `apply` builds a fresh plan, so a worktree that became inactive
after the preview is included. Tell the user before running it. If the
preview had `fetchFailures`, the checks for those repositories may run on stale
refs again; point this out and let the user choose explicit paths instead.

`apply` fetches again, re-checks each worktree and prints one result per
worktree with `path` (with symlinks resolved, or as given when no worktree
matches it), `status` (`deleted`, `skipped` or `failed`), `reasons`, `branch`
(`name`, `repository`, `sha`, `deleted`, `note`) and, when the repository's
fetch failed, `fetchError`. Orphans have no `branch`. A forced deletion keeps
the `reasons` it was skipped for, which say what was lost. A deleted orphan's
`reasons` also mention a failed `git worktree prune`, if any. Exit code 1 means
at least one worktree failed; 2 means the tool could not run.

Report what was deleted and any failures, and for forced deletions what was
lost. Include each deleted branch with its SHA so the user can restore it with
`git -C <branch.repository> branch <name> <sha>` until git garbage-collects
the commits.
