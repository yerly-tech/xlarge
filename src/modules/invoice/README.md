# invoice

What the laboratory bills its customers, and the workspace as its invoices
name it (spec 020).

## What it holds

- A down payment creates its draft, line and `invoice_down_payment` record
  together. The payment ID is the record key. Overlapping runs share one
  invoice, and a retry can issue a draft left before numbering.
  The payment and order currencies must match before issue. A new advance
  pays this invoice once, so the printed payment code disappears. A return
  or credit note alone leaves a missing receipt due.
  The final invoice deducts the advance once even after a refund.

- **Invoices** (`invoice`, `invoice_line`): a draft written by hand for a
  customer, once from a confirmed sales order, or, where the counter is on,
  one e-Arşiv draft from a completed sale (`pos_sale`, spec 088), with its
  currency, note and lines. The customer is copied onto the invoice as they are that day — name,
  tax number, tax office, address, country — so a later change to the partner
  changes no invoice. A draft counts payment days from the day it was
  written. Manual and automatic posting count them from the issue day.
  A draft the daily job cannot issue stays a draft with the refusal on it
  (`post_refused`), an alert tells the managers, and the run goes on to the
  other drafts, the journal drafts and the suppliers' bills; it is tried again
  the next day. Only a failure that is about no document, a database that is
  down among them, stops the run. Switching automatic posting on, for a draft
  or for a partner, asks at once for what the partner's card lacks.
  Issued invoices keep their dates. A named term — net 30, 2/10 net 30, or installments by
  percentage and days — sets that day to the latest installment and keeps
  the schedule on the invoice. Each installment is a whole number of the
  currency's minor units; the remainder is on the latest one. Each line copies the declaration tag of the rate it was written at. Issued lines that were written before the rate had a tag take it once, on the next start, and a second start leaves them. A dated rewrite can replace a declaration tag on invoices issued from the chosen day onward. The rewrite log and audit chain record each affected line ID with its invoice ID. The rewrite changes only the tag of each listed line, once. The stored list cannot authorize another change. A report sums the VAT of issued invoices by that tag, from the net and VAT each line kept when it was issued, so a later change of the tax policy or a product does not move it. The tag is a label; KDV-1 boxes are enterprise filing. A line drafted from an
  order keeps its source order-line link for cutoff previews (spec 203). Lines
  are numbered from one; each one's net and VAT are worked out at the currency's places, half up, and the totals are the sums of the
  rounded lines. The workspace can instead treat the unit price as already
  including the percent taxes, and can round the document once so the last
  line carries the kuruş that per-line rounding would have added twice. An
  order's loyalty discount is carried onto the lines in whole minor units,
  using sales' half-up allocation and preserving each line's VAT rule. The
  invoice gross is therefore the discounted order gross, and the already
  reduced down payment is deducted once (spec 200). An
  empty choice keeps the line-by-line arithmetic. A fixed amount per unit is
  added on top. A tax can be computed on earlier taxes. Withholding stays out
  of the gross.
