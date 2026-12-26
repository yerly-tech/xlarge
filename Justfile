# This repo's own task runner.
#
# Language-specific recipes live in `stack.just`.

import? 'stack.just'


# ─────────────────────── this project ────────────────────────
# Add your recipes here.

# Recompute the table of every module schema_version and the sha256 of its
# schema.surql and extends.surql. A schema change must raise the module
# schema_version first; this recipe refuses the same change the test refuses.
# The test says the same when it fails: src/platform/tests/schema_versions.rs.
[group('modules')]
[doc("Recompute the table of every module's schema_version and schema sha256")]
schema-versions:
    cargo test -p xlarge-platform --test it -- --ignored --exact schema_versions::update_the_table

# Read the table against the files now, without writing it.
[group('modules')]
schema-versions-check:
    cargo test -p xlarge-platform --test it -- --exact schema_versions::every_schema_change_raises_its_module_s_schema_version

# Hold the e-invoice and e-despatch files the product issues to GİB's own XSD.
# The test writes them to target/gib with a placeholder for the signature and
# UBLExtensions, which the integrator adds. GİB's package is not in this
# repository: unpack UBL-TR 1.2.1 and give its xsdrt folder.
[group('modules')]
[doc("Check the issued e-invoice and e-despatch files with xmllint against GİB's XSD")]
gib-xsd xsdrt:
    env RUST_MIN_STACK=16777216 cargo test -p xlarge-module-edocument --test it gib::the_files
    xmllint --noout --nonet --schema {{quote(xsdrt / "maindoc/UBL-Invoice-2.1.xsd")}} target/gib/invoice-*.xml
    xmllint --noout --nonet --schema {{quote(xsdrt / "maindoc/UBL-DespatchAdvice-2.1.xsd")}} target/gib/despatch-*.xml

[group('release')]
[doc("Fold changes/ into the unreleased version of CHANGELOG.md")]
changelog-fold:
    bash scripts/changelog-fold.sh

# List every tracked line of a commit that names a private place: the vault,
# the references folder, the company's machines and registry, an account, a
# real person or address, a backbone trace, an internal audit or review letter
# or a private decision id (spec 209). Exits non-zero while one
# is outside docs/public-scan-allow.toml, and while a folder-wide entry needs
# review. The private terms file is required and must not be empty:
# XLARGE_PUBLIC_SCAN_TERMS=<file>, one "<kind> <term>" a line. Give the release
# tag after it is cut: just public-scan v0.1.0.
[group('release')]
[doc("List every tracked line of a commit that names a private place (spec 209)")]
public-scan revision="HEAD":
    cargo run --quiet -p xlarge-release --bin public-scan -- --rev {{quote(revision)}}

# Judge a revision's release keys (spec 234): the four in src/harbor/src/update.rs
# (Ed25519 and ML-DSA-87, each a current key and a standby) must be there and
# well formed, each standby a second key, and deploy/get/xlarge.pub and
# deploy/get/xlarge.mldsa.pub must hold the current ones. An empty or malformed
# key, a missing .pub or a different one is refused, so v0.1.0 cannot go public
# while verification is inert. Reads the commit, not the
# working tree.
[group('release')]
[doc("Check that a commit carries its four release keys and the get scripts' .pub files match")]
release-key-check revision="HEAD":
    cargo run --quiet -p xlarge-release --bin release-key-check -- --rev {{quote(revision)}}

# Every crate in the build against deny.toml: an allowed licence, or a named
# exception (the surrealdb crates' BUSL-1.1 among them). Our own crates are
# checked too, so one without `license.workspace = true` fails. CI runs the same
# command. cargo-deny is not a crate of this workspace: `cargo install
# cargo-deny --version 0.22.3 --locked` once (measured on 0.22.3).
#
# The phone app's own crate has a lock of its own, so it is a second question
# with the same allow list, whose exceptions for the server's crates are not
# expected there. Nothing is built for either.
[group('release')]
[doc("cargo deny check licenses: every crate's licence against deny.toml, the phone app's too")]
licences:
    cargo deny check licenses
    cargo deny --locked --manifest-path src/apps/phone/safe/Cargo.toml --config deny.toml check licenses -A license-exception-not-encountered -A license-not-encountered

# Every crate in the build against the RustSec advisory database, which
# cargo-deny fetches, so this needs the network. An advisory that does not
# reach this product is triaged in docs/advisories.toml, the source, and its id
# is repeated in deny.toml. CI runs the same command. The same cargo-deny as
# `just licences`. The phone app's crate is asked about by its own lock and its
# own list: what does not reach the server may reach a phone, and the other way
# round.
[group('release')]
[doc("cargo deny check advisories: every crate against the RustSec database, the phone app's too")]
advisories:
    cargo deny check advisories
    cargo deny --locked --manifest-path src/apps/phone/safe/Cargo.toml --config src/apps/phone/safe/deny.toml check advisories

