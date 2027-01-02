# purchase

What the laboratory buys, and what people ask for (spec 019).

## What it holds

- **Purchase orders** (`purchase_order`, `purchase_order_line`), SAS-2026-0001,
  from a supplier in a currency the workspace offers. An order, a request for
  quotation and a supplier invoice belong to one company (spec 189). A person
  in another company does not list, read or change them. A new order takes the
  company the session is working in, and its number counts on that company's
  series. The first company keeps the series already printed. A supplier
  invoice takes its order's company. A line, a receipt and an offer are
  reached through that parent. A draft gathers lines (a
  product and its variant, how much, in which unit, at what price, at a buying VAT rate, and
  optionally a discount percent and the day it is expected). The default variant
  when none is named; the supplier's price plus the variant's extra, in hundredths. The net, the
  receipt and a return use that discounted price, half up at the currency's
  places. `purchase.late` lists every line still open past its expected day
  on an approved or partly received order.
  A supplier price (`supplier_price`, spec 178) is what that supplier charges
  for a product in a currency the workspace offers: a minimum quantity, a unit
  price at the currency's places, a lead time, the supplier's own code, and
  the days it is valid. The same product, supplier, currency, minimum and
  first day corrects that row. A manually added line takes the valid break with the greatest
  minimum its quantity still reaches today; with no such row it keeps the
  price it was given.
  An order is billed by what arrived, unless it is set to the quantity
  ordered. When that is the rule and what arrived is a different quantity,
  the order warns. Locking it keeps its supplier, currency, note, billing
  and lines as they are; goods can still arrive and it can still be
  cancelled.
  A dropship order (spec 178, C18) is raised for one sales order when exactly
  one supplier prices the product in the workspace currency. It is not
  received onto a shelf. The supplier's invoice is the cost, posted straight
  to 621, and the supplier's despatch number is stored on the order. It belongs
  to the company that sold.
  A subcontracting service (spec 178, C27) is one service line at the fee
  given. It is not received onto a shelf. The supplier's invoice must carry
  the VAT; the line's rate is a placeholder of nought and is not used. The
  fee itself is posted when the subcontract order is received. The invoice
  posts the VAT, and only a net that differs from that fee. Withholding
  (tevkifat) is not posted until the accountant names the account.
  An approved order, and an open request for quotation, can be e-mailed to
  a supplier as a PDF through the platform's outbox (`purchase_sent`), and
  the mark is the document's company's. The same document to the same address is queued once. A supplier with no
  e-mail is refused, and so is a draft, a waiting or a cancelled order, and
  a request that is not open.
  Scoring a supplier for a quarter also writes the on-time percent of that
  quarter's receipts whose line named a day: a receipt on or before that day
  counts, and a line with no day is left out. No such receipt leaves the
  percent empty. The scorecard's average of those percents is worked out.
  Purchase analysis lists what was bought by supplier, product, unit,
  currency and the month the order was approved: the quantity ordered, what
  arrived, and the lines' net. A draft, a waiting order and a cancelled
  order are not in it.
  A blanket order (`purchase_blanket`, CZV-2026-0001) is a period, a supplier
  and a currency, with one line per product: a unit price at the currency's
  places and a total quantity. While it is open and today is inside its
  period, a manually added line for that supplier, currency and product takes that
  price, and the quantity still left falls by what the line orders. The open
  blanket that ends soonest and still has enough left is the one used; if
  none of them has enough, the line is refused. A draft, a closed blanket,
  another supplier and a period that does not contain today are not used.
  Taking the line off, or cancelling the order, gives the quantity back.
  Taking the order back to draft does not.
  Sent, an order is weighed on its net in the workspace's currency (another
  currency at today's rate) against the workspace's approval tiers, subject
  `purchase.order`: approved at once when no tier covers it, or waiting for
  the yes the tier asks for — a manager, or a manager and then the owner —
  never from the person who asked. A workspace starts with one tier: from
  nought, a manager. An approved order whose price, quantity, currency or
  supplier changes waits again at the tier of its new net; one whose note
  changes does not. A waiting order can be taken back to draft; an order is
  cancelled before anything arrives for it. Whoever may change the order does
  both, also for an order a colleague sent, and the approval request ends with
  it: it says what became of the order and who did it.
