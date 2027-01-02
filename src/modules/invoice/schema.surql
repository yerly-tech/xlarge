-- invoice, schema version 44: a separately confirmed advance can leave
-- customer credit once, on the invoice originally issued for that payment.
-- invoice, schema version 43: keep allocated net and taxes on return lines,
-- VAT and withholding on price note lines and base withholding on notes.
-- The invoice version orders reversals even when a return was opened
-- before its lines were added. Missing amounts retain the previous rules.
-- What the documents of a line leave of its taxes, or took too much, is kept
-- in `reversal_closings` when a note or return ends it. Only fields are added.
-- Versions 1 to 42 stay.
--
-- invoice, schema version 42: the seller and either party's GLN are kept on the
-- invoice, and the customer's whole address and the seller on a price note, so
-- that an issued file is the same bytes for ever. Only fields are added; an
-- invoice from before has none of them and reads them where they are.
-- Versions 1 to 41 stay.
--
-- invoice, schema version 41: why the daily job left a draft (`post_refused`).
-- Only fields are added.
-- Versions 1 to 40 stay.
--
-- invoice, schema version 40: what an invoice to a customer abroad sold
-- (`sold_abroad`). Goods keep the export profile; a service or an advance does
-- not take it. Only a field is added.
-- Versions 1 to 39 stay.
--
-- invoice, schema version 39: what the tax authority's file names apart: the
-- district, a person's two names, the way an export travels and an exemption
-- in words. `file_rules` marks a document issued since; one without it keeps
-- the file it had. Only fields are added.
-- Versions 1 to 38 stay.
--
-- invoice, schema version 38: `rate_kind` also takes `typed`, for a rate a
-- person entered at issue. Issued invoices keep the kind they have.
-- Versions 1 to 37 stay.
--
-- invoice, schema version 37: keep dated settlement differences on the
-- invoice. A voided payment holds zero, including a legacy full refund.
--
-- invoice, schema version 36: a refund of a payment is a row of its own
-- (`invoice_refund`), with its day, its rate and what it comes to in the
-- workspace's own currency. The payment's row is only ever voided, and not
-- under a refund; what it still holds is worked out (`held`). A payment an
-- older build's refund lowered keeps the amount it was left with.
-- Versions 1 to 35 stay.
--
-- invoice, schema version 35: an issued invoice, a payment, a customer return
-- and a price note store what they come to in the workspace's own currency,
-- in whole minor units, when each is recorded; the posting run reads them.
-- Versions 1 to 34 stay.
--
-- invoice, schema version 34 (comments only): clarify when payment terms start.
--
-- invoice, schema version 33: each tax-tag rewrite authorizes its listed
-- lines once. Earlier rows keep their count and authorize no changes.
-- Versions 1 to 32 stay.
--
-- invoice, schema version 32: an invoice created already issued or already
-- cancelled carries what issuing a draft asks for. Versions 1 to 31 stay.
--
-- invoice, schema version 31: a return to a supplier (kind = 'return') is not
-- a customer receivable: its computed `owed` is nought, and customer payments
-- and customer returns against it are refused.
--
-- invoice, schema version 30: index `invoice` on `sales_order` and `state` so
-- looking up whether an order already has an issued invoice reads directly
-- by order without scanning a customer's invoice history.
--
-- invoice, schema version 29 (comments only): a note names the rule it
-- keeps, not an internal review id.
--
-- invoice, schema version 28: invoices and the workspace's fiscal identity
-- (spec 020); payments, returns and what is open (spec 026); withholding on
-- a line, and the e-despatch series and switch (spec 163); TICARI and KAMU
-- profiles, IHRACKAYITLI and TEVKIFATIADE, a price debit note beside the
-- price credit, cash rounding with an incoterm, and a mark that an invoice
-- was e-mailed (spec 178). Schema version 23: `owed` and `total` follow the
-- workspace tax policy (a price that already includes the tax, or one
-- rounding of the document), and an issued invoice keeps the city, the tax
-- office, the e-invoice flag and the rate's kind. The code
-- table ships empty. The switch ships off. Schema version 24 links an
-- order-drafted invoice line to its sales order line (spec 203). Schema
-- version 25 refuses a stored amount from before the decimal bound before it
-- reaches a total. Schema version 27 copies the company's bank account onto an invoice when it
-- is issued, and that copy is the IBAN its e-invoice files name, so a
-- partner's account is never named as the seller's. Schema version 28 keeps on each line of an issued invoice what
-- it came to (`issued_net`, `issued_vat`, `issued_withheld`), and `owed`,
-- `total` and the credit cap read that: an included price, a formula tax and
-- a loyalty discount are the screen's amounts there too, and a return or a
-- price note is priced as part of the line it reverses.
-- No despatch file is written in this module. The UBL-TR advice is edocument's.
--
-- Applying this twice must change nothing. Every definition is OVERWRITE.

-- ─────────────────────────── the seller ───────────────────────────
--
-- The workspace's own fiscal identity, one row (`invoice_identity:own`): its
-- legal name, tax number, tax office and address as an invoice prints them,
-- and the three letters each profile's series begins with.
DEFINE TABLE OVERWRITE invoice_identity SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE legal_name ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE tax_number ON invoice_identity TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{10,11}$');
DEFINE FIELD OVERWRITE tax_office ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE address ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE city ON invoice_identity TYPE option<string>;
-- Schema 39: the district, and the two names of an owner whose tax number is
-- a person's.
DEFINE FIELD OVERWRITE district ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE first_name ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE family_name ON invoice_identity TYPE option<string>;
DEFINE FIELD OVERWRITE efatura_letters ON invoice_identity TYPE string DEFAULT 'EFT'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
DEFINE FIELD OVERWRITE earsiv_letters ON invoice_identity TYPE string DEFAULT 'EAR'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
DEFINE FIELD OVERWRITE export_letters ON invoice_identity TYPE string DEFAULT 'EXP'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
-- The e-despatch series (spec 163). Three letters, the year and nine digits,
-- the same shape as an invoice. EIR until the workspace changes them. That
-- shape is this product's series, not a claim about the despatch communique.
DEFINE FIELD OVERWRITE eirsaliye_letters ON invoice_identity TYPE string DEFAULT 'EIR'
    ASSERT string::matches($value, '^[A-Z0-9]{3}$');
-- Off until the workspace turns it on. Sending still does not exist in this
-- build: no published upload path is in the repository.
DEFINE FIELD OVERWRITE e_despatch ON invoice_identity TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON invoice_identity TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE invoice_identity_version_moves ON TABLE invoice_identity
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"invoice.stale","field":"version"}' };

-- ─────────────────────────── the buyer ───────────────────────────
--
-- What invoice keeps on a partner, under the partner's own id: whether it is
-- an e-invoice user, which routes its invoices to e-Fatura — set by hand,
-- checked against the tax authority's list of registered users until the
-- enterprise sending module asks that list (P5) — its tax office, and the
-- country it is in, which makes an invoice to it an export. A partner with no
-- row is an e-Archive customer at home.
DEFINE TABLE OVERWRITE invoice_partner SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE partner ON invoice_partner TYPE record<partner> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE e_invoice ON invoice_partner TYPE bool DEFAULT false;
-- Set by hand. This build does not look the partner up, and does not send.
DEFINE FIELD OVERWRITE e_despatch ON invoice_partner TYPE bool DEFAULT false;
-- The e-Fatura profile this partner takes when it receives e-invoices
-- (spec 178): TEMELFATURA, TICARIFATURA or KAMU. Unused when the partner is
-- not an e-invoice user.
DEFINE FIELD OVERWRITE e_profile ON invoice_partner TYPE string DEFAULT 'temel'
    ASSERT $value IN ['temel', 'ticari', 'kamu'];
DEFINE FIELD OVERWRITE tax_office ON invoice_partner TYPE option<string>;
DEFINE FIELD OVERWRITE country ON invoice_partner TYPE string DEFAULT 'TR'
    ASSERT string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE version ON invoice_partner TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE invoice_partner_version_moves ON TABLE invoice_partner
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"invoice.stale","field":"version"}' };

-- ─────────────────────────── invoices ───────────────────────────
--
-- A draft, then issued, then perhaps cancelled before it is sent. Issued, it
-- carries its sixteen-character number from its profile's series (docs/
-- invariants.md 389) and changes no more (381, 384): only its state may move,
-- to cancelled, keeping the number (397, 398). A draft may be thrown away with
-- its lines (396); an issued one never (382). Every guard is the database's,
-- so a direct write meets it too (393).
DEFINE TABLE OVERWRITE invoice SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
-- A customer invoice brought from another program (spec 164). Its number is
-- the one that program showed, not a number of this product's series, and
-- the posting run leaves it alone: the receivable is the opening entry's.
DEFINE FIELD OVERWRITE brought ON invoice TYPE bool DEFAULT false READONLY;
-- The company this invoice belongs to (spec 189). A row written before the
-- field has none stored, and a read treats that as `company:the`. The value
-- fills on the next write of that row and then stays. This migration does
-- not rewrite a row: an issued invoice only moves when its version does.
DEFINE FIELD OVERWRITE company ON invoice TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE number ON invoice TYPE option<string>
    ASSERT $value = NONE
        OR string::matches($value, '^[A-Z0-9]{3}[0-9]{4}[0-9]{9}$')
        OR (($this.brought ?? false) = true
            AND string::matches($value, '^[A-Z0-9][A-Z0-9./-]{0,39}$'));
-- One number is one invoice of one company (388, spec 189). The sixteen
-- characters stay (389). The workspace's first company keeps the series
-- already printed. Another company counts from one.
DEFINE INDEX OVERWRITE invoice_number ON invoice FIELDS company, number UNIQUE;
-- The receivables are the issued ones. Without this, asking for them beside a
-- full-text word reads the whole invoice table to find the state (spec 165).
DEFINE INDEX OVERWRITE invoice_state ON invoice FIELDS state;
-- e-Fatura (TEMEL, TICARI or KAMU), e-Archive or export, chosen when it is
-- issued (404, spec 178).
DEFINE FIELD OVERWRITE profile ON invoice TYPE option<string>
    ASSERT $value = NONE OR $value IN ['efatura', 'earsiv', 'export', 'ticari', 'kamu'];
-- A domestic sale recorded for later export (InvoiceTypeCode IHRACKAYITLI).
-- Typed on the draft; frozen once issued.
DEFINE FIELD OVERWRITE registered_export ON invoice TYPE bool DEFAULT false;
-- The seller's bank account its e-invoice files name for payment, never a
-- partner's: the company's own account in the invoice's currency, copied
-- when it is issued, an empty object when there was not exactly one. NONE
-- only on an invoice issued before the copy, which the upgrade fills once
-- with what its files printed then. Set, it never moves.
DEFINE FIELD OVERWRITE seller_account ON invoice TYPE option<object>;
DEFINE FIELD OVERWRITE seller_account.iban ON invoice TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{2}[0-9]{2}[A-Z0-9]{11,30}$');
DEFINE FIELD OVERWRITE seller_account.bic ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE state ON invoice TYPE string DEFAULT 'draft'
    ASSERT $value IN ['draft', 'issued', 'cancelled'];
-- A sale, or the return of goods to the supplier they were bought from (spec
-- 025): the one who returns the goods issues the invoice (accountant question
-- 21, a), of type IADE, naming the supplier's own invoice it undoes. Its lines
-- are the purchase's, sealed when written: their VAT and amounts are never
-- typed or changed.
DEFINE FIELD OVERWRITE kind ON invoice TYPE string DEFAULT 'sale' READONLY
    ASSERT $value IN ['sale', 'return', 'down_payment'];
DEFINE FIELD OVERWRITE refers_to_number ON invoice TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE refers_to_date ON invoice TYPE option<string> READONLY
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE sealed ON invoice TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE partner ON invoice TYPE record<partner> ASSERT record::exists($value);
-- The order it was drafted from, once (391).
DEFINE FIELD OVERWRITE sales_order ON invoice TYPE option<record<sales_order>> READONLY;
DEFINE FIELD OVERWRITE currency ON invoice TYPE string;
-- The places its currency is written to, kept from the day it was written so
-- an issued invoice's amounts never move with a change to the currency
-- (spec 026), and what lets the database work out what is still open.
DEFINE FIELD OVERWRITE places ON invoice TYPE int DEFAULT 2
    ASSERT $value >= 0 AND $value <= 4;
