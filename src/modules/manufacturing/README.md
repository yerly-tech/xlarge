# manufacturing

Work centres, bills of materials and the orders that make goods by them
(spec 092): completed in one step, the components used, the goods made at
what they cost, and the books told what the operations added.

| | |
|---|---|
| Edition | community |
| Group | daily work |
| Depends on | products, stock; uses equipment, purchase, employees, attendance |
| Schema version | 13 |

## The rules the database keeps

- Every centre, bill, order, run, state, plan, batch and unbuild belongs to one
  company. An order uses a shelf, bill and centre of that company, and its stock
  and books stay there (spec 199), whichever company the person is working in.
- A work centre's code is one per company, folded; its cost an hour is not
  below nought; it has no daily limit until one is set (docs/invariants.md 313).
- A bill makes one product, not of itself; its components and work centres
  are this workspace's (299, 300); it is active and yields one unless said
  (297, 316).
- An order is a draft when new (308) and moves draft → confirmed → in
  progress → completing → done, or is cancelled before it is done, nothing
  else (304, 306, 307); done or cancelled, it is kept as it was and never
  deleted.
- The copy of the bill an order takes as it is confirmed is never written
  again (293, 294).
- Every write names the version it read.

## The rules in Rust

- An order's product is its bill's (315); it is numbered from its company's
  series (URT-2026-0001). The default shelf is chosen only in that company.
- Confirming copies the bill scaled to the quantity: each component's
  quantity, each by-product's quantity and each operation's minutes times
  the quantity over what a run yields (281), with the work centre's code,
  name and rate as they were (292). An operation that names another waits
  until that one is done or skipped. When the centre's day, read from its
  working calendar or else from the minutes it has, cannot hold the
  operation, the copy takes the alternative centre. A component's scrap percentage is
  allowed for in the copied quantity. An operation may keep a PDF or a
  picture, copied with it. A by-product's cost share is a
  percentage of the order, so the copy keeps it as it was.
- A phantom bill is a kit. Confirming it as an order is refused. A normal
  bill that uses the kit copies the kit's components, scaled, and stock is
  told those components so a sale reserves and ships them.
- A component supplied by manufacture, with a normal bill of its own, opens
  a confirmed order linked by `parent` when the parent is confirmed. A cycle
  through those bills is refused.
- A finished order puts each by-product onto the order's shelf. Its value
  is its share of the components' cost plus the operations' cost, cut down
  to the smallest unit of the workspace currency. The finished goods keep
  the exact remainder, including fractions from moving-average costs (spec 178).
  The order records the precision used for conversion. Reading costs pads
  missing decimal places without rounding finer values. Orders completed
  before schema 12 use two places for padding.
- Completing (305, 318) asks for a batch where the shelf holds the component
  in batches before anything moves (1128). One transaction (279) claims the order
  at the version read (eight at once leave one), takes the components at
  their moving average and puts the goods on the shelf. A tracked output
  takes the order number as its batch unless another is given. Lines for
  the same product and batch share one batch record. Each line keeps its
  own quantity and share of the cost. The goods
  carry the components' cost plus minutes times rate divided by 60 (282,
  283). The same transaction finishes the order, counts scrap at no extra
  cost (280, 291) and tells the books the
  operations' part as `production.conversion`, 153 against 373 (415). A
  person's hand-entered hourly cost is read on its own
  (`published::person_hour_cost`) and is not added to that conversion,
  which stays the work centre's rate. The
  components' cost leaves 153 and comes back on the goods, so stock's worth
  and the books' 153 move by the same amount (277). A refusal leaves the
  parts on the shelf and the order in progress at the same version.
- A finished order can be taken apart (spec 178). The goods it made leave
  its shelf and each component comes back in the batch the order used. The
  moves carry no value. The operations' books entry is reversed once, for
  the same amount, as `production.conversion_back` (373 against 153). The
  order stays done. The reversal and the stock moves commit together.
  By-products stay on the shelf. A second unbuild, an
  order that is not done, and goods no longer all on the shelf are refused.
- A draft can be split into two drafts of the same bill whose quantities
  add up, or two drafts of the same bill on the same shelf can be merged
  and the other cancelled. A confirmed order is refused, because the copy
  it took is frozen. The order screen shows each component against what the
  shelf holds: a draft is scaled from the bill, scrap included, and a later
  order uses the copy. Part of an order already confirmed is not split off.

## Planning

Spec 117. For each product with a reorder point (stock's, on the product's
card), a safety stock, a lot multiple and whether it is made or bought are
manufacturing's own (`mfg_plan`, keyed by company and product); a product with an
active bill is made unless it is said to be bought. The suggestions are
read, never kept (288): a product is suggested while its on hand plus what
is on order is below its point, on order being the open manufacturing
orders' quantities for a made product and purchase's open material requests
and orders for a bought one; the need is point + safety - on hand - on
order, none at nought or below (314), rounded up to the multiple, one
unless it is set (310). Turned into a draft manufacturing order by its
active bill or a material request (purchase's door), it is then on order
and no longer suggested. All of it is the company's worked in (spec 189):
its shelves, settings, bill, orders and minimum and maximum. The reorder
point is the product's, the same for every company.

## The batch record

Spec 144. A procedure is a numbered list of steps. Releasing it freezes
them. Opening a record against an order copies the steps and keeps the
procedure's code and version. The server says whether a recorded number is
outside the limits, the ends included. Somebody else verifies a step, a
verified step is kept, and the record finishes only when every required
step has a number. The record is not deleted. The laboratory's procedure
(spec 107) is a different record.

## Screens

Work centres and one centre's card; bills and one bill (its card corrected
in place, its components and operations side by side, an order made from
it); manufacturing orders and one order (Confirm, Start, Complete with the
batches and the scrap, Cancel); the bills that make a product and use it,
on the product's screen.

## Tested

`tests/company.rs` (two companies, shared codes, raw record-session writes and migration),
`tests/rules.rs` (each rule tried and refused, the books' 153 against
stock's worth, a component short, eight completions at once, two
workspaces), `src/apps/server/src/manufacturing_walks.rs`, `just rehearse
manufacturing` (eight orders against components for five, over two
servers on a real database) and `src/apps/web/tests/manufacturing.spec.ts`
(at a phone's width and a laptop's).
