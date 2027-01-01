# expense

A person's expense claims (spec 113): what they paid for the business in a
month, asked back, each expense a day, a category, the amount with its VAT,
a note and the receipt; numbered MSR-2026-0001, one series per company,
submitted, approved by
somebody other than the claimant or sent back with a reason, and paid. The
books are told when a claim is approved and when it is paid. The claim and
VAT use the earlier of month end and approval, or approval for a closed month. Where the
workspace has a model, a receipt's picture is read into an expense for its
person to check.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | tax, products, partners, sales, invoice |
| Schema version | 10 |

## The rules the database keeps

- A claim moves draft → submitted → approved → paid, or submitted back to
  draft; any other move is refused, and a paid claim is final.
- Nobody approves their own claim: approved, `approved_by` is somebody other
  than its `person`.
- Only a draft's title and month change, and only a draft's lines are
  written, changed or taken off. Approving records the account it posted
  on the line, and that account stays when the category is renamed.
- A line's net and VAT add up to its gross; what was paid is more than
  nothing.
- Every write moves the version by one; a claim is never deleted, a category
  never deleted (put away instead), and a category's name is one of a name.

## The rules the code keeps

- Every line's write also writes its claim's row, in the same transaction,
  only while it is a draft: a line and a submit at once meet on that record
  (`just rehearse expenses`).
- The submit keeps what was asked for, the lines' gross; the approval posts
  from the lines and refuses where they say otherwise.
- A submitted claim is told to the managers of its company, or to the owner
  where it has none. An advance is given to somebody of the company it is
  written in.
- A move is made at the version read; a claim is its person's, or anybody's
  to whoever holds `expense.admin`; sending back needs a reason.
- Approved, one entry per category is due to the books (`expense.claim`, the
  category's account); paid, one (`expense.paid`, the account it was paid
  from). Both in the claim's own transaction.
- When a customer has an open order, its expense lines and the claim's
  link to that order are written together.
- Re-invoicing an approved or paid claim (spec 178, A40) writes each expense
  as a line on the customer's open sales order: confirmed, and not yet
  invoiced, of the claim's own company. Several open orders need a choice. None
  writes a draft invoice of that company.
  The line's unit price is the expense without VAT. Its VAT is the category's
  re-invoice product's default sales VAT, and that VAT can still be changed
  on the sales line. A category with no re-invoice product is refused, and the
  message names the setting. The record remembers the customer, the net
  amount and the order or the draft invoice, once. A second click writes nothing.
