//! Orders through the door, and what a dealer owes (spec 086).
//!
//! An order is priced here — each line at the catalog's price less the
//! dealer's tier, its VAT the catalog row's — never at a price the caller
//! sent (docs/invariants.md 369), and only for products this workspace opened
//! to its dealers (363, 355). It is held against the dealer's credit limit
//! before its sales order is made, so the limit is counted in this module's own
//! transaction: what the dealer owes on its open invoices, read before, plus
//! what its orders hold, read inside, after the dealer's turn. Two orders at
//! once both write the turn's row, so one goes again and counts the other
//! (contract rule 10, the paragraph on two writers). The sales order itself is
//! made through the registry, by the door, as the dealer.
//!
//! An order belongs to its sales order's company (spec 189), and until it has
//! one to the company that would be made in. A person reads their companies'
//! orders and what those hold. The dealer's own link finds every order made
//! through it, and the credit limit is the dealer's across the workspace.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::cards;
use crate::model::{Caller, Held, HeldLine, NewOrder};

/// The most lines one order takes.
pub const MOST_LINES: usize = 200;

/// How long an order may wait for its sales order before it holds nothing:
/// a door that stopped between the two leaves no limit taken for ever.
pub const MINUTES_TO_ORDER: i64 = 10;

const HELD_FIELDS: &str = "record::id(id) AS id, record::id(dealer) AS dealer, \
     record::id(link) AS link, reference, note, amount, currency, ordered AS lines, state, sales_order, \
     created_at";

fn round(amount: Decimal, places: u32) -> Decimal {
    cards::at_places(amount, places)
}

/// The workspace's own currency and the places it is written to.
pub async fn currency(ctx: &Ctx) -> Result<(String, u32)> {
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let places = xlarge_module_currency::published::by_code(ctx.handle(), &base)
        .await?
        .map_or(2, |currency| u32::try_from(currency.places).unwrap_or(2));
    Ok((base, places))
}

/// What a dealer owes outside this module: its partner's open invoices in the
/// workspace's currency, where the workspace has invoices.
async fn on_invoices(ctx: &Ctx, partner: &str, base: &str) -> Result<Decimal> {
    if !ctx.workspace_keeps_records("invoice").await? {
        return Ok(Decimal::ZERO);
    }
    Ok(xlarge_module_invoice::published::open_receivables(ctx)
        .await?
        .into_iter()
        .filter(|row| row.partner == partner && row.currency == base)
        .map(|row| row.open)
        .sum())
}

/// What a dealer's orders of the reader's companies hold now.
async fn held_now(handle: &Handle, dealer: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            // The sum of nothing is the integer 0, which no decimal reads.
            "RETURN <decimal> math::sum(SELECT VALUE amount FROM dealer_order
                 WHERE dealer = type::record('dealer', $dealer) AND state = 'held'{READ_AND});",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("dealer", dealer.to_string()))
        .await
        .map_err(AppError::from)?;
    let held: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(held.unwrap_or(Decimal::ZERO))
}

/// Let go what no longer holds: an order whose sales order was cancelled, or
/// invoiced (its amount is on the invoice now), and one that never became a
/// sales order in its minutes. Each only lowers what is held, so it may run
/// outside the turn.
pub async fn release(ctx: &Ctx, dealer: &str) -> Result<()> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {HELD_FIELDS} FROM dealer_order
             WHERE dealer = type::record('dealer', $dealer) AND state = 'held'{READ_AND}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("dealer", dealer.to_string()))
        .await
        .map_err(AppError::from)?;
    let held: Vec<Held> = response.take(0).map_err(AppError::from)?;
    if held.is_empty() {
        return Ok(());
    }
    let has_invoice = ctx.workspace_keeps_records("invoice").await?;
    let now = ctx.now();
    for order in held {
        let done = match &order.sales_order {
            Some(sales) => {
                let cancelled = xlarge_module_sales::published::order_to_deliver(handle, sales)
                    .await?
                    .is_some_and(|order| order.state == "cancelled");
                if cancelled {
                    true
                } else if has_invoice {
                    xlarge_module_invoice::published::has_issued_for_order(handle, dealer, sales)
                        .await?
                } else {
                    false
                }
            }
            None => order.created_at + chrono::Duration::minutes(MINUTES_TO_ORDER) < now,
        };
        if done {
            let state = if order.sales_order.is_some() {
                "released"
            } else {
                "failed"
            };
            handle
                .conn()
                .query(
                    "UPDATE type::record('dealer_order', $id) SET state = $state
                     WHERE state = 'held'",
                )
                .bind(("id", order.id.clone()))
                .bind(("state", state))
                .await
                .and_then(|response| response.check())
                .map_err(AppError::from)?;
        }
    }
    Ok(())
}

