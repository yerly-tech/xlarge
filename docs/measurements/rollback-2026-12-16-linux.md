# Going back one build: an older server on a newer schema (2026-12-16, Linux)

Blue-green deployment, phase 1: before two colours run side by side, the way
back has to be known. `just rehearse rollback` (`scripts/rehearse/rollback.sh`)
builds the previous build (N-1) and this checkout (N), starts N on a throwaway
database with two workspaces in use, stops it, starts N-1 on the same
database, and then starts N again. At each step it checks that the server
boots, that the owners sign in and the main screens answer, and that every row
and every guard N left is still there. Guards are events, fields with an
`ASSERT` or `READONLY`, unique indexes, functions and table permissions.

These are findings, written down as measured. Nothing found here is fixed in
the same change.

## How it was run

- A Linux container with 4 cores and 15 GB of memory. Debug builds.
- The database was SurrealDB 3.3.5, the version pinned in `docs/upstream.toml`,
  on a `surrealkv` store on disk. `download.surrealdb.com` was not reachable
  from this machine, so the same version came from SurrealDB's GitHub release.
  GitHub publishes no checksum beside it, so `scripts/surreal-pinned.sh` could
  not check this copy the way it checks its own download.
- Two workspaces, made by N with `admin demo-workspace`: `acme` (the general
  demo) and `works` (the manufacturing demo).
- The main screens are every screen in a workspace's menu (`shell.describe`)
  that N itself opened with an empty context.

| run | N-1 | N | between them | rows N left | screens | N-1 to /health | N again to /health |
| --- | --- | --- | --- | --- | --- | --- | --- |
| A (`just rehearse rollback`) | `d48091f`, the commit before the newest schema change | `c89c869` | 9 commits; stock schema 45 to 46 | 3,072 | 210 of 210 | 3 s | 3 s |
| B (`PREVIOUS=7170059^`) | `6772885` | `c89c869` | 39 commits; 11 schema files and manifests: accounting, invoice, payroll, purchase, stock and the platform schema | 4,173 | 239 of 239 | 3 s | 3 s |

Both runs passed. A run builds N-1 and N one after the other and takes 6 to 10
minutes here, almost all of it compiling.

## Findings

### 1. Going back kept every guard and every row (runs A and B)

In both runs, N-1 booted on the database N had brought forward. It printed no
warnings and no errors at boot, and it opened every main screen N had opened.
Once N-1 was stopped, nothing was missing:

- **Guards:** none gone and none changed, in the platform database or in
  either workspace. In run B these were 309 events and 1,270 fields with an
  `ASSERT` in `acme`, and 347 events and 1,286 such fields in `works`. N-1 did
  not apply its own older text over any module whose stored version was newer
  than its own.
- **Schema versions:** no `_schema_version` row was changed.
- **Rows:** none gone. What N-1 changed is what a server does when someone
  signs in and its jobs run, in each workspace: one `app_user` (the sign-in),
  six `job` rows (rescheduled), and new `audit` and `session` rows. In the
  platform database, one `health_scratch` row changed.

N, started again, opened the same screens. Each database carried exactly the
definitions N had left the first time. Every row N-1 left was still there.

**Not measured by these two runs.** Every schema change in both ranges raised
its module's version. A change that edits a module's file without raising its
version is the case `src/platform/schema.rs` describes: an older build applies
its own text over it, because at the same number the file decides. An
`extends.surql` change is the same case, since that file has no number at all.
Neither range had such a change, so this case has not been rehearsed yet. To
rehearse it, run with `PREVIOUS` set to a build from before such a change.

**Also not measured:** writes. N-1 only read, signed in and ran its jobs. A
write by N-1 that one of N's newer guards refuses (in run A, the stock move
value against its quantity's sign, stock schema 46) is the next question for
this rehearsal. The answer decides whether a rolled-back server can be used,
or only read.

### 2. N's own menu offers a screen that fails: `crm.deals` on the general demo (run B)

On `acme`, made with `admin demo-workspace --kind general`, `screen:crm.deals`
answered `500 db.unexpected`. The server log says
`unmapped database error kind="NotFound"`. This happened on N before any
rollback, so the rehearsal left the screen out of its main screens. A fresh
general demo workspace served by `c89c869` alone fails the same way three
times in a row. The menu offers a screen that cannot open.

Run A's menus held 210 screens and run B's 240. The general demo did not sow
the same workspace twice (1,263 rows in `acme` in run A, 2,364 in run B), and
`crm.deals` was in run B's menu only. Why the demo differs from run to run was
not looked into.

### 3. A debug server overflows a worker's stack answering `shell.describe` (Linux)

The first run's N aborted with `thread 'tokio-rt-worker' has overflowed its
stack` on the first `shell.describe`, which is the call that draws the menu.
The rehearsal now sets `RUST_MIN_STACK=16777216` for debug builds, the same
stack AGENTS.md gives the debug walks. A release build was not tried.

### 4. The rehearsal harness

- `scripts/rehearse/common.sh`'s `build` calls `just _build-wait`. This
  repository's `Justfile` and `stack.just` do not define that recipe, so every
  rehearsal's build prints `justfile does not contain recipe '_build-wait'`.
  The build then runs without waiting its turn. `rollback` hides that message
  for its own N-1 build.
- `laboratory` is no longer a kind `admin demo-workspace` knows. It answers
  `tenant.no_such_vertical`, and lists `manufacturing, retail, cafe,
  restaurant, grocery, pharmacy, hairdresser, wholesale, services,
  field_service, workshop, construction, consulting, software, general`. The
  `upgrade` rehearsal makes a laboratory with that command, and its demo
  sandboxes include a `laboratory` kind, so it should stop at that step. It
  was not run here.
