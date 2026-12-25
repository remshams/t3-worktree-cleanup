# t3-worktree-cleanup architecture

t3-worktree-cleanup is a small Rust CLI for developers' coding agents. It
deletes T3 Code worktrees whose threads have been inactive for longer than a
limit. It reads T3's state database read-only and runs git for every change
([ADR 0004](adr/0004-read-t3-state-locally.md)), applies its own cleanup rule
instead of T3's ([ADR 0005](adr/0005-own-cleanup-rule.md)), and also deletes
inactive linked worktrees of the same repositories that no thread uses ([ADR
0010](adr/0010-worktrees-found-through-git.md)). The model is described with a
small subset of Domain-Driven Design ([ADR
0011](adr/0011-architecture-standard-and-ddd-subset.md)).

## Domain language

- **Worktree**: a linked git worktree the cleanup plan covers. An entity,
  identified by its canonical path ([plan.rs](../../src/plan.rs)).
- **Canonical path**: a path with symlinks, `.` and `..` resolved, so two names
  for one folder are equal. A value object, `CanonicalPath`
  ([ADR 0012](adr/0012-canonical-paths.md)).
- **Thread**: a T3 conversation that uses a worktree. Its last activity decides
  whether the worktree is still in use ([ADR
  0005](adr/0005-own-cleanup-rule.md)).
- **Project**: a T3 project. Its root is the main worktree of a repository whose
  linked worktrees the plan covers.
- **Repository**: the git repository a worktree belongs to. The plan fetches it
  and `apply` removes the worktree from it. The output names it `repository`.
- **Origin**: how the plan found a worktree: `t3` when threads use it or it's an
  orphan in T3's worktrees folder, `git` when only `git worktree list` knows it
  ([ADR 0010](adr/0010-worktrees-found-through-git.md)).
- **Orphaned worktree**: a folder in T3's worktrees folder whose `.git` file
  points to git metadata that no longer exists
  ([ADR 0007](adr/0007-merged-work-and-orphans.md)).
- **Cutoff**: now minus `--older-than`. A worktree active after it is recent.
- **Cleanup rule**: decides whether deleting an inactive worktree loses work,
  through the merge checks, the orphan check and the local-changes check, and
  which branch may be deleted with it ([rule.rs](../../src/rule.rs)).
- **Verdict**: the rule's answer for one worktree: safe with the check that
  showed it, or unsafe with the reason. The plan turns it into an assessment.
- **Merge check**: the patch check, tree check or subject match that shows a
  worktree's commits are in the default branch
  ([ADR 0008](adr/0008-local-upstream-and-subject-match.md)).
- **Assessment**: a value object holding the outcome for one worktree:
  `recent`, `candidate` with the check that qualified it, or `skipped` with the
  reason and whether `--force` may delete it anyway.
- **Kept worktree**: a worktree that is locked or contains a worktree it must
  not delete. It is skipped and `--force` can't override that.
- **Cleanup plan**: the `Plan` aggregate root with all assessed worktrees, built
  fresh by both commands ([ADR 0009](adr/0009-apply-without-paths.md)).

The code has three bounded contexts. T3's state speaks of threads, projects and
worktree paths. Git speaks of repositories, refs and linked worktrees. The
cleanup model in between uses the terms above. `store` and `git` are the
adapters that translate between them, so T3's table and column names stay in
`store`. `store` names T3's workspace root `project_root`, and `plan` reads it
as the worktree's repository.

## Context

```mermaid
---
title: t3-worktree-cleanup and its surroundings
---
flowchart TD
    agent(["Coding agent<br>previews, confirms with the developer, applies"]):::person
    cleanup["t3-worktree-cleanup<br>Deletes inactive worktrees"]:::system
    t3db[("T3 state database<br>SQLite, read-only")]:::store
    t3dir[("T3 worktrees folder<br>~/.t3/worktrees")]:::store
    git["git<br>Worktrees, branches and merge checks"]:::external
    remote["Git remote<br>origin"]:::external
    stderr["stderr<br>exit 2"]:::error
    agent -->|runs plan and apply, reads JSON results| cleanup
    cleanup -->|reads threads and projects| t3db
    cleanup -->|lists folders, deletes orphans| t3dir
    cleanup -->|lists, checks and removes worktrees, deletes branches| git
    git -->|fetches| remote
    cleanup --x|tool could not run| stderr
```

The agent follows the [agent skill](../../skills/t3-worktree-cleanup/SKILL.md):
it runs `plan`, confirms paths or selection options with the developer, then
runs `apply`. T3 Code itself isn't involved; the tool reads its files directly.

## Modules and dependencies

Arrows show permitted dependencies.

```mermaid
---
title: Modules of the t3-worktree-cleanup binary
---
flowchart TD
    main["main<br>src/main.rs<br>Composition root: wires modules, prints JSON, sets the exit code"]:::module
    cli["cli<br>src/cli.rs<br>Arguments, help and --older-than parsing"]:::module
    store["store<br>src/store.rs<br>Adapter: reads T3's threads, projects and worktree folders"]:::module
    plan["plan<br>src/plan.rs<br>Application service: builds the cleanup plan"]:::module
    rule["rule<br>src/rule.rs<br>Domain services: the cleanup rule"]:::module
    apply["apply<br>src/apply.rs<br>Application service: deletes worktrees"]:::module
    git["git<br>src/git.rs<br>Adapter: runs git commands"]:::module
    path["path<br>src/path.rs<br>Value object: canonical paths"]:::module
    main --> cli & store & plan & apply
    plan --> store & rule & git & path
    rule --> git
    apply --> plan & git & path
```

