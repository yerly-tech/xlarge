# dealers

A partner who sells the business's products as its dealer (spec 086, ADR
0041): its card, the catalog the dealers are offered at their tier's price,
the one link through which its Yerly business orders, and what it ordered.
The business's owner, managers and operators keep it; the dealer's Yerly
business reaches it through the dealer door (`src/apps/server/src/dealer_door.rs`).

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners, products, tax, currency, sales; uses invoice |
| Schema version | 4 |

## The rules the database keeps

- One card per partner: its id is the partner's; the partner is read-only and
  must exist here; the tier is one of four, standard by default. A listed
  card is on the public reseller list, with the partner's name and city and
  the tier. The list has no map and no price. An unlisted card stays off it.
- A catalog row per product, its id the product's; a price is never below
  nought; a closed row is out of the dealers' catalog and of new orders.
- A dealer has one link (its id the dealer's). An invitation's code, a link's
  key and a linked Yerly business are each a row whose id is what is looked
  up, so each is one at most whatever is asked at once; the code row is
  deleted by the claim that spends it.
- An order through the door is kept with its lines at the server's price and
  its amount; a sales order is named on it once (an event refuses a second).
- A website lead is one row, its id the lead's. It is offered by place
  (country, then city or province, then tier and open-lead load), or to a
  reseller a person names. The reseller accepts or declines it in the portal.
  A decline is remembered and the next reseller is offered the lead.

## The rules in Rust

- An order's price is the catalog price less the tier's discount, rounded to
  the currency's places; a line that carries a price is refused at the door.
- The credit limit: open invoices plus orders held, counted after the
  dealer's turn row is written in the same transaction (rehearsed in
  `scripts/rehearse/dealers.sh`).
- An order belongs to its sales order's company (spec 189). Somebody of another
  company neither lists it nor has it in what the dealer owes. The dealer's own
  link finds every order made through it, and the credit limit counts them all.
- A held order is released when its sales order is invoiced or cancelled,
  and fails when none came of it in ten minutes.
