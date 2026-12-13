# 0019 — What a thing in stock is worth

**Status:** accepted; amended by [0036](0036-the-moving-average-in-the-books.md) on 2026-10-10: the moving weighted average is kept as goods move, and the books post from it (spec 079)
**Date:** 2026-09-18
**Relates to:** 0007 (a stock movement carries no unit cost), 0014 (how a rule is
kept in the database), 0011 (one door, one check, one chain). Written before the
`stock` folder exists, because a ledger's columns cannot be chosen afterwards.

## Context

ADR 0007 settled the method: **valuation is derived at read time from the
movement ledger, and nothing that can be derived is stored.** That is not
reopened here. This records why it is right, and — the reason this document
exists — the three things it cannot do yet, each with the phase that owes it.

### What the previous system did, measured

Its ledger carried no money at all. `stock_moves` has no cost and no value
column in any of its 170 migrations; the only column ever added to it was
`lot_id`. Cost lived in one side table, `product_costs (purchased_qty,
purchased_value, avg_cost)`, keyed by product, written by exactly three
increment-only upserts: a purchase receipt, a manufacturing completion, a
subcontract return.

Three things about that table matter more than the method it implemented.

**It was not a moving average.** Its own migration header says
*"Tüketimde azalmaz"* — it does not decrease on consumption. `purchased_qty` and
`purchased_value` accumulate every purchase ever made and are never reduced, so
`avg_cost` is a **lifetime purchase average**. Under moving prices, which is the
ordinary condition of a Turkish business, it drifts away from the average cost
of what is actually on the shelf and keeps drifting.

**Nothing ever corrected it.** There is no `UPDATE product_costs` and no
`DELETE FROM product_costs` anywhere in the codebase. The ledger is append-only,
so a correction is a reversing move — and the generic move writer does not touch
`product_costs` at all. A receipt entered at the wrong price was corrected in
quantity and left in money, permanently, with no path back.

**Everything else was derived and this one figure was not.** Rules 229 to 233 of
`docs/invariants.md` say on-hand of a product, on-hand of a lot, availability and
total valuation are all computed from the ledger and never stored. The previous
system was on the right side of this question everywhere except the one column
whose own definition — total purchase value over total purchase quantity — made
it derivable.

So "derived, never stored" is not a preference. It is the correction of a
measured defect.

## Decision

### 1. A receipt records what it cost. A move does not carry a unit cost.

These are different sentences and the difference is the whole of this section.

A **unit cost** is a derivation: value over quantity. Storing one is storing a
figure that can be computed, and it is what went wrong before. A **value** is a
fact about a receipt — what was actually paid for what actually arrived — in the
same way the quantity is a fact about it. Facts are stored; derivations are not.

So a move with an outside end carries an optional `value`, net of VAT
(`docs/invariants.md` 220: VAT never enters inventory cost), and the average is:

```
average cost = Σ value of inbound moves ÷ Σ quantity of inbound moves
```

which is precisely the previous system's own formula, computed rather than kept.

Three things follow, and the third is the point:

- An internal transfer has no value, because nothing was paid. `value` is
  `option<decimal>` and absent is not zero. A move with no outside end is
  refused if it carries one (`stock.value_needs_an_outside`), because a value
  between two of our own shelves is money nobody paid.
- **The value rides the line at our own end of the move, with that line's
  sign.** A receipt writes the shelf's `+100` and the money on it; a return
  writes the shelf's `−100` and the money on it. Written on the other line — as
  it was until the phase-2 audit — a return's quantity is positive at the
  supplier, so the sum that divides counted returned goods as a third receipt
  and the average went *further* wrong with every correction: 100 at 1000 and a
  full reversal answered 3.33 rather than coming back to 10. The rule is kept
  twice, by the writer and by the move guard (`stock.value_belongs_on_a_shelf`),
  and `cost()` sums only lines at an internal place. The guard refuses the
  other sign as well (`stock.value_against_the_quantity`, since 2026-12-13): a
  receipt of −100 or a return of +500 moved the average to a price nobody paid.
- The strict reading — *nothing on a move carries money* — would have made six
  rules this year owes unholdable, because a derivation with no priced input is
  not a derivation. The roadmap said "moves carry no cost" and ADR 0007
  says "no unit cost"; this settles it as the second.
- **A correction corrects the money.** The ledger is append-only, so a wrong
  receipt is undone by a reversing move carrying a negative value, and the
  average moves back by itself. That is the defect above, closed — not by being
  careful, but by there being no stored figure to be wrong.

### 2. Weighted average, and not FIFO — because the warehouse is FEFO

Lot tracking looks as though it makes FIFO free: a lot is unique per product,
every outbound move on a tracked product is checked against its own lot, and
on-hand is already derived per lot, so the move row *is* the allocation. No
layer table, no mutable remaining-quantity.

It is not free, for one decisive reason and two supporting ones.

**Goods do not leave in arrival order here.** The previous system issued lots by
**expiry**, in two independent places, and one of its migrations says so
explicitly for reagents and solutions: `ORDER BY expiry_date ASC NULLS LAST` —
*"FEFO: önce süresi dolan"*. A reagent bought in November and expiring in March
goes out before one bought in January and expiring in December. FIFO would
assert a flow the warehouse does not follow, and every number it produced would
be about a sequence that did not happen.

