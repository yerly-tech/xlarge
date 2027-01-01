# accounting

The ledger (spec 027): the chart of accounts, the journal and its months, the
postings from what the business did, and the statements read from them. An
accountant writes entries and closes months; the owner and the managers keep
the chart, the posting profiles and the workspace's own figures; everybody who
reads the ledger reads its statements, the profitability report (spec 079) and
the ledger's card on the management overview.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners, tax, currency, invoice |
| Schema version | 56 |

## What it holds

- **The chart** (`account`): a code of the Turkish uniform chart, or one of its
  sub-accounts, a name and a kind. Archived, never deleted. A workspace starts
  with the uniform chart (`tdhp`): every three-digit account the communiqué
  lists, 621 among them. Loading it again adds only a code that is missing. A
  name the workspace already set stays, and so does an account it opened
  itself (`120.01`). An account a later build adds reaches a workspace at its
  next boot.
- **The journal** (`journal_entry`): numbered entries of balanced lines, each
  line an account, a partner where it carries one, a debit or a credit. Kept;
  a mistake is reversed by another entry, on the same journal. A line may also
  carry analytic portions, in whole minor units of the
  workspace's currency, copied from the document's
  distribution. Each entry belongs to one journal: sales (`SAT-`), purchase
  (`ALS-`), bank (`BNK-`), cash (`NAK-`) or general (`YEV-`). Each journal
  counts each document year separately within its company and ledger.
  December entries posted in January continue December's count. Seals
  follow posting order across years. A posting chooses the journal
  from the document's kind. An entry written by hand stays on the general
  journal. Schema 30 (spec 204) gives every entry a fixed ledger, `VUK` or
  `TFRS_IFRS`. The migration labels existing entries VUK and creates one linked
  TFRS/IFRS base mirror of each, preserving its company, dates, lines,
  amounts and source keys. A late mirror keeps the original number if free,
  takes the next otherwise and extends its own ledger's seal chain. Repeating it adds nothing; running it again
  after an interrupted backfill creates only a missing mirror and leaves
  separate TFRS adjustments alone. Every new journal write is one transaction
  with two linked, balanced base entries. Each ledger takes its own number and
  seal; the posting key is unique within its ledger, and a failed pair leaves
  neither entry nor a consumed number. A base reversal also pairs and points to
  the corresponding entry in its own ledger. Schema 32 adds a separate balanced
  adjustment linked to the VUK base, with one named ledger, day, reason, author
  and caller-stable retry key. Its amounts arrive in whole minor units of the
  workspace currency. It changes neither base nor the other ledger; reversing
  it writes the opposite lines once in that same ledger, with another reason.
  The closed-period guard covers every write. A lock exception names one person,
  month and ledger. New grants expire at midnight at the end of the chosen day
  in the workspace's time zone. A single-ledger adjustment needs its own grant, while a dual
  base posting into a closed month needs both grants. The migration labels an
  existing grant VUK and preserves every other field, so it cannot be granted
  a second time under a different stored ledger value.
  Schema 44 adds an optional year-end mark to entries and held drafts.
  In schema 45 a closed depreciation month stays in the ledger check by company and document until reopening. Schema 48 resolves its notice when the wait changes or ends.
  Schema 55 installs the platform event that settles the reader’s list in the wait transaction.
  Schema 54 groups new depreciation waits per reader and releases each wait when it changes or ends.
  Schema 52 keeps the last financial year start month per company for both statements.
  Schema 49 distinguishes initial balances from carries. Only ordinary entries and initial balances contribute to balances. The sheet groups first-month carries against the preceding year end in each company and ledger. Its first month selects the business year. Earnings include prior distributions and transfers in 570/580/590/591. Both statements list omitted entries.
  Income and profitability exclude both marks. Schema 47 enforces each
  blocking budget across the workspace. Schema 53 excludes carried assets, liabilities and equity. A marked charge still consumes
  the limit. Clearing the account at year end does not restore it.
  Schema 43 stores the last seal and its number on `journal_watermark` for
  each company, ledger and journal. The first posting recovers older chains
  from their links and restores the counts for each year. Every insert moves
  the seal in posting order, even from an older writer. The full check still
  walks both chains and compares their ends with the stored seals. If a
  seal is missing from the watermark, the check finds the end from the links.
  A posting restores the numbering mark only while the count is current.
  The watermark's timestamp advances only for a newer stamp. Editor writes use the later of the two instants
  to check the grant. Record sessions use database time. The upgrade seeds the
  marks from stored entries without changing them.
  This single boundary covers hand-written, opening and provider-fee entries;
  scheduled journal drafts and deferral slices; invoices, payments, returns,
  notes, exchange differences and rounding; and every books-intake producer,
  including deliveries, receipts, stocktakes, counter sales, service, repair,
  production, expenses, assets, subcontracting, dropshipping, payroll and
  supplier or intercompany payments. The journal list and the trial balance,
  balance sheet, income statement, partner statement, analytic report and
  profitability report read one ledger at a time (spec 204). Each names the
  ledger it read and defaults to VUK; a screen may switch to TFRS/IFRS without
  changing the company or the document, and no report adds the two. Statutory
  output is always VUK, even when a shared report query asks for TFRS/IFRS.