- `main`: the composition root. It resolves the T3 home (`T3CODE_HOME` or
  `~/.t3`), wires the modules together, prints JSON and selects the exit code.
- `cli`: arguments, help and `--older-than` parsing.
- `store`: the SQL queries for threads and projects and the listing of T3's
  worktree folders. It is the only module that knows T3's schema and folder
  layout, and translates them into the model's words.
- `plan`: the application service both commands share, and the `Plan`
  aggregate root with its `Worktree` entities and `Assessment` value objects. It
  groups threads by worktree, joins the worktrees git lists and orphaned
  folders, detects orphans and picks their repository, applies the selection
  and the kept guards, fetches and asks the rule about each inactive worktree.
  It turns the rule's verdict into an `Assessment`, deciding what `--force` may
  override: kept worktrees and failed checks never. The kept guards stay here
  because they need the whole git listing, not one worktree. It also defines
  the JSON plan.
- `rule`: the cleanup rule as domain services: the merge checks, the orphan
  check, the local-changes check for worktrees that aren't T3's, and branch
  protection. It knows nothing about the plan.
- `apply`: the application service for `apply`. It selects the requested or all
  inactive worktrees, deletes them, including orphans, and reports one outcome
  per path.
- `git`: git commands, including the worktree listing, git activity, fetching,
  the merge checks, the local-change count and the read-only orphan file check.
  It knows nothing about T3. Every command starts in one function, which pins
  the config that changes git's output.
- `path`: the `CanonicalPath` value object. The plan holds worktree and
  repository paths in this form, so two names for one folder are the same
  worktree or repository. `store`, `git` and `rule` keep taking plain paths.

`store`, `git` and `path` are leaves, and only `main` wires modules together.
The domain services in `rule` call the `git` adapter directly instead of through
an interface, which keeps the tool small. Nothing enforces these rules: all
modules sit in one crate, where every `pub` item is visible to its siblings.
Code review keeps them.

## Runtime flow

Both commands build the same cleanup plan ([ADR
0007](adr/0007-merged-work-and-orphans.md)). `plan` prints it; `apply` deletes
the requested paths that still qualify in a freshly built plan, or every
inactive worktree when no paths are given ([ADR
0009](adr/0009-apply-without-paths.md)). Nothing is stored between the two
commands, so the developer confirms paths or selection options, not a saved
plan.

```mermaid
---
title: Building the cleanup plan
---
sequenceDiagram
    actor Agent as Coding agent
    participant Main as main
    participant Store as store
    participant Plan as plan
    participant Rule as rule
    participant Git as git
    Agent->>Main: plan --older-than 4d
    Main->>Store: read threads, projects, worktree folders
    Store-->>Main: threads with last activity
    Main->>Plan: build
    Plan->>Git: worktree list per repository, activity
    Git-->>Plan: linked worktrees, locks
    Plan->>Git: fetch repositories of inactive worktrees
    loop each inactive worktree not kept
        Plan->>Rule: inspect
        Rule->>Git: unpushed commits, merge checks, local changes
        Rule-->>Plan: verdict, branch
    end
    Plan-->>Main: cleanup plan
    Main-->>Agent: JSON without recent worktrees
```

```mermaid
---
title: Applying a confirmed path
---
sequenceDiagram
    actor Agent as Coding agent
    participant Main as main
    participant Plan as plan
    participant Apply as apply
    participant Git as git
    Agent->>Main: apply <path>
    Main->>Plan: build a fresh plan
    Plan-->>Main: cleanup plan
    Main->>Apply: apply paths
    Apply->>Git: worktree remove --force
    Apply->>Git: branch -D
    Git--xApply: branch checked out elsewhere
    Apply-->>Main: one outcome per path
    Main-->>Agent: JSON outcomes, exit 0 or 1
```

In detail:

1. `store` reads every thread with a `worktreePath`, including deleted and
   archived threads, with its project and last activity. Activity is the latest
   of thread creation, user message and run request, start and completion times.
   `store` also reads every project and lists the folders under
   `<base>/worktrees/<project>/`.
2. `plan` groups threads by worktree path, keeps worktrees with at least one
   thread of the selected projects and drops paths that no longer exist. Threads
   of other projects in a kept worktree still count as activity. Folders in T3's
   worktrees folder whose `.git` file points to missing git metadata join as
   orphaned worktrees, also when no thread uses them. Symlinked folders are
   skipped. Orphans without threads take their activity from the folder's
   modification time. `plan` then runs `git worktree list` in every project root
   that is a git repository and in each `--repo`; a `--repo` that can't be
   listed stops the tool. Linked worktrees that no thread uses join with origin
   `git`. `--project` matches them by any project that lists their repository.
   Worktrees that are or contain a project root or a `--repo` path leave the
   plan, whatever their origin. Their activity is the newest of their HEAD
   reflog and index modification times and HEAD's committer date, or now when
   none can be read. Worktrees with threads keep their thread activity and
   origin `t3`. A worktree is `recent` if it was active after the cutoff.