- **Issuing** picks the profile — e-Fatura for a customer marked as an
  e-invoice user (TEMELFATURA, or TICARIFATURA / KAMU when the partner's
  e-Fatura profile says so, spec 178), export for goods sold to a customer
  abroad, e-Arşiv for anybody else — and takes the next number of that profile's series: three
  letters, the year and nine digits, `EAR2026000000001`, gapless and starting
  again each year. The number is taken only for the draft that was checked: in
  the write that takes it, its state, its version and its lines are held to what
  the checks saw. One changed, issued or thrown away meanwhile takes no number
  and answers `invoice.stale` or `invoice.no_such_invoice`.
  An invoice to another company of the workspace writes that company's bill in
  the same write, from the figures it was issued with, through the port
  purchase answers (ADR 0050). One that company already posted for another
  customer or with other amounts refuses the issue before the number. A cancel
  cancels the draft bill in its own write.
  **What the file prints is what is kept and posted.** The file holds two
  decimals, so in a workspace that keeps its books in lira an invoice in a
  currency of three (a dinar) is counted at two from its draft on: 10.125 with
  20% VAT is 10.13 and 2.03 on the screen, in the file, in the books and in
  another company's bill. Other currencies are as they were. A card is still
  charged in the currency's own minor units. An advance, an order's discount
  or an old draft with a finer amount is refused before the number, an advance
  before its money is asked for (`invoice.file_has_two_places`). A draft of an
  earlier version takes the two places at the next boot; an invoice already
  issued keeps its figures and its file, and so do the price notes and returns
  on it. A draft moved to another currency keeps a discount or an advance taken
  off as the same amount, or the change is refused before anything is written
  (`invoice.currency_does_not_fit`); the same currency sent again moves nothing.
  A line, a discount or an advance is written only to the draft it was meant
  for: one that is issued, or in another currency, by the time of the write
  answers `invoice.stale`. An advance taken off is asked once more of the draft
  as it is then, and an order whose draft cannot take it leaves no draft.
  TICARI and KAMU share the e-Fatura series. A draft marked
  registered export is type IHRACKAYITLI. A withheld return is type
  TEVKIFATIADE. A
  customer invoice brought from another program (spec 164) keeps the number
  it arrived with, takes no series number, keeps no profile and writes no
  UBL file. A payment recorded for what was already paid is not posted. An
  invoice in another currency is issued only with the Central Bank's buying
  rate of the day typed in (spec 023 fetches it), kept at six places with its
  day and its kind: `tcmb_forex_buying` for the rate the bank published,
  `typed` for one a person entered at issue. A service sold abroad does not pass customs and is not an
  export invoice: it is an e-Arşiv one with exemption 302, or a basic or
  commercial e-Fatura when the customer, in a free zone, receives e-invoices
  (the tax authority's questions and answers on communique 509, question 6;
  code lists 1.44). So is an advance. The invoice keeps which it was
  (`sold_abroad`, schema version 40). The line's product says it; a line
  without one is asked about. A position's exemption
  code also goes on a line that is already at the zero rate, at home too,
  and on the lines of a rate whose VAT comes to nought (a free sample, a
  full discount). An invoice to a customer abroad carries no VAT. The export fiscal
  position (spec 178) writes the zero rate and exemption 301 onto the lines
  as they are added. A position the partner names wins; otherwise one for
  the partner's country; otherwise the export position when the country is
  not TR. Account maps on that position replace the posting profile's
  accounts for that partner. Each line keeps its product's customs code.
  Issued, nothing on the
  invoice or its lines changes, and it is never deleted; it may be cancelled
  before it is sent, keeping its number. A draft is thrown away with its
  lines, and its order may be invoiced again. Once the order has that
  invoice, a new sales line and a change of VAT on its lines are refused
  (spec 178, A40). Every one of these rules is the
  database's, so a write straight to the database meets it too.
- **The UBL-TR 1.2 file** of an issued invoice — the seller and the customer,
  the lines, VAT by rate and the totals, its UUID the invoice's own id — and
  the printed PDF. A partner's GLN is the party's
  `cbc:EndpointID` with `schemeID` GLN: the customer's own, and a partner who
  carries the seller's tax number. Both, the seller's identity, and the
  customer's number, names and address are kept on the invoice when it is
  issued (schema version 42), and a price note keeps its own, so the file is
  the same bytes whatever changes on a card later. The customer is copied when
  the draft is written; at issue an address that lacks a part its file names is
  replaced by the partner's whole address, never filled in part by part, and a
  person's two names come together with the number they belong to. An invoice
  issued before that version reads the GLNs and the seller as they are. The file
  keeps GİB's rules of the package dated 2026-12-23. What it cannot go without
  is asked for at issue, before a number is taken, for every profile and for a
  credit and a debit note: `needs.rs` writes the file the invoice is about to
  become and holds it to `rules.rs`, the same rules `edocument` checks a file
  with, so there is one list and no number is taken for a file our own checker
  refuses. A workspace whose books are not in lira does not file its e-Arşiv
  invoices with the authority and is not asked. An e-Arşiv invoice is asked for
  the seller's name and number, and the customer's number or a person's two
  names; a person without a number is written with 11111111111. An export is asked for the seller's tax office, the
  delivery terms, how the goods travel, the customer's city and each line's
  customs code; an e-Fatura for the tax number,
  city and district of both parties, the first and family name of a person, the
  exemption of a line without VAT, the sixteen-character number of the invoice
  a return names, and the seller's Turkish account for a public body. A draft
  is never refused for it. The invoice keeps the rules it was issued under
  (`file_rules`, schema version 39): one issued before them keeps its file as
  it was (`ubl/before.rs`). A line says its price before tax, with no more
  places than its amount needs and eight at most, and its discount, a loyalty
  discount with it, as its own `AllowanceCharge`; the quantity times the price
  less the discount is the line's amount (`ubl/price.rs`, which names the
  guides). The totals say the lines before their discounts
  (`LineExtensionAmount`), the discounts (`AllowanceTotalAmount`) and what is
  left (`TaxExclusiveAmount`). `file_rules` also says whether the prices were
  typed with the tax in them, and an invoice issued in December 2026 keeps its
  lines as they were. When the file of an invoice from before the rules is not
  whole, the invoice's screen and the file's answer (`state`, `missing`) say so, in words, with what
  it lacks and the screen to put it right on. Sending the file to the tax authority is the
  enterprise sending module's (P5).
