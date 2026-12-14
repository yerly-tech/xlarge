---
status: accepted
date: 2026-10-23
---

# 0043 — A datetime index keeps nanoseconds

## Context

A range over an indexed datetime misses rows. Found on outgoing mail
(`d531fe26`): a due mail whose `next_at` sat on a whole millisecond stayed
`waiting`. The field comparison said it was due. The index scan did not
return it.

**What SurrealDB does, measured on surrealdb 3.3.4** (the crates the binary
built then; `Cargo.lock` at that pin). `Encode` for a datetime index key is the RFC3339 text
with trailing zeros removed:

```
surrealdb-expr-3.3.4/src/val/datetime.rs:144
self.0.to_rfc3339_opts(SecondsFormat::AutoSi, true)
```

The key is then a storekey string, so order is lexicographic on that text.
`2026-01-01T00:00:05.120Z` is stored as `…05.12Z`. A later instant in that
same millisecond, `…05.120500Z`, is stored as `…05.1205Z`. At the first
different byte `Z` sorts after a digit, so the earlier instant sorts after
the later one. A range whose end is later in that same millisecond does not
contain the earlier row. The same inversion holds for a whole second against
any later instant in that second: `…05Z` sorts after `…05.5Z`.

The planner does use that key. A `<` `<=` `>` `>=` on a datetime literal
becomes `IndexOperator::RangePart` (`surrealdb-core-3.3.4`
`src/idx/planner/tree.rs:847`) and the scan is
`compute_index_range` (`surrealdb-idx-3.3.4/src/keys.rs:55`, called from
`surrealdb-core-3.3.4/src/idx/planner/iterators.rs:455`). The plan assumes
index order matches the comparison (`plan.rs` around the non-nullish bound).
That assumption is false for this encoding. Equality is fine: one instant is
one key. An integer key is fine: `Encode` for a number keeps numeric order
(`surrealdb-expr-3.3.4/src/val/number.rs:433`).

Confirmed on the surreal 3.3.0 CLI as well: two rows in one millisecond, the
datetime index range returned nothing, `time::nano` on an integer index
returned the earlier row. The encode above is the 3.3.4 source the binary
linked then.

## Decision

One helper, not a filter in each query.

`fn::at_ns($at)` returns `time::nano($at)`, or none when `$at` is none
(`time::nano` with no argument means now, so none must not be passed
through). It is defined once, in `tenant.surql`. A module defines no
function of its own, and a name is defined in one file, so the platform
database — a separate database, which does not load that file — writes the
same expression on its three fields instead of a second function.

Each datetime that a range scans keeps its column. Readers, the API and
`DateTime<Utc>` stay. A companion holds the nanoseconds (`VALUE fn::at_ns(...)`
in a workspace, the same expression inline on the platform database), and
the index that the range used moves onto that companion,
same index name. The query compares the companion:
`at_ns <= time::nano(<datetime>$bound)`. Nanoseconds, not milliseconds: the
rows that show the bug are two instants in one millisecond, and truncating
to milliseconds would make those one instant.

**Why not per query.** The mail workaround (`state = 'waiting'`, then the
field in Rust) is sound only where an equality already selects a small set.
`tenant_expires`, `demo_lead_at`, the door's counts, `clock_line_of`,
`mfg_state_centre`, `mfg_run_stopped` and `equipment_booking_starts` have no
such equality. Dropping the index and comparing the field is a table scan,
and the scan is the hot path of a sweep. `WITH NOINDEX` would be the same
choice under another name.

**Why the companion, not a new type on the column.** Storing a datetime
always re-encodes with `AutoSi`. A fixed-width text inside a datetime column
does not survive the index. Changing the column to an int would break every
reader.

**The migration.** A `VALUE` is computed on write and stored. Redefining it
does not touch rows already there, and redefining the index indexes what is
stored (ADR 0014's schema path, `schema.rs`). Below `-- recompute`, each
table is `UPDATE`d `WHERE` the companion is none, with no `SET`. A write
recomputes every `VALUE`; the second time the `WHERE` matches nothing, so a
later edit of the file writes no row. Append-only and version events allow
that one fill and no other write: the companion was none and, where the
source instant is optional, the instant itself did not change. A row whose
instant stays none still requires its version bump. `DEFINE` stays above the
marker. The number of the schema does not move; the file's fingerprint
applies it.

The mail drain goes back to `mail_due`. The Rust filter from `d531fe26` is
the workaround this replaces.

Order-by on a datetime, and an index that is only used for equality or for
`ORDER BY`, stay on the datetime. The value's own order is chronological.
This decision is about ranges.

## SurrealDB 4.0.2

New datetime indexes now sort chronologically. From index format 4 onward
the key holds whole seconds and subsecond nanoseconds as ordered integers
(`surrealdb-expr-4.0.2/src/val/datetime.rs:294-318`). Older indexes can still
have text keys. The platform keeps its nanosecond companions.
`datetime_and_nanosecond_indexes_both_find_the_whole_millisecond` checks
that the datetime index scan and the companion query now both return only
the earlier row in the example above.
