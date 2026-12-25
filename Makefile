MUTATION_BASE ?= origin/main

.PHONY: check fmt-check lint deps docs sizes test deny coverage crap mutants mutants-all

## Run every required gate. Run before committing.
check: fmt-check lint deps docs sizes test deny crap

fmt-check:
	cargo fmt --check

lint:
	cargo clippy --all-targets --locked -- -D warnings

## Tests already see [dependencies], so a crate listed there needs no dev entry.
deps:
	@command -v jq >/dev/null || { echo "make deps needs jq"; exit 1; }
	@dups=$$(cargo metadata --no-deps --format-version 1 --locked | jq -r '.packages[0].dependencies | group_by(.name)[] | select((map(.kind) | index("dev")) and (map(.kind) | index(null))) | .[0].name'); \
	if [ -n "$$dups" ]; then echo "Cargo.toml: remove from [dev-dependencies], [dependencies] already has:" $$dups; exit 1; fi

## Prose in the hand-wrapped Markdown files stays within 80 columns, and
## AGENTS.md has at most 499 words.
docs:
	@words=$$(wc -w < AGENTS.md); \
	if [ $$words -ge 500 ]; then echo "AGENTS.md:" $$words "words, the limit is 499. Every agent session loads it. Put the rule into a check whose message names the fix, or remove lines that agents don't need."; exit 1; fi
	LC_ALL=C awk -f scripts/doc-width.awk README.md AGENTS.md skills/*/SKILL.md docs/architecture/*.md docs/architecture/adr/*.md

## Rust files stay within 800 lines without their inline test module, test files
## within 1,500.
sizes:
	awk -f scripts/file-size.awk $$(find src tests -name '*.rs')

test:
	cargo test --locked

deny:
	cargo deny check

## Line coverage of at least 80 percent; writes target/lcov.info.
coverage:
	cargo llvm-cov --locked --lcov --output-path target/lcov.info --fail-under-lines 80

## CRAP score of at most 12 per function, plus a duplicate report.
crap: coverage
	cargo crap --lcov target/lcov.info --threshold 12 --fail-above --duplicates

## Optional locally: no surviving mutants in code changed since MUTATION_BASE.
mutants:
	mkdir -p target
	git diff --src-prefix=a/ --dst-prefix=b/ $(MUTATION_BASE) -- src > target/mutants.diff
	cargo mutants --timeout 60 --in-diff target/mutants.diff

## Report every surviving mutant.
mutants-all:
	cargo mutants --timeout 60
