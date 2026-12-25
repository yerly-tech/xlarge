//! Quote templates (spec 178, A30): a named set of lines, a note and how many
//! days a quote stays valid. Applying one appends those lines onto a draft.
//! The note and the valid-until day are written only when the quote does not
//! have them yet.
//!
//! A template line's price is the workspace's list price when nobody types
//! one, the same fill-in a quote line gets in the workspace's own currency.
//! The rate is resolved when the template line is written and kept, so a rate
//! put away later does not change a template already filled in.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::actions::{
    a_discount, a_draft, a_price, a_quantity, item_named, listed, out, price_key, row, tidy,
    vat_named,
};
use crate::model::Quote;

/// A template as it is stored.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub name: String,
    pub note: Option<String>,
    pub validity_days: Option<i64>,
    /// A percent from 1 to 100, or none. Applying the template copies it (spec 191).
    #[serde(default)]
    pub prepayment_percent: Option<i64>,
    pub version: i64,
}

/// A new template. Two may share a name: a name is a label, not an id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTemplate {
    pub name: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub validity_days: Option<i64>,
    /// A percent from 1 to 100, or none (spec 191).
    #[serde(default)]
    pub prepayment_percent: Option<i64>,
}

/// A line of a template. `id` is the template's. `optional` stays out of a
/// quote's total until somebody adds that line.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTemplateLine {
    pub id: String,
    #[serde(default)]
    pub panel: Option<String>,
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    pub qty: Decimal,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub unit_price: Option<Decimal>,
    #[serde(default)]
    pub discount: Option<Decimal>,
    #[serde(default)]
    pub vat_code: Option<String>,
    #[serde(default)]
    pub optional: bool,
}

/// Apply one template to one draft quote, at the version the caller read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyTemplate {
    pub id: String,
    pub version: i64,
    pub template: String,
}

const FIELDS: &str = "record::id(id) AS id, name, note, validity_days, prepayment_percent, version";

async fn template_row(handle: &Handle, id: &str) -> Result<Template> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('quote_template', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Template> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("sales.template_not_found").on_field("template"))
}

/// The day a quote is valid until, counted from today. None when the template
/// names no number of days. Nought days means valid through today.
fn until_from(ctx: &Ctx, days: Option<i64>) -> Result<Option<String>> {
    let Some(days) = days else {
        return Ok(None);
    };
    if days < 0 {
        return Err(AppError::new("sales.validity_days").on_field("validityDays"));
    }
    let until = ctx.today().date + chrono::Duration::days(days);
    Ok(Some(until.format("%Y-%m-%d").to_string()))
}

