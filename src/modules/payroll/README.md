# payroll

Payroll (spec 130): the rates a payroll uses, each a row with the days it is
in force and accepted by the workspace's owner; pay cards; a month's run
worked out to the cent; payslips; and the books told on close.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | employees; uses attendance for the working days meal and travel are paid for, and for overtime |
| Schema version | 9 |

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
  month's thirty. Only a person with no card on the month's first day is a
  hire inside it, paid their own days of thirty. Meal, travel and disability
  are the card's in force on the month's last day.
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
- The line says so: `overtime_weeks_until` is the last day a week could end on
  for its overtime to be in it. The month after starts from the day after.
- **Somebody who leaves.** When a person's last employment contract ends in
  the week the month's end divides, no later month pays them, so that month
  pays the week, and `overtime_weeks_until` is its Sunday. Without an end day
  on a contract payroll does not know it: the person who runs it types the
  hours' pay beside the wage.
- Who joins inside such a week has the days they worked judged with the rest
  of that week, in the month it ends.

**The first payroll after version 9.** Before it, each month judged only its
own days of a divided week. A closed payroll keeps its figures, so the month
after has to know what was paid. It reads that from the closed line: one with
no `overtime_weeks_until` was worked out the old way. For the week its month's
end divides, what the days in that month came to by themselves is worked out
again and taken off the whole week, never more than the overtime the line paid.
So the week is not paid twice, and what the old way left out of it is paid now.
In most weeks the old part is nothing, and the whole week's overtime is paid.

This holds because no line of the old kind can close any more: a month worked
out before the update and still open is refused at closing
(`payroll.weeks_changed`), goes back to a draft and is worked out again. The
stored field is the only sure way to tell: the hours alone can be the same
under both rules. A week left out between two months that were both closed
before the update stays as it was closed. `tests/weeks.rs` walks each of these.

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
- A run is neither reviewed nor closed while an earlier month of the same
  company and year is still open (`payroll.earlier_open`, naming it): the
  earlier month would otherwise be left out of the year cumulative tax base.
- An earlier month is not run once a later month of its company and year is
  closed (`payroll.later_closed`, naming it).
- A run does not close on lines worked out against a year base that has
  changed since: an earlier month closed after it was worked out
  (`payroll.prior_changed`). It goes back to a draft and is worked out again.
- Each of these is checked in the transaction that moves the run, and every
  create, review and close of a company's year writes `payroll_year` first,
  so two of them at once cannot both pass on what the other has not yet done.

- A closed month stays as it was closed. Where its exemption was counted from
  before the person started, its income tax was too low: working a later month
  out says so on the line and the run (`tax_short`, each month and its amount,
  this year's and last year's), and puts nothing right by itself.
- A run keeps the closed months it was worked out on (`closed_before`) and does
  not close once another has joined them (`payroll.prior_changed`).

## The books

Closing writes one `books::Due` (`payroll.closed`) in the same statement:
the cost to the employer, the tax withheld in `vat` and the social security
in `other`. The accounting profile posts debit 770, credit 335 the net, 360
the tax and 361 the social security. A run with no line is not reviewed,
so it never closes.

## Keeping

Pay cards and payslips are their person's and a legal record, kept 10 years
(`legal_years = 10`): erasing the person leaves them until then.