- **Analytic accounting** (`analytic_plan`, `analytic_account`,
  `analytic_distribution`, `analytic_model`): plans and accounts, and a
  distribution on an invoice, bill or expense line whose shares add to 100,
  kept in the document's company and carried by that company's posting only.
  A model names the same shares for one ledger account, or for every line
  when it names none. The posting run carries a stored distribution when the
  document has one, and otherwise the model. A model that names the line's
  account beats a general one; two that name the same thing, the lower code.
  It lands on the income or expense line, or on the stock line when the
  entry has neither. The report adds those portions by analytic account and
  period, in the same minor units. A debit portion is positive and a credit portion is
  negative, so a reversal nets to zero.
- **Months** (`fiscal_period`, `fiscal_period_key`): closed by the owner,
  reopened with a reason; nothing is written into a closed month.
- **Posting profiles** (`posting_profile`): which accounts each kind of
  document moves, as rows the owner changes, never codes in code. Sales, returns
  and price notes post what is owed (the gross less the VAT the customer withholds)
  and the withheld VAT on its own line. Seeding appends a missing
  `withheld` line to `credit.price`, `debit.note` and their `.abroad`
  profiles, preserving existing accounts and line positions. In posting
  profiles, assign the same withholding account as on the sale. The line
  ships with no account. A document that withholds nothing skips the empty
  line. A withheld amount with no account is refused, and the ledger check
  names that line. The owner and the accountant of a company are told how many
  errors the check found in its books. This build names no account for it (spec 163). The night's
  run (`accounting.post`) posts every issued invoice, payment and return from
  invoice, and every entry the books are owed for goods (below), once each.
  A payment in another currency clears the receivable at the invoice's rate.
  The gap to the rate of the day the money arrived is its own entry, once:
  a gain on 646 or a loss on 656, against the same cash account (spec 178, A8).
  Money given back of a payment is a document of its own (`refund:<id>`), on
  the day it was given back, under the payment's own profile with its amounts
  below nought, and its exchange difference is its own entry too. The
  payment's entries are never touched by it, so a refund after the month
  closed leaves that month as it was. Refunds and both exchange differences
  follow the cash account debited by the posted payment, even if the profile
  changes. A closing difference follows the customer debit on the sale.
  If the sale had nothing due, it follows the first debit note that
  raises the customer balance.
  What the returns and price credits of an invoice line leave of its taxes, or
  took too much, is an entry of its own (`closing:<document>:<line number>`),
  once, when a note or return ends the line, by that document's profile. A
  line whose documents add up to it has none. A zero net after a down
  payment or an old credit can still leave VAT or withholding on other
  lines. The invoice closes only when every line has ended. Voiding a
  return reopens any amount closed for goods the customer holds again,
  even if all older returns have been voided.
  Our return to a supplier in another currency debits 320 what the IADE says
  and credits 153 what its goods took off the stock, at the rate they came in
  at. The gap to the rate of the IADE's day is in the same entry: a gain on
  646 or a loss on 656. In the workspace's own currency 153 is credited the
  IADE's net. An entry already posted is not posted again.
  A document whose amount comes out below nought (a share of a receivable
  that payments an older build recorded had already passed) is posted as a
  correction: each line that comes out below nought goes, above nought, to
  the other side, so the VAT and the withholding keep theirs and the entry
  balances. A document whose gross is nought while another part is not (a
  customer return whose withholding cancels such a share) is posted the same
  way and judged by its drafted lines. An entry stands for its document while its amount is the same
  and no account both name has moved to the other side: a gain that becomes
  a loss of the same amount is reversed and posted again.
