# t3-worktree-cleanup

A Rust CLI for developers' coding agents that deletes T3 Code worktrees whose
threads have been inactive for a while, including worktrees shared by several
threads, which T3's own cleanup keeps. It also deletes inactive git worktrees
of the same repositories, or of ones given with `--repo`, that no thread uses.
It reads T3's state database read-only and runs git for the deletions.

Run `cargo run -- --help`. `plan` previews, `apply <path>...` deletes the given
worktrees and `apply` without paths every one that qualifies; both print JSON.
The [agent skill](skills/t3-worktree-cleanup/SKILL.md) describes the preview,
confirm and apply flow agents must follow.

## Architecture documentation

Start with [the architecture document](docs/architecture/architecture.md). Use
the `architecture-docs` skill to change it, and update it in the same change
when modules, dependencies, processes or external systems change. The [ADR
index](docs/architecture/adr/README.md) records decisions.

## Domain language

Describe architecture in Domain-Driven Design terms. This applies to
architecture documents, ADRs, issues, PR descriptions and explanations of the
code.

- Use the project's ubiquitous language: the words the domain uses, such as
  `worktree`, `thread` and `cleanup plan`. Use the same word in code, docs and
  conversation, and don't switch between synonyms for one concept.
- Name the parts of the model by their DDD role. An entity keeps its identity as
  its data changes. A value object is defined by its values and is immutable. An
  aggregate is a cluster of objects that changes only through its root.
- Call stateless domain logic that belongs to no single type a domain service,
  and code that runs one use case an application service.
- Call the boundary within which one model and its language stay consistent a
  bounded context. Code that reads T3's state database or runs git is an
  adapter; keep T3's table and column names out of the cleanup rule.
- Use these terms to describe the code that exists. Don't add layers, interfaces
  or folders just to match a DDD pattern; keeping the project small still wins.

## Development

Keep the project small and simple. Handle realistic failure modes only; avoid
speculative edge-case and race-condition hardening.

Run `make check` before committing. It covers formatting, Clippy, duplicate dev
dependencies, Markdown width, tests, cargo-deny, line coverage and the CRAP
gate. Mutation testing is optional locally: `make mutants` checks code changed
since `origin/main`, configurable through `MUTATION_BASE`; `make mutants-all`
reports every surviving mutant.

Tests must never touch the real `~/.t3`. Use the temporary T3 home and git
repositories in `tests/cli.rs`.

## Rules and what enforces them

When a reviewer corrects a mistake, fix it, then add its rule here with the
check that enforces it. A rule that only review enforces and that is broken
again needs a check in the same change.

| Rule | Enforced by |
| ---- | ----------- |
| Config that changes git's output is set in `PINNED_CONFIG` in `src/git.rs`, not as a flag on one command; settings without a single key, such as `submodule.<name>.ignore`, keep their flag | Clippy's `disallowed_methods` in `clippy.toml` allows `Command::new` in `src/` only in `git::output`, which passes `PINNED_CONFIG`; e2e tests set hostile log encoding, `diff.ignoreSubmodules` and `.gitmodules` config |
| Every JSON field the CLI prints is documented in `skills/t3-worktree-cleanup/SKILL.md` | `assert_documented` in `tests/cli.rs`, run on the output of every e2e test that uses `Fixture::run` |
| Agent instructions live in `AGENTS.md` only | `CLAUDE.md` is a symlink to `AGENTS.md` |
| Worktree and repository paths in the plan are compared as `CanonicalPath` from `src/path.rs` | `Worktree.path`, the `repository` fields and the plan's path sets and maps hold `CanonicalPath`, so comparing one with a `Path` doesn't compile |
| The branch the merge checks merge into is never deleted with a worktree | Review only: `rule::is_protected` asks `DefaultBranch::find`, the function the merge checks use, and keeps the branch when it fails. No test fails without that call today, because older clauses cover each current case, and the default-branch e2e tests cover those clauses |
| A crate in `[dependencies]` has no `[dev-dependencies]` entry | `make deps` |
| Prose in README, AGENTS, the skill and `docs/architecture` wraps at 80 columns | `make docs` (`scripts/doc-width.awk`) |
| Formatting, lints, dependencies, tests, advisories, coverage and CRAP pass | `make check`; CI runs the same make targets, and every Monday runs all but mutants so new advisories show up |
| Tests never touch the real `~/.t3` | Review only |
| One component or module scope per commit | Review only |

## GitHub issues

Follow the [GitHub issue guide](docs/github-issues.md) when creating or updating
an issue. Apply the `unslop` skill to the title and body before publishing.

## Pull request descriptions

Follow the [pull request description guide](docs/pull-request-descriptions.md)
when creating or updating a PR description. Apply the `unslop` skill before
publishing it. When you open a PR, decide whether it needs the
`human review required` label, as the guide describes, and set it.

Merge a PR with the label only after the maintainer approves it, through a
GitHub review or a message. Merge a PR without the label once CI passes and its
CodeRabbit review is handled. Leave the label on after approval.

## CodeRabbit

- CodeRabbit does not review pull requests automatically.
- When the work on a PR is finished and pushed, request a review once with
  `gh pr comment <n> --body "@coderabbitai review"`. Do not request one after
  every push; batch fixes and request one review per round.
- If CodeRabbit replies that the rate limit is exceeded, wait the stated time,
  then request the review again.

## Commits

- Use Conventional Commits: `<type>(<scope>): <description>`, e.g.
  `feat(Plan): ...`. Valid types: `feat`, `fix`, `refactor`, `chore`, `build`,
  `docs`, `perf`, `test`, `style`, `ci`, `revert`.
- Include the affected component or module name as the scope, in PascalCase.
- For e2e changes, prefix the component/module scope with `e2e-`, e.g.
  `test(e2e-Apply): ...`.
- Unless instructed otherwise, commit changes in meaningful implementation
  chunks.
- Never mix files from different components or modules in one commit. Each
  commit must have a single component/module scope. Split changes across modules
  into separate commits. Repository moves and codebase formatting may each use
  one commit.
