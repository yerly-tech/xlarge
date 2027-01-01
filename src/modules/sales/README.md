# sales

Quotes (spec 013): what the laboratory offers a customer, line by line, in a
currency, and what happens to it. Sales orders (spec 015): what the customer
asked to be delivered; what is reserved and shipped against an order is
stock's. Subscriptions and salespeople's targets follow in spec 017. A sales
team (spec 178) has a leader and members and is named on a quote, an order, a
lead or a deal.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners, products, tax, currency |
| Uses | lab_methods, where the workspace has it (spec 081) |
| Schema version | 24 |

## The rules the database keeps

- A quote is for a customer: a partner whose kind is `customer` or `both`,
  read through the link.
- Its number is `TKF-2026-0001` from the workspace's gapless yearly series,
  taken in the transaction that writes it; a number and revision are one
  quote (`TKF-2026-0001 R1`).
- Draft → sent → accepted or rejected, or sent → superseded by its revision.
  Accepted, rejected and superseded are final. The state machine is the
  database's, so no writer moves a quote another way.
- Once sent, a quote's customer, currency, validity and note do not change, and
  its lines are neither written, changed nor taken off (an event on each table).
- An optional line is priced when the draft is written. It is shown and left
  out of the total until `quote_line_choice` records that the seller or the
  customer added it. That choice is allowed while the quote is a draft or
  sent, and it does not change the priced line. A quote template
  (`quote_template`) holds lines, a note and a number of days of validity.
  Applying it to a draft appends the lines, and writes the note and the
  valid-until day only when the quote does not have them yet.
- A line offers a test panel, a product, or words — never two; a panel only
  where the workspace has the laboratory's methods, so a shop's quote shows
  no panel form and a panel named anyway is refused — at a quantity
  above nought, a unit price before tax, a discount per cent and the VAT rate it
  was priced at, kept as it was. A product line names a variant; the default
  variant when the product has none. Its price is the product's list price plus
  the variant's extra, in hundredths. Existing lines read as the default.
- A line's margin is its net minus its cost, in whole minor units. The cost is asked
  through sales' own port; stock answers, and the server wires that answer when
  it builds the registry. No cost, or a quote in another currency, is unknown —
  never zero. A zero margin is a sale at cost. The margin is worked out when a
  screen reads the line and stored nowhere.
- A change carries the version it read.
- A sales order is for a customer, numbered `SIP-2026-0001` from its own
  gapless yearly series; draft → confirmed or cancelled, confirmed →
  cancelled, by the database's state machine. Once confirmed, its customer,
  currency and note do not change. A new line may be added, and that line's
  VAT may change (spec 178, A40). A line is taken off only while the order is
  a draft, and what was sold — product, quantity, price and the other fields
  sales owns — does not change. A cancelled order changes nothing. Another
  module may still record its own fields on a confirmed line. Once the order
  has an invoice, invoice refuses the new line and the VAT change. Written
  from a quote, the quote is an accepted one.

## And in Rust

- A line's amount and a quote's totals are worked out where they are read and
  stored nowhere (contract rule 3): net is quantity times price less the
  discount, rounded half up at the currency's places; VAT is the rounded net
  times the rate, rounded half up; the totals are the sums of the rounded lines
  (ADR 0007, `totals.rs` with a table of worked examples).
- A quote is written in the workspace's own currency or one it offers.
- A loyalty discount is stored in the currency's whole minor units. It is
  allocated over the included line grosses half up, with the last positive line
  taking the remainder; invoicing an order uses the same allocation (spec 200).
  Schema 19 converts former major-unit amounts at each document's places once,
  including on sent quotes and confirmed orders whose other fields stay frozen.
- A panel's line is for a whole number of samples; a panel's or a product's
  words, unit, list price and VAT rate fill in what is left out — the list
  price only in the workspace's own currency, which it is in.
- A line's VAT rate is one for selling and in use.
- A quote is sent with at least one line, and sent or accepted only up to its
  last valid day, counted in the workspace's own day.
- A revision copies a sent or rejected quote's lines into a draft with the next
  revision count; an accepted quote is not revised, because its work has been
  opened.
- Accepting writes the event `sales.quote_accepted` in the same transaction,
  and the owner and the managers are told. The laboratory opens its request
  from that event, once per quote, and shows it on the quote's screen. When the
  quote asks for a down payment, its order and `sales_payment_intent` commit in
  that transaction too. The intent amount is integer minor units; its stable
  key derives from the quote and accepted version and also names the order and
  payment attempt. The outside payment call follows the commit. A failed call
  leaves the accepted quote and order visible with a pending retry; retry or a
  concurrent second acceptance reuses the same order, intent, key and event.
  Line edits, currency changes and loyalty discounts refresh an open advance.
  A replacement and the closing of the old request commit together. A refused
  replacement leaves the edit saved and hides outdated instructions. Confirming
  the order tries again. Money received in another currency waits for review.
  Each receipt can have its own down-payment invoice. A draft waits for the
  full advance, including separate payments on those invoices and less any
  refunds. Line edits move the waiting order's version so confirmation checks
  the current price. Once confirmed, the order stays confirmed even if a
  receipt needs another attempt or the customer receives a refund.
