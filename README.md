# t3-worktree-cleanup

Deletes [T3 Code](https://github.com/pingdotgg/t3code) worktrees whose threads
have had no activity for a given period (default 4 days), together with their
local branches. It also deletes other inactive git worktrees of the same
repositories, such as ones Claude Code or `git worktree add` created, and of
repositories you name with `--repo`.

T3's built-in storage cleanup keeps a worktree forever when several threads
share it, for example after a fork or when a second thread is started in the
same worktree. This tool applies one rule to every worktree: if none of the
threads using it has had activity for longer than the limit, it can go.

## Install

```sh
cargo install --locked --git https://github.com/remshams/t3-worktree-cleanup
```

Install it on every machine that runs a T3 server. To clean another machine,
run it there, for example over SSH. It needs git 2.36 or newer.

## Usage

```sh
t3-worktree-cleanup plan [--older-than 4d] [--project <title|id|root>]... [--repo <path>]... [--base-dir ~/.t3]
t3-worktree-cleanup apply [same options] [--force] [<worktree path>...]
```

`plan` prints JSON with candidates and skipped worktrees, their threads, last
activity, size and branch. `apply` re-evaluates the same rule and prints one
result per worktree. It exits 1 if any worktree failed and 2 if the tool could
not run.

| Command | Deletes |
| --- | --- |
| `apply <paths>` | The given paths that still qualify |
| `apply --force <paths>` | The given paths, also when skipped |
| `apply` | Every candidate older than the cutoff; skipped ones are reported |
| `apply --force` | Every worktree older than the cutoff, including skipped and orphaned ones, except locked ones, ones that contain them and `git` worktrees that contain another worktree |

`--older-than`, `--project`, `--repo` and `--base-dir` select the worktrees as
for `plan`. Recent worktrees are never deleted, not even with `--force`.

- **Activity** uses T3's own clock: thread creation, the latest user message and
  the latest run request, start or completion. Renaming, settling or opening a
  thread doesn't count.
- **Worktrees without threads**: the tool runs `git worktree list` in every T3
  project's repository and in each `--repo`. Linked worktrees that no thread
  uses appear with `origin: "git"`; the others have `origin: "t3"`. For a
  `--repo` repository that no T3 project lists, `project` is the main
  worktree's folder name; otherwise it is the T3 project's title. Their
  activity is the newest of their HEAD reflog and index modification times and
  HEAD's commit date. Uncommitted and untracked files keep them unless
  `--force` is given; ignored files don't. The main worktree and worktrees that
  are or contain a T3 project root or a `--repo` path are never deleted.
  When git's records can't be read, the worktree counts as active.
  Directories aren't scanned for repositories.
- **Locked worktrees** (`git worktree lock`), and worktrees that contain one,
  are always skipped, even with `--force`.
- **Nested worktrees**: a `git` worktree that contains another linked worktree
  is skipped, even with `--force`, until the inner one is gone. A T3 worktree is
  deleted with the unlocked worktrees inside it.
- **Local changes**: in a T3 worktree, uncommitted, untracked and ignored files
  don't block deletion and are deleted with the worktree. That includes nested
  git repositories and submodules, with any commits in them that no remote has.
- **Fetch**: both commands first run `git fetch --all --prune` once for each
  repository that has inactive, non-orphaned, unlocked worktrees in the
  selection. Other repositories aren't fetched. When a fetch fails, for example
  offline, the checks use the local refs and the output lists the failure in
  `fetchFailures` (`plan`) or `fetchError` (`apply`).
- **Merged work**: a worktree's commits are safe when a remote branch has them,
  when every commit's patch, whitespace included, is on `origin/<default>`
  (rebase merge, like `git cherry`), or
  when merging HEAD into `origin/<default>` leaves its tree unchanged (squash
  merge). The default branch comes from `origin/HEAD`, then `origin/main` or
  `origin/master`. `qualifiedBy` names the check that passed. In a shallow
  clone without a merge base the check fails.
- **Subject match**: when the patch and tree checks fail, a commit also counts
  as merged if a merged commit has the same subject and author email. That
  covers commits a rebase changed before they were merged, after which main
  changed the same lines. For a named branch the match must be one of
  `origin/<branch>`'s commits (first parent only, so a merge of main into it
  doesn't count), and that branch must be merged into the default branch. If the
  host deleted it after the merge, the fetch prunes it and the check fails. A
  detached HEAD matches against the default branch's commits since the branches
  split. This is weaker evidence than the other checks: an unrelated commit with
  the same subject and author, such as a second `fix lint`, counts too, and the
  changes may never have landed. That includes main's commits on a remote branch
  that was rebased onto main and force-pushed. `qualifiedBy` reads
  `merged into origin/<default> (subject match)`, so check those candidates
  before you apply.
- **No remote**: in a repository without a remote, the patch, tree and subject
  checks run against the local default branch (`init.defaultBranch`, then
  `main` or `master`). A branch that `main` contains qualifies as
  `merged into main (local, no remote; patch check)`.
- **Orphaned worktrees**: folders under `<base>/worktrees` whose `.git` file
  points to git metadata that no longer exists, also when no thread uses them.
  The tool hashes every file git wouldn't ignore and looks it up in the main
  repository without writing objects. If every file is there, the orphan is a
  candidate. Otherwise it is skipped with the unknown files listed. Without
  the main repository it is skipped as undecided. Deleting one removes the
  folder and, if the main repository still exists, runs `git worktree prune`
  there.
- **Skipped**: worktrees with commits that are neither on a remote branch nor
  merged, and orphans with unknown files or no repository. `apply --force`
  deletes them anyway, but not worktrees whose git checks failed. The checks
  and the fetch still run, and each forced deletion keeps its `reasons`, such
  as `3 commits not on any remote`, in the result.
- **Branches**: the worktree's checked-out branch is deleted locally, except
  `main`, `master` and the repository's remote or local default branch. `apply`
  reports the branch's last commit and repository in `branch.sha` and
  `branch.repository`; `git -C <repository> branch <name> <sha>` restores it
  until git garbage-collects the commits.
- **After deletion** T3 can't recreate the worktree for the old threads, because
  the branch is gone. Start a new thread instead.

The base directory defaults to `$T3CODE_HOME`, then `~/.t3`. The tool only
reads `<base>/userdata/statev2.sqlite` from T3.

## Agent skill

[`skills/t3-worktree-cleanup/SKILL.md`](skills/t3-worktree-cleanup/SKILL.md)
teaches coding agents to preview, ask for confirmation and then apply. Link it
into your agent's skill directory:

```sh
ln -s "$PWD/skills/t3-worktree-cleanup" ~/.claude/skills/t3-worktree-cleanup
```

## Development

See [AGENTS.md](AGENTS.md). `make check` runs every required gate.

## License

[MIT](LICENSE)
