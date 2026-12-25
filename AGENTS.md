# t3-worktree-cleanup

A Rust CLI for coding agents that deletes inactive T3 Code worktrees, including
ones shared by several threads, and inactive git worktrees that no thread uses.
It reads T3's state database read-only and runs git for the deletions. `plan`
previews and `apply` deletes; both print JSON. Agents use it through the
[agent skill](skills/t3-worktree-cleanup/SKILL.md).

## Design

- Keep the tool small. Handle realistic failures, not speculative edge cases or
  race conditions
  ([ADR 0002](docs/architecture/adr/0002-keep-the-tool-small.md)).
- Use the words of the
  [domain language](docs/architecture/architecture.md#domain-language) in code,
  docs, issues and PRs, one word per concept. Describe the architecture with the
  few DDD terms
  [ADR 0011](docs/architecture/adr/0011-architecture-standard-and-ddd-subset.md)
  allows, and add no layers or interfaces to match a pattern.
- Keep to the module dependencies that the
  [architecture document](docs/architecture/architecture.md) permits. T3's table
  and column names stay in `src/store.rs`.
- When modules, dependencies, processes or external systems change, update the
  architecture document in the same change with the `architecture-docs` skill.
- Never delete the branch the merge checks merge into. `is_protected` in
  `src/rule.rs` has to ask `DefaultBranch::find`, as those checks do. No test
  fails without that call.

## Tests

- Run `make check` before you commit. CI also fails a PR when a mutant survives
  in the code it changes; `make mutants` runs that check locally.
- Tests never touch the real `~/.t3`. Give every run of the binary a temporary
  T3 home, as the end-to-end tests in `tests/` do.
- Never run `apply` on real data to validate a change. After a change to the
  cleanup rule, the guards or the deletion, run `plan` against a real T3 home,
  check its candidates by hand and report the result in the PR.

## Commits and pull requests

- Use Conventional Commits with one of these types: `feat`, `fix`, `refactor`,
  `chore`, `build`, `docs`, `perf`, `test`, `style`, `ci`, `revert`. Moving
  files or formatting the code may be one commit across modules.
- Besides the cases in the `pull-request-description` skill, a PR needs the
  `human review required` label when it changes exit codes, how T3's database is
  read, the agent skill or module boundaries. Merge a labelled PR only after the
  maintainer approves it, and leave the label on. Merge one without the label
  once CI passes.

## Corrections

When the user corrects you, prevent the mistake with a type, a test or a lint
whose message names the fix. Add a line here only when no check can catch it,
and delete a line once a check does. Don't keep a table of rules here.
