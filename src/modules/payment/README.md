# payment

A workspace takes a payment on a quote, an invoice, a shop cart, a public course or an event registration with its own provider (spec 185). Demo is for a trial. A bank transfer shows the IBAN its document's company names. iyzico uses a key sealed on that workspace. The card stays on the provider's page.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | bank, invoice, sales, partners |
| Uses | accounting |
| Schema version | 13 |

## The rules the database keeps

- A provider is `demo`, `transfer`, `iyzico`, `paypal`, `adyen`, `mollie`, `stripe`, `paytr` or `param`.
- The iyzico key and secret sit in `payment_secret`, sealed, and that table grants nothing (`PERMISSIONS NONE`).
- PayTR's key and salt sit there the same way. Its store number is on `payment_provider` and is shown; a row from before schema version 13 has none.
- One transfer IBAN per company and currency, a live bank account of that company; a person reads and names only those of their companies.
- The first IBAN a company names for a currency is taken at once. A change of one already named waits for somebody else's yes (`payment.iban`, a manager unless the workspace has said otherwise).
- A transfer keeps the IBAN it was prepared with; an IBAN named later reaches only the transfers prepared after it.
- A transaction's amount, fee and refund are whole minor units of its currency, at the places that currency has. The fee is its own column.
- A refund cannot exceed the amount, and the state has to agree with what was given back.
- A refund first checks invoice access and currency, even if settlement stopped before recording the payment. An interrupted settlement finishes first. If the invoice was cancelled or the full receipt exceeds its current balance, the refund is recorded on the transaction alone. An invoice may count at fewer places than its currency has (a dinar at two, in a workspace that keeps its books in lira): a new payment of it, or a refund of one it recorded, that is finer is refused (`payment.amount_places`). One taken finer by an earlier version was never recorded on it, and is given back on the transaction alone, to its last minor unit. An older partial refund without a link or a known invoice refusal needs reconciliation (`payment.refund_unrecorded`).
- A refund of an invoice's payment writes a refund of its own in invoice, in the transaction that moves this one: today's date, today's rate, and the payment there is not touched. An invoice that moved meanwhile is worked out again, up to three times. Money taken in another currency than the invoice's cannot be given back here (`payment.refund_currency`): nothing is converted.
- Pending may become done or failed. Done may become partly refunded or refunded. A partial refund may become refunded. Failed and refunded do not move.
- One link, and one transaction, per document.
- A transfer confirmed for an invoice that cannot record the payment by name (no rate for the day of its currency, an amount past what the books hold) is refused with that error and stays pending.
- Money taken for an invoice whose payment cannot be recorded leaves the transaction done and names why in `unrecorded`, so it shows as waiting to be reconciled; the delivery that records it clears that.
- An order's prepayment asks for what its down-payment invoice will need before anybody is charged: when it is opened, when it is collected or the card page is asked for, and when a transfer is confirmed. A refusal names what is missing, and no money is taken. When that invoice is still refused after the money was taken, the transaction stays done with the reason in `unrecorded` and the order stays a draft. Confirming the order again says what is missing, and finishes both once it is there.
- A transaction keeps the day it went done (`done_on`), and the invoice payment it records is paid on that day, at that day's rate, even when a later delivery records it. A transaction from before schema version 12 has no such day and is recorded on the day it is delivered.
- The version moves by one on every update.

## The rules the code keeps

- A card provider is asked for an amount in the unit its own document names, which is not always the currency's own: Stripe and Adyen count an Icelandic króna times a hundred, PayPal counts whole forints. The table of each is in `src/units.rs`. An amount in an answer or a notice is read back at the same unit.
- PayTR is turned on only with its store number, its key and its salt, and the refusal names the one missing. A key kept before the other two were asked for stays, and the settings screen says what to add.
- A PayTR refund names the order's own number and is signed over the store's number, that order, the amount and the store's salt, as PayTR's refund page says. The salt is never sent, and without the two store values no refund is sent. A payment an older build started may hold the page's token instead of the order's number; PayTR knows no order by it, and the refund is refused as `payment.paytr_no_such_order`.
- A PayTR payment is started and its notice checked as PayTR's two iFrame API pages say. The start signs the store number, the order and the salt, among the other fields, and an order PayTR's form does not take is refused before it is sent. The notice's signature is over the order, the salt, the status and the total collected; what was asked is not signed and is believed only up to that total.
- A PayTR notice marks a payment paid only when it is signed, for the payment's own amount and currency, and not a test's on a live store. A repeated one changes nothing (`engine::paytr_notice`). No address of the server receives it yet.
- A currency the provider's document does not name is refused as `payment.provider_currency`, and an amount finer than the provider counts as `payment.provider_amount`, both before anything is sent. No factor is assumed.
- The card terminal is asked for lira alone.
