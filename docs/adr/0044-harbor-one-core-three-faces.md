---
status: accepted
date: 2026-10-24
---

# 0044 — The installer: one core, three faces, and a signed release

## Context

Spec 147 gives the community edition an installer and a console a person can
run from a terminal: check the machine, install Yerly XL with Docker, put TLS
in front, show status and logs, take backups, update from a signed release. It
is a second binary in this repository, built and versioned with the product
(CalVer, same tag).

The person installing may be an IT administrator, anybody who can use a
computer, or an AI agent. Those are three different readers of the same
actions, and the previous system's lesson is that a rule
written once and copied into three places drifts. So the actions live in one
crate, and the terminal UI, the command line and the MCP server are three
faces over it, never three implementations.

## Decision

1. **One core crate, `xlarge-installer` (`src/harbor/`).** Every action —
   `check`, `status`, `install`, `logs`, `backup`, `restore`, `update` — is a
   function returning a typed, serialisable result. It takes its machine and
   its Docker as traits (`System`, `Docker`), so a test needs neither a
   terminal, a port, nor a Docker daemon. A new action is added here first;
   a test walks the core's list and fails when a face has no command for it.

2. **One binary, `xlarge` (`src/apps/harbor/`), with three faces.**
   - The terminal UI (ratatui 0.30 and crossterm 0.29) for a person: a status
     screen and the install wizard's five questions, each with a default.
   - The command line, `xlarge check|status|install|logs …`, with `--json`
     on every reading command for scripts.
   - An MCP server over stdio (spec 147, task 6), calling the same core: JSON-RPC
     2.0, one object a line, the core's actions as its tools. The readings are
     open; a write tool answers with a plan unless the server was started with
     `--allow-writes` and the call says `confirm: true`.

   The binary is its own crate so the core never links a terminal library and
   a test of the core never needs one. Only `KeyEventKind::Press` is handled:
   Windows sends a release event beside every press, and acting on both makes
   one keystroke two.

3. **It installs to `/opt/yerly-xl`, configurable.** The install folder is one
   of the wizard's five answers and one `--install-dir` flag; the backup
   folder is another. The compose project, the Caddyfile, the release manifest
   and the secrets all live under it, and no file outside it is touched by
   `install` except a firewall rule the person confirms. `status`, `logs` and
   the later `backup` read the same folder.

4. **A release is a manifest and two signatures, and both must hold**
   (amended 2026-12-10 by spec 234; see below).
   `release.json` names the product version and the three images
   (`database`, `server`, `caddy`), each pinned by `@sha256:` digest. Its
   detached Minisign `.sig` (Ed25519) is checked by `minisign-verify`, and its
   detached `.mldsa` (ML-DSA-87) by `aws-lc-rs`, against the public keys this
   binary carries, before anything is pulled. Minisign was chosen because
   it is one small verifier with no network and no key ring, the format the
   release tooling already writes, and the same signature can be checked on a
   person's machine and in CI. A wrong or missing signature on either side
   refuses the release.

5. **Docker is behind a trait, `Docker`.** The real implementation runs the
   `docker` and `docker compose` command-line programs (a subprocess, not a
   daemon client), which is the interface Docker documents and the one an
   operator can reproduce by hand. The fake records what was asked of it, so
   install is tested by reading the files it wrote and the calls it made. The
   firewall is behind `Firewall` for the same reason: `install` shows the
   rules, and applies them only with `--yes`.

6. **Ratatui and crossterm, pinned exactly**, in `[workspace.dependencies]`
   and watched in `docs/upstream.toml`. The terminal is not a new platform:
   the status screen is the same typed `CheckReport` and `StatusReport` the
   CLI prints as JSON.

## Consequences

The core builds and tests on any machine with no Docker and no Linux; only
the real `System` and `Docker` implementations read `/proc`, the ports and the
daemon, and those are exercised on the Linux VM walk (spec 147, task 7).
macOS and Windows are out of the first slice; the traits leave room for them.

The TUI has no install button in this slice: the wizard produces a plan, and
`xlarge install` writes it, so the two can be tested apart and the terminal
UI cannot start a write by a keystroke nobody meant.

## What this cannot do yet

Installing without Docker; several servers; SSH installs; macOS and Windows.
The MCP write tools are behind two switches on purpose, so an agent that was
given the server without `--allow-writes` can look and not change anything.

## Amended 2026-12-10: two signatures, both must hold (spec 234)

Decision 4 had one signature. Before the public opening every release
artefact (`release.json`, `xlarge`, `xlarge.exe`) is signed twice, and an
artefact is taken only when both hold:

- `<artefact>.sig`: Ed25519 in Minisign's pre-hashed format, as before
  (`minisign-verify` =0.3.0).
- `<artefact>.mldsa`: ML-DSA-87 (FIPS 204, NIST category 5), pure, with the
  empty context, over the file's exact bytes; a four-line file (`xlarge-signature
  v1`, `algorithm:`, `key:` the first 8 bytes of SHA-256 of the raw public key
  in hex, `signature:` base64), read strictly. `aws-lc-rs`, already a harbor
  dependency, verifies it; no dependency was added.

Which sides are required is compiled into the binary (`REQUIRED_SIDES`), never
read from a file. One function, `verify_release` in
`src/harbor/src/signature.rs`, serves update and install, `self-update` and the
copy to `/usr/local/bin/xlarge`, and its error names every side that failed. A
missing `.mldsa`, an `algorithm:` other than `ML-DSA-87`, or a key id the
binary does not carry refuses the release. There is no flag that skips one
side; `--unsigned-manifest` still skips both.

The binary carries four public keys: a current key and a standby per side
(`RELEASE_PUBLIC_KEY`, `RELEASE_STANDBY_PUBLIC_KEY`, `RELEASE_MLDSA_PUBLIC_KEY`,
`RELEASE_MLDSA_STANDBY_PUBLIC_KEY`), and a side verifies against either. They
are made by hand, offline, never in CI or a repository: Ed25519 with
`minisign -G`, ML-DSA with `just release-keygen` (the PKCS#8 seed sealed with
AES-256-GCM and PBKDF2, as backup secrets are). `just release-sign` signs, and
`just release-key-check` refuses a tag whose ML-DSA key is empty, malformed or
different from `deploy/get/xlarge.mldsa.pub`. All four are empty until the key
day, and an empty side refuses every release.

The get scripts check the Ed25519 signature only, with `minisign`: the first
install is protected by TLS and Ed25519, and from the first `xlarge update` on
both hold. A signature is not open to harvest-now-decrypt-later, so this is the
classical case until a quantum computer breaks Ed25519. SLH-DSA has room (the
`algorithm:` line and the compiled list) and is not built: aws-lc-rs 1.18.2
has none. `docs/installer.md` (Release signatures) is the person's account,
with the OpenSSL hand check measured on OpenSSL 3.5.10 and 4.1.1.

## Amended 2026-11-11: the binary is `xlarge` (ADR 0049)

The binary this ADR called `xlharbor` is `xlarge`. The server binary is
`xlarge-server`. `xlharbor` remains an alias that prints the new name and runs
the same command. The two runtimes, maintenance mode and the rollback that
restores the backup are ADR 0049.
