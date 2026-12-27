# AGENTS.md — xlarge

xlarge is the community core of Yerly XL: a multi-workspace ERP in Rust (axum, SurrealDB) with a SolidJS web client.
Humans: read CONTRIBUTING.md. This file is the short version for coding agents.

## 1. Layout
- Cargo workspace at the root. `src/platform` (crate `xlarge-platform`: registry, schema, i18n, import),
  `src/door` (`xlarge-door`, the request guard), `src/apps/server` (crate `xlarge-server`, library `xlarge`:
  OAuth, /mcp, the walks
  `*_walks.rs`, helpers in `walk_helpers.rs`), `src/apps/web` (SolidJS; Playwright tests in `src/apps/web/tests`),
  `src/apps/phone` (the phone app on nsh, two builds of one client; `just phone-test`, `just phone-walk`),
  `src/modules/<name>` (crate `xlarge-module-<name>`: `module.toml`, `src/`, `tests/`), `src/catalog`,
  `src/harbor` (`xlarge-installer`) and `src/apps/harbor` (`xlarge`), the two crates published on crates.io,
  `src/release`, `src/verticals/*`.
- `fixtures/mounted-product` and `fixtures/outside-vertical` are outside the workspace, each with its own Cargo.lock.
- Recipes: `Justfile` (project) and `stack.just` (Rust and web). `just --list` shows them all.

## 2. Commands (from the repo root)
- `just fmt` — apply rustfmt to the workspace and both fixtures (`cargo fmt -p <crate>` formats nothing).
- `just lint` — clippy `-D warnings` with `--locked` (workspace and both fixtures), rustfmt check, web `tsc`, colour tokens.
- `just test-lib <crate>` — one crate's lib tests with the stack they need (`just test-lib` = `cargo test -p xlarge-server --lib`).
- `cargo test -p xlarge-module-<m> --test it` — one module's integration tests.
- `just test-fast` — whole workspace and fixtures without doctests (the commit hook runs it). `just test` — everything.
- `just e2e` — browser walks; set `XLARGE_E2E_PORT` to a free port (default 3001). `just screenshots <label>`.
- `just module new <key>` / `just module check <key>`. `just contributor-check` — the fresh-clone check.
- Calling `cargo test` yourself: give it `RUST_MIN_STACK=16777216` (debug walks overflow the default stack).

## 3. How to work
- Narrow test while you work (`cargo test -p <crate> <name>`, e.g. `cargo test -p xlarge-server --lib connector_walks::`),
  the full gate once at the end. `cargo test -p xlarge-server --lib` alone takes about 8 minutes on a loaded machine.
- Run long things in the foreground with output to a file, then read the end:
  `just test-lib xlarge-server > target/t.log 2>&1; tail -40 target/t.log`. Do not start them in the background and poll.
- Commit after each working step. The pre-commit hook runs `scripts/check-english-source.sh` and `just test-fast`.

## 4. Time limits and a busy machine
- A test that is not about a time limit does not run to the product's: the server's walks have `db::TEST_BUDGET`
  and a stopped script clock (`src/apps/server/src/budgets.rs`). `action.took_too_long`, `scripts.too_long` or
  `door.timed_out` in a walk is a regression. Waiting for an event in a test: wait `db::TEST_BUDGET`.
- Another test fails only when the machine is busy: rerun that one test alone. If it passes alone, say so in your
  report and commit body; never raise the limit or skip the test to get green. If it fails alone, it is yours.

## 5. Specs and docs
- Specs: `NNN-name.md` in the specs folder under `docs/`, acceptance boxes at the end. Tick a box with a dated note
  naming the test. Specs are the company's private design notes and stay out of the public export
  (`scripts/check-export-links.sh` says why): an exported file names a spec by number or says what it decided,
  never links to it.
- Decisions: `docs/adr/`. Module rules: `docs/module-contract.md`. Changes: one file per change in `changes/`.
  At release time, `just changelog-fold` updates the newest section of `CHANGELOG.md`
  (`[0.1.0] - unreleased` until `v0.1.0` is cut, `[Unreleased]` after it).
- A change that alters what `docs/` describes updates `docs/` in the same commit.

## 6. Conventions
- Code, comments, commit messages and `docs/`: English. `scripts/check-english-source.sh` refuses Turkish letters in
  source. Turkish belongs in the i18n dictionaries, or under a comment with a reason
  (`//`, `--` or `#`; it covers the lines below it down to the first blank line):
  `// turkish-on-purpose: <why this text must be here>` — e.g. a test about the Turkish dotted and dotless I.
- Commit messages start with `feat:`, `fix:`, `docs:`, `chore:`, `test:`, `refactor:` or `ci:`.
- Web colours only through the tokens in `src/apps/web/src/index.css` (lint refuses palette classes and hex).
- A rule the database can hold lives in the schema. Money is `Money`, quantities `Quantity`; never a float.
- A behaviour change gets a test that fails without it.
- A new dependency: say why in the commit, and update both fixture Cargo.lock files (lint runs `--locked`).

## 7. Never
- Push, add a remote, publish, deploy, or change what the public can reach. That is the maintainer's word.
- Add `[patch]` or `[replace]` sections, or vendor a crate.
- Skip the commit hook (`--no-verify`), raise a timeout, or skip a test without saying so in the commit body.
- Edit `graphify-out/` or `target/` by hand.
- Commit secrets, `.env`, account ids, customer data, personal addresses or server addresses.
  This repository is public.
