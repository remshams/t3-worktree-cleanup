# 0012: compare worktree and repository paths as canonical paths

## Status

Accepted

## Date

2026-12-09

## Context

T3's state, git and the command line name one folder in different ways: through
a symlink, with `..`, or as git prints it. The plan compares these paths to
group threads by worktree, to match `--project` and `--repo`, to keep project
roots out of the plan and to find a repository's fetch failure. Three fixes
added a missing canonicalization at one comparison (39b8576, 8ed5ae4 and
94cbb4f). Threads that spelled one worktree differently still became two
worktrees, so the older thread's worktree could be deleted while the newer one
was active.

## Decision

The `path` module holds the `CanonicalPath` value object. `plan` and `apply`
convert paths to it where they enter the plan or are compared with one, and
`Worktree.path`, the worktree's `repository`, the fetch failures and the plan's
path sets and maps hold it. Comparing one with a plain `Path` doesn't compile.
`as_path()` hands the plain path to git and the file system; a comparison made
on it bypasses the type, so review watches for that. `apply` matches requested
paths in the same form. `store`, `git` and `rule` keep taking plain paths, so
the adapters and the domain services don't depend on `path`.

The constructor resolves the path on disk. A path that can't be resolved, for
example because it no longer exists, stays as given, so two spellings of a
deleted folder stay different. That fits the tool: the plan drops worktrees
whose folder is gone.

## Consequences

- A new comparison between a worktree or repository path and a plain path
  fails to compile, which names the type to use.
- The JSON `path` of a thread's worktree is now its canonical path, not T3's
  stored spelling. `apply` still accepts either, prints the canonical path for
  a worktree it found and echoes a path it didn't find as given.
- Building a `CanonicalPath` reads the file system, so the plan canonicalizes
  some paths more than once. The cost is small next to the git commands.
