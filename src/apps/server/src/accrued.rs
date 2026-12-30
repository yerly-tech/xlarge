//! Compose sales or purchase cutoff reads with accounting's preview (spec 203).

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use xlarge_module_accounting::accrued::{
    self, Currency, Direction, LineKind, OrderState, PostedPair, Preview, SourceLine, SourceOrder,
};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

async fn base(ctx: &Ctx) -> Result<Currency> {
    let code = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let places = xlarge_module_currency::published::by_code(ctx.handle(), &code)
        .await?
        .and_then(|currency| u32::try_from(currency.places).ok())
        .unwrap_or(2);
    Ok(Currency { code, places })
}

fn sales_state(state: xlarge_module_sales::accrued::OrderState) -> OrderState {
    match state {
        xlarge_module_sales::accrued::OrderState::Draft => OrderState::Draft,
        xlarge_module_sales::accrued::OrderState::Confirmed => OrderState::Confirmed,
        xlarge_module_sales::accrued::OrderState::Cancelled => OrderState::Cancelled,
    }
}

fn sales_order(order: xlarge_module_sales::accrued::AccrualOrder) -> SourceOrder {
    SourceOrder {
        id: order.id,
        code: order.code,
        direction: Direction::Sale,
        state: sales_state(order.state),
        company: order.company,
        version: order.version,
        currency: Currency {
            code: order.currency,
            places: order.places,
        },
        rate: order.rate,
        lines: order
            .lines
            .into_iter()
            .map(|line| SourceLine {
                id: line.id,
                position: line.position,
                description: line.description,
                kind: LineKind::Standard,
                fulfilled: line.fulfilled,
                invoiced: line.invoiced,
                returned: line.returned,
                unit_price: line.unit_price,
                discount: line.discount,
                credited: line.credited,
            })
            .collect(),
    }
}

fn purchase_state(state: xlarge_module_purchase::accrued::OrderState) -> OrderState {
    match state {
        xlarge_module_purchase::accrued::OrderState::Draft => OrderState::Draft,
        xlarge_module_purchase::accrued::OrderState::Confirmed => OrderState::Confirmed,
        xlarge_module_purchase::accrued::OrderState::Cancelled => OrderState::Cancelled,
    }
}

fn purchase_order(order: xlarge_module_purchase::accrued::AccrualOrder) -> SourceOrder {
    SourceOrder {
        id: order.id,
        code: order.code,
        direction: Direction::Purchase,
        state: purchase_state(order.state),
        company: order.company,
        version: order.version,
        currency: Currency {
            code: order.currency,
            places: order.places,
        },
        rate: order.rate,
        lines: order
            .lines
            .into_iter()
            .map(|line| SourceLine {
                id: line.id,
                position: line.position,
                description: line.description,
                kind: LineKind::Standard,
                fulfilled: line.fulfilled,
                invoiced: line.invoiced,
                returned: line.returned,
                unit_price: line.unit_price,
                discount: line.discount,
                credited: line.credited,
            })
            .collect(),
    }
}

async fn sales_sources(ctx: &Ctx, ids: &[String], cutoff: &str) -> Result<Vec<SourceOrder>> {
    Ok(xlarge_module_sales::accrued::orders(ctx, ids, cutoff)
        .await?
        .into_iter()
        .map(sales_order)
        .collect())
}

/// Preview the selected confirmed sales orders at a period-end cutoff.
pub async fn sales(ctx: &Ctx, ids: &[String], cutoff: &str) -> Result<Preview> {
    let base = base(ctx).await?;
    let orders = sales_sources(ctx, ids, cutoff).await?;
    accrued::preview(Direction::Sale, orders, base)
}

async fn purchase_sources(ctx: &Ctx, ids: &[String], cutoff: &str) -> Result<Vec<SourceOrder>> {
    if !ctx.workspace_keeps_records("purchase").await? {
        return Ok(Vec::new());
    }
    Ok(xlarge_module_purchase::accrued::orders(ctx, ids, cutoff)
        .await?
        .into_iter()
        .map(purchase_order)
        .collect())
}

/// Preview the selected confirmed purchase orders at a period-end cutoff.
pub async fn purchases(ctx: &Ctx, ids: &[String], cutoff: &str) -> Result<Preview> {
    let base = base(ctx).await?;
    let orders = purchase_sources(ctx, ids, cutoff).await?;
    accrued::preview(Direction::Purchase, orders, base)
}

