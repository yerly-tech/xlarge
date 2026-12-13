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

**Sales owns the port.** `UnitCost` lives in the sales crate. It answers one
question: a product id and how many decimal places the books' currency has,
and the unit cost in whole minor units of it (kuruş for a lira, the yen itself
for a yen), or nothing when the product has no priced cost. Nothing is not zero. A zero is a real cost of
nothing.

**Stock implements the port** with the moving average it already stores. It
does not invent a valuation, a landed cost or an exchange difference. The
average is the one ADR 0036 named; this only turns that decimal into
whole minor units, half up.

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
