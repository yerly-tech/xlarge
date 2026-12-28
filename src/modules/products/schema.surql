-- products, schema version 12: check variants and scan codes by their indexed keys.
--
-- products, schema version 11 (comments only): a variant's surcharge is
-- hundredths of the major unit in every currency. Versions 1 to 10 stay.
--
-- products, schema version 10.
--
-- What this workspace buys, makes, sells or tests. Everything that moves
-- through stock points at one of these rows, and so does every invoice line and
-- every laboratory sample, which is why nothing here is deleted and why a code
-- cannot be changed once it has been issued.
--
-- Applied twice with no effect the second time: the server brings a tenant up
-- to date on its own and nobody runs a migration by hand.

DEFINE TABLE OVERWRITE product SCHEMAFULL PERMISSIONS FOR select FULL;

-- What a person types and a document prints. Stored exactly as it was typed,
-- because a SKU is somebody's own scheme and upper-casing it would change what
-- their labels say — unlike a department code, which is a short word this
-- product invents.
--
-- READONLY: an invoice printed last year names this SKU, and moving it would
-- silently change what that invoice means.
DEFINE FIELD OVERWRITE sku ON product TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;

-- The same SKU in a different case is the same SKU (docs/invariants.md 202).
-- Folded here rather than in the action, so a second write path — an import, a
-- seed, another module — cannot fold it differently, and so the index below has
-- nothing to believe: it compares what is stored.
--
-- **The dotted and dotless I are folded first, and that is not decoration.**
-- `string::lowercase` follows the rules of English, where there is one I. In
-- Turkish there are two, and lowercasing the dotted capital produces a plain
-- `i` followed by a **combining dot above** — a second character nobody typed.
-- So the two spellings of a capitalised Turkish code came out as different
-- keys, and the rule this very column exists to hold broke in the product's own
-- language, silently, on a spelling every Turkish keyboard produces in capitals.
--
-- Mapping the dotted capital to a plain I and the dotless small i to a plain i
-- before lowercasing gives one key per spelling. It also folds together two
-- codes that differ only by a dot, which is deliberate: a SKU is a code, and
-- refusing a near-duplicate is the safe direction. The unsafe direction — one
-- product findable and another not, both printing the same — is what this
-- replaces.
DEFINE FIELD OVERWRITE sku_key ON product VALUE fn::fold_key(sku);
DEFINE INDEX OVERWRITE product_sku ON product FIELDS sku_key UNIQUE;
DEFINE INDEX OVERWRITE product_sku_search ON product FIELDS sku_key
    FULLTEXT ANALYZER xlarge_search BM25;

DEFINE FIELD OVERWRITE name ON product TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0;
DEFINE INDEX OVERWRITE product_name_search ON product FIELDS name
    FULLTEXT ANALYZER xlarge_search BM25;

-- What a scanner reads. Optional, and unique when it is there: two products
-- answering one barcode is a warehouse picking the wrong thing.
--
-- The uniqueness is the conditional kind (ADR 0014, idiom 10): SurrealDB has no
-- partial index, but a unique one skips NONE, so a computed field that is NONE
-- while there is no barcode is a partial unique index written the long way.
DEFINE FIELD OVERWRITE barcode ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE barcode_key ON product
    VALUE IF barcode = NONE THEN NONE ELSE fn::fold_key(barcode) END;
DEFINE INDEX OVERWRITE product_barcode ON product FIELDS barcode_key UNIQUE;
-- This index does not see `product_variant`. A variant's code and barcode are
-- the same scan as a SKU and a barcode; the events `product_scan_code_is_one`
-- and `product_variant_scan_code_is_one` are that wall. One index cannot be
-- it: a product's barcode may be another product's SKU, and a default variant
-- repeats its own product (spec 187).

-- The customs tariff code, twelve digits exactly (docs/invariants.md 203).
-- Said as a pattern rather than as `is_numeric` and a length, because
-- `is_numeric` is a character-class test and "twelve digits" means twelve ASCII
-- digits — the rule and the assertion should read the same.
-- Optional, because a product that is never imported or exported has none, and
-- refused rather than trimmed to length when it is wrong: a code eleven digits
-- long is a typing mistake, and guessing which digit is missing is not this
-- product's job.
DEFINE FIELD OVERWRITE customs_code ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{12}$');

