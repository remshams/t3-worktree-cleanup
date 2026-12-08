# 0011: describe the architecture with the shared standard and a small DDD subset

## Status

Accepted

## Date

2026-12-08

## Context

The project instructions ask for the architecture to be described in
Domain-Driven Design terms, but the architecture document and the records used
none. The code had three problems that those terms make visible:

- `projectRoot` named three things: T3's project root, the main repository an
  orphan's `.git` file names, and the main worktree of a `--repo` repository.
  All three are the worktree's repository.
- `plan` held both the plan use case and the cleanup rule, so no module owned
  the rule.
- A worktree kept its status, skip reasons, passing check and whether `--force`
  may delete it in separate fields, which allowed combinations the rule never
  produces.

[ADR 0002](0002-keep-the-tool-small.md) keeps the tool small, so full DDD with
layers, ports and repositories would cost more than it saves. The developer's
other projects document their architecture with the shared `architecture-docs`
standard, which this project didn't follow.

## Decision

The architecture document follows the `architecture-docs` standard: it lives in
`docs/architecture/architecture.md` with a generated `architecture.html`, and
the records move to `docs/architecture/adr/`. This supersedes one clause of
[ADR 0001](0001-record-architecture-decisions.md): "Record architecture
decisions as short Markdown ADRs in `docs/adr/`". The records keep their format.

The project uses these DDD terms and no others: ubiquitous language, bounded
context, adapter, aggregate root, entity, value object, domain service,
application service and composition root. It doesn't add repository interfaces,
ports, factories, domain events, layered folders or a separate domain crate.

- `store` and `git` are adapters. `store` translates T3's schema into the
  model's words, so T3's table and column names stay out of the cleanup rule.
- `plan` is the application service for both commands and holds the `Plan`
  aggregate root. A `Worktree` is an entity, identified by its path.
- A new `rule` module holds the cleanup rule as domain services: the merge
  checks, the orphan check, the local-changes check and branch protection. It
  knows nothing about the plan. Domain services call the `git` adapter directly
  instead of through an interface.
- A worktree's status, reasons, passing check and whether `--force` may delete
  it form one value object, `Assessment`. The output fields `status`, `reasons`
  and `qualifiedBy` don't change.
- The output field `projectRoot` becomes `repository`, and the code uses the
  same word. This supersedes one clause of
  [ADR 0010](0010-worktrees-found-through-git.md): "`project` and `projectRoot`
  come from the first T3 project". `project` and `repository` now come from it.

## Consequences

Readers who know another project's architecture document find the same
sections and diagrams here, and the standard's checker keeps them in shape. The
architecture document can name each module's role, and readers find the
cleanup rule in one module. Agents that read `projectRoot` from `plan` must read
`repository`; the agent skill documents the new field. Because domain services
call git directly, the rule is tested end to end against real repositories
rather than with test doubles, as before.
