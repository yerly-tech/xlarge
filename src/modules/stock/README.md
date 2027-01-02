# stock

Where things are, how much of them, in which batch, and what they cost. A
warehouse keeper gives stock out and takes deliveries in; a laboratory keeps
its reagents in batches with a last day; a manager decides what a stocktake
found. Everything else that moves goods — purchase, sales, production — will
arrive here as a move.

| | |
|---|---|
| Edition | community |
| Group | master data |
| Depends on | products, uom, sales, partners |
| Schema version | 69 |

## What it holds

- **Places** (`stock_location`): a code unique in the workspace however it is
  typed, a name, a kind — `internal`, `supplier`, `customer`, `production`,
  `inventory` (the counting place a stocktake difference comes from or goes to)
  or `scrap` — and whether what arrives there is issued to work.
- **Batches** (`stock_lot`): a code unique per product however it is typed, and
  the days it was made and stops being usable, as plain calendar days. A
  GS1-128 or DataMatrix scan finds the product by the GTIN in the code and
  fills the lot, the serial and the expiry from that same code. `stock.trace`
  lists every ledger line of a lot or a serial (a serial is a lot code): the
  place it entered and the place it left, the document, and the customer when
  that document is a delivery note.
- **Company** (spec 189): a warehouse belongs to one company. A move, a picking
  and a valuation line follow that warehouse. A shelf's quantity, a reservation
  and a delivery note are that company's too: a place with no warehouse reads
  as the first company, and a note is reached through its sales order. A place
  outside the stock from before schema version 55 is given to the one other
  company whose moves, pickings, routes or kinds of work name it. The six places
  every company uses are renamed by the first company
  (`stock.place_is_shared`). A new
  place inside another joins its warehouse; an internal shelf with no parent
  joins a warehouse of the company its maker works in, and a company with no
  warehouse is refused (`stock.company_has_no_warehouse`). A place is not put
  inside another company's (`stock.parent_other_company`). A move
  between two companies' shelves is refused (`stock.other_company`), and so is
  a transfer document, at its start and at each step; a shelf with no warehouse
  counts as the first company's there too. Selling from one company to the
  other is the way. Cost, running quantity, the moving
  average and the FIFO report are per product or variant and company (spec 199).
  A multi-company value report has one line per company; a sales cost and the
  product cost screen use the current company. Existing derived cost rows are
  rebuilt from the company-tagged moves. A row written before the field reads
  as the first company.
- **The ledger** (`stock_move`): signed lines, two per move — out of one place,
  into another — written together or not at all. Append-only. Each line says
  the unit its number is in, and the ledger refuses a line whose unit is no
  longer the product's (`stock.unit_changed`) — the case of a stocktake
  difference counted in tonnes whose product moved to grams while it waited.
  A line may name an owner. None means the goods are ours. A line names a
  variant; none is the product's default, which is every line written before
  this field was (spec 187). Cost is per variant.
- **What is where** (`stock_on_hand`): the running balance per product, variant, batch,
  place and owner, written by the ledger's own guard and by nothing else.
  Our own stock keeps the id it had. Consignment, an owner set, is its own row.
  `stock.on_hand` answers it a page at a time, by the line's product, batch and
  place, and one product's with `sku`.
- **What happened to a batch** (`stock_lot_event`): received, quarantined,
  released, recalled, scrapped or a note; append-only, in order, a page at a
  time (`stock.lot_events`).
- **On the product**, added without editing products: whether it is kept in
  batches (`stock_lot_tracked`).

- **Reservations** (`stock_reservation`, spec 015): what is held for one
  sales order line, its id the line's, and the size it names (none is the
  product's default). The sum held for a product and size never passes what
  its internal shelves have of that size; a hold that would is refused in the
  schema (`stock.over_reserved`). What is free to hold or to ship leaves out a
  batch that has expired or is past its removal day.
- **A place inside another** (spec 016): an internal place may have a
  `parent`, and is shown by its path (`STOCK / A / 3`). Only internal places
  nest; a place inside itself or one of its own is refused in the schema.
- **A place a partner holds** (spec 117): an internal place may name the
  partner holding it (`holder`); a subcontractor's place is one, made once
  for each company that sends to them, in its own warehouse, by subcontracting
  through stock's door, so what is at the subcontractor is still the sender's
  stock and its worth.
- **What stock keeps of a product** (`stock_item`, its id the product's, spec
  016): the reorder point, the CAS number (its check digit checked), the GHS
  hazard statements, the storage condition and the default shelf life, which
  a batch received without a last day takes from its produced day or the day
  it arrived.
