# service

Jobs at a customer's site (spec 090): planned for a time, given to a
technician, rescheduled and reassigned while open, started, their parts off a
technician's van and their labour written, completed once with a note, and
their chargeable lines invoiced once.

| | |
|---|---|
| Edition | community |
| Group | commercial (My jobs today is under daily work) |
| Depends on | partners, products, tax, currency, stock; uses sales and invoice |
| Schema version | 2 |

## The rules the database keeps

- A job is numbered once (`SRV-2026-0001`, the workspace's gapless series).
  Each company has its own series; the first company keeps the original key.
- It moves planned → in progress → completing → done, or is cancelled from
  planned or in progress; completing goes back to in progress when a part is
  short; nothing else (docs/invariants.md 1098, 1099).
- Its lines change only while it is planned or in progress; completing writes
  a note, never an empty one (1122); done or cancelled, nothing changes but
  the invoice it is given once (1072); a job is never deleted.
- Every write names the version it read. A company-narrowed session can read
  or change only its own company's jobs (spec 189). Its parts come from a shelf
  of that company; another's is refused (`service.no_such_shelf`), and the shelf
  a new job starts with is the company's first.

## The rules in Rust

- A new job is planned at the instant typed where the workspace is, on that
  day, at the customer's address unless another is written, from the first
  of stock's own places unless a van is named (1117).
- A technician starts, adds lines to and completes their own jobs, and moves
  their own within its day; a manager or the owner plans, gives, reschedules,
  cancels and invoices. The technician a job moves to and from is told.
- A part is a product at its list price and VAT rate unless others are given;
  labour is hours in quarters at a rate; either is charged or not.
- Completing records each part's progress and the shelf balance before its
  move. A stopped call resumes without issuing or putting back a part twice;
  every update checks the version read. A short part puts the parts already
  issued back one at a time, and a failed put-back can be retried before the
  job returns to in progress.
- A job is given to somebody of its company.
- The invoice: a done job's charged lines become a draft of the job's company
  through invoice's `draft_in_company`. The job names that draft before it is marked as the invoice, so an
  interrupted mark is resumed with the same draft rather than making another.
- Another module may ask whether an account is the technician on a job
  that is not cancelled for an item (`published::named_on_item`). The item
  is the job's words, or a used line's name or code, with case and the
  space inside the words folded. A cancelled job does not count.

## Screens

Service jobs; a job (its card corrected in place while open, Start, parts,
labour, Complete, Cancel, Make the invoice); the technicians' days (each
technician's open jobs for a week); My jobs today, at a phone's width.

## Tested

`tests/rules.rs` (each rule tried and refused, the parts and the journal
after the posting run, a part short, interrupted issue and put-back recovery,
two workspaces and companies, eight completions at once, bounded calendars), `src/apps/server/src/service_walks.rs` (planned to invoiced once) and
`src/apps/web/tests/service.spec.ts` (at a phone's width and a laptop's).
