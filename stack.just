# stack.just — Rust · axum · SurrealDB · SolidJS
#
# The backbone's Rust example was the starting point; it assumed sqlx and
# PostgreSQL, which this project does not use. See docs/adr/ for the stack.
#
#     just --list          # these recipes appear alongside the core ones

# The Cargo workspace is the repository root; product code lives under src/.
web_dir := "src/apps/web"
phone_dir := "src/apps/phone"
# Where cargo runs, for the build-output recipes copied from the backbone's
# Rust example (3.25.0): this workspace is the root.
server_dir := "."

# Heavy work leaves the machine usable: on a 15-core development machine a
# release build that took 14 cores pushed the load to 35, and a remote session
# to that machine dropped every time. Builds and tests run at `nice -n 15`,
# cargo with at most 8 jobs and the tests with at most 8 threads. Both caps
# are defaults: set CARGO_BUILD_JOBS or RUST_TEST_THREADS to use more or fewer.
# Exported, so every recipe's cargo reads them, the backbone's included.
export CARGO_BUILD_JOBS := env("CARGO_BUILD_JOBS", "8")
export RUST_TEST_THREADS := env("RUST_TEST_THREADS", "8")
nice := "nice -n 15"

# ─────────────────────────── build ───────────────────────────

# Run the server locally (xlarge-server serve), on the dev database `just db` starts, or XLARGE_DB=mem:// just dev on one in memory. XLARGE_CODE_TO_LOG=1 just dev writes sign-in codes to the log; a release build never does.
[group('rust')]
dev:
    XLARGE_HELPER="${XLARGE_HELPER:-on}" XLARGE_CONNECTOR="${XLARGE_CONNECTOR:-on}" scripts/dev-env.sh {{nice}} cargo run --bin xlarge-server -- serve

# Fetch the model YerlyBot's help is searched by meaning with (spec 036, task 9) into ~/.cache, each file checked against its SHA-256; prints the folder for XLARGE_MEANING_MODEL. The second model (spec 148, part E) is `just meaning-model-qwen3`
[group('rust')]
meaning-model:
    #!/usr/bin/env bash
    set -euo pipefail
    model="${XLARGE_MEANING_MODEL_KIND:-granite}"
    # The revision and the sums are read from xlarge-meaning, where the server
    # checks them as it starts: one place says what was measured.
    source=src/meaning/src/lib.rs
    case "$model" in
      granite)
        const=FILES
        repo="ibm-granite/granite-embedding-97m-multilingual-r2"
        revision="$(sed -n 's/^pub const REVISION: &str = "\([0-9a-f]*\)";$/\1/p' "$source")"
        folder="${XDG_CACHE_HOME:-$HOME/.cache}/xlarge/meaning/$revision"
        ;;
      qwen3)
        const=QWEN3_FILES
        repo="Qwen/Qwen3-Embedding-0.6B"
        revision="$(sed -n 's/^pub const QWEN3_REVISION: &str = "\([0-9a-f]*\)";$/\1/p' "$source")"
        # A setting, not a path in the tree: XLARGE_QWEN3_MODEL names an
        # existing folder; unset, it is the per-user cache. No symlink.
        folder="${XLARGE_QWEN3_MODEL:-${XDG_CACHE_HOME:-$HOME/.cache}/xlarge/qwen3-embedding-0.6b}"
        ;;
      *) echo "unknown model $model: granite or qwen3"; exit 1 ;;
    esac
    [ -n "$revision" ] || { echo "no revision in $source"; exit 1; }
    mkdir -p "$folder"
    sed -n "/^pub const $const: /,/^];/p" "$source" |
    python3 -c 'import re,sys; [print(f, s) for f, s in re.findall(r"\"([\w.]+)\",\s*\"([0-9a-f]{64})\"", sys.stdin.read())]' |
    while read -r file sum; do
      if [ -f "$folder/$file" ] && [ "$(shasum -a 256 "$folder/$file" | cut -d' ' -f1)" = "$sum" ]; then
        continue
      fi
      curl -sfL -A "xlarge-build" -o "$folder/$file.part" \
        "https://huggingface.co/$repo/resolve/$revision/$file"
      got="$(shasum -a 256 "$folder/$file.part" | cut -d' ' -f1)"
      if [ "$got" != "$sum" ]; then
        rm -f "$folder/$file.part"
        echo "$file is not the file this build was measured with ($got)"
        exit 1
      fi
      mv "$folder/$file.part" "$folder/$file"
    done
    [ "$(ls "$folder" | wc -l | tr -d ' ')" -ge 3 ] || { echo "the model's files are not all in $folder"; exit 1; }
    echo "$folder"

# Fetch Qwen3-Embedding-0.6B (spec 148, part E) into ~/.cache/xlarge/qwen3-embedding-0.6b, or use XLARGE_QWEN3_MODEL's folder when set, its three files checked as the granite ones are; prints the folder for XLARGE_MEANING_MODEL
[group('rust')]
meaning-model-qwen3:
    XLARGE_MEANING_MODEL_KIND=qwen3 just meaning-model

# Measure search by meaning on the thirty frozen questions, with the model and a release build (spec 036, task 9): at least eighteen in the first three of the list shown
[group('rust')]
meaning-check:
    #!/usr/bin/env bash
    set -euo pipefail
    folder="$(just meaning-model)"
    XLARGE_MEANING_MODEL="$folder" {{nice}} scripts/test-nonempty.sh --release -p xlarge-server --lib \
      -- --ignored --nocapture the_frozen_questions_find_their_article_in_the_list_shown

# Measure the model choice (spec 148, part E): granite, Qwen3 at 512 and at 1024, on the thirty frozen help questions and a hundred record searches over a seeded two thousand; writes docs/measurements/148-meaning-<date>-<machine>.json, the machine `mac` unless XLARGE_BENCH_MACHINE says otherwise. It takes a while, and is run once per machine
[group('rust')]
meaning-bench:
    #!/usr/bin/env bash
    set -euo pipefail
    {{nice}} cargo build --release -p xlarge-server --bin xlarge-server
    granite="$(just meaning-model)"
    qwen3="$(just meaning-model-qwen3)"
    parts="$(mktemp -d)"
    trap 'rm -rf "$parts"' EXIT
    machine="${XLARGE_BENCH_MACHINE:-mac}"
    out="docs/measurements/148-meaning-$(date +%Y-%m-%d)-$machine.json"
    {{nice}} target/release/xlarge-server meaning-bench --model "$granite" --out "$parts/granite.json"
    {{nice}} target/release/xlarge-server meaning-bench --model "$qwen3" --dimension 512 --out "$parts/qwen3-512.json"
    {{nice}} target/release/xlarge-server meaning-bench --model "$qwen3" --dimension 1024 --out "$parts/qwen3-1024.json"
    mkdir -p docs/measurements
    python3 -c 'import json,os,sys; parts,out,machine=sys.argv[1],sys.argv[2],sys.argv[3]; runs=[json.load(open(os.path.join(parts,n),encoding="utf-8")) for n in ("granite.json","qwen3-512.json","qwen3-1024.json")]; doc={"date":runs[0]["date"],"machine":machine,"note":"One run per model; a second machine is measured by running this recipe there (spec 148, part E).","runs":runs}; f=open(out,"w",encoding="utf-8"); json.dump(doc,f,ensure_ascii=False,indent=2); f.write("\n"); f.close()' "$parts" "$out" "$machine"
    echo "$out"

# Type check and lint every crate and target. No tests. Clippy checks the
# types as `cargo check` does, in about the same time, and lints them too.
#
# It was `cargo check` alone until 2026-11-26, when a newer stable's clippy
# found two lints in the qms module: `just check` passed, while CI's clippy
# line and `just contributor-check` stopped on them. One recipe, `clippy`,
# now holds the lint, and `check`, `lint` and `contributor-check` call it.
[group('rust')]
[doc("Type-check and lint every crate and target, without tests (runs just clippy)")]
check:
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) just clippy

# Clippy with warnings as errors, over what CI lints and the two fixtures
# outside the workspace. Its first line is CI's clippy line, plus `--locked`.
# Needs no file outside this repository, so a fresh clone runs it.
[group('rust')]
[doc("Clippy with warnings as errors, over the workspace and both fixtures")]
clippy:
    {{nice}} cargo clippy --locked --workspace --all-targets -- -D warnings
    {{nice}} cargo clippy --locked --manifest-path fixtures/mounted-product/Cargo.toml --all-targets --target-dir target -- -D warnings
    {{nice}} cargo clippy --locked --manifest-path fixtures/outside-vertical/Cargo.toml --all-targets --target-dir target -- -D warnings

# Typecheck the glibc-only code a Mac test and the musl image both skip.
#
# A nightly `#[linkage]` in that block reached a ship. `just test` compiles
# the host. A static Linux image build compiles `x86_64-unknown-linux-musl`. A
# `target_env = "gnu"` block is in neither.
#
# Measured 2026-10-29 on an Apple-silicon Mac, rustc 1.99.1, offline. `cargo check
# --target x86_64-unknown-linux-gnu` stops at once: that target's standard
# library is not installed (`can't find crate for core`). `cargo check
# --target x86_64-unknown-linux-musl` has the library, and stops in
# aws-lc-sys's build script, which looks for `x86_64-linux-musl-gcc`. There
# is no C cross toolchain here. zig links the release image; it does not
# make `cargo check` cross-compile.
#
# What works: one cfg, set by this crate's build script when
# XLARGE_CHECK_LINUX_GNU is set. `cargo check` does not link, so
# `malloc_trim` need not exist on macOS, and dependencies are not
# rebuilt. A nightly attribute in the glibc block fails this check.
# The cfg is not passed as `cargo rustc -- --cfg`: those arguments are
# not in the fingerprint and would replace the host library.
[group('rust')]
[doc("Type-check the glibc-only code that a Mac test and the musl image both skip")]
check-linux:
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) XLARGE_CHECK_LINUX_GNU=1 {{nice}} cargo check -p xlarge-platform --lib --offline

