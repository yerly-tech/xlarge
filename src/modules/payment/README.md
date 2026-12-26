# payment

A workspace takes a payment on a quote, an invoice, a shop cart, a public course or an event registration with its own provider (spec 185). Demo is for a trial. A bank transfer shows the IBAN its document's company names. iyzico uses a key sealed on that workspace. The card stays on the provider's page.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | bank, invoice, sales, partners |
| Uses | accounting |
| Schema version | 14 |

## The rules the database keeps

- A provider is `demo`, `transfer`, `iyzico`, `paypal`, `adyen`, `mollie`, `stripe`, `paytr` or `param`.
- The iyzico key and secret sit in `payment_secret`, sealed, and that table grants nothing (`PERMISSIONS NONE`).
- PayTR's key and salt sit there the same way. Its store number is on `payment_provider` and is shown; a row from before schema version 13 has none.
- One transfer IBAN per company and currency, a live bank account of that company; a person reads and names only those of their companies.
- The first IBAN a company names for a currency is taken at once. A change of one already named waits for somebody else's yes (`payment.iban`, a manager unless the workspace has said otherwise).
- A transfer keeps the IBAN it was prepared with; an IBAN named later reaches only the transfers prepared after it.
- A transaction's amount, fee and refund are whole minor units of its currency, at the places that currency has. The fee is its own column.
- A refund cannot exceed the amount, and the state has to agree with what was given back.
- A refund first checks invoice access and currency, even if settlement stopped before recording the payment. An interrupted settlement finishes first. If the invoice was cancelled or the full receipt exceeds its current balance, the refund is recorded on the transaction alone. An older partial refund without a link or a known invoice refusal needs reconciliation (`payment.refund_unrecorded`).
- A refund of an invoice's payment writes a refund of its own in invoice, in the transaction that moves this one: today's date, today's rate, and the payment there is not touched. An invoice that moved meanwhile is worked out again, up to three times. Money taken in another currency than the invoice's cannot be given back here (`payment.refund_currency`): nothing is converted.
- Pending may become done or failed. Done may become partly refunded or refunded. A partial refund may become refunded. Failed and refunded do not move.
- One link, and one transaction, per document. A link is 128 bits from the operating system's random source, so neither another link nor a payment's id or short reference leads to it. One made before that keeps working.
- A transfer confirmed for an invoice that cannot record the payment by name (no rate for the day of its currency, an amount past what the books hold) is refused with that error and stays pending.
- Money taken for an invoice whose payment cannot be recorded leaves the transaction done and names why in `unrecorded`, so it shows as waiting to be reconciled; the delivery that records it clears that. A delivery that can write neither the payment nor the reason fails.
- A PayTR payment of an invoice goes done only with the invoice's payment or the reason there is none, in that same write (`payment_transaction_paytr_is_placed`).
- A transaction keeps the day it went done (`done_on`), and the invoice payment it records is paid on that day, at that day's rate, even when a later delivery records it. A transaction from before schema version 12 has no such day and is recorded on the day it is delivered.
- The version moves by one on every update.

## The rules the code keeps