- **Receipts** (`purchase_receipt`): goods arriving for one line of an
  approved order, onto a shelf, into the supplier's batch with its last day,
  through stock's own door — one move out of the supplier's place, in the
  product's own unit (two tonnes ordered are two thousand kilograms on the
  shelf), carrying what was paid without VAT in the workspace's currency, so
  the average cost moves with it. An order in another currency is costed at
  the rate of the receipt's own day, and the move names the currency, the rate
  and its day. A line never receives more than was ordered; the order is
  partly received, then received. Each receipt tells the books, in the same
  transaction, what arrived and who is owed for it (spec 079): the platform's
  `books.entry_due` (`receipt.stock`, document `receipt:<id>`, the supplier,
  the value without VAT). The goods arrive on a shelf of the order's company;
  another company's is refused (`stock.shelf_of_another_company`). What goes
  back is invoiced by the order's company, and a bill held for its order waits
  in that company too, whichever one the person is working in.
- **Supplier's invoices** (`purchase_invoice`, `purchase_invoice_receipt`,
  spec 079): entered on an order, they bill every receipt of it not billed
  before — the supplier's number and day, and what the paper says the goods
  came to and the VAT, the receipts at the order's prices and VAT rates when
  left empty. One supplier's number is entered once however it is typed, and
  one receipt is billed once; both are unique indexes, raced by eight writers
  over two servers in `just rehearse supplier-invoice`. A dropship and a
  subcontracting service have no receipt, so their bill carries the order in
  `once_per_order`, unique too: such an order is billed once. In the same
  transaction the books are told its VAT (`supplier.vat`, 191 against 320)
  and what it asks beyond or below what the goods were received at
  (`supplier.dearer` or `supplier.cheaper`, against 153). The same transaction
  puts that difference on the stock value of the billed receipts, through the
  statement stock hands over (`published::billed`), so 153 and the valuation
  move together. Kept as entered.
  A payment term copied onto it (`purchase_invoice_term`) gives the
  installments from that day: percentages and days, whole minor units, the
  remainder on the latest. Applying it again replaces that schedule.
  A payment against it (`purchase_payment`, spec 142) is the day, the amount
  in the invoice's currency and how the money left. What is open is worked
  out, never stored: what the invoice asks, minus payments that still count,
  minus the gross of returns that name that invoice, and never below nought.
  A return comes off at the invoice's own prices: the invoice keeps what it
  would have asked at the order's (`at_price`, `at_rates`), and the order
  line's price and VAT move by the difference. One entered before version 25
  kept neither, and a return comes off it at the order's prices.
  More than that is refused. A mistake is voided with a reason by a manager
  or the owner; the row stays and is never edited or deleted. The same
  transaction tells the books (`supplier.payment.cash`, `.transfer`, `.card`,
  `.cheque` or `.other`): 320 against 100, 102 or 103, by the profile, the
  supplier on the 320 line. A cheque given is 103, never 101. Voiding tells
  the opposite entry, dated in an open month when the payment's month has
  since closed. A payment dated in a closed month is refused, where the
  workspace has a ledger, and kept only as a finding — not recorded, and not
  posted if that month is later opened. The invoice's VAT on 191 is left as
  it was posted. An outgoing bank line of the same amount and currency
  records the same payment, by transfer, in the same transaction as the match.
  A supplier debit note (`purchase_debit_note`, spec 200) raises what is open
  in the invoice's currency and at its stored rate. The note and one
  `books.entry_due` (`supplier.debit`, document `supplier_debit_note:<id>`)
  commit together: net to 153, input VAT to 191 and gross to 320, all rounded
  half up to the workspace currency's whole minor units. Posting again adds
  nothing, and the maximum payment stays the open amount.
