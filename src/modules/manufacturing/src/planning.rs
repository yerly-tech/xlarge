//! Planning (spec 117): for each product with a reorder point, a safety stock,
//! a lot multiple and whether it is made or bought; what to make or buy read
//! when asked, never kept (288), and none where nothing is needed (314); a
//! suggestion turned into a draft order by the product's bill or a material
//! request in one press.
//!
//! The reorder point is stock's, on stock's card of the product (spec 016):
//! one point, read through stock's door, rather than a second kept here. What
//! is on order is the open manufacturing orders' for a made product and
//! purchase's open requests and orders for a bought one, asked of purchase's
//! door where the workspace has purchase.
//!
//! Planning is the company's worked in (spec 189): its shelves, its settings,
//! its bill, its orders and its minimum. The reorder point is the product's,
//! the same for every company.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Converted, NewOrder, Plan, PlanChange, Suggestion};

pub const SOURCES: [&str; 2] = ["make", "buy"];

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct Kept {
    product: String,
    safety: Decimal,
    multiple: Decimal,
    source: Option<String>,
    version: i64,
}

/// This request narrowed to the company worked in, the one that is planned:
/// what another company of the person's holds or awaits covers none of its need.
fn planned(ctx: &Ctx) -> Result<Handle> {
    let company = company::write_company(ctx.handle(), None)?;
    ctx.handle().only_in(&company)
}

