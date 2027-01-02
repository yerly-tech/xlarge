-- payment, schema version 25: index order receipts by document for advance review.
-- payment, schema version 23: an order keeps every receipt and one open request.
-- payment, schema version 22: review provider returns and release withdrawn courses.
-- payment, schema version 21: refund decisions and provider reconciliation.
-- payment, schema version 20: a payment keeps the balance when a review closes.
-- Version 19: a stored card charge records who closed
-- its review and when. Earlier reviews have no such record.
-- Version 18: an iyzico payment keeps every page that was
-- opened for it, with when iyzico is next asked about each (`pages`). A row
-- written before version 18 has the token of its last page alone
-- (`provider_ref`), and is asked about by that.
-- Version 17: a cart keeps its hosted page until settlement
-- or a confirmed unpaid end. A verified late payment goes to review.
-- An invoice keeps past transactions and one pending payment.
-- Version 16: a payment and a charge on a stored card keep their
-- company (`company`). A payment's is the company of what it pays: the quote's,
-- the invoice's, the order's, the till's. A shop cart, a course, an event, a
-- booth and a purchase of credits are every company's, and are paid to the one
-- the request worked in. An order of PayTR's has its payment's. A row from
-- before is given its document's company once, or the first company where the
-- row does not say. Versions 1 to 15 stay.
--
-- payment, schema version 15: advance_due marks an order payment from
-- settlement until its invoice has been paid or a person has recorded it.
-- Earlier settlements have no mark.
--
-- payment, schema version 14: each time a payer opens PayTR's page is a row of
-- its own (`payment_try`), its id the order number PayTR is given, because
-- PayTR takes an order number once. A payment has one open at a time. A
-- transaction says whether it was a test store's (`test`). A PayTR payment of an
-- invoice goes done only with the invoice's payment or with why there is none.
-- A person who saw to money that is on no invoice is named, with when
-- (`dealt_by`, `dealt_at`). A row written before version 14 says none of these.
-- Versions 1 to 13 stay.
--
-- payment, schema version 13: a provider keeps the store's number PayTR gives
-- (`store_number`), which is shown. PayTR's salt is sealed beside its key on
-- `payment_secret`. A row written before version 13 has neither, and the
-- settings screen says to add them. Versions 1 to 12 stay.
--
-- payment, schema version 12: a transaction keeps the day it went done
-- (`done_on`), and the invoice payment it records is paid on that day, so a
-- delivery retried on a later day records it at the rate of the first. A row
-- written before version 12 has none and is recorded on the day it is
-- delivered, as before. Versions 1 to 11 stay.
--
-- payment, schema version 11: a transaction whose money was taken but whose
-- invoice payment could not be recorded says why (`unrecorded`), so it shows
-- as waiting to be reconciled. Versions 1 to 10 stay.
--
-- payment, schema version 10 (comments only): a note names the rule it
-- keeps, not an internal review id. Versions 1 to 9 stay.
--
-- payment, schema version 9 (spec 185, spec 191). A shop cart, a public course,
-- an event registration, a booth booking and a sales-order prepayment open one
-- transaction the same way a quote or an invoice does. Schema version 9 puts a
-- company on the transfer IBAN, one per company and
-- currency, and copies the IBAN a transfer shows onto the transfer when it is
-- prepared.
-- Applying this twice must change nothing. Write every definition OVERWRITE, so
-- raising schema_version in module.toml changes a database that already has
-- the old one. Only a SEQUENCE is IF NOT EXISTS: redefining one restarts it.
--
-- Money is whole minor units (`amount_kurus`, `fee_kurus`, `refunded_kurus`). The
-- fee is its own figure. A refund cannot exceed what was taken, and the state
-- has to agree with how much has been given back. A provider's secret is not
-- on `payment_provider`: it is sealed on `payment_secret`, which no session
-- may read.

DEFINE TABLE OVERWRITE payment_provider SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE kind ON payment_provider TYPE string
    ASSERT $value IN ['demo', 'transfer', 'iyzico', 'paypal', 'adyen', 'mollie', 'stripe', 'paytr', 'param'];
DEFINE FIELD OVERWRITE enabled ON payment_provider TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE live ON payment_provider TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE fee_profile ON payment_provider TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE store_number ON payment_provider TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 64);
DEFINE FIELD OVERWRITE version ON payment_provider TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE payment_provider_version_moves ON TABLE payment_provider
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"payment.stale","field":"version"}' };

