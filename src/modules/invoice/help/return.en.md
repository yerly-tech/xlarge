+++
id = "invoice.return"
module = "invoice"
lang = "en"
title = "Recording a customer's return"
screens = ["invoice.invoice", "invoice.return"]
asks = ["customer sent some goods back", "record returned items on an invoice", "print a return slip as PDF"]
+++
When a customer sends back part of what you invoiced, you record the return on that invoice together with its document. A return lowers what is still open on the invoice.

## How to do it
1. Open the issued customer invoice the return belongs to, from **Invoices** or **Receivables**.
2. Click **Record a return**.
3. Under **Document**, choose **The customer's return invoice**, **Expense voucher** or **Return form**. For the customer's return invoice, type its number into **Their return invoice number**. Enter the **Document date** and click **Record a return** again.
4. On the return's screen, click **Add a returned line** and type the line's **No.** on the invoice and the **Quantity** that came back.
5. Take an expense voucher or a return form with **Download as PDF**.

## Good to know
- No more of a line can come back than was invoiced, less what came back already. The screen shows **Invoiced**, **Came back** and **May still come back** for each line.
- A return gives back the returned part of a line as it was billed, VAT and any loyalty discount included, so an item priced 120.00 with VAT included gives back 120.00.
- When a line comes back in parts, returns and price credits together take back the VAT of everything taken back so far, rounded once. Two equal returns can therefore differ by a kuruş.
- The VAT and the withholding on every return and price credit note are right for its own net, to within one kuruş, and the withholding is never more than the VAT. This is true of the last one too. Rounding tax on the invoice total can leave a small difference on a line. The journal shows it separately when the line ends.
- A line ends when you have credited or taken back its full net amount, or when all its goods have come back. A down payment or an older credit can bring the invoice net to zero sooner. Any tax still due or owed to the customer stays on the account until the last line ends.
- Voiding a return reopens the amount for goods the customer has again, even if you have voided every older return.
- Cash rounding stays until the last line ends. A separate journal entry then reverses it on the original account. Voiding a return that reopens the sale restores the rounding. The return document stays unchanged.
- Even if a down payment covered the bill, a return can leave a credit after withholding. The ledger converts that credit at the invoice rate. If a debit note uses up the credit, any exchange difference goes to the customer account.
- When you void a return, the balance, VAT and withholding reflect the other returns and price credits in their original order. This includes partial returns. A return recorded at zero keeps that amount. The journal shows any difference separately, even if the original month is closed.
- Returns and price credits recorded before this rule were rounded one by one, and price credits gave back no withholding. When the last part of such a line comes back, what they left is closed by the same kind of entry, saying it closes an old difference. The old documents do not change.
- A customer's return invoice with the same number cannot be recorded twice.
- A return is never dated in the future.
- A return is never changed or deleted. If it is wrong, the owner or a manager voids it with **Void the return**, giving a reason.
- If a return comes to more than the customer owed, the difference is shown apart under **What we owe customers** on the **Receivables** screen.
- On an invoice in another currency, a return takes its share of what the invoice put on the customer's account in lira. The return that settles the last cent takes what is left, so the account ends at exactly nought; a kuruş of difference lands on returns, and the VAT stays its own conversion.