- **A euro invoice's EPC QR** (spec 178, A45). When the invoice is in euro,
  something is still open, the workspace has a legal name, and the invoice's
  own company has exactly one live euro bank account (another company's
  account never counts), the printed page and the mailed PDF carry a QR
  of the EPC069-12 credit-transfer text: that account's IBAN, the amount still
  open in whole cents, and the invoice number. The IBAN is read through the
  port invoice owns; bank answers. Two euro accounts, or none, print no code.
  A TR payment code is `emv::payload`: EMVCo merchant-presented, country TR,
  currency 949, from the name, city, category, kuruş and bill number the
  caller passes. No merchant-scheme id is stored. The product does not keep
  a category; the page passes the four digits the pinned vector settled.
  An issued TRY sale or down payment with something still open draws that
  string as a QR, on the invoice page and on the PDF, with the same picture
  a ticket draws. The amount is the open balance in whole kuruş. A euro
  invoice keeps the EPC code instead.
- **Files beside UBL-TR** (spec 191). An issued invoice is also Peppol BIS
  Billing 3.0 (UBL), UN/CEFACT CII D16B, XRechnung 3.0 as UBL and as CII,
  and Factur-X EN 16931. Each is written and read back. These formats hold
  two decimal places, so an invoice in a currency of three (a dinar) is
  added up again from its lines at two, and what separates that from the
  amount owed is the file's rounding amount (BT-114); one with withheld VAT
  is refused, because no term of the format holds it. A line's price is
  before tax and after its discount (BT-146), with no more places than its
  amount needs, so the quantity times the price is the line's amount
  (`ubl/price.rs`). A line typed without tax and with no discount keeps the
  typed price at the currency's places where that is enough, and has more of its
  places where it is not (1000 at 0.0375); one that took what rounding on the
  whole invoice left over keeps it within the norm's two cents. An invoice
  issued under the rules before keeps the price its file had (`file_rules`). A GLN is the
  electronic address, scheme 0088, when the partner has one. The tax number
  is the VAT id. XRechnung's buyer reference is the partner's Leitweg-ID
  when one is stored, otherwise the invoice note, otherwise the customer's
  tax number. Payment means are code 58 with the company's IBAN, and code 1
  when there is none. That IBAN is the one live bank account of the
  invoice's company in its currency, which only `bank.admin` adds, copied
  onto the invoice when it is issued (`seller_account`) and never moved
  after: a file written later names the account the invoice was issued
  with. Two live accounts in that currency name none. An account typed on a
  partner is never the seller's. Factur-X is a
  PDF/A-3b (typst 0.15.1,
  `pdf.attach`, `PdfStandard::A_3b`) with `factur-x.xml` attached,
  relationship Alternative, and the Factur-X XMP block. The ordinary printed
  page is unchanged. The PDF is `invoice.facturx_pdf`; the download button
  hands over the CII file, which is what the export route can pass through.
- **The workspace's fiscal identity** (`invoice_identity`): its legal name,
  tax number (checked by its check digits), tax office, address, city and
  district, the first and family name when the seller is a person, and the
  three letters each profile's series begins with (`EFT`, `EAR`, `EXP`). A
  fourth series, `EIR`, numbers both the note's own file and the e-despatch
  advice. The workspace switch ships off. A partner may be marked as an
  e-despatch user, by hand, with the same warning as the e-invoice box. The
  note's own file (stock) uses this product's names. The advice is a separate
  UBL-TR 1.2 file written from the delivery and checked (edocument), trailer
  plate included. This build does not send either file (spec 163, spec 184).
