# employees

The people who work in a workspace, whether or not they ever sign in, and the
positions they hold. A laboratory result, a calibration, a stock move and a
maintenance job all name a person, and this is where the person is.

| | |
|---|---|
| Edition | community |
| Group | master data |
| Depends on | departments |
| Uses | attendance, for the working calendar, where the workspace has it |
| Schema version | 9 |

## What a card keeps, and what it does not

What a card keeps is the decision of 2026-09-18, made field by
field against Turkish data-protection law (KVKK):

| Kept | Why |
|---|---|
| name | every screen names the person |
| work phone | the directory is how colleagues reach each other |
| position, department, manager, the department they head | the org chart |
| the day somebody was hired, the day they left | when the retention period starts |
| the account they sign in with | the fact phase 3's laboratory gate stands on |
| who made the card | read through a link, never copied |

Not kept on the card at all: blood group, birth date, emergency contact,
education, free notes, photo, role, e-mail, national id, IBAN, address. Salary
is not a column of the card either. The wage, in whole kuruş, is the
contract's (spec 178): the days it covers, the kind (fixed term, open-ended
or part-time) and the working calendar. A workplace (an office, a branch or
a home) and a leaving reason are named on the card. A tag is a name in
a catalogue (`employee_tag`); a card carries many, each once
(`employees.set_tags`), and the employee list narrows to one tag. An hourly cost is not
salary either. It is typed by hand on its own row (`employee_hour_cost`): a
whole number of kuruş for one hour, from a calendar day
(`employees.set_hour_cost`). The rate in force on a day is the latest start
day on or before it. Nothing derives it from a contract or a pay card.
Timesheet and manufacturing read it through `published::hour_cost`. A field
nobody stores is a field nobody has to protect or erase. Spec 118 added some of the rest
the way that decision said, outside this table, each with its own access rule
and retention: a work e-mail, the birth day, an emergency contact, the schools,
notes and a photo in `personnel` (read by the person and HR alone, the
emergency contact cleared once they have left), and the blood group in `ohs`,
the health file (read by the health readers the owner names alone). Both hang
on the card's screen and are still not columns of this table.

A payload in the previous system's shape — with a blood group or an emergency
contact in it — is **refused**, not quietly ignored. Ignored would still have
written it into the audit chain, which nothing can ever be erased from.

## The work phone is personal

Every action of this module declares the phone personal (`ActionDef.personal`).
The audit chain records that it was set, cleared, changed or left alone — never
the number — and a hook of another module is never handed it. When somebody
leaves, the phone is cleared in the same write, and the database refuses a
phone on a card that has left.

The name is **not** personal in that sense, on purpose: the audit chain keeps
who was written and changed, and the e-mail of whoever did it, for good. That
is what makes the chain worth trusting in a system that holds money and
laboratory results, and it was accepted knowing so. Takeouts and
backups are whole copies of the workspace and carry what was there when they
were taken.

## Who sees what

| Action | Who | What |
|---|---|---|
| `employees.directory` | everybody | name, work phone, position, department, manager |
| `employees.list`, `employees.get` | owner, manager | the whole card, with the days and the account |
| `employees.create`, `update`, `leave`, `rehire` | owner, manager | |
| `employees.link_user` | the owner, signed in in person | which account is whose |
| `employees.head_of` | everybody | who heads a department |
| `employees.name_head` | owner, manager | name the head, or nobody |
| `employees.unlinked_accounts` | owner, manager | accounts nobody can place |
| the position actions | owner, manager | |

The directory answers from an allow-list and never returns the row, so a field
another module adds to this table later is not in it until somebody names it
there. `the_directory_can_never_return_a_salary_a_blood_group_or_a_birth_date`
adds such fields and proves it.

## The account link

The previous system matched a person to an account by e-mail, and every account
whose address did not match slipped past its laboratory gate while the gate
looked enforced. Here the link is a fact somebody states:

- only `employees.link_user` writes it, and only the owner, in their own
  session — not the machine, not an agent carrying the owner's authority;
- `employees.update` has no field for it and refuses a caller who sends one,
  and a card cannot be born with one;
- one account is at most one card, and any number of cards have none.

Phase 3's laboratory asks which card an account belongs to through
`published::of_user` and records that card on every result it enters — so a
link changed later moves nobody's name off a result already signed. Attendance
reads current linked cards and their hire dates through
`published::annual_leave_staff`; no other staff-card field is exposed for that
calculation. Schema
guards and scheduled bell rules read `employees.user` through the published
field because they run inside the database and cannot call that Rust lookup.
An account on no card enters no result.

