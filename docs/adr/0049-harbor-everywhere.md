---
status: accepted
date: 2026-11-11
---

# 0049 — The installer everywhere: two runtimes, and the name `xlarge`

## Context

Spec 182, approved on 2026-11-11, makes Harbor the way a person,
a script or an agent installs, updates and restores the community edition on
Linux, macOS and Windows. Spec 147 and ADR 0044 built the first slice: one
core, three faces, Linux and Docker only, and a rollback that put the old
image digests back without restoring the data. Spec 172 added the fleet over
SSH. This ADR records the decisions spec 182's tasks implement. It does not
implement them all.

## Decision

1. **The names.** Harbor's binary is `xlarge` (`src/apps/harbor/`). The server
   binary, which people do not type, is `xlarge-server` (`src/apps/server/`).
   It is the image entrypoint and, later, the native service. `xlharbor` stays
   for one release as a second binary: it prints `xlharbor is now xlarge` on
   the error stream and runs the same command, so a script's JSON on the
   standard output is unchanged.

   The Rust package names stay (amended 2026-12-13, below). The server crate is `xlarge`, which the
   enterprise build and the signer depend on, and the faces crate is
   `xlharbor`. Two packages in one workspace cannot both be named `xlarge`.
   The bins are what changed.

2. **Two runtimes behind one trait.** The core grows a `Runtime` trait with
   two implementations, `Compose` and `Native`, beside the fake that tests
   already use. `check`, `install`, `status`, `logs`, `backup`, `restore`,
   `update`, `rollback` and `uninstall` exist on both, and a test walks that
   list. Compose keeps spec 147's layout (images by digest) and adds Podman
   (`podman compose`) so nobody is forced onto Docker Desktop. Native places
   SurrealDB's official binary, `xlarge-server` and Caddy's official binary
   in one versioned folder and runs them as the operating system's own
   services (systemd, launchd, or the Windows Service Control Manager). On
   Windows Server, native is the default.

3. **Maintenance mode.** Before a backup that an update relies on, Harbor
   turns maintenance on. The flag is a file named `maintenance` in the
   server's files directory (`XLARGE_FILES`). The door reads it on each
   request. While it is there, every write is refused with the code
   `updating` and the words "updating, back in a minute" (Turkish and German
   beside the English). Reads keep working. Harbor turns the flag off after
   the new version is healthy, and after a rollback that has come up healthy.
   A restart does not clear it: the file is on the data volume both versions
   see.

4. **A rollback restores the data.** An update, on the Compose runtime first:
   verify the signature; check free disk; turn maintenance on; take the
   backup and verify it (its checksum and a count of what it holds) before
   any image changes; swap the images, keeping the old ones; start the new
   version; wait for the health check; turn maintenance off.

   If the health check fails: stop the new version, restore the pre-update
   backup, start the old version, health-check that, and say what failed and
   where the logs are. The same path is `xlarge rollback` by hand, for the
   last 5 updates. A one-way release (a database major) is marked in the
   manifest, says so before it starts, keeps that backup until the person
   deletes it, and refuses `--yes` without `--accept-one-way`. That last
   rule is recorded here; the manifest mark is a later task.

5. **A journal, so a killed update is not guessed.** The install folder holds
   `update-journal.json`, one step at a time, written before the step runs
   and marked when it finishes. The next `xlarge` run that finds an open
   journal finishes that update or rolls it back from the last marked step.
   It does not infer the step from whatever files happen to be on disk.

6. **Plan, then approval, then apply.** A write an agent can ask for
   (`install`, `update`, `rollback`, `restore`, `doctor_fix`, `schedule`)
   returns a plan: an id, the steps, what changes, what can be undone, and
   its risk. Nothing happens until `apply` is called with that id and an
   approval: a person's yes in the terminal UI, `--yes` on the command line,
   or a token the person gave the agent for that one plan. A plan expires
   after 15 minutes. It is bound to the status it was made on; if that
   status changed, the plan is made again. Readings stay open without a
   plan. This is the protocol. The MCP tools that speak it are a later task.
   What spec 147 already does (a write answers with a plan unless
   `--allow-writes` and `confirm: true`) stays until that task replaces it.

## To verify

These are not measured. Nothing in this ADR depends on them, and they are
not to be treated as known.

- **Docker Desktop's licence threshold.** Spec 182 says a paid licence is
  required above a company-size threshold. The number, and which edition it
  applies to, is to verify on Docker's own page before the install docs
  state it.
- **Caddy's Windows service support.** Whether Caddy's official Windows build
  runs as a Windows service, and what it needs to do so, is to verify in
  Caddy's own documentation before the native Windows runtime (spec 182,
  task 5) depends on it.

## Consequences

`xlarge admin` is no longer a command. The operator's commands are
`xlarge-server admin`, inside the image or a native service. The command a
person types on the host is `xlarge`.

The Compose rollback in spec 147, which restored digests and left the new
data in place, is replaced by decision 4 for the Compose runtime. Native
uses the same steps once it exists.

`cargo test -p xlarge` is the faces and `cargo test -p xlarge-server` is the
server (amended 2026-12-13, below).
The binary a shell runs is `xlarge` or `xlarge-server`.

## Amended 2026-12-13: the package names

`cargo install xlarge` has to give the `xlarge` command, and a name on
crates.io belongs to the crate that does the work. So the packages are renamed;
the binaries, the library names and the folders are not:

| Folder | Package | Library | Was |
|---|---|---|---|
| `src/apps/harbor` | `xlarge` | `xlharbor` | `xlharbor` |
| `src/harbor` | `xlarge-installer` | `xlarge_harbor` | `xlarge-harbor` |
| `src/apps/server` | `xlarge-server` | `xlarge` | `xlarge` |

The first two are published on crates.io, `xlarge-installer` first because
`xlarge` depends on it. Every other crate stays `publish = false`. A build that
depends on the server library writes
`xlarge = { package = "xlarge-server", … }`, and its code does not change.
The published packages carry no tests, no fake machine and no test signing key:
those files are behind the `fake` feature, which only this repository's tests
turn on.