-- A provider's key and secret, and PayTR's key and salt, sealed under the
-- server's key. One row per provider, its id the provider's. Definitions travel; the row does not (`door::KEPT_OUT`).
DEFINE TABLE OVERWRITE payment_secret SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE sealed_secret ON payment_secret TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE key_id ON payment_secret TYPE string
    ASSERT string::len($value) = 16;
DEFINE FIELD OVERWRITE provider ON payment_secret TYPE string
    ASSERT $value IN ['iyzico', 'paypal', 'adyen', 'mollie', 'stripe', 'paytr', 'param'];
DEFINE INDEX OVERWRITE payment_secret_provider ON payment_secret FIELDS provider UNIQUE;

-- The IBAN a transfer shows, one per company and currency.
-- Each company names its own, from its own live bank accounts; a person
-- reads and writes only the rows of their companies. A row from before the
-- company was stored is the first company's, `company:the`, and is given it
-- below.
DEFINE TABLE OVERWRITE payment_iban SCHEMAFULL PERMISSIONS FOR select, create, update, delete WHERE (company ?? type::record('company', 'the')) IN $auth.companies;
DEFINE FIELD OVERWRITE company ON payment_iban TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
DEFINE FIELD OVERWRITE currency ON payment_iban TYPE string
    ASSERT string::len($value) = 3;
DEFINE FIELD OVERWRITE iban ON payment_iban TYPE string
    ASSERT string::len($value) >= 15 AND string::len($value) <= 34;
DEFINE FIELD OVERWRITE version ON payment_iban TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE payment_iban_version_moves ON TABLE payment_iban
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"payment.stale","field":"version"}' };
UPDATE payment_iban SET company = type::record('company', 'the'), version = version + 1
    WHERE company = NONE;
-- The index keeps its name; it was on the currency alone before version 9.
DEFINE INDEX OVERWRITE payment_iban_currency ON payment_iban
    FIELDS company, currency UNIQUE;

-- One attempt to take money for one quote, invoice, shop cart or course.
DEFINE TABLE OVERWRITE payment_transaction SCHEMAFULL PERMISSIONS FOR select WHERE (company ?? type::record('company', 'the')) IN $auth.companies, FOR create, update, delete NONE;
-- None only between this file and the pass that gives a payment from before
-- version 15 its document's company (`companies.rs`).
DEFINE FIELD OVERWRITE company ON payment_transaction TYPE option<record<company>>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value;
DEFINE FIELD OVERWRITE state ON payment_transaction TYPE string DEFAULT 'pending'
    ASSERT $value IN ['pending', 'done', 'failed', 'partly_refunded', 'refunded'];
DEFINE FIELD OVERWRITE amount_kurus ON payment_transaction TYPE int
    ASSERT $value > 0;
DEFINE FIELD OVERWRITE fee_kurus ON payment_transaction TYPE int DEFAULT 0
    ASSERT $value >= 0;
-- The first refund taking back a purchase is its only return. The document
-- owner supplies a computed usage field and handles this edge in extends.
DEFINE FIELD OVERWRITE taken_back ON payment_transaction TYPE option<bool>;
DEFINE FIELD OVERWRITE refund_pending ON payment_transaction TYPE option<bool>;
DEFINE EVENT OVERWRITE payment_return_stays ON TABLE payment_transaction
    WHEN $event = 'UPDATE' AND $before.taken_back = true AND $after.taken_back != true
    THEN { THROW '{"code":"payment.refund_state"}' };
DEFINE FIELD OVERWRITE refunded_kurus ON payment_transaction TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE currency ON payment_transaction TYPE string
    ASSERT string::len($value) = 3;
DEFINE FIELD OVERWRITE provider ON payment_transaction TYPE string
    ASSERT $value IN ['demo', 'transfer', 'iyzico', 'paypal', 'adyen', 'mollie', 'stripe', 'paytr', 'param'];
DEFINE FIELD OVERWRITE document_kind ON payment_transaction TYPE string
    ASSERT $value IN ['quote', 'invoice', 'order', 'cart', 'course', 'event', 'event_booth', 'credit'];
