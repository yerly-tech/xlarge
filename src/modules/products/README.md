# products

What this workspace buys, makes, sells or tests. Everything that moves through
stock points at one of these rows, and so does every invoice line and every
laboratory sample — which is why nothing here is deleted and why a SKU cannot be
changed once it has been issued.

| | |
|---|---|
| Edition | community |
| Group | master data |
| Depends on | `uom` |
| Schema version | 11 |

## What it holds

A product has a **SKU** unique inside the workspace, a **name**, an optional
**barcode**, an optional **customs code** (GTIP), the **unit** it is counted in,
an **invoice policy** (`ordered` or `delivered`, spec 191) and an **archived**
flag. A product that does not say is invoiced on the ordered quantity.

A product may carry a **website description** and a **gallery** of picture
addresses (spec 191). An address is http, https, or a path on this site, the
same kind a shop listing already keeps. An empty gallery is nothing. An
**alternative** or an **accessory** is a link to another product. Giving a
product a set replaces the links it wrote. A link the other product wrote
stays, and reading either product finds it.

A **category** carries a default income account, a default expense account and
a default tax. A product stores its own only where it differs, and a read takes
the product's own, otherwise the category's, one field at a time. The accounts
are codes in the chart's shape and the tax is a code: this module does not look
them up, and posting a sale does not read them.

A **tag** is a name a product can carry, and a product can carry several
(spec 178). Giving a product a set replaces the one it had. A tag is archived,
never deleted; an archived tag stays on the products that already carry it and
cannot be added to another.

A **combo** (spec 178) is a product chosen from groups: one drink of these,
one side of those. Each group says how many of its products a sale must
pick. The sale writes those products as its own lines and spreads the
combo's price over them in whole minor units, the remainder on the last line.

A product may vary by **attributes** — size, colour, material — and each
combination of their values is a **variant** of its own (spec 187): its own
code, barcode, price extra in hundredths and cost. The combination is written
the first time it is used, not as the whole grid, and a product has a
**variant limit**, 200 unless it says otherwise. Every product also has one
**default variant** with no values, which is the product itself: it carries the
product's own code and barcode. A product that existed before this module had
variants gets its default variant from the migration in `seed`, which writes a
new row and moves nothing.

## The rules the database keeps

- **A SKU is unique per workspace, whatever case it was typed in**
  (`docs/invariants.md` 202). Stored exactly as it was typed — a SKU is somebody
  else's scheme and their labels already say it, unlike a department code, which
  is a short word this product invents. The fold lives beside it: `sku_key` is
  `string::lowercase(sku)` and the unique index is on that. ADR 0014's idiom 10
  used for folding rather than for a partial index.
- **A SKU cannot be changed once it has been issued.** `READONLY` in the schema.
  An invoice printed last year names it, and moving it would silently change
  what that invoice means. A product whose SKU was wrong is archived and a new
  one is made.
- **A scan may be a GS1-128 or DataMatrix element string, or an in-store
  weight or price barcode.** Application identifiers 01 (GTIN), 10 (lot),
  17 (expiry), 21 (serial) and 30 (quantity) are read, and the product is
  found by the GTIN (or by the EAN-13 that GTIN is when it starts with zero).
  A code starting `21` or `23`, thirteen digits with a correct check digit,
  is a weight or a price: the first seven digits are the barcode, and the
  next five are three whole digits and two decimals. Anything else is the
  code as it was scanned.
- **A barcode is unique when it is there, and many products may have none.** The
  conditional kind of uniqueness: a unique index skips `NONE`, so `barcode_key`
  computes to `NONE` while there is no barcode (ADR 0014, idiom 10). Two
  products answering one barcode is a warehouse picking the wrong thing. A
  product's SKU and barcode and a variant's code and barcode are one scan:
  the same folded code on two of them is refused, except a product's barcode
  that is another product's SKU, and a default variant that repeats its own
  product.
- **A customs code is twelve digits exactly** (`docs/invariants.md` 203), or it
  is refused rather than trimmed to fit: a code eleven digits long is a typing
  mistake, and guessing which digit is missing is not this product's job.
- **A product is counted in a unit that exists.** `record::exists`, because
  `TYPE record<uom>` only checks the table name (ADR 0014, idiom 11) — and the
  absence is refused by an event rather than by the type, so the caller is told
  which field in words they have (idiom 13).
- **Archived rather than deleted** (`docs/invariants.md` 196). Every stock move
  and every invoice line already names this row. `products.restore` is the way
  back, because an archive nobody can undo is a delete with extra steps.
- **A scanned code finds one product by barcode or by SKU, without case**
  (`docs/invariants.md` 195), and by a variant's own barcode or code. A barcode
  match is the answer, a variant barcode next, then a SKU, then a variant
  code. The answer names the variant when the label was the variant's own.
  An archived product still answers: a box on a shelf does not stop existing
  because somebody retired the product.
