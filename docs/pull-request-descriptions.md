# Pull request descriptions

Write for a reviewer who has not read the conversation or issue history. Apply the `unslop` skill when writing or editing a PR description. Use plain English, concrete behavior, and links that help the reviewer check your claims. Keep the description current as the scope changes.

Use the sections below, with the opening description first. Scale the detail to the change. A documentation fix may need only a sentence per section; a change to the cleanup rule or the JSON contract needs enough detail to assess safety and compatibility. Replace examples with facts about the PR.

## Opening description

Start with a short paragraph explaining the problem, what motivated the change, and the resulting behavior. Name the user action or failure that prompted the work when relevant. Link the originating issue if there is one, but include enough context to understand the PR without opening it.

For example, explain that `plan` ignored runs started by subagent threads, so shared worktrees looked inactive too early, and that the change counts those runs. Avoid opening with a list of files or a chronology of implementation work.

## Visual summary

Follow the opening description with a visual when it shows the change faster than prose: pseudocode, a call tree, a component or file tree, a Mermaid diagram, or a `diff` sketch of one of these. Pick the smallest view that makes the key point clear. Skip this section when a sentence says enough, such as for a documentation fix.

Read the [pull request visuals guide](pull-request-visuals.md) for an example of each type and when to use it.

## Architecture impact

Use the module names in the [architecture document](architecture/architecture.md). Include a table with one row for each affected module. Describe changes to its responsibilities, dependencies, contracts, or communication with other modules.

The following rows illustrate a hypothetical activity change.

| Module | What changed | Effect on callers or boundaries |
| --- | --- | --- |
| `src/store.rs` | The activity query also reads subagent runs. | Threads report later activity times. |
| `src/plan.rs` | No code change. | Fewer worktrees become candidates. |

If no module changes, keep the table and use a single row stating that, with the actual scope, such as documentation or tooling. Link any updated architecture documentation or ADRs. Do not claim an ownership or dependency change when the PR only updates behavior inside an existing boundary.

## Important decisions

Explain choices that a reviewer could reasonably question. State the chosen approach, the constraint it addresses, and the tradeoff. Mention a rejected alternative only when it explains the decision. Link relevant ADRs rather than repeating them. If the PR introduces no such decisions, say so briefly.

## After merge

State the actions needed after merging, who should perform them, and their order when it matters. Include reinstalling the tool on each machine, skill updates, or follow-up work that the PR requires.

For a JSON contract change, spell out whether the agent skill needs updating and whether update order matters. If merging requires no further action, write "No post-merge action required."

## Risk

Choose `small`, `medium`, or `high` and explain the rating in terms of what could fail and who would be affected. Diff size alone does not determine risk.

- `small` fits a contained change with limited consequences and a straightforward revert, such as a documentation correction.
- `medium` fits a behavior change that can affect an agent workflow but has a practical recovery path.
- `high` fits a change that could delete worktrees or branches that should be kept, or break agent scripts.

Name the main failure case, the validation that reduces the risk, and any remaining uncertainty. Explain recovery steps when reverting the commit alone would not restore deleted data.

End the section with the human review decision, for example "Human review: required, because the change alters which branches `apply` deletes." See [Human review label](#human-review-label).

## Evidence

Show concrete before and after evidence that the change works.

Show execution output: the test that failed before the change and passes after it, or `plan` output before and after the change. Pseudocode is fine when the full test is long.

For a change with no observable behavior, such as documentation or a refactor, say so and point to the validation below.

## Validation and CI

List the CI jobs executed for the current PR revision and their results: lint, test, deny, coverage and CRAP, and mutants. Link the CI runs so reviewers can inspect failures or warnings. Report local checks separately, with the commands and results, so reviewers can tell which checks CI has confirmed. Run `make check` before committing; report `make mutants` separately if run.

For a change to the rule, the guards or deletion, also report a `plan` run against a real T3 home and whether its candidates were checked by hand. Never run `apply` against real data only to validate a PR.

For each skipped step, name it and explain why it is unnecessary for this PR's scope. If a required check could not run because of a missing tool, platform, or another blocker, state that limitation and what remains unverified. Mark pending checks as pending and update the description when they finish.

## Review focus

Direct the reviewer to the parts that need judgment. Link the relevant files, tests, or ADRs and explain what to verify, such as which timestamps count as activity, when a worktree is skipped, or which branches are deleted. Mention test gaps and assumptions that need confirmation.

Keep this specific to the PR. "Check that a worktree with unpushed commits is still skipped when another thread forked it" gives the reviewer a useful question; "review the code carefully" does not.

## Human review label

When you open a PR, decide whether a maintainer has to review it before it merges. If so, add the `human review required` label, for example with `gh pr create --label "human review required"` or `gh pr edit <n> --add-label "human review required"`. The label is not a section of the description. Record the decision and its reason at the end of the Risk section.

Add the label when any of these apply:

- The risk is `medium` or `high`.
- The PR changes the cleanup rule, the guards, or what `apply` deletes, such as worktrees, branches or the branches it protects.
- The PR changes the CLI contract: commands, flags, JSON output or exit codes.
- The PR changes how the T3 state database is read, or writes to it.
- The PR changes dependencies, CI, the quality gates or the agent skill.
- The PR records a new architecture decision or changes module boundaries.
- New behavior rests on T3 state that nobody has checked against a real T3 home.

Leave the label off for `small` changes with no behavior change, such as documentation, test-only changes, formatting or refactors that keep the CLI contract. If you are unsure, add it.

Decide again when the scope changes, and add or remove the label to match.
