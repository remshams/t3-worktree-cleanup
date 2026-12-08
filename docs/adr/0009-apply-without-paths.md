# 0008: apply every inactive worktree when no paths are given

## Status

Accepted

## Date

2026-12-08

## Context

[ADR 0002](0002-keep-the-tool-small.md) says that `apply` "rebuilds the plan and
acts only on the paths it is given". Cleaning up every candidate therefore meant
copying every path from `plan` into `apply`, and cleaning up everything older
than the cutoff meant doing the same with `--force`. Agents did this by hand for
dozens of paths, which is slow and easy to get wrong.

## Decision

This record supersedes that clause of ADR 0002. `apply` still rebuilds the plan
and stores nothing, but its paths are optional:

- `apply <path>...` and `apply --force <path>...` keep their behaviour.
- `apply` without paths acts on every worktree in the plan that is older than
  the cutoff. It deletes the candidates and reports the skipped ones.
- `apply --force` without paths also deletes the skipped ones, including
  orphans with unknown files and undecided orphans whose main repository is
  gone.

`--older-than`, `--project` and `--base-dir` select the worktrees as for
`plan`. Recent worktrees are never deleted, with or without `--force`. Without
paths, `--force` means the same as passing every inactive path: a worktree
whose git checks failed stays skipped, as [ADR 0006](0006-delete-local-changes.md)
and [ADR 0007](0007-merged-work-and-orphans.md) require.

All checks, including the fetch, still run under `--force`. They no longer
block the deletion, but a forced deletion keeps the reasons it was skipped for
in its result, next to the branch name and SHA, so the user can see what was
lost and restore the branch.

## Consequences

One command cleans up everything that qualifies, and agents no longer pass long
path lists. `apply --force` without paths deletes unmerged commits and files
that exist nowhere else across every selected project, so agents must preview
with `plan`, get confirmation and pass `--force` only when the user asks for it.
The user confirms the selection options rather than a list of paths; a
worktree that becomes inactive between `plan` and `apply` is included. When a
fetch fails, the checks use stale local refs and the result only reports
`fetchError` after the deletion, so agents point out `fetchFailures` from
`plan` before running `apply` without paths.
