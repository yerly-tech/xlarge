//! Writing orders: their series, a new order or one from a quote, and the
//! edits a draft takes to its fields and lines.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{ids, series};

use crate::actions::{
    a_discount, a_price, a_quantity, base_of, currency_named, customer_named, item_named, moved,
    out, tidy, vat_named,
};
use crate::model::{ById, LineChange, LineRow, NewLine, QuoteRef};

use super::SERIES;
use super::model::{LINE_FIELDS, NewOrder, Order, OrderChange, OrderLineView, OrderRow};
use super::read::{get, row};

/// The series, made the first time an order is written: a workspace sown
/// before orders existed has the quotes' series and not this one.
/// The series this company numbers orders from. The first company keeps the
/// key already printed. Another company counts from one, on its own key.
pub(crate) async fn the_series(handle: &Handle, company: &str) -> Result<String> {
    let key = company::series_key(SERIES, company);
    series::ensure(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: "SIP-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    Ok(key)
}

/// A new draft order for a customer, numbered in the transaction that writes
/// it, so a refused one takes its number back.
pub async fn create(ctx: &Ctx, input: NewOrder) -> Result<Order> {
    create_with_id(ctx, input, ids::new_id(), None).await
}

/// A new draft under this id, of the company named: that of the record it is
/// written from. With none it is the company the person works in.
pub(crate) async fn create_with_id(
    ctx: &Ctx,
    input: NewOrder,
    id: String,
    company: Option<&str>,
) -> Result<Order> {
    let handle = ctx.handle();
    let partner = customer_named(handle, &input.partner).await?;
    let base = base_of(ctx).await?;
    let currency = currency_named(handle, input.currency.as_deref(), &base).await?;
    let company = company::write_company(handle, company)?;
    let key = the_series(handle, &company).await?;
    let period = series::period_now(handle, &key, ctx.timezone()).await?;
    let take = series::taking(&key, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('sales_order', $id) SET
                 company = type::record('company', $company),
                 code = $code,
                 partner = type::record('partner', $partner),
                 currency = $currency, note = $note ?? NONE,
                 salesperson = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("partner", partner)
        .bind("currency", currency)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(ctx, &id).await
}

/// An order written from an accepted quote: its customer, currency, note and
/// lines, once per quote. A second order from the same quote is refused, in
/// the transaction that would write it, so two people pressing at once make
/// one.
pub async fn from_quote(ctx: &Ctx, quote: ById) -> Result<Order> {
    write_from_quote(ctx, &quote.id, &ctx.principal().user).await
}

/// An order written from an accepted quote, sold by `by`.
pub(crate) async fn write_from_quote(ctx: &Ctx, quote_id: &str, by: &str) -> Result<Order> {
    let handle = ctx.handle();
    let accepted = crate::actions::get(handle, quote_id).await?;
    if accepted.row.state != "accepted" {
        return Err(AppError::new("sales.quote_not_accepted")
            .with("state", format!("sales.quote_state.{}", accepted.row.state))
            .on_field("state"));
    }
    let company = crate::wall::quote_company(handle, quote_id).await?;
    let company = company::write_company(handle, Some(&company))?;
    if accepted.orders.is_empty() {
        crate::actions::selected_lines(&accepted.lines)?;
    }
    let key = the_series(handle, &company).await?;
    let period = series::period_now(handle, &key, ctx.timezone()).await?;
    let take = series::taking(&key, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $quote = type::record('quote', $from);
             IF count(SELECT id FROM sales_order WHERE quote = $quote AND {READ_IN}) > 0 {{
                 THROW '{{\"code\":\"sales.quote_has_an_order\"}}'
             }};
             {take}
             CREATE type::record('sales_order', $id) SET
                 company = type::record('company', $company),
                 code = $code, quote = $quote, partner = $quote.partner,
                 currency = $quote.currency, note = $quote.note,
                 loyalty_discount = $quote.loyalty_discount ?? 0,
                 prepayment_percent = $quote.prepayment_percent,
                 prepayment_state = IF $quote.prepayment_percent = NONE THEN NONE ELSE 'due' END,
                 salesperson = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);
             LET $placed = (SELECT VALUE team FROM sales_team_on WHERE kind = 'quote' AND document = $from);
             IF array::len($placed) > 0 {{
                 UPSERT type::record('sales_team_on', ['order', $id]) SET
                     company = type::record('company', $company),
                     kind = 'order', document = $id, team = $placed[0];
             }};
             LET $added = SELECT VALUE record::id(line) FROM quote_line_choice WHERE quote = $quote;
             FOR $line IN (
                 SELECT * FROM quote_line
                 WHERE quote = $quote
                   AND ((optional ?? false) = false OR record::id(id) IN $added)
                 ORDER BY position
             ) {{
                 CREATE sales_order_line SET
                     sales_order = type::record('sales_order', $id), position = $line.position,
                     panel = $line.panel, product = $line.product, variant = $line.variant,
                     description = $line.description, qty = $line.qty, unit = $line.unit,
                     unit_price = $line.unit_price, discount = $line.discount,
                     vat_code = $line.vat_code, vat_rate = $line.vat_rate;
             }};
             IF count(SELECT id FROM sales_order_line WHERE sales_order = type::record('sales_order', $id)) = 0 {{
                 THROW '{{\"code\":\"sales.nothing_to_order\"}}'
             }};"
        ))
        .bind("company", company)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("from", quote_id.to_string())
        .bind("id", id.clone())
        .bind("by", by.to_string())
        .run()
        .await?;
    xlarge_platform::utm::copy(handle, "quote", quote_id, "order", &id).await?;
    get(ctx, &id).await
}

