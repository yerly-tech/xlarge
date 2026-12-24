use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{LineChange, LinePrice, LineRow, LineView, NewLine, Quote, QuoteRef, QuoteRow};

use super::{
    Item, LINE_FIELDS, a_discount, a_draft, a_price, a_quantity, base_of, get, item_named, label,
    mark_included, named_variants, out, row, tidy, vat_named,
};

/// The draft quote a line is for, and what the line offers.
async fn offered(ctx: &Ctx, input: &NewLine) -> Result<(QuoteRow, Option<Item>)> {
    let quote = row(ctx.handle(), &input.id).await?;
    a_draft(&quote)?;
    let item = item_named(
        ctx,
        input.panel.as_deref(),
        input.product.as_deref(),
        input.variant.as_deref(),
    )
    .await?;
    a_quantity(input.qty, item.as_ref().is_some_and(|item| item.panel))?;
    Ok((quote, item))
}

/// A line's unit price: the one typed, or the one the customer's prices give.
async fn priced(
    ctx: &Ctx,
    input: &NewLine,
    quote: &QuoteRow,
    item: Option<&Item>,
) -> Result<Decimal> {
    let base = base_of(ctx).await?;
    let unit_price = crate::prices::unit_price(
        ctx,
        input.unit_price,
        &quote.currency,
        &base,
        item,
        &quote.partner,
        input.qty,
    )
    .await?;
    a_price(unit_price)?;
    Ok(unit_price)
}

/// What `add_line` would write this line at, and the number of the quote it
/// would go on. Nothing is written: a person reads it on the assistant's card
/// before they press. A line nobody can price yet has no price here, and
/// `add_line` refuses it.
pub async fn line_price(ctx: &Ctx, input: NewLine) -> Result<LinePrice> {
    let (quote, item) = offered(ctx, &input).await?;
    let unit_price = match priced(ctx, &input, &quote, item.as_ref()).await {
        Ok(price) => Some(price),
        Err(err) if err.code == "sales.price_required" => None,
        Err(err) => return Err(err),
    };
    Ok(LinePrice {
        quote_label: label(&quote.code, quote.revision),
        unit_price,
        currency: quote.currency,
    })
}

/// A line added to a draft quote. A panel's or a product's words, unit, list
/// price and VAT rate fill in what was left out; the list price only when the
/// quote is in the workspace's own currency, which a list price is in. Answers
/// with the line; the quote's screen is read again after it.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<LineView> {
    let handle = ctx.handle();
    let line_id = ids::new_id();
    let (quote, item) = offered(ctx, &input).await?;
    let description = tidy(input.description.clone())
        .or_else(|| {
            item.as_ref()
                .map(|item| format!("{} {}", item.code, item.name))
        })
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let unit_price = priced(ctx, &input, &quote, item.as_ref()).await?;
    let discount = input.discount.unwrap_or(Decimal::ZERO);
    a_discount(discount)?;
    let vat_code = tidy(input.vat_code)
        .or_else(|| item.as_ref().and_then(|item| item.vat.clone()))
        .ok_or_else(|| AppError::new("sales.vat_required").on_field("vatCode"))?;
    let vat = vat_named(handle, &vat_code).await?;
    let unit = tidy(input.unit).or_else(|| item.as_ref().and_then(|item| item.unit.clone()));
    let (panel, product, variant) = match &item {
        Some(item) if item.panel => (Some(item.id.clone()), None, None),
        Some(item) => (None, Some(item.id.clone()), item.variant.clone()),
        None => (None, None, None),
    };
    handle
        .conn()
        .query(
            // `math::max` of nothing is -Infinity, not NONE (measured on
            // surrealdb 3.3.0), so an empty quote is asked about first.
            "LET $taken = SELECT VALUE position FROM quote_line
                 WHERE quote = type::record('quote', $quote);
             LET $next = IF array::len($taken) = 0 THEN 1 ELSE math::max($taken) + 1 END;
             CREATE type::record('quote_line', $id) SET
                 quote = type::record('quote', $quote), position = $next,
                 panel = IF $panel = NONE THEN NONE ELSE type::record('test_panel', $panel) END,
                 product = IF $product = NONE THEN NONE ELSE type::record('product', $product) END,
                 variant = IF $variant = NONE THEN NONE
                           ELSE type::record('product_variant', $variant) END,
                 description = $description, qty = $qty, unit = $unit,
                 unit_price = $unit_price, discount = $discount,
                 vat_code = $vat_code, vat_rate = $vat_rate, optional = false;",
        )
        .bind(("id", line_id.clone()))
        .bind(("quote", quote.id.clone()))
        .bind(("panel", panel))
        .bind(("product", product))
        .bind(("variant", variant))
        .bind(("description", description))
        .bind(("qty", input.qty))
        .bind(("unit", unit))
        .bind(("unit_price", unit_price))
        .bind(("discount", discount))
        .bind(("vat_code", vat.code))
        .bind(("vat_rate", vat.rate))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    line(handle, &line_id).await
}

pub(crate) async fn line_row(handle: &Handle, id: &str) -> Result<LineRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM type::record('quote_line', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LineRow> = response.take(0).map_err(AppError::from)?;
    let found = found.ok_or_else(|| AppError::not_found("sales.line_not_found"))?;
    let found = named_variants(handle, vec![found]).await?;
    let mut lines = mark_included(handle, found).await?;
    Ok(lines.remove(0))
}

/// One line, what it comes to, and the quote it is on.
pub async fn line(handle: &Handle, id: &str) -> Result<LineView> {
    let row = line_row(handle, id).await?;
    let quote = get(handle, &row.quote).await?;
    let line = quote
        .lines
        .into_iter()
        .find(|line| line.row.id == row.id)
        .ok_or_else(|| AppError::not_found("sales.line_not_found"))?;
    Ok(LineView {
        line,
        quote_ref: vec![QuoteRef {
            id: quote.row.id,
            label: quote.label.clone(),
        }],
        quote_label: quote.label,
        draft: quote.draft,
    })
}

/// An answer that leads the client to a quote's own screen next.
pub(super) fn leading_to(quote: &Quote) -> Result<serde_json::Value> {
    let mut answer = out(quote)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:sales.quote",
        "about": { "id": quote.row.id },
    });
    Ok(answer)
}

/// Change what was mentioned on a line of a draft quote.
pub async fn update_line(handle: &Handle, change: LineChange) -> Result<Quote> {
    let before = line_row(handle, &change.id).await?;
    a_draft(&row(handle, &before.quote).await?)?;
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
            "UPDATE type::record('quote_line', $id) SET
                 description = $description ?? description,
                 qty = $qty ?? qty,
                 unit = IF $set_unit THEN $unit ELSE unit END,
                 unit_price = $unit_price ?? unit_price,
                 discount = $discount ?? discount,
                 vat_code = $vat_code ?? vat_code,
                 vat_rate = $vat_rate ?? vat_rate,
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
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    if changed.is_empty() {
        return Err(AppError::conflict("sales.stale").on_field("version"));
    }
    get(handle, &before.quote).await
}

/// Take a line off a draft quote.
pub async fn remove_line(handle: &Handle, id: &str) -> Result<Quote> {
    let before = line_row(handle, id).await?;
    a_draft(&row(handle, &before.quote).await?)?;
    handle
        .conn()
        .query(
            "DELETE quote_line_choice WHERE line = type::record('quote_line', $id);
             DELETE type::record('quote_line', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    get(handle, &before.quote).await
}