# Score the evaluation set (spec 148, test 3) against one real model: 130 questions over the demo kinds, the scoreboard row appended in docs/evaluations. Each run writes a report of its own: a second run on the same day gains -run2, -run3, ... after the date, so a later run never erases an earlier one. Needs XLARGE_EVAL_KEY_FILE; the address is XLARGE_EVAL_URL; a pause between questions is XLARGE_EVAL_PAUSE_MS (1,500 by default). Only a person runs it against the real models; no test calls a real model.
[group('rust')]
eval-148 model:
    #!/usr/bin/env bash
    set -euo pipefail
    : "${XLARGE_EVAL_KEY_FILE:?set XLARGE_EVAL_KEY_FILE to the file holding the provider key}"
    url="${XLARGE_EVAL_URL:-https://opencode.ai/inference/go/openai/v1}"
    date="$(date -u +%F)"
    mkdir -p docs/evaluations
    budget=()
    if [ -n "${XLARGE_EVAL_BUDGET_USD:-}" ]; then
      budget=(--budget-usd "$XLARGE_EVAL_BUDGET_USD")
    fi
    {{nice}} cargo run --release --bin xlarge-server -- eval-148 \
      --model "{{model}}" --url "$url" --key-file "$XLARGE_EVAL_KEY_FILE" \
      --out "docs/evaluations/148-{{model}}-$date.json" "${budget[@]}"

# Tests. Each one opens its own in-memory SurrealDB, so no database is needed.
# Debug futures for the module list need more than the default 2 MiB thread
# stack (spec 154: a module's tables are applied when it is turned on).
[group('rust')]
[doc("The whole suite, doctests included")]
test:
    python3 scripts/rehearse/compare_datastores_test.py Values Reading Takeouts
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test --workspace
    # Spec 166: the fixture product is outside the workspace, so the line
    # above does not build it. Same checkout, no fetch.
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test --manifest-path fixtures/mounted-product/Cargo.toml --offline --target-dir target
    # Spec 207 step 2.3: the vertical built outside the workspace is not a
    # member, so the line above does not build it.
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test --manifest-path fixtures/outside-vertical/Cargo.toml --offline --target-dir target

# One crate's library tests with the stack the suite needs: the server's after a security change, since its walks see what the crate's own tests miss. `just test-lib` · `just test-lib xlarge-door` · `just test-lib xlarge-server main_walks::old_rows` (the tests whose name holds the filter).
[group('rust')]
test-lib crate="xlarge-server" filter="":
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test -p {{crate}} --lib {{filter}}

# The measurements that say how long something takes mean nothing in a debug
# build: `just test-release xlarge-qualified "the_heaviest -- --ignored --nocapture"`.
[group('rust')]
[doc("One crate's lib tests in an optimised build, for its measurements")]
test-release crate filter="":
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test --release -p {{crate}} --lib {{filter}}

# One real screen per catalog component, as an A2UI 1.0 renderer reads it
# (spec 208), written to target/a2ui-captures/ for a2ui-nsh's fixtures, with
# index.json naming the file that shows each component. Ignored by `just test`.
[group('rust')]
[doc("Write one real screen per catalog component to target/a2ui-captures/ (spec 208)")]
a2ui-captures:
    rm -rf target/a2ui-captures
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) XLARGE_A2UI_COMMIT=$(git rev-parse --short HEAD) RUST_MIN_STACK=16777216 {{nice}} scripts/test-nonempty.sh -p xlarge-server --lib screen_walks::one_real_screen_shows_each_component_of_the_catalog -- --ignored --nocapture
    ls -l target/a2ui-captures

# Drive the local signer against SoftHSM (spec 159). The Homebrew module is
# used when that file is there. The test does nothing unless SOFTHSM2_MODULE
# points at a module, so `just test` stays green on a machine without one.
# The token's config is set inside the test, not in this shell.
[group('rust')]
[doc("Drive the local signer against SoftHSM (spec 159)")]
signer-softhsm:
    #!/usr/bin/env bash
    set -euo pipefail
    module="${SOFTHSM2_MODULE:-/opt/homebrew/lib/softhsm/libsofthsm2.so}"
    if [ ! -f "$module" ]; then
      echo "softhsm2 is not installed ($module); skipped"
      exit 0
    fi
    SOFTHSM2_MODULE="$module" env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test -p xlsigner --test softhsm -- --nocapture

# Everything except the doctests, for the commit hook: ~9s against ~37s
[group('rust')]
test-fast:
    #!/usr/bin/env bash
    set -euo pipefail
    # The whole suite minus the doctests. Measured: 9s against 37s, and the
    # doctests are 28 of those 37 — they compile every ``` block in the tree.
    #
    # This is here because a red *test* reached three commits in one day while
    # the commit hook ran only `just lint`. Lint takes half a second and catches
    # what clippy catches; it does not catch a rule that stopped being true. All
    # three of those were source-reading checks — a missing dictionary word, an
    # undeclared number, a query body nobody had argued for — and every one of
    # them is in here.
    #
    # The doctests still run in `just test` and in CI. What is bought here is
    # that work the product's own rules reject does not reach a commit, so it
    # does not reach a push either.
    python3 scripts/rehearse/compare_datastores_test.py Values Reading Takeouts
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test --workspace --lib --bins --tests
    # Spec 166: the fixture product is outside the workspace, so the line
    # above does not build it. Same checkout, no fetch.
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test --manifest-path fixtures/mounted-product/Cargo.toml --offline --target-dir target
    # Spec 207 step 2.3: the vertical built outside the workspace, the
    # template a vertical repository follows. Its own workspace and lock.
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) RUST_MIN_STACK=16777216 {{nice}} cargo test --manifest-path fixtures/outside-vertical/Cargo.toml --offline --target-dir target

# Formatter and linter, for the Rust and the TypeScript. All must pass before a
# commit.
#
# The TypeScript line is there because nothing else checked it. Playwright runs
# the tests through esbuild, which strips types without reading them, and CI's
# browser job runs Playwright — so four type errors in `stock.spec.ts` went to
# GitHub on 2026-09-18 with every check green, and were found by accident the
# next morning. `tsconfig.json` includes `tests/`, so this reads both.
[group('rust')]
[doc("Clippy, rustfmt, the web client's types and colour tokens")]
lint:
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) just clippy
    cargo fmt --check
    cargo fmt --manifest-path fixtures/mounted-product/Cargo.toml --check
    cargo fmt --manifest-path fixtures/outside-vertical/Cargo.toml --check
    # Its own tsc, from a checkout's packages: on a fresh one `npx tsc` fetches
    # an unrelated package named tsc (Dry run 2, spec 087).
    cd {{web_dir}} && { [ -d node_modules ] || npm ci --silent; } && ./node_modules/.bin/tsc --noEmit -p .
    @just _colours
    @just _sides
    # The phone app's nsh.json files are written from its settings and the
    # design's tokens; one that drifted from either is refused here.
    node {{phone_dir}}/builds.mjs
    just phone-lint

# No colour is named in the web client outside its token block (spec 007).
#
# Every colour is a token in src/apps/web/src/index.css, light and dark from
# the same names, so a screen cannot come out right in one and wrong in the
# other. A Tailwind palette class (`bg-slate-100`, `text-red-600`) draws
# nothing at all since the default palette was switched off there, which is a
# box that silently lost its colour; a hex colour in a component is one that
# dark mode never reaches. Both are refused here, by name and line.
_colours:
    #!/usr/bin/env bash
    set -uo pipefail
    cd {{web_dir}}
    palette='(^|[^a-z-])(bg|text|border|ring|outline|fill|stroke|from|via|to|divide|placeholder|decoration|accent|caret|shadow)-(slate|gray|zinc|neutral|stone|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose|white|black)(-[0-9]{2,3})?(/[0-9]{1,3})?([^a-z0-9-]|$)'
    found=$(grep -rnE "$palette" src --include='*.ts' --include='*.tsx' || true)
    hex=$(grep -rnE "[\"' :(]#[0-9a-fA-F]{3}([0-9a-fA-F]{3})?([0-9a-fA-F]{2})?[\"'; )]" src --include='*.ts' --include='*.tsx' || true)
    if [ -n "$found$hex" ]; then
      echo "A colour named outside src/apps/web/src/index.css. Use a token (text-xl-muted, bg-xl-danger-tint):"
      [ -n "$found" ] && echo "$found"
      [ -n "$hex" ] && echo "$hex"
      exit 1
    fi

# Apply what `just lint` would only complain about.
#
# Here because `just lint` prints a diff and says nothing about how to apply it,
# and `cargo fmt -p <crate>` silently prints cargo-fmt's help instead of
# formatting. The first contributor to hit that spent the time on the wrong
# question.
[group('rust')]
[doc("Apply rustfmt to the workspace and both fixtures")]
fmt:
    cargo fmt --all
    # The fixtures outside the workspace, which `just lint` checks too.
    cargo fmt --manifest-path fixtures/mounted-product/Cargo.toml
    cargo fmt --manifest-path fixtures/outside-vertical/Cargo.toml
    cargo fmt --manifest-path {{phone_dir}}/safe/Cargo.toml