-- What this product is counted in. A reference to a row of another module's
-- table, and `TYPE record<uom>` alone only checks the table name — the ASSERT
-- is what checks the row is there (ADR 0014, idiom 11).
--
-- A tenant is a database, so there is no other workspace's unit to point at.
-- A unit is required, and the refusal has to be one a person can read.
--
-- `TYPE record<uom>` says required, but SurrealDB words a *type* refusal
-- differently from an ASSERT, so it reaches the caller as `db.unexpected` and a
-- 500 — for a person choosing a unit that is not there, which is an ordinary
-- mistake. And `option<record<uom>> ASSERT $value != NONE` does not work
-- either: **an ASSERT on an option field does not run when the value is NONE**,
-- so the row is written with no unit at all. That was measured, not assumed.
--
-- So the type allows the absence and an event refuses it, by name. Two lines
-- for one rule, and the reason is in the middle of them.
DEFINE FIELD OVERWRITE unit ON product TYPE option<record<uom>>
    ASSERT $value = NONE OR record::exists($value);

DEFINE EVENT OVERWRITE product_is_counted_in_something ON TABLE product
    WHEN $event != "DELETE" AND $after.unit = NONE
    THEN { THROW '{"code":"products.no_such_unit","field":"unit"}' };

-- A code is written one way, not two ways that print the same.
--
-- Unicode can spell an accented letter as one character or as a letter followed
-- by a combining mark, and the two are different bytes, so the unique index
-- above accepts both: two products whose SKU is identical on every label and
-- every invoice, one of which a scan finds and the other of which it does not.
-- Invisible even in a dump, because both print the same.
--
-- Normalising would be better than refusing, and SurrealDB has no `nfc` or
-- `normalize` function — measured on 3.2.4, with everything else in ADR 0017.
-- So this refuses the second spelling by name, which is the shape ADR 0014
-- idiom 13 describes: the type allows it, an event says no and says why. A
-- person typing the letter gets the composed form from every keyboard there is;
-- the decomposed one arrives from an import or a Mac filename.
DEFINE EVENT OVERWRITE product_code_is_spelt_one_way ON TABLE product
    WHEN $event != "DELETE"
         AND (string::matches($after.sku, '\\p{Mn}')
              OR ($after.barcode != NONE AND string::matches($after.barcode, '\\p{Mn}')))
    THEN { THROW '{"code":"products.code_not_normalised","field":"sku"}' };

-- A conversion into one unit of another kind (ADR 0020): how many of this
-- product's own unit one of `conversion_unit` is — a drum of acid kept in
-- kilograms and received in litres says `1.84`. A property of the substance, a
-- density, and a different thing from a unit conversion, which never crosses a
-- kind: kilograms and litres stay two kinds, and this product says how its own
-- litre weighs.
--
-- The formula has no names in it, so it cannot say `qty * qty` and every such
-- conversion is proportional. The database refuses anything but digits, a
-- point, spaces, brackets and `+ - * /` — a name, a comma, `=` — and caps it at
-- the engine's 500; with that charset bytes and characters are the same count.
-- Whether it parses and gives a positive number is the engine's to say, in
-- Rust, because the database cannot read an expression; every use reads it
-- again, so a row written some other way is a named refusal, never a wrong
-- number.
DEFINE FIELD OVERWRITE conversion_unit ON product TYPE option<record<uom>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE conversion_formula ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END
    ASSERT $value = NONE
        OR (string::len($value) <= 500 AND string::matches($value, '^[0-9. ()+*/-]+$'));

-- A unit and a formula together, or neither.
DEFINE EVENT OVERWRITE product_conversion_is_whole ON TABLE product
    WHEN $event != "DELETE"
         AND (($after.conversion_unit = NONE) != ($after.conversion_formula = NONE))
    THEN { THROW '{"code":"products.conversion_incomplete","field":"conversion"}' };

