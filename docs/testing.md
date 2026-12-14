# Testing

Property tests (`proptest`, a dev-dependency only) run with a crate's own
`cargo test` and `just test`, so they run on every change; run them
deliberately whenever the money, tax, rounding or withholding arithmetic
changes (the tax formula, invoice line and document totals, cash rounding),
because a generated input finds a one-kurus drift that an example misses.
`cargo-mutants` is a manual audit, not part of `just test` or CI: run
`cargo mutants -p xlarge-module-tax --timeout 120 -j 2` when that crate
arithmetic or its tests change, before a release, and on an otherwise idle machine, then
write the caught and missed counts and every missed mutant under
`docs/testing/`; a missed mutant is a test to add later, never a reason to
change the code in the same run.

A test never reads the wall clock for a decision. A fixture that builds an
agenda, a schedule, a ticket window or a "live now" page pins the instant
with `Db::with_clock(Clock::fixed(...))`, and the module decides from
`handle.now()` or `ctx.now()`, so the test passes on any day.

On a slow machine, set `XLARGE_DEADLINE_FACTOR` to a positive integer to
multiply test deadlines (default 1, CI's Rust job uses 4). Invalid values
panic, and the factor leaves product timeouts and hang guards unchanged.

## Browser walks

What the November 2026 run of `just e2e` taught, kept so the next red walk is
read the right way:

- A walk that is red only while the machine is busy (a timeout, an element not
  yet visible) is rerun alone. If it passes alone, it is load, not a fault; a
  second run started while the first is still settling fails more walks, not
  fewer, so measure with one run at a time.
- A browser sandbox may cancel every download, a blob or data URL included. A
  walk that needs a downloaded file checks the server's answer and the
  download's suggested name instead, as `report-requests` does; a takeout
  reads the same export through the person's session.
- A walk writes its screenshots under `test-results/` in the tree, never under
  the home folder, which a sandboxed run may refuse to create folders in.