# ──────────────────────── build output ───────────────────────
# Where cargo writes, for `just doctor` and the wait above (spec 015). A Rust
# build folder grows with every build and nothing clears it: one that several
# projects shared had reached 335 GB. doctor says when this one is over
# BUILD_OUTPUT_WARN_GB (50) and when it is shared with other projects.

# What the backbone's core asks of this layer, one line per answer. The folder
# is CARGO_TARGET_DIR when that is set (read from server_dir, where cargo runs,
# when it is relative), else target/ in the workspace. A target-dir set in a
# .cargo/config.toml is not read here: add it as the dir line if you use one.
_build-info:
    #!/usr/bin/env bash
    # Cargo's own answer first. `cargo metadata` finds the build folder the way
    # every cargo command does — CARGO_TARGET_DIR, CARGO_BUILD_TARGET_DIR, a
    # `[build] target-dir` in any .cargo/config.toml from here up — and builds
    # nothing. Reading only the variables named a folder cargo was not using
    # whenever a config file chose it, and clean-build measured one folder and
    # cleared another (spec 015 review).
    d=""; meta=""
    if command -v cargo >/dev/null 2>&1; then
      meta=$(cd {{server_dir}} 2>/dev/null && cargo metadata --no-deps --format-version 1 2>/dev/null)
      d=$(printf '%s' "$meta" | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p' | head -n 1)
    fi
    by=""
    if [ -n "${CARGO_TARGET_DIR:-}" ]; then by=CARGO_TARGET_DIR
    elif [ -n "${CARGO_BUILD_TARGET_DIR:-}" ]; then by=CARGO_BUILD_TARGET_DIR; fi
    if [ -z "$d" ]; then
      # No cargo, or a manifest it cannot read: the variables, as cargo reads them.
      d="${CARGO_TARGET_DIR:-${CARGO_BUILD_TARGET_DIR:-}}"
      if [ -z "$d" ]; then d="{{server_dir}}/target"; else case "$d" in /*) ;; *) d="{{server_dir}}/$d" ;; esac; fi
    fi
    echo "dir   $d"
    [ -z "$by" ] || echo "set   $by"
    # Chosen by a config file rather than a variable: say which kind of line to
    # change, since removing a variable nobody set would end nothing.
    if [ -z "$by" ] && [ -n "$meta" ] && [ "$d" != "$(cd {{server_dir}} 2>/dev/null && pwd -P)/target" ]; then
      echo "from  the [build] target-dir line in a .cargo/config.toml (this folder, one above it, or CARGO_HOME)"
    fi
    echo "names cargo rustc"
    echo "jobs  CARGO_BUILD_JOBS"
    echo "clean clean-build"

# Clearing it is the person's decision, every time: this asks, the way `just
# undo` asks, and an agent passes on the person's own yes and nothing else
# (printf 'y\n' | just clean-build). A folder other projects build into too is
# refused: cargo clean there clears every project's builds.

# Clear this project's build output, after saying how big it is (asks first)
[group('rust')]
clean-build:
    #!/usr/bin/env bash
    set -uo pipefail
    dir=""; by=""
    while read -r k v; do
      case "$k" in dir) dir="$v" ;; set) by="$v" ;; esac
    done <<< "$(just _build-info)"
    if [ ! -d "$dir" ]; then echo "Nothing to clear: no build output at $dir yet."; exit 0; fi
    echo "Measuring $dir ..."
    read -r kb size <<< "$(just --justfile ../../Justfile --working-directory ../.. _build-size "$dir" 120)"
    echo "Build output: ${size:-more than two minutes to measure, so very large}, in $dir"
    if [ -n "$(just --justfile ../../Justfile --working-directory ../.. _build-shared "$dir")" ]; then
      echo "Not cleared. This folder is outside the project${by:+ ($by)}, where other projects can build"
      echo "too: if they do, cargo clean would clear their builds as well, and each would build again from nothing."
      if [ -n "$by" ]; then
        echo "Instead, give each project a folder of its own: remove the line that sets $by from your"
        echo "shell setup (.zshrc, .bashrc, .profile, config.fish, an .envrc: wherever it is set), open"
        echo "a new terminal and restart the IDE. This project then builds into its own target/, which"
        echo "this recipe can clear."
      else
        echo "Instead, point the build folder back inside this project; this recipe can clear that."
      fi
      echo "Clearing the shared folder for every project at once is a decision for whoever owns them"
      echo "all, taken by hand when nothing is building: cargo clean, in any one of them."
      exit 1
    fi
    printf '%s' "$(just --justfile ../../Justfile --working-directory ../.. _msg clean-build-confirm)"
    read -r a || { a=""; echo; }
    case "$a" in
      # The folder that was measured and named, and no other: cargo is told it
      # rather than left to work it out a second time.
      y|Y|e|E) cd {{server_dir}} && cargo clean --target-dir "$dir" && echo "Cleared." ;;
      *)       echo "Nothing deleted." ;;
    esac

# What doctor says about this project, printed as it is, in doctor's columns.
# The debug-info lesson ci-check carries for CI, said for this machine: a dev
# build that keeps the full map for a debugger writes what nobody reads on most
# days. Measured against debug = 1 (a machine-wide ~/.cargo/config.toml had set
# it), it was about a tenth of a build; against the default, full debug info,
# it is more and was not measured. What fills a disk is builds that are never
# cleared, which doctor says separately. Any debug level the project sets for dev is its decision and
# ends the question, `debug = true` too. Cargo.toml is never written here.
_stack-advice:
    #!/usr/bin/env bash
    toml="{{server_dir}}/Cargo.toml"; toml="${toml#./}"
    [ -f "$toml" ] || exit 0
    [ -z "${CARGO_PROFILE_DEV_DEBUG:-}" ] || exit 0
    sets_debug() {
      awk '
        { line = $0; sub(/#.*/, "", line) }
        line ~ /^[ \t]*\[/ { sect = line; gsub(/[ \t]/, "", sect); next }
        sect == "[profile.dev]" && line ~ /^[ \t]*debug[ \t]*=/ { found = 1 }
        sect == "[profile]" && line ~ /^[ \t]*dev\.debug[ \t]*=/ { found = 1 }
        sect == "" && line ~ /^[ \t]*profile\.dev\.debug[ \t]*=/ { found = 1 }
        END { exit !found }' "$1" 2>/dev/null
    }
    [ -f "$toml" ] && sets_debug "$toml" && exit 0
    # Cargo reads a .cargo/config.toml (or the older .cargo/config) in the
    # project's folder and in every folder above it, then CARGO_HOME's. A level
    # set in any of them is the project's decision.
    d=$(cd {{server_dir}} 2>/dev/null && pwd -P) || d=""
    while [ -n "$d" ]; do
      for f in "$d/.cargo/config.toml" "$d/.cargo/config"; do [ -f "$f" ] && sets_debug "$f" && exit 0; done
      [ "$d" = / ] && break
      d=$(dirname "$d")
    done
    for f in "${CARGO_HOME:-$HOME/.cargo}/config.toml" "${CARGO_HOME:-$HOME/.cargo}/config"; do
      [ -f "$f" ] && sets_debug "$f" && exit 0
    done
    echo "  info  dev builds keep full debug info: $toml sets no debug level for [profile.dev]"
    echo "        Debug info is a map for a debugger, and most days nobody attaches one. Keeping"
    echo "        only the line numbers a panic prints made one workspace's full test build a"
    echo "        tenth smaller than debug = 1 did (9.8 GB to 8.6 GB, measured 2026-09-23), and"
    echo "        full debug info, cargo's default, is larger than that. Free, in $toml:"
    echo "          [profile.dev]"
    echo "          debug = \"line-tables-only\""
    echo "        Want the full map? Write debug = true there, and this stops asking."

