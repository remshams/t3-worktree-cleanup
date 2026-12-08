# 0007: fetch first, treat merged work as safe and handle orphaned worktrees

## Status

Partially superseded by [ADR 0008](0008-local-upstream-and-subject-match.md);
all other decisions remain accepted.

## Date

2026-12-08

## Context

On a real run, `plan --older-than 7d` found 2 candidates and skipped 32
worktrees. Most skipped ones were already merged. The unpushed-commit guard runs
`git rev-list HEAD --not --remotes`, so a branch that was squash- or
rebase-merged and then deleted on the remote looks like unpushed work. Stale
remote-tracking refs make the result depend on when the user last fetched.

Some folders under `<T3 home>/worktrees` point to git metadata that no longer
exists, for example after the main repository's `.git/worktrees/<name>` was
removed. One such folder held 11 GB and no thread used it. Every git command in
it fails, so the tool reported a failed check that `--force` can't override.

## Decision

This record supersedes one clause of [ADR 0006](0006-delete-local-changes.md):
"Commits that no remote branch contains still make a worktree `skipped`". It
also supersedes one clause of [ADR 0004](0004-read-t3-state-locally.md):
"Change the filesystem only through `git worktree remove` and `git branch -D`,
run from the project's root."

`plan` and `apply` run `git fetch --all --prune` once per repository with
inactive worktrees that aren't orphaned, so every remote the first check uses
is current. A failed fetch doesn't stop the run. The checks
use the local refs and the output names the failure.

A worktree's commits are safe when the first of these checks passes:

1. No commit on HEAD is missing from the remote-tracking branches.
2. Every commit on HEAD that `origin/<default>` lacks has a commit with the
   same patch upstream, which covers rebase merges. This works like
   `git cherry origin/<default> HEAD`, but compares `git patch-id --verbatim`,
   because `git cherry` ignores whitespace changes. Merge commits can hold
   changes their patches don't show, so HEAD must have none that upstream
   lacks.
3. `git merge-tree --write-tree origin/<default> HEAD` gives the tree of
   `origin/<default>`, which covers squash merges. A conflict counts as not
   merged. An unrelated history merges against an empty base, so it counts as
   merged only when every file of HEAD is unchanged upstream. The merge writes
   its objects to a temporary directory, so the repository doesn't change.

`<default>` comes from `origin/HEAD`, then `origin/main` or `origin/master`,
skipping refs that don't exist. Without any of them only the first check runs.
In a shallow clone where HEAD and `<default>` have no merge base, the checks
fail, so `--force` can't delete the worktree.
The plan names the passing check in `qualifiedBy`. The branch `origin/HEAD`
names stays protected from deletion even when the remote no longer has it.

An orphaned worktree is a folder in `<T3 home>/worktrees/<project>/` whose
`.git` file points to a missing git directory, whether or not a thread uses it.
A stale checkout elsewhere stays a failed check, so the tool never removes it.
Symlinked folders are skipped. When the main repository still
exists, the tool hashes every file git wouldn't ignore without writing objects
and looks the hashes up in the repository. The orphan is a candidate when every
file is there, and skipped with the unknown files listed otherwise. Without the
main repository it is skipped as undecided. `--force` can delete both. `apply`
deletes an orphan by removing its folder, then runs `git worktree prune` in the
main repository if it exists.

## Consequences

Merged branches become candidates without `--force`. The plan needs network
access to be accurate and takes longer, about a second per repository plus
5 to 40 ms per check and worktree. Fetching changes the repository's
remote-tracking refs, the one change outside deletions. A squash-merged branch
whose lines main changed later conflicts in the tree check and stays skipped. A
merge into a branch other than the default branch isn't recognized. File
hashes skip clean filters such as Git LFS or line-ending conversion, so such
files in an orphan count as unknown. The orphan check ignores ignored files,
like the rest of the tool. It proves that a blob exists in the object store,
not that a commit reaches it, so a blob that only an old index or a stash
held still counts. A bare main repository, or one whose `.git` is a file,
counts as gone, which makes the orphan undecided.