-- Into another kind, never the product's own: kilograms to grams is uom's
-- factor, and a formula beside it would be a second answer to the same
-- question. Followed through the links to `uom.category`, which uom publishes
-- and holds READONLY — so a unit's kind cannot change under a product that
-- passed this, and the order two writes land in cannot matter.
DEFINE EVENT OVERWRITE product_conversion_crosses_a_kind ON TABLE product
    WHEN $event != "DELETE" AND $after.conversion_unit != NONE
         AND $after.conversion_unit.category = $after.unit.category
    THEN { THROW '{"code":"products.conversion_within_one_kind","field":"conversion"}' };

-- The formula is in the product's own unit, so changing that unit and keeping
-- the formula would silently rescale it — a kilogram's 1.84 read as grams is a
-- thousandfold error. A change of unit restates the conversion or clears it.
DEFINE EVENT OVERWRITE product_conversion_names_the_unit_it_was_written_in ON TABLE product
    WHEN $event = "UPDATE" AND $after.unit != $before.unit
         AND $after.conversion_unit != NONE
         AND $after.conversion_formula = $before.conversion_formula
         AND $after.conversion_unit = $before.conversion_unit
    THEN { THROW '{"code":"products.conversion_names_the_old_unit","field":"conversion"}' };

-- Put away rather than deleted (docs/invariants.md 196). Last year's invoices
-- and every stock move already name this row.
-- What kind of thing it is (spec 015): `stocked` is counted on a shelf and
-- reserved for an order, `consumable` is taken from a shelf but never
-- reserved, `service` never touches a shelf at all (stock refuses its moves).
-- A product written before this field existed reads as stocked.
DEFINE FIELD OVERWRITE kind ON product TYPE string DEFAULT 'stocked'
    ASSERT $value IN ['stocked', 'consumable', 'service'];

-- products, schema version 7 (spec 191): a product invoices on the ordered
-- quantity or on the delivered quantity. A product written before this field
-- existed reads as ordered, which is what an invoice of it already took.
DEFINE FIELD OVERWRITE invoice_policy ON product TYPE string DEFAULT 'ordered'
    ASSERT $value IN ['ordered', 'delivered'];

-- The shop's words and pictures (spec 191). A picture is an address, the same
-- kind the shop listing already keeps: http, https, or a path on this site.
-- The documents module keeps a controlled file with a number and a version,
-- which is a different thing from a shop picture, so the address stays here.
-- An empty description is none. An empty gallery shows nothing.
DEFINE FIELD OVERWRITE website_description ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END
    ASSERT $value = NONE OR string::len($value) <= 8000;
DEFINE FIELD OVERWRITE website_images ON product TYPE array<string> DEFAULT []
    ASSERT array::len($value) <= 40
        AND array::all($value, |$src|
            string::len($src) > 0 AND string::len($src) <= 2000
            AND (string::starts_with($src, 'https://')
                 OR string::starts_with($src, 'http://')
                 OR (string::starts_with($src, '/') AND !string::starts_with($src, '//'))));

DEFINE FIELD OVERWRITE archived ON product TYPE bool DEFAULT false;

DEFINE FIELD OVERWRITE created_at ON product TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON product TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON product TYPE int DEFAULT 1;

-- Optimistic concurrency, kept by the database rather than by whichever code
-- path remembers.
DEFINE EVENT OVERWRITE product_version_moves ON TABLE product
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"products.stale","field":"version"}' };

-- A category carries the accounts and the tax a product uses when the product
-- has none of its own (spec 178). The product stores an override only where it
-- differs; a read takes the product's own value, and otherwise the category's.
--
-- The accounts are codes in the chart's shape, and the tax is a code. Neither
-- is looked up: this module does not depend on accounting or on tax, and a
-- sale still posts to the sale profile's revenue account. These columns answer
-- what the product's own accounts and tax are. They do not post.
DEFINE TABLE OVERWRITE product_category SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON product_category TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON product_category VALUE fn::fold_key(name);
DEFINE INDEX OVERWRITE product_category_name ON product_category FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE income_account ON product_category TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE expense_account ON product_category TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE tax ON product_category TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::uppercase(string::trim($value)) END
    ASSERT $value = NONE OR string::matches($value, '^[A-Z0-9]{1,16}$');