/// What a dealer owes: its open invoices and its orders held.
pub async fn owed(ctx: &Ctx, dealer: &str) -> Result<(Decimal, String)> {
    release(ctx, dealer).await?;
    let (base, _) = currency(ctx).await?;
    let owed = on_invoices(ctx, dealer, &base).await? + held_now(ctx.handle(), dealer).await?;
    Ok((owed, base))
}

/// Place an order through the door (the dealer's, as the machine acting for
/// its link): priced here, refused past the credit limit with what is left,
/// held, and answered for the door to make its sales order of.
pub async fn place(ctx: &Ctx, caller: &Caller, input: NewOrder) -> Result<Held> {
    if ctx.principal().kind != "dealer" {
        return Err(AppError::forbidden("dealers.door_only"));
    }
    let handle = ctx.handle();
    if input.lines.is_empty() {
        return Err(AppError::new("dealers.no_lines").on_field("lines"));
    }
    if input.lines.len() > MOST_LINES {
        return Err(AppError::new("dealers.too_many_lines").with("most", MOST_LINES));
    }
    let (base, places) = currency(ctx).await?;
    let discount = cards::discount_of(handle, &caller.tier).await?;
    let mut lines = Vec::new();
    let mut amount = Decimal::ZERO;
    for line in &input.lines {
        if line.qty <= Decimal::ZERO {
            return Err(AppError::new("dealers.bad_quantity").with("sku", line.sku.trim()));
        }
        // Another workspace's product is simply not found here (363), and a
        // closed row is out of the catalog (355).
        let product = xlarge_module_products::published::by_sku(handle, &line.sku)
            .await?
            .ok_or_else(|| AppError::new("dealers.not_in_catalog").with("sku", line.sku.trim()))?;
        let row = cards::price(handle, &product.id)
            .await
            .ok()
            .filter(|row| row.active)
            .ok_or_else(|| AppError::new("dealers.not_in_catalog").with("sku", line.sku.trim()))?;
        let rate = match xlarge_module_tax::published::by_code(handle, &row.vat).await? {
            Some(found) if !found.archived && found.side == "sale" => found.rate,
            _ => {
                return Err(AppError::new("dealers.no_such_vat")
                    .with("vat", row.vat.trim())
                    .on_field("vat"));
            }
        };
        let price = cards::for_tier(row.price, discount, places);
        let net = round(price * line.qty, places);
        amount += net + round(net * rate / Decimal::ONE_HUNDRED, places);
        lines.push(HeldLine {
            product: product.id,
            sku: product.sku,
            qty: line.qty,
            price,
            vat: row.vat,
            rate,
        });
    }
    release(ctx, &caller.dealer).await?;
    let outside = on_invoices(ctx, &caller.dealer, &base).await?;
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    let reference = input
        .reference
        .map(|text| text.trim().chars().take(100).collect::<String>())
        .filter(|text| !text.is_empty());
    let note = input
        .note
        .map(|text| text.trim().chars().take(2000).collect::<String>())
        .filter(|text| !text.is_empty());
    let lines_value =
        serde_json::to_value(&lines).map_err(|_| AppError::internal("dealers.bad_lines"))?;
    handle
        .guarded(
            "UPSERT type::record('dealer_turn', $dealer) SET turns = (turns ?? 0) + 1;
             LET $card = type::record('dealer', $dealer);
             LET $held = math::sum(SELECT VALUE amount FROM dealer_order
                 WHERE dealer = $card AND state = 'held');
             LET $owed = <decimal>$outside + $held;
             IF $card.credit_limit != NONE AND $owed + <decimal>$amount > $card.credit_limit {
                 THROW string::concat('{\"code\":\"dealers.over_credit\",\"params\":{\"limit\":\"',
                     <string>$card.credit_limit, '\",\"owed\":\"', <string>$owed,
                     '\",\"left\":\"', <string>math::max([$card.credit_limit - $owed, 0dec]), '\"}}');
             };
             CREATE type::record('dealer_order', $id) SET
                 company = type::record('company', $company),
                 dealer = $card, link = type::record('dealer_link', $link),
                 reference = $reference ?? NONE, note = $note ?? NONE,
                 amount = <decimal>$amount, currency = $currency,
                 ordered = $lines.map(|$l| {
                     product: $l.product, sku: $l.sku, qty: <decimal>$l.qty,
                     price: <decimal>$l.price, vat: $l.vat, rate: <decimal>$l.rate
                 });",
        )
        .bind("company", company)
        .bind("dealer", &caller.dealer)
        .bind("link", &caller.link)
        .bind("outside", outside.to_string())
        .bind("amount", amount.to_string())
        .bind("currency", &base)
        .bind("reference", reference)
        .bind("note", note)
        .bind("id", &id)
        .bind("lines", lines_value)
        .run()
        .await?;
    one(handle, &caller.link, &id)
        .await?
        .ok_or_else(|| AppError::internal("dealers.not_held"))
}

