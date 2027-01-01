//! Requests for quotation (spec 025): one thing asked of several suppliers.
//!
//! A request, TT-2026-0001, names a product, how much, the default
//! currency and the day it is needed by. Further lines may be added
//! while it is a draft (spec 178); a request with none stays one product.
//! Draft, then open while the suppliers' offers are written against it —
//! only a supplier offers, and an offer can leave a price blank — then
//! awarded once one is picked, and closed with or without an award
//! (docs/invariants.md 322). Picking another offer moves the choice; an offer
//! of another request is never the winner (331, 333). The cheapest is worked
//! out from the offers, never stored (319), and so is the cheapest of each
//! line. An awarded request raises a draft purchase order for the winner,
//! with one line per product at the offered price, once.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{formula, ids, series};

use crate::model::{At, LineQuote, NewQuote, NewRfq, NewRfqLine, Quote, Rfq, RfqRow, StateFilter};
use crate::orders::tidy;

/// The request series: TT-2026-0001, counted again each year.
pub const SERIES: &str = "purchase.rfq";

const FIELDS: &str = "record::id(id) AS id, code, product.sku AS product, \
     product.name AS product_name, qty, unit, currency, needed_by, note, state, \
     IF winner = NONE THEN NONE ELSE record::id(winner) END AS winner, \
     IF winner = NONE THEN NONE ELSE winner.partner.name END AS winner_name, \
     IF purchase_order = NONE THEN NONE ELSE record::id(purchase_order) END AS purchase_order, \
     IF purchase_order = NONE THEN NONE ELSE purchase_order.code END AS purchase_order_code, \
     version";

const QUOTE_FIELDS: &str = "record::id(id) AS id, record::id(rfq) AS rfq, rfq.code AS rfq_code, \
     record::id(partner) AS partner, partner.name AS partner_name, unit_price, \
     line_prices ?? [] AS line_prices, discount ?? 0dec AS discount, \
     currency ?? rfq.currency AS currency, lead_days, note, <string> created_at AS created_at, \
     false AS winner, false AS cheapest, false AS pickable";

/// A further line, as it was written on the request.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct AskedLine {
    sku: String,
    name: String,
    qty: Decimal,
    #[serde(default)]
    unit: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct LinesRow {
    lines: Vec<AskedLine>,
}

/// The further lines of a request. Empty on one written as a single product,
/// and on one written before further lines existed.
async fn lines_of(handle: &Handle, id: &str) -> Result<Vec<AskedLine>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT array::map(lines ?? [], |$line| {{
                 sku: $line.sku, name: $line.name, qty: $line.qty, unit: $line.unit
             }}) AS lines FROM type::record('rfq', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<LinesRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.map(|row| row.lines).unwrap_or_default())
}

/// Comparison is in the workspace currency only. Never convert the
/// amounts that go on the order. A missing rate leaves the ranking open.
async fn comparison_rates(ctx: &Ctx, base: &str, quotes: &[Quote]) -> Result<Option<Vec<Decimal>>> {
    let day = ctx.today().to_string();
    let mut rates = std::collections::BTreeMap::from([(base.to_owned(), Decimal::ONE)]);
    let mut factors = Vec::with_capacity(quotes.len());
    for quote in quotes {
        if quote.unit_price.is_none() && quote.line_prices.iter().all(Option::is_none) {
            factors.push(Decimal::ZERO);
            continue;
        }
        let rate = match rates.get(&quote.currency) {
            Some(rate) => *rate,
            None => {
                let Some(found) =
                    xlarge_module_currency::published::rate_on(ctx.handle(), &quote.currency, &day)
                        .await?
                else {
                    return Ok(None);
                };
                rates.insert(quote.currency.clone(), found.rate);
                found.rate
            }
        };
        let payable = Decimal::ONE_HUNDRED - quote.discount;
        factors.push(formula::multiply(rate, payable)?);
    }
    Ok(Some(factors))
}