- **What the books are owed for goods** (`posting_intake`, spec 079): stock and
  purchase write the platform's `books.entry_due` inside the transaction that
  moved the goods, so this module depends on neither; its subscriber keeps each
  once, product by product. The posting run also collects book events still
  waiting in the outbox, while the ordinary drain still owns their delivery. A
  delivery's cost goes to 621 against 153, a
  customer's goods back on a shelf put it back, a receipt goes to 153 against
  320, and a supplier's invoice adds its VAT (191 against 320) and any price
  difference (153). The cash rounding on another company's bill is posted
  apart (`supplier.rounding.up`, `supplier.rounding.down`), on the account of
  the seller's setting against 320. A supplier's debit note posts one balanced document
  (`supplier.debit`): net to 153, input VAT to 191 and gross to 320, once.
  A payment to a supplier debits 320 and credits 100, 102
  or 103 (a cheque given; 101 stays cheques received), and voiding it writes
  the opposite entry. One the closed month refused is a finding and is not
  posted, including after the month is opened. The dashboard's supplier total
  is the credit balances on 32, read from the journal when it is shown: a
  receipt already owed is in it, and a payment brings it down (spec 142).
  Each line's cost is rounded,
  and their sum posted.
  Deliveries and receipts before the version that brought this are not posted
  after the fact: the opening entry is the accountant's.
- **The workspace's own figures** (`kpi`, `kpi_month`, spec 079): a name, a
  unit, whether more or less is better, and month by month a target and the
  value reached.
- **Period budgets** (`budget`, `budget_line`, schema version 33): the header
  names its days and what exceeding it does — a warning on the budgets
  screen, or the entry refused — and a line names the chart account, maybe
  the analytic account (a cost centre) it watches, and the amount. The
  actuals are never stored: the budgets screen reads them from the journal,
  the VUK ledger, over the line's days, an income, liability or equity
  account read the other way up, and an analytic line reading only its cost
  centre's portions, at the places of the workspace's currency. The line
  keeps those places (schema version 39), because the journal's event cannot
  read the workspace's currency. A blocking budget is enforced by the journal's own
  event: the entry that would pass it is refused, and two entries posting to
  one budget line at the same moment collide on the line's key row, so the
  one run again reads the other's write. Only the VUK row of a pair is
  checked; the TFRS/IFRS mirror is the same money. Budgets and their lines
  are kept, never deleted; a budget put away stops watching. The budgets
  screen lists the lines by budget name, then account code and cost centre.

## The rules the database keeps

- An account's code is unique, an account is kept, and its version moves with
  every change.
- An entry is whole and balanced, its number unique in its company and ledger,
  one posting key written once per ledger (`journal_entry_posted_once`); a base
  link names at most one TFRS/IFRS mirror, and an entry is kept. An adjustment
  names a VUK base in its company and a reason; its reversal names the adjustment
  and stays in its ledger and company. The only update the database permits is
  the schema-30 transaction labelling an old row VUK.
- Nothing new lands in a closed month: every ordinary entry and every close or
  reopening of a month writes the month's key row, so the two cannot pass each
  other (`just rehearse books`). The historical schema-30 mirror backfill is the
  only exception and changes no period or amount. A month reopens only with a reason.
