# 0008 — Repository layout and the stack, as proven in phase 0

**Status:** accepted
**Date:** 2026-09-15

## Context

ADR 0006 and 0007 settled what year one contains and the rules every module
obeys. Three bets were left open on purpose, to be settled against real code
rather than in the abstract: that SurrealDB can express the rules the previous
system kept inside PostgreSQL, that A2UI with our own component catalog can
carry an ERP screen, and that a module can be a folder. Spec 001, the phase 0
decision spike, settled them. This records what it found, including what it found
that we did not want to hear.

## Decision

### The layout

One Cargo workspace at the repository root. Product code under `src/`:
`platform` (tenancy, the database seam, the error contract, the schema applier,
manifests, paging, the action registry, identifiers, the shell's dictionary),
`catalog` (the A2UI message types and the surface builder), `modules/<key>`
(one crate per module), `verticals`, `apps/server` (one binary, `xlarge`),
`apps/web` (the renderer), and `enterprise` (excluded from a community build).

Workspace members are declared by pattern, `src/modules/*`, so a new module
folder is compiled and tested from the moment it exists. The template is
excluded because its placeholders do not compile until they are replaced.

### The stack

Rust with axum for the server, one static binary with subcommands. SurrealDB
3.2, pinned (moved to 3.3.0 on 2026-09-28, driver and image together, with
every test and rehearsal passing on it — commit c3d703c, spec 006; to
3.3.4 on 2026-10-14, spec 137; to 3.3.5 on 2026-10-29, to 4.1.0 on
2026-12-13, to 4.1.2 on 2026-12-18, to 4.1.4 on 2026-12-22 and to 4.1.5
on 2026-12-23), one
database per tenant plus a platform database. SolidJS 2.0 for
the web client, with a dependency whitelist: `solid-js`, `@solidjs/router`,
`vite-plugin-solid`, Tailwind, Playwright, and nothing else without a reason
written down. The JSX plugin named there is now `@solidjs/vite-plugin`
(spec 145 task 0, below). Identifiers are monotonic ULIDs.

### The gates, and what they returned

**SurrealDB idioms: passed.** Nine tests, each attempting the illegal write.
A field rule is `ASSERT`, an append-only table is a `DEFINE EVENT` that throws,
a rule across rows is a check inside the transaction that throws and rolls the
whole thing back, uniqueness is an index, a document series is a `SEQUENCE`,
and a schema applies twice with no effect the second time. A tenant exports and
the export restores into a fresh database.

Two findings worth more than the passes. First, a refusal thrown by the schema
arrives as our error contract unchanged, so the database's rule and the message
the user sees are the same object; the error contract and localisation are
solved by one decision. Second, statements must be sent as one query for a
transaction to hold: the command-line shell sends them separately, so a rollback
that works in code appears not to work at the prompt. That trap is in the module
contract.

**SolidJS 2.0: stay.** The release candidate type-checks, builds to 43.5 KB
compressed to 16.7 KB, and passes the browser tests. The move costs real work:
2.0 splits the library, leaving reactivity in `solid-js` and everything that
touches a document in `@solidjs/web`, and it removes `createResource`. It also
pays for itself: its strict diagnostics found three defects in our renderer that
1.9 would have let through, including a branch that ran once so a list that
became a form went on rendering a list. We stay on 2.0. If general availability
slips beyond three months from now, the fallback to 1.9 is one import pass while
the renderer is still this small.

**SolidJS 2.0.0-rc.17, measured 2026-10-23 (spec 145 task 0).** The pin
moved from 2.0.0-rc.8. `@solidjs/router` moved with it, from
2.0.0-next.24 to 2.0.0-next.42; the client does not import the router.
The JSX plugin moved off the wrapper `vite-plugin-solid` 3.0.0-next.27,
which pulled `@solidjs/vite-plugin` next.43 and `@solidjs/compiler`
2.0.0-rc.8. That compiler still accepted `componentNames` (rc.10 renamed
it `sourceNames`) and wrote a delegated handler on `element.$$click`,
while runtime rc.17 reads `element._$$click`. The client now builds with
`@solidjs/vite-plugin` 3.0.0-next.51 (`src/apps/web/vite.config.ts`).
That plugin asks for `@solidjs/compiler` `^2.0.0-rc.16`; the lockfile
resolves 2.0.0-rc.17, level with `solid-js`. Measured on that compiler:
a click compiles to `element._$$click`. The copy that bridged the old
key (`src/apps/web/src/delegated-events.ts`) is gone. With the rc.8
compiler and no copy, `just e2e` on port 3001 finished 201 failed, 39
did not run, 8 passed. With the copy it finished 248 passed (1.1m).
Without the copy, on compiler rc.17, the same suite finished 248 passed
(1.4m). `screens/pin-compare.spec.ts` wrote `target/screenshots/after`
again. Five of the six pictures match `target/screenshots/before` byte
for byte. `list-1440` differs only in the sample's arrival time, 02:12
against 03:19. The notes for rc.9 through rc.17 are the changelogs named in
`docs/upstream.toml`. What they remove or deprecate, this client does
not call. `<Dynamic>` is unused, so nothing moved to `dynamic()`.
`vite.config.ts` sets neither `componentNames` nor `sourceNames`.
`<Errored>` no longer takes `on`. The two boundaries (`main.tsx` around
the shell, `surface.tsx` around a screen) pass `fallback` only, and the
screen that retries already uses the `reset` the fallback receives.
`observeServerFunctionCalls` is gone and was not used.
`configureClientErrors({ onError })` is new; this client has no error
monitor, so it was not wired in.

**Tenant selection: cheap.** Fifty tenant databases, a thousand requests, p95
0.050 ms against the 5 ms gate. Read honestly: this measures the selection
itself in memory, with no socket. It says the design does not pay for isolation
in any way worth caring about; it does not measure a request end to end, and the
socket measurement belongs to phase 1.

**A dense screen: passed.** The list, grid and form are built from a module's
`surfaces/*.toml`, delivered as A2UI messages, and drawn by a client that
contains no partners code. A form round trip works and a refusal lands on the
field that caused it.

### What the audit found

Before writing this, the spike was audited through eight independent lenses and
every finding was put to three skeptics. A hundred and twelve findings were
raised and a hundred were refuted; eleven survived and are fixed, each with the
test that catches it. Two are worth recording here because they shaped the
design rather than the code:

- **A test can prove less than its name.** The isolation test passed because the
  second tenant's database did not exist, not because anything was isolated; it
  would have gone on passing with the boundary removed. Both tenants are now
  real. The rule that follows: a test for a rule must fail when the rule is
  removed, and the way to know is to remove it.
- **A rule enforced only in Rust is not enforced.** The version token that stops
  two people overwriting each other was assembled in one function; a hook or a
  second module would have skipped it. It is now a schema event, and so is the
  update timestamp. This is the exact defect the private legacy gaps notes section
  3.1 names as the largest risk in the rewrite, found in our own first module,
  three weeks in.

### One thing is known broken

In-memory mode shares a single database session, so a handle can follow another
tenant. Over a socket each tenant gets its own connection and the problem does
not arise, and today's server answers for one tenant, so nothing is wrong in the
product. The test that catches it exists, is marked ignored, and says why.
Phase 1 either locks the shared path or gives each tenant its own session, and
that test is the gate.

## Consequences

- The three bets are settled, so phases 1 to 7 build rather than decide.
- Module anatomy, which the spike also proved, is recorded separately in ADR 0009.
- The audit is repeatable and worth repeating at the end of each phase; it cost
  a few hours and found two design defects that would have been expensive later.
- Pinning SurrealDB and A2UI means upgrades are deliberate work with their own
  phase-0-style gates, never a side effect of a dependency update.