- What a product and a test panel sell for is sales' own table,
  `list_price`, hung in their screens as a card (`sales.product_price`,
  `sales.panel_price`): a module reads only what it owns (contract rule 10).
  The VAT rate is kept by its code, which never changes.

- The quote prints as a document (`sales.quote_sheet`, a PDF from the quote's
  screen): its lines as the table, its number, customer, currency, validity
  and note above them and what it comes to under them, in the reader's
  language on the workspace's paper. Extra PDF pages (`quote_extra_page`)
  uploaded on a draft are appended in their order. A sent quote keeps them.
- A year's figures (`sales.figures`, on the quotes list): written, sent, won,
  lost, the win rate — none, not nought, before anything is decided — and what
  was won before tax, per currency; the year counted where the workspace is.
- A partner's screen lists their quotes (`sales.partner_quotes`); the
  laboratory hangs its requests and samples beside them.

- A sales order has the lines a quote has and is worked out by the same
  arithmetic. An accepted quote becomes one order, once. The order carries the
  lines that count in the total: every line that was not optional, and an
  optional line only after it was added. A quote whose total has no line is
  not ordered. A second order is refused in the transaction that would write
  it, and the quote's screen links to its order. An order is confirmed with
  at least one line. A line can say the supplier ships it to the customer
  (spec 178, C18): stock then traces that move and does not hold the shelf.
- A price rule (`sale_price_rule`) is a fixed price, or a percent of the list
  price or of the unit cost, for a customer or a customer group, a minimum
  quantity and a date range. The first rule in the user's own order (its
  sequence) wins. The price is in minor units, and a minimum margin in hundredths is
  a floor when the cost is known. A quote, an order and the till use it when
  nobody typed a price, and only in the workspace's own currency.
- A combo is chosen from the product's groups and written as those lines.
  The combo's price, rules included, is spread over the lines in whole
  minor units, and the remainder lands on the last line. A typed price on a
  line is left alone. Quotes and orders both do this.
- Stock reads an order through `published.rs` (`order_to_deliver`,
  `order_of_line`, `confirmed_orders`): it holds stock when an order is
  confirmed (its after-hook), refuses to let an order with goods shipped be
  cancelled (its guard), and gives back what was held when one is. The order's
  screen keeps a slot, `delivery`, for stock's card.
- For an accrued-order preview (spec 203, round 1), sales reads the selected
  orders, their prices and the rate at the cutoff. The host answers delivered,
  invoiced, returned and price-credited facts by line and date through sales'
  cutoff port. New invoice lines name their source order line; a legacy invoice
  line matches only a signature that is unique on its order; an ambiguous
  legacy line is refused. An unwired port is an error, not a zero quantity.
  Accounting owns the calculation and grouping.

- A subscription (spec 018), ABO-2026-0001, is a customer's standing order
  for one product at a price, every month or every year: a draft, then
  active, then cancelled, its quantity, price and period changed at the
  version read while it is open. An hourly job (`sales.renew_subscriptions`)
  writes the order of every period due up to today as a draft — a person looks
  at its VAT and price before confirming — and moves the day on; its days
  count from the first, so the 31st stays the 31st after a short month. One
  that cannot be written (its VAT rate was put away, say) is skipped: the
  others go on, and the answer and the audit chain name the orders written and
  each failure with its code. The next run tries it again, and a run with
  nothing due leaves no entry. Run by a person, it renews only the companies
  they are in. One order per subscription and period: a record named after the
  pair (`sales_subscription_period`) refuses a second. "Write the next order now"
  does the same for one. A subscription keeps the company it was written in,
  and every order it writes is that company's, numbered from that company's
  series — the hourly job has no company of its own, so without this its
  orders would all land in the workspace's first company (spec 189). The list
  says the recurring revenue a month (active
  ones only, a yearly one as a twelfth, another currency at today's rate) and
  how many are active and drafts.
- An order names its salesperson: whoever wrote it, changed on a draft from
  the people of the workspace (`sales.salespeople`). Once the order leaves
  draft, the name stays. A target is a person's
  amount and commission rate for a month in one company (`sales_target`, one
  per person, month and company), is set for somebody of that company, and is
  weighed against that company's orders only (spec 189). A sales team named on a record is read in the record's
  company. A salesperson's month (`sales.performance`) is the orders confirmed
  in it under their name, net and in the workspace's currency at the rate of
  the day each was confirmed, against the target, with the share reached and
  the commission — shown, never booked.

## Not here yet

- The customer's yes or no in the portal: the rest of spec 018.
- Revenue from invoices rather than confirmed orders, and an order's own PDF:
  with the invoice (spec 020), which prints from it.