- **Intercompany bills** (`intercompany_bill`, spec 189): the draft the other
  company gets when one company of the workspace invoices it. The transaction
  that gives the invoice its number writes it (ADR 0050), so its lines,
  withholding, dates and currency are the issued invoice's, and an invoice
  that was refused, or whose customer is no company any more, has none. A
  draft an earlier version wrote ahead of the number is written anew by the
  issue, under the same id and the next version; until then posting it is
  refused (`purchase.intercompany_not_issued`).
  - **It does not calculate.** Each line stores the net, the VAT and the
    withheld part the invoice's line was issued with; the bill stores their
    sums, the signed cash rounding with its account, and the payable. So prices
    with VAT inside, rounding by line or by document, a document discount,
    extra charges and an advance taken off come out as on the invoice, and
    the seller's receivable is the buyer's payable in the invoice's currency.
    A special base (801, 802, 805) is refused by the invoice before its
    number, so it never comes to a bill. The database keeps the figures: they
    add up and are never written over (`purchase.intercompany_figures`).
  - **Posting** writes the supplier invoice's books events in the bill's
    company, from those figures alone: stock, cost, VAT, and the rounding as
    `supplier.rounding.up` or `supplier.rounding.down`, on the account the
    seller's books keep it on and against 320. A bill that withholds VAT is
    refused (`purchase.intercompany_withholding`) and stays a draft, because
    the withheld part has no account yet. A bill whose invoice was issued to
    another customer is refused (`purchase.intercompany_other_customer`).
  - **In the workspace currency** both sides post one amount at one rate: 320
    here is 120 there, to the kuruş, and so are the VAT and the rounding. Each
    side converts the total, the VAT and the rounding once, and the net is what
    the VAT leaves. The buyer splits that net into stock and cost, each
    converted once; what their roundings leave over is on the larger, and is
    one kuruş at most. The buyer takes the listed
    rate of the issue day; when the seller's invoice has another rate, the
    difference is the amount times the difference between the two rates.
  - **A posted bill is never changed.** One posted ahead of its invoice by an
    earlier version, when it is the bill this invoice would write, lets the
    issue go on with `purchase.intercompany_posted`. Another company's, or
    one with other lines or figures, refuses the issue before the number
    (`purchase.intercompany_posted_otherwise`, which names the company); the
    automatic issue leaves such a draft with that reason. The days are not
    compared.
  - **A cancel** cancels the draft bill in the invoice's own transaction: a
    refused cancel leaves both as they were. A posted bill stays, with the
    warning.
  - **A draft an earlier version wrote** has no figures. At the next boot it
    is written from its issued invoice, under the same id and the next
    version, when that invoice proves its figures: it stored at issue what its
    own books took (net, VAT and what is owed, in the workspace's currency),
    and its lines come to all three. Lines that kept nothing keep first what
    the screen shows, by the same proof. Anything less, such as an invoice from
    before those amounts were stored or lines an upgrade filled after the tax
    policy had changed, is not guessed at: posting is refused and the draft
    says why (`purchase.intercompany_no_figures`). A bill posted without figures by an
    earlier version still shows the ones worked out from its lines
    (`warning`: `purchase.intercompany_calculated`).

  Bills an earlier version left different from their issued invoice are not
  corrected. This lists them, and those whose invoice has no number:

  ```surql
  SELECT record::id(id) AS bill, source, record::id(company) AS company, state
  FROM intercompany_bill
  WHERE state != 'cancelled' AND (
      currency != type::record('invoice', source).currency
      OR issued_on != type::record('invoice', source).issued_on
      OR due_on != type::record('invoice', source).due_on
      OR company.partner != type::record('invoice', source).partner
      OR (SELECT position, product, qty, unit_price, vat_rate, discount,
              withholding_code, withholding_fraction
          FROM intercompany_bill_line WHERE bill = $parent.id ORDER BY position)
         != (SELECT position, product, qty, unit_price, vat_rate, discount,
              withholding_code, withholding_fraction
          FROM invoice_line
          WHERE invoice = type::record('invoice', $parent.source) ORDER BY position)
  );
  ```

  This lists the posted ones whose sums differ from their invoice, with both.
  A bill that stores no figures is worked out as it was posted, at two decimal
  places; one whose invoice kept no figures cannot be compared and is not
  listed. Nothing corrects them: the accountant of the company does, in its
  books.

  ```surql
  SELECT * FROM (
      SELECT bill, source, company, currency, net, vat, withheld, rounding,
          net + vat + rounding - withheld AS payable,
          invoice_net, invoice_vat, invoice_withheld, invoice_rounding,
          invoice_net + invoice_vat + invoice_rounding - invoice_withheld AS invoice_payable
      FROM (
          SELECT bill, source, company, currency, rounding, invoice_rounding,
              <decimal> math::sum(lines.net) AS net,
              <decimal> math::sum(lines.vat) AS vat,
              <decimal> math::sum(lines.withheld) AS withheld,
              <decimal> math::sum(issued.issued_net) AS invoice_net,
              <decimal> math::sum(issued.issued_vat) AS invoice_vat,
              <decimal> math::sum(issued.issued_withheld) AS invoice_withheld
          FROM (
              SELECT record::id(id) AS bill, source, record::id(company) AS company, currency,
                  rounding ?? 0dec AS rounding,
                  type::record('invoice', source).rounding ?? 0dec AS invoice_rounding,
                  (SELECT net, vat, withheld ?? math::floor(
                          vat * (withholding_fraction ?? 0dec) * 100 + 0.5dec) / 100 AS withheld
                      FROM (SELECT net, withheld, withholding_fraction,
                          vat ?? math::floor(net * vat_rate + 0.5dec) / 100 AS vat
                          FROM (SELECT vat, withheld, vat_rate, withholding_fraction,
                              net ?? math::floor(
                                  qty * unit_price * (100 - discount) + 0.5dec) / 100 AS net
                              FROM intercompany_bill_line WHERE bill = $parent.id))) AS lines,
                  (SELECT issued_net, issued_vat, issued_withheld FROM invoice_line
                      WHERE invoice = type::record('invoice', $parent.source)) AS issued
              FROM intercompany_bill WHERE state = 'posted'
          )
          WHERE array::len(issued) > 0 AND array::len(issued[WHERE issued_net = NONE]) = 0
      )
  )
  WHERE net != invoice_net OR vat != invoice_vat OR withheld != invoice_withheld
      OR rounding != invoice_rounding;
  ```
- **Accrued-order preview** (spec 203, round 1): the selected approved orders
  read receipts, supplier-bill links and returns only through the chosen cutoff.
  The order's discounted price and the rate at that cutoff go to accounting's
  whole-minor-unit calculator. Later receipts and bills do not change an
  earlier preview; unreceived and fully covered lines are left out.
- **Material requests** (`material_request`), TAL-2026-0001: somebody asking
  for a product and how much. A manager approves or rejects it, never their
  own; the store prepares it, has it ready and delivers it, in that order,
  each step stamped. An approved request becomes a draft purchase order once,
  its line priced at what the product was last bought for. Listed by state
  and by who asked. It may say the day it is needed by (spec 117); still
  open past that day, its asker is told once (`purchase.request_overdue`).
  Planning raises one for a bought product and reads what is on order
  through purchase's door (`published::on_order`).
  A request belongs to the company it is asked for in (spec 189), or to that of
  the record it is raised for: a subcontract order short of a part, a sale.
  Another company does not read it or count on it, and the order written from
  it is that company's. The number is one series for the workspace. A request
  from before schema version 32 is given its order's company, or one
  that both who asked and who decided are in; without one the asker's, and of
  several the first. The order's line is priced at what that company last paid.
- **Requests for quotation** (`rfq`, `rfq_quote`), TT-2026-0001: the product
  and quantity on the request stay, so one written before further lines is
  still a single product. Further lines are added while it is a draft. An
  offer has one price slot per product in request order. A blank slot
  (`null`) is distinct from a price of zero.
  Each offer defaults to the request currency. Compare discounted unit
  prices at the day's rates in workspace currency. A missing rate leaves
  the ranking open. The draft keeps the winning currency and prices for
  the requested quantities and units, with the offer discount and delivery
  days. It draws no blanket. Only a blank price uses the supplier's break
  in that currency, found in product units and priced per requested unit.
  The discount applies once to either price. Each line takes the product
  or category buying tax. The buyer chooses the rate for lines without one.
  The draft flags those lines. Without a matching price the request stays
  awarded and no order number is taken. Editing the line keeps the buyer's
  price. The supplier list stays unchanged.

## Screens

Purchase orders (`purchase.orders`, by state, and a new one with a supplier),
one order (`purchase.order`: its lines, sending, taking back, cancelling) and
one line (`purchase.order_line`: its quantity and price while open, and the
receipt form). A supplier's invoice on the order opens its own screen
(`purchase.supplier_invoice`), where a payment is recorded while something is
still open, and one payment (`purchase.payment`), where a manager voids it
with a reason. Material requests (`purchase.requests`, raised here, narrowed
by state and by who asked) and one request (`purchase.request`: the decision,
the store's next step, and the order written from it).

## Also shipped

- **Returns** (`purchase_return`), TIA-2026-0001, on `purchase.returns`: some
  or all of one receipt sent back, never more than that receipt still has,
  with a reason and the supplier's own invoice number and day. Stock leaves
  that receipt's batch at what the return invoice takes off 153: its net in
  the workspace's own currency, and in another the cost the goods came in at,
  prorated. The return writes
  an IADE invoice to the supplier, to be issued from the invoice's own screen,
  at the prices and VAT of the supplier's invoice it names when that is entered
  here, and at the order's otherwise.
  The number, the stock move, the invoice and the return are one transaction:
  a return refused anywhere leaves none of them.
- Requests for quotation, the line-by-line comparison and reading them
  through the API are the request section above (`purchase.rfqs`). The
  supplier scorecard is the scoring paragraph above (`purchase.scorecard`).
  The supplier's invoice and what is still open to pay are the invoice
  section above (`purchase.supplier_invoice`, `purchase.payment`).
- An order a delegate approves names the delegate. A waiting order is a pool
  a delegate may take (spec 025).

A waiting order shows the role of the current step and opens its request.
The request uses the same order read as its viewer for the number, supplier
and net in the order currency.
