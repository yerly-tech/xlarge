+++
id = "payment.about"
module = "payment"
lang = "en"
title = "Taking a payment"
screens = ["payment.settings"]
asks = ["how do I turn on a payment provider", "where is the iyzico key stored", "what does PayTR need"]
+++
A workspace takes a payment on a quote, an invoice, a shop cart or a public course with its own provider. The card is never typed here.

## How to do it
1. Open **Payment** under **Commercial**.
2. Turn **Demo** on only while the workspace is on a trial, with **Save Demo**.
3. Turn **Bank transfer** on with **Save bank transfer**. Pick a **Currency** and an **IBAN** of one of your company's bank accounts. Each company names its own IBAN, one per currency.
4. For **iyzico**, type the **API key** and the **Secret**, then **Save iyzico**. Leave both empty later to keep the pair already stored.
5. For **PayTR**, type the **Store number**, the **Merchant key** and the **Merchant salt** from the Information page of PayTR's merchant panel, then **Save PayTR**. Leave the key and the salt empty later to keep the ones already stored.

## Good to know
- The key, the secret and PayTR's salt are sealed. The screen, a takeout and the log do not show them. **Secret kept** says only that one is there.
- PayTR set up before the store number and the salt were asked for keeps its key. The screen says which of the two to add.
- A pay link does not open PayTR's page yet, and a PayTR payment is given back in PayTR's own panel.
- A live workspace cannot turn Demo on.
- **Live** sends iyzico to its live host. Off uses the sandbox.
- A transfer shows the IBAN of the company the quote or invoice belongs to, never another company's. You can name an IBAN only for a company you belong to.
- The first IBAN a company names for a currency is used at once. Changing it to another account waits in **Approvals** until someone else says yes, a manager unless your workspace has set another tier.
- A transfer keeps the IBAN it was prepared with. A new IBAN shows only on transfers prepared after the change is approved.
- **Fee profile** is the posting profile that will carry the provider's fee. Until that profile names an account, the fee is kept and not posted.
- A refund of an invoice's payment is recorded on the day you give the money back, at that day's rate, and the payment itself stays as it was. A payment taken in another currency than its invoice's cannot be refunded here, because nothing is converted. If settlement was interrupted, a refund first records the payment on its original day. If the invoice was cancelled or the payment exceeds its open balance, the refund is recorded on the transaction alone.
