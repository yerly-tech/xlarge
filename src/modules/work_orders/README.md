# work_orders

Jobs given to one person or several (spec 110): written with a kind, a
priority and a due day, numbered IS-2026-0001, begun, asked to be closed
with what was done, and closed by somebody other than whoever asked, or sent
back with a reason; their people told on the bell, the overdue ones banded,
a person's open ones on their staff card, and the quality records that name
one listed on it.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | nothing; uses employees, equipment and quality |
| Schema version | 2 |

## The rules the database keeps

- A job belongs to its creator's company and uses that company's number series.
  Lists, calendars, figures, published reads and linked people or instruments
  stay inside that boundary (spec 199). The people given a job, the instrument
  it names and the quality record it is linked to are of the job's company.
- A job moves open → in progress → waiting → closed, waiting back to in
  progress, or to cancelled from any state but closed; any other move is
  refused (`work_orders.not_now`).
- A closed or cancelled job takes no change (`work_orders.final`), and no
  job is deleted (`work_orders.kept`).
- Whoever asked for the close does not close it (`work_orders.needs_another`).
- Every change moves the version by one; a write at another is refused.
- The people are accounts, each once, at most twenty; the number is unique.

In Rust, with the reason: who may move a job (a person on it, or a manager)
needs the session's role, which the database does not hold.

The client sends spec 032's `Idempotency-Key` on the create: a repeated
submit with the same key writes no second job or `IS-` number.

`tests/company.rs` proves two companies' jobs, people, raw record-session writes
and the migration of old rows.