DEFINE FIELD OVERWRITE document_id ON payment_transaction TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE link ON payment_transaction TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE checkout_page ON payment_transaction TYPE option<string>;
DEFINE FIELD OVERWRITE checkout_until ON payment_transaction TYPE option<datetime>;
DEFINE FIELD OVERWRITE provider_ref ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
DEFINE FIELD OVERWRITE provider_payment_id ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
-- The iyzico pages opened for this payment, first to last (schema version 18).
-- The server alone reads them: a page's token opens it.
-- A page is never taken out: money may come on any of them. `token` is iyzico's
-- name for it, `until` when it stops taking a card and `next` when iyzico is
-- asked about it again, both in seconds since 1970. No `next` is no more
-- questions. `asks` counts them, `said` is what the last answer came to, and
-- `unnoted` that the audit chain has yet to say this page was paid.
DEFINE FIELD OVERWRITE pages ON payment_transaction TYPE option<array<object>>
    ASSERT $value = NONE OR $this.provider = 'iyzico' PERMISSIONS NONE;
DEFINE FIELD OVERWRITE pages.*.token ON payment_transaction TYPE string ASSERT string::len($value) > 0 PERMISSIONS NONE;
DEFINE FIELD OVERWRITE pages.*.until ON payment_transaction TYPE int;
DEFINE FIELD OVERWRITE pages.*.next ON payment_transaction TYPE option<int>;
DEFINE FIELD OVERWRITE pages.*.asks ON payment_transaction TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE pages.*.said ON payment_transaction TYPE string
    ASSERT $value IN ['open', 'review', 'unanswered', 'ended', 'paid', 'unplaced'];
DEFINE FIELD OVERWRITE pages.*.unnoted ON payment_transaction TYPE bool;
DEFINE FIELD OVERWRITE advance_due ON payment_transaction TYPE option<bool>
    ASSERT $value = NONE OR $this.document_kind = 'order';
DEFINE FIELD OVERWRITE invoice_payment ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
DEFINE FIELD OVERWRITE reference ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
DEFINE FIELD OVERWRITE fee_profile ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE fee_posted ON payment_transaction TYPE bool DEFAULT false;
-- Why money taken for an invoice is not recorded against it yet: the code the
-- invoice refused the payment with (no rate for the day, nothing left open),
-- written when the recording fails and cleared by the delivery that records
-- it (schema version 11). NONE when nothing waits to be reconciled.
DEFINE FIELD OVERWRITE unrecorded ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
-- The workspace's day the transaction went done, written by the move to done
-- (schema version 12). NONE on a row written before it, or not done yet.
DEFINE FIELD OVERWRITE done_on ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{4}-[0-9]{2}-[0-9]{2}$');
-- The IBAN a transfer was prepared with: the one its
-- document's company named for its currency then. Its pay page shows this
-- copy, so an IBAN named later reaches only transfers prepared after it.
-- NONE on any other provider. Set, it never moves.
DEFINE FIELD OVERWRITE iban ON payment_transaction TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{2}[0-9]{2}[A-Z0-9]{11,30}$');
-- Whether the money was a test store's, which is none (schema version 14).
-- NONE on a provider that does not say, and on a row written before it.
DEFINE FIELD OVERWRITE test ON payment_transaction TYPE option<bool>;
-- Who saw to money that is not on its invoice, and when: given back at the
-- provider, or agreed otherwise (schema version 14). Nothing records it after.
DEFINE FIELD OVERWRITE dealt_at ON payment_transaction TYPE option<datetime>;
-- The amount a person closed can change afterwards through a refund.
DEFINE FIELD OVERWRITE dealt_kurus ON payment_transaction TYPE option<int>
    VALUE IF $this.dealt_at = NONE THEN NONE ELSE $value END
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE dealt_by ON payment_transaction TYPE option<record<app_user>>
    ASSERT ($value != NONE) = ($this.dealt_at != NONE);
DEFINE FIELD OVERWRITE created_at ON payment_transaction TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON payment_transaction TYPE int DEFAULT 1;
-- Receipt history for a particular order, including its refunded parts.
DEFINE INDEX OVERWRITE payment_transaction_by_document ON payment_transaction FIELDS document_id, document_kind;
DEFINE INDEX OVERWRITE payment_transaction_link ON payment_transaction FIELDS link UNIQUE;
-- An invoice, order or withdrawn course releases its place. Earlier links
-- and provider notices still address the original transaction.
DEFINE FIELD OVERWRITE document_slot ON payment_transaction TYPE option<string>
    VALUE IF ($this.document_kind IN ['invoice', 'order'] AND $this.state != 'pending')
          OR ($this.document_kind = 'course' AND $this.taken_back = true) THEN NONE
          ELSE string::concat($this.document_kind, ':', $this.document_id) END;
