# 0036 — the moving average in the books

**Status:** accepted
**Date:** 2026-10-10
**Relates to:** amends [0019](0019-what-a-thing-in-stock-is-worth.md).
**Measured on:** surrealdb 3.3.0, 2026-10-10: a delivery note's books entry
reads the cost its moves' table event wrote in the same transaction
(`stock/tests/delivery.rs`, in memory); on surrealkv, `just rehearse
supplier-invoice`, three rounds of eight writers over two servers, one invoice
each time.

## Context

ADR 0019 kept no running cost: the average was worked out from the moves when
it was read, over the product's whole life. Spec 079 puts what stock costs into
the books — the cost of each sale on 621, receipts and supplier invoices on
153 and 320 — and the books need the cost of the moment goods left, frozen,
not an average over a life that a later correction moves. ADR 0019 named this
request in advance ("somebody will ask for a running-average column") and said
where the argument belongs.

## Decision

The moving weighted average (VUK 274's weighted average, kept as goods move) is
what stock is worth and what the books post. Each line at a shelf is costed by
a table event in its move's own transaction: `stock_cost` is the product's
running row, which every move of it writes (the guard, ADR 0014), and
`stock_move_cost` is what that line cost at its moment, written once. Both are
declared in `quantities` with this reason. A move between two shelves goes out
and in at the same average; stock with no price is counted at nothing and has
no average, never zero. The lifetime average of 0019 stays beside it as what
was bought. FIFO is a report, from the receipts' layers. The cost reaches the
books through the platform's `books.entry_due`, written in the same
transaction, so neither stock nor purchase depends on the ledger nor the
ledger on them. The cost body is not a database function — a module defines
none, since an alert rule a manager writes may call any function — so the
event and an upgrade's catch-up run the same words, held equal by a test.

## Consequences

- A correction after goods went out no longer reprices what left: the moving
  average and the lifetime one part, which is the moving average's own
  arithmetic and what the books want.
- A workspace upgraded to this version is costed for the moves it already had,
  once, in the order they happened; its earlier deliveries and receipts are
  not posted after the fact. What was on the shelves then is the accountant's
  opening entry (decided 2026-10-10).
- A stocktake surplus, a shortage and scrap reach the books (spec 143): 153
  against 397, 197 against 153, and 689 against 153, at the shelf line's cost.
  Goods received by hand from no supplier still do not, so the balance sheet's
  153 may differ from the valuation by them.
- What a supplier's bill asks beyond or below its receipts moves the running
  value and 153 by the same amount, in the bill's transaction. What is still on
  the shelf carries all of it, as it carries a landed cost; what an empty
  shelf, or a value that would pass below nought, cannot carry goes on to 621.
  Bills entered before this are not revalued after the fact.
- A till's sale made without a connection can take a shelf below zero. Such a
  shelf has an average where it carries a value: what it owes by how many it is
  short. What a count finds, and goods with no price of their own, come in at
  it (2027-01-02).
- Goods that come onto such a product with a price of their own first settle
  what was already sold. The part of them that covers what is missing was
  carried at the average, or at nothing where the shelf carried nothing, and
  costs its own price. The difference is cost of sales: 621 against 153, on the
  day of the goods, with its sign, which posts the same kind the other way
  round. It is never put on the sale, so a closed month is not touched. What is
  left above zero is worth its own price, what is still missing keeps its
  average, and a product with nothing there carries nothing. Sell five that
  nobody entered, then enter five for 50: cost of sales is 50 and the stock is
  worth nothing. The cost rule works it out and keeps it on the line of the
  goods (`stock_move_cost.settled`), which the value report reads, and the
  write that brings the goods tells the books. Goods on their way between two
  shelves are not missing. A move between two shelves settles nothing. A late
  sale undone brings back the pieces covered since at the price of the goods
  that covered them, and the rest at what the sale took. A landed cost that finds none of
  its goods left, or less, goes on to 621 as a bill's difference does. Where
  nothing was ever below zero no amount changes (2027-01-02).
- 0019's open question — Turkish statutory practice — is now a question with a
  name on it: the method, 621 rather than 770, and 153 against 320 on receipt
  are the accountant's to confirm (M5), built without waiting and revised if
  they object.