/// Refused unless the order is a draft, in words, before the database says
/// the same thing in its own.
pub(super) fn a_draft(row: &OrderRow) -> Result<()> {
    if row.state == "draft" {
        Ok(())
    } else {
        Err(AppError::new("sales.order_not_draft")
            .with("state", format!("sales.order_state.{}", row.state))
            .on_field("state"))
    }
}

/// Change what was mentioned on a draft order, at the version read.
pub async fn update(ctx: &Ctx, change: OrderChange) -> Result<Order> {
    let handle = ctx.handle();
    let before = row(handle, &change.id).await?;
    a_draft(&before)?;
    let partner = match &change.partner {
        Some(partner) => Some(customer_named(handle, partner).await?),
        None => None,
    };
    let currency = match &change.currency {
        Some(currency) => Some(currency_named(handle, Some(currency), &base_of(ctx).await?).await?),
        None => None,
    };
    // A person who may sign in to this workspace, by the address they sign in
    // with.
    let salesperson = match change.salesperson.as_deref().map(str::trim) {
        Some(email) if !email.is_empty() => Some(
            xlarge_platform::identity::get_user(handle, email)
                .await
                .map_err(|_| {
                    AppError::not_found("sales.no_such_person")
                        .with("email", email)
                        .on_field("salesperson")
                })?
                .id,
        ),
        _ => None,
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "UPDATE type::record('sales_order', $id) SET
                 partner = IF $partner = NONE THEN partner ELSE type::record('partner', $partner) END,
                 currency = $currency ?? currency,
                 note = IF $set_note THEN $note ELSE note END,
                 salesperson = IF ($salesperson ?? NONE) = NONE THEN salesperson
                               ELSE type::record('app_user', $salesperson) END,
                 version = version + 1
             WHERE version = $version AND {READ_IN}
             RETURN VALUE record::id(id)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("salesperson", salesperson))
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("partner", partner))
        .bind(("currency", currency))
        .bind(("set_note", change.note.is_some()))
        .bind(("note", tidy(change.note.flatten())))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    if change.currency.is_some() && before.prepayment_state.as_deref() == Some("due") {
        crate::prepay::refresh_advance(ctx, &change.id).await;
    }
    get(ctx, &change.id).await
}

/// A draft takes a line, and so does a confirmed order (spec 178, A40: a
/// re-invoiced expense). A cancelled order does not.
fn takes_a_line(row: &OrderRow) -> Result<()> {
    if row.state == "draft" || row.state == "confirmed" {
        Ok(())
    } else {
        Err(AppError::new("sales.order_not_draft")
            .with("state", format!("sales.order_state.{}", row.state))
            .on_field("state"))
    }
}