-- A number a tax formula reads as `category` (spec 196). The formula engine
-- takes decimals, so the category's name is not the value. Zero until set.
-- A category written before this field existed reads as zero.
DEFINE FIELD OVERWRITE formula_code ON product_category TYPE decimal DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE version ON product_category TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE product_category_version_moves ON TABLE product_category
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"products.stale","field":"version"}' };
-- Put away rather than deleted: a product already names this row.
DEFINE EVENT OVERWRITE product_category_is_kept ON TABLE product_category
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"products.category_kept"}' };

-- A tag is a name a product can carry, and a product can carry several
-- (spec 178). The tag is archived, never deleted. The link is the assignment
-- and goes when the product is given a new set.
DEFINE TABLE OVERWRITE product_tag SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON product_tag TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE name_key ON product_tag VALUE fn::fold_key(name);
DEFINE INDEX OVERWRITE product_tag_name ON product_tag FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE archived ON product_tag TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON product_tag TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE product_tag_version_moves ON TABLE product_tag
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"products.stale","field":"version"}' };
DEFINE EVENT OVERWRITE product_tag_is_kept ON TABLE product_tag
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"products.tag_kept"}' };

DEFINE TABLE OVERWRITE product_tag_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON product_tag_link TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE tag ON product_tag_link TYPE record<product_tag>
    ASSERT record::exists($value) AND $value.archived = false;
DEFINE INDEX OVERWRITE product_tag_link_once ON product_tag_link FIELDS product, tag UNIQUE;

-- An alternative or an accessory (spec 191). One row is this product naming
-- another. Reading either product finds the link: the shop asks both columns.
-- A product does not name itself. The pair is unique per kind, so the same
-- accessory is not stored twice from the same side.
DEFINE TABLE OVERWRITE product_related SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON product_related TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE other ON product_related TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE kind ON product_related TYPE string
    ASSERT $value IN ['alternative', 'accessory'];
DEFINE INDEX OVERWRITE product_related_once ON product_related
    FIELDS product, other, kind UNIQUE;
DEFINE EVENT OVERWRITE product_related_is_another ON TABLE product_related
    WHEN $event != "DELETE" AND $after.product = $after.other
    THEN { THROW '{"code":"products.related_self","field":"other"}' };

-- A combo is one product chosen from groups ("one drink of these", spec 178).
-- The sale writes the chosen products as lines and spreads this product's
-- price over them. These rows are the menu, not the sale.
DEFINE TABLE OVERWRITE product_combo_group SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON product_combo_group TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON product_combo_group TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE pick ON product_combo_group TYPE int DEFAULT 1
    ASSERT $value >= 1;
DEFINE FIELD OVERWRITE sequence ON product_combo_group TYPE int DEFAULT 0
    ASSERT $value >= 0;

DEFINE TABLE OVERWRITE product_combo_choice SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE group ON product_combo_choice TYPE record<product_combo_group>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE product ON product_combo_choice TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE sequence ON product_combo_choice TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE INDEX OVERWRITE product_combo_choice_once ON product_combo_choice
    FIELDS group, product UNIQUE;

-- ── Attributes and variants (spec 187) ────────────────────────────────
--
-- A product may vary by a few attributes (size, colour, material) whose values
-- are rows of this module, and each combination of values a product really
-- sells is a variant of its own: its own code, barcode, price extra in whole
-- kuruş and cost. A variant is written the first time its combination is used,
-- never as the whole grid: ten sizes and ten colours become one hundred rows
-- only when one hundred of them are really sold, and `product.variant_limit`
-- (200 unless the product says otherwise) is what stops a grid nobody meant.

