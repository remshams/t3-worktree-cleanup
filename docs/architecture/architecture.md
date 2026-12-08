# Architecture

t3-worktree-cleanup is a small Rust CLI for developers' coding agents. It deletes
T3 Code worktrees whose threads have been inactive for longer than a limit. It
reads T3's state database read-only and runs git for every change, as recorded in
[ADR 0004](adr/0004-read-t3-state-locally.md). It applies its own rule instead of
T3's cleanup rules, as recorded in [ADR 0005](adr/0005-own-cleanup-rule.md). It
also deletes inactive linked worktrees of the same repositories that no thread
uses, as recorded in [ADR 0010](adr/0010-worktrees-found-through-git.md).

## Runtime flow

Both commands build the same plan, as recorded in
[ADR 0007](adr/0007-merged-work-and-orphans.md) for merged work and orphaned
worktrees. `plan` prints it; `apply` deletes the requested
paths that still qualify in a freshly built plan, or every inactive worktree
when no paths are given, as recorded in
[ADR 0009](adr/0009-apply-without-paths.md). Nothing is stored between the two
commands, so the user confirms paths or selection options, not a saved plan.

```mermaid
flowchart TD
    Main[main.rs] --> Cli[cli.rs: parse arguments]
    Main --> Store[store.rs: read threads, projects and worktree folders]
    Store --> Plan[plan.rs: group by worktree, add git worktrees, fetch, apply rule and guards]
    Plan --> Git[git.rs: worktree list, activity, fetch, merge checks, local changes, orphan files]
    Plan -->|plan| Output[JSON on stdout]
    Plan -->|apply| Apply[apply.rs: remove worktree, delete branch]
    Apply --> Git
    Apply --> Output
```

1. `store` reads every thread with a `worktreePath`, including deleted and
   archived threads, with its project and last activity. Activity is the latest
   of thread creation, user message and run request, start and completion times.
   `store` also reads every project and lists the folders under
   `<base>/worktrees/<project>/`.
2. `plan` groups threads by worktree path, keeps worktrees with at least one thread
   of the selected projects and drops paths that no longer exist. Threads of other
   projects in a kept worktree still count as activity. Folders in T3's worktrees
   directory whose `.git` file points to missing git metadata join as orphaned
   worktrees, also when no thread uses them. Symlinked folders are skipped.
   Orphans without threads take their activity from the folder's modification
   time. `plan` then runs `git worktree list` in every project root that is a
   git repository and in each `--repo`; a `--repo` that can't be listed stops
   the tool. Linked worktrees that no thread uses join with origin `git`.
   `--project` matches them by any project that lists their repository.
   Worktrees that are or contain a project root or a `--repo` path leave the
   plan, whatever their origin. Their activity is the newest of
   their HEAD reflog and index modification times and HEAD's committer date,
   or now when none can be read. Worktrees with threads keep their thread activity and
   origin `t3`. A worktree is `recent` if it was active after the cutoff.
3. `plan` runs `git fetch --all --prune` once per repository with inactive,
   non-orphaned, unlocked worktrees, in parallel. A failed fetch lands in `fetchFailures`
   and the checks use local refs.
4. An inactive worktree is a `candidate` when its commits are on a remote branch,
   or merged into `origin/<default>` by patch (`git patch-id --verbatim`, like
   `git cherry` but whitespace-sensitive), by tree
   (`git merge-tree` with a scratch object directory) or by subject match. The
   subject match accepts the commits the patch check left unmatched when a
   merged commit has the same subject and author email. For a named branch,
   that commit must be on the first-parent history of `origin/<branch>`, which
   must be merged into the default branch. For a detached HEAD, it must be on
   the default branch since the merge base. In a repository without a remote,
   the local default branch takes the place of `origin/<default>`, as recorded
   in [ADR 0008](adr/0008-local-upstream-and-subject-match.md). Otherwise it is
   `skipped`, or `skipped` and not forceable when a check fails. `qualifiedBy`
   names the check that passed. Uncommitted, untracked and ignored files don't block
   deletion of a `t3` worktree. A `git` worktree with uncommitted or untracked
   files is `skipped`; `git --no-optional-locks status` reads them without
   refreshing the index. A locked worktree, one that contains a locked
   worktree and a `git` worktree that contains any other linked worktree are
   `skipped` and not forceable. The checked-out branch is marked for deletion
   unless it is `main`, `master`, the remote default branch or the local default
   branch.