# THIRD-PARTY-LICENSES.txt and SurrealDB-BUSL-1.1.txt in <out>: every crate the
# workspace ships (from Cargo.lock, through cargo metadata), the fonts compiled
# in, and the web client's production npm packages, read from
# src/apps/web/node_modules (npm ci there first). The image makes its own in
# deploy/Dockerfile, under /licenses.
[group('release')]
[doc("Write THIRD-PARTY-LICENSES.txt and SurrealDB-BUSL-1.1.txt into <out>")]
third-party-licences out="target/licences":
    scripts/third-party-licences.pl {{quote(out)}} src/apps/web --offline

# A release's licence files beside its artefacts (the folder `just release-sign`
# signs): LICENSE, NOTICE, THIRD-PARTY-LICENSES.txt and the full SurrealDB
# BUSL-1.1 text, which that licence asks to be displayed on every copy.
[group('release')]
[doc("Put LICENSE, NOTICE and the third-party licence files in a release's folder")]
release-licences tag folder=("target/release-artefacts/" + tag):
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p {{quote(folder)}}
    cp LICENSE NOTICE {{quote(folder)}}/
    scripts/third-party-licences.pl {{quote(folder)}} src/apps/web --offline

# Make one ML-DSA-87 release key pair (spec 234, design 6), by hand, offline,
# on the maintainer's machine: the PKCS#8 seed sealed with a password
# (AES-256-GCM, PBKDF2, as Harbor seals backup secrets) and the public key
# beside it. <out> is an offline medium, never a folder inside a repository,
# and a key already there is never written over. Run it for the current key
# and for the standby. The password is asked here, twice, without echo; it is
# not the Ed25519 key's password. The Ed25519 pair is minisign -G's.
[group('release')]
[doc("Make one ML-DSA-87 release key pair, sealed with a password, in <out> (spec 234)")]
release-keygen out:
    #!/usr/bin/env bash
    set -euo pipefail
    read -rsp "A password for the ML-DSA key (not the Ed25519 one): " first; echo >&2
    read -rsp "The same password again: " second; echo >&2
    printf '%s\n%s\n' "$first" "$second" \
      | cargo run --quiet -p xlarge-release --bin release-keygen -- --out {{quote(out)}}

