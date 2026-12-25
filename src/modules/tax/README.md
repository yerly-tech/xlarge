# tax

The tax rates a workspace prices with (spec 013): VAT at 20, 10, 1 and 0 per
cent, each for selling and for buying, there on the first day. A quote's line,
and later an order's, a purchase's and an invoice's, takes its per cent from a
rate and keeps it; the tax amount is worked out on that line, never here.

| | |
|---|---|
| Edition | community |
| Group | master data |
| Depends on | nothing |
| Schema version | 4 |

## The rules the database keeps

- A code is one rate in a workspace, kept in capitals: `kdv20` and `KDV20` are
  the same rate, and a second is refused.
- A name is at most 120 characters.
- A rate is never deleted. Putting one away is archive, so a document that
  still names the code can find the row.
- A rate is a per cent between 0 and 100, and a rate is for selling or for
  buying (`sale`, `purchase`).
- A rate's per cent and its side are what it was made as (`READONLY`). When the
  law changes a rate, the new one is a new row and the old one is put away, so
  every document priced at the old one still means the old one.
- A declaration tag is a label of at most 40 characters (`declaration_tag`).
  It is not a KDV-1 box: XL does not fill in the VAT return (spec 186). A line
  copies the tag when it is written. The community report that sums by tag
  lives on the invoice.
- A formula, when a rate has one, is the tax amount instead of the per cent.
  It may name `base`, `quantity`, `unit_price`, `rate`, `weight`, `volume`
  and `category`. Empty is the per cent. The text is kept as the rate was
  made (`READONLY`); a new formula is a new rate.
- A change carries the version it read; one that does not is refused as
  `tax.stale`.

## And in Rust

- A rate is put away, never deleted: there is no delete action. Put away, it is
  left out of the list and of every picker, and a document that used it still
  finds it (`published::by_code`, `published::by_id`).
- The Turkish set is sown once per workspace, ever (`seed::once`): four for
  selling and four for buying.
- Setting a rate is the owner's and a manager's (`tax.admin`); everybody reads
  one. The previous system let an accountant too; an accountant and an operator
  hold the same rights until the ledger draws the finance line in P6.

## Not here yet

- The ledger account a rate posts to (191 and 391), with the chart of accounts
  in P6 (rules 209, 210, 420, 421).
- A product's default rate: the sales module's, with its list price, on the
  product's screen (spec 013).