5. An orphaned worktree is a `candidate` when the main repository, found through
   the `.git` file or the project root, has the content of every file git
   wouldn't ignore. It is `skipped` with the unknown files listed otherwise, and
   `skipped` as undecided when the repository is gone.
6. `apply` finds each requested path in the plan, or takes every worktree in
   the plan that isn't recent when no paths are given. It skips recent
   worktrees, and skipped ones unless `--force` is set. `--force` never
   overrides a skip caused by failed checks. A forced deletion keeps the
   reasons it was skipped for. It runs `git worktree remove --force` from the
   project root, which also deletes uncommitted, untracked and ignored files,
   then `git branch -D`, and reports the branch's commit SHA. For an orphan it
   deletes the folder and, if the main repository still exists, runs
   `git worktree prune` there, adding a failed prune to the reasons. Results
   for worktrees that aren't orphaned carry the repository's `fetchError` if
   its fetch failed. Orphans never do, because they aren't fetched.

## Modules and dependencies

- `src/main.rs`: wires the modules together, resolves the T3 home, prints JSON and
  selects the exit code.
- `src/cli.rs`: arguments, help and `--older-than` parsing.
- `src/store.rs`: the SQL queries for threads and projects against T3's state
  database and the listing of T3's worktree folders. It is the only module
  that knows T3's schema and directory layout.
- `src/plan.rs`: grouping, joining the worktrees git lists, fetching, the
  inactivity rule, the merge, local-change, lock and orphan guards and the JSON
  plan.
- `src/apply.rs`: selection of the requested or all inactive worktrees, their
  deletion, including orphans, and per-path results.
- `src/git.rs`: git commands, including the worktree listing, git activity, the
  merge checks, the local-change count and the read-only orphan file check. It
  knows nothing about T3.

Arrows show permitted dependencies.

```mermaid
flowchart TD
    Main[main.rs] --> Cli[cli.rs]
    Main --> Store[store.rs]
    Main --> Plan[plan.rs]
    Main --> Apply[apply.rs]
    Plan --> Store
    Plan --> Git[git.rs]
    Apply --> Plan
    Apply --> Git
```

`store` and `git` are leaves. Only `main` wires modules together.

## Output and exit codes

Results go to stdout as JSON. Errors that stop the tool go to stderr. `apply`
continues after a failed worktree and reports one result per path, or per inactive
worktree when no paths are given. Exit codes:

- `0`: success, including skipped worktrees.
- `1`: `apply` failed for at least one worktree.
- `2`: the tool could not run, for example because the database is missing or
  has an unexpected schema.

A branch that git refuses to delete, for example because another worktree has it
checked out, is reported in the result's `branch.note` and doesn't fail the worktree.

## Tests and quality gates

Unit tests sit next to the code. `tests/cli.rs` runs the binary against a
temporary T3 home with a minimal state database and real git repositories cloned
from a local bare origin. Tests never touch the real `~/.t3`.

`make check` runs rustfmt, Clippy with warnings as errors, tests, cargo-deny,
line coverage of at least 80 percent through cargo-llvm-cov and a CRAP limit of 12
per function through cargo-crap, which also reports duplicate functions.
`make mutants` runs cargo-mutants on code changed since `MUTATION_BASE`
(default `origin/main`) and fails on any surviving mutant.

GitHub Actions runs lint, tests, cargo-deny and coverage with CRAP on every pull
request and push to `main`. Pull requests also run the changed-code mutation
gate. A full mutation run is available through `workflow_dispatch`. See
[ADR 0003](adr/0003-quality-gates.md).

The [ADR index](adr/README.md) records the decisions behind these rules. Keep
changes proportionate to the tool's users and realistic failures, as described in
[ADR 0002](adr/0002-keep-the-tool-small.md).
