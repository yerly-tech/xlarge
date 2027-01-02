# pos

Tills and the sales made over a counter in one step (spec 088, spec 178): the
person at the till adds products by their code, takes cash, card, transfer or
all three, and the sale is numbered, its goods leave the till's shelf and the
books are told. A cashier opens a session with the cash counted into the
drawer, sells in it, and closes it with the cash counted out; the difference is
posted once and a Z report is kept. A manager or the owner sets tills up, sets
the cashier's discount limit, approves a larger discount or another price than
the list's, and reverses a sale with a reason. A cashier's four-to-six-digit
PIN signs in to the till, and the session and each receipt carry who it was.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners, products, tax, currency, sales, stock |
| Uses where the workspace has it | invoice (the receipt's fiscal identity, and an e-Archive draft from a sale) |
| Schema version | 23 |

## The rules the database keeps

- A till's name is one per workspace; it sells from a shelf's code. Its
  cashier discount limit is nought to one hundred per cent.
- A till belongs to one company (spec 189). Its sessions and its sales follow
  that till. A row written before the field reads as the first company. A
  person who belongs only to one company does not see another's till. The till
  sells from a shelf of its own company; another's is refused
  (`pos.no_such_shelf`).
- One open session per till. A session opened with cash closes with counted
  cash; a closed session and its Z report are never changed; a sale belongs to
  the session it was rung up in and never moves.
- Completion checks the session again with the stock moves and book entries.
  A closed session refuses ordinary sales. A queued sale carries its own
  `soldAt` and the batch carries `tillNow`. The server subtracts their
  difference from receipt time and uses the workspace day and matching
  session. Missing or invalid clocks, future sales, sales over 30 days old,
  unmatched sessions and closed months use the arrival day with a reason. A
  day is closed when its own month is, or any month between it and today: a
  closed month carried that day's balance. An earlier closed month changes
  nothing. Goods, sale, receipt, books, count correction and points take the
  same day.
  Receipts arriving after a count appear separately beside the frozen Z
  figures, including the cash net of change. A manager's decision uses the
  original request time. The 30 days measure time offline, excluding approval.
  The handover checks the months again and writes the ledger's key of each, so
  a close at the same moment is made again. If one closed after numbering, the
  sale keeps its number and posts on the day it finishes.
- The goods of a queued sale have left the shop and its money is in the
  drawer, so it is recorded also when the shelf has not got them. The shelf
  goes below zero once, however often the sale is sent. The stock list marks
  the product and the ledger check tells the owner and the accountant, until
  the goods are entered. Goods kept by batch or serial number, and a shelf that
  is not there, are refused as they are with a connection: the sale stays in
  the till's queue.
- A shelf counted after such a sale was made and before it arrived has lost its
  goods twice. The sale is recorded all the same, and the ledger check and the
  list on hand ask for that shelf to be counted again. The moment of the sale
  is the till's own, also where its month is closed and it is booked today.
- Cash received after counting reduces the recorded overage first, then
  increases the shortage. Each correction posts separately on the day of
  the count, or on the processing day if that day is closed. A return
  of a late sale leaves that reconciliation in place. Its cash reduces the
  expected balance of the session open at that till when refunded.
- A sale numbered with a paid link can finish after its session closes.
  The till checks the payment again when handing over the goods, including
  when it resumes after a stop. Its receipt and money are in the Z report of the session the till closes
  next, so in one report and once. A closed report is never changed for it.
- A sale's lines are kept as they were sold once it leaves its draft; a
  completed sale moves only to reversed; a sale out of its draft is never
  deleted; every write names the version it read.
- A sale's number is unique. Its line and receipt discounts are nought to one
  hundred per cent, and its payments are never below nought.
- A PIN is four to six digits, kept only as an argon2 hash (`pos_cashier`,
  a secret table no alert rule reads); five wrong tries lock it for fifteen
  minutes. One quick key per product and till.

## The rules in Rust

- Accepting a kiosk order records the lines, the staff decision and the
  guest's payment link together.
- Completing is two writes. The first takes the number and the money in the
  step that leaves the draft (the workspace's gapless series). The second takes
  every line off the shelf (stock's guard refuses a shelf below nought and tells
  the books the cost), completes the sale and tells the books its revenue, VAT
  and money (`counter.cash`, `counter.card`, `counter.transfer`): all of it or
  nothing. A line the shelf cannot cover leaves the sale failed with its number,
  except for a queued sale, which goes through stock's `recorded_sale`.
  A sale whose second write was lost stays `completing`, and is not called
  refused. Only sales numbered with `atomic_handover` can resume. A person
  checks older sales because some goods may already have left the shelf.
  Rehearsed in `scripts/rehearse/pos.sh`.
- Reversing is one write: the sale marked, every line back on the shelf and the
  books told (`counter.cash_back`, `counter.card_back`,
  `counter.transfer_back`). A line the shelf refuses leaves the sale completed.
  Goods come back at the average of their moment. Those of a queued sale come
  back at the cost they left at, or at the price of the goods that were entered
  since to cover them.
  The sale shows when the reversal began and finished. Only older reversals
  without a finish record need a check of the stock moves and books outbox.
  After a minute a manager can finish one in any session, keeping its first
  reason. If all outstanding goods were already returned by hand, choose
  **Finish without changing stock**. The sale shows who chose this and the
  quantities already counted by hand. Both choices record how the reversal
  finished and send any outstanding amounts to the books. The
  points it earned, its invoice and a payment by link are left as they are.
- Cash, card and transfer add up to the total; the card and the transfer never
  take more than the total, so the change comes out of the cash. The VAT is
  split between the three halves in proportion, at the currency's places.
- A line's discount and the receipt's are taken off before VAT, at the
  currency's places. Up to the till's cashier limit they are given at once;
  above it the platform's approval asks a manager (`pos.discount`), and its
  effect writes the discount on the yes.
- A loyalty discount is an integer count of the sale currency's minor units.
  Schema 14 converts the former major-unit amount once, including on a
  completed sale, while keeping the guard against any later change (spec 200).
- Opening a session counts the cash in; closing it counts the cash out. The
  expected cash is the opening cash plus the cash the sales took less the
  change given; the sign of the difference is kept. A difference is one books
  entry (`counter.over` or `counter.short`), and the Z report is
  `pos_z`: totals by payment method and by VAT rate, the number of receipts,
  the first and last receipt number.
- A person with a PIN enrolled signs in to a till with it (`pos.sign_in`); the
  session and each sale carry the cashier, and the receipt prints the name.
  Five wrong tries lock that PIN for fifteen minutes.
- The receipt is the workspace's printed page at two widths: an 80 mm roll
  (`paper=roll`) and A4, with every word in tr, en and de. It names the sale,
  the till, the cashier, the lines, the VAT by rate, the payments and the
  change, and, where the workspace has invoicing, the fiscal identity. The
  workspace's name and logo are the printed page's own. It carries no fiscal
  claim. A till that is offline prints from the queued sale's own number.
  The browser keeps that queue and shows how many sales are waiting; sending
  it twice writes each sale once (`pos.flush_offline`). The queued sale's key
  names its sale from the write that opens it. When a connection breaks, the key
  stays, and the next sending finishes that very sale or, if it never got past
  its draft, rings it up anew in its place. Two tabs sending at once make one.
- A tip is at the places the till's currency has, added to what is paid and
  not to the VAT.
- A restaurant split bill is one guarded transaction: if the original cannot
  be rewritten, the second bill is not left behind.
- The customer display is a second screen of the till's current sale, read-only,
  followed so the lines and the total update live.
- A draft can hold the payment module's pay link for the order total. The till
  shows the workspace's PayTR page as a QR code. A trial can settle Demo
  at the counter. The sale closes when the payment is paid. A
  cancelled or expired link leaves the sale open (`pos.open_pay_link`,
  `pos.settle_pay`).
- A counter kiosk is that menu with no table (`pos.open_kiosk`, `/kiosk/{code}`).
  The code is not a column of the till. The guest chooses eat-in or take-away,
  pays by the pay-link QR or at the counter, and is given an order number. The
  order waits for staff the way a QR-menu order does. The screen returns to
  idle after 90 seconds, and the page is rate-limited like the menu.
- Where invoicing is on, a completed sale that names a customer can write one
  e-Archive draft of the sale's company (`pos.invoice`). Its lines carry the sale line, receipt and
  loyalty discounts, so the draft comes to what the customer paid. The sale is
  recorded on the invoice (`pos_sale`), the draft is treated as paid by that
  sale, and the posting run posts nothing more for it. A customer abroad or an
  e-invoice user is refused.