/// Header and further lines use the same net unit price. The first
/// offer at a tied price stays cheapest. Blank slots never compete.
fn cheapest(
    prices: &[Option<Decimal>],
    factors: Option<&[Decimal]>,
) -> Result<Option<(usize, Decimal)>> {
    let Some(factors) = factors else {
        return Ok(None);
    };
    let mut best = None;
    for (index, (price, factor)) in prices.iter().zip(factors).enumerate() {
        if let Some(price) = price {
            let net = formula::divide(formula::multiply(*price, *factor)?, Decimal::ONE_HUNDRED)?;
            if best.is_none_or(|(_, low)| net < low) {
                best = Some((index, net));
            }
        }
    }
    Ok(best)
}

/// Each line against each offer that priced it. The header product is first,
/// then the further lines. The cheapest of a line is the lowest price; the
/// earlier offer wins a tie. Worked out, never stored.
fn compared(
    header: &RfqRow,
    extras: &[AskedLine],
    quotes: &[Quote],
    factors: Option<&[Decimal]>,
) -> Result<Vec<LineQuote>> {
    let mut asked = vec![(
        header.product.clone(),
        header.product_name.clone(),
        header.qty,
    )];
    for line in extras {
        asked.push((line.sku.clone(), line.name.clone(), line.qty));
    }
    let mut out = Vec::new();
    for (at, (product, name, qty)) in asked.iter().enumerate() {
        let prices: Vec<Option<Decimal>> = quotes
            .iter()
            .map(|quote| {
                if at == 0 {
                    quote.unit_price
                } else {
                    quote.line_prices.get(at - 1).copied().flatten()
                }
            })
            .collect();
        let best = cheapest(&prices, factors)?;
        for (index, quote) in quotes.iter().enumerate() {
            let Some(unit_price) = prices[index] else {
                continue;
            };
            out.push(LineQuote {
                product: product.clone(),
                product_name: name.clone(),
                qty: *qty,
                partner_name: quote.partner_name.clone(),
                unit_price,
                currency: quote.currency.clone(),
                discount: quote.discount,
                cheapest: best.is_some_and(|(winner, _)| winner == index),
            });
        }
    }
    Ok(out)
}

/// The series this company numbers requests from. The first company keeps
/// the key already printed. Another company counts from one, on its own key.
async fn the_series(handle: &Handle, company: &str) -> Result<String> {
    let key = company::series_key(SERIES, company);
    series::ensure(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: "TT-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    Ok(key)
}

async fn row(handle: &Handle, id: &str) -> Result<RfqRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('rfq', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<RfqRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_rfq").on_field("id"))
}

/// A request's offers, the earliest first, each said whether it is the
/// winner, the cheapest, and one that may still be picked.
async fn quotes_of(handle: &Handle, found: &RfqRow) -> Result<Vec<Quote>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {QUOTE_FIELDS} FROM rfq_quote
             WHERE rfq = type::record('rfq', $id) ORDER BY created_at, id"
        ))
        .bind(("id", found.id.clone()))
        .await
        .map_err(AppError::from)?;
    let mut quotes: Vec<Quote> = response.take(0).map_err(AppError::from)?;
    let open = matches!(found.state.as_str(), "open" | "awarded") && found.purchase_order.is_none();
    for quote in &mut quotes {
        quote.winner = found.winner.as_deref() == Some(quote.id.as_str());
        quote.pickable = open && !quote.winner;
    }
    Ok(quotes)
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Rfq> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let mut quotes = quotes_of(handle, &row).await?;
    let extras = lines_of(handle, &row.id).await?;
    let comparison_currency = crate::orders::base_of(ctx).await?;
    let factors = comparison_rates(ctx, &comparison_currency, &quotes).await?;
    let prices: Vec<_> = quotes.iter().map(|q| q.unit_price).collect();
    let best = cheapest(&prices, factors.as_deref())?;
    if let Some((index, _)) = best {
        quotes[index].cheapest = true;
    }
    let orderable = row.state == "awarded" && row.purchase_order.is_none();
    let mut needs_vat = false;
    if orderable {
        for sku in std::iter::once(&row.product).chain(extras.iter().map(|line| &line.sku)) {
            if let Some(product) = xlarge_module_products::published::by_sku(handle, sku).await?
                && buying_rate(handle, &product.id).await?.is_none()
            {
                needs_vat = true;
                break;
            }
        }
    }
    Ok(Rfq {
        cheapest_name: best.map(|(index, _)| quotes[index].partner_name.clone()),
        cheapest_price: best.map(|(_, price)| price.normalize()),
        comparison_currency,
        missing_rate: factors.is_none(),
        openable: row.state == "draft",
        closable: matches!(row.state.as_str(), "draft" | "open" | "awarded"),
        quotable: row.state == "open",
        orderable,
        needs_vat,
        mailable: row.state == "open",
        comparison: compared(&row, &extras, &quotes, factors.as_deref())?,
        price_boxes: extras
            .iter()
            .enumerate()
            .map(|(index, line)| {
                serde_json::json!({
                    "name": format!("linePrices.{index}"),
                    "label": line.name,
                    "input": "decimal",
                    "checks": [],
                })
            })
            .collect(),
        quotes,
        row,
    })
}

