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
1. Open the issued invoice the return belongs to, from **Invoices** or **Receivables**.
2. Click **Record a return**.
3. Under **Document**, choose **The customer's return invoice**, **Expense voucher** or **Return form**. For the customer's return invoice, type its number into **Their return invoice number**. Enter the **Document date** and click **Record a return** again.
4. On the return's screen, click **Add a returned line** and type the line's **No.** on the invoice and the **Quantity** that came back.
5. Take an expense voucher or a return form with **Download as PDF**.

## Good to know
- No more of a line can come back than was invoiced, less what came back already. The screen shows **Invoiced**, **Came back** and **May still come back** for each line.
- A return gives back the returned part of a line as it was billed, VAT and any loyalty discount included, so an item priced 120.00 with VAT included gives back 120.00.
- When a line comes back in parts, returns and price credits together take back the VAT of everything taken back so far, rounded once. Two equal returns can therefore differ by a kuruş, and together they come to exactly the line's VAT.
- Returns and price credits recorded before this rule were rounded one by one. When the last part of such a line comes back, what they left is posted as an entry of its own in the journal, saying it closes an old difference. The old documents do not change, and the customer's account ends at nought.
- A customer's return invoice with the same number cannot be recorded twice.
- A return is never dated in the future.
- A return is never changed or deleted. If it is wrong, the owner or a manager voids it with **Void the return**, giving a reason.
- If a return comes to more than the customer owed, the difference is shown apart under **What we owe customers** on the **Receivables** screen.
- On an invoice in another currency, a return takes its share of what the invoice put on the customer's account in lira. The return that settles the last cent takes what is left, so the account ends at exactly nought; a kuruş of difference lands on returns, and the VAT stays its own conversion.