- A card provider is asked for an amount in the unit its own document names, which is not always the currency's own: Stripe and Adyen count an Icelandic króna times a hundred, PayPal counts whole forints. The table of each is in `src/units.rs`. An amount in an answer or a notice is read back at the same unit.
- PayTR is turned on only with its store number, its key and its salt, and the refusal names the one missing. A key kept before the other two were asked for stays, and the settings screen says what to add.
- A PayTR refund names the order's own number and is signed over the store's number, that order, the amount and the store's salt, as PayTR's refund page says. The salt is never sent, and without the two store values no refund is sent. A payment an older build started may hold the page's token instead of the order's number; PayTR knows no order by it, and the refund is refused as `payment.paytr_no_such_order`.
- A PayTR payment is started and its notice checked as PayTR's two iFrame API pages say. The start signs the store number, the order and the salt, among the other fields, and an order PayTR's form does not take is refused before it is sent. The notice's signature is over the order, the salt, the status and the total collected; what was asked is not signed and is believed only up to that total.
- A PayTR notice marks a payment paid only when it is signed and for the payment's own amount and currency. PayTR does not sign `payment_amount`, `currency` or `test_mode`, so each has to agree with the order: a test mark that is not the one the order was opened with, or is missing on a test's, is refused, whichever way the store is switched since, and an order with no row follows the store. A notice PayTR signed that is refused for one of these keeps the reason on its order (`refused_notice`), whatever became of the order, and the seller's list shows it until the order is paid or a person has dealt with it. A form in which a field comes twice or cannot be read, or that ends in the middle of an escape, is not read at all. A repeated notice changes nothing (`engine::paytr_told`).
- PayTR posts its notice to `/pay/paytr/notice` on the workspace's own address. The host names the workspace, as it does for every page of the server, and that is only where to look: the notice is then checked with that workspace's own key and salt, so one signed by another store, or sent to another workspace's address, is refused. The answer is the plain text `OK` once what the notice says is stored, or was stored before; a refusal and a busy database have no `OK` and no reason, and PayTR sends the notice again. What a notice did is one line in the audit chain. If that line cannot be written after the payment was stored, the order keeps that it is owed (`unnoted`), there is no `OK`, and the next notice of that order writes every line still owed, once each and in order.
- Each time a payer opens PayTR's page is an order of its own (`payment_try`), because PayTR takes an order number once. A payment has one open order at a time, held by a unique index, so two payers of one link are sent to the same page. A refusal closes its order and leaves the payment pending; a success pays it whenever it comes, after a refusal too. The first success is the payment. Money for a second order, or for a payment that is closed, is kept on its order by name and shown under **PayTR payments to look at**. So is money whose invoice did not take the payment (`unrecorded`), with the reason, until it is recorded.
- PayTR's settlement is one transaction: the order paid, the payment done, and the invoice's payment or why there is none. A stop leaves all of it or nothing, and PayTR says it again. What an older build left half way, and credits paid for and not given, are finished by the job (`payment.ask_paytr`) and listed until then; it also tries again what an invoice refused. Two passes and a notice at once record one payment.
- The list shows the newest 50 and says when there are more. A person may mark a payment that is on no invoice as dealt with (`payment.dealt_with`): who and when are kept (`dealt_by`, `dealt_at`), and nothing records it after. An order PayTR may still say the end of cannot be marked, unless PayTR said its money was given back.
- What PayTR's status page said of money given back, all or a part, is kept on the order (`returned_at`) apart from every other trouble, and the schema lets nothing clear it. It is written whatever state the order is in. The settlement and the repair read it in their own transaction and put nothing on the invoice; a payment that is on it already stays, and the order is listed. Only a person closes it, also while the order is open. PayTR naming other returns than before (`returned_what`, a digest) lists a closed one again. A returned order never takes the payment: its success closes that order, and another order of the payment may still pay it. Until a person has seen to the return the payer is offered no page of the payment, neither a new one nor one already open. An order still open ends when a person deals with its return, so another may be opened; PayTR is asked about it to its last turn. A return made after PayTR was last asked is not known here.
- The payer's page is `/pay/<link>`. It says ready, waiting, refused, paid, given back or closed from the books alone; what the browser brings back from PayTR is not read, and PayTR's own page saying success is shown as waiting until its notice is here. An invoice paid or cancelled another way meanwhile is not paid again. A quote is paid only while it is sent or accepted, and a document that is gone has no page unless its money was taken. The page names the company the document is of, and links to PayTR only while the document owes the amount; PayTR is asked about an open order all the same.
- PayTR sends the payer back to the workspace's address as the server was told it (`XLARGE_PUBLIC_URL`, or the workspace's own under `XLARGE_DOMAIN`). The host a request names is believed only when it is this machine's, because everybody with the link could name one for the next payer. With no address PayTR's page is not opened, the payer is told to ask the seller, and the settings screen says what to set.
- PayTR's page is a visit, not a frame. PayTR's page describes a frame and does not say that its page may not be visited; a frame would need our page's content policy opened to PayTR and to whatever bank its card check leads to, and a visit opens nothing.
- An order whose notice does not come is asked about on PayTR's status page (`payment.ask_paytr`): by a job, first five minutes after it was opened and then less and less often for about three days, and by a person at any time. An answer for the payment's own amount and currency, with the order's own test mark, is taken as a notice is. Error 004, no successful payment by that number, closes the order only once PayTR's page has been closed for five minutes. Any other answer leaves it open and shown to a person.
- A payment of a store in test mode is told apart from real money on the payer's page, on the document's pay link, in the list to look at, and on the invoice, where its reference begins with `TEST`.
- The payer's name, address, telephone, e-mail and network address are sent to PayTR and written nowhere. The address of PayTR's page is sealed while it is open and dropped after.
- A currency the provider's document does not name is refused as `payment.provider_currency`, and an amount finer than the provider counts as `payment.provider_amount`, both before anything is sent. No factor is assumed.
- The card terminal is asked for lira alone.

## PayTR's own pages

Every field and rule of PayTR in this module is from these, read on 2026-12-25:

| Page | What is from it |
|---|---|
| [iFrame API, step 1](https://dev.paytr.com/en/iframe-api/iframe-api-1-adim) | The start: its fields and their lengths, the signature, `test_mode`, `lang`, the thirty minutes the page stays open, the page's address, and that `merchant_ok_url` may be reached before the payment is approved. |
| [iFrame API, step 2](https://dev.paytr.com/en/iframe-api/iframe-api-2-adim) | The notice: its fields, the signature, the plain `OK`, the repeats, and that no session may guard its address. |
| [Status inquiry](https://dev.paytr.com/en/durum-sorgu) | The question, its signature, the decimal amounts and error 004. The page names no answer for a payment still under way. |
| [Refund](https://dev.paytr.com/en/iade-api) | The refund's signature and its answers. |