/// A line added to a draft or a confirmed order, filled in the way a quote's is.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<OrderLineView> {
    let handle = ctx.handle();
    let prepared = prepare_line(ctx, input).await?;
    add_lines(handle, std::slice::from_ref(&prepared))
        .run()
        .await?;
    lines_added(ctx, &prepared.order).await?;
    line(ctx, &prepared.id).await
}

#[derive(serde::Serialize)]
pub(crate) struct PreparedLine {
    pub id: String,
    order: String,
    pub state: String,
    panel: Option<String>,
    product: Option<String>,
    variant: Option<String>,
    description: String,
    qty: Decimal,
    unit: Option<String>,
    pub unit_price: Decimal,
    discount: Decimal,
    vat_code: String,
    vat_rate: Decimal,
}

/// The order supplies the position in the transaction that adds the lines.
/// An empty order has no maximum position.
pub(crate) fn add_lines<'a>(handle: &'a Handle, lines: &[PreparedLine]) -> Guarded<'a> {
    handle
        .guarded(
            "FOR $l IN $sales_lines {
                LET $target = type::record('sales_order', $l.order);
                IF (SELECT VALUE state FROM ONLY $target) != $l.state {
                    THROW '{\"code\":\"sales.stale\",\"field\":\"version\"}'
                };
                LET $positions = SELECT VALUE position FROM sales_order_line WHERE sales_order = $target;
                LET $next = IF array::len($positions) = 0 THEN 1 ELSE math::max($positions) + 1 END;
                CREATE type::record('sales_order_line', $l.id) SET
                    sales_order = $target, position = $next,
                    panel = IF $l.panel THEN type::record('test_panel', $l.panel) ELSE NONE END,
                    product = IF $l.product THEN type::record('product', $l.product) ELSE NONE END,
                    variant = IF $l.variant THEN type::record('product_variant', $l.variant) ELSE NONE END,
                    description = $l.description, qty = type::decimal($l.qty), unit = $l.unit ?? NONE,
                    unit_price = type::decimal($l.unit_price), discount = type::decimal($l.discount),
                    vat_code = $l.vat_code, vat_rate = type::decimal($l.vat_rate);
            };",
        )
        .bind("sales_lines", lines)
}

pub(crate) async fn prepare_line(ctx: &Ctx, input: NewLine) -> Result<PreparedLine> {
    let handle = ctx.handle();
    let line_id = ids::new_id();
    let order = row(handle, &input.id).await?;
    takes_a_line(&order)?;
    let item = item_named(
        ctx,
        input.panel.as_deref(),
        input.product.as_deref(),
        input.variant.as_deref(),
    )
    .await?;
    a_quantity(input.qty, item.as_ref().is_some_and(|item| item.panel))?;
    let description = tidy(input.description)
        .or_else(|| {
            item.as_ref()
                .map(|item| format!("{} {}", item.code, item.name))
        })
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let base = base_of(ctx).await?;
    let unit_price = crate::prices::unit_price(
        ctx,
        input.unit_price,
        &order.currency,
        &base,
        item.as_ref(),
        &order.partner,
        input.qty,
    )
    .await?;
    a_price(unit_price)?;
    let discount = input.discount.unwrap_or(Decimal::ZERO);
    a_discount(discount)?;
    let vat_code = required_vat(
        tidy(input.vat_code).or_else(|| item.as_ref().and_then(|item| item.vat.clone())),
    )?;
    let vat = vat_named(handle, &vat_code).await?;
    let unit = tidy(input.unit).or_else(|| item.as_ref().and_then(|item| item.unit.clone()));
    let (panel, product, variant) = match &item {
        Some(item) if item.panel => (Some(item.id.clone()), None, None),
        Some(item) => (None, Some(item.id.clone()), item.variant.clone()),
        None => (None, None, None),
    };
    Ok(PreparedLine {
        id: line_id,
        order: order.id,
        state: order.state,
        panel,
        product,
        variant,
        description,
        qty: input.qty,
        unit,
        unit_price,
        discount,
        vat_code: vat.code,
        vat_rate: vat.rate,
    })
}