/// One offer, with the request it belongs to.
pub async fn quote(ctx: &Ctx, id: &str) -> Result<Quote> {
    let handle = ctx.handle();
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(rfq) FROM type::record('rfq_quote', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let rfq: Option<String> = response.take(0).map_err(AppError::from)?;
    let rfq = rfq.ok_or_else(|| AppError::not_found("purchase.no_such_offer").on_field("id"))?;
    get(ctx, &rfq)
        .await?
        .quotes
        .into_iter()
        .find(|quote| quote.id == id.trim())
        .ok_or_else(|| AppError::not_found("purchase.no_such_offer").on_field("id"))
}

/// A page of requests, newest first, by code or product — the ones not yet
/// closed unless asked.
pub async fn list(handle: &Handle, page: Page, filter: StateFilter) -> Result<Listing<RfqRow>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.state).as_deref() {
        Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
        None => conditions.push("state != 'closed'"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(product.sku) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(product.name) CONTAINS fn::fold_key($query))",
        );
    }
    company::extend_binds(handle, &mut binds);
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "rfq",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &RfqRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// The list is per product unit. Use the same conversions as receiving
/// and reject an unusable unit before the request can be opened.
async fn line_unit(
    handle: &Handle,
    product: &xlarge_module_products::published::ProductRef,
    qty: Decimal,
    given: Option<String>,
) -> Result<(Option<String>, Decimal)> {
    let Some(unit) = tidy(given) else {
        return Ok((
            xlarge_module_products::published::unit_code(handle, &product.id).await?,
            qty,
        ));
    };
    let own = xlarge_module_products::published::in_own_unit(handle, &product.id, qty, &unit)
        .await
        .map_err(|err| {
            if err.status >= 500 {
                return err;
            }
            AppError::new("purchase.rfq_unit")
                .with("product", &product.sku)
                .with("unit", &unit)
                .on_field("unit")
        })?;
    Ok((Some(unit.to_uppercase()), own.qty))
}

async fn buying_rate(
    handle: &Handle,
    product: &str,
) -> Result<Option<xlarge_module_tax::published::RateRef>> {
    use xlarge_module_tax::published as tax;
    if let Some(code) = xlarge_module_products::published::accounts_of(handle, product)
        .await?
        .and_then(|a| a.tax)
        && let Some(rate) = tax::by_code(handle, &code).await?
        && rate.side == "purchase"
        && !rate.archived
    {
        return Ok(Some(rate));
    }
    Ok(None)
}

