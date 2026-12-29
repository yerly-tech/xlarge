# loyalty

Programs that reward a customer: points for every kuruş spent, buy X get Y, a
discount code, a gift card and an e-wallet. A program has rules and rewards;
a customer carries a card or presents a code; every change is in the history.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners, products, sales |
| Uses where the workspace has it | pos (a discount on a till sale, and the points it earns) |
| Schema version | 4 |

## The rules the database keeps

- A program, a card and a code each have one code inside their company. A card
  and a code cannot share the same text.
- Programs belong to their creating company; rules and rewards follow the
  program, and cards and codes carry its company (spec 199). Redemption and
  history follow the document's company. A card or code can discount or earn
  only on a quote, order or till sale of that same company, including when the
  runner belongs to several companies. Existing rows read as `company:the`.
- A single-use code is spent once. `used_on` stays empty until it is used.
  One event refuses a second day, and another refuses any later change of a
  code that was already used.
- A card's points and balance are never below nought; a top-up is a positive
  whole-minor-unit amount. A card balance, a redemption and a history amount
  are integer minor units: whole kuruş for TRY (spec 200). A document's gross
  is converted once, half up at its currency's declared places, before points
  or a discount are computed. Schema 4 moves former major-unit rows to that
  scale once; a second application leaves them unchanged.
- A redemption is one per code (or card) and document, under a unique index.
- History is append-only: an update or a delete is refused.

## What it reaches

A discount is written on a quote or an order through `sales` and on a till sale
through `pos`, where the workspace has the till; this module never writes their tables. A confirmed order and a
completed counter sale raise an event, and this module earns the points on the
customer's card from it.