DEFINE TABLE OVERWRITE product_attribute SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON product_attribute TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE name_key ON product_attribute VALUE fn::fold_key(name);
DEFINE INDEX OVERWRITE product_attribute_name ON product_attribute FIELDS name_key UNIQUE;
DEFINE FIELD OVERWRITE sequence ON product_attribute TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON product_attribute TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON product_attribute TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE product_attribute_version_moves ON TABLE product_attribute
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"products.stale","field":"version"}' };
DEFINE EVENT OVERWRITE product_attribute_is_kept ON TABLE product_attribute
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"products.attribute_kept"}' };

-- One value of one attribute: size `M`, colour `Red`. One name inside its
-- attribute, whatever case it was typed in (ADR 0014, idiom 10's fold).
DEFINE TABLE OVERWRITE product_attribute_value SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE attribute ON product_attribute_value TYPE record<product_attribute>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE value ON product_attribute_value TYPE string
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE value_key ON product_attribute_value VALUE fn::fold_key(value);
DEFINE INDEX OVERWRITE product_attribute_value_once ON product_attribute_value
    FIELDS attribute, value_key UNIQUE;
DEFINE FIELD OVERWRITE sequence ON product_attribute_value TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON product_attribute_value TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON product_attribute_value TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE product_attribute_value_version_moves ON TABLE product_attribute_value
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"products.stale","field":"version"}' };
DEFINE EVENT OVERWRITE product_attribute_value_is_kept ON TABLE product_attribute_value
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"products.attribute_value_kept"}' };

-- Which attributes this product varies by. The values a product offers are the
-- values of the variants it really has; this is the promise a variant is held
-- to, so a size cannot appear on a product that does not vary by size.
DEFINE TABLE OVERWRITE product_attribute_link SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON product_attribute_link TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE attribute ON product_attribute_link TYPE record<product_attribute>
    ASSERT record::exists($value) AND $value.archived = false;
DEFINE FIELD OVERWRITE sequence ON product_attribute_link TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE INDEX OVERWRITE product_attribute_link_product ON product_attribute_link FIELDS product;
DEFINE INDEX OVERWRITE product_attribute_link_once ON product_attribute_link
    FIELDS product, attribute UNIQUE;

-- One combination of a product's values, written when it is first used. An
-- empty combination is the product's own default variant, which is why an
-- existing product keeps a row here with the code and barcode it already had
-- (spec 187's migration: nothing moves, and it still reads the same).
DEFINE TABLE OVERWRITE product_variant SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON product_variant TYPE record<product>
    ASSERT record::exists($value);
-- As with a SKU, a code is what a label and a document already say, so it is
-- written once and never moved.
DEFINE FIELD OVERWRITE code ON product_variant TYPE string READONLY
    VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 64;
DEFINE FIELD OVERWRITE code_key ON product_variant VALUE fn::fold_key(code);
DEFINE INDEX OVERWRITE product_variant_code ON product_variant FIELDS code_key UNIQUE;
DEFINE FIELD OVERWRITE barcode ON product_variant TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::trim($value) END;
DEFINE FIELD OVERWRITE barcode_key ON product_variant
    VALUE IF barcode = NONE THEN NONE ELSE fn::fold_key(barcode) END;
DEFINE INDEX OVERWRITE product_variant_barcode ON product_variant FIELDS barcode_key UNIQUE;
-- Same hole as `product_barcode`: this index does not see a product's SKU or
-- barcode, and it does not see `code_key`. The scan events below refuse the
-- fold that would make one label name two rows.
DEFINE FIELD OVERWRITE values ON product_variant
    TYPE array<record<product_attribute_value>> DEFAULT [];
-- One row per combination, whatever order the values arrived in: a key made of
-- their ids in order, so `[M, Red]` and `[Red, M]` are one variant and not two.
-- A unique index skips NONE but not the empty string, so the default variant's
-- empty key makes it the only one of its kind on a product.
DEFINE FIELD OVERWRITE combination_key ON product_variant TYPE string
    VALUE array::join(array::sort(array::map(values, |$v| record::id($v))), '|');
DEFINE INDEX OVERWRITE product_variant_product ON product_variant FIELDS product;
DEFINE INDEX OVERWRITE product_variant_combination ON product_variant
    FIELDS product, combination_key UNIQUE;
-- The surcharge is hundredths of the major unit in every currency, including KWD.
DEFINE FIELD OVERWRITE price_extra ON product_variant TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE cost ON product_variant TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE archived ON product_variant TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON product_variant TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON product_variant TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON product_variant TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE product_variant_version_moves ON TABLE product_variant
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"products.stale","field":"version"}' };
DEFINE EVENT OVERWRITE product_variant_is_kept ON TABLE product_variant
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"products.variant_kept"}' };