/// A request written as a draft.
pub async fn add(ctx: &Ctx, input: NewRfq) -> Result<Rfq> {
    let handle = ctx.handle();
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    let product = xlarge_module_products::published::by_sku(handle, input.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    let (unit, _) = line_unit(handle, &product, input.qty, input.unit).await?;
    let base = crate::orders::base_of(ctx).await?;
    let currency = crate::orders::currency_named(handle, input.currency.as_deref(), &base).await?;
    let needed_by = match tidy(input.needed_by) {
        Some(day) => Some(
            chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
                .map_err(|_| AppError::new("purchase.bad_day").on_field("neededBy"))?
                .to_string(),
        ),
        None => None,
    };
    let company = company::write_company(handle, None)?;
    let key = the_series(handle, &company).await?;
    let period = series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone());
    let take = series::taking(&key, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    let id = ids::new_id();
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('rfq', $id) SET company = type::record('company', $company),
                 code = $code,
                 product = type::record('product', $product), qty = type::decimal($qty),
                 unit = $unit ?? NONE, currency = $currency, needed_by = $needed_by ?? NONE,
                 note = $note ?? NONE, created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("product", product.id)
        .bind("qty", input.qty.to_string())
        .bind("unit", unit)
        .bind("currency", currency)
        .bind("needed_by", needed_by)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(ctx, &id).await
}

async fn moved(ctx: &Ctx, at: At, to: &str, from: &[&str]) -> Result<Rfq> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if !from.contains(&found.state.as_str()) {
        return Err(AppError::new("purchase.rfq_cannot_move").on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('rfq', $id) SET state = $to, version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("to", to.to_string())
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx, &found.id).await
}

/// Opened for offers.
pub async fn open(ctx: &Ctx, at: At) -> Result<Rfq> {
    moved(ctx, at, "open", &["draft"]).await
}

/// Closed, with or without an award.
pub async fn close(ctx: &Ctx, at: At) -> Result<Rfq> {
    moved(ctx, at, "closed", &["draft", "open", "awarded"]).await
}

/// A supplier's offer, written while the request is open.
pub async fn add_quote(ctx: &Ctx, input: NewQuote) -> Result<Quote> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    if found.state != "open" {
        return Err(AppError::new("purchase.rfq_not_open").on_field("state"));
    }
    if input.unit_price.is_some_and(|price| price < Decimal::ZERO) {
        return Err(AppError::new("purchase.price_below_zero").on_field("unitPrice"));
    }
    if input.lead_days.is_some_and(|days| days < 0) {
        return Err(AppError::new("purchase.days_below_zero").on_field("leadDays"));
    }
    let extras = lines_of(handle, &found.id).await?;
    if input.line_prices.len() != extras.len() {
        return Err(AppError::new("purchase.quote_lines")
            .with("count", extras.len())
            .on_field("linePrices"));
    }
    if let Some(at) = input
        .line_prices
        .iter()
        .position(|price| price.is_some_and(|p| p < Decimal::ZERO))
    {
        // The box of that product on the offer form (`price_boxes`).
        return Err(AppError::new("purchase.price_below_zero").on_field(format!("linePrices.{at}")));
    }
    let currency = match tidy(input.currency) {
        Some(code) => {
            crate::orders::currency_named(handle, Some(&code), &crate::orders::base_of(ctx).await?)
                .await?
        }
        None => found.currency,
    };
    let discount = crate::orders::discount_named(input.discount)?;
    let prices: Vec<_> = input
        .line_prices
        .iter()
        .map(|price| price.map(|p| p.to_string()))
        .collect();
    let partner = crate::orders::supplier_named(handle, &input.partner).await?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('rfq_quote', $id) SET rfq = type::record('rfq', $rfq),
                 partner = type::record('partner', $partner), currency = $currency,
                 unit_price = IF ($price ?? NONE) = NONE THEN NONE ELSE type::decimal($price) END,
                 discount = type::decimal($discount),
                 line_prices = array::map($prices, |$each| IF ($each ?? NONE) = NONE THEN NONE ELSE type::decimal($each) END),
                 lead_days = $days ?? NONE,
                 note = $note ?? NONE, created_by = type::record('app_user', $by);",
        )
        .bind("id", id.clone())
        .bind("rfq", found.id)
        .bind("partner", partner)
        .bind("currency",currency)
        .bind("price", input.unit_price.map(|p| p.to_string()))
        .bind("discount", discount.to_string())
        .bind("prices", prices)
        .bind("days", input.lead_days)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    quote(ctx, &id).await
}

