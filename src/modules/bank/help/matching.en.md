+++
id = "bank.matching"
module = "bank"
lang = "en"
title = "Matching a bank statement to invoices"
screens = ["bank.accounts", "bank.lines", "bank.line", "bank.suggestion", "bank.rules"]
asks = ["reconcile bank transactions with invoices", "which invoice did this transfer pay", "add our company bank account and IBAN"]
+++
You record which invoice a payment into the bank settles by matching the statement's lines. When a match is confirmed, the payment is written onto the invoice by itself.

## How to do it
1. The first time, the owner or a manager adds the account on **Bank accounts**, under **Commercial**, with **Add a bank account**: **Name**, **Bank**, **IBAN** and **Ledger account**.
2. Open **Bank statements** and enter what the bank reports with **Add a statement line**: **Bank account**, **Day**, **Amount**, **In or out**, **Description**, **Counterparty**. Many lines at once can be loaded from a spreadsheet on **Imports**, under **System**.
3. Click an open incoming line. Open invoices of its amount and currency are suggested, each with a **Score** for the counterparty's name.
4. Click the right suggestion, then **Confirm the match**, and confirm.
5. For a line that pays no invoice, click **Set aside**; **Open again** brings it back.

## Good to know
- Only money in pays an invoice, and an invoice in another currency is never suggested.
- A confirmed match writes a payment on the invoice by **Bank transfer**, with the bank's line id. **Undo the match** voids that payment and opens the line again. If money was already given back of that payment, the match can no longer be undone.
- A line whose bank id is already recorded for the account is not added twice.
- An IBAN with the wrong length or check digits is not kept.
- With **Match in bulk**, the owner or a manager confirms every suggestion at or above the **Least score** they give.
- A CSV, CAMT.053 or MT940 file loads its lines onto the account. A line already recorded is skipped, and the screen says how many were added and how many skipped. Where the bank writes the same reference on every line (NONREF, 0, 9999999999), a line is told by its day, amount, text and place among equal lines. An amount is rounded half-up to the currency's places.
- An MT940 file has to add up: its opening balance and its lines give its closing balance, page by page. When they do not, nothing is loaded, and the message names the statement and the difference.
- **Reconciliation rules** propose a ledger account and a partner from the description, the amount, or both. Confirming a proposal records that choice. It does not write a payment.
