+++
id = "expense.about"
module = "expense"
lang = "en"
title = "Expenses: claims with their receipts, approved by another and paid"
screens = ["expense.list", "expense.review", "expense.claim", "expense.line", "expense.categories", "expense.category"]
asks = ["claim my taxi and hotel", "why can't I approve my own claim", "read a receipt for me", "where does an expense post"]
+++
An expense claim is what you paid for the business out of your own pocket in one month, asked back: each expense a day, a category, the amount paid with its VAT, a note and the receipt. Each company numbers its own, like MSR-2026-0001, and a claim goes from draft to waiting for approval, then approved, then paid.

## How to do it
1. Open **My expenses** in the **Account** group and press **New claim**. Say **What for** and the **Month**, and press **New claim**.
2. On the claim's screen press **Add an expense**: the **Day**, the **Category**, the **Amount paid** with VAT inside, the **VAT** rate, a **Note** and the **Receipt**'s photo or PDF. Add as many as there are.
3. If your workspace has its own assistant, use **Read a receipt** with a photo. Check the expense marked **Read from the receipt**. If the date is missing, XL uses today. VAT may be blank. Editing the expense removes the mark.
4. Press **Submit**. From then on its expenses no longer change, and the managers are told.
5. A manager or the owner opens **Expense claims** in the **Commercial** group, opens the claim and presses **Approve**, or **Send back** with a **Reason**. A claim sent back is a draft again: put it right and submit it again.
6. Once the money is paid, they press **Record as paid** and give the account it was paid from: 100 for the cash, 102 for the bank.

## Good to know
- Nobody approves their own claim, a manager's or the owner's included: somebody else does.
- Approved, each category's expenses go to its own account (770 unless the owner or a manager changes it in **Expense categories**), the VAT to 191, and what is owed to you to 335. Paid, 335 is cleared against the account it was paid from. The entries reach the journal with the night's posting run.
- Nothing is paid from here: **Record as paid** says the business paid, by the bank or in cash.
- A claim is never deleted, and a paid one is kept as it is. A note on an expense is yours, and goes with your account if it is erased.
- **Re-invoice to a customer** appears for the owner or a manager on an approved or paid claim until it has been added to an order or invoice. First enter the product code under **Re-invoice product** for each category. Each expense uses the net amount and the product's sales VAT. Enter the customer code. XL adds the expenses to a confirmed, uninvoiced order. If several qualify, enter the order number. If the VAT is wrong, correct it on the order line before invoicing. If none qualify, XL creates a draft invoice. A second attempt is refused.
- The claim shows the posting date beside the approval date. Expenses and VAT use the earlier of the approval date and the last day of the claim month. If that month is closed, they use the approval date.
- Moving a draft claim to a month in another year assigns a new number in that company. The old number stays reserved.