- **Payments** (`invoice_payment`, spec 026): money received against an
  issued invoice, in its currency, never more than is still open, never in
  the future. Never deleted: a manager voids a mistake with a reason, and the
  row stays. An invoice something was paid or returned against is not
  cancelled until that is voided; a payment given back whole does not stand
  in the way.
- **Refunds of a payment** (`invoice_refund`, schema 36): money given back,
  recorded by the payment module, is a row of its own: the payment, the
  amount, the day it was recorded, that day's rate, and in the workspace's own
  currency what it puts back on the receivable (`base_settled`, the
  allocation rule below moved back) and what left the account (`base_cash`).
  The payment's row is never touched, and a full refund is a refund row for
  the whole amount, not a void: the payment shows as refunded. What a payment
  still holds (`held`) is zero on a void and otherwise its amount less its refunds,
  and everything that asks what was collected reads it: what is owed, the
  receivables and their aging, the allocation, the payments report. A refund
  row is never changed or deleted (`invoice.refund_kept`), and a payment with
  one cannot be voided (`invoice.payment_has_refunds`), by a bank line undone
  either. The cash is the amount at the refund day's rate, half up, and a
  currency with no rate for the day is refused by name. Refunds at the payment rate
  take the change in the rounded share of the payment's cash for the total
  returned at that rate. Refunds at other rates convert independently.
  The posting run posts `refund:<id>` under the
  payment's own profile (`payment.<method>`) with its amounts below nought,
  and `fx:<refund id>` for its own exchange difference, both on the refund's
  day. A payment an older build's refund lowered keeps the amount it was left
  with and gets no refund rows: later refunds are of that amount.
- **Closing the receivable** (schema 37). When a debit, cancellation or
  void leaves neither debt nor credit, its exchange difference clears any
  remaining minor units on 120. A void can also change the rounded share
  of a surviving payment on an open invoice. Its entry stays as posted and
  the void records the difference. If the sale had nothing due, follow the
  first debit note whose customer entry stands in the journal. The invoice
  keeps these dated differences
  in `settlement_fx`. Later allocations include them and posting uses the
  original day and document key. Earlier invoices need no backfill.
- **In the workspace's own currency** (schema 35): an issued invoice stores
  what it comes to in whole minor units (`base_net`, `base_vat`,
  `base_owed`): its gross at its rate, its VAT converted on its own, the net
  the gross less that VAT, and what is owed, the gross less the withheld VAT.
  A local sale always uses rate one. Payments, refunds, returns, notes and
  their corrections count at their own amounts, even when an older build
  stored a different share. The posting run corrects a changed entry once
  in an open month. The source rows stay as recorded.
  In another currency a payment, price credit or return stores what it
  takes off the receivable (`base_settled`). Up to the amount owed F, the
  documents together take their share of the posted amount B (B·C1/F half
  up for a total settlement C1). At F they take exactly B and 120 is zero.
  Beyond F they take B plus the customer's running credit converted once
  at the invoice rate. This also covers a sale prepaid in full. Each new
  document takes the difference from what the others already took.
  For example, USD 10.01 at 41.5 leaves TRY 415.42 in credit on 120.
  A debit note stores its gross. Both kinds of price
  note store VAT and withholding, each converted separately. A
  payment also stores the rate of its day (`cash_rate`, the latest typed on
  or before the day; none at all is refused with `invoice.no_rate_for_the_day`,
  naming the currency and the day) and the cash that arrived (`base_cash`):
  the amount at that day's rate. Ordinary instalments share rounding so
  equal rates leave no exchange difference. A voided or fully refunded
  receipt no longer counts towards the instalments. After a return or price
  credit, or on a sale with nothing due at issue, each receipt converts on
  its own. Foreign entries keep their stored shares and cash.
  When a new receipt settles a foreign sale after an old return with a zero
  share, 120 and the bank are right, but the shortfall on 610 appears as
  an exchange loss on 656 or reduces the gain on 646.
  The transaction checks the invoice version. If another document moved
  it, `record_payment` tries again. Later rates leave posted entries alone.
  On upgrade or restore, payments missing amounts keep the independent
  conversions of their remaining amount at the invoice and payment-day
  rates, using the invoice rate if the payment day has none.
  In `upgraded_payment_split_cash`, USD 3.33 at 41.50 then 41.80 settles TRY
  138.20 and returns TRY 139.19 after upgrade or one kurus more for a new
  instalment that rounds the exchange difference separately.
  Imported invoices use the workspace currency, so cash equals settlement.
  The version is moved, and the stale refusal
  thrown, ahead of the row it guards, and an invoice's version is read before
  a return's lines, so two lines added to one return at once cannot share a
  reading. A share can come out below nought (payments an older build
  recorded took a kuruş each that the invoice put there as less); it is
  stored signed, and the ledger posts it as a correction on the other sides.
  A payment in another currency always reports its exchange difference, at
  nought too, so one an older build's part refund left with none reverses the
  one posted. Sums
  of minor units are checked: one past what an integer holds, a debit note
  included, is refused with `invoice.amount_too_large` before it is written.