pub async fn post_sales(
    ctx: &Ctx,
    ids: &[String],
    cutoff: &str,
    expected: Preview,
    journal: &str,
) -> Result<PostedPair> {
    let current = sales(ctx, ids, cutoff).await?;
    accrued::post(ctx, &expected, current, cutoff, journal).await
}

pub async fn post_purchases(
    ctx: &Ctx,
    ids: &[String],
    cutoff: &str,
    expected: Preview,
    journal: &str,
) -> Result<PostedPair> {
    let current = purchases(ctx, ids, cutoff).await?;
    accrued::post(ctx, &expected, current, cutoff, journal).await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Selection {
    direction: Direction,
    cutoff: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrderAsk {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    direction: Option<Direction>,
    #[serde(default)]
    cutoff: Option<String>,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewAsk {
    id: String,
    #[serde(default)]
    orders: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    selection: Selection,
    preview: Preview,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostAsk {
    id: String,
    journal: String,
}

fn invalid_request() -> AppError {
    AppError::new("accounting.accrual_request_invalid").on_field("id")
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn decode<T: for<'a> Deserialize<'a>>(id: &str) -> Result<T> {
    serde_json::from_str(id).map_err(|_| invalid_request())
}

fn next(screen: &str, id: String) -> Value {
    json!({ "next": { "screen": screen, "about": { "id": id } } })
}

fn cutoff(ctx: &Ctx) -> Result<(NaiveDate, NaiveDate)> {
    let today = ctx.today().date;
    let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)
        .ok_or_else(|| AppError::internal("accounting.accrual_bad_cutoff"))?;
    let end = first
        .checked_sub_signed(Duration::days(1))
        .ok_or_else(|| AppError::internal("accounting.accrual_bad_cutoff"))?;
    let reversal = end
        .checked_add_signed(Duration::days(1))
        .ok_or_else(|| AppError::internal("accounting.accrual_bad_cutoff"))?;
    Ok((end, reversal))
}

fn chosen_cutoff(ctx: &Ctx, asked: Option<String>) -> Result<(NaiveDate, NaiveDate)> {
    match asked
        .map(|day| day.trim().to_string())
        .filter(|day| !day.is_empty())
    {
        Some(day) => {
            let end = NaiveDate::parse_from_str(&day, "%Y-%m-%d")
                .map_err(|_| AppError::new("accounting.accrual_bad_cutoff").on_field("cutoff"))?;
            let reversal = end
                .checked_add_signed(Duration::days(1))
                .ok_or_else(|| AppError::new("accounting.accrual_bad_cutoff").on_field("cutoff"))?;
            Ok((end, reversal))
        }
        None => cutoff(ctx),
    }
}

async fn start(ctx: &Ctx) -> Result<Value> {
    let (end, reversal) = cutoff(ctx)?;
    Ok(json!({
        "direction": Direction::Sale,
        "hasPurchase": ctx.workspace_keeps_records("purchase").await?,
        "cutoff": end.format("%Y-%m-%d").to_string(),
        "reversalDay": reversal.format("%Y-%m-%d").to_string(),
    }))
}

fn eligible_rows(
    sources: Vec<SourceOrder>,
    base: &Currency,
    direction: Direction,
    query: Option<&str>,
) -> Result<Vec<Value>> {
    let query = query.map(str::trim).map(str::to_lowercase);
    let mut rows = Vec::new();
    for source in sources {
        if let Some(query) = &query
            && !query.is_empty()
            && !source.code.to_lowercase().contains(query)
        {
            continue;
        }
        let preview = accrued::preview(direction, vec![source], base.clone())?;
        for order in preview.orders {
            rows.push(json!({
                "id": order.id,
                "code": order.code,
                "currency": preview.currency,
                "totalMinor": order.total_minor,
            }));
        }
    }
    Ok(rows)
}

async fn orders(ctx: &Ctx, asked: OrderAsk) -> Result<Value> {
    let Some(id) = asked.id else {
        let (end, _) = chosen_cutoff(ctx, asked.cutoff)?;
        let selection = Selection {
            direction: asked.direction.unwrap_or(Direction::Sale),
            cutoff: end.format("%Y-%m-%d").to_string(),
        };
        let mut answer = next("screen:accounting.accrual_orders", encode(&selection)?);
        answer["direction"] = json!(selection.direction);
        answer["cutoff"] = json!(selection.cutoff);
        return Ok(answer);
    };
    let selection: Selection = decode(&id)?;
    let base = base(ctx).await?;
    let rows = match selection.direction {
        Direction::Sale => {
            let ids = xlarge_module_sales::accrued::confirmed_ids(ctx).await?;
            eligible_rows(
                sales_sources(ctx, &ids, &selection.cutoff).await?,
                &base,
                Direction::Sale,
                asked.query.as_deref(),
            )?
        }
        Direction::Purchase if !ctx.workspace_keeps_records("purchase").await? => Vec::new(),
        Direction::Purchase => {
            let ids = xlarge_module_purchase::accrued::confirmed_ids(ctx).await?;
            eligible_rows(
                purchase_sources(ctx, &ids, &selection.cutoff).await?,
                &base,
                Direction::Purchase,
                asked.query.as_deref(),
            )?
        }
    };
    Ok(json!({ "rows": rows, "cutoff": selection.cutoff }))
}

async fn preview_selected(ctx: &Ctx, asked: PreviewAsk) -> Result<Value> {
    if asked.orders.is_empty() {
        return Err(AppError::new("accounting.accrual_empty").on_field("orders"));
    }
    let selection: Selection = decode(&asked.id)?;
    let preview = match selection.direction {
        Direction::Sale => sales(ctx, &asked.orders, &selection.cutoff).await?,
        Direction::Purchase => purchases(ctx, &asked.orders, &selection.cutoff).await?,
    };
    if preview.orders.is_empty() {
        return Err(AppError::new("accounting.accrual_empty").on_field("orders"));
    }
    let expected = Expected { selection, preview };
    Ok(next(
        "screen:accounting.accrual_preview",
        encode(&expected)?,
    ))
}

async fn show_preview(asked: PreviewAsk) -> Result<Value> {
    let expected: Expected = decode(&asked.id)?;
    let cutoff = expected.selection.cutoff.clone();
    let reversal = NaiveDate::parse_from_str(&cutoff, "%Y-%m-%d")
        .map_err(|_| invalid_request())?
        .checked_add_signed(Duration::days(1))
        .ok_or_else(invalid_request)?;
    let lines: Vec<Value> = expected
        .preview
        .orders
        .iter()
        .flat_map(|order| {
            order.lines.iter().map(move |line| {
                json!({
                    "id": line.id,
                    "order": order.code,
                    "position": line.position,
                    "description": line.description,
                    "quantity": line.quantity,
                    "unitPriceMinor": line.unit_price_minor,
                    "amountMinor": line.amount_minor,
                })
            })
        })
        .collect();
    let mut answer = serde_json::to_value(&expected.preview)
        .map_err(|_| AppError::internal("action.bad_output"))?;
    answer["cutoff"] = json!(cutoff);
    answer["reversalDay"] = json!(reversal.format("%Y-%m-%d").to_string());
    answer["journal"] = json!(match expected.preview.direction {
        Direction::Sale => "general",
        Direction::Purchase => "purchase",
    });
    answer["lines"] = json!(lines);
    Ok(answer)
}

async fn post_selected(ctx: &Ctx, asked: PostAsk) -> Result<Value> {
    let expected: Expected = decode(&asked.id)?;
    let ids: Vec<String> = expected
        .preview
        .orders
        .iter()
        .map(|order| order.id.clone())
        .collect();
    let posted = match expected.selection.direction {
        Direction::Sale => {
            post_sales(
                ctx,
                &ids,
                &expected.selection.cutoff,
                expected.preview,
                &asked.journal,
            )
            .await?
        }
        Direction::Purchase => {
            post_purchases(
                ctx,
                &ids,
                &expected.selection.cutoff,
                expected.preview,
                &asked.journal,
            )
            .await?
        }
    };
    let mut answer =
        serde_json::to_value(&posted).map_err(|_| AppError::internal("action.bad_output"))?;
    answer["next"] = next("screen:accounting.accrual_pair", posted.id)["next"].clone();
    Ok(answer)
}

async fn posted_pair(ctx: &Ctx, asked: PreviewAsk) -> Result<Value> {
    let pair = accrued::pair(ctx, &asked.id)
        .await?
        .ok_or_else(|| AppError::not_found("accounting.accrual_not_saved").on_field("id"))?;
    let mut rows = Vec::new();
    if let Some(entry) = pair.entry {
        rows.push(json!({ "id": entry, "day": pair.day, "kind": "accrual" }));
    }
    if let Some(reversal) = pair.reversal {
        rows.push(json!({ "id": reversal, "day": pair.reversal_day, "kind": "reversal" }));
    }
    Ok(json!({ "rows": rows }))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "accounting.accrual_start",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Begin an accrued-order wizard with the previous month end and next-day reversal",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { start(&ctx).await }),
        },
        ActionDef {
            name: "accounting.accrual_orders",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Choose an accrual period and direction, or list its eligible orders",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { orders(&ctx, read(input)?).await }),
        },
        ActionDef {
            name: "accounting.preview_accrual",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Preview selected sales or purchase orders in rounded whole minor units",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { preview_selected(&ctx, read(input)?).await })
            },
        },
        ActionDef {
            name: "accounting.accrual_preview",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Read the selected accrual preview grouped by order",
            personal: &[],
            handler: |_ctx, input| Box::pin(async move { show_preview(read(input)?).await }),
        },
        ActionDef {
            name: "accounting.post_accrual",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post the previewed accrual and its exact next-day reversal once",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { post_selected(&ctx, read(input)?).await }),
        },
        ActionDef {
            name: "accounting.accrual_pair",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Open an accrual and its reversal as two journal-entry links",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { posted_pair(&ctx, read(input)?).await }),
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[xlarge_platform::registry::WriteCompany {
            action: "accounting.post_accrual",
            fields: &["id"],
            resolve: |ctx, input| Box::pin(accrual_company(ctx, input)),
        }],
        records: &[],
        current: &[],
    };

/// The company of the orders a preview names: they are all of one, or the
/// posting refuses them. Read from the order, not from what the preview says.
/// None in a workspace with one company.
async fn accrual_company(ctx: &Ctx, input: Value) -> Result<Option<String>> {
    if !xlarge_platform::registry::tells_companies_apart(ctx.handle()).await? {
        return Ok(None);
    }
    let asked: String = read(input["id"].clone())?;
    let expected: Expected = decode(&asked)?;
    let kind = match expected.selection.direction {
        Direction::Sale => "sales_order",
        Direction::Purchase => "purchase_order",
    };
    match expected.preview.orders.first() {
        Some(order) => {
            xlarge_platform::registry::record_company(ctx.handle(), kind, &order.id, "id").await
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;

    #[test]
    fn adapters_keep_the_source_version_quantities_and_minor_unit_places() {
        let order = sales_order(xlarge_module_sales::accrued::AccrualOrder {
            id: "so1".into(),
            code: "SIP-2026-0001".into(),
            state: xlarge_module_sales::accrued::OrderState::Confirmed,
            company: "the".into(),
            version: 7,
            currency: "TRY".into(),
            places: 2,
            rate: Decimal::ONE,
            lines: vec![xlarge_module_sales::accrued::AccrualLine {
                id: "line1".into(),
                position: 4,
                description: "Analysis".into(),
                fulfilled: Decimal::from(5),
                invoiced: Decimal::from(2),
                returned: Decimal::ONE,
                unit_price: Decimal::from(10),
                discount: Decimal::ZERO,
                credited: Decimal::ZERO,
            }],
        });
        assert_eq!(order.version, 7);
        assert_eq!(order.currency.places, 2);
        assert_eq!(order.lines[0].fulfilled, Decimal::from(5));
        assert_eq!(order.lines[0].invoiced, Decimal::from(2));
        assert_eq!(order.lines[0].returned, Decimal::ONE);
    }

    #[test]
    fn the_workflow_token_keeps_the_exact_preview_and_cutoff() {
        let expected = Expected {
            selection: Selection {
                direction: Direction::Sale,
                cutoff: "2026-01-31".into(),
            },
            preview: Preview {
                direction: Direction::Sale,
                currency: "TRY".into(),
                base_currency: "TRY".into(),
                base_places: 2,
                orders: vec![accrued::PreviewOrder {
                    id: "so1".into(),
                    code: "SIP-2026-0001".into(),
                    company: "the".into(),
                    version: 7,
                    lines: vec![accrued::PreviewLine {
                        id: "line1".into(),
                        position: 1,
                        description: "Analysis".into(),
                        quantity: Decimal::from(3),
                        unit_price_minor: 1_001,
                        amount_minor: 3_003,
                    }],
                    total_minor: 3_003,
                }],
                total_minor: 3_003,
            },
        };
        let restored: Expected = decode(&encode(&expected).expect("token")).expect("preview");
        assert_eq!(restored.selection.cutoff, "2026-01-31");
        assert_eq!(restored.preview, expected.preview);
        assert_eq!(restored.preview.total_minor, 3_003);
    }

    #[test]
    fn the_manifests_workflow_actions_are_all_served() {
        let served: Vec<&str> = definitions().iter().map(|action| action.name).collect();
        assert_eq!(served, accrued::WORKFLOW_ACTIONS);
    }
}
