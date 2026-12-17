# 0004 — What gets a version number, and what does not

**Status:** accepted
**Date:** 2026-09-12

## Context

This system runs on PostgreSQL today. Moving to SurrealDB is under consideration.
The question came up: should the source tree hold a `v1/` and a `v2/`, one per
database generation?

More generally: several different things in this project change over time at
different speeds, and "version" means something different for each of them.

## Decision

**The source tree is never forked into version directories.** Git already versions
the source. A `v1/` next to a `v2/` doubles the code, doubles the maintenance, and
guarantees drift. Every copy of the same logic in this project so far has drifted,
usually before anyone noticed.

Four things carry version numbers, in four different places:

| What changes | Where its version lives | Why there |
|---|---|---|
| API contract | path prefix, `/api/v1/` | clients depend on it and must not break |
| Database schema | `schema_version` in the module's `module.toml`, beside its one `schema.surql` (amended 2026-12-13, below) | the file is the whole truth and is applied again when it changes; the number only rises |
| Released build | a git tag, `v1.4.2` | the source is already versioned by git |
| Mobile app | store version plus build number | the store requires it |

## A database swap is not a version bump

Replacing PostgreSQL with SurrealDB changes how data is stored. It does not change
what the API promises. A client calling `/api/v1/samples` cannot tell which database
answered, and should not be able to.

This is the reason data access stays in its own layer inside each module rather than
spread through the handlers. Swapping the store touches one layer per module. It does
not touch the API surface, the business rules, or the screens.

If that swap ever does force an API change, then the API gets a `v2` prefix, and the
old prefix keeps working until clients have moved. That is a contract decision, not a
directory decision.

## When two versions genuinely coexist

Two cases, neither of which needs a forked tree.

**Two databases at once.** Some customers stay on PostgreSQL while others move. That
is a driver, selected by configuration. One codebase, two implementations of the same
data-access interface.

**Two releases running at once.** One deployment runs the tag `v1.4.2`, another runs
`main`. Same repository, two servers. Git already gives you both.

## Consequences

- There is exactly one source tree. Anyone proposing `v2/` should be pointed here.
- Data access is deliberately isolated per module. That isolation is load-bearing,
  not stylistic, and reviews should defend it.
- The first module ported from the previous implementation is where the database
  decision gets made against real code. Every module after it follows that decision.
- Starting the API at `/api/v1` costs nothing today and buys the option later.

## Amended 2026-12-13: the schema is one file per module

The schema row of the table above first read:

> Database schema | sequential migration files | it moves forward and is never reordered

[ADR 0009](0009-a-module-is-a-folder.md) superseded that three days later, and
this record had not followed. There are no numbered migration files. What holds:

- A module owns one idempotent `schema.surql`. A workspace reads it again
  whenever the file changes, and applying it twice changes nothing.
- Its version is `schema_version` in `module.toml`. Every schema change raises
  it by one, so an older build never applies its older text over a newer
  workspace.
- What a new definition does not do to rows already stored goes below a
  `-- recompute` line at the end of the same file. It runs only on a workspace
  that already carried the module.

`docs/module-contract.md` has the rules in full, under "Schema versions". The
other three rows stand.
