//! A blanket order (spec 178): a period, a product, a price and a total
//! quantity. A purchase line takes the price from an open one that still has
//! enough left, and that quantity falls. The soonest end that can still cover
//! the line wins. Taking the line off, or cancelling the order, gives it back.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{ids, series};

use crate::model::{At, Blanket, BlanketLine, BlanketSummary, NewBlanket, NewBlanketLine};
use crate::orders;

/// CZV-2026-0001, counted again each year.
pub const SERIES: &str = "purchase.blanket";

const HEADER: &str = "record::id(id) AS id, code, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     record::id(partner) AS partner, \
     partner.name AS partner_name, currency, from_on, to_on, state, version";

const LINE: &str = "record::id(id) AS id, product.sku AS product, \
     product.name AS product_name, unit_price, qty, taken, version";

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Header {
    id: String,
    code: String,
    company: String,
    partner: String,
    partner_name: String,
    currency: String,
    from_on: String,
    to_on: String,
    state: String,
    version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct LineRow {
    id: String,
    product: String,
    product_name: String,
    unit_price: Decimal,
    qty: Decimal,
    taken: Decimal,
    version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Candidate {
    id: String,
    unit_price: Decimal,
    qty: Decimal,
    taken: Decimal,
    partner: String,
    currency: String,
    state: String,
    from_on: String,
    ends: String,
    company: String,
}

/// The blanket line an order line should draw, when an open one covers it.
pub(crate) struct Cover {
    pub line: String,
    pub unit_price: Decimal,
}

/// An open blanket for this supplier, currency and product, in force today,
/// with enough left. None when no such line exists. Short when one does and
/// none of them can cover the quantity: the typed price is not a way around it.
pub(crate) async fn cover(
    handle: &Handle,
    company: &str,
    partner: &str,
    currency: &str,
    product: &str,
    qty: Decimal,
    today: &str,
) -> Result<Option<Cover>> {
    // The line table is not tagged. The blanket is, so the predicate names
    // the parent's company. Another company's commitment is not a price.
    // The editor connection: a line may name its blanket, and the company
    // session is not granted that graph. The predicate is the wall.
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, unit_price, qty, taken, \
                    record::id(blanket.partner) AS partner, blanket.currency AS currency, \
                    blanket.state AS state, blanket.from_on AS from_on, blanket.to_on AS ends, \
                    record::id(blanket.company ?? type::record('company', 'the')) AS company \
             FROM purchase_blanket_line \
             WHERE product = type::record('product', $product) \
               AND ($xl_open = true OR \
                    record::id(blanket.company ?? type::record('company', 'the')) IN $xl_companies)",
        )
        .bind(("product", product.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Candidate> = response.take(0).map_err(AppError::from)?;
    let open: Vec<Candidate> = rows
        .into_iter()
        .filter(|row| {
            row.company == company
                && row.partner == partner
                && row.currency == currency
                && row.state == "open"
                && row.from_on.as_str() <= today
                && row.ends.as_str() >= today
        })
        .collect();
    if open.is_empty() {
        return Ok(None);
    }
    let mut fitting: Vec<Candidate> = open
        .into_iter()
        .filter(|row| row.qty - row.taken >= qty)
        .collect();
    if fitting.is_empty() {
        return Err(AppError::new("purchase.blanket_short").on_field("qty"));
    }
    fitting.sort_by(|left, right| left.ends.cmp(&right.ends).then(left.id.cmp(&right.id)));
    let chosen = fitting.remove(0);
    Ok(Some(Cover {
        line: chosen.id,
        unit_price: chosen.unit_price,
    }))
}

/// Whether this purchase line already drew a blanket, so a later change keeps
/// that price.
pub(crate) async fn drawn(handle: &Handle, order_line: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM purchase_blanket_draw \
             WHERE order_line = type::record('purchase_order_line', $id)",
        )
        .bind(("id", order_line.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// Blanket orders, newest first.
pub async fn list(handle: &Handle) -> Result<Vec<BlanketSummary>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, \
                    record::id(company ?? type::record('company', 'the')) AS company, \
                    partner.name AS partner_name, currency, \
                    from_on, to_on, state \
             FROM purchase_blanket WHERE {READ_IN} ORDER BY id DESC"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One blanket order and its lines.
pub async fn get(handle: &Handle, id: &str) -> Result<Blanket> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {HEADER} FROM type::record('purchase_blanket', $id) WHERE {READ_IN}; \
             SELECT {LINE} FROM purchase_blanket_line \
             WHERE blanket = type::record('purchase_blanket', $id) ORDER BY id;"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let header: Option<Header> = response.take(0).map_err(AppError::from)?;
    let header =
        header.ok_or_else(|| AppError::not_found("purchase.no_such_blanket").on_field("id"))?;
    let lines: Vec<LineRow> = response.take(1).map_err(AppError::from)?;
    Ok(shown(header, lines))
}

fn has_lines<T>(lines: &[T]) -> Result<()> {
    if lines.is_empty() {
        return Err(AppError::new("purchase.blanket_empty").on_field("lines"));
    }
    Ok(())
}

fn shown(header: Header, lines: Vec<LineRow>) -> Blanket {
    let draft = header.state == "draft";
    Blanket {
        id: header.id,
        code: header.code,
        company: header.company,
        partner: header.partner,
        partner_name: header.partner_name,
        currency: header.currency,
        from_on: header.from_on,
        to_on: header.to_on,
        state: header.state.clone(),
        version: header.version,
        draft,
        openable: draft && has_lines(&lines).is_ok(),
        closable: header.state == "open",
        lines: lines
            .into_iter()
            .map(|line| BlanketLine {
                remaining: line.qty - line.taken,
                id: line.id,
                product: line.product,
                product_name: line.product_name,
                unit_price: line.unit_price,
                qty: line.qty,
                taken: line.taken,
                version: line.version,
            })
            .collect(),
    }
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "CZV-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// A draft blanket order for a supplier, over a period, in a currency the
/// workspace offers.
pub async fn add(ctx: &Ctx, input: NewBlanket) -> Result<Blanket> {
    let handle = ctx.handle();
    let partner = orders::supplier_named(handle, &input.partner).await?;
    let from_on = orders::day_named(Some(input.from_on), "fromOn")?
        .ok_or_else(|| AppError::new("purchase.bad_day").on_field("fromOn"))?;
    let to_on = orders::day_named(Some(input.to_on), "toOn")?
        .ok_or_else(|| AppError::new("purchase.bad_day").on_field("toOn"))?;
    if to_on < from_on {
        return Err(AppError::new("purchase.blanket_window").on_field("toOn"));
    }
    let base = orders::base_of(ctx).await?;
    let currency = orders::currency_named(handle, input.currency.as_deref(), &base).await?;
    the_series(handle).await?;
    let company = company::write_company(handle, None)?;
    let period = from_on[..4].to_owned();
    let take = series::taking(SERIES, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, SERIES, &period, async {
        handle
            .conn()
            .query("SELECT VALUE code FROM purchase_blanket")
            .await?
            .check()
    })
    .await?;
    let id = ids::new_id();
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('purchase_blanket', $id) SET
                 company = type::record('company', $company),
                 code = $code, partner = type::record('partner', $partner),
                 currency = $currency, from_on = $from_on, to_on = $to_on,
                 state = 'draft', created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("partner", partner)
        .bind("currency", currency)
        .bind("from_on", from_on)
        .bind("to_on", to_on)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(handle, &id).await
}

/// A product on a draft, at a price written to the currency's places.
pub async fn add_line(ctx: &Ctx, input: NewBlanketLine) -> Result<BlanketLine> {
    let handle = ctx.handle();
    let found = get(handle, &input.id).await?;
    if found.state != "draft" {
        return Err(AppError::new("purchase.blanket_not_draft").on_field("state"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    if input.unit_price < Decimal::ZERO {
        return Err(AppError::new("purchase.price_below_zero").on_field("unitPrice"));
    }
    let product = xlarge_module_products::published::by_sku(handle, input.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    if found.lines.iter().any(|line| line.product == product.sku) {
        return Err(AppError::new("purchase.blanket_has_product").on_field("product"));
    }
    let places = orders::places_of(handle, &found.currency).await?;
    let unit_price = orders::money(input.unit_price, places);
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('purchase_blanket_line', $id) SET
                 blanket = type::record('purchase_blanket', $blanket),
                 product = type::record('product', $product),
                 unit_price = type::decimal($unit_price), qty = type::decimal($qty),
                 taken = 0dec;",
        )
        .bind("id", id.clone())
        .bind("blanket", found.id.clone())
        .bind("product", product.id)
        .bind("unit_price", unit_price.to_string())
        .bind("qty", input.qty.to_string())
        .run()
        .await?;
    let saved = get(handle, &found.id).await?;
    let saved = saved
        .lines
        .into_iter()
        .find(|line| line.id == id)
        .ok_or_else(|| AppError::internal("purchase.blanket_line_missing"))?;
    // The price and the quantity are what was written, at the scale the
    // currency and the request used, so a screen can read back what it sent.
    Ok(BlanketLine {
        id: saved.id,
        product: product.sku,
        product_name: saved.product_name,
        unit_price,
        qty: input.qty,
        taken: saved.taken,
        remaining: saved.qty - saved.taken,
        version: saved.version,
    })
}

/// A draft with at least one line starts to cover purchase lines.
pub async fn open(ctx: &Ctx, at: At) -> Result<Blanket> {
    move_state(ctx, at, "draft", "open", "purchase.blanket_not_draft").await
}

/// An open blanket stops covering new lines. What was already drawn stays
/// until the order line goes or the order is cancelled.
pub async fn close(ctx: &Ctx, at: At) -> Result<Blanket> {
    move_state(ctx, at, "open", "closed", "purchase.blanket_not_open").await
}

async fn move_state(ctx: &Ctx, at: At, from: &str, to: &str, wrong: &str) -> Result<Blanket> {
    let handle = ctx.handle();
    let found = get(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if found.state != from {
        return Err(AppError::new(wrong).on_field("state"));
    }
    if to == "open" {
        has_lines(&found.lines)?;
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('purchase_blanket', $id) SET
                 state = $state, version = version + 1
             WHERE version = $version AND state = $from AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("state", to.to_string())
        .bind("from", from.to_string())
        .bind("version", at.version)
        .run()
        .await?;
    get(handle, &found.id).await
}

/// A changed quantity moves what the line holds. The price stays the blanket's.
pub(crate) const ADJUST: &str = "LET $draw = (SELECT * FROM purchase_blanket_draw \
     WHERE order_line = type::record('purchase_order_line', $id))[0];
LET $next_qty = IF ($qty ?? NONE) = NONE THEN NONE ELSE type::decimal($qty) END;";

/// Runs after the line's own update, in the same transaction.
pub(crate) const ADJUST_AFTER: &str =
    "IF $draw != NONE AND $next_qty != NONE AND $next_qty != $draw.qty {
    UPDATE purchase_blanket_line SET taken = taken - $draw.qty + $next_qty, version = version + 1
        WHERE id = $draw.blanket_line;
    DELETE purchase_blanket_draw WHERE id = $draw.id;
    CREATE type::record('purchase_blanket_draw', $fresh) SET
        order_line = type::record('purchase_order_line', $id),
        blanket_line = $draw.blanket_line, qty = $next_qty;
};";

/// Giving a line back, in the same transaction as deleting it.
pub(crate) const RELEASE_LINE: &str = "LET $draw = (SELECT * FROM purchase_blanket_draw \
     WHERE order_line = type::record('purchase_order_line', $id))[0];
IF $draw != NONE {
    UPDATE purchase_blanket_line SET taken = taken - $draw.qty, version = version + 1
        WHERE id = $draw.blanket_line;
    DELETE purchase_blanket_draw WHERE id = $draw.id;
};
DELETE type::record('purchase_order_line', $id);";

/// Cancelling an order gives every line back. Taking it back to draft does not:
/// the order still holds the quantity.
pub(crate) const RELEASE_ORDER: &str = "IF $state = 'cancelled' {
    LET $lines = SELECT VALUE id FROM purchase_order_line
        WHERE purchase_order = type::record('purchase_order', $id);
    LET $draws = SELECT * FROM purchase_blanket_draw WHERE order_line IN $lines;
    FOR $draw IN $draws {
        UPDATE purchase_blanket_line SET taken = taken - $draw.qty, version = version + 1
            WHERE id = $draw.blanket_line;
        DELETE purchase_blanket_draw WHERE id = $draw.id;
    };
};";