- **Delivery notes** (`stock_delivery`, `stock_delivery_line`): what left the
  shelves for an order's customer on a day, numbered `IRS-2026-0001` from a
  gapless yearly series, batch by batch; written once with their moves, never
  changed. An order cancelled while its note is being written gets no note, and
  no number is taken. A note tells the books what it cost (spec 079): in the same
  transaction it writes the platform's `books.entry_due` (`delivery.cost`,
  document `delivery:<id>`) with what its shelf lines cost at the moving
  average of their moment. Goods moved by hand to a customer's place, or back
  from one onto a shelf, tell it the same way (`delivery.cost` or
  `return.cost`, document `stock_move:<id>` of the shelf line). Every such
  event names the company whose shelf the goods left or reached, a stocktake's
  and an approved difference's as well. Nothing names
  the ledger: whichever module keeps the books listens. The note also
  downloads a file (spec 163). Its UUID is the note's id, so the same note
  downloads as the same bytes. Its number is the fiscal series: three
  letters starting at `EIR`, the year and nine digits, taken once and
  stored beside the note, which is not edited to make the file. The seller
  is the fiscal identity that is stored; an empty field stays empty. A note
  with no lines is refused. The dated e-despatch package is not in this
  repository, so the file uses this product's own names and is not a GİB
  e-İrsaliye. The note keeps its `IRS-` number and its PDF. The screen says
  the file is not a GİB file. There is no send button and no send state.
- **Stocktakes** (`stock_count`, `stock_count_line`, spec 017): opened for a
  shelf and the places inside it, `SAY-2026-0001`, listing what the books held
  there. Each counted line keeps when it was counted and what the books held
  for its place, product and batch at that moment; the difference is the count
  against that, so a receipt or an issue after the line was counted changes
  nothing. Closing raises a stocktake difference per differing line.
- **Transfers** (`stock_transfer`, `stock_transfer_line`, spec 017): from one
  shelf to another, `TRF-2026-0001`; a draft gathers lines, sending moves them
  into in transit, receiving moves them onto the second shelf at the cost they
  left with, even if another receipt moved the average while they waited. Goods
  that left at nothing, the product having no average, arrive at nothing.
- **A bill's share of the stock value** (`stock_value_share`): a supplier's
  bill that is not what its receipts were received at moves 153, so it moves
  the stock value by the same amount. Purchase runs stock's statement in the
  bill's transaction (`published::billed`): the difference is spread over the
  billed receipts by their value and added to the running value, as a landed
  cost is, so what is still on the shelf carries it. An empty shelf carries
  nothing and no share takes the running value below nought; what the shelf
  cannot carry goes from 153 to the cost of goods (`delivery.cost`, or
  `return.cost` for a cheaper bill, document `supplier_invoice:<id>:left`).
  A landed cost whose goods are all sold, with none on its way, does the same
  (`stock_landed_cost:<id>:left`).

## What a workspace starts with

Granting the module seeds, once ever:

- **Six places** — `STOCK`, `SUPPLIER`, `CUSTOMER`, `PRODUCTION`, `COUNT`,
  `SCRAP`. `PRODUCTION` and `CUSTOMER` issue to work: an expired batch goes
  neither into a process nor out of the door to somebody who will use it
  (decided 2026-09-19; until then a batch past its day could be sold).
- **The place in transit** (`TRANSIT`, spec 017), given on every start to a
  workspace that lacks it: a transfer's goods lie there between two shelves,
  on no shelf and free for nothing. It is on the default warehouse from its
  first write; one an earlier build made without a warehouse is put on it at
  the next start, once.
- **Who decides a stocktake difference**: a manager, until the workspace says
  otherwise. Without a policy the subject is blocked, not free.
- **The bell for an expired batch** still on an internal shelf, rung once per
  batch, on the workspace's day.

## The rules the database keeps

- A place's code and a batch's code are unique — the batch's per product — in
  any case and with any spaces (`fn::fold_key`). A place code already taken is
  refused on the code box as `stock.location_code_taken`, naming it.
- **Nothing goes below zero on a shelf.** Only `internal` places are held to
  it: a supplier place counts everything that ever came from it and is rightly
  negative. The refusal says where, how much is there and how much was asked
  (`stock.would_go_negative`, `stock.lot_would_go_negative`). The one exception
  is a till's sale made without a connection (`published::recorded_sale`): the
  goods are gone, so it is written and the shelf is short until they are
  entered. The list on hand marks such a product `short`, and the ledger check
  lists the shelf.
