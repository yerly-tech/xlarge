//! Confirmed sales-order lines for an accrued-order preview (spec 203, round 1).
//!
//! Sales owns the order and its prices. The host answers the cutoff facts from
//! stock and invoice, whose tables sales must not read.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderState {
    Draft,
    Confirmed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct AccrualLine {
    pub id: String,
    pub position: i64,
    pub description: String,
    pub fulfilled: Decimal,
    pub invoiced: Decimal,
    pub returned: Decimal,
    pub unit_price: Decimal,
    pub discount: Decimal,
    pub credited: Decimal,
}

#[derive(Debug, Clone)]
pub struct AccrualOrder {
    pub id: String,
    pub code: String,
    pub state: OrderState,
    pub company: String,
    pub version: i64,
    pub currency: String,
    pub places: u32,
    pub rate: Decimal,
    pub lines: Vec<AccrualLine>,
}

#[derive(Debug, Clone, Default)]
pub struct CutoffFacts {
    pub delivered: Decimal,
    pub invoiced: Decimal,
    pub returned: Decimal,
    /// Net price credit notes, in the order currency.
    pub credited: Decimal,
}

#[derive(Debug, Clone)]
pub struct LegacySignature {
    pub product: Option<String>,
    pub description: String,
    pub unit_price: Decimal,
    pub discount: Decimal,
}

#[derive(Debug, Clone)]
pub struct CutoffLine {
    pub id: String,
    pub order: String,
    pub signature: LegacySignature,
    pub legacy_unique: bool,
}

pub trait Cutoff: Send + Sync {
    fn facts<'a>(
        &'a self,
        ctx: &'a Ctx,
        line: &'a CutoffLine,
        cutoff: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<CutoffFacts>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Cutoff> = OnceLock::new();

pub fn wire(port: &'static dyn Cutoff) {
    let _ = PORT.set(port);
}

pub fn is_wired() -> bool {
    PORT.get().is_some()
}

async fn facts(ctx: &Ctx, line: &CutoffLine, cutoff: &str) -> Result<CutoffFacts> {
    match PORT.get().copied() {
        Some(port) if ctx.workspace_keeps_records("invoice").await? => {
            port.facts(ctx, line, cutoff).await
        }
        _ => Err(AppError::new("sales.accrual_facts_unavailable").with("line", line.id.clone())),
    }
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct Head {
    id: String,
    code: String,
    state: String,
    company: String,
    version: i64,
    currency: String,
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct LineRow {
    id: String,
    order: String,
    position: i64,
    product: Option<String>,
    description: String,
    unit_price: Decimal,
    discount: Decimal,
}

fn state_of(state: &str) -> OrderState {
    match state {
        "confirmed" => OrderState::Confirmed,
        "cancelled" => OrderState::Cancelled,
        _ => OrderState::Draft,
    }
}

/// Every confirmed order the current company may read, in code order.
pub async fn confirmed_ids(ctx: &Ctx) -> Result<Vec<String>> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM sales_order
             WHERE state = 'confirmed' AND {READ_IN} ORDER BY code"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Read the selected orders and their facts at `cutoff`, in their code order.
pub async fn orders(ctx: &Ctx, ids: &[String], cutoff: &str) -> Result<Vec<AccrualOrder>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    chrono::NaiveDate::parse_from_str(cutoff, "%Y-%m-%d")
        .map_err(|_| AppError::new("sales.accrual_bad_cutoff").on_field("cutoff"))?;
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, state,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    version, currency
             FROM sales_order
             WHERE record::id(id) IN $ids AND {READ_IN}
             ORDER BY code;
             SELECT record::id(id) AS id, record::id(sales_order) AS order, position,
                    IF product = NONE THEN NONE ELSE record::id(product) END AS product,
                    description, unit_price, discount
             FROM sales_order_line
             WHERE record::id(sales_order) IN $ids
             ORDER BY sales_order, position"
        ))
        .bind(("ids", ids.to_vec()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<Head> = response.take(0).map_err(AppError::from)?;
    let rows: Vec<LineRow> = response.take(1).map_err(AppError::from)?;
    let mut signatures = BTreeMap::<(String, String), usize>::new();
    for row in &rows {
        let signature = format!(
            "{:?}\u{1f}{}\u{1f}{}\u{1f}{}",
            row.product, row.description, row.unit_price, row.discount
        );
        *signatures
            .entry((row.order.clone(), signature))
            .or_default() += 1;
    }
    let base = crate::actions::base_of(ctx).await?;
    let mut orders = Vec::with_capacity(heads.len());
    for head in heads {
        let state = state_of(&head.state);
        let own: Vec<LineRow> = rows
            .iter()
            .filter(|row| row.order == head.id)
            .cloned()
            .collect();
        if state != OrderState::Confirmed || own.is_empty() {
            orders.push(AccrualOrder {
                id: head.id,
                code: head.code,
                state,
                company: head.company,
                version: head.version,
                currency: head.currency,
                places: 2,
                rate: Decimal::ONE,
                lines: Vec::new(),
            });
            continue;
        }
        let places = crate::actions::places_of(handle, &head.currency).await?;
        let rate = if head.currency == base {
            Decimal::ONE
        } else {
            xlarge_module_currency::published::rate_on(handle, &head.currency, cutoff)
                .await?
                .map(|rate| rate.rate)
                .ok_or_else(|| {
                    AppError::new("sales.accrual_rate_missing")
                        .with("currency", head.currency.clone())
                        .with("cutoff", cutoff.to_string())
                })?
        };
        let mut lines = Vec::with_capacity(own.len());
        for row in own {
            let signature = format!(
                "{:?}\u{1f}{}\u{1f}{}\u{1f}{}",
                row.product, row.description, row.unit_price, row.discount
            );
            let unique = signatures.get(&(row.order.clone(), signature)) == Some(&1);
            let found = facts(
                ctx,
                &CutoffLine {
                    id: row.id.clone(),
                    order: row.order.clone(),
                    signature: LegacySignature {
                        product: row.product.clone(),
                        description: row.description.clone(),
                        unit_price: row.unit_price,
                        discount: row.discount,
                    },
                    legacy_unique: unique,
                },
                cutoff,
            )
            .await?;
            lines.push(AccrualLine {
                id: row.id,
                position: row.position,
                description: row.description,
                fulfilled: found.delivered,
                invoiced: found.invoiced,
                returned: found.returned,
                unit_price: row.unit_price,
                discount: row.discount,
                credited: found.credited,
            });
        }
        orders.push(AccrualOrder {
            id: head.id,
            code: head.code,
            state,
            company: head.company,
            version: head.version,
            currency: head.currency,
            places,
            rate,
            lines,
        });
    }
    Ok(orders)
}
