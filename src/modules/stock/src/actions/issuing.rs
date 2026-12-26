use rust_decimal::Decimal;
use xlarge_platform::approval::{self, Asking};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::Moving;

use super::moving::{Named, move_stock, named};

// ───────────────────────────── issuing ─────────────────────────────

/// Where an issue takes from, by id and as the person named it.
struct Shelf<'a> {
    product: &'a str,
    from: &'a str,
    lot: Option<&'a str>,
    place: &'a str,
    lot_code: Option<&'a str>,
}

/// What an issue of `input` that outlasted a crowd on its shelf is told, if
/// not busy (spec 141): the shortage, when the shelf now holds less than it
/// asks. Names resolved as the issue resolves them.
pub async fn after_the_crowd(handle: &Handle, input: &Moving) -> Result<Option<AppError>> {
    let named = named(handle, input).await?;
    let shelf = Shelf {
        product: &named.product,
        from: &named.from,
        lot: named.lot.as_deref(),
        place: &input.from,
        lot_code: input.lot.as_deref(),
    };
    Ok(short_after_the_crowd(handle, shelf, named.qty).await)
}

/// An issue that outlasted a crowd on its shelf (spec 141) is told what the
/// shelf now says: less than asked is the shortage the guard would have
/// thrown with no crowd; enough, or a reading that fails, leaves it busy.
async fn short_after_the_crowd(
    handle: &Handle,
    shelf: Shelf<'_>,
    qty: Decimal,
) -> Option<AppError> {
    let mut response = handle
        .conn()
        .query(
            // The sum of nothing is the integer 0, so it is cast.
            "RETURN <decimal> math::sum((SELECT VALUE qty FROM stock_on_hand
                 WHERE product = type::record('product', $product)
                   AND location = type::record('stock_location', $from)
                   AND owner = NONE
                   AND IF $lot THEN lot = type::record('stock_lot', $lot) ELSE true END))",
        )
        .bind(("product", shelf.product.to_string()))
        .bind(("from", shelf.from.to_string()))
        .bind(("lot", shelf.lot.map(str::to_string)))
        .await
        .ok()?;
    let held: Option<Decimal> = response.take(0).ok()?;
    let held = held.unwrap_or_default();
    if held >= qty {
        return None;
    }
    let short = match shelf.lot_code {
        Some(code) => AppError::new("stock.lot_would_go_negative").with("lot", code),
        None => AppError::new("stock.would_go_negative"),
    };
    Some(
        short
            .on_field("qty")
            .with("asked", qty)
            .with("available", held)
            .with("place", shelf.place),
    )
}

/// The subject a stock issue is approved under (spec 133): the owner gives it
/// a tier from the quantity that needs a second person's yes. With none, an
/// issue is given out at once, as before.
pub const ISSUING: &str = "stock.issuing";

/// Give stock out to work: at once, or — where the owner gave `ISSUING` a
/// tier as high as this quantity, in the product's own unit — asked of a
/// second person, the two lines written by the effect in `approvals.rs` in
/// the transaction that approves it. An issue to a customer is a delivery,
/// with its note and its books, and is not asked this way.
pub async fn issue(ctx: &Ctx, input: Moving) -> Result<serde_json::Value> {
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let handle = ctx.handle();
    let Named {
        product,
        from,
        to,
        lot,
        qty,
        unit,
    } = named(handle, &input).await?;
    if !approval::applies(handle, ISSUING, None, qty).await? {
        let (place, lot_code) = (input.from.clone(), input.lot.clone());
        let rows = match move_stock(
            handle,
            &ctx.principal().user,
            "issue",
            input,
            &ctx.today().to_string(),
        )
        .await
        {
            Err(busy) if busy.code == "db.busy" => {
                let shelf = Shelf {
                    product: &product,
                    from: &from,
                    lot: lot.as_deref(),
                    place: &place,
                    lot_code: lot_code.as_deref(),
                };
                return Err(short_after_the_crowd(handle, shelf, qty)
                    .await
                    .unwrap_or(busy));
            }
            other => other?,
        };
        return serde_json::to_value(rows).map_err(|_| AppError::internal("action.bad_output"));
    }
    if location_kind(handle, &to).await?.as_deref() == Some("customer") {
        return Err(AppError::new("stock.issue_to_a_customer").on_field("to"));
    }
    // The request waits in the company whose shelf it takes from.
    let company = place_company(handle, &from).await?;
    let request = approval::ask_in(
        ctx,
        Asking {
            subject: "stock.issuing",
            transition: None,
            about: Some(&product),
            amount: Some(qty),
            action: "stock.issue",
            input: serde_json::json!({
                "product": product,
                "lot": lot,
                "from": from,
                "to": to,
                "qty": qty.to_string(),
                "unit": unit,
                "sku": input.sku.trim(),
                "reference": tidy(input.reference.clone()),
            }),
        },
        Some(&company),
    )
    .await?;
    Ok(approval::waiting_answer(
        ctx,
        &request,
        serde_json::json!({ "said": { "code": "stock.issue_waiting" } }),
    ))
}

async fn location_kind(handle: &Handle, location: &str) -> Result<Option<String>> {
    let rows: Vec<String> = handle
        .conn()
        .query("SELECT VALUE kind FROM type::record('stock_location', $l)")
        .bind(("l", location.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The company of a place's warehouse, or `company:the` when it has none.
pub(super) async fn place_company(handle: &Handle, location: &str) -> Result<String> {
    let rows: Vec<Option<String>> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(warehouse.company ?? type::record('company', 'the'))
             FROM type::record('stock_location', $l)",
        )
        .bind(("l", location.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .next()
        .flatten()
        .unwrap_or_else(|| xlarge_platform::identity::DEFAULT_COMPANY.to_string()))
}

pub(super) async fn to_is_internal(handle: &Handle, location: &str) -> Result<bool> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE kind FROM type::record('stock_location', $l)")
        .bind(("l", location.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows.first().and_then(|r| r.as_str()) == Some("internal"))
}