- **A count between a late sale and its arrival is asked for again.** The
  count had the goods gone and the sale takes them once more. The sale is
  written as it is and nothing is put back by itself. The list on hand marks
  the product `recount` and the ledger check lists the sale with its product
  and shelf, from the closing of that count until a later one of the same goods
  there is closed (`stock_counter_sale.recount_lines`, read by the platform's
  `books::recounts`). A sale undone is asked about no more, unless the count
  had its goods gone: they are on the shelf again and not in the books. A
  shortage of the first count that is approved after the later one takes the
  goods once more, so the later one does not answer while it waits.
- **A product kept in batches moves by batch**, never by its total
  (`stock.lot_required`); a batch belongs to its own product
  (`stock.lot_of_another_product`).
- **An expired batch is not issued to work** — into any place that issues to
  work — judged against the move's own day, which is the workspace's day, never
  the database's clock (ADR 0014, idiom 19). Scrapping it is the one
  exemption, because the exemption belongs to the destination. A move the rule
  must judge and that carries no day is refused (`stock.move_without_a_day`).
- A batch cannot expire before it was made (`stock.expiry_before_production`).
- **A place of kind `customer` or `production` always issues to work**
  (`stock.place_issues_to_work`). The expiry rule above is keyed off that flag,
  so a place that could be added with it turned off was a way round the rule in
  one extra call — found by the phase-2 audit.
- **The counting place is reached only by an approved difference.** A move at a
  place of kind `inventory` whose reason is not `adjustment` is refused
  (`stock.counting_place_moves_only_by_approval`), and an adjustment whose
  `reference` does not name an approved request for `stock.adjust` is refused
  (`stock.adjustment_needs_approval`). Until the audit this lived only in which
  action the caller chose, so an ordinary issue or transfer out of the counting
  place invented stock with nobody's second yes.
- **Money rides the line at our own end of a move** — with that line's sign —
  and a move with no outside end may not carry any
  (`stock.value_belongs_on_a_shelf`, `stock.value_needs_an_outside`). The other
  sign is refused (`stock.value_against_the_quantity`): a receipt of a negative
  value, or a return of a positive one. Zero is accepted either way. Only a cost
  the code carries over from another line may have it: a late sale undone, goods
  made from the last of a shelf, a transfer. Goods that left for transit at a
  negative average arrive at the average of their moment, unless a late sale
  once took the product below zero: then they bring the cost they left at.
- **A shelf below zero has an average where it carries a value**: what it owes
  by how many it is short. A surplus comes in at it. A cost goes to the books
  with its sign (ADR 0036).
- **Goods with a price settle what was sold before they came.** Where a product
  is below zero, the part of them that covers what is missing was carried at
  the average and costs its own price. The difference is cost of sales
  (`delivery.cost`, document `stock_move:<id>:settled`, on the day of the
  goods, with its sign) and off the stock value, in the same write. What is
  left is worth its own price, what is still missing keeps its average, and an
  empty product carries nothing. The line keeps it in
  `stock_move_cost.settled`. Every way in does it: a receipt, production, a
  return, a transfer that arrives. Goods on their way are not missing, and a
  move between two shelves settles nothing. A late sale undone brings back the
  pieces covered since (`stock_move_cost.covered`) at the price of the goods
  that covered them, and the rest at what the sale took.
- **Consignment is counted and not valued.** A line with an owner keeps its
  own balance and stays out of the moving average and out of what a sales
  order may promise (`stock.consignment_is_not_valued`).
- **The ledger and a batch's history are append-only**
  (`stock.move_immutable`, `stock.lot_event_immutable`); a correction is a
  reversing move.
- **What is where is derived** — nobody writes `stock_on_hand` but the
  ledger's guard; a write that changes the quantity must be the ledger's own
  sum, and the migration's key fill changes none (`stock.on_hand_is_derived`).
  One product, variant, lot, place and owner has one row: a row under an id
  its keys do not name is refused, and the keys of a row never move.
- **A product's unit is frozen once anything of it has moved**, because a
  stored `40` means forty of whatever it was counted in at the time
  (`stock.unit_is_frozen_once_it_has_moved`).
- **Whether a product is kept in batches is decided before any of it moves**
  (`stock.batches_are_decided_before_the_first_move`), for the same reason.
- An update carries the version it read (`stock.stale`).

- A move of a product that is a service is refused (spec 015).
- **In transit is reached only by a transfer on its way** (spec 017): a move
  there with any other reason is `stock.transit_moves_only_by_a_transfer`, and
  one that names no sent or received transfer is
  `stock.transit_needs_a_transfer`. A transfer goes from one shelf to another,
  different one (`stock.transfer_between_shelves`), only forward — draft to
  sent or cancelled, sent to received (`stock.transfer_cannot`) — and only a
  draft's lines change (`stock.transfer_not_a_draft`).