- **Price credit notes** (`invoice_note`, `invoice_note_line`, spec 178): a
  discount or a price difference against an issued sale, linked to that
  invoice. Each line is a net amount plus VAT at the original line's rate.
  There is no quantity, so stock does not move. Each credit line is limited to
  its original net less earlier credits and live returns on that line.
  A new credit must also fit the invoice net after earlier credits and
  down payments. A refusal names the line or gives the remaining invoice
  net, whichever limit was exceeded. All lines are checked before a note
  reserves net. A separate entry reduces a return or a fractional closing
  that used that net.
  The rounded invoice total less earlier credits also limits the gross. Issued,
  it takes the next number of the original invoice's series. Nothing on it
  changes and it is never deleted. Posting reverses the revenue (600, or
  601 on an export), output VAT (391) and any VAT withheld. Each line
  takes the original withholding code and fraction. The balance falls by
  net plus VAT less withholding. The UBL file shows the withholding on
  each affected line and in the totals, and deducts it from the payable
  amount. Notes issued before schema 43 keep their original amounts.
  From schema 43 every credit note and return says the tax of its own net:
  its VAT is its net times the line's rate and its withholding that VAT times
  the line's fraction, each to within one smallest amount of the currency
  (0.01 in lira, 1 in yen), and the withholding is never more than the VAT.
  This holds for each line of every such document, the one that ends the
  line too, because the revenue administration judges each file alone. The
  rate of a line whose VAT is a formula is the share of its net that the
  formula came to.
  Inside that range the documents of a line share one running total. Each
  takes the VAT the line's rate gives for the net taken back so far, rounded
  once, less the VAT taken before it, and the withholding on that VAT the
  same way. With each line rounded on its own, that alone makes the last
  document take exactly what is left. Taxes rounded on the invoice's total
  can put a line further from its rate. A document then leans towards the
  line's own VAT where the rest of the line, taken back in one piece, would
  otherwise be out of the range: of lines of 0.02, 0.02 and 3 x 0.02 at 20%,
  a first 0.02 of the last line takes 0.01 of VAT and not 0.00. Until such a
  line ends, its documents can have taken a little more or less tax than their
  part of it, and an invoice with nothing else left can show the customer that
  little in credit.
  Where that rounding left a line with a VAT below nought or a withholding
  above its VAT, those smallest amounts come back with the invoice's other
  lines. Base amounts use the same difference on converted totals, as the
  invoice converts each tax once.
  The UBL-TR file is an IADE, with withholding too: GİB takes a
  `WithholdingTaxTotal` on that type and refuses it on TEVKIFATIADE. A note
  issued before the file's rules (`file_rules`) keeps the file it had.
  It names the original invoice in BillingReference and writes quantity 1 because
  UBL requires a quantity; the stored line has none. The withholding of its
  lines is added up by code, as on the invoice, and their VAT by rate; a line
  whose rounding would take either sum out of the range has a subtotal of its
  own. A debit's lines without VAT are shared out over the subtotals that have
  some, because one without VAT would be asked for an exemption; where there is
  no room for them they stay in one. A note issued before schema 43 keeps the
  one subtotal a rate it had. On an invoice an earlier version counted in
  thousandths the withheld part has two decimals like the totals, and
  `PayableRoundingAmount` says what is between them, so the file adds up to the
  amount to pay.
