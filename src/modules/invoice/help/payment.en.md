+++
id = "invoice.payment"
module = "invoice"
lang = "en"
title = "Recording a payment"
screens = ["invoice.receivables", "invoice.invoice", "invoice.payment", "invoice.aging"]
asks = ["customer paid, where do I enter it", "who owes us money and how late", "record a partial payment"]
+++
When a customer pays, you record the payment on the invoice it is for. Each invoice then shows how much is still open, and you can see whose payments are late.

## How to do it
1. In the menu, under **Commercial**, open **Receivables**. The list shows the open invoices with their due day and the days overdue.
2. Click the invoice's row.
3. Click **Record a payment** and enter **Paid on**, **Amount**, **How** (**Bank transfer**, **Cash**, **Card**, **Cheque** or **Other**) and a **Reference**.
4. Click **Record a payment** again. The invoice's **Payment** becomes **Partly paid** or **Paid**.
5. To see, customer by customer, how much has been waiting and for how long, open **Receivables aging**.

## Good to know
- A payment is in the invoice's currency, is never more than is still open, and is never dated in the future.
- A payment is never changed or deleted. If it was recorded by mistake, the owner or a manager voids it on the payment's screen with **Void the payment**, giving a reason; the record stays.
- Money given back to the customer is a refund, not a void. It is recorded on its own day and the payment stays as it was: its screen shows what was **Refunded** and what is **Still held**. The invoice is open again by that amount. A payment with a refund can no longer be voided, and a refund is never changed or deleted.
- A refund in another currency uses the exchange rate of the day it was given back. If that day has no rate, nor any day before it, the refund is refused and the message names the currency and the day.
- When an invoice is still open past its due day, the managers are told; after thirty days, the owner too.
- If a customer's return comes to more than they owed, the difference is shown apart under **What we owe customers**.
- A match confirmed from a bank statement records the payment on the invoice in the same way.
- A payment term gives each installment a percentage and a number of days. Drafts count from the day you write them. When you issue the invoice, the installments and early discount count from the issue day. The due day is the latest of them. An early discount, such as 2 percent within 10 days, is offered beside that day. Each installment is a whole number of the currency's minor units, and what is left after the earlier ones is on the latest.
- A euro invoice whose company has exactly one euro bank account prints an EPC QR for that account and the amount still open. Another company's account is never printed: a company with no euro account, or with two, prints no EPC QR.
- A payment against an invoice in another currency needs the exchange rate of its day, or of the latest day before it that has one. If there is none at all, the payment is refused and the message names the currency and the day: the invoice's own rate is never used in its place.
- In lira, each payment takes its share of what the invoice put on the customer's account, so the payment that settles the last cent leaves the account at exactly nought, with no kuruş left over. If the rate of the payment day differs from the invoice's, the difference is posted as an exchange gain or loss. What a payment took and brought is kept as it was recorded: a rate typed later, or a later payment, return or credit note, does not change it.