-- Every value a variant names is one of the product's own attributes, and it
-- is live. Checked here as well as before the write, because a row written
-- round the back meets the same rule.
DEFINE EVENT OVERWRITE product_variant_values_fit ON TABLE product_variant
    WHEN $event != "DELETE" AND array::len($after.values) > 0
         AND {
             LET $product = $after.product;
             LET $attributes = (SELECT VALUE attribute FROM product_attribute_link
                                WHERE product = $product);
             -- Repeating a value must still fall short of the supplied count.
             LET $values = array::distinct($after.values);
             array::len(array::filter($values, |$v|
                 $v.archived = false AND $v.attribute IN $attributes))
                 != array::len($after.values)
         }
    THEN { THROW '{"code":"products.variant_value","field":"values"}' };

-- The per-product limit (spec 187): a grid nobody meant stops at 200 rows, and
-- a product may say another number. The write is serialised on the product's
-- own version by the action, so two callers cannot both see room for one.
DEFINE FIELD OVERWRITE variant_limit ON product TYPE int DEFAULT 200
    ASSERT $value >= 1 AND $value <= 2000;
DEFINE EVENT OVERWRITE product_variant_limit_is_kept ON TABLE product_variant
    WHEN $event = "CREATE"
         AND {
             LET $product = $after.product;
             array::len((SELECT VALUE id FROM product_variant
                         WHERE product = $product AND archived = false))
                 > ($after.product.variant_limit ?? 200)
         }
    THEN { THROW '{"code":"products.variant_limit","field":"values"}' };

-- One scan is one row. The unique indexes on a product's SKU, a product's
-- barcode, a variant's code and a variant's barcode do not see each other.
-- Two shapes are allowed, and they are the ones the catalogue already
-- promises: a product's barcode may be another product's SKU (a scanner
-- answers the barcode), and a default variant repeats its own product's SKU
-- and barcode. Every other shared fold is `products.scan_code_taken`.
DEFINE EVENT OVERWRITE product_scan_code_is_one ON TABLE product
    WHEN $event != "DELETE"
    THEN {
        LET $id = $after.id;
        LET $sku = $after.sku_key;
        LET $barcode = $after.barcode_key;
        -- Keep each lookup on one unique index. OR inside the SELECT
        -- scans every row for each product or variant written on 4.1.5.
        IF count(SELECT id FROM product_variant
                 WHERE code_key = $sku AND NOT (product = $id AND combination_key = '')) > 0
           OR count(SELECT id FROM product_variant
                    WHERE barcode_key = $sku AND NOT (
                        combination_key = '' AND (product != $id OR barcode_key = $barcode))) > 0 {
            THROW '{"code":"products.scan_code_taken","field":"sku"}'
        };
        IF $barcode != NONE {
            IF count(SELECT id FROM product_variant
                     WHERE code_key = $barcode AND NOT (
                         combination_key = '' AND (product != $id OR code_key = $sku))) > 0
               OR count(SELECT id FROM product_variant
                        WHERE barcode_key = $barcode AND NOT (product = $id AND combination_key = '')) > 0 {
                THROW '{"code":"products.scan_code_taken","field":"barcode"}'
            };
        };
    };