- **What is left of a line is closed on its own** (`reversal_closings`,
  schema 43). When the last part of a line comes back and the taxes of its
  notes and returns do not add up to the line's, the difference is an entry
  of its own and no document is bent to hide it. There are two causes. The
  invoice was rounded on its total, and the line carries more or less VAT than
  any file may say on its net: of four lines of 0.02 at 20% the last has 0.02
  of VAT, its credit note says 0.01, and 0.01 is closed. Or a build before
  schema 43 took part of the line, when each return rounded its own share and
  a price credit gave back no withholding: after such a credit of 80 out of
  100, the note for the last 20 gives back its own 2 of withholding, and the 8
  the old one left out are closed.
  A line ends when all its net or all its goods are back. A down payment
  or an old credit can use up the invoice net while a line still stands.
  Its tax stays on the books. For example, after a deduction of 110 at 10%,
  returning the 100 line at 10% leaves 10 due on the 100 line at 20%.
  Only the last line of a document can close the invoice, and only once
  every line has ended. Until then a line can close only its own difference,
  up to what the invoice has left. If a file must show more VAT or
  withholding than the line or invoice has left, a separate entry
  corrects the excess that day, even on a partial return.
  At the end the document clears what is still due. An old return may have
  rounded up its share of a line. After taking out that rounding, credit
  beyond both the price of the goods on a line and the invoice total stays
  with the customer. This keeps a price credit someone entered on the old
  invoice and avoids giving the down payment back twice.
  The difference is kept on the invoice beside the document that ended the
  line. The posting run posts it once as `closing:<document>:<line number>`,
  by that document's profile and on that document's own day, and its words say
  which of the two it closes. 120, the withheld account and 391 then end at
  nought, but for such a typed credit. Voiding that return reverses the entry
  with the return's own, and one of a closed month waits as the return does.
  A void leaves the balance, VAT and withholding as if the return had
  never been recorded. Start with the amounts of documents before schema
  43. Count later returns and price credits in invoice version order,
  using invoice line order within each note. If a fresh sale would
  leave too little for an issued credit, keep the typed net in full and
  reduce returns only as much as needed to fit both the line and the invoice.
  Even when all goods have come back, the line waits for those credits
  before it closes.
  This includes partial returns and returns recorded at zero. For example,
  a sale of 120 and two units of 55 less an advance of 110 leaves 120
  due. Return the first line and one unit of the second, then void the
  first return. The customer owes 65.
  The return for one unit still reads zero. The void records the missing
  55 separately, using that return's VAT account. An existing difference
  that still applies stays in place. The posting run reverses any entry
  no longer needed on the run day. A closed month keeps its entries.
  Documents already issued never change. When old documents alone ended every
  line, what they left stays until another document follows. An invoice whose
  documents add up to its totals gets no such entry.
- **Price debit notes** (the same tables, `direction = debit`, spec 178): a
  price difference or late interest that raises an issued sale. The lines
  are amounts, as on a credit note, so stock does not move. There is no
  cap, and a debit does not raise the credit cap. Posting adds the revenue
  (600, or 601 on an export) and the output VAT (391). Each debit
  calculates its own VAT and withholding. The balance rises by net plus
  VAT less withholding. The UBL-TR file names the original in a note
  and uses TEVKIFAT with withholding, ISTISNA with an exempt line,
  IHRACKAYITLI on a registered export and SATIS otherwise.
- **Cash rounding** (`invoice_rounding`, spec 178): off until a manager turns
  it on, with a step of 0.01, 0.05, 0.10, 0.50 or 1.00 and an account. On,
  a sale's total is rounded to the step, half up, in the invoice's own
  currency, and the difference is stored on the invoice. Posting writes
  that difference on its own, to the account copied at issue, and leaves
  the revenue lines as the lines add up. In the UBL file it is a line of its
  own. On an export, where a line needs a customs code, and beside exemption
  555, where GİB takes no line at 0% VAT, it is the totals'
  `PayableRoundingAmount`. It cannot be turned on without an
  account.
  A partial return leaves the rounding in place. When the last line ends
  by return or price credit, a separate entry reverses the original amount
  on the original rounding account. Position zero in the closings is for
  this entry. A void that reopens the sale restores the rounding.
  A payment void counts the rounding at the point the goods came back,
  before later payments or refunds. In the company's own currency there
  is no exchange difference. If the rounded gross equals the withholding,
  the sale leaves nothing on the receivable in either currency.
  This adjustment is in the books only. The customer supplies their own
  return invoice. Our return form and expense voucher show the goods, and
  the IADE price credit file carries the note's amounts. Its rounding
  field reconciles printed withholding and cannot carry the sale's cash
  rounding. The rounded gross still limits price credits.
  A draft may also carry one of the eleven Incoterms 2020 codes,
  which the UBL file writes as DeliveryTerms, and how the goods travel
  (`transport_mode`, the eight UNECE codes).
