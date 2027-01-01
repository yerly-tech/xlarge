# repair

Repairs of a product brought in, and of one unit of it by its batch or
serial (spec 094): its warranty read from the day it was delivered, its
spare parts and labour, what the parts are expected to cost while it is
open, repaired once with the books told and invoiced once.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners, products, tax, currency, stock; uses sales and invoice |
| Adds to | `product`: `repair_warranty_months` |
| Schema version | 3 |

## The rules the database keeps

- An order is a draft when new and moves draft → confirmed → under repair →
  repairing → repaired, or is cancelled before it is repaired
  (docs/invariants.md 1095).
- Its lines change while it is open; repaired or cancelled, nothing changes
  but the invoice it is given once; it is never deleted.
- A product's warranty months are 0 to 120.
- An order belongs to the company of the shelf its parts come from (spec 189);
  its quote, its removed parts and its product's trip are read through it.
  What is written from it is that company's too, whichever company the person
  has open: the goods it moves, the customer's quote and the invoice.
- Every write names the version it read.

## The rules in Rust

- The unit is a batch or serial of the product brought in, or refused
  (`repair.lot_of_another_product`).
- The warranty runs from the latest day stock delivered that batch or serial
  to that customer (stock's `delivered_on`) for the product's months; lines
  added while under warranty start not charged.
- The expected cost of an open order is its parts at today's moving average
  (stock's `moving_average`).
- Repairing claims the order at the version read (1076), issues all parts
  into production (215), records the repair time (1120) and tells the books
  in one transaction. Charged parts go to `repair.cost` (621), the others to
  `repair.warranty` (770), both out of 153 (417). A shortage leaves the
  parts on the shelf and the order under repair at its original version.
- The invoice: a repaired order's charged lines as an invoice draft for its
  customer through invoice's
  `draft_in_company`, then marked at the version read;
  marked meanwhile, the draft is thrown away. One per order.
- The customer's quote (spec 178, C36) lists the chargeable lines and is
  sent once through sales; accepting it records the customer's yes once.
  The quote lives in sales. The repair keeps which quote and whether it was
  accepted, on its own row, so a repaired order stays frozen. A part taken
  off goes back onto a shelf or to scrap. The product itself is
  received onto the order's shelf once and sent back to the customer once.
  Each of these stock moves is recorded with its repair entry in one write.
  Line prices stay the decimal the line already has.
- 1073 is refused with its reason: lines change under repair too.
- Who opened the order is kept, so a later question can ask whether that person opened a repair of the product. An order written before the field names nobody.

## Screens

Repairs; a repair (its card corrected in place while open, its warranty and
expected cost, Confirm, Start the repair, parts and labour, Repaired,
Cancel, Make the invoice); a batch's or serial's repairs on its screen.

## Tested

`tests/rules.rs`, `tests/customer.rs`, `tests/company.rs`, `src/apps/server/src/repair_walks.rs` and
`src/apps/web/tests/repair.spec.ts` (at a phone's width and a laptop's).
