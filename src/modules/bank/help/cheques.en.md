+++
id = "bank.cheques"
module = "bank"
lang = "en"
title = "Keeping track of cheques"
screens = ["bank.cheques", "bank.cheque", "bank.account", "bank.cheque_book"]
asks = ["log a cheque from a customer", "a cheque bounced, what do I do", "cheques due next week"]
+++
The list shows unsettled cheques, earliest due first. The totals above it include all cheques, grouped by kind, state and currency. Enter new cheques in Turkish lira.

## How to do it
1. In the menu, under **Commercial**, open **Cheques** and click **Add a cheque**.
2. Choose the **Kind**, **Received** or **Issued**; enter the **Partner**, **Bank**, **Amount** and **Due**. A received cheque needs the **Number** on the paper. An issued cheque takes the next number of the company's series when none is typed. Click **Add a cheque** again.
3. Open the cheque in the list. **Move the cheque** shows only the next states allowed. If there are none, the button disappears.
4. Choose what happened under **To** and confirm.

## A prenumbered cheque book
1. The owner or a manager opens **Cheque printing settings** on the bank account, enables **Prenumbered cheque book** and sets the next leaf number, positions in millimetres and stub printing.
2. When you add an issued cheque, choose that bank account under **Bank account**.
3. Open **Cheque book** on the account. **Print the cheque batch** appears only with prenumbering on. Check the proposed first leaf number against the paper and correct it if needed. When you confirm, XL numbers all issued cheques on this account that have no leaf yet, in due date order.
4. To void a leaf already in the book, choose **Void a cheque leaf**, enter its number and confirm. The leaf stays in the book as void and its number is never used again. The cheque is left out of later batches and gets no new leaf number.

## Good to know
- A received cheque starts **In the portfolio**. From there it goes **At the bank**, **Endorsed on** or **Given back**; a cheque at the bank becomes **Cleared** or **Bounced**.
- An issued cheque starts **Issued** and then becomes **Cleared** or **Bounced**.
- A cheque moves only along these ways. If someone else moved it while you were looking, your change is refused; open the screen again.
- Each morning XL checks unsettled cheques due within a week. The owner and accountant each get one notice per cheque.
- The same cheque cannot be recorded twice. A cheque is never deleted; it stays on the record.
- **Print the cheque leaf** downloads the issued or received cheque as a PDF, with its number, payee, amount and due day.
- Moving a cheque writes nothing to the ledger. To record that an invoice was paid by cheque, use **Record a payment** on the invoice and choose **Cheque** under **How**.

Cheque amounts in words use the currency’s own fractions. Yen have no fractional part, Turkish lira use hundredths and Kuwaiti dinars use thousandths.
