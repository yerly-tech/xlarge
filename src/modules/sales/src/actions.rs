//! What a caller may do with a quote (spec 013).

mod decisions;
mod draft;
mod items;
mod lines;
mod price;
mod quote_actions;
mod sheet;
mod subjects;

use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::ActionDef;
use xlarge_platform::series;

use crate::model::{Filter, LineRow, LineView, Quote, QuoteRow, QuoteSummary};

pub use decisions::{accept, include_line, reject, revise, send};
pub(crate) use decisions::{accepting, choose_line, moved, rejecting};
pub(crate) use draft::{a_draft, create_as, create_keyed};
pub use draft::{create, id_if_any, update};
pub(crate) use items::{
    Item, a_discount, a_price, a_quantity, item_named, listed, listed_price, named_variants,
    panels_here, price_key, vat_named,
};
pub(crate) use lines::line_row;
pub use lines::{add_line, line, line_price, remove_line, update_line};
pub(crate) use price::loyalty_discount_statement;
pub use price::{price_of, set_price};
use quote_actions::quotes;
pub use sheet::{figures, sheet};
pub use subjects::SUBJECTS;

/// The quote number series: TKF-2026-0001, counted again each year.
pub const SERIES: &str = "sales.quote";

/// What a quote's acceptance says, for whoever listens: the laboratory opens
/// its request from it.
pub const ACCEPTED: &str = "sales.quote_accepted";

const QUOTE_FIELDS: &str = "record::id(id) AS id, code, revision, \
     record::id(partner) AS partner, partner.name AS partner_name, currency, valid_until, \
     note, loyalty_discount ?? 0 AS loyalty_discount, prepayment_percent, state, sent_on, decided_on, decided_by, version";

const LINE_FIELDS: &str = "record::id(id) AS id, record::id(quote) AS quote, position, \
     IF panel != NONE THEN 'panel' ELSE IF product != NONE THEN 'product' ELSE 'text' END \
         AS kind, \
     IF panel != NONE THEN panel.code ELSE IF product != NONE THEN product.sku ELSE NONE END \
         AS item, \
     IF panel != NONE THEN panel.code ELSE NONE END AS panel, \
     IF product != NONE THEN product.sku ELSE NONE END AS product, \
     IF product != NONE THEN record::id(product) ELSE NONE END AS product_id, \
     IF variant != NONE THEN record::id(variant) ELSE NONE END AS variant, \
     description, qty, unit, unit_price, discount, vat_code, vat_rate, version, \
     false AS dropship, \
     optional ?? false AS optional, true AS included, \
     IF product = NONE THEN 'ordered' ELSE product.invoice_policy ?? 'ordered' END \
         AS invoice_policy";

/// `TKF-2026-0001`, or `TKF-2026-0001 R1` for a revision.
pub fn label(code: &str, revision: i64) -> String {
    if revision == 0 {
        code.to_string()
    } else {
        [code, " R", &revision.to_string()].concat()
    }
}

pub(crate) fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// A day as the product writes one, or the refusal that names the field.
/// What `sales.create_quote` takes, as the model is told when its input is
/// missing or wrong (spec 148, test 3). Product words, never a record's value.
const QUOTE_TAKES: &str = "partner (a customer reference such as @n1, never a name or value; required), currency (a code the workspace offers; optional), validUntil (YYYY-MM-DD; optional), prepaymentPercent (a whole number, 1 to 100, or leave it out; optional), note (text; optional)";

fn day_named(day: Option<&str>, field: &str) -> Result<Option<String>> {
    match day.map(str::trim).filter(|day| !day.is_empty()) {
        None => Ok(None),
        Some(day) => chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
            .map(|date| Some(date.to_string()))
            .map_err(|_| {
                AppError::new("sales.bad_day")
                    .on_field(field)
                    .with("valid", "a day as YYYY-MM-DD, or leave it out")
            }),
    }
}

/// How many places a currency's amounts are written to, from the module that
/// owns the list.
pub use xlarge_module_currency::published::places_of;

pub(crate) async fn row(handle: &Handle, id: &str) -> Result<QuoteRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {QUOTE_FIELDS} FROM type::record('quote', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<QuoteRow> = response.take(0).map_err(AppError::from)?;
    let mut found = found.ok_or_else(|| AppError::not_found("sales.quote_not_found"))?;
    if let Some(who) = found.decided_by.clone() {
        found.decided_by = Some(crate::wall::address(handle, &who).await);
    }
    Ok(found)
}