/// Start a template. An empty name is refused; a negative number of days is
/// refused before the database says the same thing.
pub async fn create(ctx: &Ctx, input: NewTemplate) -> Result<Template> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::new("field.required").on_field("name"));
    }
    if let Some(days) = input.validity_days
        && days < 0
    {
        return Err(AppError::new("sales.validity_days").on_field("validityDays"));
    }
    let percent = crate::prepay::checked(input.prepayment_percent)?;
    let id = ids::new_id();
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('quote_template', $id) SET
                 name = $name, note = $note, validity_days = $days,
                 prepayment_percent = $percent ?? NONE,
                 created_by = type::record('app_user', $by)",
        )
        .bind(("id", id.clone()))
        .bind(("name", name.to_string()))
        .bind(("note", tidy(input.note)))
        .bind(("days", input.validity_days))
        .bind(("percent", percent))
        .bind(("by", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    template_row(ctx.handle(), &id).await
}

/// A line added to a template, priced the way a quote line is.
pub async fn add_line(ctx: &Ctx, input: NewTemplateLine) -> Result<Template> {
    let handle = ctx.handle();
    let template = template_row(handle, &input.id).await?;
    let item = item_named(ctx, input.panel.as_deref(), input.product.as_deref(), None).await?;
    a_quantity(input.qty, item.as_ref().is_some_and(|item| item.panel))?;
    let description = tidy(input.description)
        .or_else(|| {
            item.as_ref()
                .map(|item| format!("{} {}", item.code, item.name))
        })
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let (listed_price, listed_vat) = match &item {
        Some(item) => listed(handle, &price_key(item.panel, &item.id)).await?,
        None => (None, None),
    };
    // A list price is in the workspace's own currency. A template has no
    // currency of its own, so the fill-in is that price, the same one a quote
    // in the workspace's currency would take.
    let unit_price = match input.unit_price {
        Some(price) => price,
        None => listed_price
            .ok_or_else(|| AppError::new("sales.price_required").on_field("unitPrice"))?,
    };
    a_price(unit_price)?;
    let discount = input.discount.unwrap_or(Decimal::ZERO);
    a_discount(discount)?;
    let vat_code = tidy(input.vat_code)
        .or(listed_vat)
        .or_else(|| item.as_ref().and_then(|item| item.vat.clone()))
        .ok_or_else(|| AppError::new("sales.vat_required").on_field("vatCode"))?;
    let vat = vat_named(handle, &vat_code).await?;
    let unit = tidy(input.unit).or_else(|| item.as_ref().and_then(|item| item.unit.clone()));
    let (panel, product) = match &item {
        Some(item) if item.panel => (Some(item.id.clone()), None),
        Some(item) => (None, Some(item.id.clone())),
        None => (None, None),
    };
    handle
        .conn()
        .query(
            "LET $taken = SELECT VALUE position FROM quote_template_line
                 WHERE template = type::record('quote_template', $template);
             LET $next = IF array::len($taken) = 0 THEN 1 ELSE math::max($taken) + 1 END;
             CREATE quote_template_line SET
                 template = type::record('quote_template', $template), position = $next,
                 panel = IF $panel = NONE THEN NONE ELSE type::record('test_panel', $panel) END,
                 product = IF $product = NONE THEN NONE ELSE type::record('product', $product) END,
                 description = $description, qty = $qty, unit = $unit,
                 unit_price = $unit_price, discount = $discount,
                 vat_code = $vat_code, vat_rate = $vat_rate, optional = $optional;",
        )
        .bind(("template", template.id.clone()))
        .bind(("panel", panel))
        .bind(("product", product))
        .bind(("description", description))
        .bind(("qty", input.qty))
        .bind(("unit", unit))
        .bind(("unit_price", unit_price))
        .bind(("discount", discount))
        .bind(("vat_code", vat.code))
        .bind(("vat_rate", vat.rate))
        .bind(("optional", input.optional))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    template_row(handle, &template.id).await
}

/// Append a template's lines onto a draft quote, and fill its note and its
/// last valid day only where those are still empty. One transaction, so a
/// quote is never left half filled.
pub async fn apply(ctx: &Ctx, input: ApplyTemplate) -> Result<Quote> {
    let handle = ctx.handle();
    let quote = row(handle, &input.id).await?;
    a_draft(&quote)?;
    if quote.version != input.version {
        return Err(AppError::conflict("sales.stale").on_field("version"));
    }
    let template = template_row(handle, &input.template).await?;
    let valid_until = until_from(ctx, template.validity_days)?;
    handle
        .guarded(
            "LET $quote = type::record('quote', $quote);
             IF $quote.version != $version { THROW '{\"code\":\"sales.stale\",\"field\":\"version\"}' };
             IF $quote.state != 'draft' {
                 THROW '{\"code\":\"sales.quote_not_draft\",\"field\":\"state\",\"params\":{\"state\":\"'
                     + 'sales.quote_state.' + $quote.state + '\"}}'
             };
             LET $template = type::record('quote_template', $template);
             IF !record::exists($template) {
                 THROW '{\"code\":\"sales.template_not_found\",\"field\":\"template\"}'
             };
             UPDATE $quote SET
                 note = IF note = NONE THEN $template.note ELSE note END,
                 valid_until = IF valid_until = NONE AND $set_until THEN $valid_until
                               ELSE valid_until END,
                 prepayment_percent = IF $template.prepayment_percent = NONE THEN prepayment_percent
                                      ELSE $template.prepayment_percent END,
                 version = version + 1;
             LET $taken = SELECT VALUE position FROM quote_line WHERE quote = $quote;
             LET $base = IF array::len($taken) = 0 THEN 0 ELSE math::max($taken) END;
             FOR $line IN (SELECT * FROM quote_template_line WHERE template = $template ORDER BY position) {
                 CREATE quote_line SET
                     quote = $quote, position = $base + $line.position,
                     panel = $line.panel, product = $line.product,
                     description = $line.description, qty = $line.qty, unit = $line.unit,
                     unit_price = $line.unit_price, discount = $line.discount,
                     vat_code = $line.vat_code, vat_rate = $line.vat_rate,
                     optional = $line.optional ?? false;
             };",
        )
        .bind("quote", quote.id.clone())
        .bind("version", input.version)
        .bind("template", template.id)
        .bind("set_until", valid_until.is_some())
        .bind("valid_until", valid_until)
        .run()
        .await?;
    crate::actions::get(handle, &quote.id).await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.create_template",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Start a quote template: a name, and optionally a note and how many days a quote stays valid",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTemplate = xlarge_platform::wire::read(input)?;
                    out(create(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.add_template_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a quote template: a test panel, a product or words, optionally left out of the total",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTemplateLine = xlarge_platform::wire::read(input)?;
                    out(add_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.apply_template",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Fill a draft quote from a template: append its lines, and its note and validity where the quote has none",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplyTemplate = xlarge_platform::wire::read(input)?;
                    ctx.remember(&row(ctx.handle(), &input.id).await?);
                    out(apply(&ctx, input).await?)
                })
            },
        },
    ]
}