Supporting: **a lot is not a receipt.** `finding_or_creating_a_lot_by_code_twice_
returns_the_same_lot` is already committed, and the supplier's lot code is the
key — so two deliveries of one supplier lot, months apart at two prices, are one
lot row. A per-lot cost would need a weighted average *inside* the lot, which is
the thing being avoided. And **not every product is lot-tracked**, so FIFO would
mean running two costing engines.

Standard cost is ruled out for a different reason: it needs somebody to set
standards and a ledger to put variances in. A laboratory with one accountant
will not do it, and the previous system never had it.

### 3. FEFO is a rule this product does not yet have, and must

The string `FEFO` appears nowhere in `docs/` or `src/` — only in the previous
implementation, which is not published. The physical issue policy the first customer's warehouse runs on
was not carried forward. It is not a costing rule and it belongs in the `stock`
spec, but it is recorded here because it is the reason FIFO was refused, and a
refusal whose reason is undocumented is a refusal somebody will reopen.

## What this cannot do yet

Three, each with the phase that owes it. Naming them is the point of this ADR.

**The derivation has no input until purchase exists.** Money reaches the ledger
when something is received against a price, and `purchase` is phase 4. In phase
2 a receipt is entered by hand and may carry a value, so the column and the
derivation are built and provable; but the acceptance item
`average_cost_is_computed_from_the_ledger_at_read_time` must be written against
hand-entered receipts, or it asserts zero over an empty table and proves only
the absence of a column. Renaming it to say what it proves is better than
letting it read as more.

**A derivation answers "now", and accounting asks "then".** Rule 338 says the
cost of goods sold for a delivery is the delivered quantity times the average
cost **at the time of delivery**. A derived average is a function of the ledger
as it stands when asked, and every later receipt moves it. This is not a
performance problem and cannot be solved by an index.

The remedy is a **frozen close**: when a period closes, the valuation per product
is written once and is immutable afterwards. That is not a cache — after the
close the figure is no longer derivable, because closing is what fixed it. The
roadmap already half-names this ("a frozen cost snapshot rule") and puts it in
year two; the obligation lands in **phase 6**, and three promises depend on it:
the backlog run that must post identical amounts when run twice, the tie between
total valuation and the 153 stock account, and a locked period whose stock figure
cannot move afterwards. Phase 6 opens by writing that rule or by amending this.

**Nobody had measured an aggregate over a long ledger. Now somebody has, and it
is linear.** ADR 0014 measured point reads and ADR 0017 measured search, vectors
and graph edges; a `SUM` over a growing table had been measured nowhere. It is
now ADR 0014's **seventeenth idiom**, with the numbers: one issue through the
real door costs 87 ms against 5,000 ledger rows, 143 ms against 10,000 and
269 ms against 20,000 — about 13 microseconds a row, on a straight line, with
nothing that flattens it. You cannot page a total, and an index narrows which
rows are read, not how many must be added up.

This matters more than it looked, because availability is already a sum over the
ledger **inside every outbound move's transaction** (idiom 12): ledger length is
in the hot path of every issue today, before costing adds a second aggregate.
The fix is available — `stock_on_hand` already holds the balance for exactly
that key — and idiom 17 records both it and what it costs, which is that an
incremental balance carries an error forward where a sum corrects it. The trade
is not taken yet, on purpose.

`scripts/rehearse/how-heavy.sh` is the measurement, and it is asked for by name
rather than run with the others, because it seeds a full workspace.

**And the rule list contradicts itself here.** Twelve of the thirty cost rules
this year owes assert valuation postings or the reconciliation they produce —
which year one explicitly does not do. Those rows want `v1 = deferred` with P6
named. That is a correction to the table, not a problem with the design, and it
is listed here so that `just module check stock` is not read as a failure of the
module when it reports them.

## Consequences

**Cost follows the product, not the drum.** Full lot traceability whose trace
stops at the money: a recall is free to trace and cannot be priced from stock
alone. Accepted, because the alternative is a weighted average inside each lot.

**An expiry write-off is valued at the product's average**, not at what that
particular drum cost. For a laboratory pricing an analysis this is the number
that matters least and the one it will notice first.

**A wrong price is corrected by a reversing move**, like a wrong quantity. There
is no "fix the cost" verb and there is not meant to be.

**Somebody will ask for a running-average column** the first time a valuation
screen is slow. The answer is not that it is forbidden: it is that the previous
system had exactly that column, could not correct it, and watched it drift. If
the answer ever becomes yes it is a period-close snapshot with a written reason
in `module.toml`'s `quantities`, which is where that argument belongs —
`every_number_a_module_stores_is_one_it_declared` is what will ask for it.

**Turkish statutory practice is not evidenced anywhere in this repository.**
General knowledge says weighted average is permitted and ordinary for a Turkish
SME and that LIFO is not permitted, that consistency between periods is expected,
and that the tax base is computed per period — which argues for the frozen close
above rather than for a live figure. None of that is written here as fact. It is
the one thing in this ADR that wants an accountant's confirmation, and the
confirmation should be recorded the way a measurement is: who, and when.