-- Whose sale it is: the order's salesperson, or one named by hand; nobody
-- named is its writer's (spec 026).
DEFINE FIELD OVERWRITE salesperson ON invoice TYPE option<record<app_user>>;
-- What is still owed on it (spec 026, spec 163, spec 178): its lines' gross
-- at its places, less the VAT a customer withholds, less what was paid and not
-- given back, less what came back net of the withholding on the returned quantity, less a
-- price credit note, plus a price debit note that raises it, plus the cash
-- rounding plug stored on the invoice. A price note
-- settles net plus VAT less the withholding on that amount, never a
-- quantity, so it is not a return. Worked
-- out each time it is read and never stored (docs/invariants.md 375). An empty
-- tax policy is the platform's `fn::money_line_gross` and
-- `fn::money_line_withheld`, which is what the screen draws. A price that
-- already includes the tax, or one rounding of the whole document, uses
-- `fn::money_half_up` on that same base so the open amount is the screen's
-- (spec 178). An issued invoice whose lines kept what they came to (schema
-- version 28) reads that instead: the screen's own arithmetic, with the tax
-- policy, a formula tax and a loyalty discount in it, so a full payment of
-- the amount the screen asks for leaves nothing owed. A return is then that
-- part of the line's net, VAT and withholding, and a price note on a formula
-- line charges the line's own share of VAT; a line that kept nothing stays on
-- the line function. Below nought it is the customer's credit,
-- which a screen shows apart and never as a negative open amount. The rule
-- that a payment never takes more than is open reads it, and so do the
-- overdue alerts, which ask `owed > 0dec`.
DEFINE FIELD OVERWRITE owed ON invoice COMPUTED {
    -- A return to a supplier (kind = 'return') settles supplier payables in
    -- the ledger; nothing is owed by a customer on it.
    IF ($this.kind ?? 'sale') = 'return' {
        RETURN 0dec;
    };
    LET $invoice = $this.id;
    LET $places = $this.places ?? 2;
    -- A field redefinition does not rewrite rows from before the decimal
    -- bound. Refuse such an input before any multiplication or math::sum:
    -- SurrealDB 3.3.5 can otherwise end the database process.
    LET $unsafe_lines = SELECT id FROM invoice_line WHERE invoice = $invoice AND (
        qty >= 1000000000000000dec OR qty <= -1000000000000000dec
        OR unit_price >= 1000000000000000dec OR unit_price <= -1000000000000000dec
        OR (signed_gross ?? 0dec) >= 1000000000000000dec OR (signed_gross ?? 0dec) <= -1000000000000000dec
        OR discount >= 1000000000000000dec OR discount <= -1000000000000000dec
        OR vat_rate >= 1000000000000000dec OR vat_rate <= -1000000000000000dec
        OR (withholding_fraction ?? 0dec) >= 1000000000000000dec
        OR (withholding_fraction ?? 0dec) <= -1000000000000000dec
        OR (qty / 1000000dec) * (unit_price / 1000000dec) >= 1000dec
        OR (qty / 1000000dec) * (unit_price / 1000000dec) <= -1000dec);
    LET $unsafe_payments = SELECT id FROM invoice_payment WHERE invoice = $invoice
        AND (amount >= 1000000000000000dec OR amount <= -1000000000000000dec);
    LET $unsafe_returns = SELECT id FROM invoice_return_line WHERE invoice = $invoice
        AND (qty >= 1000000000000000dec OR qty <= -1000000000000000dec);
    LET $unsafe_notes = SELECT id FROM invoice_note_line WHERE invoice = $invoice
        AND (net >= 1000000000000000dec OR net <= -1000000000000000dec);
    IF array::len($unsafe_lines) > 0 OR array::len($unsafe_payments) > 0
        OR array::len($unsafe_returns) > 0 OR array::len($unsafe_notes) > 0
        OR ($this.rounding ?? 0dec) >= 1000000000000000dec
        OR ($this.rounding ?? 0dec) <= -1000000000000000dec {
        THROW '{"code":"invoice.amount_too_large","field":"total"}'
    };
    -- What the lines kept when the invoice was issued (schema version 28).
    -- Every line, or the arithmetic below works it out as before: a draft,
    -- or an invoice an older build issued before its backfill ran.
    LET $unkept = SELECT VALUE id FROM invoice_line WHERE invoice = $invoice
        AND (issued_net = NONE OR issued_vat = NONE OR issued_withheld = NONE);
    LET $kept = ($this.state ?? 'draft') != 'draft' AND array::len($unkept) = 0
        AND array::len(SELECT VALUE id FROM invoice_line WHERE invoice = $invoice) > 0;
    LET $kept_gross = <decimal> math::sum(SELECT VALUE issued_net + issued_vat FROM invoice_line
        WHERE invoice = $invoice AND issued_net != NONE AND issued_vat != NONE);
    -- A loyalty discount lowers the product lines' gross (spec 200). The
    -- integer minor units become a decimal at the invoice's places here.
    LET $loyalty = <decimal> math::sum(
        SELECT VALUE loyalty_discount ?? 0 FROM invoice_line
        WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment')
        / ([1dec, 10dec, 100dec, 1000dec, 10000dec][$places] ?? 100dec);
    LET $policy = (SELECT price_included, rounding FROM type::record('invoice_tax_policy', 'workspace'));
    LET $included = IF array::len($policy) = 0 THEN false ELSE ($policy[0].price_included ?? false) = true END;
    LET $on_total = IF array::len($policy) = 0 THEN false ELSE ($policy[0].rounding ?? 'line') = 'total' END;
    LET $down_rows = SELECT VALUE signed_gross ?? 0dec FROM invoice_line
        WHERE invoice = $invoice AND (line_kind ?? 'product') = 'down_payment';
    LET $down = IF array::len($down_rows) = 0 THEN 0dec ELSE <decimal> math::sum($down_rows) END;
    -- Today's policy is the line function, including a down-payment line's
    -- signed gross. Included prices round the typed amount. Rounding once
    -- sums the unrounded lines and rounds that sum; the lines still add up
    -- to it, so the document does not need the last line's drift.
    LET $gross = IF $included = false AND $on_total = false THEN
        <decimal> math::sum(
            SELECT VALUE IF (line_kind ?? 'product') = 'down_payment' THEN (signed_gross ?? 0dec)
                ELSE fn::money_line_gross(qty, unit_price, discount, vat_rate, $places) END
            FROM invoice_line WHERE invoice = $invoice)
    ELSE IF $on_total = false THEN
        $down + <decimal> math::sum(SELECT VALUE fn::money_half_up(
            qty * unit_price * ((100dec - discount) / 100dec), $places)
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment')
    ELSE IF $included = false THEN
        $down
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            qty * unit_price * ((100dec - discount) / 100dec)
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            qty * unit_price * ((100dec - discount) / 100dec) * vat_rate / 100dec
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
    ELSE
        $down
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            IF vat_rate = 0dec THEN qty * unit_price * ((100dec - discount) / 100dec)
            ELSE qty * unit_price * ((100dec - discount) / 100dec) / (1dec + vat_rate / 100dec) END
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            IF vat_rate = 0dec THEN 0dec
            ELSE qty * unit_price * ((100dec - discount) / 100dec)
                - qty * unit_price * ((100dec - discount) / 100dec) / (1dec + vat_rate / 100dec) END
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
    END;
    LET $withheld = IF $included = false AND $on_total = false THEN
        <decimal> math::sum(
            SELECT VALUE fn::money_line_withheld(
                qty, unit_price, discount, vat_rate, withholding_fraction ?? 0dec, $places)
            FROM invoice_line WHERE invoice = $invoice)
    ELSE IF $on_total = false THEN
        <decimal> math::sum(SELECT VALUE fn::money_half_up(
            (
                fn::money_half_up(qty * unit_price * ((100dec - discount) / 100dec), $places)
                - fn::money_half_up(
                    fn::money_half_up(qty * unit_price * ((100dec - discount) / 100dec), $places)
                    / (1dec + vat_rate / 100dec),
                    $places)
            ) * (withholding_fraction ?? 0dec),
            $places)
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment')
    ELSE IF $included = false THEN
        fn::money_half_up(<decimal> math::sum(SELECT VALUE
            qty * unit_price * ((100dec - discount) / 100dec) * vat_rate / 100dec
            * (withholding_fraction ?? 0dec)
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
    ELSE
        fn::money_half_up(<decimal> math::sum(SELECT VALUE
            (IF vat_rate = 0dec THEN 0dec
             ELSE qty * unit_price * ((100dec - discount) / 100dec)
                - qty * unit_price * ((100dec - discount) / 100dec) / (1dec + vat_rate / 100dec) END)
            * (withholding_fraction ?? 0dec)
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
    END;
    LET $paid = <decimal> math::sum(
            SELECT VALUE amount FROM invoice_payment WHERE invoice = $invoice AND voided_at = NONE)
        -- What was given back of them (schema version 36). A payment with a
        -- refund is never voided, so every refund is of a payment counted.
        - <decimal> math::sum(SELECT VALUE amount FROM invoice_refund WHERE invoice = $invoice);
    -- Older returns lack stored amounts. Divide first as collections::part_of does.
    LET $returned = <decimal> math::sum(
            SELECT VALUE IF line.issued_net != NONE AND line.issued_vat != NONE THEN
                    (net ?? fn::money_half_up(line.issued_net * (qty / line.qty), $places))
                    + (vat ?? fn::money_half_up(line.issued_vat * (qty / line.qty), $places))
                ELSE IF net != NONE THEN net + vat
                ELSE fn::money_line_gross(qty, line.unit_price, line.discount, line.vat_rate, $places) END
            FROM invoice_return_line WHERE invoice = $invoice AND document.voided_at = NONE);
    LET $returned_withheld = <decimal> math::sum(
            SELECT VALUE IF withheld != NONE THEN withheld
                ELSE IF line.issued_withheld != NONE THEN
                    fn::money_half_up(line.issued_withheld * (qty / line.qty), $places)
                ELSE fn::money_line_withheld(
                    qty, line.unit_price, line.discount, line.vat_rate,
                    line.withholding_fraction ?? 0dec, $places) END
            FROM invoice_return_line WHERE invoice = $invoice AND document.voided_at = NONE);
    -- A price credit (spec 178): net plus VAT at the original line's rate.
    -- Quantity 1 is the function's shape; the note stores no quantity.
    LET $credited = <decimal> math::sum(
            SELECT VALUE (IF vat != NONE THEN net + vat
                ELSE IF (line.vat_formula ?? '') != '' AND line.issued_net != NONE
                    AND line.issued_vat != NONE AND line.issued_net != 0dec THEN
                    fn::money_half_up(net, $places)
                    + fn::money_half_up(net * (line.issued_vat / line.issued_net), $places)
                ELSE fn::money_line_gross(1dec, net, 0dec, line.vat_rate, $places) END)
                - (withheld ?? 0dec)
            FROM invoice_note_line
            WHERE invoice = $invoice AND document.direction = 'credit');
    -- A price debit (spec 178) raises what is owed: the same amount shape.
    LET $debited = <decimal> math::sum(
            SELECT VALUE (IF vat != NONE THEN net + vat
                ELSE IF (line.vat_formula ?? '') != '' AND line.issued_net != NONE
                    AND line.issued_vat != NONE AND line.issued_net != 0dec THEN
                    fn::money_half_up(net, $places)
                    + fn::money_half_up(net * (line.issued_vat / line.issued_net), $places)
                ELSE fn::money_line_gross(1dec, net, 0dec, line.vat_rate, $places) END)
                - (withheld ?? 0dec)
            FROM invoice_note_line
            WHERE invoice = $invoice AND document.direction = 'debit');
    -- Cash rounding (spec 178): the plug stored when the invoice was issued.
    -- Nought when the setting is off, and on a draft.
    LET $plug = $this.rounding ?? 0dec;
    LET $charged = IF $kept THEN $kept_gross ELSE $gross - $loyalty END;
    LET $held = IF $kept THEN
        <decimal> math::sum(SELECT VALUE issued_withheld FROM invoice_line
            WHERE invoice = $invoice AND issued_withheld != NONE)
    ELSE $withheld END;
    -- What the reversals of a line left of it when it ended (schema 43).
    LET $closings = $this.reversal_closings ?? [];
    LET $closed = <decimal> (math::sum($closings.net) + math::sum($closings.vat)
        - math::sum($closings.withheld)) / ([1dec, 10dec, 100dec, 1000dec, 10000dec][$places] ?? 100dec);
    LET $open = $charged + $plug - $held - $paid - ($returned - $returned_withheld) - $credited + $debited - $closed;
    -- A counter sale already collected what the customer paid (spec 088):
    -- the rounded gross less any withholding. `pos_sale` is added by that
    -- module where it is on. Where the field is absent the read is NONE, and
    -- nothing is subtracted. Measured on surrealdb 3.3.4: an invoice
    -- workspace that has not applied pos still reads its invoices.
    LET $by_sale = IF $this.pos_sale = NONE THEN 0dec ELSE $charged + $plug - $held END;
    RETURN $open - $by_sale;
};
-- What was invoiced on it, net of what came back: the lines' gross at its
-- places, less returned lines, before any payment. `owed` includes payments;
-- this is the sale's own size, so a report can answer "this month's revenue"
-- without reading cash received as if it were turnover (spec 148, test 3).
DEFINE FIELD OVERWRITE total ON invoice TYPE decimal COMPUTED {
    LET $invoice = $this.id;
    LET $places = $this.places ?? 2;
    -- A field redefinition does not rewrite rows from before the decimal
    -- bound. Refuse such an input before any multiplication or math::sum:
    -- SurrealDB 3.3.5 can otherwise end the database process.
    LET $unsafe_lines = SELECT id FROM invoice_line WHERE invoice = $invoice AND (
        qty >= 1000000000000000dec OR qty <= -1000000000000000dec
        OR unit_price >= 1000000000000000dec OR unit_price <= -1000000000000000dec
        OR (signed_gross ?? 0dec) >= 1000000000000000dec OR (signed_gross ?? 0dec) <= -1000000000000000dec
        OR discount >= 1000000000000000dec OR discount <= -1000000000000000dec
        OR vat_rate >= 1000000000000000dec OR vat_rate <= -1000000000000000dec
        OR (withholding_fraction ?? 0dec) >= 1000000000000000dec
        OR (withholding_fraction ?? 0dec) <= -1000000000000000dec
        OR (qty / 1000000dec) * (unit_price / 1000000dec) >= 1000dec
        OR (qty / 1000000dec) * (unit_price / 1000000dec) <= -1000dec);
    LET $unsafe_payments = SELECT id FROM invoice_payment WHERE invoice = $invoice
        AND (amount >= 1000000000000000dec OR amount <= -1000000000000000dec);
    LET $unsafe_returns = SELECT id FROM invoice_return_line WHERE invoice = $invoice
        AND (qty >= 1000000000000000dec OR qty <= -1000000000000000dec);
    LET $unsafe_notes = SELECT id FROM invoice_note_line WHERE invoice = $invoice
        AND (net >= 1000000000000000dec OR net <= -1000000000000000dec);
    IF array::len($unsafe_lines) > 0 OR array::len($unsafe_payments) > 0
        OR array::len($unsafe_returns) > 0 OR array::len($unsafe_notes) > 0
        OR ($this.rounding ?? 0dec) >= 1000000000000000dec
        OR ($this.rounding ?? 0dec) <= -1000000000000000dec {
        THROW '{"code":"invoice.amount_too_large","field":"total"}'
    };
    -- What the lines kept when the invoice was issued (schema version 28).
    -- Every line, or the arithmetic below works it out as before: a draft,
    -- or an invoice an older build issued before its backfill ran.
    LET $unkept = SELECT VALUE id FROM invoice_line WHERE invoice = $invoice
        AND (issued_net = NONE OR issued_vat = NONE OR issued_withheld = NONE);
    LET $kept = ($this.state ?? 'draft') != 'draft' AND array::len($unkept) = 0
        AND array::len(SELECT VALUE id FROM invoice_line WHERE invoice = $invoice) > 0;
    LET $kept_gross = <decimal> math::sum(SELECT VALUE issued_net + issued_vat FROM invoice_line
        WHERE invoice = $invoice AND issued_net != NONE AND issued_vat != NONE);
    -- A loyalty discount lowers the product lines' gross (spec 200).
    LET $loyalty = <decimal> math::sum(
        SELECT VALUE loyalty_discount ?? 0 FROM invoice_line
        WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment')
        / ([1dec, 10dec, 100dec, 1000dec, 10000dec][$places] ?? 100dec);
    LET $policy = (SELECT price_included, rounding FROM type::record('invoice_tax_policy', 'workspace'));
    LET $included = IF array::len($policy) = 0 THEN false ELSE ($policy[0].price_included ?? false) = true END;
    LET $on_total = IF array::len($policy) = 0 THEN false ELSE ($policy[0].rounding ?? 'line') = 'total' END;
    LET $down_rows = SELECT VALUE signed_gross ?? 0dec FROM invoice_line
        WHERE invoice = $invoice AND (line_kind ?? 'product') = 'down_payment';
    LET $down = IF array::len($down_rows) = 0 THEN 0dec ELSE <decimal> math::sum($down_rows) END;
    LET $gross = IF $included = false AND $on_total = false THEN
        <decimal> math::sum(
            SELECT VALUE IF (line_kind ?? 'product') = 'down_payment' THEN (signed_gross ?? 0dec)
                ELSE fn::money_line_gross(qty, unit_price, discount, vat_rate, $places) END
            FROM invoice_line WHERE invoice = $invoice)
    ELSE IF $on_total = false THEN
        $down + <decimal> math::sum(SELECT VALUE fn::money_half_up(
            qty * unit_price * ((100dec - discount) / 100dec), $places)
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment')
    ELSE IF $included = false THEN
        $down
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            qty * unit_price * ((100dec - discount) / 100dec)
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            qty * unit_price * ((100dec - discount) / 100dec) * vat_rate / 100dec
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
    ELSE
        $down
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            IF vat_rate = 0dec THEN qty * unit_price * ((100dec - discount) / 100dec)
            ELSE qty * unit_price * ((100dec - discount) / 100dec) / (1dec + vat_rate / 100dec) END
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
        + fn::money_half_up(<decimal> math::sum(SELECT VALUE
            IF vat_rate = 0dec THEN 0dec
            ELSE qty * unit_price * ((100dec - discount) / 100dec)
                - qty * unit_price * ((100dec - discount) / 100dec) / (1dec + vat_rate / 100dec) END
            FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
    END;
    -- Older returns lack stored amounts. Divide first as collections::part_of does.
    LET $returned = <decimal> math::sum(
            SELECT VALUE IF line.issued_net != NONE AND line.issued_vat != NONE THEN
                    (net ?? fn::money_half_up(line.issued_net * (qty / line.qty), $places))
                    + (vat ?? fn::money_half_up(line.issued_vat * (qty / line.qty), $places))
                ELSE IF net != NONE THEN net + vat
                ELSE fn::money_line_gross(qty, line.unit_price, line.discount, line.vat_rate, $places) END
            FROM invoice_return_line WHERE invoice = $invoice AND document.voided_at = NONE);
    LET $credited = <decimal> math::sum(
            SELECT VALUE IF vat != NONE THEN net + vat
                ELSE IF (line.vat_formula ?? '') != '' AND line.issued_net != NONE
                    AND line.issued_vat != NONE AND line.issued_net != 0dec THEN
                    fn::money_half_up(net, $places)
                    + fn::money_half_up(net * (line.issued_vat / line.issued_net), $places)
                ELSE fn::money_line_gross(1dec, net, 0dec, line.vat_rate, $places) END
            FROM invoice_note_line
            WHERE invoice = $invoice AND document.direction = 'credit');
    LET $debited = <decimal> math::sum(
            SELECT VALUE IF vat != NONE THEN net + vat
                ELSE IF (line.vat_formula ?? '') != '' AND line.issued_net != NONE
                    AND line.issued_vat != NONE AND line.issued_net != 0dec THEN
                    fn::money_half_up(net, $places)
                    + fn::money_half_up(net * (line.issued_vat / line.issued_net), $places)
                ELSE fn::money_line_gross(1dec, net, 0dec, line.vat_rate, $places) END
            FROM invoice_note_line
            WHERE invoice = $invoice AND document.direction = 'debit');
    LET $charged = IF $kept THEN $kept_gross ELSE $gross - $loyalty END;
    LET $closings = $this.reversal_closings ?? [];
    LET $closed = <decimal> (math::sum($closings.net) + math::sum($closings.vat))
        / ([1dec, 10dec, 100dec, 1000dec, 10000dec][$places] ?? 100dec);
    RETURN $charged + ($this.rounding ?? 0dec) - $returned - $credited + $debited - $closed;
};
-- The workspace's own currency when it was written, which a rate turns into.
DEFINE FIELD OVERWRITE base_currency ON invoice TYPE string READONLY;
-- For another currency: the rate of its issue day, at six places at most
-- (403), its kind and its day (the yerly-tech session). The kind says whose
-- rate it is: the Central Bank's buying rate, or one a person typed at issue
-- (schema version 38). An invoice an older build issued keeps the kind it has.
DEFINE FIELD OVERWRITE rate ON invoice TYPE option<decimal>
    ASSERT $value = NONE OR $value > 0dec;
DEFINE FIELD OVERWRITE rate_kind ON invoice TYPE option<string>
    ASSERT $value = NONE OR $value IN ['tcmb_forex_buying', 'typed'];
DEFINE FIELD OVERWRITE rate_day ON invoice TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE issued_on ON invoice TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- Payment terms in days, never below nought (409), and the due day they give
-- from the draft day (394). Issuing counts the same number of days from
-- the issue day (411). Both values are then frozen.
-- A named term (spec 178) copies its discount and its name here and its
-- installments onto invoice_payment_line. The due day is the latest of them.
DEFINE FIELD OVERWRITE payment_days ON invoice TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE written_on ON invoice TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE due_on ON invoice TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE payment_term ON invoice TYPE option<record<payment_term>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE payment_term_name ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE payment_discount_percent ON invoice TYPE option<decimal>
    ASSERT $value = NONE OR ($value > 0dec AND $value < 100dec);
DEFINE FIELD OVERWRITE payment_discount_days ON invoice TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE note ON invoice TYPE option<string>;
-- Cash rounding (spec 178): the difference between the lines' gross and the
-- gross rounded to the workspace step, half up, in the invoice's own
-- currency. Nought when the setting is off. The account is copied from the
-- setting at issue, so a later change to the setting does not move it.
DEFINE FIELD OVERWRITE rounding ON invoice TYPE decimal DEFAULT 0;
DEFINE FIELD OVERWRITE rounding_account ON invoice TYPE option<string>;
-- What an issued sale comes to in the workspace's own currency, stored at
-- issue in its whole minor units (kurus for the lira) so every later run reads
-- the same (schema version 35): the gross converted at the invoice's rate,
-- the VAT converted on its own, the net the gross less that VAT, and what is
-- owed, the gross less the withheld VAT. The posting run reads them. An
-- invoice an older build issued has none and is posted as it always was: its
-- net and its VAT each converted.
DEFINE FIELD OVERWRITE base_net ON invoice TYPE option<int>;
DEFINE FIELD OVERWRITE base_vat ON invoice TYPE option<int>;
DEFINE FIELD OVERWRITE base_owed ON invoice TYPE option<int>;
-- Schema 37. Only a movement that closes a residual on 120 appends a
-- difference. Earlier documents keep their amounts and posting dates.
DEFINE FIELD OVERWRITE settlement_fx ON invoice TYPE option<array<object>>;
DEFINE FIELD OVERWRITE settlement_fx.*.document ON invoice TYPE string;
DEFINE FIELD OVERWRITE settlement_fx.*.day ON invoice TYPE string;
DEFINE FIELD OVERWRITE settlement_fx.*.amount ON invoice TYPE int ASSERT $value != 0;
DEFINE EVENT OVERWRITE invoice_keeps_settlement_fx ON invoice
    WHEN $event = "UPDATE" AND $before.settlement_fx != NONE
        AND array::slice($after.settlement_fx ?? [], 0, array::len($before.settlement_fx)) != $before.settlement_fx
    THEN { THROW '{"code":"invoice.kept","field":"state"}' };
-- Schema 43. Every note and return says the tax of its own net. Rounding on
-- the invoice's total, and reversals from before schema 43, which rounded each
-- document alone, can leave a line with a little more or less. When a note or
-- a return ends such a line, that is kept here beside the document, never
-- written into one: signed, in whole minor units, in the invoice's currency
-- and (`base_`) the workspace's. The posting run posts each as an entry of its
-- own. Voiding that return appends the opposite. An invoice whose documents
-- add up to its lines never has the field.
DEFINE FIELD OVERWRITE reversal_closings ON invoice TYPE option<array<object>>;
DEFINE FIELD OVERWRITE reversal_closings.*.document ON invoice TYPE string;
DEFINE FIELD OVERWRITE reversal_closings.*.line ON invoice TYPE string;
DEFINE FIELD OVERWRITE reversal_closings.*.position ON invoice TYPE int;
DEFINE FIELD OVERWRITE reversal_closings.*.day ON invoice TYPE string;
DEFINE FIELD OVERWRITE reversal_closings.*.profile ON invoice TYPE string;
DEFINE FIELD OVERWRITE reversal_closings.*.words ON invoice TYPE string;
DEFINE FIELD OVERWRITE reversal_closings.*.net ON invoice TYPE int;
DEFINE FIELD OVERWRITE reversal_closings.*.vat ON invoice TYPE int;
DEFINE FIELD OVERWRITE reversal_closings.*.withheld ON invoice TYPE int;
DEFINE FIELD OVERWRITE reversal_closings.*.base_settled ON invoice TYPE int;
DEFINE FIELD OVERWRITE reversal_closings.*.base_vat ON invoice TYPE int;
DEFINE FIELD OVERWRITE reversal_closings.*.base_withheld ON invoice TYPE int;
DEFINE EVENT OVERWRITE invoice_keeps_reversal_closings ON invoice
    WHEN $event = "UPDATE" AND $before.reversal_closings != NONE
        AND array::slice($after.reversal_closings ?? [], 0, array::len($before.reversal_closings)) != $before.reversal_closings
    THEN { THROW '{"code":"invoice.kept","field":"state"}' };
-- One of the eleven Incoterms 2020 codes, or none. Written to UBL DeliveryTerms.
DEFINE FIELD OVERWRITE incoterm ON invoice TYPE option<string>
    ASSERT $value = NONE OR $value IN [
        'EXW', 'FCA', 'CPT', 'CIP', 'DAP', 'DPU', 'DDP', 'FAS', 'FOB', 'CFR', 'CIF'
    ];
-- invoice, schema version 22 (spec 196): a draft opts in to the daily job.
-- `no` is the default. A row written before the field has none stored and
-- reads as no, so it stays a draft until somebody issues it. The day is
-- empty when the choice is no. Recurring months are not this field: the job
-- posts a draft once, on `post_on`.
DEFINE FIELD OVERWRITE auto_post ON invoice TYPE option<string> DEFAULT 'no'
    ASSERT $value = NONE OR $value IN ['no', 'at_date'];
DEFINE FIELD OVERWRITE post_on ON invoice TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])$');
-- Schema 41. Why the daily job left this draft: the refusal's code and its
-- parameters, for the screen to say. Written while it is a draft, and gone when
-- it is issued or its automatic posting is set again.
DEFINE FIELD OVERWRITE post_refused ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE post_refused_params ON invoice TYPE option<object> FLEXIBLE;
-- The customer as it was when the invoice was written (385), and kept: a
-- later change to the partner changes no invoice. An export invoice's buyer
-- is abroad (406).
DEFINE FIELD OVERWRITE customer_name ON invoice TYPE string;
DEFINE INDEX OVERWRITE invoice_number_search ON invoice FIELDS number
    FULLTEXT ANALYZER xlarge_search BM25;
DEFINE INDEX OVERWRITE invoice_customer_search ON invoice FIELDS customer_name
    FULLTEXT ANALYZER xlarge_search BM25;
DEFINE FIELD OVERWRITE customer_tax_number ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_tax_office ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_address ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_city ON invoice TYPE option<string>;
-- Schema 39: copied from the partner when it is issued, beside the rest.
DEFINE FIELD OVERWRITE customer_district ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_first_name ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_family_name ON invoice TYPE option<string>;
-- Schema 42. Everything else its file names, copied when it is issued: the
-- seller as the workspace's identity was that day, and the GLN of either. NONE
-- on an invoice issued before, whose file still reads them where they are.
DEFINE FIELD OVERWRITE seller_party ON invoice TYPE option<object> FLEXIBLE;
DEFINE FIELD OVERWRITE seller_gln ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_gln ON invoice TYPE option<string>;
-- How an export travels (UNECE Recommendation 19), for the customs file.
DEFINE FIELD OVERWRITE transport_mode ON invoice TYPE option<string>
    ASSERT $value = NONE OR $value IN ['1', '2', '3', '4', '5', '6', '7', '8'];
-- What an invoice to a customer abroad sold, stored at issue. Goods pass
-- customs and take the export profile; a service and an advance do not. None
-- at home, for a return, and on an invoice issued before schema 40, which was
-- an export whatever it sold.
DEFINE FIELD OVERWRITE sold_abroad ON invoice TYPE option<string>
    ASSERT $value = NONE OR $value IN ['goods', 'service', 'advance'];
-- Which rules its e-invoice file is written to, stored at issue. None on an
-- invoice issued before schema 39, whose file stays as it was.
DEFINE FIELD OVERWRITE file_rules ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE customer_country ON invoice TYPE string DEFAULT 'TR'
    ASSERT string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE customer_e_invoice ON invoice TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE cancelled_on ON invoice TYPE option<string>;
DEFINE FIELD OVERWRITE created_by ON invoice TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON invoice TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON invoice TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE invoice_partner ON invoice FIELDS partner, state;
DEFINE INDEX OVERWRITE invoice_sales_order ON invoice FIELDS sales_order, state;
DEFINE EVENT OVERWRITE invoice_moves_forward ON TABLE invoice
    WHEN $event = "UPDATE" AND $before.state != $after.state
    THEN {
        LET $allowed = { draft: ['issued'], issued: ['cancelled'], cancelled: [] };
        IF !($after.state IN ($allowed[$before.state] ?? [])) {
            THROW '{"code":"invoice.cannot_move","field":"state"}'
        };
        -- A price note reversed this invoice's revenue. Cancelling the
        -- invoice would reverse it again (spec 178).
        IF $after.state = 'cancelled' AND count(
            SELECT id FROM invoice_note WHERE invoice = $after.id) > 0 {
            THROW '{"code":"invoice.has_a_price_note","field":"state"}'
        };
    };
-- Issued, nothing but the state and the day it was cancelled moves (379, 381,
-- 384): not its number, its profile, its customer, its currency or rate, the
-- rate's kind, the city, the tax office or the e-invoice flag the file prints,
-- its days, its note, the cash-rounding plug stored at issue, its incoterm, or
-- the seller account copied at issue (written once, by the upgrade, on an
-- invoice issued before the copy).
-- Issuing itself still writes the plug: that update leaves draft, so this
-- event does not see it. A field added after an invoice was issued is given
-- its default once by the upgrade (`?? default` below), which is what that
-- invoice already meant.
DEFINE EVENT OVERWRITE invoice_is_frozen_once_issued ON TABLE invoice
    WHEN $event = "UPDATE" AND $before.state != 'draft'
         AND ($after.number != $before.number OR $after.profile != $before.profile
              OR $after.partner != $before.partner OR $after.currency != $before.currency
              OR $after.rate != $before.rate OR $after.rate_day != $before.rate_day
              OR $after.issued_on != $before.issued_on OR $after.due_on != $before.due_on
              OR $after.payment_days != $before.payment_days OR $after.note != $before.note
              OR $after.payment_term != $before.payment_term
              OR $after.payment_term_name != $before.payment_term_name
              OR $after.payment_discount_percent != $before.payment_discount_percent
              OR $after.payment_discount_days != $before.payment_discount_days
              OR $after.customer_name != $before.customer_name
              OR $after.customer_tax_number != $before.customer_tax_number
              OR $after.customer_tax_office != $before.customer_tax_office
              OR $after.customer_address != $before.customer_address
              OR $after.customer_city != $before.customer_city
              OR $after.customer_district != $before.customer_district
              OR $after.customer_first_name != $before.customer_first_name
              OR $after.customer_family_name != $before.customer_family_name
              OR $after.seller_party != $before.seller_party
              OR $after.seller_gln != $before.seller_gln
              OR $after.customer_gln != $before.customer_gln
              OR $after.transport_mode != $before.transport_mode
              OR $after.sold_abroad != $before.sold_abroad
              OR $after.file_rules != $before.file_rules
              OR $after.customer_country != $before.customer_country
              OR $after.customer_e_invoice != $before.customer_e_invoice
              OR $after.rate_kind != $before.rate_kind
              OR $after.places != $before.places OR $after.salesperson != $before.salesperson
              OR $after.registered_export != ($before.registered_export ?? false)
              OR $after.rounding != ($before.rounding ?? 0dec)
              OR $after.rounding_account != $before.rounding_account
              OR $after.base_net != $before.base_net OR $after.base_vat != $before.base_vat
              OR $after.base_owed != $before.base_owed
              OR $after.incoterm != $before.incoterm
              OR ($before.seller_account != NONE
                  AND $after.seller_account != $before.seller_account)
              OR $after.auto_post != ($before.auto_post ?? 'no')
              OR $after.post_on != $before.post_on
              OR ($before.state = 'cancelled' AND $after.cancelled_on != $before.cancelled_on))
    THEN { THROW '{"code":"invoice.frozen","field":"state"}' };
-- What an issued invoice must carry: a number and a profile, a rate for
-- another currency (405), a buyer abroad for an export (406), and an export
-- profile for goods sold abroad. A brought
-- invoice (spec 164) keeps the number it arrived with and no profile: it is
-- not an e-invoice of this product, and no series number is taken for it.
-- A row created past the draft is asked the same (schema version 32). A
-- backup is loaded with OPTION IMPORT, which runs no event.
DEFINE EVENT OVERWRITE invoice_is_whole_when_issued ON TABLE invoice
    WHEN ($event = "UPDATE" AND $after.state = 'issued' AND $before.state = 'draft')
         OR ($event = "CREATE" AND $after.state != 'draft')
    THEN {
        IF ($after.brought ?? false) = true {
            IF $after.number = NONE OR $after.issued_on = NONE OR $after.profile != NONE {
                THROW '{"code":"invoice.not_numbered"}'
            };
            IF $after.currency != $after.base_currency AND $after.rate = NONE {
                THROW '{"code":"invoice.needs_a_rate","field":"rate"}'
            };
        } ELSE {
            IF $after.number = NONE OR $after.profile = NONE OR $after.issued_on = NONE {
                THROW '{"code":"invoice.not_numbered"}'
            };
            IF $after.currency != $after.base_currency AND $after.rate = NONE {
                THROW '{"code":"invoice.needs_a_rate","field":"rate"}'
            };
            IF ($after.profile = 'export') != ($after.customer_country != 'TR'
                    AND ($after.sold_abroad ?? 'goods') = 'goods')
                OR ($after.sold_abroad != NONE AND $after.customer_country = 'TR') {
                THROW '{"code":"invoice.export_is_abroad","field":"profile"}'
            };
        };
    };
-- An invoice something was paid or returned against is not cancelled: the
-- payment or the return is voided first (spec 026). A payment given back
-- whole holds nothing and does not stand in the way.
DEFINE EVENT OVERWRITE invoice_settled_is_not_cancelled ON TABLE invoice
    WHEN $event = "UPDATE" AND $before.state = 'issued' AND $after.state = 'cancelled'
    THEN {
        IF count(SELECT id FROM invoice_payment WHERE invoice = $after.id AND voided_at = NONE AND held > 0dec) > 0
           OR count(SELECT id FROM invoice_return WHERE invoice = $after.id AND voided_at = NONE) > 0 {
            THROW '{"code":"invoice.has_payments","field":"state"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_only_a_draft_goes ON TABLE invoice
    WHEN $event = "DELETE" AND $before.state != 'draft'
    THEN { THROW '{"code":"invoice.kept","field":"state"}' };
DEFINE EVENT OVERWRITE invoice_version_moves ON TABLE invoice
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"invoice.stale","field":"version"}' };

-- What it charges, as it was written (390): words, a quantity in its unit, a
-- price, a discount and a VAT rate, numbered from one. An export line keeps
-- its exemption code and its customs code. Changed, added or taken off only
-- while the invoice is a draft (382, 383).
DEFINE TABLE OVERWRITE invoice_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_line TYPE record<invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON invoice_line TYPE int ASSERT $value >= 1;
-- invoice, schema version 24 (spec 203): the source line an order invoice
-- covers. Legacy rows stay empty and are matched conservatively at read time.
DEFINE FIELD OVERWRITE order_line ON invoice_line TYPE option<record<sales_order_line>> READONLY
    ASSERT $value = NONE OR (
        record::exists($value) AND $value.sales_order = $this.invoice.sales_order);
DEFINE FIELD OVERWRITE product ON invoice_line TYPE option<record<product>>;
DEFINE FIELD OVERWRITE description ON invoice_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
-- The totals above sum what a line comes to, so that is kept below 10^15 as
-- every stored number is. Divided first: the product itself could be too large.
DEFINE FIELD OVERWRITE qty ON invoice_line TYPE decimal
    ASSERT $value > 0dec
        AND ($value / 1000000dec) * (math::abs($this.unit_price ?? 0dec) / 1000000dec) < 1000dec;
DEFINE FIELD OVERWRITE unit ON invoice_line TYPE option<string>;
DEFINE FIELD OVERWRITE unit_price ON invoice_line TYPE decimal
    ASSERT ($value >= 0dec OR ($this.line_kind ?? 'product') = 'down_payment')
        AND ($this.qty / 1000000dec) * (math::abs($value) / 1000000dec) < 1000dec;
DEFINE FIELD OVERWRITE discount ON invoice_line TYPE decimal DEFAULT 0dec
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE vat_code ON invoice_line TYPE string;
DEFINE FIELD OVERWRITE vat_rate ON invoice_line TYPE decimal;
DEFINE FIELD OVERWRITE exemption_code ON invoice_line TYPE option<string>;
-- Schema 39: that exemption in the dated list's words, copied at issue.
DEFINE FIELD OVERWRITE exemption_reason ON invoice_line TYPE option<string>;
DEFINE FIELD OVERWRITE customs_code ON invoice_line TYPE option<string>;
-- A withholding code and the fraction of this line's VAT the customer
-- withholds, copied from the table when the line is written so a later edit
-- of the table does not move an issued invoice (spec 163). Both, or neither.
-- The table ships empty: a code is inserted only from a dated list.
DEFINE FIELD OVERWRITE withholding_code ON invoice_line TYPE option<string>;
DEFINE FIELD OVERWRITE withholding_fraction ON invoice_line TYPE option<decimal>
    ASSERT $value = NONE OR ($value > 0dec AND $value <= 1dec);
-- invoice, schema version 13 (spec 178, A3): the declaration line this tax
-- feeds. A label copied from the rate when the line is written, not a KDV-1
-- box. Those boxes are enterprise filing (spec 186). Empty is none.
DEFINE FIELD OVERWRITE declaration_tag ON invoice_line TYPE option<string>
    ASSERT $value = NONE OR (
        string::len(string::trim($value)) > 0 AND string::len($value) <= 40);
-- invoice, schema version 17 (spec 178): the formula copied from the rate.
-- Empty is a per cent tax. The amount is worked out when the invoice is read.
DEFINE FIELD OVERWRITE vat_formula ON invoice_line TYPE option<string>
    ASSERT $value = NONE OR (
        string::len(string::trim($value)) > 0 AND string::len($value) <= 500);
-- invoice, schema version 21 (spec 191): a down-payment line keeps the gross
-- that was paid. `signed_gross` is that gross, negative once it is deducted.
-- A product line leaves it empty and is still priced by `fn::money_line_gross`.
DEFINE FIELD OVERWRITE line_kind ON invoice_line TYPE string DEFAULT 'product'
    ASSERT $value IN ['product', 'down_payment'];
DEFINE FIELD OVERWRITE signed_gross ON invoice_line TYPE option<decimal>;
DEFINE FIELD OVERWRITE down_payment ON invoice_line TYPE option<record<invoice>>
    ASSERT $value = NONE OR record::exists($value);
-- invoice, schema version 24 (spec 200): the part of an order's loyalty
-- discount taken off this line, in the currency's whole minor units. A line
-- written without one has none, which is nought. It lowers the line's gross, so an
-- invoice of a discounted order comes to the order's discounted gross.
DEFINE FIELD OVERWRITE loyalty_discount ON invoice_line TYPE int DEFAULT 0
    ASSERT $value >= 0;
-- invoice, schema version 28: what the line came
-- to when its invoice was issued — the net, the VAT and the VAT the customer
-- withholds, each at the invoice's places, as the screen worked them out with
-- the tax policy, the rate's formula and the loyalty discount. The issue
-- writes them; an invoice issued before this version takes them once from the
-- upgrade's backfill. `owed`, `total`, the receivables book and a return read
-- them, so a later change of the policy, a rate or a product does not move an
-- issued invoice. Empty on a draft. Once written they are not changed.
DEFINE FIELD OVERWRITE issued_net ON invoice_line TYPE option<decimal>;
DEFINE FIELD OVERWRITE issued_vat ON invoice_line TYPE option<decimal>;
DEFINE FIELD OVERWRITE issued_withheld ON invoice_line TYPE option<decimal>;
DEFINE INDEX OVERWRITE invoice_line_of ON invoice_line FIELDS invoice, position UNIQUE;

-- Codes a line may name. Empty until a dated list is copied in. No screen
-- writes a row: a code typed from memory is the thing this table refuses.
DEFINE TABLE OVERWRITE invoice_withholding SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON invoice_withholding TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE name ON invoice_withholding TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE fraction ON invoice_withholding TYPE decimal
    ASSERT $value > 0dec AND $value <= 1dec;
DEFINE INDEX OVERWRITE invoice_withholding_code ON invoice_withholding FIELDS code UNIQUE;
DEFINE EVENT OVERWRITE invoice_line_of_a_return_is_the_purchase_s ON TABLE invoice_line
    WHEN (IF $event = "DELETE" THEN $before.invoice ELSE $after.invoice END).sealed = true
    THEN {
        -- Issuing an export may write why a line carries no VAT and its
        -- customs code; nothing else of a sealed line moves.
        IF $event != "UPDATE"
            OR $after.qty != $before.qty OR $after.unit_price != $before.unit_price
            OR $after.discount != $before.discount OR $after.vat_rate != $before.vat_rate
            OR ($after.loyalty_discount ?? 0) != ($before.loyalty_discount ?? 0)
            OR $after.vat_code != $before.vat_code OR $after.description != $before.description
            OR $after.product != $before.product OR $after.position != $before.position
            OR $after.withholding_code != $before.withholding_code
            OR $after.withholding_fraction != $before.withholding_fraction
            OR ($after.vat_formula ?? NONE) != ($before.vat_formula ?? NONE)
            OR (
                ($after.declaration_tag ?? NONE) != ($before.declaration_tag ?? NONE)
                AND NOT (
                    (
                        ($before.declaration_tag ?? NONE) = NONE
                        AND ($after.declaration_tag ?? NONE) != NONE
                    )
                    OR (
                        ($before.declaration_tag ?? NONE) != NONE
                        AND ($after.declaration_tag ?? NONE) != NONE
                        AND array::len((
                            SELECT id FROM tax_tag_pending
                            WHERE line = $after.id AND invoice = $after.invoice
                              AND company = ($after.invoice.company ?? company:the)
                              AND old_tag = $before.declaration_tag
                              AND new_tag = $after.declaration_tag
                              AND from_on <= ($after.invoice.issued_on ?? '')
                        )) > 0
                    )
                )
            ) {
            THROW '{"code":"invoice.return_from_the_purchase","field":"lines"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_line_only_on_a_draft ON TABLE invoice_line
    WHEN (IF $event = "DELETE" THEN $before.invoice ELSE $after.invoice END).state != 'draft'
    THEN {
        -- Filling an empty declaration tag, and nothing else, is one change
        -- an issued line accepts. The backfill does it once. Replacing a tag
        -- already stored is the other, and only while the rewrite authorizes this line
        -- and starts on or before this invoice's day (spec 196). Clearing
        -- the tag, or moving any other field, stays frozen.
        LET $untouched = $event = "UPDATE"
            AND $after.qty = $before.qty
            AND $after.unit_price = $before.unit_price
            AND $after.discount = $before.discount
            AND ($after.loyalty_discount ?? 0) = ($before.loyalty_discount ?? 0)
            AND $after.vat_rate = $before.vat_rate
            AND $after.vat_code = $before.vat_code
            AND $after.description = $before.description
            AND ($after.product ?? NONE) = ($before.product ?? NONE)
            AND $after.position = $before.position
            AND ($after.unit ?? NONE) = ($before.unit ?? NONE)
            AND ($after.exemption_code ?? NONE) = ($before.exemption_code ?? NONE)
            AND ($after.customs_code ?? NONE) = ($before.customs_code ?? NONE)
            AND ($after.withholding_code ?? NONE) = ($before.withholding_code ?? NONE)
            AND ($after.withholding_fraction ?? NONE) = ($before.withholding_fraction ?? NONE)
            AND ($after.vat_formula ?? NONE) = ($before.vat_formula ?? NONE)
            AND ($after.line_kind ?? 'product') = ($before.line_kind ?? 'product')
            AND ($after.signed_gross ?? NONE) = ($before.signed_gross ?? NONE)
            AND ($after.down_payment ?? NONE) = ($before.down_payment ?? NONE);
        -- What a line kept when it was issued is written once, all three
        -- together, and never moved (schema version 28).
        LET $figures_same = ($after.issued_net ?? NONE) = ($before.issued_net ?? NONE)
            AND ($after.issued_vat ?? NONE) = ($before.issued_vat ?? NONE)
            AND ($after.issued_withheld ?? NONE) = ($before.issued_withheld ?? NONE);
        LET $figures_kept = $untouched
            AND ($after.declaration_tag ?? NONE) = ($before.declaration_tag ?? NONE)
            AND $before.issued_net = NONE AND $before.issued_vat = NONE
            AND $before.issued_withheld = NONE
            AND $after.issued_net != NONE AND $after.issued_vat != NONE
            AND $after.issued_withheld != NONE;
        LET $filled = $untouched AND $figures_same
            AND ($before.declaration_tag ?? NONE) = NONE
            AND ($after.declaration_tag ?? NONE) != NONE;
        LET $pending = array::len((
            SELECT id FROM tax_tag_pending
            WHERE line = $after.id AND invoice = $after.invoice
              AND company = ($after.invoice.company ?? company:the)
              AND old_tag = $before.declaration_tag
              AND new_tag = $after.declaration_tag
              AND from_on <= ($after.invoice.issued_on ?? '')
        ));
        LET $rewritten = $untouched AND $figures_same
            AND ($before.declaration_tag ?? NONE) != NONE
            AND ($after.declaration_tag ?? NONE) != NONE
            AND ($before.declaration_tag ?? NONE) != ($after.declaration_tag ?? NONE)
            AND $pending > 0;
        -- A field added after the invoice was issued is given its default once
        -- by the upgrade, which is what the line already meant.
        LET $defaulted = $untouched AND $figures_same
            AND ($after.declaration_tag ?? NONE) = ($before.declaration_tag ?? NONE)
            AND ($before.line_kind = NONE OR $before.loyalty_discount = NONE);
        IF $filled != true AND $rewritten != true AND $defaulted != true
            AND $figures_kept != true {
            THROW '{"code":"invoice.frozen","field":"state"}'
        };
    };
-- The code is one the table holds, at that table's fraction, and never beside
-- an exemption. A direct write meets this too. The fraction is the line's own
-- copy: the check is that the copy matched the table on the day it was written.
DEFINE EVENT OVERWRITE invoice_line_withholding_is_known ON TABLE invoice_line
    WHEN $event != "DELETE"
    THEN {
        LET $code = $after.withholding_code ?? NONE;
        LET $fraction = $after.withholding_fraction ?? NONE;
        LET $exemption = $after.exemption_code ?? NONE;
        IF ($code = NONE AND $fraction != NONE) OR ($code != NONE AND $fraction = NONE) {
            THROW '{"code":"invoice.withholding_needs_both","field":"withholdingCode"}'
        };
        IF $code != NONE AND $exemption != NONE {
            THROW '{"code":"invoice.withholding_and_exemption","field":"withholdingCode"}'
        };
        IF $code != NONE {
            LET $known = (SELECT fraction FROM invoice_withholding WHERE code = $code);
            IF array::len($known) != 1 OR $known[0].fraction != $fraction {
                THROW '{"code":"invoice.unknown_withholding","field":"withholdingCode","params":{"code": "'
                    + fn::json_text($code) + '"}}'
            };
        };
    };

-- One invoice drafted from a sales order: its id is the order's (391).
DEFINE TABLE OVERWRITE invoice_of_order SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_of_order TYPE record<invoice> READONLY;

-- ─────────────────────────── payments ───────────────────────────
--
-- Money received against one issued invoice, in its currency, never more than
-- is still open. A mistake is voided, with a reason, and the row stays. Money
-- given back is a row of `invoice_refund` and never touches this one: a full
-- refund too, which is not a void (schema version 36).
DEFINE TABLE OVERWRITE invoice_payment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_payment TYPE record<invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE paid_on ON invoice_payment TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE amount ON invoice_payment TYPE decimal ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE method ON invoice_payment TYPE string READONLY
    ASSERT $value IN ['cash', 'transfer', 'card', 'cheque', 'other'];
DEFINE FIELD OVERWRITE reference ON invoice_payment TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON invoice_payment TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON invoice_payment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE voided_at ON invoice_payment TYPE option<datetime>;
DEFINE FIELD OVERWRITE voided_by ON invoice_payment TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE void_reason ON invoice_payment TYPE option<string>;
DEFINE FIELD OVERWRITE version ON invoice_payment TYPE int DEFAULT 1;
-- In the workspace's own currency, in whole minor units, worked out when the
-- payment was recorded (schema version 35): what it took off the receivable,
-- its share of what the invoice put there, so the payment that settles the
-- last cent takes the last kurus; what arrived, that share and what the rate
-- of the payment day makes on the amount against the invoice's rate; and that
-- rate. The posting run reads them; what arrived less what was taken is the
-- exchange difference, none when the two rates are equal. Migration freezes both
-- conversions on older payments at their remaining amount.
DEFINE FIELD OVERWRITE base_settled ON invoice_payment TYPE option<int>;
DEFINE FIELD OVERWRITE base_cash ON invoice_payment TYPE option<int>;
DEFINE FIELD OVERWRITE cash_rate ON invoice_payment TYPE option<decimal>;
-- What was given back of it, and what it still holds: worked out from its
-- refunds each time it is read, never stored (schema version 36). A void holds nothing.
DEFINE FIELD OVERWRITE refunded ON invoice_payment TYPE decimal COMPUTED {
    LET $payment = $this.id;
    RETURN <decimal> math::sum(SELECT VALUE amount FROM invoice_refund WHERE payment = $payment);
};
DEFINE FIELD OVERWRITE held ON invoice_payment TYPE decimal COMPUTED {
    LET $payment = $this.id;
    IF $this.voided_at != NONE { RETURN 0dec; };
    RETURN $this.amount
        - <decimal> math::sum(SELECT VALUE amount FROM invoice_refund WHERE payment = $payment);
};
DEFINE INDEX OVERWRITE invoice_payment_of ON invoice_payment FIELDS invoice;
DEFINE FIELD OVERWRITE reviewed_advance ON invoice_payment TYPE option<record<invoice_down_payment>> READONLY;
DEFINE INDEX OVERWRITE invoice_reviewed_advance ON invoice_payment FIELDS reviewed_advance UNIQUE;
DEFINE EVENT OVERWRITE invoice_payment_within_what_is_open ON TABLE invoice_payment
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.state != 'issued' {
            THROW '{"code":"invoice.not_issued","field":"invoice"}'
        };
        IF ($after.invoice.kind ?? 'sale') = 'return' {
            THROW '{"code":"invoice.return_is_not_a_receivable","field":"invoice"}'
        };
        IF $after.reviewed_advance != NONE {
            IF $after.invoice.kind != 'down_payment'
                OR $after.reviewed_advance.invoice != $after.invoice
                OR $after.reviewed_advance.order != $after.invoice.sales_order
                OR $after.amount * math::pow(10, $after.invoice.places) > $after.reviewed_advance.gross_minor {
                THROW '{"code":"invoice.pays_more_than_open","field":"amount"}'
            }
        } ELSE IF $after.invoice.owed < 0dec {
            THROW '{"code":"invoice.pays_more_than_open","field":"amount"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_payment_is_kept ON TABLE invoice_payment
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"invoice.payment_kept"}' };
DEFINE EVENT OVERWRITE invoice_payment_is_only_voided ON TABLE invoice_payment
    -- The upgrade may fill missing conversions once, even on a voided row.
    WHEN $event = "UPDATE" AND !(
        $before.base_settled = NONE AND $before.base_cash = NONE AND $before.cash_rate = NONE
        AND $after.base_settled != NONE AND $after.base_cash != NONE
        AND $after.amount = $before.amount AND $after.version = $before.version
        AND $after.voided_at = $before.voided_at AND $after.voided_by = $before.voided_by
        AND $after.void_reason = $before.void_reason)
    THEN {
        IF $after.version != $before.version + 1 {
            THROW '{"code":"invoice.stale","field":"version"}'
        };
        IF $before.voided_at != NONE {
            THROW '{"code":"invoice.already_voided","field":"voidReason"}'
        };
        -- A void keeps the amount and what the payment took and brought.
        -- Money given back is a refund, never a lower amount here.
        IF $after.amount != $before.amount
           OR $after.base_settled != $before.base_settled
           OR $after.base_cash != $before.base_cash
           OR $after.cash_rate != $before.cash_rate {
            THROW '{"code":"invoice.payment_kept","field":"amount"}'
        };
        IF $after.voided_at = NONE OR $after.voided_by = NONE
           OR string::len(string::trim($after.void_reason ?? '')) = 0 {
            THROW '{"code":"invoice.void_needs_a_reason","field":"voidReason"}'
        };
        IF array::len(SELECT VALUE id FROM invoice_refund WHERE payment = $after.id) > 0 {
            THROW '{"code":"invoice.payment_has_refunds","field":"id"}'
        };
    };

-- ─────────────────────────── refunds ───────────────────────────
--
-- Money given back of one payment (schema version 36), in the invoice's
-- currency: a document of its own, on the day it was recorded, never more
-- than the payment still holds. In the workspace's own currency, in whole
-- minor units, worked out when it was recorded: what it puts back on the
-- receivable (`base_settled`), what left the account (`base_cash`), and the
-- rate of that day; none in the workspace's own currency. The posting run
-- reads them. Never changed and never deleted. Refunds an older build
-- recorded have no row: they lowered the payment itself.
DEFINE TABLE OVERWRITE invoice_refund SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE payment ON invoice_refund TYPE record<invoice_payment> READONLY
    ASSERT record::exists($value);
-- The payment's invoice, kept so an invoice's refunds are found by it and a
-- row's company is one link away, as a payment's is.
DEFINE FIELD OVERWRITE invoice ON invoice_refund TYPE record<invoice> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE amount ON invoice_refund TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE refunded_on ON invoice_refund TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE base_settled ON invoice_refund TYPE int READONLY;
DEFINE FIELD OVERWRITE base_cash ON invoice_refund TYPE int READONLY;
DEFINE FIELD OVERWRITE cash_rate ON invoice_refund TYPE option<decimal> READONLY;
DEFINE FIELD OVERWRITE created_by ON invoice_refund TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON invoice_refund TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE invoice_refund_of ON invoice_refund FIELDS invoice;
DEFINE INDEX OVERWRITE invoice_refund_payment ON invoice_refund FIELDS payment;
DEFINE EVENT OVERWRITE invoice_refund_within_what_is_held ON TABLE invoice_refund
    WHEN $event = "CREATE"
    THEN {
        IF $after.payment.invoice != $after.invoice {
            THROW '{"code":"invoice.no_such_payment","field":"payment"}'
        };
        IF $after.payment.voided_at != NONE {
            THROW '{"code":"invoice.already_voided","field":"payment"}'
        };
        IF $after.payment.held < 0dec {
            THROW '{"code":"invoice.refund_more_than_payment","field":"amount"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_refund_is_kept ON TABLE invoice_refund
    WHEN $event != "CREATE"
    THEN { THROW '{"code":"invoice.refund_kept"}' };

-- ─────────────────────────── returns ───────────────────────────
--
-- Goods a customer returned against one issued invoice, with the document
-- that carries it (the yerly-tech session, 2026-10-02): the customer's own
-- return invoice, its number and day recorded as an incoming document, once
-- per customer; or, for a customer who issues none, an expense voucher or a
-- return form numbered from the workspace's own series. Its lines are added
-- while it stands and never changed; a mistake is voided, with a reason.
DEFINE TABLE OVERWRITE invoice_return SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_return TYPE record<invoice> READONLY
    ASSERT record::exists($value);
-- The invoice's customer, kept so one customer's number is recorded once.
DEFINE FIELD OVERWRITE partner ON invoice_return TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE kind ON invoice_return TYPE string READONLY
    ASSERT $value IN ['return_invoice', 'expense_voucher', 'return_form'];
DEFINE FIELD OVERWRITE number ON invoice_return TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE document_on ON invoice_return TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON invoice_return TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE created_by ON invoice_return TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON invoice_return TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE voided_at ON invoice_return TYPE option<datetime>;
DEFINE FIELD OVERWRITE voided_by ON invoice_return TYPE option<record<app_user>>;
DEFINE FIELD OVERWRITE void_reason ON invoice_return TYPE option<string>;
DEFINE FIELD OVERWRITE version ON invoice_return TYPE int DEFAULT 1;
-- In the workspace's own currency, in whole minor units, worked out again as
-- each line is added (schema version 35): what the return takes off the
-- receivable, its share of what the invoice put there, and its VAT and
-- withholding, each converted on its own. A return an older build recorded
-- has none and is posted as before.
DEFINE FIELD OVERWRITE base_settled ON invoice_return TYPE option<int>;
DEFINE FIELD OVERWRITE base_vat ON invoice_return TYPE option<int>;
DEFINE FIELD OVERWRITE base_withheld ON invoice_return TYPE option<int>;
DEFINE INDEX OVERWRITE invoice_return_of ON invoice_return FIELDS invoice;
DEFINE INDEX OVERWRITE invoice_return_number ON invoice_return FIELDS partner, kind, number;
DEFINE EVENT OVERWRITE invoice_return_is_recorded_once ON TABLE invoice_return
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.state != 'issued' {
            THROW '{"code":"invoice.not_issued","field":"invoice"}'
        };
        IF ($after.invoice.kind ?? 'sale') = 'return' {
            THROW '{"code":"invoice.return_is_not_a_receivable","field":"invoice"}'
        };
        IF count(SELECT id FROM invoice_return
                 WHERE partner = $after.partner AND kind = $after.kind AND number = $after.number
                   AND voided_at = NONE) > 1 {
            THROW '{"code":"invoice.return_recorded","field":"documentNumber"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_return_is_kept ON TABLE invoice_return
    WHEN $event = "DELETE"
    THEN { THROW '{"code":"invoice.return_kept"}' };
-- A return is voided, or, standing, has what it comes to in the workspace's
-- currency worked out again as a line is added: nothing else moves, and that
-- leaves its version where it was.
DEFINE EVENT OVERWRITE invoice_return_is_only_voided ON TABLE invoice_return
    WHEN $event = "UPDATE"
    THEN {
        IF $after.voided_at = NONE AND $before.voided_at = NONE {
            IF $after.version != $before.version OR $after.voided_by != NONE
               OR $after.void_reason != NONE {
                THROW '{"code":"invoice.return_kept"}'
            };
        } ELSE {
            IF $after.version != $before.version + 1 {
                THROW '{"code":"invoice.stale","field":"version"}'
            };
            IF $before.voided_at != NONE {
                THROW '{"code":"invoice.already_voided","field":"voidReason"}'
            };
            IF $after.voided_by = NONE
               OR string::len(string::trim($after.void_reason ?? '')) = 0 {
                THROW '{"code":"invoice.void_needs_a_reason","field":"voidReason"}'
            };
            IF $after.base_settled != $before.base_settled OR $after.base_vat != $before.base_vat
               OR $after.base_withheld != $before.base_withheld {
                THROW '{"code":"invoice.return_kept"}'
            };
            -- A later reversal used this row's amounts. Older rows predate
            -- version stamps, so compare their document creation times.
            LET $parts = SELECT line, allocation_version FROM invoice_return_line
                WHERE document = $before.id;
            FOR $part IN $parts {
                LET $later_returns = SELECT VALUE id FROM invoice_return_line
                    WHERE line = $part.line AND document != $before.id AND document.voided_at = NONE
                      AND ((allocation_version ?? -1) > ($part.allocation_version ?? -1)
                        OR (allocation_version = NONE AND $part.allocation_version = NONE
                            AND document.created_at > $before.created_at)) LIMIT 1;
                LET $later_credits = SELECT VALUE id FROM invoice_note_line
                    WHERE line = $part.line AND document.direction = 'credit'
                      AND ((allocation_version ?? -1) > ($part.allocation_version ?? -1)
                        OR (allocation_version = NONE AND $part.allocation_version = NONE
                            AND document.created_at > $before.created_at)) LIMIT 1;
                IF array::len($later_returns) > 0 OR array::len($later_credits) > 0 {
                    THROW '{"code":"invoice.return_has_later_reversal","field":"id"}'
                };
            };
        };
    };

-- What came back, one invoice line at a time: never more of a line than was
-- invoiced, less what came back already on returns that stand.
DEFINE TABLE OVERWRITE invoice_return_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON invoice_return_line TYPE record<invoice_return> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE invoice ON invoice_return_line TYPE record<invoice> READONLY;
DEFINE FIELD OVERWRITE line ON invoice_return_line TYPE record<invoice_line> READONLY
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE allocation_version ON invoice_return_line TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE qty ON invoice_return_line TYPE decimal READONLY ASSERT $value > 0dec;
DEFINE FIELD OVERWRITE net ON invoice_return_line TYPE option<decimal> READONLY
    ASSERT $value = NONE OR ($value >= 0dec AND $value < 1000000000000000dec);
DEFINE FIELD OVERWRITE vat ON invoice_return_line TYPE option<decimal> READONLY
    ASSERT $value = NONE OR ($value >= 0dec AND $value < 1000000000000000dec);
DEFINE FIELD OVERWRITE withheld ON invoice_return_line TYPE option<decimal> READONLY
    ASSERT $value = NONE OR ($value >= 0dec AND $value < 1000000000000000dec);
DEFINE INDEX OVERWRITE invoice_return_line_of ON invoice_return_line FIELDS document, line UNIQUE;
DEFINE INDEX OVERWRITE invoice_return_line_on ON invoice_return_line FIELDS invoice;
DEFINE EVENT OVERWRITE invoice_return_line_never_more_than_invoiced ON TABLE invoice_return_line
    WHEN $event = "CREATE"
    THEN {
        IF $after.document.voided_at != NONE {
            THROW '{"code":"invoice.already_voided","field":"document"}'
        };
        IF $after.line.invoice != $after.document.invoice OR $after.invoice != $after.document.invoice {
            THROW '{"code":"invoice.not_this_invoice_s_line","field":"position"}'
        };
        IF <decimal> math::sum(SELECT VALUE qty FROM invoice_return_line
                               WHERE line = $after.line AND document.voided_at = NONE)
           > $after.line.qty {
            THROW '{"code":"invoice.returns_more_than_invoiced","field":"qty"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_return_line_is_kept ON TABLE invoice_return_line
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"invoice.return_kept"}' };

-- A return invoice names the invoice it undoes, keeps the supplier and the
-- currency it was written for and its lines sealed, and is never thrown away:
-- the purchase return points at it (spec 025).
DEFINE EVENT OVERWRITE invoice_return_is_the_purchase_s ON TABLE invoice
    WHEN (IF $event = "DELETE" THEN $before.kind ELSE $after.kind END) = 'return'
    THEN {
        IF $event = "DELETE" {
            THROW '{"code":"invoice.return_from_the_purchase","field":"state"}'
        };
        IF $after.refers_to_number = NONE OR $after.refers_to_date = NONE {
            THROW '{"code":"invoice.return_names_an_invoice","field":"refersToNumber"}'
        };
        IF $event = "UPDATE" AND ($after.partner != $before.partner
                                  OR $after.currency != $before.currency
                                  OR ($before.sealed AND !$after.sealed)) {
            THROW '{"code":"invoice.return_from_the_purchase","field":"partner"}'
        };
    };

-- ─────────────────────────── price notes ───────────────────────────
--
-- A price note linked to an issued sale (spec 178): a credit, which lowers
-- the amount, or a debit, which raises it (a price difference, late
-- interest). Its lines are amounts — a net, plus VAT at the original line's
-- rate — and never a quantity, so stock does not move and this is not a
-- goods return. A credit note's gross may not pass the original invoice's
-- line total less earlier credit notes. A debit does not raise that cap.
-- Nothing on a note changes and it is never deleted: there is no void.
-- Posting a credit reverses the revenue and the output VAT; posting a debit
-- adds them. The open balance moves by the same amount.
DEFINE TABLE OVERWRITE invoice_note SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_note TYPE record<invoice>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE partner ON invoice_note TYPE record<partner>
    ASSERT record::exists($value);
-- `credit` lowers the invoice; `debit` raises it. Nothing else is a note.
DEFINE FIELD OVERWRITE direction ON invoice_note TYPE string
    ASSERT $value IN ['credit', 'debit'];
DEFINE FIELD OVERWRITE number ON invoice_note TYPE string
    ASSERT string::matches($value, '^[A-Z0-9]{3}[0-9]{4}[0-9]{9}$');
-- The note takes the next number of its invoice's company. A row from
-- before this field has none stored. This migration does not rewrite one:
-- a note is never changed.
DEFINE FIELD OVERWRITE company ON invoice_note TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the')
    READONLY;
DEFINE FIELD OVERWRITE profile ON invoice_note TYPE string
    ASSERT $value IN ['efatura', 'ticari', 'kamu', 'earsiv', 'export'];
DEFINE FIELD OVERWRITE issued_on ON invoice_note TYPE string
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE note ON invoice_note TYPE option<string>;
-- A debit note may name the credit note it answers (spec 196). Absent on a
-- credit, and on a debit about the sale itself. Schema version 22.
DEFINE FIELD OVERWRITE origin_note ON invoice_note TYPE option<record<invoice_note>>;
DEFINE FIELD OVERWRITE created_by ON invoice_note TYPE record<app_user>;
DEFINE FIELD OVERWRITE created_at ON invoice_note TYPE datetime DEFAULT time::now();
-- In the workspace's own currency, in whole minor units, at the invoice's
-- rate, worked out when the note was issued (schema version 35): a credit
-- note's share of what the invoice put on the receivable, so the note that
-- settles the last cent takes the last kurus; a debit note's gross; and the
-- VAT of either, converted on its own. A note an older build issued has none
-- and is posted as before.
DEFINE FIELD OVERWRITE base_settled ON invoice_note TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE base_gross ON invoice_note TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE base_vat ON invoice_note TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE base_withheld ON invoice_note TYPE option<int> READONLY;
-- Schema 39: the customer's district and a person's two names when the note
-- was issued, and which rules its file is written to. A note from before has
-- none, and its file stays as it was.
DEFINE FIELD OVERWRITE customer_district ON invoice_note TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE customer_first_name ON invoice_note TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE customer_family_name ON invoice_note TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE file_rules ON invoice_note TYPE option<string> READONLY;
-- Schema 42: the rest of the customer's address and number, so that the note
-- names one whole address, and the seller as it was. NONE on a note from
-- before, which reads them from its invoice and from the identity.
DEFINE FIELD OVERWRITE customer_address ON invoice_note TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE customer_city ON invoice_note TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE customer_tax_number ON invoice_note TYPE option<string> READONLY;
DEFINE FIELD OVERWRITE seller_party ON invoice_note TYPE option<object> FLEXIBLE READONLY;
-- One number is one note of one company, from that company's invoice series.
DEFINE INDEX OVERWRITE invoice_note_number ON invoice_note FIELDS company, number UNIQUE;
DEFINE INDEX OVERWRITE invoice_note_of ON invoice_note FIELDS invoice;
DEFINE EVENT OVERWRITE invoice_note_on_an_issued_sale ON TABLE invoice_note
    WHEN $event = "CREATE"
    THEN {
        IF $after.invoice.state != 'issued' OR $after.invoice.number = NONE {
            THROW '{"code":"invoice.not_issued","field":"invoice"}'
        };
        IF $after.invoice.kind != 'sale' {
            THROW '{"code":"invoice.note_on_a_sale","field":"invoice"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_note_debit_names_a_credit ON TABLE invoice_note
    WHEN $event = "CREATE" AND $after.direction = 'debit' AND $after.origin_note != NONE
    THEN {
        IF $after.origin_note.direction != 'credit'
           OR $after.origin_note.invoice != $after.invoice {
            THROW '{"code":"invoice.debit_needs_a_credit","field":"creditNote"}'
        };
    };
DEFINE EVENT OVERWRITE invoice_note_is_kept ON TABLE invoice_note
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"invoice.note_kept"}' };

-- One amount against one original line. No quantity column: a quantity here
-- would be a goods return, and that is `invoice_return_line`.
DEFINE TABLE OVERWRITE invoice_note_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE document ON invoice_note_line TYPE record<invoice_note>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE invoice ON invoice_note_line TYPE record<invoice>;
DEFINE FIELD OVERWRITE line ON invoice_note_line TYPE record<invoice_line>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE allocation_version ON invoice_note_line TYPE option<int> READONLY;
DEFINE FIELD OVERWRITE net ON invoice_note_line TYPE decimal ASSERT $value > 0dec;
-- NONE on notes issued before version 43. The code and fraction live on
-- the immutable invoice line. Only new notes carry them.
DEFINE FIELD OVERWRITE withheld ON invoice_note_line TYPE option<decimal>
    ASSERT $value = NONE OR ($value >= 0dec AND $value < 1000000000000000dec) READONLY;
DEFINE FIELD OVERWRITE vat ON invoice_note_line TYPE option<decimal> READONLY
    ASSERT $value = NONE OR ($value >= 0dec AND $value < 1000000000000000dec);
DEFINE INDEX OVERWRITE invoice_note_line_of ON invoice_note_line FIELDS document, line UNIQUE;
DEFINE INDEX OVERWRITE invoice_note_line_on ON invoice_note_line FIELDS invoice;
DEFINE EVENT OVERWRITE invoice_note_line_within_the_invoice ON TABLE invoice_note_line
    WHEN $event = "CREATE"
    THEN {
        IF $after.line.invoice != $after.invoice OR $after.invoice != $after.document.invoice {
            THROW '{"code":"invoice.no_such_line","field":"line"}'
        };
        -- Keep the cash-rounding limit as well as the line's remaining net.
        IF $after.document.direction = 'credit' {
            LET $invoice = $after.invoice;
            LET $places = $invoice.places ?? 2;
            -- The same legacy rows as `invoice.total` must not reach these sums.
            LET $unsafe_lines = SELECT id FROM invoice_line WHERE invoice = $invoice AND (
                qty >= 1000000000000000dec OR qty <= -1000000000000000dec
                OR unit_price >= 1000000000000000dec OR unit_price <= -1000000000000000dec
                OR (signed_gross ?? 0dec) >= 1000000000000000dec OR (signed_gross ?? 0dec) <= -1000000000000000dec
                OR discount >= 1000000000000000dec OR discount <= -1000000000000000dec
                OR vat_rate >= 1000000000000000dec OR vat_rate <= -1000000000000000dec
                OR (withholding_fraction ?? 0dec) >= 1000000000000000dec
                OR (withholding_fraction ?? 0dec) <= -1000000000000000dec
                OR (qty / 1000000dec) * (unit_price / 1000000dec) >= 1000dec
                OR (qty / 1000000dec) * (unit_price / 1000000dec) <= -1000dec);
            LET $unsafe_notes = SELECT id FROM invoice_note_line WHERE invoice = $invoice
                AND (net >= 1000000000000000dec OR net <= -1000000000000000dec);
            IF array::len($unsafe_lines) > 0 OR array::len($unsafe_notes) > 0
                OR ($invoice.rounding ?? 0dec) >= 1000000000000000dec
                OR ($invoice.rounding ?? 0dec) <= -1000000000000000dec {
                THROW '{"code":"invoice.amount_too_large","field":"total"}'
            };
            LET $policy = (SELECT price_included, rounding FROM type::record('invoice_tax_policy', 'workspace'));
            LET $included = IF array::len($policy) = 0 THEN false ELSE ($policy[0].price_included ?? false) = true END;
            LET $on_total = IF array::len($policy) = 0 THEN false ELSE ($policy[0].rounding ?? 'line') = 'total' END;
            LET $down_rows = SELECT VALUE signed_gross ?? 0dec FROM invoice_line
                WHERE invoice = $invoice AND (line_kind ?? 'product') = 'down_payment';
            LET $down = IF array::len($down_rows) = 0 THEN 0dec ELSE <decimal> math::sum($down_rows) END;
            LET $lines = IF $included = false AND $on_total = false THEN
                <decimal> math::sum(
                    SELECT VALUE IF (line_kind ?? 'product') = 'down_payment' THEN (signed_gross ?? 0dec)
                        ELSE fn::money_line_gross(qty, unit_price, discount, vat_rate, $places) END
                    FROM invoice_line WHERE invoice = $invoice)
            ELSE IF $on_total = false THEN
                $down + <decimal> math::sum(SELECT VALUE fn::money_half_up(
                    qty * unit_price * ((100dec - discount) / 100dec), $places)
                    FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment')
            ELSE IF $included = false THEN
                $down
                + fn::money_half_up(<decimal> math::sum(SELECT VALUE
                    qty * unit_price * ((100dec - discount) / 100dec)
                    FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
                + fn::money_half_up(<decimal> math::sum(SELECT VALUE
                    qty * unit_price * ((100dec - discount) / 100dec) * vat_rate / 100dec
                    FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
            ELSE
                $down
                + fn::money_half_up(<decimal> math::sum(SELECT VALUE
                    IF vat_rate = 0dec THEN qty * unit_price * ((100dec - discount) / 100dec)
                    ELSE qty * unit_price * ((100dec - discount) / 100dec) / (1dec + vat_rate / 100dec) END
                    FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
                + fn::money_half_up(<decimal> math::sum(SELECT VALUE
                    IF vat_rate = 0dec THEN 0dec
                    ELSE qty * unit_price * ((100dec - discount) / 100dec)
                        - qty * unit_price * ((100dec - discount) / 100dec) / (1dec + vat_rate / 100dec) END
                    FROM invoice_line WHERE invoice = $invoice AND (line_kind ?? 'product') != 'down_payment'), $places)
            END;
            -- Lines that kept what they came to (schema version 28) are the
            -- screen's gross, loyalty discount and formula tax included.
            LET $unkept = SELECT VALUE id FROM invoice_line WHERE invoice = $invoice
                AND (issued_net = NONE OR issued_vat = NONE OR issued_withheld = NONE);
            LET $kept_gross = <decimal> math::sum(SELECT VALUE issued_net + issued_vat
                FROM invoice_line
                WHERE invoice = $invoice AND issued_net != NONE AND issued_vat != NONE);
            LET $gross = IF array::len($unkept) = 0 AND $invoice.state != 'draft' THEN $kept_gross
                ELSE $lines END + ($invoice.rounding ?? 0dec);
            LET $credited = <decimal> math::sum(
                SELECT VALUE IF vat != NONE THEN net + vat
                    ELSE IF (line.vat_formula ?? '') != '' AND line.issued_net != NONE
                        AND line.issued_vat != NONE AND line.issued_net != 0dec THEN
                        fn::money_half_up(net, $places)
                        + fn::money_half_up(net * (line.issued_vat / line.issued_net), $places)
                    ELSE fn::money_line_gross(1dec, net, 0dec, line.vat_rate, $places) END
                FROM invoice_note_line
                WHERE invoice = $after.invoice AND document.direction = 'credit');
            -- The differences those notes closed count with them. VAT past
            -- the invoice's own does not: the document that ends its line
            -- gives it back.
            LET $closings = ($invoice.reversal_closings ?? [])[WHERE string::starts_with(document, 'note:')];
            LET $unit = [1dec, 10dec, 100dec, 1000dec, 10000dec][$places] ?? 100dec;
            LET $closed = <decimal> (math::sum($closings.net) + math::sum($closings.vat)) / $unit;
            LET $past = IF array::len($unkept) = 0 AND $invoice.state != 'draft' THEN
                $credited - <decimal> math::sum(SELECT VALUE fn::money_half_up(net, $places)
                    FROM invoice_note_line
                    WHERE invoice = $after.invoice AND document.direction = 'credit')
                + <decimal> math::sum($closings.vat) / $unit
                - <decimal> math::sum(SELECT VALUE issued_vat FROM invoice_line WHERE invoice = $invoice)
            ELSE 0dec END;
            IF $credited + $closed - math::max([$past, 0dec]) > $gross {
                THROW '{"code":"invoice.credit_exceeds_invoice","field":"net"}'
            };
            -- The action also checks older invoices without frozen line amounts.
            IF $after.line.issued_net != NONE {
                LET $price_net = <decimal> math::sum(SELECT VALUE net FROM invoice_note_line
                    WHERE line = $after.line AND document.direction = 'credit');
                LET $returned_net = <decimal> math::sum(SELECT VALUE
                    net ?? fn::money_half_up(line.issued_net * (qty / line.qty), $places)
                    FROM invoice_return_line WHERE line = $after.line AND document.voided_at = NONE);
                IF $price_net + $returned_net > $after.line.issued_net {
                    THROW '{"code":"invoice.credit_exceeds_line","field":"net"}'
                };
            };
        };
    };
DEFINE EVENT OVERWRITE invoice_note_line_is_kept ON TABLE invoice_note_line
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"invoice.note_kept"}' };

-- Cash rounding (spec 178), one row (`invoice_rounding:current`). Off until
-- a manager turns it on and names an account. The step is one of 0.01, 0.05,
-- 0.10, 0.50 and 1.00, in the invoice's own currency (a foreign invoice is
-- rounded by the same step in that currency, not converted to lira first).
DEFINE TABLE OVERWRITE invoice_rounding SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE enabled ON invoice_rounding TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE step ON invoice_rounding TYPE string DEFAULT '0.01'
    ASSERT $value IN ['0.01', '0.05', '0.10', '0.50', '1.00'];
DEFINE FIELD OVERWRITE account ON invoice_rounding TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE EVENT OVERWRITE invoice_rounding_needs_an_account ON TABLE invoice_rounding
    WHEN $event = "CREATE" OR $event = "UPDATE"
    THEN {
        IF $after.enabled = true AND ($after.account = NONE OR $after.account = '') {
            THROW '{"code":"invoice.rounding_needs_an_account","field":"account"}'
        };
    };

-- A mark that an issued invoice was handed to the outbox (spec 178): when,
-- and to which address. The address is the customer's e-mail as it was.
-- Erasing the customer clears it. The mail itself is the platform's outbox.
DEFINE TABLE OVERWRITE invoice_sent SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_sent TYPE record<invoice> READONLY;
DEFINE FIELD OVERWRITE partner ON invoice_sent TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE address ON invoice_sent TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE FIELD OVERWRITE sent_at ON invoice_sent TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE mail ON invoice_sent TYPE string READONLY;
DEFINE INDEX OVERWRITE invoice_sent_once ON invoice_sent FIELDS invoice, address UNIQUE;

-- The letter a product sends once, when an invoice that names it is issued
-- (spec 178, A29). One letter per product. The words are the workspace's.
DEFINE TABLE OVERWRITE invoice_product_letter SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON invoice_product_letter TYPE record<product> ASSERT record::exists($value);
DEFINE FIELD OVERWRITE subject ON invoice_product_letter TYPE string VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON invoice_product_letter TYPE string VALUE string::trim($value)
    ASSERT string::len($value) > 0 AND string::len($value) <= 4000;
DEFINE INDEX OVERWRITE invoice_product_letter_once ON invoice_product_letter FIELDS product UNIQUE;

-- A mark that the letter went out for this product on this invoice. A second
-- issue path finds the mark and does not queue the letter again. The address
-- is the customer's e-mail as it was. Erasing the customer clears it.
DEFINE TABLE OVERWRITE invoice_product_sent SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_product_sent TYPE record<invoice> READONLY;
DEFINE FIELD OVERWRITE product ON invoice_product_sent TYPE record<product> READONLY;
DEFINE FIELD OVERWRITE partner ON invoice_product_sent TYPE record<partner> READONLY;
DEFINE FIELD OVERWRITE address ON invoice_product_sent TYPE option<string>
    ASSERT $value = NONE OR string::is_email($value);
DEFINE FIELD OVERWRITE sent_at ON invoice_product_sent TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE mail ON invoice_product_sent TYPE string READONLY;
DEFINE INDEX OVERWRITE invoice_product_sent_once ON invoice_product_sent FIELDS invoice, product UNIQUE;

-- ───────────────────────── fiscal positions ─────────────────────────
--
-- Which taxes and which accounts a partner takes (spec 178). A partner that
-- names one uses that. Otherwise a position for the partner's country, and
-- otherwise the export position when the country is not TR. The export
-- position is sown by the module. A position is archived, never deleted.
DEFINE TABLE OVERWRITE fiscal_position SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON fiscal_position TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
-- A country this position applies to on its own. Not together with abroad.
DEFINE FIELD OVERWRITE country ON fiscal_position TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE abroad ON fiscal_position TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE exemption_code ON fiscal_position TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}$');
DEFINE FIELD OVERWRITE archived ON fiscal_position TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON fiscal_position TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE fiscal_position_version_moves ON TABLE fiscal_position
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"invoice.stale","field":"version"}' };
DEFINE EVENT OVERWRITE fiscal_position_one_way ON TABLE fiscal_position
    WHEN $event != "DELETE" AND $after.abroad = true AND ($after.country ?? NONE) != NONE
    THEN { THROW '{"code":"invoice.fiscal_not_both","field":"country"}' };
DEFINE EVENT OVERWRITE fiscal_position_one_abroad ON TABLE fiscal_position
    WHEN $event != "DELETE" AND $after.abroad = true AND $after.archived = false
        AND array::len(SELECT id FROM fiscal_position
            WHERE abroad = true AND archived = false AND id != $after.id) > 0
    THEN { THROW '{"code":"invoice.fiscal_abroad_taken","field":"abroad"}' };
DEFINE EVENT OVERWRITE fiscal_position_one_country ON TABLE fiscal_position
    WHEN $event != "DELETE" AND $after.archived = false AND ($after.country ?? NONE) != NONE
        AND array::len(SELECT id FROM fiscal_position
            WHERE country = $after.country AND archived = false AND id != $after.id) > 0
    THEN { THROW '{"code":"invoice.fiscal_country_taken","field":"country"}' };
-- 308 and 339 are for an invoice under an investment incentive certificate, a
-- scenario of its own that this product does not write (schema version 39). A
-- position that already names one keeps it.
DEFINE EVENT OVERWRITE fiscal_position_not_an_incentive ON TABLE fiscal_position
    WHEN $event != "DELETE" AND ($after.exemption_code ?? NONE) IN ["308", "339"]
        AND ($before.exemption_code ?? NONE) != $after.exemption_code
    THEN { THROW '{"code":"invoice.only_for_incentive","field":"exemptionCode"}' };

-- A selling rate replaced by another, with the exemption the line keeps.
DEFINE TABLE OVERWRITE fiscal_position_tax SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE position ON fiscal_position_tax TYPE record<fiscal_position>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE from_code ON fiscal_position_tax TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE to_code ON fiscal_position_tax TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE to_rate ON fiscal_position_tax TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE exemption_code ON fiscal_position_tax TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{3}$');
DEFINE EVENT OVERWRITE fiscal_position_tax_not_an_incentive ON TABLE fiscal_position_tax
    WHEN $event != "DELETE" AND ($after.exemption_code ?? NONE) IN ["308", "339"]
        AND ($before.exemption_code ?? NONE) != $after.exemption_code
    THEN { THROW '{"code":"invoice.only_for_incentive","field":"exemptionCode"}' };
DEFINE INDEX OVERWRITE fiscal_position_tax_once ON fiscal_position_tax FIELDS position, from_code UNIQUE;

-- A ledger account replaced by another when this partner's documents post.
-- The code is the chart's shape. Whether it exists is the ledger's question.
DEFINE TABLE OVERWRITE fiscal_position_account SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE position ON fiscal_position_account TYPE record<fiscal_position>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE from_account ON fiscal_position_account TYPE string
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE FIELD OVERWRITE to_account ON fiscal_position_account TYPE string
    ASSERT string::matches($value, '^[0-9]{3}([.][0-9A-Z]{1,6})*$');
DEFINE INDEX OVERWRITE fiscal_position_account_once ON fiscal_position_account FIELDS position, from_account UNIQUE;

-- Named on the partner. None: the country, then the export position.
DEFINE FIELD OVERWRITE fiscal_position ON invoice_partner TYPE option<record<fiscal_position>>
    ASSERT $value = NONE OR record::exists($value);

-- invoice, schema version 12 (spec 178, A5): a payment term.
--
-- Net 30 is one installment of 100 percent at 30 days. 2/10 net 30 is the
-- same plus a discount of 2 percent within 10 days. Installments are a
-- percentage and a number of days; they add up to 100. The amounts are not
-- stored: they are worked out in whole minor units, and the remainder is on
-- the latest installment. A code already saved is left; applying a term to
-- a draft replaces the lines copied onto it.
DEFINE TABLE OVERWRITE payment_term SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON payment_term TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE discount_percent ON payment_term TYPE option<decimal>
    ASSERT $value = NONE OR ($value > 0dec AND $value < 100dec);
DEFINE FIELD OVERWRITE discount_days ON payment_term TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE EVENT OVERWRITE payment_term_discount_is_a_pair ON TABLE payment_term
    WHEN $event != "DELETE" AND (($after.discount_percent = NONE) != ($after.discount_days = NONE))
    THEN { THROW '{"code":"invoice.payment_term_discount","field":"discountPercent"}' };

DEFINE TABLE OVERWRITE payment_term_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE term ON payment_term_line TYPE record<payment_term>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON payment_term_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE percent ON payment_term_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE days ON payment_term_line TYPE int ASSERT $value >= 0;
DEFINE INDEX OVERWRITE payment_term_line_place ON payment_term_line FIELDS term, position UNIQUE;

-- The installments copied onto one invoice. A draft may replace them.
-- Issued, they stay, as the invoice does.
DEFINE TABLE OVERWRITE invoice_payment_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_payment_line TYPE record<invoice>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON invoice_payment_line TYPE int ASSERT $value >= 1;
DEFINE FIELD OVERWRITE percent ON invoice_payment_line TYPE decimal
    ASSERT $value > 0dec AND $value <= 100dec;
DEFINE FIELD OVERWRITE days ON invoice_payment_line TYPE int ASSERT $value >= 0;
DEFINE INDEX OVERWRITE invoice_payment_line_place ON invoice_payment_line FIELDS invoice, position UNIQUE;
DEFINE EVENT OVERWRITE invoice_payment_line_is_not_rewritten ON TABLE invoice_payment_line
    WHEN $event = "UPDATE"
    THEN { THROW '{"code":"invoice.frozen","field":"state"}' };
DEFINE EVENT OVERWRITE invoice_payment_line_joins_a_draft ON TABLE invoice_payment_line
    WHEN $event = "CREATE" AND $after.invoice.state != 'draft'
    THEN { THROW '{"code":"invoice.frozen","field":"state"}' };
DEFINE EVENT OVERWRITE invoice_payment_line_leaves_a_draft ON TABLE invoice_payment_line
    WHEN $event = "DELETE" AND $before.invoice.state != 'draft'
    THEN { THROW '{"code":"invoice.frozen","field":"state"}' };
-- The workspace's tax arithmetic (spec 178, A2). One row, `workspace`.
-- Empty means the price excludes tax and each line is rounded on its own,
-- which is the arithmetic invoices already used. `total` rounds the document
-- once and leaves the drift on the last line.
DEFINE TABLE OVERWRITE invoice_tax_policy SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE price_included ON invoice_tax_policy TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE rounding ON invoice_tax_policy TYPE string DEFAULT 'line'
    ASSERT $value IN ['line', 'total'];

-- A tax group a charge can name. The engine treats `withholding` as outside
-- the gross; every other group is part of it. No amounts are stored here.
DEFINE TABLE OVERWRITE invoice_tax_group SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE code ON invoice_tax_group TYPE string
    ASSERT string::matches($value, '^[A-Z0-9][A-Z0-9._-]{0,31}$');
DEFINE FIELD OVERWRITE name ON invoice_tax_group TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE INDEX OVERWRITE invoice_tax_group_code ON invoice_tax_group FIELDS code UNIQUE;

-- The one-time fill of declaration tags onto issued lines that were written
-- before the rate had a tag (spec 178). A second boot sees `done` and writes
-- nothing, even when a later line is still empty.
DEFINE TABLE OVERWRITE invoice_tag_backfill SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE done ON invoice_tag_backfill TYPE bool DEFAULT false;

-- The one-time copy of the seller account onto invoices issued before the
-- copy was taken at issue: the account their files
-- printed then. A second boot sees `done` and writes nothing.
DEFINE TABLE OVERWRITE invoice_payee_backfill SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE done ON invoice_payee_backfill TYPE bool DEFAULT false;

-- The one-time copy onto issued lines of what they came to, for invoices
-- issued before a line kept it (schema version 28). A second boot sees `done`
-- and writes nothing.
DEFINE TABLE OVERWRITE invoice_figures_backfill SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE done ON invoice_figures_backfill TYPE bool DEFAULT false;

-- Reserve a rewrite id before its log exists. Only the synchronous CREATE
-- event below can see both rows. It sets the current pair from the list
-- and removes the reservation before returning, even for an empty list.
DEFINE TABLE OVERWRITE tax_tag_pending SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE line ON tax_tag_pending TYPE option<record<invoice_line>>;
DEFINE FIELD OVERWRITE invoice ON tax_tag_pending TYPE option<record<invoice>>;
DEFINE FIELD OVERWRITE company ON tax_tag_pending TYPE option<record<company>>;
DEFINE FIELD OVERWRITE old_tag ON tax_tag_pending TYPE option<string>;
DEFINE FIELD OVERWRITE new_tag ON tax_tag_pending TYPE option<string>;
DEFINE FIELD OVERWRITE from_on ON tax_tag_pending TYPE option<string>;
DEFINE EVENT OVERWRITE tax_tag_pending_is_fresh ON TABLE tax_tag_pending
    WHEN $event = 'CREATE' OR ($event = 'UPDATE' AND $before.line = NONE)
    THEN {
        LET $logged = record::exists(type::record('tax_tag_rewrite', record::id($after.id)));
        IF ($event = 'CREATE' AND ($logged OR $after.line != NONE))
            OR ($event = 'UPDATE' AND !$logged) {
            THROW '{"code":"invoice.tag_rewrite_kept"}'
        };
    };

-- A logged rewrite of a declaration tag already stored (spec 196). The
-- person chooses the first day. Lines issued on or after that day, and
-- carrying `old_tag`, take `new_tag`. The row is written once and kept.
DEFINE TABLE OVERWRITE tax_tag_rewrite SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE from_on ON tax_tag_rewrite TYPE string READONLY
    ASSERT string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
DEFINE FIELD OVERWRITE old_tag ON tax_tag_rewrite TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE new_tag ON tax_tag_rewrite TYPE string READONLY
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 40
        AND $value != old_tag;
DEFINE FIELD OVERWRITE lines ON tax_tag_rewrite TYPE int READONLY ASSERT $value >= 0;
DEFINE FIELD OVERWRITE moved ON tax_tag_rewrite TYPE option<array<object>> READONLY;
DEFINE FIELD OVERWRITE moved.*.line ON tax_tag_rewrite TYPE string READONLY;
DEFINE FIELD OVERWRITE moved.*.invoice ON tax_tag_rewrite TYPE string READONLY;
DEFINE FIELD OVERWRITE company ON tax_tag_rewrite TYPE record<company>
    DEFAULT type::record('company', 'the');
DEFINE FIELD OVERWRITE created_by ON tax_tag_rewrite TYPE record<app_user> READONLY;
DEFINE FIELD OVERWRITE created_at ON tax_tag_rewrite TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE tax_tag_rewrite_is_kept ON TABLE tax_tag_rewrite
    WHEN $event = "UPDATE" OR $event = "DELETE"
    THEN { THROW '{"code":"invoice.tag_rewrite_kept"}' };

DEFINE EVENT OVERWRITE tax_tag_rewrite_moves_its_lines ON TABLE tax_tag_rewrite
    WHEN $event = 'CREATE'
    THEN {
        LET $pending = type::record('tax_tag_pending', record::id($after.id));
        IF $after.moved = NONE OR $after.lines != array::len($after.moved)
            OR !record::exists($pending) {
            THROW '{"code":"invoice.frozen","field":"state"}'
        };
        FOR $item IN $after.moved {
            LET $line = type::record('invoice_line', $item.line);
            LET $invoice = type::record('invoice', $item.invoice);
            IF $line.invoice != $invoice OR $invoice.state != 'issued'
                OR $line.declaration_tag != $after.old_tag {
                THROW '{"code":"invoice.frozen","field":"state"}'
            };
            UPDATE $pending SET line = $line, invoice = $invoice, company = $after.company,
                old_tag = $after.old_tag, new_tag = $after.new_tag, from_on = $after.from_on;
            UPDATE $line SET declaration_tag = $after.new_tag;
        };
        DELETE $pending;
    };

-- invoice, schema version 21 (spec 191): one down-payment invoice per payment,
-- and one deduction of it on the final invoice. The id is the payment's, so a
-- second finish finds the row. The deduction's id is the down-payment
-- invoice, so the database admits the deduction once.
DEFINE TABLE OVERWRITE invoice_down_payment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_down_payment TYPE record<invoice>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE order ON invoice_down_payment TYPE record<sales_order>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE gross_minor ON invoice_down_payment TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE rate ON invoice_down_payment TYPE decimal
    ASSERT $value >= 0dec AND $value <= 100dec;

DEFINE TABLE OVERWRITE invoice_down_deduction SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE invoice ON invoice_down_deduction TYPE record<invoice>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE down_payment ON invoice_down_deduction TYPE record<invoice>
    ASSERT record::exists($value);

DEFINE EVENT OVERWRITE invoice_discount_is_a_pair ON TABLE invoice
    WHEN $event != "DELETE" AND (
        ($after.payment_discount_percent = NONE) != ($after.payment_discount_days = NONE))
    THEN { THROW '{"code":"invoice.payment_term_discount","field":"discountPercent"}' };