- **E-mail** (`invoice_sent`, spec 178): an issued invoice is handed to the
  platform's outbox, with its PDF and its UBL file attached. The mark records
  when, and the address. A customer with no e-mail is refused. Sending the
  same invoice to the same address again returns the mark already written.
  A product may also keep its own letter (`invoice_product_letter`). Issuing
  an invoice that names that product queues the letter once, to the customer's
  e-mail, and `invoice_product_sent` is the mark. No letter, or no e-mail,
  leaves the issue as it is. `{number}` and `{product}` in the letter are the
  invoice number and the product's code.
- **Product margin** (spec 178): for a period, each product that was invoiced
  or bought, what it sold (net, in the workspace's currency, returns below
  nought), its cost and its margin, and what was bought: the quantity, the
  purchase total and the average purchase price, in whole minor units. The cost is
  the unit cost sales asks for, times the quantity. Purchases are read through
  the port invoice owns; purchase answers from its receipts and returns. The
  ledger asks the same port what a return to a supplier took off the stock.
  No cost, and no purchase port, is unknown, never zero. A price note moves
  what was sold and not the quantity. A bought quantity of zero has no average.
- **Returns** (`invoice_return`, `invoice_return_line`): goods a customer
  returned against an issued invoice, with the document that carries them —
  the customer's own return invoice, its number recorded once per customer, or
  the workspace's expense voucher (`GP-2026-0001`) or return form
  (`IAF-2026-0001`), which print as a PDF. Lines are added by their number on
  the invoice, never more than was invoiced less what came back; a mistake is
  voided with a reason. The seller never takes back its own sale with a return
  invoice of its own (2026-10-02).
  From schema 43 a return line stores net, VAT and withholding. Older
  rows keep their quantity-based amounts where a field is absent.
  A return's net is its part of the line, rounded. Its VAT and withholding
  come from the running total the line shares with its price credits, above.
  The last live quantity or the return that exhausts the line alongside
  price credits takes the rest of the net, limited to what is left on both
  the line and the invoice, and what the taxes then leave is closed on its
  own, above. Older credits that exceeded their
  line keep their entries. A return cannot be voided while a later live
  return or price credit depends on any of its lines. The invoice version
  when each line was added determines the order. For two older rows the
  document creation times determine it. A return with both old and new
  lines has one posted total. Count the old part once, then the rest with
  the newer lines. Where a line has a version but no ordered id, use later
  versions to place it after payments and notes known to precede it.
- **Withholding** (`invoice_withholding`, spec 163): a line may name a code
  from the table, and the fraction of that line's VAT the customer withholds.
  The fraction is copied onto the line, so a later change to the table does
  not move an issued invoice. The withheld amount is that fraction of the
  line's VAT, half up at the currency's places — the same rounding as the
  VAT, `fn::money_line_withheld`. The table ships with no rows of its own.
  The Türkiye package copies GİB UBL-TR Kod Listeleri V1.43 (file date
  2026-07-27) into it. There is no action for typing a code. The draft's
  add-a-line form has no withholding box. The invoice still shows the
  withheld amount and what stays open.
  Posting waits until the posting profile's withheld line names an account.
  This build names none.
  An export line keeps exemption 301 and cannot also carry withholding. The
  UBL file is type TEVKIFAT when a line withholds, and carries
  `WithholdingTaxTotal` from the line's code and fraction. PayableAmount is
  the gross less the withheld VAT. A withheld return (TEVKIFATIADE) carries no
  `WithholdingTaxTotal`: GİB refuses it there.