DEFINE EVENT OVERWRITE product_variant_scan_code_is_one ON TABLE product_variant
    WHEN $event != "DELETE"
    THEN {
        LET $id = $after.id;
        LET $product = $after.product;
        LET $code = $after.code_key;
        LET $barcode = $after.barcode_key;
        LET $default = $after.combination_key = '';
        LET $parent_sku = $product.sku_key;
        LET $parent_barcode = $product.barcode_key;
        IF count(SELECT id FROM product WHERE sku_key = $code AND id != $product) > 0
           OR count(SELECT id FROM product
                    WHERE barcode_key = $code AND barcode_key != NONE
                      AND NOT ($default AND id != $product)
                      AND NOT (id = $product AND $code = $parent_sku)) > 0 {
            THROW '{"code":"products.scan_code_taken","field":"code"}'
        };
        IF $barcode != NONE {
            IF count(SELECT id FROM product
                     WHERE sku_key = $barcode
                       AND NOT ($default AND id != $product)
                       AND NOT (id = $product AND $barcode = $parent_barcode)) > 0
               OR count(SELECT id FROM product
                        WHERE barcode_key = $barcode AND NOT (id = $product AND $default)) > 0 {
                THROW '{"code":"products.scan_code_taken","field":"barcode"}'
            };
        };
        -- A variant code and another variant's barcode are two answers too,
        -- unless both are defaults repeating the allowed product cross.
        IF count(SELECT id FROM product_variant
                 WHERE barcode_key = $code AND barcode_key != NONE AND id != $id
                   AND NOT ($default AND combination_key = '')) > 0
           OR ($barcode != NONE AND count(SELECT id FROM product_variant
                 WHERE code_key = $barcode AND id != $id
                   AND NOT ($default AND combination_key = '')) > 0) {
            THROW '{"code":"products.scan_code_taken","field":"barcode"}'
        };
    };

-- The product's own, each optional. Absent means "use the category's".
DEFINE FIELD OVERWRITE category ON product TYPE option<record<product_category>>
    ASSERT $value = NONE OR record::exists($value);
-- Weight and volume a tax formula reads (spec 196). Zero until set. A product
-- written before these fields existed reads as zero.
DEFINE FIELD OVERWRITE weight ON product TYPE decimal DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE volume ON product TYPE decimal DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE income_account ON product TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE expense_account ON product TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE tax ON product TYPE option<string>
    VALUE IF $value = NONE OR string::len(string::trim($value)) = 0 THEN NONE
          ELSE string::uppercase(string::trim($value)) END
    ASSERT $value = NONE OR string::matches($value, '^[A-Z0-9]{1,16}$');

-- recompute
--
-- Everything above says what a column holds. This says what to do about rows
-- written before it said so, and the platform runs it after every definition
-- in this file, as the server, on a workspace that already carried this module
-- — never on one being born.
--
-- It exists because a `VALUE` field is computed on write and stored. When
-- turkish-on-purpose: the dotted capital I is the defect, not a message.
-- `sku_key` moved from `string::lowercase(sku)` to `fn::fold_key(sku)`,
-- redefining the field changed what the next write computes and nothing that
-- was already there, and redefining the unique index rebuilt it over the old
-- keys. A workspace upgraded across that change kept `İST-1` stored as
-- `i̇st-1` and then accepted `İST-1` a second time — two live products, one
-- SKU, both printing the same on every label. Measured on SurrealDB 3.2.4;
-- found by the phase 2 audit, 2026-09-21.
--
-- `version + 1` rather than naming the keys, and both halves of that are the
-- point: any write of a row recomputes every `VALUE` field on it whether or
-- not the statement names one, and a write that does not move `version` is
-- refused by `product_version_moves` directly above. So the shortest correct
-- sentence is a version bump — and the rows it touches really did change.
--
-- The `WHERE` is what keeps this cheap and honest: it asks the database to
-- compare what is stored with what this file now computes, so an edit anywhere
-- else in this file matches no row, writes nothing, and moves nobody's
-- `updated_at`.
--
-- If two rows fold together, the unique index refuses this statement, the file
-- is not recorded as applied, and the workspace stops and names the two rows
-- rather than carrying a duplicate nobody can see.
UPDATE product SET version = version + 1
    WHERE sku_key != fn::fold_key(sku)
       OR barcode_key != (IF barcode = NONE THEN NONE ELSE fn::fold_key(barcode) END);
