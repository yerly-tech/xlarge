# bank

Bank accounts, statement lines and cheques. An account's name, bank and ledger can change on its detail screen; it is archived rather than deleted. A CSV, CAMT.053 or MT940 file loads lines onto an account; a line already recorded is skipped, counted and shown to the person who loads the file, and an amount is rounded half-up to the currency's places. A reference that is a filler (`NONREF`, noughts, one digit repeated, a value on several lines of the file, or one recorded for another day or amount) is no reference: the line is told by its day, amount, text and place among equal lines. An MT940 file's opening balance and lines have to give its closing balance, page by page; otherwise nothing is loaded, and the refusal names the statement and the difference. A reconciliation rule proposes a ledger account and a partner from the description, the amount, or both. Confirming the proposal records that choice and does not post a payment: paying an invoice is still the statement match. An invoice asks, through its own port, for the one live euro account of its own company; two live euro accounts in that company, or none, is no answer, and another company's account never is. The cheque wording helper uses the ISO currency code to choose the fractional unit when no explicit precision is supplied. A prenumbered cheque book belongs to one bank account and company. Batch printing takes its next leaf numbers in order, a used number is refused, and a void leaf stays in the book without being reused. The account also keeps the whole-millimetre positions of the date, payee, amounts and memo, and whether the stub prints.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners, invoice, accounting, currency |
| Uses | purchase |
| Schema version | 4 |

## The rules the database keeps

List every rule the schema enforces, in plain words. A rule that is only in
Rust belongs here too, with the reason it could not be in the schema.
