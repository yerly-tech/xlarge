+++
id = "bank.matching"
module = "bank"
lang = "en"
title = "Matching a bank statement to invoices"
screens = ["bank.accounts", "bank.lines", "bank.line", "bank.suggestion", "bank.rules"]
asks = ["reconcile bank transactions with invoices", "which invoice did this transfer pay", "add our company bank account and IBAN"]
+++
Match incoming payments to customer invoices. If you use purchasing, match outgoing payments to supplier invoices too.

## How to do it
1. The first time, the owner or a manager adds the account on **Bank accounts**, under **Commercial**, with **Add a bank account**: **Name**, **Bank**, **IBAN** and **Ledger account**.
2. Open **Bank statements** and enter what the bank reports with **Add a statement line**: **Bank account**, **Day**, **Amount**, **In or out**, **Description**, **Counterparty**. Many lines at once can be loaded from a spreadsheet on **Imports**, under **System**.
3. Click an open line. Suggestions are invoices from the same company with the exact amount outstanding in the same currency. **Score** reflects how closely the names match.
4. Click the right suggestion, then **Confirm the match**, and confirm.
5. For a line that pays no invoice, click **Set aside**; **Open again** brings it back.

## Good to know
- A confirmed match writes a payment on the invoice by **Bank transfer**, using the bank's line ID or, if absent, the description. Do not enter the payment on the invoice again. **Undo the match** voids that payment and opens the line again. If the payment was already voided on the invoice, it only opens the line. If you have already refunded part of the payment, the match can no longer be undone.
- A line whose bank id is already recorded for the account is not added twice.
- XL checks the length and check digits of the IBAN.
- With **Match in bulk**, the owner or a manager sets the **Least score** and confirms. XL takes the best suggestion meeting that score for each open line and records the payment on the invoice. If a match fails, the others still go ahead.
- For CSV, CAMT.053 or MT940, click **Load a statement file**, choose the account and **File format**, then paste the text into **Statement**. A line already recorded is skipped, and the screen says how many were added and how many skipped. Where the bank writes the same reference on every line (NONREF, 0, 9999999999), a line is told by its day, amount, text and place among equal lines. An amount is rounded half-up to the currency's places.
- An MT940 file has to add up: its opening balance and its lines give its closing balance, page by page. When they do not, nothing is loaded, and the message names the statement and the difference.
- **Reconciliation rules** only lists rules. You cannot add rules or confirm their suggestions on these screens yet.
