# Going back one build: an older server on a newer schema (2026-12-16, Linux)

Blue-green deployment, phase 1: before two colours run side by side, the way
back has to be known. `just rehearse rollback` (`scripts/rehearse/rollback.sh`)
builds the previous build (N-1) and this checkout (N), starts N on a throwaway
database with two workspaces in use, stops it, starts N-1 on the same
database, and then starts N again. At each step it checks that the server
boots, that the owners sign in and the main screens answer, and that every row,
every schema version and every guard N left is still there. Guards are events,
fields with an `ASSERT` or `READONLY`, unique indexes, functions and table
permissions.

Since run C the comparison is stricter. A row changed in any field other than
the ones a server writes by running (a sign-in's try count and the
`updated_at` it stamps, a job's next run, a session's last use, the health
check, the door's counters), a row added outside `audit`, `session` and the
door's counters, and a `_schema_version` row gone, added or changed (version or
fingerprint) each fail the rehearsal, on both legs. N started again must carry
exactly the definitions it first left, schema versions and fingerprints
included. Each workspace must have a menu that could be read and main screens
of its own, and a server error on N itself fails the rehearsal apart from the
screens that need a record to open.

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
| A (`just rehearse rollback`) | `d48091f`, the commit before the newest schema change | `c89c869` | 9 commits; stock schema 46 to 47 | 3,072 | 210 of 210 | 3 s | 3 s |
| B (`PREVIOUS=7170059^`) | `6772885` | `c89c869` | 39 commits; 11 schema files and manifests: accounting, invoice, payroll, purchase, stock and the platform schema | 4,173 | 239 of 239 | 3 s | 3 s |
| C (the stricter comparison) | `d48091f` | `6cca88d` | 13 commits; stock schema 46 to 47 | 4,173 | 239 of 239 | 3 s | 3 s |
| D (the script as committed, N-1 in its own target folder) | `d48091f` | `78661e8` | 20 commits; stock schema 46 to 47 | 4,173 | 239 of 239 | 3 s | 2 s |

Runs A and B passed. Run C failed on one finding, finding 2 below: N's own
menu offers a screen that answers 500, which runs A and B left out of the main
screens without failing. Everything else in run C held under the stricter
comparison. Run D repeated run C with the script exactly as committed (N-1
built into its own target folder, decimals hashed as written, the server
ports checked before each start): N-1 and N built different binaries, and it
failed on the same one finding and nothing else. A run builds N-1 and N one after the other and takes 6 to 10
minutes here, almost all of it compiling.

**What these runs cover, and what they do not.** Both workspaces were made by
N, so N-1 only ever met a database N had made: these runs measure going back
(N-1 on N's database) and starting N again after it. They do not measure the
way forward that comes first in a real deploy: N upgrading a database that
N-1 made and wrote to. Nor do they measure business writes by N-1 (see the
end of finding 1). The server's real start-up path did run each time
(`serve` brings the workspace's schema up to date at boot, in
`src/apps/server/src/lib.rs`).

## Findings

### 1. Going back kept every guard and every row (runs A, B and C)

In all three runs, N-1 booted on the database N had brought forward. It printed no
warnings and no errors at boot, and it opened every main screen N had opened.
Once N-1 was stopped, nothing was missing:

- **Guards:** none gone and none changed, in the platform database or in
  either workspace. In run B these were 309 events and 1,270 fields with an
  `ASSERT` in `acme`, and 347 events and 1,286 such fields in `works`. N-1 did
  not apply its own older text over any module whose stored version was newer
  than its own.
- **Schema versions:** no `_schema_version` row was changed, in version or
  fingerprint.
- **Rows:** none gone. What N-1 changed is what a server does when someone
  signs in and its jobs run, in each workspace: one `app_user` (the sign-in),
  six `job` rows (rescheduled), and new `audit` and `session` rows. In the
  platform database, one `health_scratch` row changed. Run C checked this
  field by field: in each workspace one `app_user` changed in `trying`,
  `trying_at` and `updated_at` only (`updated_at` is `VALUE time::now()`), and
  no business row was changed or added. In a second try of run C the clock
  crossed one of the door's quarter-hour windows and N-1 added a `door_count`
  row; the comparison counts the door's counters as the door's own.

N, started again, opened the same screens. Each database carried exactly the
definitions N had left the first time; in run C the schema versions and
fingerprints were compared too, and were the same. Every row N-1 left was
still there.

**Not measured by these two runs.** Every schema change in both ranges raised
its module's version. A change that edits a module's file without raising its
version is the case `src/platform/schema.rs` describes: an older build applies
its own text over it, because at the same number the file decides. An
`extends.surql` change is the same case, since that file has no number at all.
Neither range had such a change, so this case has not been rehearsed yet. To
rehearse it, run with `PREVIOUS` set to a build from before such a change.

**Also not measured:** writes. N-1 only read, signed in and ran its jobs. A
write by N-1 that one of N's newer guards refuses (in run A, the stock move
value against its quantity's sign, stock schema 47) is the next question for
this rehearsal. The answer decides whether a rolled-back server can be used,
or only read.

### 2. N's own menu offers a screen that fails: `crm.deals` on the general demo (runs B and C)

On `acme`, made with `admin demo-workspace --kind general`, `screen:crm.deals`
answered `500 db.unexpected`. The server log says
`unmapped database error kind="NotFound"`. This happened on N before any
rollback. In run B the rehearsal left the screen out of its main screens and
passed; since run C a server error on N is a finding, and it fails the
rehearsal until the screen is fixed. A fresh
general demo workspace served by `c89c869` alone fails the same way three
times in a row. The menu offers a screen that cannot open.

Run A's menus held 210 screens and run B's 240. The general demo did not sow
the same workspace twice (1,263 rows in `acme` in run A, 2,364 in run B), and
`crm.deals` was in run B's menu only. Run C's general demo was run B's size
again (2,364 rows in `acme`), and `crm.deals` failed again. Why the demo differs from run to run was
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
- N-1 is built from a fresh clone into a target folder of its own,
  `rollback-previous` under this checkout's target folder
  (`PREVIOUS_TARGET` in `rollback.sh`), and N into the checkout's own target
  folder; each binary is copied out of its folder and the two are compared
  with `cmp`. Runs A and B were made by an earlier version of the script that
  built both into the same target folder. Cargo names a workspace's own
  crates by their path inside the workspace, so the two checkouts' crates
  shared one fingerprint there, and whether N was rebuilt after N-1 depended
  on the files' times: N-1 and N could come out the same binary, or one mixed
  of both that `cmp` cannot tell from a real N-1. On a fresh clone the first
  try of run C stopped at `N-1 and N built the same binary`. Run C was then
  made with N-1 built into a folder of its own by a local change that was not
  committed, so runs A, B and C were none of them made by the script as it is
  committed: A and B by the shared folder, C by that local change. The
  script now builds N-1 into `rollback-previous`, and run D was made with it
  as committed.
- `laboratory` is no longer a kind `admin demo-workspace` knows. It answers
  `tenant.no_such_vertical`, and lists `manufacturing, retail, cafe,
  restaurant, grocery, pharmacy, hairdresser, wholesale, services,
  field_service, workshop, construction, consulting, software, general`. The
  `upgrade` rehearsal makes a laboratory with that command, and its demo
  sandboxes include a `laboratory` kind, so it should stop at that step. It
  was not run here.