`employees.unlinked_accounts` lists the accounts that can sign in and have no
open card: somebody nobody has placed yet, or somebody who has left and whose
account is still open (`left`). It reads the platform's published account list
and never the account table.

## A person's own screen

A row of the employees list, or of the directory for whoever may read cards,
opens the person's card (`employees.card`, spec 009). There is no Edit button:
the name, the work phone, the position, the department, the manager and the
hiring day are each corrected by clicking the value, one field at a time at the
version the screen read, through `employees.update`. The leaving day, the
account and who made the card are each somebody's act and are only read there.
Beside the card are the people who report to this person (`employees.list`
with `reportsTo`), and under it the card's history from the audit chain,
linking an account included.

The header offers leaving to somebody who is here and coming back to somebody
who has left, and linking an account to the owner.

## Who heads a department

A department's screen names its head and lists its people, and both are this
module's, hung in the department's `people` slot (`employees.department_people`,
ADR 0025). Who is in it is the directory narrowed with `inDepartment`, so
everybody who may read the directory sees exactly what the directory shows;
an owner or a manager also opens a person's card from it.

The head is kept on the head's own card (`heads`), beside the department and
the manager, because a department cannot link to a card without depending on
this module. The unique index is the rule that a department has one head, and a
person heads one department at most. `employees.name_head` names the head, or
nobody, in one write that takes it from whoever held it; somebody who already
heads another department is refused rather than moved off it without a word.
Leaving takes the headship with it, and the database refuses a head who has
left. The card shows the department its person heads, and naming a head is in
that card's history.

## Leaving, and coming back

`employees.leave` writes the day, archives the card and clears the phone, in
one write; the database refuses any of the three without the others, and a
leaving day before the hiring day. It does not close the account: the account
is the platform's, and the report above shows it until somebody does.
When only one side is closed, the card and the account link to the other
side for someone who may close it.

Work pickers use `employees.available` for staff names and
`employees.with_account` for inspections. They exclude leavers and people
whose linked account cannot sign in. Account pickers for work also exclude
people whose staff card is archived. The directory and existing records keep
their names.

**Four eyes** (spec 118): where the owner turns on `employees.settings`'
"leaving waits for a second yes", `employees.leave` writes nothing and asks
instead (`employees.leaving`, a manager by default); the effect in
`approvals.rs` writes the same day, archive, phone and head in the decision's
own transaction, and the asker cannot decide it. Only the owner turns it on
or off.

`employees.rehire` reopens the same card, clears the leaving day and writes a
new hiring day, never one before they left. The earlier days are in the audit
chain. The phone stays empty until somebody sets it.

Nothing is ever deleted: not a card, not a position, not the reporting-line
row. Erasure after the retention period (ten years by default, set per
workspace) arrives in phase 6, once, for every module that holds personal data.

## The reporting line

Nobody manages themselves, and a reporting line never comes back round
(`docs/invariants.md` 550, 551). The event walks upwards from the new manager,
inside the write's own transaction, and refuses a loop. A line past the walk's
bound of sixty-four is refused rather than passed unlooked-at.

**Two writers.** A read inside a transaction takes part in no conflict (ADR
0014, idiom 12), so "A under B" and "B under A" saved at the same moment would
each see no loop. Every change of manager therefore also writes one row per
workspace, `employees_reporting_line:only`; two such writes collide, the loser
is run again, and its second walk sees the winner's edge.
`two_people_closing_a_manager_loop_at_once_cannot_both_win` races it forty
times. The row is made when the module is granted, so two first changes race on
a key that already exists.

**The org chart** (`employees.org_chart`, spec 118) is read from these links,
never kept: everybody still here, from those with no manager here, each after
their manager and those at a level by name, set in by depth so a phone draws
the same tree as a list. Somebody who has left is not on it; those under them
stand at the top until another manager is named.

## Positions

A position has a code (upper case, unique in the workspace, archived ones
included, never changed once issued), a name, a collar — white, blue or other,
and anything else is refused rather than turned into "other" — and a place in
the list. Thirteen defaults for a laboratory and production workspace are sown
once, when the module is granted; each code already there is skipped, so two
grants at once still leave thirteen.

## The rules the previous system kept, and what happened to them

`module.toml` lists all thirty-two, held, deferred or refuted with a reason.
The refuted ones: the birthday count (no birth date is kept), the full-replace
update that erased what it was not given (contract rule 17 instead), the
creator guessed from the audit log (the creator is written), the silent no-op
on a missing card (it answers `employees.not_found`), the industry presets (one
list; a sector's data is a vertical's), and objectives (their module is
dropped).
