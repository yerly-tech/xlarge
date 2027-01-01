+++
id = "payment.about"
module = "payment"
lang = "en"
title = "Taking a payment"
screens = ["payment.settings", "payment.refunds", "payment.return_payment"]
asks = ["how do I turn on a payment provider", "where is the iyzico key stored", "which address do I give iyzico", "why does a payment wait for iyzico", "what does PayTR need", "which address do I give PayTR", "how does my customer pay with PayTR", "why does a payment say waiting for PayTR"]
+++
A workspace takes a payment on a quote, an invoice, a shop cart or a public course with its own provider. The card is never typed here. On **Cards and terminal**, choose a saved card by its name and last four digits. Only configured providers appear, and credit purchases offer only those that can take payment for the package. The terminal starts payments in lira only.

## How to do it
1. Open **Payment** under **Commercial**.
2. Turn **Demo** on only while the workspace is on a trial, with **Save Demo**.
3. Turn **Bank transfer** on with **Save bank transfer**. Pick a **Currency** and an **IBAN** of one of your company's bank accounts. Each company names its own IBAN, one per currency.
4. For **iyzico**, tick **On**, enter the **API key** and **Secret**, then click **Save iyzico**. Leave both fields empty later to keep the saved values.
5. Copy the **Address to give to iyzico** from the same screen into iyzico's merchant panel, under Settings > Merchant Settings > Merchant Notifications. Then write to entegrasyon@iyzico.com and ask for signed notifications (X-IYZ-SIGNATURE-V3). One without a signature is not accepted.
6. For **PayTR**, tick **On**. Enter the store number, merchant key and salt from the Information page in PayTR’s merchant panel. Click **Save PayTR**. Leave the key and salt empty later to keep them.
7. Copy the **Address for PayTR's notice** from the same screen into the notification address (Bildirim URL) in PayTR's merchant panel. PayTR calls it when a payment ends.
8. Pay one invoice yourself while **Live** is off. The page says it is a test and no money is taken. When PayTR has switched your store to live, turn **Live** on and save.
9. Open an issued invoice with money still due or a quote you’ve sent. Click **Open a PayTR pay link** and send the **Page for the payer** to your customer. The button isn’t shown if a payment was already started for this document.

## Good to know
- The key, the secret and PayTR's salt are sealed. The screen, a takeout and the log do not show them. **Secret kept** says only that one is there.
- PayTR set up before the store number and the salt were asked for keeps its key. The screen says which of the two to add.
- The customer types the card on PayTR's page, never here. Until PayTR confirms, both of you read that we are waiting for PayTR, even if PayTR's page already said success.
- If PayTR refuses the card the customer can try again from the same page. Two people with one link are sent to one PayTR page, so the invoice is paid once. The page names the company that issued the document. A quote you have not sent, or that was turned down, cannot be paid.
- If PayTR's notice does not arrive, PayTR is asked by itself, first after five minutes. What stays unclear, a notice that did not fit the payment, money PayTR collected twice, and money whose invoice did not take the payment are listed under **Payments to review**, the newest 50.
- Money that is not on its invoice yet is tried again every few minutes. Once you have given it back in PayTR's panel, or settled it another way, choose its order number and press **Mark as dealt with**. It then leaves the list and is not put on the invoice later. The screen keeps who marked it and when.
- An invoice's payment that came by PayTR's notice reads **The system, not a person** as the one who recorded it.
- A PayTR payment made in test mode reads **Test, no money**, and its reference on the invoice begins with TEST.
- A test payment closes its invoice as real money does. To undo it, open the payment from the invoice: the owner or a manager presses **Void the payment** and gives a reason, and the invoice is owed again. Its pay link stays used, so test with an invoice your customer will not pay with PayTR.
- A PayTR payment is given back in PayTR's own panel. If you do that after the payment is on the invoice, you are not told here: open the payment from the invoice, press **Void the payment**, and if you gave back only a part, record what you kept as a payment by card. If PayTR says it gave money back before that, the payment is listed under **Payments to review** and is not put on the invoice by itself.
- When a customer pays on iyzico's page, iyzico tells us by itself, and the booth, the course, the ticket or the order is given even if the customer closed the page. A notice is only a reason to ask iyzico: its answer is what counts.
- If no notice comes, iyzico is asked by itself, first after five minutes, then less and less often for about three days. **Ask iyzico now** asks at once.
- A payment iyzico is still reviewing is neither paid nor failed. It is recorded once iyzico lets it through.
- Money from iyzico that no longer fits is listed under **Payments to review** with the reason: the place is gone, the amount is another one, or the same thing was paid twice. Give it back in iyzico's merchant panel, then press **Mark as dealt with**.
- A live workspace cannot turn Demo on.
- **Live** sends iyzico to its live host. Off uses the sandbox.
- A transfer shows the IBAN of the company the quote or invoice belongs to, never another company's. You can name an IBAN only for a company you belong to.
- The first IBAN a company names for a currency is used at once. Changing it to another account waits in **Approvals** until someone else says yes, a manager unless your workspace has set another tier.
- A transfer keeps the IBAN it was prepared with. A new IBAN shows only on transfers prepared after the change is approved.
- **Fee profile** is the posting profile that will carry the provider's fee. Until that profile names an account, the fee is kept and not posted.
- A refund of an invoice's payment is recorded on the day you give the money back, at that day's rate, and the payment itself stays as it was. A payment taken in another currency than its invoice's cannot be refunded here, because nothing is converted. If settlement was interrupted, a refund first records the payment on its original day. If the invoice was cancelled or the payment exceeds its open balance, the refund is recorded on the transaction alone.

Open **Refunds**, select the payment and check how much is left. A full refund, including the last of several parts, releases unused tickets, booths and course access and removes unused credits. For a partial refund or a purchase already used, choose **Take it back** or **The customer keeps it**. Scans, course progress and credits already spent stay on record. Stock and till returns stay separate.

For 15 lira, enter **15** or **15.00**. For refunds made by the provider, open the payment marked **Your decision is needed**. Saving your choice sends no more money. If usage changed, reopen the refund and check the latest activity.

Only record a refund you already made in the provider’s panel. Saving here sends no money.
- The order and the payment review list show the advance requested, received and still due. A refund increases the amount due until confirmation. If money arrives after a request closes, check the order and choose **Apply to order**. If the order has been cancelled or paid, review the receipt before returning it.
- Payments on the advance invoice also count toward the order. If an edit brings the advance down to what you have received, the order confirms and the request closes. After you apply a late payment, the customer can pay the remaining balance. Receipts awaiting a refund on cancelled orders stay in the list.
- Voiding a receipt removes it from the advance. A replacement counts once. If you entered a receipt before the payment was booked, check both amounts in payment review. Choose **Same payment** to count only the invoice receipt. Choose **Separate payment** if you received both. The amount above the open balance becomes customer credit.
- If you change the order currency, you still see each amount in its original currency. Only payments in the order currency count toward the advance.
- Choosing Same payment closes the card payment. It counts nothing toward the advance. You cannot undo this.