- **Only a shelf is counted** (`stock.count_on_a_shelf`), a line is the
  count's shelf or a place inside it (`stock.place_outside_the_count`), a
  counted line says when and against what (`stock.count_without_its_book`),
  and a closed or cancelled stocktake does not change (`stock.count_is_closed`).

## Rules kept in Rust, and why

- **A stocktake difference is asked for, not posted.** `stock.ask_to_adjust`
  opens an approval; only a second person's yes runs `stock.adjust`, inside the
  decision's own transaction (the approvals extension point). Who may decide is
  data — the workspace's policy — so it cannot be a schema rule. Closing a
  stocktake writes its requests, the lines that name them and the closed state
  in one transaction, so each difference is asked for once and a cancelled
  stocktake asks for none; a line counted again meanwhile is `stock.stale`.
- **Cost is derived, never stored**: the value of everything received over the
  quantity received, counted over the lines at our own places. A reversing move
  carries a negative value on the same line that gives the goods back, so the
  average moves back by itself (ADR 0019).
- A place is named by its code and a product by its SKU at the door, because
  that is what is printed on the thing; the ledger stores ids.
- **A move may be counted in any unit the product can be counted in** — two TON
  of a product kept in KG, or litres of one that says what a litre weighs — and
  is converted by products before it is written, so the ledger is always in the
  product's own unit. A converted quantity is cut once, to six places half to
  even (`CONVERTED_PLACES`, ADR 0020), and must still be more than zero. A
  stocktake difference asked in tonnes is judged by its policy in kilograms.

- Confirming a sales order holds, for each stocked line, as much as the
  shelves have free, up to what it still needs (an after-hook on
  `sales.confirm_order`: confirming never fails for want of stock). The pick
  list takes the soonest-to-expire batches first and never an expired one.
  Shipping writes the note, its lines, the moves to the customer's place and
  the lowered holds in one transaction, and ships no line more than it still
  needs. A product that has moved does not become a service (a guard on
  `products.update`), and an order with goods shipped is not cancelled (a
  guard on `sales.cancel_order`).

## Screens

The batches (`stock.list`), giving stock out (`stock.issue`, which takes the
batch's code as typed — off a label or a scanner), a stocktake difference in
two steps that says who decides before it is sent (`stock.adjust_form`), and
keeping a product in batches (`stock.batches_form`, found from the palette).
What is on hand (`stock.on_hand`): per product on hand, held, free and its
reorder point, and a mark where a shelf is below zero or has to be
counted again. Free is what an order could hold today, by the rule a hold
reads: on the workspace's own day, for each company and each size, without a
batch that has expired or is past its removal day. A shop page, a feed or a
mail that tells a customer something is there asks `published::for_sale`,
which reads the same rule for one company. It lists every batch by place and flags batches expiring
within the product's alert window, which defaults to thirty days.
A batch's screen (`stock.lot`) with its places, events and moves, and its
label (`stock.lot_label`, a QR code of its code). The places (`stock.places`,
`stock.place`). Stock's card on a product's screen (`stock.product_stock`). A
daily job (`stock.tell_low`) tells the managers of every product at or below
its reorder point; each company that has it, or buys, sells or works with it,
is counted for itself, and its own managers are told. Once a fall (spec 117):
the day it fell is kept on its item for each company while it stays low there,
and risen above, falling again rings again. Two alert rules tell of every batch
past its day and of every one near it, each to the company whose shelf it is
on. The scan answer carries what the shelves hold.

A sales order's card (`stock.order_delivery`, hung on the order's screen):
each line ordered, held, shipped and still to ship, the pick list, the delivery
notes, and the buttons to hold what is free and to ship the pick list. The
delivery notes (`stock.deliveries`), one note (`stock.delivery`), its PDF
(`stock.delivery_sheet`) and its file (`stock.delivery_file`).

Stocktakes (`stock.counts`, opened for a shelf from the list) and one
stocktake (`stock.count`): its lines with the books at opening, the count, the
books when counted and the difference; a form counts a line or adds one, and
closing asks for the differences. Transfers (`stock.transfers`, started as a
draft from the list) and one transfer (`stock.transfer_document`): lines added
to a draft, then sent, received or cancelled. The on-hand screen shows what
is in transit beside what is free.