# Run the product for real: two-servers, boots-at-once, help-at-boot, table, crowd, connector, bell, listeners, restore, big-takeout, served-client, never-negative, four-eyes, thirty-first-day, confined, equipment, books, single-sign-on, outbox, report-recipients, talk, supplier-invoice, door-burst, modules, sign-up, takeout, group, dealers, pos, or all (docker and self-host need Docker and build from source: by hand, before a release; upgrade opens a store the previous SurrealDB wrote, by name when the pin moves; row-lookups times lists and a boot as tables grow, spec 138; index-boot rebuilds only the indexes that need it, spec 139; many-tenants-memory samples RSS as workspaces grow, spec 151; fifty-workspaces is the spec 145 F4 day on fifty; rollback builds the previous build and this one and starts the previous on the database this one brought forward, PREVIOUS=<commit or tag> to choose it)
[group('rust')]
rehearse name="all":
    #!/usr/bin/env bash
    set -euo pipefail
    names="{{name}}"
    # docker, self-host, how-heavy, how-many, a-busy-laboratory,
    # many-workspaces, fifty-workspaces, many-tenants-memory and slow-tries are not in `all`: two build images from source and need
    # Docker (self-host builds two, the earlier build and this one; on GitHub
    # they run from .github/workflows/self-host-drill.yml, by hand), one seeds a
    # full workspace — a hundred thousand partners, twenty thousand products,
    # two hundred thousand ledger lines — one makes up to two hundred
    # workspaces on disk, one books ten thousand samples in through the door,
    # one puts load on twenty workspaces at once, and one runs the spec 145 F4
    # day on fifty workspaces with ten people in each; row-lookups times three
    # lists as the tables they look in grow tenfold, and a boot over a hundred
    # thousand entries (spec 138); index-boot boots that workspace seven ways
    # to show a boot rebuilds only the indexes that need it (spec 139);
    # many-tenants-memory samples RSS as workspaces grow (spec 151);
    # slow-tries counts the tries a slow contended write needs and refuses
    # nothing; rollback
    # builds the product twice and starts the older build on the newer's
    # database (blue-green, phase 1). All
    # take minutes. Ask for them by name, and
    # before a release.
    # The server pinned in docs/upstream.toml, not the `surreal` on the PATH
    # (spec 137); SURREAL=/path/to/surreal still runs another build.
    export SURREAL="${SURREAL:-$(scripts/surreal-pinned.sh)}"
    [ "$names" = all ] && names="two-servers boots-at-once help-at-boot table crowd connector bell listeners restore big-takeout served-client never-negative four-eyes thirty-first-day confined equipment books single-sign-on outbox report-recipients talk supplier-invoice door-burst modules sign-up takeout group dealers pos timesheets manufacturing serials instructions readings jobs teams leave expenses fleet runs subcontract hires campaigns appointments"
    # Every rehearsal runs, one after another, and the end says which passed
    # and which failed. Stopping at the first failure is how four rehearsals
    # stayed broken with nobody looking (2026-10-15). A failed one leaves what
    # it printed and its logs — the database's, each server's, the command
    # line's — in target/rehearse/<when>/<name>/: the run that failed is the
    # one that explains it, and the next may pass.
    logs="target/rehearse/$(date +%Y-%m-%d-%H%M%S)"
    passed="" failed=""
    for rehearsal in $names; do
      mkdir -p "$logs/$rehearsal"
      set +e
      REHEARSAL_LOGS="$PWD/$logs/$rehearsal" {{nice}} scripts/rehearse/$rehearsal.sh 2>&1 |
        tee "$logs/$rehearsal/output.log"
      status=${PIPESTATUS[0]}
      set -e
      if [ "$status" = 0 ]; then
        passed="$passed $rehearsal"
        rm -rf "${logs:?}/$rehearsal"
      else
        failed="$failed $rehearsal"
      fi
    done
    rmdir "$logs" 2>/dev/null || true
    echo
    echo "passed ($(echo $passed | wc -w | tr -d ' ')):${passed:- none}"
    if [ -n "$failed" ]; then
      echo "failed ($(echo $failed | wc -w | tr -d ' ')):$failed"
      echo "what they printed and their logs: $logs/"
      exit 1
    fi

# Spec 151's memory series with one allocator: just rehearse-151 · just rehearse-151 mimalloc · just rehearse-151 snmalloc. Release, surrealkv, the native series (the host's own build, no container). An alternate allocator is built under target/alloc-<name>; the system run is the plain release binary.
[group('rust')]
rehearse-151 allocator="system" workspaces="1,10,50":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{allocator}}" in
      system|mimalloc|snmalloc) ;;
      *) echo "allocator is system, mimalloc or snmalloc" >&2; exit 1 ;;
    esac
    export STORAGE=surrealkv PROFILE=release WORKSPACES="{{workspaces}}" COMPOSE=0
    export XLARGE_ALLOCATOR="{{allocator}}"
    if [ "{{allocator}}" != system ]; then
      build="target/alloc-{{allocator}}"
      cargo build --release -p xlarge-server --bin xlarge-server --features "{{allocator}}" --target-dir "$build"
      export XLARGE_BIN="$PWD/$build/release/xlarge-server"
      export OUT="$PWD/docs/measurements/151-many-tenants-$(date +%F)-mac-{{allocator}}.json"
    fi
    just rehearse many-tenants-memory

# Spec 176 step 1: where a workspace's memory goes. The same rehearsal and the
# same load as spec 151, natively only (no Docker), with a short idle wait
# and a step sample after each part. Zero is the process floor with no
# workspace opened. `just rehearse-176` · `just rehearse-176 0,1,2,5 5 25`.
[group('rust')]
[doc("Where a workspace's memory goes, on this machine without Docker (spec 176)")]
rehearse-176 workspaces="0,1,2,5" seconds="5" idle="25":
    #!/usr/bin/env bash
    set -euo pipefail
    export STORAGE=surrealkv PROFILE=release COMPOSE=0
    export WORKSPACES="{{workspaces}}" SECONDS_OF_LOAD="{{seconds}}"
    export XLARGE_WORKSPACE_IDLE_SECS="{{idle}}"
    export XLARGE_BENCH_MACHINE=mac
    export OUT="$PWD/docs/measurements/176-workspace-memory-$(date +%F)-mac.json"
    just rehearse many-tenants-memory

# What an empty server holds at its start, and fails past the ceiling: a release build on a throwaway database with no workspace. just start-memory · just start-memory path/to/xlarge-server
[group('rust')]
start-memory binary="":
    #!/usr/bin/env bash
    set -euo pipefail
    export STORAGE=surrealkv PROFILE=release
    export SURREAL="${SURREAL:-$(scripts/surreal-pinned.sh)}"
    if [ -n "{{binary}}" ]; then export XLARGE_BIN="{{binary}}"; fi
    scripts/rehearse/start-memory.sh

# The SurrealDB server this project is pinned to, fetched once and checked against its published SHA-256 (spec 137): just surreal-get · just surreal-get 3.3.0
[group('rust')]
surreal-get version="":
    @scripts/surreal-pinned.sh {{version}}

# Compare before.xlarge and after.xlarge or two read-only server URLs. Run just compare-datastores --help for details.
[group('rust')]
[positional-arguments]
compare-datastores *options:
    @scripts/rehearse/compare-datastores "$@"

# Compare takeouts and two in-memory servers. Optionally supply two SurrealDB binary paths.
[group('rust')]
[positional-arguments]
test-compare-datastores surreal="" surreal_b="":
    @env SURREAL="$1" SURREAL_B="$2" python3 scripts/rehearse/compare_datastores_test.py

# What a request pays, over a socket against a real database (spec 003)
#
# It starts a database of its own on a port nothing else uses, runs the
# benchmark against it in a release build, and takes it away again. The same
# benchmark run by hand with no XLARGE_BENCH_DB measures the in-memory path and
# says so on every line, which is not the number this recipe exists for.
#
# It runs the server pinned in docs/upstream.toml (`just surreal-get`);
# SURREAL=/path/to/surreal just bench runs it against another build, the way a
# rehearsal does.
[group('rust')]
[doc("What a request costs, over a socket against a real database (spec 003)")]
bench:
    #!/usr/bin/env bash
    set -euo pipefail
    surreal=${SURREAL:-$(scripts/surreal-pinned.sh)}
    port=${BENCH_DB_PORT:-18700}
    # Drawn for each run, for the reason in scripts/rehearse/common.sh.
    pass=$(openssl rand -hex 24)
    work=$(mktemp -d "${TMPDIR:-/tmp}/xlarge-bench.XXXXXXXX")
    # On disk, the way it is deployed: `memory` would measure an engine nobody
    # runs in production, and the spec's number is supposed to be the real one.
    if curl -sf "http://127.0.0.1:$port/health" >/dev/null 2>&1; then
      echo "something is already answering on $port; stop it or set BENCH_DB_PORT" >&2
      exit 1
    fi
    "$surreal" start --user root --pass "$pass" --bind "127.0.0.1:$port" "surrealkv://$work/db" \
      --allow-origin "http://127.0.0.1:$port" >"$work/db.log" 2>&1 &
    pid=$!
    trap 'kill $pid 2>/dev/null; rm -rf "$work"' EXIT
    for _ in $(seq 1 50); do
      "$surreal" is-ready --endpoint "http://127.0.0.1:$port" >/dev/null 2>&1 && break
      sleep 0.2
    done
    echo "database: $("$surreal" version 2>/dev/null | head -1) — surrealkv, on disk"
    XLARGE_BENCH_DB="ws://127.0.0.1:$port" XLARGE_BENCH_USER=root XLARGE_BENCH_PASS="$pass" \
      {{nice}} cargo bench -p xlarge-platform --bench over_a_socket

# Release build of the community core
[group('rust')]
build:
    env $(just --justfile ../../Justfile --working-directory ../.. _build-wait) {{nice}} cargo build --release --bin xlarge-server

# This tree builds the community core and nothing else. The commercial tier
# and the verticals build in their own repositories, from a compatibility
# manifest (spec 207, docs/editions.md); `just enterprise` and
# `just sweep-enterprise`, which built a checkout at src/enterprise/, are gone.