/// A further product on a draft request. The product on the request itself
/// stays the first line.
pub async fn add_line(ctx: &Ctx, input: NewRfqLine) -> Result<Rfq> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    if found.version != input.version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if found.state != "draft" {
        return Err(AppError::new("purchase.rfq_lines_draft").on_field("state"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    let product = xlarge_module_products::published::by_sku(handle, input.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    let (unit, _) = line_unit(handle, &product, input.qty, input.unit).await?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('rfq', $id) SET
                 lines = array::concat(lines ?? [], [{{
                     product: type::record('product', $product),
                     sku: $sku, name: $name, qty: type::decimal($qty), unit: $unit ?? NONE
                 }}]),
                 version = version + 1
             WHERE version = $version AND state = 'draft' AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("product", product.id)
        .bind("sku", product.sku)
        .bind("name", product.name)
        .bind("qty", input.qty.to_string())
        .bind("unit", unit)
        .bind("version", input.version)
        .run()
        .await?;
    get(ctx, &found.id).await
}

/// This offer picked: the request awarded to it, or the choice moved to it.
pub async fn award(ctx: &Ctx, offer: &str) -> Result<Quote> {
    let handle = ctx.handle();
    let picked = quote(ctx, offer).await?;
    if !picked.pickable {
        return Err(AppError::new("purchase.offer_not_pickable").on_field("id"));
    }
    let found = row(handle, &picked.rfq).await?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('rfq', $id) SET state = 'awarded',
                 winner = type::record('rfq_quote', $offer), version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id)
        .bind("offer", picked.id.clone())
        .bind("version", found.version)
        .run()
        .await?;
    quote(ctx, &picked.id).await
}

/// Snapshot the winner's terms once. Only an unpriced line consults the list.
pub async fn order(ctx: &Ctx, id: &str, vat_code: Option<&str>) -> Result<crate::model::Order> {
    let handle = ctx.handle();
    let found = get(ctx, id).await?;
    if !found.orderable {
        return Err(AppError::new("purchase.rfq_not_orderable").on_field("state"));
    }
    let winner = found
        .quotes
        .iter()
        .find(|quote| quote.winner)
        .ok_or_else(|| AppError::new("purchase.rfq_needs_a_winner").on_field("quote"))?;
    let extras = lines_of(handle, &found.row.id).await?;
    if winner.line_prices.len() != extras.len() {
        return Err(AppError::new("purchase.quote_lines")
            .with("count", extras.len())
            .on_field("quote"));
    }
    let today = ctx.today();
    let expected_on = winner
        .lead_days
        .map(|days| {
            today
                .date
                .checked_add_days(chrono::Days::new(days as u64))
                .map(|date| date.to_string())
                .ok_or_else(|| AppError::new("purchase.bad_day").on_field("leadDays"))
        })
        .transpose()?;
    let header = AskedLine {
        sku: found.row.product.clone(),
        name: found.row.product_name.clone(),
        qty: found.row.qty,
        unit: found.row.unit.clone(),
    };
    let asked = std::iter::once(header).chain(extras);
    let prices = std::iter::once(winner.unit_price).chain(winner.line_prices.iter().copied());
    let mut lines = Vec::new();
    for (index, (line, offered)) in asked.zip(prices).enumerate() {
        let product = xlarge_module_products::published::by_sku(handle, &line.sku)
            .await?
            .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
        let variant = crate::orders::variant_of(handle, &product.id, None).await?;
        let (unit, own_qty) = line_unit(handle, &product, line.qty, line.unit).await?;
        let vat = match buying_rate(handle, &product.id).await? {
            Some(rate) => rate,
            None => {
                let code = vat_code.filter(|s| !s.trim().is_empty()).ok_or_else(|| {
                    AppError::new("purchase.no_buying_rate")
                        .with("product", &line.name)
                        .on_field("vatCode")
                })?;
                crate::orders::vat_named(handle, code).await?
            }
        };
        let price = match offered {
            Some(price) => price,
            None => {
                let listed = crate::prices::for_line(
                    handle,
                    &product.id,
                    &winner.partner,
                    &winner.currency,
                    own_qty,
                    &today.to_string(),
                )
                .await?
                .ok_or_else(|| {
                    AppError::new("purchase.rfq_missing_price")
                        .with("product", &line.sku)
                        .on_field("quote")
                })?;
                // A unit can cost less than the smallest coin. Only round the line total.
                formula::divide(formula::multiply(listed, own_qty)?, line.qty)?.normalize()
            }
        };
        lines.push(serde_json::json!({
            "id": ids::new_id(), "position": index + 1, "product": product.id,
            "variant": variant.id, "description": format!("{} {}", line.sku, line.name),
            "qty": line.qty.to_string(), "unit": unit, "price": price.to_string(),
            "listed": offered.is_none(), "vat_code":vat.code, "vat_rate":vat.rate.to_string(),
        }));
    }
    let company =
        crate::wall::company_of(handle, "rfq", &found.row.id, "purchase.no_such_rfq").await?;
    let created = ids::new_id();
    let write = crate::orders::prepare_order(
        ctx,
        crate::orders::OrderDraft {
            partner: &winner.partner,
            currency: &winner.currency,
            note: Some(found.row.code),
            dropship: false,
            service: false,
            origin: None,
            company: Some(&company),
        },
        &created,
    )
    .await?;
    // Recheck the choice while taking the number. A competing order or
    // changed winner rolls back the entire draft, including its number.
    let (open, companies) = company::bound(handle);
    {
        let _one_at_a_time = series::hold(handle).await;
        write.and(format!(
            "LET $order = type::record('purchase_order', $id);
             LET $linked = (UPDATE type::record('rfq', $rfq) SET
                 purchase_order = $order, version = version + 1
                 WHERE {READ_IN} AND (company ?? type::record('company', 'the')) = type::record('company', $company)
                   AND state = 'awarded' AND purchase_order = NONE
                   AND version = $version AND winner = type::record('rfq_quote', $winner)
                 RETURN VALUE id);
             IF array::len($linked) = 0 {{ THROW '{{\"code\":\"purchase.rfq_not_orderable\",\"field\":\"state\"}}' }};
             FOR $line IN $lines {{
                 CREATE type::record('purchase_order_line', $line.id) SET
                     purchase_order = $order, position = $line.position,
                     product = type::record('product', $line.product),
                     variant = type::record('product_variant', $line.variant),
                     description = $line.description, qty = type::decimal($line.qty),
                     unit = $line.unit ?? NONE, unit_price = type::decimal($line.price),
                     list_price_used = $line.listed, discount = type::decimal($discount),
                     expected_on = $expected_on ?? NONE, vat_code = $line.vat_code,
                     vat_rate = type::decimal($line.vat_rate);
             }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("rfq", found.row.id)
        .bind("version", found.row.version)
        .bind("winner", winner.id.clone())
        .bind("lines", lines)
        .bind("discount", winner.discount.to_string())
        .bind("expected_on", expected_on)
        .run().await?;
    }
    crate::orders::get(handle, &created).await
}