- A posting profile's lines balance, nets against nets and VATs against VATs;
  a profile is kept.
- An accrual source line is unique per company, cutoff and direction. Accrual
  source fields never change, its entry links cannot be replaced, and its rows
  are kept so an interrupted pair can resume.
- What the books are owed for goods is kept once per document, as it came.
- A figure's name is unique however it is typed; a figure has one row per
  month.
- A budget's name is unique however it is typed; its first day is not after
  its last day; a budget and its lines are kept. One budget holds an account
  and cost centre once, and a line's amount is above nought. A blocking
  budget refuses the journal entry that would pass it.

## Rules kept in Rust, and why

- The posting run compares what each document comes to with what stands for it
  in the journal, and reverses and posts again when it moved: the documents
  are another module's, read through its published door.
- The profitability report's totals are the ledger's; its rows by product and
  customer are read from invoice's `sold` and from the goods' own lines, each
  rounded the way the ledger posts it, so they meet the totals once the night's
  run has posted the period.
- **Accrued-order calculation and preview** (spec 203, round 1): a selected
  sales order contributes quantity delivered by the cutoff less quantity
  invoiced and returned by then; a purchase order uses received, billed and
  returned quantities. Cancelled and unconfirmed orders, undelivered or
  unreceived lines, fully covered lines and down-payment lines are excluded.
  Price credit notes reduce the line's net value; VAT is never included. Each
  line uses its order price, discount and the order currency's rate at the
  cutoff. Exact integer ratios replace decimal money arithmetic: the discounted
  unit price and final net amount are rounded half up to whole minor units, and
  the rounded line amounts are summed. The preview groups those lines by order,
  shows quantity, the unit price in order-currency minor units and the amount
  in base-currency minor units, and refuses a mixed-direction or
  mixed-currency batch.
- **Accrued-order posting** (spec 203, round 2): the `accrual.sale` and
  `accrual.purchase` posting profiles default to 181 against 600 and 153 against
  381. The accountant may change those accounts; accrued income must be an asset,
  accrued expense a liability, and the purchase debit follows the stock or
  expense rule. The whole-kuruş line amounts make one balanced accrual on the
  cutoff and an exact mirror on the next day. Both are posted through the common
  writer, so VUK and TFRS/IFRS each receive their own linked, numbered and sealed
  accrual and reversal. No VAT, stock, COGS, receivable or payable is added.
  `accrual` keeps the selected orders and both VUK entry links; `accrual_line`
  reserves each source line once per company, cutoff and direction. Posting
  recalculates the sources and refuses a stale preview. A retry or overlapping
  run returns the existing pair, while an interruption after the base posting
  resumes its reversal without writing another accrual. Both period guards apply.
- **Accrued-order workflow** (spec 203, round 3): the accountant chooses a
  direction and period end, selects eligible orders, reviews the grouped preview
  and confirms the pair. The default cutoff is the previous month end and the
  reversal is the following day. The posted result opens both journal entries.
  The wizard and its errors are translated in Turkish, English and German.

## Screens

The chart and an account, the journal and an entry, the months, the accrued-order
wizard, the posting profiles, the trial balance, the balance sheet, the income statement, the
partner statement and balance, the ledger check, the profitability report,
our figures, the budgets, and the ledger's card on the management overview.

Every journal-driven report screen carries the ledger selector, VUK on open
and TFRS/IFRS on request (spec 204). The journal list filters and labels its
ledger the same way. The net-style figures are that one ledger's; a TFRS-only
reclassification or a VUK-only reversal shows on its own screen and never on
the other, and both stay in the audit chain.

The trial balance says that XL makes no e-Defter file or VAT return
(spec 186), and that an approved provider makes the e-Defter file. No module
here writes a berat or sends one. The journal stays, and the download on that
screen stays the trial balance. Nothing is signed, and this build holds no
signing key. The statutory action reads VUK only, whatever ledger the shared
trial-balance query names (spec 204).