async fn kept(handle: &Handle) -> Result<Vec<Kept>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!("SELECT record::id(product) AS product, safety, multiple, source, version FROM mfg_plan WHERE {READ_IN}"))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The active bill a product is made by, if it has one.
async fn bill_of(handle: &Handle, product: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM mfg_bill
                 WHERE product = type::record('product', $product) AND active = true {READ_AND}
                 ORDER BY id LIMIT 2"
        ))
        .bind(("product", product.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    if rows.len() > 1 {
        return Err(AppError::new("manufacturing.two_bills").on_field("bill"));
    }
    Ok(rows.into_iter().next())
}

/// What the open manufacturing orders of a product will make.
async fn being_made(handle: &Handle, product: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN <decimal> math::sum(SELECT VALUE qty FROM mfg_order
                 WHERE product = type::record('product', $product)
                   AND state IN ['draft', 'confirmed', 'in_progress', 'completing'] {READ_AND})"
        ))
        .bind(("product", product.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let sum: Option<Decimal> = found.take(0).map_err(AppError::from)?;
    Ok(sum.unwrap_or_default())
}

/// The need rounded up to the lot multiple: what is ordered must be enough.
pub fn rounded_up(need: Decimal, multiple: Decimal) -> Decimal {
    if multiple <= Decimal::ZERO {
        return need;
    }
    xlarge_platform::money::Rounding::Up.apply(need / multiple, 0) * multiple
}

/// Every product with a reorder point, with its settings: what the planning
/// screen lists and changes.
pub async fn plans(ctx: &Ctx) -> Result<Vec<Plan>> {
    let handle = &planned(ctx)?;
    let settings = kept(handle).await?;
    let mut out = Vec::new();
    for level in xlarge_module_stock::published::plan_levels(handle, None).await? {
        let found = settings.iter().find(|one| one.product == level.product);
        let has_bill = bill_of(handle, &level.product).await?.is_some();
        let source = found
            .and_then(|one| one.source.clone())
            .unwrap_or_else(|| if has_bill { "make" } else { "buy" }.to_string());
        out.push(Plan {
            id: level.product.clone(),
            sku: level.sku,
            name: level.name,
            on_hand: level.on_hand,
            reorder_point: level.reorder_point,
            safety: found.map_or(Decimal::ZERO, |one| one.safety),
            multiple: found.map_or(Decimal::ONE, |one| one.multiple),
            source,
            has_bill,
            version: found.map_or(0, |one| one.version),
        });
    }
    Ok(out)
}

/// A product's safety stock, lot multiple or source changed.
pub async fn set_plan(ctx: &Ctx, change: PlanChange) -> Result<Vec<Plan>> {
    let handle = ctx.handle();
    let company_id = company::write_company(handle, None)?;
    let product = xlarge_module_products::published::by_sku(handle, change.id.trim())
        .await?
        .or(xlarge_module_products::published::by_id(handle, change.id.trim()).await?)
        .ok_or_else(|| {
            AppError::not_found("manufacturing.no_such_product")
                .with("sku", change.id.trim())
                .on_field("id")
        })?;
    if change.safety.is_some_and(|safety| safety < Decimal::ZERO) {
        return Err(AppError::new("manufacturing.bad_safety").on_field("safety"));
    }
    if change
        .multiple
        .is_some_and(|multiple| multiple <= Decimal::ZERO)
    {
        return Err(AppError::new("manufacturing.bad_multiple").on_field("multiple"));
    }
    let source = tidy(change.source);
    if let Some(source) = &source
        && !SOURCES.contains(&source.as_str())
    {
        return Err(AppError::new("manufacturing.bad_source").on_field("source"));
    }
    let plan_id = if company_id == xlarge_platform::identity::DEFAULT_COMPANY {
        product.id.clone()
    } else {
        format!("{company_id}_{}", product.id)
    };
    handle
        .guarded(
            "UPSERT type::record('mfg_plan', $plan_id) SET
                 company = type::record('company', $company),
                 product = type::record('product', $product),
                 safety = IF ($safety ?? NONE) = NONE THEN (safety ?? 0dec) ELSE <decimal> $safety END,
                 multiple = IF ($multiple ?? NONE) = NONE THEN (multiple ?? 1dec) ELSE <decimal> $multiple END,
                 source = $source ?? source,
                 version = (version ?? 0) + 1;",
        )
        .bind("plan_id", &plan_id)
        .bind("company", &company_id)
        .bind("product", &product.id)
        .bind("safety", change.safety.map(|safety| safety.to_string()))
        .bind("multiple", change.multiple.map(|multiple| multiple.to_string()))
        .bind("source", source)
        .run()
        .await?;
    plans(ctx).await
}

/// What to make or buy now: every product whose on hand and on order are
/// below its reorder point, with its working; read, never kept (288), and
/// none where nothing is needed (314).
pub async fn suggestions(ctx: &Ctx) -> Result<Vec<Suggestion>> {
    let handle = &planned(ctx)?;
    let mut out = Vec::new();
    for plan in plans(ctx).await? {
        let Some(point) = plan.reorder_point else {
            continue;
        };
        let on_order = if plan.source == "make" {
            being_made(handle, &plan.id).await?
        } else if ctx.workspace_has("purchase") {
            xlarge_module_purchase::published::on_order(handle, &plan.id).await?
        } else {
            Decimal::ZERO
        };
        if plan.on_hand + on_order >= point {
            continue;
        }
        let need = point + plan.safety - plan.on_hand - on_order;
        if need <= Decimal::ZERO {
            continue;
        }
        // A min/max rule tops this up so the shelves reach the maximum.
        // No rule leaves the rounded need as it was (gap list C, task 11).
        let planning = rounded_up(need, plan.multiple);
        let suggested = xlarge_module_stock::published::top_up_proposal(
            handle,
            &plan.id,
            planning,
            plan.on_hand,
            on_order,
        )
        .await?;
        out.push(Suggestion {
            suggested,
            need,
            on_order,
            point,
            plan,
        });
    }
    Ok(out)
}

async fn suggested(ctx: &Ctx, product: &str) -> Result<Suggestion> {
    suggestions(ctx)
        .await?
        .into_iter()
        .find(|one| {
            one.plan.id == product.trim() || one.plan.sku.eq_ignore_ascii_case(product.trim())
        })
        .ok_or_else(|| AppError::new("manufacturing.nothing_suggested").on_field("id"))
}

/// The company a suggestion's order is made in: its bill's. None for a
/// request to buy, which is raised in the company worked in.
pub(crate) async fn converts_in(ctx: &Ctx, product: &str) -> Result<Option<String>> {
    let found = suggested(ctx, product).await?;
    if found.plan.source != "make" {
        return Ok(None);
    }
    match bill_of(&planned(ctx)?, &found.plan.id).await? {
        Some(bill) => Ok(Some(
            crate::making::bill_row(ctx.handle(), &bill).await?.company,
        )),
        None => Ok(None),
    }
}

/// A product's suggestion turned into a draft manufacturing order by its bill
/// (made) or a material request (bought), and then covered by what is on
/// order.
pub async fn convert(ctx: &Ctx, product: &str) -> Result<Converted> {
    let found = suggested(ctx, product).await?;
    if found.plan.source == "make" {
        let bill = bill_of(&planned(ctx)?, &found.plan.id)
            .await?
            .ok_or_else(|| AppError::new("manufacturing.no_bill").on_field("id"))?;
        let order = crate::making::make(
            ctx,
            NewOrder {
                bill,
                qty: found.suggested,
                planned_on: None,
                shelf: None,
                note: None,
            },
        )
        .await?;
        Ok(Converted {
            kind: "order".into(),
            code: order.code,
            qty: found.suggested,
        })
    } else {
        if !ctx.workspace_has("purchase") {
            return Err(AppError::new("manufacturing.no_purchase").on_field("id"));
        }
        let code = xlarge_module_purchase::published::raise_request(
            ctx,
            &found.plan.sku,
            found.suggested,
            None,
            None,
        )
        .await?;
        Ok(Converted {
            kind: "request".into(),
            code,
            qty: found.suggested,
        })
    }
}
