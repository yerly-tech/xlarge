---
status: accepted
date: 2026-11-12
---

# 0050 — Sales reads a cost through its own port

## Context

A line's margin is the selling net minus what the goods cost. The cost lives
in stock: the moving average ADR 0036 already keeps. Stock's crate depends on
sales, because a reservation and a delivery are against a sales order. Sales
therefore cannot depend on stock. A dependency the other way would be a cycle,
and a crate must not depend on a crate above it.

Two ways of crossing that were set aside. A callback registry would let any
module register itself at runtime, which is a second door. A global that stock
fills from its own `lib` would be the same thing with one slot: stock would
reach back into sales to install itself.

## Decision

**Sales owns the port.** The caller gives `UnitCost` a product id and the
number of decimal places in the books' currency. The answer is a unit cost
in whole minor units. An absent cost is unknown. A zero cost is known.

**Stock implements the port** by rounding the moving average from ADR 0036
half up to those places.

**The host wires the implementation when it mounts the modules.** xlarge's
server does that in `registry`, once, with stock's `MovingAverage`. A product
that mounts the two crates and does not wire them leaves the port unanswered,
and a margin stays unknown. No module registers itself.

An action handler is a function pointer and cannot carry the implementation
(the same constraint the approval effects are held under). The host's one
answer is therefore kept for the process, set by the host alone, and a second
setting is ignored. That slot is not a registry: nothing else can append to it.

A quote or an order in a currency other than the books' is unknown too. Turning
a lira cost into another currency would be an exchange difference, and this
decision does not add one.

## Consequences

- Sales never names stock. Stock names sales, which it already did.
- A line with no cost shows its margin as unknown. A line sold at cost shows
  zero, and the two are not the same number.
- A host that mounts sales without stock compiles, and every margin there is
  unknown.

## Added 2026-12-26: a port that writes hands its statement back

The same shape carries a write. An invoice to another company of the workspace
gives that company a bill. The bill is purchase's table, and purchase depends
on invoice, so invoice owns the port (`Bills`) and purchase implements it.

The port first wrote the bill itself, before the invoice took its number. When
the number was then refused, the bill stayed with what the draft had said, the
buyer could post it, and the next issue found it and left it.

**The implementation now writes nothing. It answers with the statement, and
the issue runs it in the transaction that takes the number.** The bill's lines
are read from the invoice's in that transaction. There is a bill when there is
a number, and neither without the other.

Two other ways were set aside. Writing the draft bill anew on each try keeps a
window in which a bill has no issued invoice, and needs a rule for every way
out of it: another customer, a deleted draft, two tries at once. Writing it
after the issue with a job that repeats leaves an issued invoice without its
bill until the job has run.

A draft bill the first way left behind is replaced by the issue of its
invoice, and is not posted before that. A posted bill is never changed: the
issue leaves it and says so.
