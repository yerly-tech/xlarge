//! Cash rounding and the invoice's incoterm (spec 178).
//!
//! Rounding adds a rounding line: a workspace setting, off
//! until a manager turns it on, with a step and an account. When it is on,
//! issuing a sale rounds the lines' gross to that step, half up, and stores
//! the difference. Posting writes that difference as its own document, to
//! the account copied onto the invoice, and never folds it into the sale's
//! revenue lines.
//!
//! The step is applied in the invoice's own currency. A foreign invoice is
//! rounded by the same step in that currency; it is not converted to lira
//! first.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding as MoneyRounding;

/// The steps a workspace may round to. A kurus, and the larger coins.
pub const STEPS: [&str; 5] = ["0.01", "0.05", "0.10", "0.50", "1.00"];

/// The eleven Incoterms 2020 codes.
pub const INCOTERMS: [&str; 11] = [
    "EXW", "FCA", "CPT", "CIP", "DAP", "DPU", "DDP", "FAS", "FOB", "CFR", "CIF",
];

/// The workspace's cash-rounding setting. Off, and a kurus, until changed.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Rounding {
    pub enabled: bool,
    pub step: String,
    pub account: Option<String>,
}

/// What a manager sends to change the setting.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundingChange {
    pub enabled: bool,
    pub step: String,
    #[serde(default)]
    pub account: Option<String>,
}

/// How goods travel, as UNECE Recommendation 19 numbers it: sea, rail, road,
/// air, post, several, fixed installation, inland water.
pub const TRANSPORT_MODES: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];

/// An incoterm on a draft. An empty one clears it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncotermChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub incoterm: Option<String>,
    /// How an export travels. Missing leaves it; present and empty clears it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub transport_mode: Option<Option<String>>,
}

fn account_shaped(code: &str) -> bool {
    let mut parts = code.split('.');
    let Some(head) = parts.next() else {
        return false;
    };
    if head.len() != 3 || !head.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    parts.all(|part| {
        (1..=6).contains(&part.len())
            && part
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
    })
}

/// The difference a step makes: the rounded gross minus the exact gross,
/// both at the invoice's places. Half up, away from zero on a tie.
pub fn difference(exact: Decimal, step: Decimal, places: u32) -> Decimal {
    if step.is_zero() {
        return Decimal::ZERO;
    }
    let quotient = MoneyRounding::HalfUp.apply(exact / step, 0);
    let mut rounded = quotient * step;
    rounded.rescale(places);
    let mut gap = rounded - exact;
    gap.rescale(places);
    gap
}

/// The setting, or the default when nobody has written one.
pub async fn get(handle: &Handle) -> Result<Rounding> {
    let mut response = handle
        .conn()
        .query("SELECT enabled, step, account FROM type::record('invoice_rounding', 'current')")
        .await
        .map_err(AppError::from)?;
    let found: Option<Rounding> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(Rounding {
        enabled: false,
        step: "0.01".into(),
        account: None,
    }))
}

/// Turn cash rounding on or off. On, it needs an account shaped like a chart
/// code. This module does not ask the ledger whether that account exists.
pub async fn set(ctx: &Ctx, input: RoundingChange) -> Result<Rounding> {
    let step = input.step.trim().to_string();
    if !STEPS.contains(&step.as_str()) {
        return Err(AppError::new("invoice.no_such_rounding_step").on_field("step"));
    }
    let account = input
        .account
        .map(|code| code.trim().to_string())
        .filter(|code| !code.is_empty());
    if input.enabled && account.as_deref().is_none_or(|code| !account_shaped(code)) {
        return Err(AppError::new("invoice.rounding_needs_an_account").on_field("account"));
    }
    if let Some(code) = &account
        && !account_shaped(code)
    {
        return Err(AppError::new("invoice.rounding_needs_an_account").on_field("account"));
    }
    ctx.handle()
        .guarded(
            "UPSERT type::record('invoice_rounding', 'current') SET
                 enabled = $enabled, step = $step, account = $account ?? NONE;",
        )
        .bind("enabled", input.enabled)
        .bind("step", step)
        .bind("account", account)
        .run()
        .await?;
    get(ctx.handle()).await
}

/// The plug to store when this sale is issued, and the account it posts to.
/// A return to a supplier is left as its lines add up: the plug is a
/// customer's invoice total. Off, the plug is nought.
pub async fn plug_for(
    handle: &Handle,
    kind: &str,
    exact: Decimal,
    places: u32,
) -> Result<(Decimal, Option<String>)> {
    if kind != "sale" {
        return Ok((Decimal::ZERO, None));
    }
    let setting = get(handle).await?;
    if !setting.enabled {
        return Ok((Decimal::ZERO, None));
    }
    let step = Decimal::from_str_exact(&setting.step).unwrap_or(Decimal::new(1, 2));
    let gap = difference(exact, step, places);
    let account = if gap.is_zero() { None } else { setting.account };
    Ok((gap, account))
}

/// Set or clear the incoterm, and the way an export travels, on a draft.
pub async fn set_incoterm(ctx: &Ctx, input: IncotermChange) -> Result<crate::model::Invoice> {
    let handle = ctx.handle();
    let found = crate::invoices::get(handle, &input.id).await?;
    if found.row.version != input.version {
        return Err(AppError::conflict("invoice.stale").on_field("version"));
    }
    if found.row.state != "draft" {
        return Err(AppError::new("invoice.frozen").on_field("state"));
    }
    let code = input
        .incoterm
        .map(|code| code.trim().to_ascii_uppercase())
        .filter(|code| !code.is_empty());
    if let Some(code) = &code
        && !INCOTERMS.contains(&code.as_str())
    {
        return Err(AppError::new("invoice.no_such_incoterm").on_field("incoterm"));
    }
    let mode = input.transport_mode.map(crate::invoices::tidy);
    if let Some(Some(mode)) = &mode
        && !TRANSPORT_MODES.contains(&mode.as_str())
    {
        return Err(AppError::new("invoice.no_such_transport_mode").on_field("transport_mode"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "UPDATE type::record('invoice', $id) SET
                 incoterm = $incoterm ?? NONE,
                 transport_mode = IF $set_mode THEN $mode ?? NONE ELSE transport_mode END,
                 version = version + 1
             WHERE {READ_IN};",
        ))
        .bind("id", found.row.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("incoterm", code)
        .bind("set_mode", mode.is_some())
        .bind("mode", mode.flatten())
        .run()
        .await?;
    crate::invoices::get(handle, &found.row.id).await
}
