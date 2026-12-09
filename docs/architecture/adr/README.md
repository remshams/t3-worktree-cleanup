# Architecture decision records

This directory holds t3-worktree-cleanup's architecture decisions. Each record is
one Markdown file named `NNNN-kebab-title.md`, numbered in decision order. Use the
[template](template.md), with five sections: Status, Date, Context, Decision and
Consequences. No front matter is needed.

## When to write a record

Record decisions that change module responsibilities or dependencies, the CLI
contract, the cleanup rule, how T3 data is read, or the quality gates contributors
must follow. Explain the constraint, choice and tradeoff. Test names, routine
dependency bumps and implementation details within an existing boundary belong in
commits and code review.

## Rules

- A record starts as Proposed. Once approved, its status becomes Accepted.
- Accepted records are immutable. Fixing a typo is fine; changing the decision
  requires a new record.
- If a whole decision changes, retain the old content and update only its Status
  to `Superseded by ADR NNNN`, linking the replacement.
- If only part changes, use `Partially superseded by ADR NNNN; all other decisions
  remain accepted.` The replacement must name the clauses it supersedes and link
  the old record.
- Add each record to the index and keep its status current.

## Index

| Record | Title | Status |
| --- | --- | --- |
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Partially superseded by [0011](0011-architecture-standard-and-ddd-subset.md) |
| [0002](0002-keep-the-tool-small.md) | Keep the tool small and handle realistic failures | Partially superseded by [0009](0009-apply-without-paths.md) and [0010](0010-worktrees-found-through-git.md) |
| [0003](0003-quality-gates.md) | Gate quality with Clippy, coverage, CRAP and mutation testing | Accepted |
| [0004](0004-read-t3-state-locally.md) | Read T3 state locally and change it only through git | Partially superseded by [0007](0007-merged-work-and-orphans.md) and [0010](0010-worktrees-found-through-git.md) |
| [0005](0005-own-cleanup-rule.md) | Apply one inactivity rule to every worktree | Partially superseded by [0006](0006-delete-local-changes.md) |
| [0006](0006-delete-local-changes.md) | Delete uncommitted and untracked files with the worktree | Partially superseded by [0007](0007-merged-work-and-orphans.md) and [0010](0010-worktrees-found-through-git.md) |
| [0007](0007-merged-work-and-orphans.md) | Fetch first, treat merged work as safe and handle orphaned worktrees | Partially superseded by [0008](0008-local-upstream-and-subject-match.md) |
| [0008](0008-local-upstream-and-subject-match.md) | Check merges against the local default branch and match commits by subject | Accepted |
| [0009](0009-apply-without-paths.md) | Apply every inactive worktree when no paths are given | Accepted |
| [0010](0010-worktrees-found-through-git.md) | Clean up worktrees that only git knows | Partially superseded by [0011](0011-architecture-standard-and-ddd-subset.md) |
| [0011](0011-architecture-standard-and-ddd-subset.md) | Describe the architecture with the shared standard and a small DDD subset | Accepted |
| [0012](0012-canonical-paths.md) | Compare worktree and repository paths as canonical paths | Accepted |