DEFINE INDEX OVERWRITE payment_transaction_document ON payment_transaction
    FIELDS document_slot UNIQUE;
DEFINE EVENT OVERWRITE payment_transaction_version_moves ON TABLE payment_transaction
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"payment.stale","field":"version"}' };
DEFINE EVENT OVERWRITE payment_transaction_iban_kept ON TABLE payment_transaction
    WHEN $event = "UPDATE" AND $before.iban != NONE AND $after.iban != $before.iban
    THEN { THROW '{"code":"payment.iban_kept","field":"iban"}' };
-- A transfer prepared before the copy shows, once, the IBAN its currency had
-- then: before schema version 9 the workspace named one per currency.
FOR $named IN (SELECT currency, iban FROM payment_iban
                 WHERE company = type::record('company', 'the')) {
    UPDATE payment_transaction SET iban = $named.iban, version = version + 1
        WHERE provider = 'transfer' AND iban = NONE AND currency = $named.currency;
};
-- Pending, done and failed have given nothing back. Partly has given some
-- and kept some. Refunded has given all of it back. A delete empties $after
-- before the event runs, and a number is greater than NONE, so the same
-- check would refuse every delete. The row is gone; nothing is left to match.
DEFINE EVENT OVERWRITE payment_transaction_refund_matches ON TABLE payment_transaction
    WHEN $event != "DELETE" AND (
         ($after.refunded_kurus ?? 0) > $after.amount_kurus
         OR ($after.state IN ['pending', 'done', 'failed'] AND ($after.refunded_kurus ?? 0) != 0)
         OR ($after.state = 'partly_refunded'
             AND (($after.refunded_kurus ?? 0) <= 0
                  OR ($after.refunded_kurus ?? 0) >= $after.amount_kurus))
         OR ($after.state = 'refunded' AND ($after.refunded_kurus ?? 0) != $after.amount_kurus))
    THEN { THROW '{"code":"payment.refund_state"}' };
-- Pending may finish or fail. Done may be refunded in part or in full.
-- A partial refund may be finished. A closed cart page can receive late money for review.
DEFINE EVENT OVERWRITE payment_transaction_moves ON TABLE payment_transaction
    WHEN $event = "UPDATE" AND $before.state != $after.state
         AND !($before.state = 'failed' AND $after.state = 'done'
              AND $before.document_kind IN ['order','quote'] AND $after.document_kind='order'
              AND $after.advance_due=true AND $before.dealt_at=NONE
              AND (($before.provider='transfer' AND $before.unrecorded='payment.transfer_retired')
                OR ($before.provider='paytr' AND $after.provider_ref!=NONE
                    AND type::record('payment_try',$after.provider_ref).unplaced='payment.paytr_closed')))
         AND !($before.state = 'failed' AND $after.state = 'done'
              AND $before.provider = 'iyzico' AND $before.document_kind = 'cart'
              AND string::starts_with($before.document_id, 'closed:')
              AND $after.unrecorded = 'payment.iyzico_late' AND $after.provider_payment_id != NONE)
         AND [$before.state, $after.state] NOTINSIDE [
             ['pending', 'done'], ['pending', 'failed'],
             ['done', 'partly_refunded'], ['done', 'refunded'],
             ['partly_refunded', 'refunded']]
    THEN { THROW '{"code":"payment.cannot_move","field":"state"}' };

-- A PayTR payment of an invoice does not go done alone: the same write names
-- the invoice's payment, or why it could not be recorded.
DEFINE EVENT OVERWRITE payment_transaction_paytr_is_placed ON TABLE payment_transaction
    WHEN $event = "UPDATE" AND $before.state = 'pending' AND $after.state = 'done'
         AND $after.provider = 'paytr' AND $after.document_kind = 'invoice'
         AND ($after.invoice_payment ?? '') = '' AND ($after.unrecorded ?? '') = ''
    THEN { THROW '{"code":"payment.cannot_move","field":"invoicePayment"}' };

-- ─────────────────────────── PayTR's orders ───────────────────────────
--
-- One opening of PayTR's page for one payment (schema version 14). The row's id
-- is the order number (`merchant_oid`) PayTR was given, and what PayTR says of
-- that number is kept here: refused, or paid. The payer's name, address,
-- telephone, e-mail and network address are sent to PayTR and not written.
DEFINE TABLE OVERWRITE payment_try SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE payment ON payment_try TYPE record<payment_transaction>;
-- open: PayTR has not said yet. lapsed: PayTR's page closed and PayTR knows
-- no payment by this number.
DEFINE FIELD OVERWRITE state ON payment_try TYPE string DEFAULT 'open'
    ASSERT $value IN ['open', 'refused', 'paid', 'lapsed'];
