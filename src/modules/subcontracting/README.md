# subcontracting

Work sent to a subcontractor (spec 117): a supplier registered once as a
subcontractor, with a place of stock's it holds; an order to it for so many
of a bill's product at a fee a unit, its components sent to that place and
the goods received back onto a shelf at the components' cost plus the fee,
the fee owed to the subcontractor in the books. Sending raises a
purchase order for the service Fason işçilik (spec 178, C27). The VAT is
the supplier's invoice. Withholding on that bill is not posted yet.

| | |
|---|---|
| Edition | community |
| Group | daily work |
| Depends on | partners, products, stock, manufacturing, purchase |
| Schema version | 6 |

## The rules the database keeps

- A subcontractor is one supplier partner, registered once; never deleted.
- An order moves draft → sending → sent → receiving → received, or draft →
  cancelled, nothing else; received or cancelled, it is kept as it was and
  never deleted.
- An order belongs to the company of the shelf its components leave (spec 189).
  It keeps the place they were sent to; one sent before schema version 6 comes
  back from the place the subcontractor was registered with.
  The subcontractor's own link shows every company's orders to them.
- Every write names the version it read.
- Schema version 3 is the subcontractor's portal: one link, its secret shown
  once, and what they say came back while the order is still sent.

## The rules the code keeps

- Only a supplier (or a partner that is both) is registered. Its place is
  an internal place of stock's (`SUB-` and the partner's last six), held by
  the partner, made once. That one is the first company's. Another company
  has its own in its own warehouse (`SOUTH-SUB-…`), made when it first sends,
  because what is sent is the sender's until it comes back. The list and an
  order show the place of the company worked in, and nothing where it has none.
- Sending and receiving work in the order's company, whichever company the
  person has open: its stock moves, its fee is ordered and its books are told.
- Sending claims the order at its current version, transfers the components
  together and raises the service purchase order in one transaction. It has
  one line at the fee per unit with a placeholder VAT rate of zero. If the
  fee or a component is refused, the order stays a draft and nothing moves.
- Receiving moves the order to `receiving` at the version read, consumes
  the components from the subcontractor's place at their cost, and puts the
  goods onto the shelf through stock's `production_moves`, in a batch of their own
  where the product is kept by batch, at that cost plus quantity × fee.
  Open orders and receipts round the total fee to the workspace currency's
  decimal places, with ties away from zero. Schema version 4 saves the posted
  fee on the order in the same write as the books entry. Earlier receipts
  show worth less materials rounded to four places with trailing zeros
  removed. Neither depends on later workspace currency changes.
  The fee is due to the books in the order's last write (`subcontract.fee`,
  153 against 320 with the partner). The supplier's invoice on that
  purchase order posts the VAT from the paper, and only a net that differs
  from the fee. Withholding (tevkifat) is not posted until the accountant
  names the account (spec 178, C27).
- Numbered from the workspace's series (URT-F-2026-0001).

## Screens

Subcontract orders (by state, searched, one written), one order (Send,
Receive, Cancel; its components) and the subcontractors (one registered
from the suppliers).

## Tested

`tests/company.rs` (two companies send, receive and are owed for apart),
`tests/rules.rs` (registered once, a customer refused, sent and received
once at the components' cost and the fee, a component short sends nothing,
two workspaces), `src/apps/server/src/subcontracting_walks.rs` (to the
journal), `just rehearse subcontract` and
`src/apps/web/tests/planning.spec.ts` (at a phone's width and a laptop's).
