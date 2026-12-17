//! Parts and labour lines written on an open service job.

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Job, LineGone, NewLabour, NewPart, Used};

use super::{at_places, job_row, may_work, places, still_open};

async fn add(ctx: &Ctx, id: &str, version: i64, line: Used) -> Result<Job> {
    let handle = ctx.handle();
    let job = job_row(handle, id).await?;
    may_work(ctx, &job)?;
    still_open(&job)?;
    handle
        .guarded(
            "LET $added = (UPDATE type::record('service_job', $id) SET
                 used += {
                     kind: $line.kind, product: $line.product ?? NONE, sku: $line.sku ?? NONE,
                     name: $line.name, qty: <decimal>$line.qty, price: <decimal>$line.price,
                     vat: $line.vat, rate: <decimal>$line.rate, chargeable: $line.chargeable
                 },
                 version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($added) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", id)
        .bind("version", version)
        .bind(
            "line",
            serde_json::json!({
                "kind": line.kind, "product": line.product, "sku": line.sku, "name": line.name,
                "qty": line.qty.to_string(), "price": line.price.to_string(), "vat": line.vat,
                "rate": line.rate.to_string(), "chargeable": line.chargeable,
            }),
        )
        .run()
        .await?;
    super::job(ctx, id).await
}

async fn vat_rate(handle: &Handle, code: &str) -> Result<(String, Decimal)> {
    let rate = xlarge_module_tax::published::by_code(handle, code)
        .await?
        .ok_or_else(|| {
            AppError::not_found("service.no_such_vat")
                .with("vat", code)
                .on_field("vat")
        })?;
    Ok((rate.code, rate.rate))
}

/// A part from the job's shelf: a product by its code, at its list price
/// and VAT rate unless others are given.
pub async fn add_part(ctx: &Ctx, input: NewPart) -> Result<Job> {
    let handle = ctx.handle();
    let job = job_row(handle, &input.id).await?;
    may_work(ctx, &job)?;
    still_open(&job)?;
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("service.bad_qty").on_field("qty"));
    }
    let found =
        xlarge_module_products::published::by_sku_or_barcode(handle, input.product.trim()).await?;
    let product = found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("service.no_such_product").on_field("product"))?;
    let (listed, listed_vat) = if ctx.workspace_has("sales") {
        xlarge_module_sales::published::list_price(handle, &product.id).await?
    } else {
        (None, None)
    };
    let price = input
        .price
        .or(listed)
        .ok_or_else(|| AppError::new("service.price_needed").on_field("price"))?;
    if price < Decimal::ZERO {
        return Err(AppError::new("service.bad_price").on_field("price"));
    }
    // The screen rounds the net. The row and the invoice keep the same places.
    let price = at_places(price, places(ctx).await?);
    let vat = tidy(input.vat)
        .or(listed_vat)
        .ok_or_else(|| AppError::new("service.vat_needed").on_field("vat"))?;
    let (vat, rate) = vat_rate(handle, &vat).await?;
    add(
        ctx,
        &input.id,
        input.version,
        Used {
            kind: "part".into(),
            product: Some(product.id),
            sku: Some(product.sku),
            name: product.name,
            qty: input.qty,
            price,
            vat,
            rate,
            chargeable: input.chargeable.unwrap_or(true),
        },
    )
    .await
}

/// Hours of labour, in quarters, at a rate.
pub async fn add_labour(ctx: &Ctx, input: NewLabour) -> Result<Job> {
    let four = Decimal::from(4);
    if input.hours <= Decimal::ZERO || (input.hours * four).fract() != Decimal::ZERO {
        return Err(AppError::new("service.bad_hours").on_field("hours"));
    }
    if input.rate < Decimal::ZERO {
        return Err(AppError::new("service.bad_price").on_field("rate"));
    }
    let rate_at_places = at_places(input.rate, places(ctx).await?);
    let name = input.description.trim().to_string();
    if name.is_empty() {
        return Err(AppError::new("field.required").on_field("description"));
    }
    let (vat, rate) = vat_rate(ctx.handle(), input.vat.trim()).await?;
    add(
        ctx,
        &input.id,
        input.version,
        Used {
            kind: "labour".into(),
            product: None,
            sku: None,
            name,
            qty: input.hours,
            price: rate_at_places,
            vat,
            rate,
            chargeable: input.chargeable.unwrap_or(true),
        },
    )
    .await
}

/// A line taken off an open job.
pub async fn remove_line(ctx: &Ctx, input: LineGone) -> Result<Job> {
    let handle = ctx.handle();
    let job = job_row(handle, &input.id).await?;
    may_work(ctx, &job)?;
    still_open(&job)?;
    let at = usize::try_from(input.position).unwrap_or(0);
    if at == 0 || at > job.used.len() {
        return Err(AppError::not_found("service.no_such_line").on_field("position"));
    }
    handle
        .guarded(
            "LET $gone = (UPDATE type::record('service_job', $id) SET
                 used = array::remove(used, $at), version = version + 1
             WHERE version = $version AND state IN ['planned', 'in_progress'] RETURN VALUE id);
             IF array::len($gone) = 0 { THROW '{\"code\":\"service.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("at", at - 1)
        .run()
        .await?;
    super::job(ctx, &input.id).await
}
