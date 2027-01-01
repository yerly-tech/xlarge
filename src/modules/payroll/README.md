# payroll

Payroll (spec 130): the rates a payroll uses, each a row with the days it is
in force and accepted by the workspace's owner; pay cards; a month's run
worked out to the cent; payslips; and the books told on close.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | employees; uses attendance for the working days meal and travel are paid for, and for overtime |
| Schema version | 10 |

## No rate in the code

Every value a payroll uses is a `payroll_parameter` row: a rate's key, its
value, its first and last day, how often it changes (yearly, every six
months, by law), where it was read and whether only a secondary source said
so. The keys are names (`rates::KEYS`); none has a value here. The product
offers a file of a year's rates (`rates/tr-2026.toml`,
`rates/tr-2027.toml`, from Yerly Tech's research, every row with its source's address, two marked secondary);
loading it writes rows nobody has accepted. Where a row already there has
another value than the file, the list and the row show both
(`fileValue`), and `payroll.take_rate` puts the file's in its place for the
days after the last closed month: the closed months' days stay a row of the
old value, accepted by whom it was, and the new row waits for the owner. **A month whose rates are not
all accepted, or not all there, does not work out**: the owner accepts a
period (`payroll.accept`).

A file may hold a year that is not all published. What is missing is under
`awaited`, by name and with who publishes it, never with an estimate:
`payroll.awaited` lists it on the rates screen, and a month that needs one is
refused by the figure's name (`payroll.rate_awaited`), a meal's or a travel's
exemption too when somebody is paid one. A later version of the file moves the
figure to a row; loading it again writes the new rows alone.

## The working

`working.rs`, pure Rust, every figure rounded half up to the cent:

- The month is cut wherever a rate changes inside it, and each piece weighed
  by its days: its share of the pay, the base of social security between the
  minimum wage and the ceiling (its multiple), each share at that piece's
  rate, the treasury's discount where the owner says the workspace takes it.
- Pay under the minimum wage is insured on it. The worker's own premiums are
  on what they earned; both shares of the difference are the employer's (law
  5510 art. 82, and law 4447 art. 49 for unemployment insurance), inside
  `employer_sgk` and `employer_unemployment`. The treasury's discount is
  never taken from them.
- The income tax is the year's tariff (the month's last day's) on the
  cumulative base of the year's closed months and this one; the minimum
  wage's own tax, on the minimum wage's own cumulative base, is exempt, never
  more than the tax. That base counts the months the person was in this job
  this year (`exemption.rs`; Income Tax General Communique 319, article 6,
  examples 7 and 8): the months with a line of theirs in a closed run, and
  before the company's first closed month of the year, the months from the
  staff card's hiring day, or the first pay card where the card names none.
  A break counts in neither base. The stamp tax on the minimum wage is exempt the same
  way. Meal and travel in cash are exempt up to their rates a working day.
- A card begun inside a month splits it: a later card
  pays its own days on the calendar, the earlier card the rest of the
  month's thirty. A partial month pays the calendar days covered by
  employment and a pay card, including the leaving day. A return skips
  the gap. Meal, travel and disability use the last paid day's card.
  Typed days are kept, with a warning if they exceed the days covered.
- Where an employment contract covers a card's last day in the month, that
  contract's wage is what that card's days pay: whole kuruş, read as lira.
  The gross stored on the card is used only when no contract covers that
  day. A card on the screen shows the contract that covers the card's own
  first day. Meal, travel and disability stay on the card. A pay card is
  still never changed.

## Overtime

The hours are attendance's (its README has the rules for a day, a week and a
forgotten break); the pay is those hours at the person's hourly cost and the
rule's multiplier, inside `extra`.

- A day's overtime is paid in the month the shift began. A week is judged
  whole, Monday to Sunday, and its overtime is paid once, in the month the
  week ends. Six days of 08:00-16:00 from Monday 28 September are three hours
  in October's payslip and none in September's.
- If the last contract ends in the part of the week before month end,
  that month pays the week. A follow-on contract already on file means
  the person is staying. Someone joining during the week contributes
  only the hours they worked.
- Each calculation stores the weekly minutes paid for the week crossing
  month end in `overtime_week.paid_minutes`, including zero. The next
  payroll for that employee subtracts all payments for that Sunday across
  companies, with a floor of zero, even if the later month closed first.
  If a closed line has only a combined carry for two weeks, each possible
  week is credited up to that total to avoid paying twice.
  This covers corrections and a new contract entered after closing.
  A closed line never changes.
- The balance follows the employee across companies, New Year and gaps
  in payroll. Other weeks ending in skipped months stay skipped.
  The payslip mentions a divided week only if it includes weekly overtime
  from one, whether brought forward or paid early.
- When two companies run the same month for one person, each pays the
  same clock hours, but they share the weekly overtime of a divided week.

**Upgrading from version 8.** Older months counted just their own days of
each week. For a closed line without the weekly figure, attendance replays
the original month using the presses and corrections written by the run's
last calculation (`worked_at`). A correction replaces its target from the
time it was written, even if the corrected shift moved to another week.
The replay must reproduce the closed month's total overtime.

Missing or tied timestamps, incomplete records or a total that no longer matches
can prevent an exact breakdown. In that case payroll reserves up to the
old line's entire overtime against the divided week. This can leave an
amount unpaid. Check the names and week starting dates shown on the run
against the earlier payslips before closing. Older runs did not preserve
the overtime limits, time zone or account link. Changes that produce the
same monthly total can be undetectable. Old server IDs date writes only
to the millisecond, and a write concurrent with calculation can fall
between the clock read and the stored calculation time.

Open runs with old lines must be worked out again before closing
(`payroll.weeks_changed`). Weeks between two already closed months stay
as paid. See `tests/weeks.rs`.

## The rules the database keeps

- Two rows of one rate never overlap (both writers meet on `payroll_key`);
  an accepted row is never changed.
- A pay card is never changed: a later one takes over.
- A run moves draft -> reviewed -> closed, or is cancelled before it closes,
  each move at the version read; a company has one run of a month not
  cancelled (`payroll_month`, unique on company and month). A reviewed or
  closed run's lines are frozen.
- A person's company session reads the runs of its companies and writes none:
  a run is made, moved and closed only by the module's actions, so it does not
  close without telling the books. Server code on the editor connection is not
  held by this; there it stays the actions' rule.
- Earlier open months block review and closing (`payroll.earlier_open`).
  Within a company, a later closed month blocks an earlier run
  (`payroll.later_closed`). With attendance these checks span years.
  Otherwise they apply within the tax year. Create, review and close write
  the company's lock row in `payroll_year` before checking the order in
  the same transaction.
- A change in the annual tax base or the set of earlier closed months
  requires a fresh calculation (`payroll.prior_changed`). Each line also
  keeps the IDs of that employee's closed payslips across companies.
  Closings write the same lock row per employee and compare those IDs
  again before posting.

- A closed month stays as it was closed. Where its exemption was counted from
  before the person started, its income tax was too low: working a later month
  out says so on the line and the run (`tax_short`, each month and its amount,
  this year's and last year's), and puts nothing right by itself.

## The books

Closing writes one `books::Due` (`payroll.closed`) in the same statement:
the cost to the employer, the tax withheld in `vat` and the social security
in `other`. The accounting profile posts debit 770, credit 335 the net, 360
the tax and 361 the social security. A run with no line is not reviewed,
so it never closes.

## Keeping

Pay cards and payslips are their person's and a legal record, kept 10 years
(`legal_years = 10`): erasing the person leaves them until then.