-- The payment's id while the row is open, NONE after. A UNIQUE index skips
-- NONE, so a payment has one open order and any number of closed ones.
DEFINE FIELD OVERWRITE holds ON payment_try TYPE option<string>
    ASSERT ($value != NONE) = ($this.state = 'open');
-- The address of PayTR's page, sealed under the server's key while it may
-- still be opened. NONE once the row is closed.
DEFINE FIELD OVERWRITE page ON payment_try TYPE option<string>
    ASSERT $value = NONE OR $this.state = 'open';
DEFINE FIELD OVERWRITE test ON payment_try TYPE bool DEFAULT false;
-- PayTR's own number for why it refused (`failed_reason_code`), never its words.
DEFINE FIELD OVERWRITE reason ON payment_try TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9]{1,4}$');
-- Why money PayTR collected is not on the payment: it was already paid, or
-- closed. A person gives it back in PayTR's panel, or it was given back there.
DEFINE FIELD OVERWRITE unplaced ON payment_try TYPE option<string>
    ASSERT $value = NONE OR $value IN ['payment.paytr_paid_twice', 'payment.paytr_closed',
        'payment.paytr_given_back'];
-- When PayTR first said that money of this order was given back in its own
-- panel, all of it or a part. What is known of a return is never forgotten:
-- no later answer, outage or notice takes it away, and the money is not put on
-- an invoice by itself. A person deals with it (`dealt_by`).
DEFINE FIELD OVERWRITE returned_at ON payment_try TYPE option<datetime>;
-- A digest of the returns PayTR named last, in a fixed order: the same answer
-- again is no news, and another one lists the order again.
DEFINE FIELD OVERWRITE returned_what ON payment_try TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[0-9a-f]{64}$');
-- What notices did to this order that the audit chain does not say yet, in
-- the order they did it: each is added with it, and taken out once the chain
-- has its line.
DEFINE FIELD OVERWRITE unnoted ON payment_try TYPE array<string> DEFAULT []
    ASSERT $value ALLINSIDE ['paid', 'refused', 'unplaced'];
-- Why a notice PayTR signed for this order was not believed. NONE again once
-- the order is paid.
DEFINE FIELD OVERWRITE refused_notice ON payment_try TYPE option<string>
    ASSERT $value = NONE OR $value IN ['payment.notice.amount', 'payment.notice.other_money',
        'payment.notice.no_test_mark', 'payment.notice.unreadable'];
-- Who saw to what this order is listed for, and when.
DEFINE FIELD OVERWRITE dealt_at ON payment_try TYPE option<datetime>;
-- The amount a person closed can change afterwards through a refund.
DEFINE FIELD OVERWRITE dealt_kurus ON payment_try TYPE option<int>
    VALUE IF $this.dealt_at = NONE THEN NONE ELSE $value END
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE dealt_by ON payment_try TYPE option<record<app_user>>
    ASSERT ($value != NONE) = ($this.dealt_at != NONE);
DEFINE FIELD OVERWRITE created_at ON payment_try TYPE datetime DEFAULT time::now() READONLY;
-- When PayTR closes its page. NONE on a row a notice made.
DEFINE FIELD OVERWRITE closes_at ON payment_try TYPE option<datetime>;
-- When PayTR is next asked about an open order, how often it was, and the code
-- of what came of the last question. NONE for the next: no more by itself.
-- Orders already paid at upgrade have no baseline until the provider
-- confirms the old total. Never silently withdraw a historic purchase.
DEFINE FIELD OVERWRITE returns_known ON payment_try TYPE option<bool>;
DEFINE FIELD OVERWRITE returns_checked ON payment_try TYPE option<datetime>;
DEFINE FIELD OVERWRITE next_ask_at ON payment_try TYPE option<datetime>;
DEFINE FIELD OVERWRITE asks ON payment_try TYPE int DEFAULT 0
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE trouble ON payment_try TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE INDEX OVERWRITE payment_try_holds ON payment_try FIELDS holds UNIQUE;
DEFINE INDEX OVERWRITE payment_try_payment ON payment_try FIELDS payment;
DEFINE EVENT OVERWRITE payment_try_return_stays ON TABLE payment_try
    WHEN $event = "UPDATE" AND $before.returned_at != NONE AND $after.returned_at = NONE
    THEN { THROW '{"code":"payment.cannot_move","field":"returnedAt"}' };
