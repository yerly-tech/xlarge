//! A batch as a person reads it (spec 016): its screen, its label, and the
//! batches about to expire.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::SHELF_AND;

/// How many days ahead "expiring soon" looks: the previous system's window.
pub const SOON_DAYS: i64 = 30;

/// One batch: its product, its days, where it lies, and what happened to it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    pub id: String,
    pub code: String,
    pub sku: String,
    pub product_name: String,
    pub produced_on: Option<String>,
    pub expires_on: Option<String>,
    /// `usable` or `expired`, on the workspace's today.
    pub status: String,
    pub on_hand: Decimal,
    pub places: Vec<Lying>,
    pub events: Vec<Happened>,
    pub moves: Vec<Moved>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Lying {
    pub place: String,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Happened {
    pub at: String,
    pub what: String,
    pub note: Option<String>,
    pub by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Moved {
    pub at: String,
    pub place: String,
    pub qty: Decimal,
    pub reason: String,
    pub reference: Option<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Head {
    id: String,
    code: String,
    sku: String,
    product_name: String,
    produced_on: Option<String>,
    expires_on: Option<String>,
}

/// A place's path, as the other screens write it.
const PATH: &str = "array::join(array::filter([location.parent.parent.parent.code, \
                    location.parent.parent.code, location.parent.code, location.code], \
                    |$v| $v != NONE), ' / ')";

pub async fn batch(handle: &Handle, id: &str, today: &str) -> Result<Batch> {
    let (open, companies) = company::bound(handle);
    let bound_companies = companies.clone();
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $lot = type::record('stock_lot', $id);
             SELECT record::id(id) AS id, code, product.sku AS sku,
                    product.name AS product_name, produced_on, expires_on
                 FROM $lot;
             SELECT <string> at AS at, what, note, fn::named(by) AS by FROM stock_lot_event
                 WHERE lot = $lot ORDER BY at;
             SELECT <string> at AS at, {PATH} AS place, qty, reason, reference
                 FROM stock_move WHERE lot = $lot{READ_AND} ORDER BY at;"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(1).map_err(AppError::from)?;
    let head = head.ok_or_else(|| AppError::not_found("stock.no_such_lot").on_field("id"))?;
    let events: Vec<Happened> = response.take(2).map_err(AppError::from)?;
    let moves: Vec<Moved> = response.take(3).map_err(AppError::from)?;
    // A shelf is its warehouse's company, which only the editor can read
    // (`SHELF_PAGE` says why).
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PATH} AS place, qty FROM stock_on_hand
             WHERE lot = type::record('stock_lot', $id) AND location.kind = 'internal'
               AND qty != 0dec{SHELF_AND}
             ORDER BY place"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", bound_companies))
        .await
        .map_err(AppError::from)?;
    let places: Vec<Lying> = response.take(0).map_err(AppError::from)?;
    let expired = head.expires_on.as_deref().is_some_and(|on| on < today);
    Ok(Batch {
        on_hand: places.iter().map(|lying| lying.qty).sum(),
        status: if expired { "expired" } else { "usable" }.into(),
        id: head.id,
        code: head.code,
        sku: head.sku,
        product_name: head.product_name,
        produced_on: head.produced_on,
        expires_on: head.expires_on,
        places,
        events,
        moves,
    })
}

/// A batch's label: one row, its code first, which the label's QR code holds
/// (`report.rs`, the `label` shape).
pub async fn label(handle: &Handle, id: &str, today: &str) -> Result<serde_json::Value> {
    let found = batch(handle, id, today).await?;
    let product = [found.sku.as_str(), found.product_name.as_str()].join(" ");
    Ok(serde_json::json!({
        "rows": [{
            "code": found.code,
            "product": product,
            "expiresOn": found.expires_on,
        }],
    }))
}

/// A batch on a shelf whose last day comes within the window.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Expiring {
    pub id: String,
    pub code: String,
    pub sku: String,
    pub product_name: String,
    pub expires_on: String,
    /// The day the product's alert starts: the expiry day minus its alert
    /// days, or thirty days before when the product names none.
    pub alert_on: String,
    pub on_hand: Decimal,
}

/// Every batch on an internal shelf whose alert day is today or already past,
/// and whose expiry day is still today or ahead. A product's alert days count
/// back from the expiry day. A product that names none keeps the thirty-day
/// window. Soonest expiry first.
pub async fn expiring(handle: &Handle, today: &str) -> Result<Vec<Expiring>> {
    let day = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d")
        .map_err(|_| AppError::internal("stock.bad_today"))?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(lot) AS id, lot.code AS code, product.sku AS sku,
                    product.name AS product_name, record::id(product) AS product,
                    lot.expires_on AS expires_on, math::sum(qty) AS on_hand
             FROM stock_on_hand
             WHERE lot != NONE AND location.kind = 'internal' AND qty > 0dec
               AND lot.expires_on != NONE AND lot.expires_on >= $today{SHELF_AND}
             GROUP BY id, code, sku, product_name, product, expires_on;
             SELECT record::id(product) AS product, alert_days FROM stock_item"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("today", today.to_string()))
        .await
        .map_err(AppError::from)?;
    let open: Vec<OpenLot> = response.take(0).map_err(AppError::from)?;
    let alerts: Vec<AlertDays> = response.take(1).map_err(AppError::from)?;
    let by_product: std::collections::BTreeMap<String, Option<i64>> = alerts
        .into_iter()
        .map(|row| (row.product, row.alert_days))
        .collect();
    let mut rows = Vec::new();
    for lot in open {
        let Some(expires) = chrono::NaiveDate::parse_from_str(&lot.expires_on, "%Y-%m-%d").ok()
        else {
            continue;
        };
        let window = by_product
            .get(&lot.product)
            .copied()
            .flatten()
            .unwrap_or(SOON_DAYS);
        let alert_on = expires - chrono::Duration::days(window);
        if alert_on > day {
            continue;
        }
        rows.push(Expiring {
            id: lot.id,
            code: lot.code,
            sku: lot.sku,
            product_name: lot.product_name,
            expires_on: lot.expires_on,
            alert_on: alert_on.format("%Y-%m-%d").to_string(),
            on_hand: lot.on_hand,
        });
    }
    rows.sort_by(|a, b| (&a.expires_on, &a.code).cmp(&(&b.expires_on, &b.code)));
    Ok(rows)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct OpenLot {
    id: String,
    code: String,
    sku: String,
    product_name: String,
    product: String,
    expires_on: String,
    on_hand: Decimal,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct AlertDays {
    product: String,
    alert_days: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ById {
    id: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.lot",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One batch: its product, days, where it lies and what happened to it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    crate::actions::with_places(
                        &ctx,
                        out(&batch(ctx.handle(), &at.id, &ctx.today().to_string()).await?)?,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "stock.lot_label",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A batch's label, its code as a QR code",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    label(ctx.handle(), &at.id, &ctx.today().to_string()).await
                })
            },
        },
        ActionDef {
            name: "stock.expiring",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Batches on a shelf whose last day comes within the product's alert days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let mut rows = expiring(ctx.handle(), &ctx.today().to_string()).await?;
                    if let Some(sku) = input["sku"].as_str() {
                        rows.retain(|row| row.sku == sku);
                    }
                    out(&rows)
                })
            },
        },
    ]
}