pub(super) async fn line_row(handle: &Handle, id: &str) -> Result<LineRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM type::record('sales_order_line', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LineRow> = response.take(0).map_err(AppError::from)?;
    let found = found.ok_or_else(|| AppError::not_found("sales.line_not_found"))?;
    let mut lines = crate::actions::named_variants(handle, vec![found]).await?;
    Ok(lines.remove(0))
}

/// One line, what it comes to, and the order it is on.
pub async fn line(ctx: &Ctx, id: &str) -> Result<OrderLineView> {
    let handle = ctx.handle();
    let row = line_row(handle, id).await?;
    let order = get(ctx, &row.quote).await?;
    let line = order
        .lines
        .into_iter()
        .find(|line| line.row.id == row.id)
        .ok_or_else(|| AppError::not_found("sales.line_not_found"))?;
    Ok(OrderLineView {
        line,
        order_ref: vec![QuoteRef {
            id: order.row.id,
            label: order.row.code.clone(),
        }],
        order_code: order.row.code,
        draft: order.draft,
        confirmed: order.confirmed,
        vat_editable: order.confirmed,
        read_only: order.cancelled,
        cancelled: order.cancelled,
    })
}

/// An order as a screen reads it: each line's margin filled from the cost port.
pub(super) async fn shown(ctx: &Ctx, mut order: Order) -> Result<Order> {
    if !order.lines.is_empty()
        && (order.row.prepayment_state.is_some()
            || (order.cancelled && crate::prepay::is_wired() && ctx.workspace_has("payment")))
    {
        order.instructions = crate::prepay::instructions(ctx, &order.row.id).await?;
    }
    if order.confirmed {
        let restrictions = crate::billing::restrictions(ctx, &order.row.id).await?;
        order.cancellable &= !restrictions.shipped;
    }
    crate::cost::fill(ctx, &order.row.currency, &mut order.lines).await?;
    Ok(order)
}

/// One line as its screen reads it. The cost is in the order's currency.
/// The line's `quote` field is the order's id: the projection aliases it so.
pub(super) async fn shown_line(ctx: &Ctx, mut view: OrderLineView) -> Result<OrderLineView> {
    if view.confirmed
        && crate::billing::restrictions(ctx, &view.line.row.quote)
            .await?
            .invoiced
    {
        view.vat_editable = false;
        view.read_only = true;
    }
    let currency = row(ctx.handle(), &view.line.row.quote).await?.currency;
    crate::cost::fill(ctx, &currency, std::slice::from_mut(&mut view.line)).await?;
    Ok(view)
}

/// An answer that leads the client to an order's own screen next.
pub(super) fn leading_to(order: &Order) -> Result<serde_json::Value> {
    let mut answer = out(order)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:sales.order",
        "about": { "id": order.row.id },
    });
    Ok(answer)
}