-- Older closures have only the balance still on record at upgrade.
UPDATE payment_transaction SET dealt_kurus = amount_kurus - (refunded_kurus ?? 0), version += 1
    WHERE dealt_at != NONE AND dealt_kurus = NONE;
UPDATE payment_try SET dealt_kurus = payment.amount_kurus - (payment.refunded_kurus ?? 0)
    WHERE dealt_at != NONE AND dealt_kurus = NONE AND payment.amount_kurus != NONE;
-- An earlier build of this version kept a return as the last trouble.
UPDATE payment_try SET returned_at = time::now()
    WHERE trouble = 'payment.paytr_given_back' AND returned_at = NONE;
-- Money PayTR collected stays collected: a paid order does not move.
DEFINE EVENT OVERWRITE payment_try_paid_stays ON TABLE payment_try
    WHEN $event = "UPDATE" AND $before.state = 'paid' AND $after.state != 'paid'
    THEN { THROW '{"code":"payment.cannot_move","field":"state"}' };

-- ─────────────────────────── stored cards ───────────────────────────
--
-- A card the provider keeps for this workspace (spec 192, group F). The number
-- is never written here: the row holds the provider's token, the brand and the
-- last four digits, and nothing that could pay on its own.
DEFINE TABLE OVERWRITE stored_card SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE provider ON stored_card TYPE string
    ASSERT $value IN ['iyzico', 'stripe'];
DEFINE FIELD OVERWRITE card_token ON stored_card TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE brand ON stored_card TYPE string;
DEFINE FIELD OVERWRITE last_four ON stored_card TYPE string
    ASSERT string::matches($value, '^[0-9]{4}$');
DEFINE FIELD OVERWRITE label ON stored_card TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON stored_card TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE created_by ON stored_card TYPE record<app_user>;
DEFINE FIELD OVERWRITE version ON stored_card TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE stored_card_token ON stored_card FIELDS card_token UNIQUE;

-- One charge on a stored card, in whole minor units. It names no document, so
-- its company is the one it was made in.
DEFINE TABLE OVERWRITE card_charge SCHEMAFULL PERMISSIONS FOR select WHERE (company ?? type::record('company', 'the')) IN $auth.companies, FOR create, update, delete NONE;
DEFINE FIELD OVERWRITE company ON card_charge TYPE record<company>
    DEFAULT type::record('company', 'the')
    VALUE $before.company ?? $value ?? type::record('company', 'the');
UPDATE card_charge SET company = type::record('company', 'the') WHERE company = NONE;
DEFINE FIELD OVERWRITE card ON card_charge TYPE record<stored_card>;
DEFINE FIELD OVERWRITE provider ON card_charge TYPE string;
DEFINE FIELD OVERWRITE reference ON card_charge TYPE string;
DEFINE FIELD OVERWRITE state ON card_charge TYPE string;
DEFINE FIELD OVERWRITE amount_kurus ON card_charge TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE currency ON card_charge TYPE string;
DEFINE FIELD OVERWRITE created_at ON card_charge TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE created_by ON card_charge TYPE record<app_user>;
DEFINE FIELD OVERWRITE dealt_at ON card_charge TYPE option<datetime>
    ASSERT $value = NONE OR $this.state = 'reviewed';
DEFINE FIELD OVERWRITE dealt_by ON card_charge TYPE option<record<app_user>>
    ASSERT ($value != NONE) = ($this.dealt_at != NONE);
-- A second click with the same key is the same charge. NONE is not a key:
-- a UNIQUE index skips it, so a charge that names no key is still its own row.
DEFINE FIELD OVERWRITE idempotency_key ON card_charge TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE INDEX OVERWRITE card_charge_card ON card_charge FIELDS card;
DEFINE INDEX OVERWRITE card_charge_once ON card_charge FIELDS idempotency_key UNIQUE;

-- recompute
-- Older rows without a company get their place when the company is filled.
UPDATE payment_transaction SET version += 1
    WHERE company != NONE AND document_slot = NONE
      AND (document_kind NOTINSIDE ['invoice','order'] OR state = 'pending');
-- Only an open request occupies the order slot. Keep all earlier receipts.
UPDATE payment_transaction SET version += 1
    WHERE document_kind = 'order' AND state != 'pending' AND document_slot != NONE;
