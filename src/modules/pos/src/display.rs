//! The customer display: a second screen of the till's current sale, read-only,
//! updated live through the follow bus (spec 178).

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::counter;
use crate::model::CustomerDisplay;

/// Point this till's customer display at a draft, or clear it. The follow
/// bus watches the display row, so a second screen re-reads when this runs. A
/// draft that is gone by now is not shown: whoever took it away shows its own.
pub(crate) async fn show(handle: &Handle, till: &str, sale: Option<&str>) -> Result<()> {
    let till = till.rsplit(':').next().unwrap_or(till).to_string();
    handle
        .guarded(
            "LET $shown = IF $sale THEN type::record('pos_sale', $sale) ELSE NONE END;
             UPDATE type::record('pos_display', $till) SET
                 sale = $shown, version = version + 1
                 WHERE $shown = NONE OR record::exists($shown);",
        )
        .bind("till", till)
        .bind("sale", sale.map(str::to_string))
        .run()
        .await?;
    Ok(())
}

/// The till's current draft, its lines and its total. Empty while nothing is
/// being rung up.
pub async fn customer_display(ctx: &Ctx, till: &str) -> Result<CustomerDisplay> {
    let till_id = till.rsplit(':').next().unwrap_or(till);
    let till = counter::till(ctx.handle(), till_id).await?;
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT IF sale = NONE THEN NONE ELSE record::id(sale) END AS sale,
                 version
             FROM type::record('pos_display', $id)",
        )
        .bind(("id", till.id.clone()))
        .await
        .map_err(AppError::from)?;
    let row: Option<DisplayRow> = response.take(0).map_err(AppError::from)?;
    let (sale_id, version) = match row {
        Some(row) => (row.sale, row.version),
        None => (None, 1),
    };
    let (currency, _) = currency(ctx).await?;
    let Some(sale_id) = sale_id.filter(|id| !id.is_empty()) else {
        return Ok(CustomerDisplay {
            id: till.id.clone(),
            till: till.id,
            till_name: till.name,
            sale: None,
            items: Vec::new(),
            gross: Decimal::ZERO,
            currency,
            empty: true,
            version,
        });
    };
    let sale = counter::sale(ctx, &sale_id).await?;
    let empty = sale.views.is_empty();
    Ok(CustomerDisplay {
        id: till.id.clone(),
        till: till.id,
        till_name: till.name,
        sale: Some(sale.row.id),
        items: sale.views,
        gross: sale.due,
        currency: sale.currency,
        empty,
        version,
    })
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct DisplayRow {
    sale: Option<String>,
    version: i64,
}

async fn currency(ctx: &Ctx) -> Result<(String, u32)> {
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let places = xlarge_module_currency::published::by_code(ctx.handle(), &base)
        .await?
        .map_or(2, |currency| u32::try_from(currency.places).unwrap_or(2));
    Ok((base, places))
}