/// Change what was mentioned on a line. A draft changes freely. A confirmed
/// order changes only the line's VAT (spec 178, A40). Anything else, and a
/// cancelled order, is refused.
pub async fn update_line(ctx: &Ctx, change: LineChange) -> Result<Order> {
    let handle = ctx.handle();
    let before = line_row(handle, &change.id).await?;
    let order = row(handle, &before.quote).await?;
    let vat_only = change.vat_code.is_some()
        && change.description.is_none()
        && change.qty.is_none()
        && change.unit.is_none()
        && change.unit_price.is_none()
        && change.discount.is_none()
        && change.dropship.is_none();
    if !(order.state == "confirmed" && vat_only) {
        a_draft(&order)?;
    }
    if let Some(qty) = change.qty {
        a_quantity(qty, before.kind == "panel")?;
    }
    if let Some(price) = change.unit_price {
        a_price(price)?;
    }
    if let Some(discount) = change.discount {
        a_discount(discount)?;
    }
    let vat = match &change.vat_code {
        Some(code) => Some(vat_named(handle, code).await?),
        None => None,
    };
    let description = match change.description {
        Some(text) if text.trim().is_empty() => {
            return Err(AppError::new("field.required").on_field("description"));
        }
        other => other.map(|text| text.trim().to_string()),
    };
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('sales_order_line', $id) SET
                 description = $description ?? description,
                 qty = $qty ?? qty,
                 unit = IF $set_unit THEN $unit ELSE unit END,
                 unit_price = $unit_price ?? unit_price,
                 discount = $discount ?? discount,
                 vat_code = $vat_code ?? vat_code,
                 vat_rate = $vat_rate ?? vat_rate,
                 dropship = IF $set_dropship THEN $dropship ELSE dropship END,
                 version = version + 1
             WHERE version = $version
             RETURN VALUE record::id(id)",
        )
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("description", description))
        .bind(("qty", change.qty))
        .bind(("set_unit", change.unit.is_some()))
        .bind(("unit", tidy(change.unit.flatten())))
        .bind(("unit_price", change.unit_price))
        .bind(("discount", change.discount))
        .bind(("vat_code", vat.as_ref().map(|rate| rate.code.clone())))
        .bind(("vat_rate", vat.as_ref().map(|rate| rate.rate)))
        .bind(("set_dropship", change.dropship.is_some()))
        .bind(("dropship", change.dropship.unwrap_or(false)))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    if order.state == "draft" {
        lines_changed(ctx, &order).await?;
    }
    get(ctx, &before.quote).await
}

/// Take a line off a draft order.
pub async fn remove_line(ctx: &Ctx, id: &str) -> Result<Order> {
    let handle = ctx.handle();
    let before = line_row(handle, id).await?;
    let order = row(handle, &before.quote).await?;
    a_draft(&order)?;
    handle
        .conn()
        .query("DELETE type::record('sales_order_line', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    lines_changed(ctx, &order).await?;
    get(ctx, &before.quote).await
}

/// What follows new lines, once they are written. A carrier's rule follows
/// the goods while the order is still a draft (spec 178, A35), and so does an
/// advance already asked for.
pub(crate) async fn lines_added(ctx: &Ctx, order: &str) -> Result<()> {
    let order = row(ctx.handle(), order).await?;
    if order.state == "draft" {
        lines_changed(ctx, &order).await?;
    }
    Ok(())
}

async fn lines_changed(ctx: &Ctx, order: &OrderRow) -> Result<()> {
    reprice_delivery(ctx, &order.id).await?;
    if order.prepayment_state.as_deref() == Some("due") {
        crate::prepay::refresh_advance(ctx, &order.id).await;
    }
    Ok(())
}

/// Move the delivery line to the carrier's rule, once, on the line already
/// there. A confirmed order is left alone: what was confirmed is what is
/// delivered. No wired rule, and no shipping line, writes nothing.
async fn reprice_delivery(ctx: &Ctx, order: &str) -> Result<()> {
    let handle = ctx.handle();
    let Some(priced) = crate::delivery_fee::ask(ctx, order).await? else {
        return Ok(());
    };
    let current = match line_row(handle, &priced.line).await {
        Ok(row) => row,
        Err(err) if err.code == "sales.line_not_found" => return Ok(()),
        Err(err) => return Err(err),
    };
    // Keep the version when both prices round to the same minor unit.
    let places = crate::actions::places_of(handle, &row(handle, order).await?.currency).await?;
    let current_price = xlarge_platform::money::Rounding::HalfUp.apply(current.unit_price, places);
    let next_price = xlarge_platform::money::Rounding::HalfUp.apply(priced.unit_price, places);
    if current_price == next_price {
        return Ok(());
    }
    handle
        .conn()
        .query(
            "UPDATE type::record('sales_order_line', $id) SET
                 unit_price = $price, version = version + 1",
        )
        .bind(("id", priced.line))
        .bind(("price", priced.unit_price))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

pub(crate) fn required_vat(code: Option<String>) -> Result<String> {
    code.ok_or_else(|| AppError::new("sales.vat_required").on_field("vatCode"))
}