async fn lines_of(handle: &Handle, ids: &[String]) -> Result<Vec<LineRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "LET $records = $quotes.map(|$id| type::record('quote', $id));
             SELECT {LINE_FIELDS} FROM quote_line
             WHERE quote IN $records
             ORDER BY quote, position"
        ))
        .bind(("quotes", ids.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let found: Vec<LineRow> = response.take(1).map_err(AppError::from)?;
    let found = named_variants(handle, found).await?;
    mark_included(handle, found).await
}

/// `included` is not a column. A line counts when it is not optional, or when
/// a choice row says the seller or the customer added it.
async fn mark_included(handle: &Handle, mut lines: Vec<LineRow>) -> Result<Vec<LineRow>> {
    if lines.is_empty() {
        return Ok(lines);
    }
    let mut quotes: Vec<String> = lines.iter().map(|line| line.quote.clone()).collect();
    quotes.sort();
    quotes.dedup();
    let mut response = handle
        .conn()
        .query(
            "LET $records = $quotes.map(|$id| type::record('quote', $id));
             SELECT VALUE record::id(line) FROM quote_line_choice
             WHERE quote IN $records",
        )
        .bind(("quotes", quotes))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let chosen: Vec<String> = response.take(1).map_err(AppError::from)?;
    let chosen: std::collections::HashSet<String> = chosen.into_iter().collect();
    for line in &mut lines {
        line.included = !line.optional || chosen.contains(&line.id);
    }
    Ok(lines)
}

/// The order transaction checks the selection again under the write lock.
pub(crate) fn selected_lines(lines: &[crate::model::Line]) -> Result<()> {
    if lines.iter().any(|line| line.row.included) {
        Ok(())
    } else {
        Err(AppError::new("sales.nothing_to_order"))
    }
}

/// A quote, its lines and what they come to.
pub async fn get(handle: &Handle, id: &str) -> Result<Quote> {
    let row = row(handle, id).await?;
    let places = places_of(handle, &row.currency).await?;
    let worked = crate::totals::work_out_with_discount(
        lines_of(handle, std::slice::from_ref(&row.id)).await?,
        places,
        row.loyalty_discount,
    )?;
    let orders = crate::orders::of_quote(handle, &row.id).await?;
    let payment_pending = crate::prepay::pending(handle, &row.id).await?;
    Ok(Quote {
        label: label(&row.code, row.revision),
        orderable: row.state == "accepted"
            && orders.is_empty()
            && selected_lines(&worked.lines).is_ok(),
        orders,
        payment_pending,
        can_retry_payment: false,
        draft: row.state == "draft",
        sent: row.state == "sent",
        sendable: false,
        acceptable: false,
        revisable: ["sent", "rejected"].contains(&row.state.as_str()),
        row,
        lines: worked.lines,
        net: worked.net,
        vat: worked.vat,
        gross: worked.gross,
        vat_by_rate: worked.vat_by_rate,
        places: i64::from(places),
    })
}

/// A page of quotes, newest first, each with what it comes to.
pub async fn list(handle: &Handle, page: Page, filter: Filter) -> Result<Listing<QuoteSummary>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = filter
        .state
        .filter(|state| !state.trim().is_empty() && state != "all")
    {
        conditions.push("state = $state");
        binds.push(("state", serde_json::Value::String(state)));
    }
    if let Some(partner) = filter.partner.filter(|partner| !partner.trim().is_empty()) {
        conditions.push("partner = type::record('partner', $partner)");
        binds.push(("partner", serde_json::Value::String(partner)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    company::extend_binds(handle, &mut binds);
    conditions.push(READ_IN);
    let listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "quote",
            fields: QUOTE_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &QuoteRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let ids: Vec<String> = listing.rows.iter().map(|row| row.id.clone()).collect();
    let lines = lines_of(handle, &ids).await?;
    let mut rows = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        let places = places_of(handle, &row.currency).await?;
        let own: Vec<LineRow> = lines
            .iter()
            .filter(|line| line.quote == row.id)
            .cloned()
            .collect();
        let count = own.len();
        let worked = crate::totals::work_out_with_discount(own, places, row.loyalty_discount)?;
        rows.push(QuoteSummary {
            label: label(&row.code, row.revision),
            id: row.id,
            partner_name: row.partner_name,
            state: row.state,
            currency: row.currency,
            valid_until: row.valid_until,
            lines: count,
            gross: worked.gross,
            version: row.version,
        });
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

/// The workspace's own currency, from its record.
pub(crate) async fn base_of(ctx: &Ctx) -> Result<String> {
    Ok(xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency)
}

/// A currency a quote may be written in: the workspace's own or one it offers.
pub(crate) async fn currency_named(
    handle: &Handle,
    given: Option<&str>,
    base: &str,
) -> Result<String> {
    let code = given
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .unwrap_or(base)
        .to_ascii_uppercase();
    if !xlarge_module_currency::published::offered(handle, &code, base).await? {
        return Err(AppError::new("sales.currency_not_offered")
            .with("currency", &code)
            .on_field("currency")
            .with(
                "valid",
                "a currency code the workspace offers, or leave it out for its own",
            ));
    }
    Ok(code)
}

/// A partner a quote may be for: one that is a customer.
pub(crate) async fn customer_named(handle: &Handle, id: &str) -> Result<String> {
    match xlarge_module_partners::published::kind_of(handle, id)
        .await?
        .as_deref()
    {
        Some(k)
            if xlarge_module_partners::published::Party::Customer
                .kinds()
                .contains(&k) =>
        {
            Ok(id.trim().to_string())
        }
        Some(_) => Err(AppError::new("sales.not_a_customer")
            .on_field("partner")
            .with("valid", "partner must be a customer, as a reference or id")),
        None => Err(AppError::not_found("sales.no_such_partner")
            .on_field("partner")
            .with("valid", "partner must name a customer of this workspace")),
    }
}

/// The quote number series. Declared rather than assumed: a quote's number is
/// what a customer quotes back.
pub async fn seed(handle: &Handle) -> Result<usize> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "TKF-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    Ok(1)
}

/// A quote as a screen reads it: each line's margin filled from the cost port.
async fn shown(ctx: &Ctx, mut quote: Quote) -> Result<Quote> {
    let valid = decisions::still_valid(&quote.row, &ctx.today().to_string()).is_ok();
    let action = if quote.draft {
        "sales.send"
    } else {
        "sales.accept"
    };
    let available = decisions::can_request_payment(ctx, &quote.row, action).is_ok();
    quote.can_retry_payment = quote.payment_pending && available;
    quote.sendable = valid
        && available
        && a_draft(&quote.row).is_ok()
        && decisions::has_lines(&quote.lines).is_ok();
    quote.acceptable = valid
        && available
        && decisions::a_sent_one(&quote.row).is_ok()
        && quote.row.prepayment_percent.is_none_or(|percent| {
            u32::try_from(quote.places)
                .is_ok_and(|places| decisions::advance(quote.gross, places, percent).is_ok())
        });
    crate::cost::fill(ctx, &quote.row.currency, &mut quote.lines).await?;
    Ok(quote)
}

/// One line as its screen reads it. The cost is in the quote's currency.
async fn shown_line(ctx: &Ctx, mut view: LineView) -> Result<LineView> {
    let currency = row(ctx.handle(), &view.line.row.quote).await?.currency;
    crate::cost::fill(ctx, &currency, std::slice::from_mut(&mut view.line)).await?;
    Ok(view)
}

pub(crate) fn out<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = quotes();
    defs.extend(crate::orders::definitions());
    defs.extend(crate::templates::definitions());
    defs.extend(crate::extras::definitions());
    // Subscriptions, targets and a salesperson's month (spec 018).
    defs.extend(crate::subscriptions::definitions());
    defs.extend(crate::targets::definitions());
    defs.extend(crate::teams::definitions());
    defs.extend(crate::prices::definitions());
    defs.extend(crate::levels::definitions());
    defs.extend(crate::combos::definitions());
    defs.extend(crate::matrix::definitions());
    defs
}

/// A team is put on a quote, an order, a lead or a deal.
const WRITE_COMPANIES: &[xlarge_platform::registry::WriteCompany] =
    &[xlarge_platform::registry::WriteCompany {
        action: "sales.assign_team",
        fields: &["kind", "id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let kind: String = xlarge_platform::wire::read(input["kind"].clone())?;
                let id: String = xlarge_platform::wire::read(input["id"].clone())?;
                let table = crate::teams::table_of(&kind)?;
                xlarge_platform::registry::record_company(ctx.handle(), table, &id, "id").await
            })
        },
    }];

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            ("sales.add_combo", "id", "quote"),
            ("sales.add_extra_page", "id", "quote"),
            ("sales.add_order_combo", "id", "sales_order"),
            ("sales.apply_template", "id", "quote"),
            ("sales.include_line", "id", "quote_line"),
            ("sales.order_extra_pages", "id", "quote"),
        ],
        current: &[
            "sales.add_team",
            "sales.add_template_line",
            "sales.create_order",
            "sales.create_quote",
            "sales.create_subscription",
            "sales.create_template",
            "sales.renew_subscriptions",
            "sales.save_partner_level",
            "sales.save_price_list",
            "sales.set_customer_level",
            "sales.set_price",
            "sales.set_price_rule",
            "sales.set_target",
        ],
    };