# The core-only build shape (spec 207): a clone of this checkout's HEAD in target/clean-core, with nothing untracked and no private checkout, built and tested with the lockfile
[group('rust')]
clean-core:
    #!/usr/bin/env bash
    set -euo pipefail
    unset CLICOLOR_FORCE FORCE_COLOR
    export NO_COLOR=1
    wait_for=$(just --justfile ../../Justfile --working-directory ../.. _build-wait)
    repo=$(pwd -P)
    sha=$(git rev-parse --verify 'HEAD^{commit}')
    # The shared build folder, so the clone compiles only this tree's crates.
    target=$(just _build-info | sed -n 's/^dir   //p')
    case "$target" in /*) ;; *) target="$repo/$target" ;; esac
    # The clone lives under this checkout's own target/: ours to clear.
    tree="$repo/target/clean-core"
    rm -rf "$tree"
    mkdir -p "$repo/target"
    # --no-local copies objects as a clone from elsewhere would: no hard links
    # into this .git, no untracked file, no private checkout beside it.
    git clone --quiet --no-local --no-checkout "$repo" "$tree"
    git -C "$tree" checkout --quiet --detach "$sha"
    git -C "$tree" remote remove origin
    if [ -e "$tree/src/enterprise/Cargo.toml" ] || [ -n "$(git -C "$tree" status --porcelain --ignored)" ]; then
      echo "The clone of ${sha:0:7} is not clean: $tree"
      exit 1
    fi
    export CARGO_TARGET_DIR="$target"
    # Its own profile in that folder, a copy of `dev` written to target/core-only/.
    # Under `dev` the clone's crates get the same names as this checkout's and
    # take their place: the next `just test` here would run the clone's code
    # and call it fresh.
    profile=(--config 'profile.core-only.inherits="dev"' --profile core-only)
    log="$target/clean-core.log"
    cd "$tree"
    echo "core ${sha:0:7}, a clean clone in $tree; the log is $log"
    : >"$log"
    fail() { tail -40 "$log"; echo "clean core ${sha:0:7}: $1 failed. All of it: $log"; exit 1; }
    env $wait_for {{nice}} cargo build "${profile[@]}" --locked --workspace >>"$log" 2>&1 || fail "the build"
    # The platform's web reactivity test runs the web client under Node: its
    # locked packages, from npm's cache when they are there.
    # The audit is a separate, network step (just audit-web); --no-audit
    # keeps this install working when the advisory service is unreachable.
    (cd {{web_dir}} && npm ci --prefer-offline --no-audit --no-fund --silent) >>"$log" 2>&1 || fail "npm ci"
    env $wait_for RUST_MIN_STACK=16777216 {{nice}} cargo test "${profile[@]}" --locked --workspace >>"$log" 2>&1 || fail "the tests"
    # The vertical built outside the workspace (spec 207 step 2.3), as `just test` runs it.
    env $wait_for RUST_MIN_STACK=16777216 {{nice}} cargo test "${profile[@]}" --locked --offline --manifest-path fixtures/outside-vertical/Cargo.toml >>"$log" 2>&1 || fail "the outside vertical's tests"
    read -r passed failed <<< "$(awk '/^test result:/ { p += $4; f += $6 } END { print p + 0, f + 0 }' "$log")"
    echo "clean core ${sha:0:7}: cargo build --locked and cargo test --locked pass, $passed tests passed, $failed failed"

# The version in the Cargo.toml the workspace reads, so that the program says
# what the tag says (spec 016): `just release` calls this. [workspace.package]
# when the workspace has a version there, else the root [package]; members that
# write `version.workspace = true` follow. Cargo.lock names the workspace's own
# versions too, and is brought along offline; where that cannot be done here,
# the next build does it.
[positional-arguments]
_set-version version:
    #!/usr/bin/env bash
    set -euo pipefail
    toml="{{server_dir}}/Cargo.toml"; toml="${toml#./}"
    [ -f "$toml" ] || exit 0
    t=$(mktemp)
    V="$1" awk '
      NR == FNR { if ($0 ~ /^[ \t]*\[/) { s = $0; gsub(/[ \t]/, "", s) }
                  if (s == "[workspace.package]" && $0 ~ /^[ \t]*version[ \t]*=/) ws = 1
                  next }
      /^[ \t]*\[/ { s = $0; gsub(/[ \t]/, "", s) }
      !done && ((ws && s == "[workspace.package]") || (!ws && s == "[package]")) && /^[ \t]*version[ \t]*=/ {
        sub(/"[^"]*"/, "\"" ENVIRON["V"] "\""); done = 1 }
      { print }' "$toml" "$toml" > "$t"
    cat "$t" > "$toml"; rm -f "$t"
    if command -v cargo >/dev/null 2>&1 && [ -f "{{server_dir}}/Cargo.lock" ]; then
      ( cd {{server_dir}} && cargo update --workspace --offline --quiet ) >/dev/null 2>&1 \
        || echo "Cargo.lock takes the new version at the next build."
    fi

# ──────────────────────────── web ────────────────────────────

# Web client in watch mode (Vite)
[group('web')]
web:
    cd {{web_dir}} && npm run dev

# End-to-end tests through the browser (Playwright)
#
# The server it starts listens on XLARGE_E2E_PORT, 3001 by default. Set it when
# something else on this machine already has that port: Playwright is told to
# reuse a server that is already listening, so a port held by anything else
# hands the tests that instead of this product, and every one of them fails
# with "element not found" — which reads like a broken client and is not.
#   XLARGE_E2E_PORT=3011 just e2e
[group('web')]
[doc("The Playwright walks; XLARGE_E2E_PORT sets the port, 3001 by default")]
e2e:
    #!/usr/bin/env bash
    set -uo pipefail
    port="${XLARGE_E2E_PORT:-3001}"
    # Anything at all, this product or not: the tests start their own server
    # from this working tree and will not borrow one. A container from
    # `just rehearse docker` answered /health with `ok` on this port and the
    # tests spent a night measuring an older build.
    if lsof -ti ":$port" >/dev/null 2>&1; then
      echo "Something is already listening on $port."
      echo "  $(lsof -ti ":$port" | head -1 | xargs -I{} ps -o command= -p {} 2>/dev/null | cut -c1-80)"
      echo "Run the tests somewhere else: XLARGE_E2E_PORT=3011 just e2e"
      exit 1
    fi
    cd {{web_dir}} && XLARGE_E2E_PORT="$port" XLARGE_GUARD=testing {{nice}} npx playwright test

# The bubble with the server setting off, and on a server with no company door
# (spec 036). Not part of `just e2e`: that server starts with the helper on and
# a company door, so these walks would be measuring the wrong one. One after
# the other, so the two builds do not share the compiler.
[group('web')]
[doc("The help bubble's walks with the helper off and with no company door (spec 036)")]
helper-walks:
    #!/usr/bin/env bash
    set -euo pipefail
    for busy in 30236 1422 30237 1423; do
      if lsof -ti ":$busy" >/dev/null 2>&1; then
        echo "Something is already listening on $busy."
        echo "  $(lsof -ti ":$busy" | head -1 | xargs -I{} ps -o command= -p {} 2>/dev/null | cut -c1-80)"
        echo "Stop it, then run just helper-walks again."
        exit 1
      fi
    done
    cd {{web_dir}}
    XLARGE_GUARD=testing {{nice}} npx playwright test -c playwright.helper-off.config.ts --reporter=line
    XLARGE_GUARD=testing {{nice}} npx playwright test -c playwright.helper-no-team.config.ts --reporter=line

# The qualified-signature screen (spec 159), against the fake card and the
# fake timestamp servers. Not part of `just e2e`: that starts the community
# binary, which has no qualified signature. Ports are this walk's own.
[group('web')]
[doc("The qualified-signature walk, against a fake card and fake timestamp servers (spec 159)")]
sign-walk:
    #!/usr/bin/env bash
    set -euo pipefail
    for busy in 30159 1421 9376 9471 9472; do
      if lsof -ti ":$busy" >/dev/null 2>&1; then
        echo "Something is already listening on $busy."
        echo "  $(lsof -ti ":$busy" | head -1 | xargs -I{} ps -o command= -p {} 2>/dev/null | cut -c1-80)"
        echo "Stop it, then run just sign-walk again."
        exit 1
      fi
    done
    cd {{web_dir}} && XLARGE_GUARD=testing {{nice}} npx playwright test -c playwright.sign.config.ts --reporter=line

# Not part of `just e2e`, whose development server sends no policy: the client
# built for release and served by the binary, as the image serves it, with the
# site's editor, chat and live stream, sign-in, single sign-on and passkeys.
# Every page under the door's content policy.
[group('web')]
csp-walk:
    #!/usr/bin/env bash
    set -euo pipefail
    for busy in 18141 18142 18143 30206; do
      if lsof -ti ":$busy" >/dev/null 2>&1; then
        echo "Something is already listening on $busy."
        echo "  $(lsof -ti ":$busy" | head -1 | xargs -I{} ps -o command= -p {} 2>/dev/null | cut -c1-80)"
        echo "Stop it, then run just csp-walk again."
        exit 1
      fi
    done
    cd {{web_dir}}
    npm run build >/dev/null
    env -u XLARGE_DB_USER -u XLARGE_DB_PASS \
      XLARGE_E2E_PORT=18141 XLARGE_E2E_MODEL_PORT=18142 XLARGE_E2E_COMPANY_PORT=18143 \
      XLARGE_E2E_WEB="$PWD/dist" XLARGE_GUARD=testing {{nice}} \
      npx playwright test --project walks --reporter=line csp.spec.ts sign-in.spec.ts single-sign-on.spec.ts \
      web-editor.spec.ts web-livechat.spec.ts web-event-tickets.spec.ts
    env -u XLARGE_DB_USER -u XLARGE_DB_PASS XLARGE_E2E_WEB="$PWD/dist" XLARGE_GUARD=testing {{nice}} \
      npx playwright test -c playwright.passkey.config.ts --reporter=line

# The surface sweep on its own (spec 145): every menu entry and the first row
# of every list, at a laptop's size and a phone's. `just e2e` runs it after
# the other walks; this starts a fresh server and skips those walks.
[group('web')]
[doc("The surface sweep alone: every menu entry and list, at a laptop's and a phone's size (spec 145)")]
sweep:
    #!/usr/bin/env bash
    set -uo pipefail
    port="${XLARGE_E2E_PORT:-3001}"
    # The same port the suite uses. A server already there is not this run's.
    if lsof -ti ":$port" >/dev/null 2>&1; then
      echo "Something is already listening on $port."
      echo "  $(lsof -ti ":$port" | head -1 | xargs -I{} ps -o command= -p {} 2>/dev/null | cut -c1-80)"
      echo "Run the sweep somewhere else: XLARGE_E2E_PORT=3011 just sweep"
      exit 1
    fi
    cd {{web_dir}} && XLARGE_E2E_PORT="$port" XLARGE_GUARD=testing {{nice}} npx playwright test --project=sweep --no-deps

# The sweep on the tier's or a vertical's build runs in that repository,
# against its own server (spec 207, docs/editions.md).

# Pictures of the screens, light and dark (spec 007): just screenshots before · just screenshots before overhaul (spec 213's five core screens only)
#
# A second word names one walk in screens/ (its file name without .spec.ts),
# and only that walk runs.
#
# With no walk named, the core's walks run: look and overhaul. The
# laboratory's day went to xlarge-lims (spec 213, 1D.3), and pin-compare is
# run by name only.
#
# The product on an in-memory database, given a day's records with the names
# a Turkish business would use, and photographed at a laptop's size. They land in
# target/screenshots/<label>/, which git ignores: they are for putting two sets
# side by side, not for keeping.
[group('web')]
[positional-arguments]
[doc("Pictures of the screens, light and dark, in target/screenshots/<label>/ (spec 007)")]
screenshots label="now" walk="":
    #!/usr/bin/env bash
    set -euo pipefail
    label="${1:-now}"
    case "$label" in
      *[!a-z0-9-]*|"") echo "A label of small letters, digits and dashes: just screenshots before"; exit 1 ;;
    esac
    walk="${2:-}"
    case "$walk" in
      *[!a-z0-9-]*) echo "A walk is a file name in screens/ without .spec.ts: just screenshots before overhaul"; exit 1 ;;
    esac
    port="${XLARGE_E2E_PORT:-3011}"
    for busy in "$port" 1420; do
      if lsof -ti ":$busy" >/dev/null 2>&1; then
        echo "Something is already listening on $busy. Stop it, or: XLARGE_E2E_PORT=3012 just screenshots $label"
        exit 1
      fi
    done
    if [ -n "$walk" ]; then walks=("$walk.spec.ts"); else walks=(look.spec.ts overhaul.spec.ts); fi
    out="$PWD/target/screenshots/$label"
    mkdir -p "$out"
    cd {{web_dir}} && XLARGE_E2E_PORT="$port" XLARGE_SHOTS_DIR="$out" XLARGE_GUARD=testing \
      {{nice}} npx playwright test -c playwright.screens.config.ts --reporter=line "${walks[@]}"
    echo "Saved in target/screenshots/$label/"

# ────────────────────────── schema ───────────────────────────

# Apply every module's schema.surql to the dev tenant, idempotently (make it first: just tenant create --tenant dev --name Dev --owner you@example.com)
[group('db')]
schema:
    scripts/dev-env.sh cargo run --bin xlarge-server -- admin schema apply --tenant dev

# Tenant administration: just tenant create --tenant acme --name "Acme Kimya"
# Verbs: create · list · state · export · import · delete
[group('db')]
tenant *args:
    scripts/dev-env.sh cargo run --quiet --bin xlarge-server -- admin tenant {{args}}

# People: just user list --tenant dev · invite · role · password · code · revoke
[group('db')]
user *args:
    scripts/dev-env.sh cargo run --quiet --bin xlarge-server -- admin user {{args}}

# Take a copy of a workspace, rows and files in one file: just backup dev
[group('db')]
backup tenant out="":
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/dev-env.sh
    out="{{out}}"
    if [ -z "$out" ]; then out="./backups/{{tenant}}-$(date +%F).xlarge"; fi
    mkdir -p "$(dirname "$out")"
    cargo run --quiet --bin xlarge-server -- admin tenant export --tenant {{tenant}} --out "$out"
    echo "Keep this somewhere that is not this machine. It holds everything that workspace has."

# Put a copy back under a new name: just restore acme_copy ./backups/dev.xlarge
[group('db')]
restore tenant file:
    scripts/dev-env.sh cargo run --quiet --bin xlarge-server -- admin tenant import --tenant {{tenant}} --file {{file}}
    scripts/dev-env.sh cargo run --quiet --bin xlarge-server -- admin user list --tenant {{tenant}}
    scripts/dev-env.sh cargo run --quiet --bin xlarge-server -- admin audit --tenant {{tenant}}

# A session for an agent acting for one person, printed once, for .mcp.json:
#   just agent-token dev ahmet@example.com
[group('db')]
[doc("Print a session for an agent acting for one person, for .mcp.json")]
agent-token tenant email:
    @scripts/dev-env.sh cargo run --quiet --bin xlarge-server -- admin user agent-token --tenant {{tenant}} --email {{email}}

# Try an agent on your own machine (spec 036): a business with a day's work in it, the demo's front-door kind, on a database that stays, and what Claude Desktop or Claude Code needs to reach it. `just try-mcp stop` stops its database
[group('agents')]
try-mcp what="start":
    #!/usr/bin/env bash
    set -euo pipefail
    # Everything of the trial lives here, outside the repository: its database,
    # the database's password (in a file, never in a setting), the binary the
    # agent runs (a copy, so building the project does not swap it under a
    # running agent) and the agent's token.
    dir="$HOME/.xlarge-try"
    port=18017
    endpoint="ws://127.0.0.1:$port"
    stop() {
      if [ -f "$dir/surreal.pid" ] && kill -0 "$(cat "$dir/surreal.pid")" 2>/dev/null; then
        kill "$(cat "$dir/surreal.pid")"
        echo "The trial's database is stopped. Its data is kept in $dir/db."
      else
        echo "The trial's database was not running."
      fi
      rm -f "$dir/surreal.pid"
    }
    case "{{what}}" in
      stop) stop; exit 0 ;;
      start) ;;
      *) echo "just try-mcp, or just try-mcp stop"; exit 1 ;;
    esac
    mkdir -p "$dir/files"
    chmod 700 "$dir"
    if [ ! -s "$dir/db_password" ]; then
      (umask 077; openssl rand -hex 24 > "$dir/db_password")
    fi
    {{nice}} cargo build --quiet --bin xlarge-server
    cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/xlarge-server" "$dir/xlarge-server"
    if ! curl -sf "http://127.0.0.1:$port/health" >/dev/null 2>&1; then
      # No page has any business with this database: see `just db`.
      nohup surreal start --bind "127.0.0.1:$port" --user root --pass "$(cat "$dir/db_password")" \
        "surrealkv://$dir/db" --allow-origin "http://127.0.0.1:$port" >"$dir/surreal.log" 2>&1 &
      echo $! > "$dir/surreal.pid"
      for _ in $(seq 1 50); do
        curl -sf "http://127.0.0.1:$port/health" >/dev/null 2>&1 && break
        sleep 0.2
      done
    fi
    export XLARGE_DB="$endpoint" XLARGE_DB_USER=root XLARGE_DB_PASS_FILE="$dir/db_password" XLARGE_FILES="$dir/files"
    "$dir/xlarge-server" admin demo-workspace --tenant demo --owner owner@xlarge.local > "$dir/token" 2>"$dir/made.log" \
      || { cat "$dir/made.log"; exit 1; }
    chmod 600 "$dir/token"
    python3 - "$dir" "$endpoint" <<'PY'
    import json, sys
    folder, endpoint = sys.argv[1], sys.argv[2]
    server = {
        "command": f"{folder}/xlarge-server",
        "args": ["--db", endpoint, "mcp", "--tenant", "demo"],
        "env": {
            "XLARGE_DB_USER": "root",
            "XLARGE_DB_PASS_FILE": f"{folder}/db_password",
            "XLARGE_FILES": f"{folder}/files",
            "XLARGE_TOKEN": open(f"{folder}/token").read().strip(),
        },
    }
    with open(f"{folder}/claude_desktop_config.json", "w") as out:
        json.dump({"mcpServers": {"xl-demo": server}}, out, indent=2)
    with open(f"{folder}/claude-code.json", "w") as out:
        json.dump({"type": "stdio", **server}, out)
    PY
    chmod 600 "$dir/claude_desktop_config.json" "$dir/claude-code.json"
    echo "A demo workspace is ready, and its database runs at $endpoint."
    echo "Claude Desktop: put the server in $dir/claude_desktop_config.json into its settings."
    echo "Claude Code:    claude mcp add-json --scope user xl-demo \"\$(cat $dir/claude-code.json)\""
    echo "Stop it with: just try-mcp stop"

# Open a SurrealQL shell against the dev tenant
[group('db')]
sql:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/dev-env.sh
    # The user and password travel in the environment, not on the command line,
    # where any process on this machine can read them.
    SURREAL_USER="${XLARGE_DB_USER:-}" SURREAL_PASS="${XLARGE_DB_PASS:-}" \
      "$(scripts/surreal-pinned.sh)" sql --endpoint "${XLARGE_DB:-ws://127.0.0.1:8001}" \
      --ns "${XLARGE_NS:-yerly}" --db t_dev --pretty

# The dev database: the SurrealDB pinned in docs/upstream.toml on 127.0.0.1:8001, its rows in ~/.xlarge-dev, its password drawn the first time and kept in .env, which just dev, tenant, user, sql and the rest read. `just db stop` stops it
[group('db')]
db what="start":
    #!/usr/bin/env bash
    set -euo pipefail
    # 127.0.0.1 does not keep a web page out. Any page open in a browser on this
    # machine can open ws://127.0.0.1:8001/rpc, SurrealDB does not check where a
    # WebSocket comes from, and a password anybody knows signs the page in. So
    # the password is drawn here, once, and kept in .env, which git ignores.
    # --allow-origin names the database's own address, where no page is
    # served: nothing reads this
    # database from a browser, since the server reaches it from Rust, which
    # sends no origin. It takes several values, so it goes after the store.
    dir="$HOME/.xlarge-dev"
    umask 077
    [ -f .env ] || cp .env.example .env
    chmod 600 .env
    # Where .env says the dev database is: 8001 unless it says otherwise, since
    # 8000 is SurrealDB's default port, which other projects on the machine use.
    grep -q '^XLARGE_DB=' .env || printf 'XLARGE_DB=ws://127.0.0.1:8001\n' >>.env
    db="$(sed -n 's/^XLARGE_DB=//p' .env | tail -1)"
    case "$db" in
      ws://127.0.0.1:[0-9]*) port="${db##*:}" ;;
      *) echo "XLARGE_DB in .env is $db. just db starts a database only at ws://127.0.0.1:<port>." >&2; exit 1 ;;
    esac
    running() { [ -f "$dir/surreal.pid" ] && kill -0 "$(cat "$dir/surreal.pid")" 2>/dev/null; }
    case "{{what}}" in
      stop)
        if running; then kill "$(cat "$dir/surreal.pid")"; echo "The dev database is stopped. Its rows are kept in $dir/db."
        else echo "The dev database was not running."; fi
        rm -f "$dir/surreal.pid"
        exit 0 ;;
      start) ;;
      *) echo "just db, or just db stop"; exit 1 ;;
    esac
    if running; then echo "The dev database is already running at $db."; exit 0; fi
    if curl -sf "http://127.0.0.1:$port/health" >/dev/null 2>&1; then
      echo "Something else is answering on $port. Stop it, or name another port in .env's XLARGE_DB: the dev database does not share one." >&2
      exit 1
    fi
    if ! grep -q '^XLARGE_DB_PASS=.' .env; then
      if [ -d "$dir/db" ]; then
        echo "$dir/db was made with a password .env no longer holds. Move that folder away and run this again for a new one." >&2
        exit 1
      fi
      { grep -v -e '^XLARGE_DB_USER=' -e '^XLARGE_DB_PASS=' .env || true
        printf 'XLARGE_DB_USER=root\nXLARGE_DB_PASS=%s\n' "$(openssl rand -hex 24)"; } >.env.new
      mv .env.new .env
      echo "A new password for the dev database is in .env."
    fi
    user="$(sed -n 's/^XLARGE_DB_USER=//p' .env | tail -1)"
    pass="$(sed -n 's/^XLARGE_DB_PASS=//p' .env | tail -1)"
    mkdir -p "$dir"
    SURREAL_USER="${user:-root}" SURREAL_PASS="$pass" nohup "$(scripts/surreal-pinned.sh)" start \
      --bind "127.0.0.1:$port" "surrealkv://$dir/db" --allow-origin "http://127.0.0.1:$port" \
      >"$dir/surreal.log" 2>&1 &
    echo $! >"$dir/surreal.pid"
    for _ in $(seq 1 50); do
      curl -sf "http://127.0.0.1:$port/health" >/dev/null 2>&1 && break
      sleep 0.2
    done
    curl -sf "http://127.0.0.1:$port/health" >/dev/null 2>&1 || { tail -5 "$dir/surreal.log"; exit 1; }
    echo "The dev database runs at $db. Next: just tenant create --tenant dev --name Dev --owner you@example.com --vertical workshop, then just dev."
    echo "Stop it with: just db stop"

# ────────────────────────── modules ──────────────────────────

# Write the API document this build serves to docs/api/openapi.json, for review
[group('rust')]
api:
    XLARGE_WRITE_API=1 scripts/test-nonempty.sh -p xlarge-server --lib the_committed_api_description_matches_a_fresh_build --quiet

# Scaffold or check a module: just module new samples · just module check stock
[group('modules')]
module action key="":
    #!/usr/bin/env bash
    set -euo pipefail
    if [ "{{action}}" = "check" ]; then
      # What the module contract asks, read by a machine: every rule of
      # docs/invariants.md that names this module's tables is held, deferred
      # with a phase, or refused with a reason — and every rule it claims to
      # hold has a test that tries to break it. With no key, every module, the
      # platform and the template fixture.
      #
      # --nocapture, because the split each module declares is the thing a
      # person reads: "stock: 30 held, 17 later, 1 refuted".
      #
      # And contract rule 10, which is global rather than per module: a name
      # defined twice, or a dependency missing, cannot be judged one module at
      # a time, so module_boundary reads every folder whatever the key.
      for group in invariants:: module_boundary::; do
        XLARGE_MODULE="{{key}}" scripts/test-nonempty.sh -p xlarge-platform --test it -- --nocapture --test-threads=1 "$group"
      done
      # And its menu entries: each in a group, with an icon the client draws
      # (spec 007). Read from every manifest, as the menu is.
      scripts/test-nonempty.sh -p xlarge-server --lib modules::tests::every_menu_entry_has_an_icon_the_client_draws -- --quiet
      # And a field's article id: one this build ships, or the check refuses
      # it (spec 153), the way an icon the client cannot draw is refused.
      scripts/test-nonempty.sh -p xlarge-server --lib modules::tests::every_named_article_is_one_this_build_ships -- --quiet
      exit 0
    fi
    if [ "{{action}}" != "new" ]; then echo "Usage: just module new <key>  |  just module check [<key>]"; exit 1; fi
    if [ -z "{{key}}" ]; then echo "Give the module a key, e.g. just module new samples"; exit 1; fi
    src=src/modules/_template
    dst=src/modules/{{key}}
    if [ ! -d "$src" ]; then echo "Missing $src — phase 0 creates it"; exit 1; fi
    if [ -d "$dst" ]; then echo "Exists  $dst"; exit 0; fi
    cp -R "$src" "$dst"
    # perl, not sed: `sed -i ''` is the macOS form and `sed -i` the GNU one, and
    # CI runs on Linux while this is usually typed on a Mac.
    grep -rl '__KEY__' "$dst" | xargs perl -pi -e 's/__KEY__/{{key}}/g'
    echo "Created $dst"
    # The template is excluded from the workspace, so nothing compiles it and a
    # mistake in it reaches every module made from it. This is where that is
    # found: the scaffold is a real workspace member the moment the folder
    # exists, so it can be compiled straight away. `just module new uom` shipped
    # a handler taking the wrong type for a whole phase because nobody did this.
    echo "Checking that what it produced compiles, and that its rules hold..."
    if ! cargo check -p "xlarge-module-{{key}}" --quiet 2>&1 | tail -20; then
      echo "  FAIL    the template produced something that does not compile."
      echo "          That is a bug in src/modules/_template, not in your module:"
      echo "          fix it there, then delete $dst and run this again."
      exit 1
    fi
    echo "  ok      it compiles"
    # And its tests pass. The template ships the shape of a module — create,
    # get, list, update, archive, restore, the version handshake and the field
    # a caller did not mention — and the tests are what say that shape is real.
    # Compiling proves the types line up; running proves the rules do.
    if ! scripts/test-nonempty.sh -p "xlarge-module-{{key}}" --quiet 2>&1 | tail -20; then
      echo "  FAIL    the template produced tests that do not pass."
      echo "          That is a bug in src/modules/_template, not in your module."
      exit 1
    fi
    echo "  ok      its rules hold"
    # And what it owes the invariant ledger, by the command a contributor runs.
    # A module from the template failed this on the first day the CI job for it
    # existed — the template stored a number its manifest did not declare — and
    # nothing up to here would have said so: the tests above are the module's
    # own, and this one is the platform's.
    #
    # The template's own tests passed above, so a failure here is almost always
    # the key rather than the template: a key the previous system had a table
    # for owes that table's rules from the first minute (contract rule 12), and
    # an empty legacy_tables is refused. Dry run 2 (spec 087) was told it was a
    # bug in the template and stopped before reading the steps below.
    contract=ok
    if ! XLARGE_MODULE="{{key}}" scripts/test-nonempty.sh -p xlarge-platform --test it --quiet -- invariants:: module_boundary:: 2>&1 | tail -20; then
      contract=owed
      echo "  OWED    the contract check wants something of this key (above)."
      echo "          Most often the previous system had a table of this name:"
      echo "          name it in module.toml's legacy_tables, take its row out of"
      echo "          docs/invariants-parked.md, and account for its rules"
      echo "          (docs/module-contract.md rule 12). Then: just module check {{key}}"
    else
      echo "  ok      it satisfies the contract"
    fi
    echo
    echo "Next, in this order (CONTRIBUTING.md, \"Adding a module\", says why each):"
    echo "  1. add it to the build — two lines, both named in docs/module-contract.md:"
    echo "       src/apps/server/Cargo.toml     xlarge-module-{{key}} = { path = \"../../modules/{{key}}\" }"
    echo "       src/apps/server/src/modules.rs modules_in_this_build!(… , xlarge_module_{{key}})"
    echo "  2. fill in module.toml, schema.surql, the words and the help article"
    echo "  3. where it is offered: the kinds and bundles of src/verticals/presets, and off"
    echo "     src/verticals/presets/coming.toml with its three workspace.coming.{{key}}"
    echo "     words, if it was waiting there"
    echo "  4. its list in every_list_action_hands_out_a_page_and_a_way_to_the_next"
    echo "     (src/apps/server/src/screen_walks/list_actions.rs), which needs two rows of every list"
    echo "  5. just api, then just check && just test && just module check {{key}}"
    echo
    echo "Step 1 first, and not for tidiness: until the module is in the build,"
    echo "opening_a_module_costs_two_lines_and_no_more reads src/modules from"
    echo "disk, finds a folder nothing names, and just test fails — which this"
    echo "message used to send people into."
    [ "$contract" = ok ] || exit 1

# Compare docs/standards.toml with the saved pages (spec 161). A difference, or a page that cannot be read, opens one review and moves no pin. No network, and not a workspace job.
[group('rust')]
standards:
    cargo run --quiet --offline -p xlarge-standards -- --pins docs/standards.toml --pages docs/standards/pages --reviews docs/standards/reviews --day $(date -u +%Y-%m-%d)

# ──────────────────────── freshness ──────────────────────────

# Which crates are behind. Needs cargo-outdated once: cargo install cargo-outdated
[group('rust')]
outdated:
    #!/usr/bin/env bash
    set -uo pipefail
    if ! cargo outdated --version >/dev/null 2>&1; then
      echo "cargo-outdated missing -> cargo install cargo-outdated"; exit 1
    fi
    cargo outdated --root-deps-only

# The root entries this project's language and shape need there, so `just doctor`
# does not report them as strays. Cargo requires its three at the workspace root;
# `deploy/` is what someone running this on their own machine reads first, and
# `scripts/` holds the rehearsals and the pre-commit hook's English check, neither
# of which belongs to one part under src/.
_root-allow:
    @echo "Cargo.toml Cargo.lock rust-toolchain.toml deploy scripts changes"

# What this stack needs on the machine, for `just doctor`: the command, then
# where to get it. Not the backbone's five; a person who lacks one of these is
# missing a language, and `setup.sh` has never installed one.
_stack-doctor:
    @echo "cargo    https://rustup.rs"
    @echo "npm      https://nodejs.org (the web client and its browser tests)"
    @echo "surreal  https://surrealdb.com/install (the rehearsals run against a real server)"

# No physical side class in the web client (spec 210, question 6).
#
# ms/me/ps/pe, start/end, border-s/e, rounded-s/e and text-start/end follow
# the page direction; ml/mr/pl/pr, left/right, border-l/r and text-left/right
# do not, so an Arabic screen would keep its text and its boxes on the wrong
# side. A class that must stay physical says `physical-on-purpose: <why>` on
# the line above and is left alone.
_sides:
    #!/usr/bin/env bash
    set -uo pipefail
    cd {{web_dir}}
    sides='(^|[^A-Za-z0-9_-])(-?(ml|mr|pl|pr|left|right)-([0-9]+([.][0-9]+)?(/[0-9]+)?|auto|full|px|\[[^]]*\])|(text-(left|right)|border-[lr]|rounded-(l|r|tl|tr|bl|br)|space-x-|divide-x-|float-(left|right)|origin-(left|right)|bg-(left|right)|scroll-(ml|mr|pl|pr))([^A-Za-z0-9-]|$))'
    found=$(grep -rnE "$sides" src --include="*.ts" --include="*.tsx" || true)
    refused=()
    while IFS=: read -r file line text; do
      [ -n "${file:-}" ] || continue
      above=""
      if [ "$line" -gt 1 ]; then above=$(sed -n "$((line - 1))p" "$file"); fi
      case "$above" in
        *physical-on-purpose:*) continue ;;
      esac
      refused+=("$file:$line:$text")
    done <<< "$found"
    if [ "${#refused[@]}" -gt 0 ]; then
      echo "A physical side class in the web client. Use a logical one (ms-2, pe-3, start-0, border-e, text-start) or add a line above: physical-on-purpose: <why>"
      printf "%s\n" "${refused[@]}"
      exit 1
    fi

# The short set of browser walks every pull request runs (tagged @path in
# src/apps/web/tests, and run by ci.yml's browser-path job). The same server
# settings as just e2e, and the stack a debug test future needs: the Rust
# recipes set RUST_MIN_STACK too, and without it a sign-in overflows the
# server's worker.
[group('web')]
[doc("The short browser walks every pull request runs (tagged @path)")]
e2e-path grep="@path":
    #!/usr/bin/env bash
    set -uo pipefail
    port="${XLARGE_E2E_PORT:-3001}"
    if lsof -ti ":$port" >/dev/null 2>&1; then
      echo "Something is already listening on $port."
      echo "  $(lsof -ti ":$port" | head -1 | xargs -I{} ps -o command= -p {} 2>/dev/null | cut -c1-80)"
      echo "Run the tests somewhere else: XLARGE_E2E_PORT=3011 just e2e-path"
      exit 1
    fi
    cd {{web_dir}} && RUST_MIN_STACK=16777216 XLARGE_E2E_PORT="$port" XLARGE_GUARD=testing {{nice}} npx playwright test --grep {{quote(grep)}}

# ─────────────────────────── phone ───────────────────────────

# The phone app needs nsh 0.11.1 on the machine and the a2ui-nsh renderer at the
# commit in src/apps/phone/a2ui-nsh.rev. CI installs nsh, fetches the renderer,
# and runs phone-lint, phone-check and phone-test on every change to the app; the other
# recipes are run by whoever changes it. Only phone-safe and phone-on-disk need
# a simulator or an emulator, and neither starts or stops one.

# Fetch the phone app's A2UI renderer at its pinned commit into target/a2ui-nsh; give a local clone of a2ui-nsh to fetch from it instead of from GitHub
[group('phone')]
phone-deps source="":
    {{phone_dir}}/fetch-renderer.sh {{source}}

# Write the phone app's nsh.json files again, after a change to a build's settings or to design/safir/tokens.json
[group('phone')]
phone-builds:
    node {{phone_dir}}/builds.mjs --write

# Type-check both builds of the phone app, Yerly XL and Yerly+, and its two test apps
[group('phone')]
phone-check: phone-deps
    node {{phone_dir}}/builds.mjs
    nsh check {{phone_dir}}/xl
    nsh check {{phone_dir}}/plus
    nsh check {{phone_dir}}/tests
    nsh check {{phone_dir}}/live

# Its lock and its workspace are its own, and so are its three faces: the one
# for the tests builds anywhere; the Keychain's on a Mac, whose build scripts
# need Apple's compiler; the Keystore's where ANDROID_NDK_HOME names an NDK
# (measured on 28.2). A face that was not looked at is said.
#
# Rustfmt and clippy over the phone app's own Rust crate, for this machine, for iOS on a Mac, and for Android with an NDK
[group('phone')]
phone-lint:
    #!/usr/bin/env bash
    set -euo pipefail
    crate={{phone_dir}}/safe/Cargo.toml
    cargo fmt --manifest-path "$crate" --check
    {{nice}} cargo clippy --locked --manifest-path "$crate" --all-targets -- -D warnings
    has() { rustup target list --installed | grep -qx "$1"; }
    if [ "$(uname)" = Darwin ] && has aarch64-apple-ios-sim; then
      {{nice}} cargo clippy --locked --manifest-path "$crate" --target aarch64-apple-ios-sim -- -D warnings
    else
      echo "not linted here: the iOS half of $crate (needs a Mac and rustup target add aarch64-apple-ios-sim)"
    fi
    llvm=$(echo "${ANDROID_NDK_HOME:-/none}"/toolchains/llvm/prebuilt/*)
    if [ -d "$llvm/sysroot" ] && has aarch64-linux-android; then
      export CC_aarch64_linux_android="$llvm/bin/aarch64-linux-android28-clang"
      export CXX_aarch64_linux_android="$CC_aarch64_linux_android++"
      export AR_aarch64_linux_android="$llvm/bin/llvm-ar"
      export BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android="--sysroot=$llvm/sysroot"
      {{nice}} cargo clippy --locked --manifest-path "$crate" --target aarch64-linux-android -- -D warnings
    else
      echo "not linted here: the Android half of $crate (needs ANDROID_NDK_HOME and rustup target add aarch64-linux-android)"
    fi

# The phone app's headless tests, or those of one file: just phone-test list.test.tsx. All of them start with its Rust crate's own
[group('phone')]
phone-test file="": phone-deps
    {{ if file == "" { nice + " cargo test --locked --manifest-path " + phone_dir + "/safe/Cargo.toml" } else { "" } }}
    {{nice}} nsh test {{phone_dir}}/tests/{{file}}

# The phone app's session token in the phone's own safe, on a simulator or an emulator that runs: just phone-safe ios <UDID>, just phone-safe android <serial>
[group('phone')]
phone-safe target device: phone-deps
    nsh test {{phone_dir}}/live/safe.test.tsx --target {{target}} --device {{device}}

# The icon is another one here: the build's own is 512 pixels wide, which Apple's
# tool does not take.
#
# Package Yerly XL for the iOS simulator and look, on one that runs, at what it leaves on the phone: its files, its Keychain item, its log, and a second installation
[group('phone')]
phone-on-disk udid: phone-deps
    nsh package {{phone_dir}}/xl --target ios-simulator -o target/phone-on-disk --icon src/apps/web/public/favicon.svg
    node {{phone_dir}}/live/on-disk.mjs "target/phone-on-disk/Yerly XL.app" {{udid}}

# Walk the phone app, headless, against a real server started here on an in-memory database: key and certificate check, sign-in, the list, its pages, a record, a second step. --capture writes the tests' fixtures again
[group('phone')]
phone-walk customers="450" *flags: phone-deps
    {{nice}} cargo build --locked -p xlarge-server --bin xlarge-server
    node {{phone_dir}}/live/run.mjs target/debug/xlarge-server --customers {{customers}} {{flags}}
