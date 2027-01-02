//! Writing an order: creating, changing, locking and moving it between states.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{approval, ids, series};

use super::{
    SERIES, approve_again, ask_for_approval, base_of, currency_named, get, money, places_of,
    refused_while_locked, row, stale, supplier_named, tidy, vat_named,
};
use crate::blankets::RELEASE_ORDER;
use crate::model::{At, NewOrder, Order, OrderChange};

/// The quantity a bill may cover, at the order's version: `ordered` or
/// `received` (spec 178).
pub async fn set_billing(ctx: &Ctx, input: crate::model::NewBilling) -> Result<Order> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    stale(&found, input.version)?;
    refused_while_locked(&found)?;
    super::not_cancelled(&found.state)?;
    if !matches!(input.billing.as_str(), "ordered" | "received") {
        return Err(AppError::new("purchase.bad_billing").on_field("billing"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $kept = (UPDATE type::record('purchase_order', $id) SET
                 billing = $billing, version = version + 1
             WHERE version = $version AND (locked ?? false) = false AND {READ_IN} RETURN VALUE id);
             IF array::len($kept) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("version", input.version)
        .bind("billing", input.billing)
        .run()
        .await?;
    get(handle, &found.id).await
}

/// The order's terms and lines stay as they are (spec 178).
pub async fn lock(ctx: &Ctx, at: At) -> Result<Order> {
    hold(ctx, at, true).await
}

/// The order can be changed again.
pub async fn unlock(ctx: &Ctx, at: At) -> Result<Order> {
    hold(ctx, at, false).await
}

async fn hold(ctx: &Ctx, at: At, locked: bool) -> Result<Order> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    stale(&found, at.version)?;
    super::not_cancelled(&found.state)?;
    if found.locked == locked {
        return Err(AppError::new(if locked {
            "purchase.locked"
        } else {
            "purchase.not_locked"
        })
        .on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $kept = (UPDATE type::record('purchase_order', $id) SET
                 locked = $locked, version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($kept) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("version", at.version)
        .bind("locked", locked)
        .run()
        .await?;
    get(handle, &found.id).await
}

/// The series this company numbers orders from. The first company keeps the
/// key already printed. Another company counts from one, on its own key.
async fn the_series(handle: &Handle, company: &str) -> Result<String> {
    let key = company::series_key(SERIES, company);
    series::ensure(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: "SAS-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    Ok(key)
}

/// A new draft order with a supplier (docs/invariants.md 329).
pub async fn create(ctx: &Ctx, input: NewOrder) -> Result<Order> {
    create_in(ctx, input, None).await
}

/// [`create`] in the company of the record the order is written from.
pub(crate) async fn create_in(ctx: &Ctx, input: NewOrder, company: Option<&str>) -> Result<Order> {
    let handle = ctx.handle();
    let partner = supplier_named(handle, &input.partner).await?;
    let base = base_of(ctx).await?;
    let currency = currency_named(handle, input.currency.as_deref(), &base).await?;
    let id = write_order(
        ctx,
        OrderDraft {
            partner: &partner,
            currency: &currency,
            note: tidy(input.note),
            dropship: false,
            service: false,
            origin: None,
            company,
        },
    )
    .await?;
    get(handle, &id).await
}

/// The fields of a new order. `company` copies another document's company;
/// none stores the session's company.
pub(crate) struct OrderDraft<'a> {
    pub(crate) partner: &'a str,
    pub(crate) currency: &'a str,
    pub(crate) note: Option<String>,
    pub(crate) dropship: bool,
    pub(crate) service: bool,
    pub(crate) origin: Option<String>,
    pub(crate) company: Option<&'a str>,
}

/// The order's own row, numbered in the transaction that writes it.
pub(crate) async fn write_order(ctx: &Ctx, draft: OrderDraft<'_>) -> Result<String> {
    let id = ids::new_id();
    let write = prepare_order(ctx, draft, &id).await?;
    let _one_at_a_time = series::hold(ctx.handle()).await;
    write.run().await?;
    Ok(id)
}

/// Include a source document's lines and link in the same numbered write.
pub(crate) async fn prepare_order<'a>(
    ctx: &'a Ctx,
    draft: OrderDraft<'_>,
    id: &str,
) -> Result<xlarge_platform::db::Guarded<'a>> {
    let handle = ctx.handle();
    let OrderDraft {
        partner,
        currency,
        note,
        dropship,
        service,
        origin,
        company,
    } = draft;
    let company = company::write_company(handle, company)?;
    let key = the_series(handle, &company).await?;
    let period = series::period_now(handle, &key, ctx.timezone()).await?;
    let take = series::taking(&key, &period, "code")?;
    Ok(handle
        .guarded(format!(
            "{take}
             CREATE type::record('purchase_order', $id) SET
                 company = type::record('company', $company),
                 code = $code, partner = type::record('partner', $partner),
                 currency = $currency, note = $note ?? NONE, state = 'draft',
                 dropship = $dropship, service = $service, origin = $origin ?? NONE,
                 created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.to_string())
        .bind("company", company)
        .bind("partner", partner.to_string())
        .bind("currency", currency.to_string())
        .bind("note", note)
        .bind("dropship", dropship)
        .bind("service", service)
        .bind("origin", tidy(origin))
        .bind("by", ctx.principal().user.clone()))
}

/// A purchase order for one subcontracting fee (spec 178, C27).
///
/// One service line, at the fee given, in the workspace's currency. The
/// line's VAT rate is a placeholder of nought (`KDV0A`): the supplier's
/// invoice carries the VAT. The fee typed in is kept. A blanket or a
/// supplier price does not replace it. The order is `company`'s. Answers its id.
pub async fn prepare_service<'a>(
    ctx: &'a Ctx,
    partner: &str,
    sku: &str,
    qty: Decimal,
    unit_price: Decimal,
    origin: &str,
    company: &str,
) -> Result<(String, xlarge_platform::db::Guarded<'a>)> {
    if qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    if unit_price < Decimal::ZERO {
        return Err(AppError::new("purchase.price_below_zero").on_field("unitPrice"));
    }
    let handle = ctx.handle();
    let partner = supplier_named(handle, partner).await?;
    let product = xlarge_module_products::published::by_sku(handle, sku.trim())
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    let kind = xlarge_module_products::published::kind_of(handle, &product.id).await?;
    if kind.as_deref() != Some("service") {
        return Err(AppError::new("purchase.service_line_needs_a_service").on_field("product"));
    }
    let base = base_of(ctx).await?;
    let places = places_of(handle, &base).await?;
    let price = money(unit_price, places);
    let unit = xlarge_module_products::published::unit_code(handle, &product.id).await?;
    let vat = vat_named(handle, "KDV0A").await?;
    let id = ids::new_id();
    let order = prepare_order(
        ctx,
        OrderDraft {
            partner: &partner,
            currency: &base,
            note: None,
            dropship: false,
            service: true,
            origin: Some(origin.to_string()),
            company: Some(company),
        },
        &id,
    )
    .await?;
    let write = order
        .and(
            "CREATE purchase_order_line SET
                 purchase_order = type::record('purchase_order', $id), position = 1,
                 product = type::record('product', $product), description = $description,
                 qty = type::decimal($qty), unit = $unit ?? NONE,
                 unit_price = type::decimal($unit_price), discount = 0dec,
                 vat_code = $vat_code, vat_rate = type::decimal($vat_rate);",
        )
        .bind("product", product.id)
        .bind("description", format!("{} {}", product.sku, product.name))
        .bind("qty", qty.to_string())
        .bind("unit", unit)
        .bind("unit_price", price.to_string())
        .bind("vat_code", vat.code)
        .bind("vat_rate", vat.rate.to_string());
    Ok((id, write))
}

/// Change an order's supplier, currency or note: on a draft, or on an approved
/// order, which then waits again when its supplier or currency changed.
pub async fn update(ctx: &Ctx, change: OrderChange) -> Result<Order> {
    let handle = ctx.handle();
    let found = row(handle, &change.id).await?;
    stale(&found, change.version)?;
    refused_while_locked(&found)?;
    if !matches!(found.state.as_str(), "draft" | "approved") {
        return Err(AppError::new("purchase.order_not_open").on_field("state"));
    }
    let partner = match change.partner.as_deref() {
        Some(partner) => Some(supplier_named(handle, partner).await?),
        None => None,
    };
    let currency = match change.currency.as_deref() {
        Some(currency) => Some(currency_named(handle, Some(currency), &base_of(ctx).await?).await?),
        None => None,
    };
    if change.supplier_despatch.is_some() && !found.dropship {
        return Err(AppError::new("purchase.not_a_dropship").on_field("supplierDespatch"));
    }
    let despatch = tidy(change.supplier_despatch.clone());
    if change.supplier_despatch.is_some() && despatch.is_none() {
        return Err(AppError::new("purchase.despatch_required").on_field("supplierDespatch"));
    }
    let costs_moved = partner
        .as_ref()
        .is_some_and(|partner| *partner != found.partner)
        || currency
            .as_ref()
            .is_some_and(|currency| *currency != found.currency);
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('purchase_order', $id) SET
                 partner = IF ($partner ?? NONE) = NONE THEN partner
                           ELSE type::record('partner', $partner) END,
                 currency = $currency ?? currency,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 supplier_despatch = IF $set_despatch THEN $despatch ?? NONE ELSE supplier_despatch END,
                 version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("partner", partner)
        .bind("currency", currency)
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("set_despatch", change.supplier_despatch.is_some())
        .bind("despatch", despatch)
        .run()
        .await?;
    if costs_moved {
        approve_again(ctx, &found.id).await?;
    }
    get(handle, &found.id).await
}

/// Store the supplier's e-despatch number (spec 178, C18). The supplier
/// issues it. This only keeps the number, and it still can after the order
/// is locked, because the number arrives with the goods.
pub async fn note_despatch(ctx: &Ctx, order_id: &str, number: &str) -> Result<Order> {
    let handle = ctx.handle();
    let found = row(handle, order_id).await?;
    if !found.dropship {
        return Err(AppError::new("purchase.not_a_dropship").on_field("supplierDespatch"));
    }
    let number = tidy(Some(number.to_string()))
        .ok_or_else(|| AppError::new("purchase.despatch_required").on_field("supplierDespatch"))?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "UPDATE type::record('purchase_order', $id) SET
                 supplier_despatch = $number, version = version + 1
             WHERE {READ_IN};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id)
        .bind("number", number)
        .run()
        .await?;
    get(handle, order_id).await
}

/// Send a draft for approval.
pub async fn submit(ctx: &Ctx, at: At) -> Result<Order> {
    let order = get(ctx.handle(), &at.id).await?;
    stale(&order.row, at.version)?;
    if !order.draft {
        return Err(AppError::new("purchase.order_not_draft").on_field("state"));
    }
    ask_for_approval(ctx, &order).await?;
    get(ctx.handle(), &order.row.id).await
}

/// Take a waiting order back to draft. Whoever may change the order may, and
/// the request it waited on ends with it.
pub async fn withdraw(ctx: &Ctx, at: At) -> Result<Order> {
    set_state(ctx, at, "draft").await
}

/// Cancel an order before anything arrived for it, and the request it waited on.
pub async fn cancel(ctx: &Ctx, at: At) -> Result<Order> {
    set_state(ctx, at, "cancelled").await
}

async fn set_state(ctx: &Ctx, at: At, state: &str) -> Result<Order> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    stale(&found, at.version)?;
    let (open, companies) = company::bound(handle);
    // The mark comes first: an assignment reads the ones before it.
    handle
        .guarded(format!(
            "{RELEASE_ORDER}
             LET $changed = (UPDATE type::record('purchase_order', $id) SET
                 taken_back = IF state = 'waiting' AND request != NONE THEN {{
                     request: request, by: type::record('app_user', $by),
                     how: IF $state = 'cancelled' THEN 'cancelled' ELSE 'taken_back' END
                 }} ELSE taken_back END,
                 state = $state,
                 cancelled_on = IF $state = 'cancelled' THEN $today ELSE cancelled_on END,
                 request = IF $state = 'draft' THEN NONE ELSE request END,
                 version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("by", ctx.actor())
        .bind("version", at.version)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("state", state.to_string())
        .bind("today", ctx.today().to_string())
        .run()
        .await?;
    if let Some(request) = found
        .request
        .as_deref()
        .filter(|_| found.state == "waiting")
    {
        approval::note_taken_back(ctx, request).await;
    }
    get(handle, &found.id).await
}
