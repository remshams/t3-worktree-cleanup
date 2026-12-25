//! End-to-end tests: a temporary T3 home with a minimal state database and real
//! git repositories with worktrees.
#![allow(
    clippy::disallowed_methods,
    reason = "the tests start git and the binary directly to build fixtures"
)]

mod apply;
mod default_branch;
mod git_worktrees;
mod merge_checks;
mod orphans;
mod plan;
mod support;