- **An attribute's name and a value's name are unique inside the workspace**
  (the value inside its attribute), whatever case they were typed in, over the
  same `fn::fold_key` fold every other code uses (spec 187).
- **A variant is one combination of a product's values.** `combination_key` is
  the values' ids in order joined, so `[M, Red]` and `[Red, M]` are one row, and
  the unique index is over the product and that key. The empty key is the
  product's default variant, so a product has exactly one.
- **A variant may only name live values of the attributes its product varies
  by**, checked in the schema as well as before the write.
- **A variant's limit is the product's.** The write is serialised on the
  product's own version, so two callers cannot both see room for the last one;
  a schema event refuses the row past the limit as well.
- **A variant keeps its code**: `READONLY`, like a SKU, and unique in the
  workspace. Its barcode is unique when it is there, the conditional kind of
  uniqueness the product's own barcode uses.
- **A variant is archived, never deleted**, and brought back by
  `products.restore_variant`; a stock move or a line will name it.

## Counting a product in another kind of unit

A product may name **one unit of another kind** and a formula with no names in
it saying how many of its own unit one of those is: a drum of acid kept in
kilograms, received in litres, `{unit: "L", formula: "1.84"}`. It is a property
of the substance — a density — and not a unit conversion, which never crosses a
kind (ADR 0020).

- **A unit and a formula together, or neither**
  (`products.conversion_incomplete`).
- **Another kind than the product's own** — grams for a kilogram product are
  uom's business (`products.conversion_within_one_kind`), checked through the
  link to `uom.category`, which uom holds `READONLY`.
- **Only digits, a point, spaces, brackets and `+ - * /`**, at most 500
  characters: the database refuses a name, a comma or `=`. That a formula reads
  and comes to more than zero is the engine's to say, in Rust
  (`formula.*`, `products.conversion_not_positive`), before the write and again
  on every use, so a row written some other way is a named refusal, never a
  wrong number.
- **Changing the product's own unit restates the conversion or clears it**, in
  the same change (`products.conversion_names_the_old_unit`): the formula is in
  the old unit, and kept it would be a thousandfold error.
- An update that does not mention the conversion leaves it; `null` clears it
  (contract rule 17).

`products.convert` answers what a quantity counted in some unit is in the
product's own — the unit itself, a unit of its kind through uom's factors, or a
unit of the conversion's kind through uom and then the formula (500 ML with
`{L, 1.1}` is 0.55 KG). It writes nothing. `published::in_own_unit` is the same
answer for another module; stock asks it before a move is written.

## What it publishes

| Action | What it does |
|---|---|
| `products.create` | Add one |
| `products.get` | One by id |
| `products.scan` | The product a scanned code names |
| `products.list` | A page, searched by name or SKU, without archived rows unless asked |
| `products.update` | Change what was named, at a version |
| `products.archive` | Put one away without removing it |
| `products.restore` | Bring one back |
| `products.attributes` | The attributes and their values |
| `products.add_attribute` | Add an attribute, with the values it starts with |
| `products.archive_attribute` | Put an attribute away; a variant that names it stays |
| `products.restore_attribute` | Bring an attribute back |
| `products.add_attribute_value` | Add one value to an attribute |
| `products.set_attributes` | Set the attributes a product varies by |
| `products.variants` | A page of variants, for one product or all |
| `products.variant` | The variant of a combination, written the first time it is used |
| `products.add_variant` | Write a variant with its own code, barcode, extra and cost |
| `products.archive_variant` | Put a variant away without removing it |
| `products.restore_variant` | Bring a variant back |

`products.update` stays published on purpose: **stock** refuses a unit change
once a move exists, with a before-hook on it (`docs/invariants.md` 193 and 194).
This module cannot hold that rule — it would have to read the move ledger, and a
module never reads another module's tables.

## The screens

`products.form` carries the first **record picker** in the product: the unit is
chosen from `uom.list`, the module that owns units. The rows are put in the data
model by the server before the screen goes out, so the dropdown is filled when
somebody opens it rather than after.

A row of the list opens the product (`products.product`, spec 009): its
name, barcode, customs code and unit, each corrected by clicking the value at
the version the screen read — the unit from the same `uom.list` picker — and
the SKU only read. Archiving and restoring are offered in turn, and its history
is read back from the audit chain.

## What it owes

```
products: 13 held, 20 later, 1 refuted — of 34 this edition owes on 1 table(s)
```

Thirty-seven rows of `docs/invariants.md` name `products`; three are not owed by
this build. Of the rest, most are held here rather than deferred, and the reason
is worth knowing: **the check drives from tables.** A rule that names only
`products` can never be picked up by a module opening later, because no later
module will claim this table. Such a rule is held here or refused here; there is
no third option that survives.

The one refusal is row 204, which said a barcode "can be removed by an update
that supplies no barcode" — an update that says nothing, erasing a field. The
true half is kept: a barcode is optional and it can be removed, by an update
that says so (contract rule 17).