3. A locked worktree, one that contains a locked worktree and a `git` worktree
   that contains any other linked worktree are kept: `skipped` and not
   forceable.
4. `plan` runs `git fetch --all --prune` once per repository with inactive
   worktrees that are neither orphaned nor kept, in parallel. A failed fetch
   lands in `fetchFailures` and the checks use local refs.
5. `plan` asks `rule` to inspect each inactive worktree that isn't kept. Orphans
   follow step 6. Any other worktree is a `candidate` when its commits are on a
   remote branch, or merged into `origin/<default>` by patch
   (`git patch-id --verbatim`, like `git cherry` but whitespace-sensitive), by
   tree (`git merge-tree` with a scratch object directory) or by subject match.
   The subject match accepts the commits the patch check left unmatched when a
   merged commit has the same subject and author email. For a named branch, that
   commit must be on the first-parent history of `origin/<branch>`, which must
   be merged into the default branch. For a detached HEAD, it must be on the
   default branch since the merge base. In a repository without a remote, the
   local default branch takes the place of `origin/<default>` ([ADR
   0008](adr/0008-local-upstream-and-subject-match.md)). Otherwise it is
   `skipped`, or `skipped` and not forceable when a check fails. `qualifiedBy`
   names the check that passed. Uncommitted, untracked and ignored files don't
   block deletion of a `t3` worktree. A `git` worktree with uncommitted or
   untracked files is `skipped`; `git --no-optional-locks status` reads them
   without refreshing the index. The checked-out branch is marked for deletion
   unless it is `main`, `master`, the remote default branch or the local default
   branch.
6. An orphaned worktree is a `candidate` when its repository, found through the
   `.git` file or the project root, has the content of every file git wouldn't
   ignore. It is `skipped` with the unknown files listed otherwise, and
   `skipped` as undecided when the repository is gone.
7. `apply` finds each requested path in the plan, or takes every worktree in the
   plan that isn't recent when no paths are given. It skips recent worktrees,
   and skipped ones unless `--force` is set. `--force` never overrides a skip
   that isn't forceable. A forced deletion keeps the reasons it was skipped for.
   It runs `git worktree remove --force` in the worktree's repository, which
   also deletes uncommitted, untracked and ignored files, then `git branch -D`,
   and reports the branch's commit SHA and repository. For an orphan it deletes
   the folder and, if the repository still exists, runs `git worktree prune`
   there, adding a failed prune to the reasons. Results for worktrees that
   aren't orphaned carry the repository's `fetchError` if its fetch failed.
   Orphans never do, because they aren't fetched.

## Output and exit codes

Results go to stdout as JSON. Errors that stop the tool go to stderr. `apply`
continues after a failed worktree and reports one result per path, or per
inactive worktree when no paths are given. Exit codes:

| Code | Meaning                                                                          |
| ---- | -------------------------------------------------------------------------------- |
| 0    | Success, including skipped worktrees                                             |
| 1    | `apply` failed for at least one worktree                                         |
| 2    | The tool could not run, for example the database is missing or has another schema |

A branch that git refuses to delete, for example because another worktree has it
checked out, is reported in the result's `branch.note` and doesn't fail the
worktree.

## Tests and quality gates

Unit tests sit next to the code. The end-to-end tests in `tests/cli/`, one
module per feature, run the binary against a temporary T3 home with a minimal
state database and real git repositories cloned from a local bare origin.
`tests/cli/support.rs` builds that home and the repositories.
`tests/file_size.rs` covers the file size check. Tests never touch the real
`~/.t3`. Because the domain services call git directly, the cleanup rule is
tested end to end against real repositories.

`make check` runs rustfmt, Clippy with warnings as errors, a check that no crate
is both a dependency and a dev-dependency, a check that hand-wrapped Markdown
prose stays within 80 columns, a limit of 499 words for `AGENTS.md`, a limit of
800 lines per Rust file without its inline test module and 1,500 per test file,
tests, cargo-deny, line coverage of at least 80 percent through cargo-llvm-cov
and a CRAP limit of 12 per function through cargo-crap, which also reports
duplicate functions.
`make mutants` runs cargo-mutants on code changed since `MUTATION_BASE`
(default `origin/main`) and fails on any surviving mutant.

GitHub Actions runs lint, tests, cargo-deny and coverage with CRAP on every pull
request and push to `main`, and every Monday so new advisories show up. Pull
requests also run the changed-code mutation gate. A full mutation run is
available through `workflow_dispatch` ([ADR 0003](adr/0003-quality-gates.md)).
Keep changes proportionate to the tool's users and realistic failures
([ADR 0002](adr/0002-keep-the-tool-small.md)).

## Decisions

The [ADR index](adr/README.md) lists the decisions behind this design. Follow a
record's supersession notes to the record that replaces part of it.
