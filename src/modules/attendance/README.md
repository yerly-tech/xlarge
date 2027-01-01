# attendance

Leave, shifts, the roster, handovers and the time clock (spec 112), for the
people who sign in.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | nothing |
| Schema version | 10 |

Annual leave spanning New Year counts against each year's balance for
the working days in that year. The two shares add up to the approved days.

## The rules the database keeps

- A leave request is asked, then approved, refused or withdrawn once; it ends
  no earlier than it starts and is never deleted.
- A person is on one shift a day (the roster row's key); a shift's name is
  one.
- A handover is acknowledged once.
- A clock line is never changed or deleted, and put right once.
- Every change of a request moves its version by one.
- A resource calendar names a person, a work centre, or the workspace, and
  only one of those. Its hours are the spans of each weekday, less the
  lunch, in its time zone. A flexible calendar counts its hours a day on
  those weekdays instead. Leave on the calendar removes those hours.
  Asking for leave, and a clock week with no roster, count from that
  calendar. With none, the workspace's working days stay Monday to Friday
  unless the owner changed them.
- A work row is a day, a type and hours, drawn from the roster, approved
  leave and hours logged on a project. A day that overlaps is marked. The
  row is not pay, and payroll does not read it.
- A statutory annual-leave grant is unique for its person and hire anniversary,
  is never deleted, and keeps its completed service, age band, base days, age
  minimum, final days, author and source. The grant, annual allocation and annual
  balance are written in one transaction. Allocation and balance days are added
  to what is already there, never replaced; approved leave is untouched.

In Rust, with the reason: no two live requests of a person overlap, and one
clock-in is open at most — rules over several rows, held by moving the
person's own row first in each transaction (`attendance_turn`), which the
database cannot say as one assertion.

## The hours of a day and of a week

Overtime (`overtime.rs`) and the clock read the same lines by the same rules.
Nothing is stored, so a correction changes the answer, and a line is never
rewritten.

- **A shift belongs to the day it began**, also the hours after midnight. In
  22:00, break 00:30, back 01:00, out 06:00 is one shift of the first day.
- **A shift ends by the end of the day after it began.** With no clock-out by
  then it stops at the midnight of its own day; a clock-out pressed days later
  does not stretch it.
- **A break longer than eleven hours ended the shift when it began.** What
  follows is a new shift on its own day, whether the person pressed "back" or
  a manager corrected it to "in". In 08:00, break 12:00, the next day back
  08:00, out 17:00 is four hours and nine. Eleven hours is the rest the law
  puts between two shifts (`clock::REST_BETWEEN_SHIFTS`), counted in hours
  that passed, so a night the clocks change does not move it. Once a break is
  that long the person is out: the clock offers "in" beside "back", the kiosk
  checks them in, and the presence list no longer says they are here.
- **A day's overtime is what is past the daily minutes.** It is in every range
  that has the day.
- **A week is judged whole, Monday to Sunday, whichever range asks**, and its
  overtime, what is past the weekly minutes and not already a day's, belongs
  to its Sunday. A range that has the Sunday has all of it; a range that stops
  on the Saturday has none. Months that follow each other therefore pay every
  week once: Monday 28 September to Saturday 3 October is October's.

Payroll requests the roster together through `published::overtime_of_people`.
It can include the final week for someone leaving or the unpaid balance of
a previous week. For old payrolls the clock uses the write time of each
press and correction. Older records carry this time in the server-generated
ULID. For an ordinary press its recorded instant also dates the press.
A correction's shift time alone cannot date the edit.

## Statutory annual-leave entitlement

`entitlement` is the pure Turkish annual-leave policy in spec 205. Service is
counted from the recorded hire date and a grant is due only on its anniversary:
one through five completed years grant 14 days, six through fourteen grant 20,
and fifteen or more grant 26. The fifth anniversary therefore grants 14, the
sixth 20 and the fifteenth 26. No monthly or pro-rata entitlement is calculated.

An employee aged 18 or younger (before the 19th birthday) or aged 50 or over on
the anniversary receives at least 20 days; this minimum never reduces the
26-day band. The calculation uses the recorded birth date. A missing birth date
returns an explicit incomplete result, never an assumed age. A 29 February hire
anniversary falls on 28 February in a common year and on 29 February in a leap
year. Worked-date unit tests cover the band boundaries, the days around the 18th
and 19th birthdays, the 50th birthday, missing information and leap-day hires.

The daily `personnel.annual_leave` job and an administrator's manual run both
call `personnel.accrue_annual` for the workspace's current day. Only anniversaries
due that day are granted; activation creates no historical rows. Personnel composes
the run through the three modules' published doors: employees supplies hire dates,
personnel supplies birth dates, and attendance calculates and writes the grant. A
missing hire or birth date is returned as needing information.

Missed years are explicit: `personnel.preview_annual_catch_up` shows every grant
from a stated first unaccrued anniversary through today, and
`personnel.catch_up_annual` applies that selection. The unique person/anniversary
record makes retries and overlapping daily, manual and catch-up runs idempotent.
Each durable `leave_accrual` row records the calculation and whether its source was
daily, manual or catch-up; the birth date is not copied. Integration tests prove
retry and concurrency behaviour and preserve existing allocations, balances and
approved leave.

The HR history opens the recorded calculation, source, author and effective day
count for every grant. `leave_accrual_correction` holds one explicit correction
or withdrawal per grant, with its reason and author. Its write and the additive
allocation/balance adjustment share one transaction. Neither the original grant
nor its correction can be deleted, and a later due run cannot recreate a
withdrawn anniversary.
