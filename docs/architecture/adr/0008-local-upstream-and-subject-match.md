# 0008: check merges against the local default branch and match commits by subject

## Status

Accepted

## Date

2026-12-08

## Context

After [ADR 0007](0007-merged-work-and-orphans.md), `plan --older-than 7d` on a
real machine still skipped 9 worktrees, and 6 of them held no work that exists
nowhere else.

Two worktrees belong to a repository without a remote. The first check counts
every commit as unpushed, and the patch and tree checks need
`origin/<default>`, so they never ran. Both branches point at the same commit as
local `main`.

Four worktrees hold commits that were changed by a rebase before they were
pushed and merged. Their patches differ from what landed upstream, and later
upstream commits changed the same lines, so the tree check conflicts. Each such
commit has a commit with the same subject and author on the default branch. For
the three named branches, `origin/<branch>` is merged into the default branch.

## Decision

This record supersedes one clause of ADR 0007: "Without any of them only the
first check runs."

A repository without a remote runs the patch and tree checks against its local
default branch: the branch `init.defaultBranch` names, else `main` or `master`,
whichever exists. `qualifiedBy` reads
`merged into main (local, no remote; patch check)`. The local default branch is
protected from deletion like `main` and `master`. A repository that has a remote
but no `origin/<default>` still runs only the first check.

A fourth check, the subject match, runs when the patch and tree checks fail.
Every commit the patch check left unmatched, merge commits included, needs a
commit with the same subject and the same author email, compared without case.
For a named branch, the match must come from `origin/<branch>`, which must be an
ancestor of the default branch, so its commits are on the default branch. The
tool reads the commits `origin/<branch>` has and HEAD lacks, following first
parents only. A host's "Update branch" merges the default branch into the remote
branch, and `--first-parent` keeps those commits out. A remote branch that was
rebased onto the default branch and force-pushed still carries default-branch
commits on its first-parent history, and git can't tell them apart from the
branch's own. A remote branch pushed before any work and never moved has no
commits HEAD lacks, so it can't confirm anything. Without a remote, a named
branch can't pass the subject match. A detached HEAD has no remote branch, so
its match comes from the commits the default branch has since the merge base.
The tool reads each side with one `git log` per worktree, not a `git log --grep`
per commit. The set depends on each worktree's merge base, so it isn't shared
across a repository. `qualifiedBy` reads
`merged into origin/<default> (subject match)`. The check is always on.

## Consequences

The six worktrees from the context become candidates. The subject match is
weaker evidence than a patch or tree: a commit whose subject and author match an
unrelated commit counts as merged, even when its changes never landed. Generic
subjects such as `fix lint` raise that risk, most of all on a detached HEAD,
which matches against the whole default branch. A named branch matches against
its own remote branch, which also holds default-branch commits if it was rebased
onto the default branch and force-pushed. Many hosts delete that branch after
the merge, and `fetch --prune` then drops `origin/<branch>`, so such branches
can't pass the subject match. The plan labels subject-match candidates, so the
user can look before applying. A repository without a remote treats its local
default branch as the record of merged work, so a worktree whose commits are on
`main` qualifies even though no other machine has them.