/// The sales order an order became, once (an event refuses a second), and that
/// order's company.
pub async fn made(ctx: &Ctx, caller: &Caller, id: &str, sales_order: &str) -> Result<Held> {
    if ctx.principal().kind != "dealer" {
        return Err(AppError::forbidden("dealers.door_only"));
    }
    let handle = ctx.handle();
    let company = company::reads_record(handle, "sales_order", sales_order)
        .await?
        .flatten();
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('dealer_order', $id) SET sales_order = $sales,
                 company = IF ($company ?? NONE) = NONE THEN company
                           ELSE type::record('company', $company) END
             WHERE link = type::record('dealer_link', $link) AND sales_order = NONE
             RETURN {HELD_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("link", caller.link.clone()))
        .bind(("sales", sales_order.to_string()))
        .bind(("company", company))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Held> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::new("dealers.already_ordered"))
}

/// An order no sales order could be made of: it holds nothing any more.
/// Nothing moved — the wrong order, or one that is no longer held — is a
/// code, so the door can say the hold is still there.
pub async fn failed(ctx: &Ctx, caller: &Caller, id: &str) -> Result<()> {
    if ctx.principal().kind != "dealer" {
        return Err(AppError::forbidden("dealers.door_only"));
    }
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('dealer_order', $id) SET state = 'failed'
                 WHERE link = type::record('dealer_link', $link) AND state = 'held'
                     AND sales_order = NONE
                 RETURN AFTER);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"dealers.no_such_order\"}'
             };",
        )
        .bind("id", id.to_string())
        .bind("link", caller.link.clone())
        .run()
        .await?;
    Ok(())
}

/// One of a link's orders; another link's is not found (362).
pub async fn one(handle: &Handle, link: &str, id: &str) -> Result<Option<Held>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {HELD_FIELDS} FROM type::record('dealer_order', $id)
             WHERE link = type::record('dealer_link', $link)"
        ))
        .bind(("id", id.to_string()))
        .bind(("link", link.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Held> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// A link's orders, newest first, a page at a time.
pub async fn of_link(handle: &Handle, link: &str, page: Page) -> Result<Listing<Held>> {
    let mut binds = page.query_binds();
    binds.push(("link", serde_json::json!(link)));
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "dealer_order",
            fields: HELD_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &["link = type::record('dealer_link', $link)"],
        },
        &page,
        binds,
        |row: &Held| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// A dealer's orders of the reader's companies, newest first, as its screen
/// lists them.
pub async fn of_dealer(handle: &Handle, dealer: &str, page: Page) -> Result<Listing<Held>> {
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    binds.push(("dealer", serde_json::json!(dealer)));
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "dealer_order",
            fields: HELD_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &["dealer = type::record('dealer', $dealer)", READ_IN],
        },
        &page,
        binds,
        |row: &Held| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// The company of the orders from before they kept one, given once: their
/// sales order's, or the first where none was made of them.
pub(crate) async fn give_old_orders_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE sales_order FROM dealer_order
                 WHERE company = NONE AND sales_order != NONE",
        )
        .await
        .map_err(AppError::from)?;
    let made: Vec<String> = response.take(0).map_err(AppError::from)?;
    let given: std::collections::BTreeMap<String, String> =
        company::of_records(handle, "sales_order", made)
            .await?
            .into_iter()
            .collect();
    handle
        .guarded(
            "UPDATE dealer_order SET
                 company = type::record('company', $given[sales_order ?? ''] ?? 'the')
                 WHERE company = NONE;",
        )
        .bind("given", given)
        .run()
        .await?;
    Ok(())
}