- **Exemption codes**: 555 goes on a line that has VAT, never beside another
  code or a line without VAT. 308 and 339 are only for
  an invoice under an investment incentive certificate, which this module does
  not write, so a fiscal position is not given one
  (`invoice.only_for_incentive`); a position that already names one keeps it.
- **What is owed**, worked out and never stored: an invoice's `owed` is a
  `COMPUTED` field — its lines' gross less the withheld VAT, less what was
  paid, what came back net of the withholding on the returned quantity,
  any price credit note, and any price debit note.
  An issued invoice's lines keep what they came to when it was issued
  (`issued_net`, `issued_vat`, `issued_withheld`): the screen's arithmetic,
  with the tax policy (a price that includes the VAT, one rounding of the
  document), a formula tax and a loyalty discount in it, and the withholding
  a fraction of the VAT left after that discount. `owed`, `total`, the
  receivables, the aging, the credits, the bank's suggestions and a
  salesperson's month read those amounts, and a later change of the policy,
  a rate or a product does not move an issued invoice. A return's net is
  that part of the line it reverses, with the VAT its rate gives; a price note on a formula line charges the line's
  own share of VAT. A draft, or a line an older build issued before its
  upgrade's one-time backfill, is worked out with the platform's
  `fn::money_line_gross` and `fn::money_line_withheld`, as before. The backfill
  writes nothing that contradicts an amount the invoice stored at issue
  (`base_net`, `base_vat`, `base_owed`): such a line stays without figures. An
  invoice that stored none is written as its screen shows it.
  A counter sale draft carries the sale line,
  receipt and loyalty discounts, so its gross is what the customer paid. A
  counter sale already collected that amount (the gross less any withholding),
  so an invoice that names one (`pos_sale`) reads as paid and the posting run
  posts nothing more for it.
  It is open, partly paid or paid; what is open is never below nought, and a return
  past it is the customer's credit, shown apart (the company,
  2026-10-03). A return to a supplier (`kind = 'return'`) settles supplier
  payables in the ledger and is never a customer receivable: its `owed` and
  screen open amount are nought, customer payments and customer returns
  against it are refused, and it is left out of receivables, aging, customer
  credits, bank suggestions, the customer portal, overdue alerts and the
  digest's open-invoice count. The overdue alert tells the managers about an
  invoice still owed past its day, and after thirty days the owner, as danger
  — two rules a manager changes on the alerts screen.
- **A salesperson's invoiced month**: an invoice is the order's salesperson's,
  or one named by hand, or its writer's; the sales performance screen carries
  a card of each one's customer invoices issued this month (excluding supplier
  returns), net of what came back, against their target, with the commission.
- **What it keeps on a partner** (`invoice_partner`, under the partner's own
  id): whether it is an e-invoice user, its tax office and its country. The
  box beside "e-invoice user" says to check the tax authority's list of
  registered users first; who changed it and when is in the chain.

## Screens

Invoices (`invoice.invoices`: by state and by number or customer; a new one by
hand, or a draft from a confirmed order nobody has invoiced), one invoice
(`invoice.invoice`: a draft's customer, currency, terms and lines, issuing with
the rate box, cancelling, throwing a draft away, the PDF and the UBL-TR file),
the fiscal identity (`invoice.identity`, under system), the withholding
codes (`invoice.withholding`: the empty table, and the notice that a code
comes only from a dated list), and a card on the partner's screen
(`invoice.partner_fiscal`). Receivables (`invoice.receivables`:
open ones or every one, and what the workspace owes its customers), the aging
(`invoice.aging`), one payment (`invoice.payment`) and one return
(`invoice.return`) with their void forms, and a card on the sales performance
screen (`invoice.invoiced`). A customer sees their issued invoices in the
portal, with what is still open on each (`customer_portal.invoices`).

## Not here yet

- An invoice with a special tax base: the exemption codes 801 to 812 and the
  type OZELMATRAH they need. Such an invoice is refused before a number is
  taken (`invoice.file_refuses_special_base`).
- Paying back a customer's credit or setting it against a later invoice, an
  exchange-difference invoice, advance payments and the partner statement:
  P6, with the ledger.
- The Central Bank's daily rates fetched, and reading an invoice through the
  API with a key: spec 023.
- A return invoice of the workspace's own, when it returns goods to a
  supplier: spec 025.
- Posting to the ledger: P6.