# Sign a release's artefacts twice (spec 234), by hand, with <tag> checked
# out: minisign writes each <artefact>.sig with the Ed25519 secret (it asks for
# its own password), then each <artefact>.mldsa is written with the sealed
# ML-DSA-87 key, and both signatures of every artefact are checked against
# the keys this tree carries, as an update will check them. The artefacts are
# release.json, xlarge and xlarge.exe in <folder>, whichever are there.
[group('release')]
[doc("Sign a release's artefacts with Ed25519 (minisign) and ML-DSA-87, then check both (spec 234)")]
release-sign tag ed25519_secret mldsa_sealed folder=("target/release-artefacts/" + tag):
    #!/usr/bin/env bash
    set -euo pipefail
    if [ "$(git describe --tags --exact-match HEAD 2>/dev/null || true)" != {{quote(tag)}} ]; then
      echo "Check out {{tag}} first: the keys it carries are the ones the signatures are checked against." >&2
      exit 1
    fi
    command -v minisign >/dev/null 2>&1 || { echo "minisign is needed for the Ed25519 side." >&2; exit 1; }
    folder={{quote(folder)}}
    artefacts=()
    for name in release.json xlarge xlarge.exe; do
      if [ -f "$folder/$name" ]; then artefacts+=("$folder/$name"); fi
    done
    if [ ${#artefacts[@]} -eq 0 ]; then
      echo "There is no release.json, xlarge or xlarge.exe in $folder." >&2
      exit 1
    fi
    for artefact in "${artefacts[@]}"; do
      minisign -S -s {{quote(ed25519_secret)}} -m "$artefact" -x "$artefact.sig" \
        -t "xlarge {{tag}} $(basename "$artefact")"
    done
    read -rsp "The ML-DSA key's password: " password; echo >&2
    printf '%s\n' "$password" \
      | cargo run --quiet -p xlarge-release --bin release-sign -- --key {{quote(mldsa_sealed)}} "${artefacts[@]}"

# Print the reviewed digest of every allow entry that covers a line now, for
# pasting after a look. It never writes the allow list itself.
[group('release')]
[doc("Print the reviewed digest of every allow entry that covers a line now")]
public-scan-sums revision="HEAD":
    cargo run --quiet -p xlarge-release --bin public-scan -- --rev {{quote(revision)}} --print-sums

# The fresh-history copy (spec 209): the tree at <revision> (a tag, a branch or a commit id) without the private pages as one commit in <out>/repo, with a neutral author and, unless <message> is given, a message that names only a version tag, its link check, gitleaks over it, then a clone in <out>/clone that runs just contributor-check and just public-scan on the exported commit (it needs XLARGE_PUBLIC_SCAN_TERMS, as public-scan does). Never sends anything anywhere; <out> must be new or empty and outside this repository.
[group('release')]
fresh-history revision out message="":
    scripts/fresh-history.sh {{quote(revision)}} {{quote(out)}} {{quote(message)}}

# Nothing is built until every tool is there, and nothing outside this
# repository is needed, so it works in a clone on its own. The output of each
# step goes to target/contributor-check.log; a failing step shows its end.
# What a newcomer runs after a fresh clone (spec 209): the tools, each missing one with where to get it, then the build, the core's tests, lint and fmt
[group('contributor')]
contributor-check:
    #!/usr/bin/env bash
    set -uo pipefail
    echo "1/5 the tools"
    missing=0
    need() {
      if ! command -v "$1" >/dev/null 2>&1; then
        echo "  missing: $1, $2. $3"
        missing=$((missing + 1))
      fi
    }
    need git "to fetch and commit the code" "Install it from https://git-scm.com/downloads."
    need cargo "Rust's build tool" "Install Rust from https://rustup.rs; rust-toolchain.toml then picks the version."
    need cc "a C compiler, which some crates build with" "On macOS: xcode-select --install. On Debian or Ubuntu: sudo apt install build-essential."
    need node "Node.js 22.12 or newer, for the web client" "Install it from https://nodejs.org."
    need npm "Node's package manager, for the web client" "It comes with Node.js: https://nodejs.org."
    if command -v cargo >/dev/null 2>&1; then
      cargo fmt --version >/dev/null 2>&1 || { echo "  missing: rustfmt, Rust's formatter. Run: rustup component add rustfmt"; missing=$((missing + 1)); }
      cargo clippy --version >/dev/null 2>&1 || { echo "  missing: clippy, Rust's linter. Run: rustup component add clippy"; missing=$((missing + 1)); }
    fi
    if command -v node >/dev/null 2>&1; then
      # Major and minor: the locked web client (vite, @axe-core/playwright)
      # needs 22.12, and npm ci refuses an older 22.
      version=$(node --version | sed 's/^v//')
      major=${version%%.*}
      minor=${version#*.}
      minor=${minor%%.*}
      if [ "${major:-0}" -lt 22 ] 2>/dev/null || { [ "$major" -eq 22 ] && [ "${minor:-0}" -lt 12 ]; } 2>/dev/null; then
        echo "  too old: node $(node --version); the web client needs 22.12 or newer. Install it from https://nodejs.org."
        missing=$((missing + 1))
      fi
    fi
    if [ "$missing" -gt 0 ]; then
      echo "contributor check: $missing tool(s) missing. Install them, then run just contributor-check again."
      exit 1
    fi
    echo "  every tool is there: $(cargo --version), node $(node --version)"
    mkdir -p target
    log="target/contributor-check.log"
    : >"$log"
    step() {
      what="$1"
      shift
      if ! "$@" >>"$log" 2>&1; then
        tail -40 "$log"
        echo "contributor check: $what failed. All of it: $log"
        exit 1
      fi
    }
    echo "2/5 the build"
    step "the build" {{nice}} cargo build --locked --workspace
    echo "3/5 the core's tests"
    # The platform's web reactivity test runs the web client under Node.
    # Audit is a deliberate step, not part of every install: `npm audit` needs the
    # advisory service, and an offline install must not fail on a lookup. `just
    # audit-web` and CI run it; docs/advisories.toml holds the triage rows.
    step "npm ci in {{web_dir}}" bash -c "cd {{web_dir}} && npm ci --no-audit --no-fund --silent"
    step "the tests" env RUST_MIN_STACK=16777216 {{nice}} cargo test --locked --workspace --no-fail-fast
    # The vertical built outside the workspace (spec 207 step 2.3), as just test runs it.
    step "the outside vertical's tests" env RUST_MIN_STACK=16777216 {{nice}} cargo test --locked --manifest-path fixtures/outside-vertical/Cargo.toml --target-dir target
    read -r passed failed <<< "$(awk '/^test result:/ { p += $4; f += $6 } END { print p + 0, f + 0 }' "$log")"
    echo "  $passed tests passed, $failed failed"
    echo "4/5 lint"
    # The same recipe just check and just lint run, so the three agree.
    step "clippy" just clippy
    step "the web client's types" bash -c "cd {{web_dir}} && ./node_modules/.bin/tsc --noEmit -p ."
    step "the web client's colours" just _colours
    step "the web client's sides" just _sides
    echo "5/5 fmt"
    step "rustfmt" cargo fmt --all --check
    step "rustfmt on fixtures/mounted-product" cargo fmt --manifest-path fixtures/mounted-product/Cargo.toml --check
    step "rustfmt on fixtures/outside-vertical" cargo fmt --manifest-path fixtures/outside-vertical/Cargo.toml --check
    step "rustfmt on the phone app's crate" cargo fmt --manifest-path src/apps/phone/safe/Cargo.toml --check
    echo "contributor check passed: the build, $passed tests, clippy and rustfmt are clean."

# The web client dependencies against the npm advisory service. Kept apart
# from npm ci, which says --no-audit so an offline install does not fail on a
# lookup; docs/advisories.toml holds the triage rows. CI runs the same command
# on a release tag.
[group('check')]
[doc("Check the web client's shipped dependencies against the npm advisory service")]
audit-web:
    cd {{web_dir}} && npm audit --omit=dev --audit-level=high