A **storage category** (`stock_storage_category`) names how much a shelf may
hold. None is no limit. A **putaway rule** (`stock_putaway_rule`) sends one
product, or every product of one category, to a shelf inside the place a
receipt was headed. A product rule wins over a category rule. A shelf that
cannot take the quantity is skipped, and with nowhere that fits the goods
stay where the route sent them (spec 181). A shelf restricted to one product
checks every line of a package, including when it starts empty. A shelf that
must be empty takes a whole delivery at once. Both rules count goods already
on their way to the shelf. Putaway skips shelves that would refuse the
goods and counts space assigned to earlier lines of the same picking.
A mixed shelf spreads arrivals across 128 guard keys. All lines in one
write use the same slot on every shelf and category. A category has
its own set, so changing a rule takes the same number of writes for one
shelf or a thousand. Changing a shelf's category claims every key for
that shelf. Restricted arrivals and dispatches also share one shelf key.
A count records goods already there, even if the shelf would refuse a new
delivery. It claims the same keys so later arrivals see the counted stock.
Approval still checks the current rule for goods moved from another shelf
or a supplier. Stock moves leave the shelf's edit version alone. A transfer
already in transit can still arrive after a rule change.

A shelf's **removal** strategy, or the product category's `stock_removal` which
wins, orders the lots a reservation picks. `fifo` opens the oldest lot,
`fefo` the one that expires first, `closest` the shelf whose path comes first.
With none set, the pick list stays the soonest expiry first.

A **package type** is a box or a pallet, with a size in millimetres and the
most it may weigh, in grams. A **package** sits on one shelf and lists what
was packed into it. A pallet, its boxes and all their contents change shelves
in one transaction. Moving it again to the same shelf
also checks its children.
Its SSCC is eighteen digits: extension digit 0, this workspace's own serial,
and the GS1 check digit. There is no company prefix in it (spec 181).

A confirmed sales line marked for the supplier to ship goes nowhere near a
shelf. Stock stores a `dropship` procurement and one ledger move from the
supplier place to the customer place, with no value, so 153 is not touched
(spec 178, C18). The purchase order itself is raised through the fulfil port.

What a confirmed order asks to be bought, made or moved is hung from a
warehouse of the order's own company: the main one when it is that company's,
otherwise its first by code. When the company has none, the order is confirmed,
nothing is asked for, and whoever confirmed it is told
(`stock.told.no_warehouse`). The purchase order and the making order raised for
it belong to the company that sold.

A **reorder rule** names a minimum and a maximum. Below the minimum, the
replenishment report proposes enough to reach the maximum, and planning's
own proposal is topped up to that same figure. With no rule, planning is
unchanged. A rule belongs to the company it is set in and is measured against
that company's shelves. A rule from before schema version 56 is kept by each
company that has a warehouse.

A **kit** (`stock_kit`) lists the components a phantom bill names for a
product. A sale reserves all components of a kit together and ships them.
Reservations count deliveries again when writing the hold.
The order line counts the kits, and the shelves cover as many kits as the
shortest component does.

A **pick list** (`stock_pick_batch`) groups transfers for one person. A
batch keeps each transfer's lines. A wave folds the same product on the
same shelf into one row. The phone screen picks a row by scanning its
barcode: one unit, or the quantity the code names. The list is done when
every row is picked. While it is open it can name a vehicle, a driver
and a dock, with the load against that vehicle's capacity. The fill is
the load as a percent of the capacity, by weight and by volume. A fill
past 100 says the vehicle is over full. The capacity on the list is a
copy of the vehicle's at planning time.

A **carrier** (`stock_carrier`) names a service product. Charging it on a
draft order adds one shipping line and names its carrier in the same write.
With no price rule the line takes that product's list price. A rule (`stock_carrier_band`, spec 178, A35) is a
fixed fee, weight bands in grams, fees and amount bands in hundredths, or free over
an amount: that fee is the line, written once, and it is worked out again
when the order's lines change before confirmation. A list price in another
currency is refused rather than converted. The delivery note records the
carrier, a tracking number, the weight and the parcels. The tracking number
comes from the domestic carrier client. This build's client makes the number
from the note's own id and does not open a connection.

## Rehearsals

`never-negative` (a hundred issues from two servers against one batch),
`four-eyes` (the asker refused at every door), `how-heavy` (the ledger at
scale) and `thirty-first-day` (a month later: 2 told, 4 refused, 0 written).

Place pickers keep the code as their value and show it alongside the local
name. Saving the displayed name with a parent change preserves the translation
for each reader. Renaming a seeded place overrides the dictionary. Paper
keeps the code. A receipt, issue or transfer without a batch opens On hand
for that SKU. A move with a batch opens Batches.
