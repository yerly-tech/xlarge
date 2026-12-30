# equipment

The one register of instruments and assets, the maintenance done on them, and
the plans that raise routine work on its day. Calibration names an instrument
from here and describes none of its own: the previous system let an instrument
live in the maintenance register, the calibration register or both, with
nothing reconciling them.

Every instrument belongs to one company, published as `equipment.company`. Its
plans, requests, faults, meter readings, bookings and parts inherit that company;
stages and teams are per
company, and tree and booking lock rows are per company too. Published lookups
return nothing across the wall. Rows written before this boundary migrate to
the first company, `company:the` (schema 8, spec 199).

| | |
|---|---|
| Edition | community |
| Group | master data (shown under Maintenance and calibration) |
| Depends on | employees (who does the work) |
| Schema version | 9 |

## The register

An instrument has a **code** — what is painted on it — unique in its company
whatever its case, Turkish letters included, archived ones too, and never
changed once issued. It has a name, and optionally a category, a serial number,
a location and a **parent**: the chromatograph a detector is part of.

**The tree has no loop**, including while two people write: nobody is their
own parent or their parent's parent. The rule walks upwards from the new parent
inside the write, refuses a line longer than sixty-four levels rather than pass
it unlooked-at, and every change of parent writes the instrument company's tree
key, so two such changes in one company collide and the second run sees the
first's edge (ADR 0014, idiom 12). Raced forty times in
`two_people_closing_an_asset_loop_at_once_cannot_both_win`.

There is no work-centre column: manufacturing will point here, not the other
way round.

## Maintenance work

A request is for an instrument in use. It is born **new**, a repair
(`corrective`) unless a plan raised it, and with no days on it. It moves
new → in progress → done, or to cancelled from either of the first two, and
nowhere else. Each step writes the workspace's day it was taken on — nobody
types it — and a day once written never moves; a request that was closed gains
no day afterwards. A move is guarded by the state the caller saw, so somebody
who moved it first leaves this caller with nothing to move.
A part used for maintenance leaves its shelf in the same write that lists
it on the request.

The person who does the work is an employee's card of this workspace, named by
the name `employees` publishes.

A maintenance team looks after an instrument. A request that does not name a
team is given the instrument's team: the one a person asks for, the one a plan
raises, and the one a fault opens. Parts taken while the work is open leave
the shelf; they are not added to the request's cost. An instrument can be
assigned to an employee.

## Plans

A plan is routine work on an instrument, every so many days, with the day it is
next due. **The hourly run** (`equipment.raise_due_requests`, declared when the
module is granted and declared again at every boot, so its schedule is this
build's and not the one the workspace happened to be given) raises a preventive
request for every plan that has come due
— every missed day is caught up — once: the request's key is the plan and its
due day, so a second run, a second server or a person pressing it too raise
nothing more. Inside its own write it looks again at whether the plan and its
instrument are still in use and still due.

**Finishing** a plan's request counts the next due day from the day the work
was done. **Cancelling** does not: a cancelled service is a service not done,
and the plan stays due until somebody reschedules it.

"Due" is the workspace's day, not the server's (ADR 0014, idiom 19).

## An instrument's screen

A row of the register opens the instrument (`equipment.item`, spec 009): its
name, category, serial number, location and the instrument it belongs to are
each corrected by clicking the value at the version the screen read; the code
that labels, calibrations and results name it by is only read. Archiving and
restoring are offered in turn, and its history is read back from the audit
chain.

## Nothing is deleted

Not an instrument, a request, a plan, a fault, a reading, a booking or a key. An instrument is
archived; its requests, plans and calibration stay.

## Faults

Anybody signed in, staff included, says something is broken
(`equipment.report_fault`, permission `equipment.own`): a title, and if known
the instrument, the place, how bad it is (`low`, `medium`, `high`,
`critical`; medium unless said), a description, and whether it stops the
instrument being used. The reporter is the session. A fault is born
`reported` and moves reported → acknowledged → in progress → resolved, or to
resolved from any open state, at the version the screen read; resolving
stamps the instant once and tells the reporter, and a resolved fault is
closed. From an open fault that names an instrument, triage opens its work —
one corrective request with the fault's title, a priority from its severity
(low → low, medium → normal, high → high, critical → urgent), linked, the
fault seen — or puts it with work already open for the same instrument; a
request may carry several faults. The list sorts open first, critical before
low, then the newest, and narrows on the server. The managers are told of an
open fault that stops an instrument (`equipment.fault_stops_use`, declared).
Triage, editing and resolving are `equipment.write`.

## Meters

An instrument may count hours run, cycles or kilometres, chosen on its card
and fixed once it has a reading. A reading is stamped by the server, never
lower than the last one still counted, and struck out with who and why when
it is wrong — the last counted one, since a too-high reading blocks every
honest one after it — never changed or deleted. Two readings of one
instrument at once meet on its key row (`equipment_key`), so the second, run
again, sees the first. A plan may also fall due by its meter, every so many
units beside its days, whichever comes first: a new meter interval takes its
first mark from the last reading still counted, and with none it waits; the
hourly run raises one preventive request when the last reading reaches the
mark, carrying the mark and the day it was raised. A plan has at most one
open request, whichever way it fell due (`open_plan`, a unique key only open
requests carry). Finishing it moves both marks: the day from the day the work
was done, the meter from the last reading.

## Cost and reliability

A request carries what its work cost, a decimal in the workspace's base
currency, never negative, said while the work is in progress or once it is
done (on the move form, or `equipment.set_cost`); the value it replaced is in
the chain. Nothing derived is kept: `equipment.reliability` works out, when
asked, each instrument's requests and their cost — a request with no cost
counted and adding nothing — and the same with every part below it, over all
time or between two days the work was done; and over the last 30, 90 or 365
of the workspace's days its failures (stretches of a fault that stops it, two
at once being one, one begun before the window counting its part, an open one
counting to now), MTTR, MTBF and availability, to two places, half away from
nought. An instrument's screen shows its own line over 90 days.

## Bookings

An instrument is booked from one instant to another, for a purpose
(`equipment.book`, `equipment.write`), the times typed and shown where the
workspace is (`clock::instant`): half past two in New York is 18:30 UTC. A
booking runs up to its end and not including it, so two back to back do not
overlap. It is refused when it overlaps another live booking of the
instrument, when the instrument is put away, when it is out of service (an
open fault says it cannot be used), and when it is already over by the
workspace's clock; one already under way is not. A booking made before its
instrument stopped is kept, and marked out of service when read — nothing
stores the mark. Every booking writes the instrument's key row, and so does a
fault that starts or stops stopping it, so two bookings of one slot, or a
booking beside the fault that stops its instrument, collide there and the
second, run again, sees the first (`just rehearse equipment`). A booking is
cancelled, never deleted, at the version read, and frees its time; a booker
whose booking somebody else cancelled is told. `equipment.bookings` shows the
live bookings of the coming thirty days, the soonest first, narrowed to one
instrument; an instrument's screen shows its own, its open faults, and a form
to book it.

Where calibration is granted, its before-hook refuses a booking that starts on
a day its lock denies the instrument, with the lock's code and due day; an
instrument nobody put under calibration is booked. Calibration also hangs, in
the bookings screen, the coming bookings during which a calibration falls due:
a warning that refuses nothing.

## How soon, and a week ahead

A maintenance request says how soon (`low`, `normal`, `high`, `urgent`;
normal unless said). The seeded warning `equipment.plan_due_soon` tells the
managers a week before a plan falls due, once per plan and due day; it is
declared rather than sown, like calibration's.
