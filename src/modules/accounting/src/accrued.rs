//! Uninvoiced fulfilled order lines, their accrual and next-day reversal.
//!
//! Source modules supply cutoff quantities and prices. This module owns the
//! integer calculation, the grouped preview and the resumable posting pair.

use chrono::Duration;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::ledger::{self, Draft, DraftLine};
use crate::posting;

/// Actions composed by the host because they read both sales and purchase.
pub const WORKFLOW_ACTIONS: &[&str] = &[
    "accounting.accrual_start",
    "accounting.accrual_orders",
    "accounting.preview_accrual",
    "accounting.accrual_preview",
    "accounting.post_accrual",
    "accounting.accrual_pair",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Sale,
    Purchase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderState {
    Draft,
    Confirmed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Standard,
    DownPayment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Currency {
    pub code: String,
    pub places: u32,
}

#[derive(Debug, Clone)]
pub struct SourceLine {
    pub id: String,
    pub position: i64,
    pub description: String,
    pub kind: LineKind,
    /// Delivered for a sale, received for a purchase, by the cutoff.
    pub fulfilled: Decimal,
    /// Invoiced or billed by the cutoff, before returns and credit notes.
    pub invoiced: Decimal,
    pub returned: Decimal,
    pub unit_price: Decimal,
    pub discount: Decimal,
    /// Net price credit notes by the cutoff, in the order currency.
    pub credited: Decimal,
}

#[derive(Debug, Clone)]
pub struct SourceOrder {
    pub id: String,
    pub code: String,
    pub direction: Direction,
    pub state: OrderState,
    pub company: String,
    pub version: i64,
    pub currency: Currency,
    /// Order-currency units to one base-currency unit at the cutoff.
    pub rate: Decimal,
    pub lines: Vec<SourceLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewLine {
    pub id: String,
    pub position: i64,
    pub description: String,
    pub quantity: Decimal,
    /// Discounted order-currency unit price, half up to a whole minor unit.
    pub unit_price_minor: i64,
    /// Net base-currency amount after credit notes, half up to a whole minor unit.
    pub amount_minor: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewOrder {
    pub id: String,
    pub code: String,
    pub company: String,
    pub version: i64,
    pub lines: Vec<PreviewLine>,
    pub total_minor: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub direction: Direction,
    pub currency: String,
    pub base_currency: String,
    pub base_places: u32,
    pub orders: Vec<PreviewOrder>,
    pub total_minor: i64,
}

#[derive(Debug, Clone, Copy)]
struct Exact {
    numerator: i128,
    denominator: i128,
}

fn overflow() -> AppError {
    AppError::new("accounting.accrual_amount_out_of_range")
}

fn power_of_ten(power: u32) -> Result<i128> {
    10_i128.checked_pow(power).ok_or_else(overflow)
}

impl Exact {
    fn decimal(value: Decimal) -> Result<Self> {
        Ok(Self {
            numerator: value.mantissa(),
            denominator: power_of_ten(value.scale())?,
        })
    }

    fn integer(value: i128) -> Self {
        Self {
            numerator: value,
            denominator: 1,
        }
    }

    fn multiply(self, other: Self) -> Result<Self> {
        Ok(Self {
            numerator: self
                .numerator
                .checked_mul(other.numerator)
                .ok_or_else(overflow)?,
            denominator: self
                .denominator
                .checked_mul(other.denominator)
                .ok_or_else(overflow)?,
        })
    }

    fn divide(self, other: Self) -> Result<Self> {
        if other.numerator == 0 {
            return Err(overflow());
        }
        Ok(Self {
            numerator: self
                .numerator
                .checked_mul(other.denominator)
                .ok_or_else(overflow)?,
            denominator: self
                .denominator
                .checked_mul(other.numerator)
                .ok_or_else(overflow)?,
        })
    }

    fn subtract(self, other: Self) -> Result<Self> {
        let left = self
            .numerator
            .checked_mul(other.denominator)
            .ok_or_else(overflow)?;
        let right = other
            .numerator
            .checked_mul(self.denominator)
            .ok_or_else(overflow)?;
        Ok(Self {
            numerator: left.checked_sub(right).ok_or_else(overflow)?,
            denominator: self
                .denominator
                .checked_mul(other.denominator)
                .ok_or_else(overflow)?,
        })
    }

    fn is_positive(self) -> bool {
        self.numerator > 0 && self.denominator > 0
    }

    fn round_half_up(self) -> Result<i64> {
        if self.denominator <= 0 {
            return Err(overflow());
        }
        let mut quotient = self.numerator / self.denominator;
        let remainder = self.numerator % self.denominator;
        let twice = remainder
            .checked_abs()
            .and_then(|value| value.checked_mul(2))
            .ok_or_else(overflow)?;
        if twice >= self.denominator {
            quotient = if self.numerator < 0 {
                quotient.checked_sub(1).ok_or_else(overflow)?
            } else {
                quotient.checked_add(1).ok_or_else(overflow)?
            };
        }
        i64::try_from(quotient).map_err(|_| overflow())
    }
}

fn discounted_unit_price(line: &SourceLine) -> Result<Exact> {
    if !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&line.discount) {
        return Err(
            AppError::new("accounting.accrual_discount_out_of_range").with("line", line.id.clone())
        );
    }
    Exact::decimal(line.unit_price)?
        .multiply(Exact::decimal(Decimal::ONE_HUNDRED)?.subtract(Exact::decimal(line.discount)?)?)?
        .divide(Exact::integer(100))
}

fn remaining_quantity(line: &SourceLine) -> Result<Exact> {
    Exact::decimal(line.fulfilled)?
        .subtract(Exact::decimal(line.invoiced)?)?
        .subtract(Exact::decimal(line.returned)?)
}

fn calculate_line(
    line: &SourceLine,
    order: &SourceOrder,
    base: &Currency,
) -> Result<Option<PreviewLine>> {
    let quantity = remaining_quantity(line)?;
    if !quantity.is_positive() {
        return Ok(None);
    }
    let shown_quantity = line
        .fulfilled
        .checked_sub(line.invoiced)
        .and_then(|quantity| quantity.checked_sub(line.returned))
        .ok_or_else(overflow)?;
    if !order.rate.is_sign_positive() || order.rate.is_zero() {
        return Err(
            AppError::new("accounting.accrual_rate_out_of_range").with("order", order.id.clone())
        );
    }
    let unit_price = discounted_unit_price(line)?;
    let unit_price_minor = unit_price
        .multiply(Exact::integer(power_of_ten(order.currency.places)?))?
        .round_half_up()?;
    let rate = Exact::decimal(order.rate)?;
    let base_factor = Exact::integer(power_of_ten(base.places)?);
    let gross = quantity
        .multiply(unit_price)?
        .multiply(rate)?
        .multiply(base_factor)?;
    let credit = Exact::decimal(line.credited)?
        .multiply(rate)?
        .multiply(base_factor)?;
    let amount_minor = gross.subtract(credit)?.round_half_up()?;
    if amount_minor <= 0 {
        return Ok(None);
    }
    Ok(Some(PreviewLine {
        id: line.id.clone(),
        position: line.position,
        description: line.description.clone(),
        quantity: shown_quantity,
        unit_price_minor,
        amount_minor,
    }))
}

/// Calculate the selected orders and group their eligible lines by order.
/// Every source order must have the requested direction and one currency.
pub fn preview(direction: Direction, sources: Vec<SourceOrder>, base: Currency) -> Result<Preview> {
    let mut currency: Option<String> = None;
    let mut orders = Vec::new();
    let mut total_minor = 0_i64;
    for source in sources {
        if source.direction != direction {
            return Err(
                AppError::new("accounting.accrual_mixed_directions").with("order", source.id)
            );
        }
        if source.state != OrderState::Confirmed {
            continue;
        }
        if let Some(currency) = &currency
            && currency != &source.currency.code
        {
            return Err(
                AppError::new("accounting.accrual_mixed_currencies").with("order", source.id)
            );
        }
        currency = Some(source.currency.code.clone());
        let mut lines = Vec::new();
        let mut order_total = 0_i64;
        for line in &source.lines {
            if line.kind != LineKind::Standard {
                continue;
            }
            if let Some(line) = calculate_line(line, &source, &base)? {
                order_total = order_total
                    .checked_add(line.amount_minor)
                    .ok_or_else(overflow)?;
                lines.push(line);
            }
        }
        if lines.is_empty() {
            continue;
        }
        total_minor = total_minor.checked_add(order_total).ok_or_else(overflow)?;
        orders.push(PreviewOrder {
            id: source.id,
            code: source.code,
            company: source.company,
            version: source.version,
            lines,
            total_minor: order_total,
        });
    }
    Ok(Preview {
        direction,
        currency: currency.unwrap_or_else(|| base.code.clone()),
        base_currency: base.code,
        base_places: base.places,
        orders,
        total_minor,
    })
}

impl Direction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sale => "sale",
            Self::Purchase => "purchase",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostedPair {
    pub id: String,
    pub entry: String,
    pub reversal: String,
    pub day: String,
    pub reversal_day: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pair {
    pub id: String,
    pub entry: Option<String>,
    pub reversal: Option<String>,
    pub day: String,
    pub reversal_day: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct AccrualRow {
    id: String,
    day: String,
    reversal_day: String,
    journal: String,
    company: String,
    entry: Option<String>,
    reversal: Option<String>,
}

const ACCRUAL_FIELDS: &str = "record::id(id) AS id, day, reversal_day, journal, \
     record::id(company) AS company, \
     IF entry = NONE THEN NONE ELSE record::id(entry) END AS entry, \
     IF reversal = NONE THEN NONE ELSE record::id(reversal) END AS reversal";

async fn load(handle: &Handle, id: &str, company: &str) -> Result<Option<AccrualRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ACCRUAL_FIELDS} FROM type::record('accrual', $id)
             WHERE company = type::record('company', $company)"
        ))
        .bind(("id", id.to_string()))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Read one accrual's entry links inside the current company boundary.
pub async fn pair(ctx: &Ctx, id: &str) -> Result<Option<Pair>> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, day, reversal_day, journal,
                    record::id(company) AS company,
                    IF entry = NONE THEN NONE ELSE record::id(entry) END AS entry,
                    IF reversal = NONE THEN NONE ELSE record::id(reversal) END AS reversal
             FROM accrual
             WHERE id = type::record('accrual', $id){READ_AND}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<AccrualRow> = response.take(0).map_err(AppError::from)?;
    Ok(row.map(|row| Pair {
        id: row.id,
        entry: row.entry,
        reversal: row.reversal,
        day: row.day,
        reversal_day: row.reversal_day,
    }))
}

async fn existing(
    handle: &Handle,
    preview: &Preview,
    cutoff: &str,
    company: &str,
) -> Result<Option<AccrualRow>> {
    let lines: Vec<String> = preview
        .orders
        .iter()
        .flat_map(|order| order.lines.iter().map(|line| line.id.clone()))
        .collect();
    if lines.is_empty() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(accrual) FROM accrual_line
             WHERE company = type::record('company', $company)
               AND line IN $lines AND cutoff = $cutoff AND direction = $direction
             ORDER BY accrual LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("lines", lines))
        .bind(("cutoff", cutoff.to_string()))
        .bind(("direction", preview.direction.as_str().to_string()))
        .await
        .map_err(AppError::from)?;
    let id: Option<String> = response.take(0).map_err(AppError::from)?;
    match id {
        Some(id) => load(handle, &id, company).await,
        None => Ok(None),
    }
}

async fn reserve(
    handle: &Handle,
    by: &str,
    preview: &Preview,
    cutoff: &str,
    reversal_day: &str,
    journal: &str,
    company: &str,
) -> Result<AccrualRow> {
    let id = ids::new_id();
    let orders: Vec<String> = preview
        .orders
        .iter()
        .map(|order| order.id.clone())
        .collect();
    let lines: Vec<serde_json::Value> = preview
        .orders
        .iter()
        .flat_map(|order| {
            order.lines.iter().map(move |line| {
                serde_json::json!({
                    "id": line.id,
                    "order": order.id,
                    "version": order.version,
                    "quantity": line.quantity.to_string(),
                    "unitPrice": line.unit_price_minor,
                    "amount": line.amount_minor,
                })
            })
        })
        .collect();
    let outcome = handle
        .guarded(
            "CREATE type::record('accrual', $id) SET day = $day,
                 reversal_day = $reversal_day, direction = $direction,
                 currency = $currency, journal = $journal, orders = $orders,
                 company = type::record('company', $company), created_by = $by;
             FOR $line IN $lines {
                 CREATE accrual_line SET accrual = type::record('accrual', $id),
                     company = type::record('company', $company),
                     line = $line.id, order = $line.order, cutoff = $day,
                     direction = $direction, source_version = <int> $line.version,
                     quantity = <decimal> $line.quantity,
                     unit_price_minor = <int> $line.unitPrice,
                     amount_minor = <int> $line.amount;
             };",
        )
        .bind("id", id.clone())
        .bind("day", cutoff.to_string())
        .bind("reversal_day", reversal_day.to_string())
        .bind("direction", preview.direction.as_str().to_string())
        .bind("currency", preview.currency.clone())
        .bind("journal", journal.to_string())
        .bind("orders", orders)
        .bind("company", company.to_string())
        .bind("by", by.to_string())
        .bind("lines", lines)
        .run()
        .await;
    match outcome {
        Ok(_) => load(handle, &id, company)
            .await?
            .ok_or_else(|| AppError::new("accounting.accrual_not_saved")),
        Err(error) => match existing(handle, preview, cutoff, company).await? {
            Some(found) => Ok(found),
            None => Err(error),
        },
    }
}

async fn journal_entry(handle: &Handle, posting: &str, company: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE posting = $posting AND (ledger ?? 'VUK') = 'VUK'
               AND company = type::record('company', $company){READ_AND}
             ORDER BY id LIMIT 1"
        ))
        .bind(("posting", posting.to_string()))
        .bind(("company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn named_account(handle: &Handle, code: &str, kinds: &[&str]) -> Result<String> {
    let account = ledger::by_code(handle, code)
        .await?
        .ok_or_else(|| AppError::not_found("accounting.no_such_account").on_field("account"))?;
    if account.archived {
        return Err(AppError::new("accounting.account_archived")
            .with("code", account.code)
            .on_field("account"));
    }
    if !kinds.contains(&account.kind.as_str()) {
        return Err(AppError::new("accounting.accrual_account_kind")
            .with("code", account.code)
            .with("kind", account.kind)
            .on_field("account"));
    }
    Ok(account.id)
}

async fn accounts(handle: &Handle, direction: Direction) -> Result<(String, String)> {
    let key = match direction {
        Direction::Sale => "accrual.sale",
        Direction::Purchase => "accrual.purchase",
    };
    let profile = posting::profile(handle, key).await?;
    let debit = profile
        .lines
        .iter()
        .find(|line| line.side == "debit" && line.amount == "net")
        .ok_or_else(|| AppError::new("accounting.accrual_profile_invalid").on_field("profile"))?;
    let credit = profile
        .lines
        .iter()
        .find(|line| line.side == "credit" && line.amount == "net")
        .ok_or_else(|| AppError::new("accounting.accrual_profile_invalid").on_field("profile"))?;
    let (debit_kinds, credit_kinds): (&[&str], &[&str]) = match direction {
        Direction::Sale => (&["asset"], &["income"]),
        Direction::Purchase => (&["asset", "expense"], &["liability"]),
    };
    Ok((
        named_account(handle, &debit.account, debit_kinds).await?,
        named_account(handle, &credit.account, credit_kinds).await?,
    ))
}

fn amount(minor: i64, places: u32) -> Decimal {
    Decimal::new(minor, places)
}

fn draft(accrual: &AccrualRow, preview: &Preview, accounts: &(String, String)) -> Draft {
    let mut lines = Vec::new();
    let total = amount(preview.total_minor, preview.base_places);
    if preview.direction == Direction::Sale {
        lines.push(DraftLine {
            account: accounts.0.clone(),
            partner: None,
            debit: total,
            credit: Decimal::ZERO,
            note: Some(format!("Accrued income {cutoff}", cutoff = accrual.day)),
            analytic: Vec::new(),
        });
    }
    for order in &preview.orders {
        for line in &order.lines {
            let value = amount(line.amount_minor, preview.base_places);
            let (debit, credit) = match preview.direction {
                Direction::Sale => (Decimal::ZERO, value),
                Direction::Purchase => (value, Decimal::ZERO),
            };
            lines.push(DraftLine {
                account: match preview.direction {
                    Direction::Sale => accounts.1.clone(),
                    Direction::Purchase => accounts.0.clone(),
                },
                partner: None,
                debit,
                credit,
                note: Some(format!("{}: {}", order.code, line.description)),
                analytic: Vec::new(),
            });
        }
    }
    if preview.direction == Direction::Purchase {
        lines.push(DraftLine {
            account: accounts.1.clone(),
            partner: None,
            debit: Decimal::ZERO,
            credit: total,
            note: Some(format!("Accrued expense {cutoff}", cutoff = accrual.day)),
            analytic: Vec::new(),
        });
    }
    Draft {
        year_end: None,
        day: accrual.day.clone(),
        description: format!("Accrued {} {}", preview.direction.as_str(), accrual.day),
        source: "posting",
        posting: Some(format!("accrual:{}", accrual.id)),
        reverses: None,
        document: Some(format!("accrual:{}", accrual.id)),
        journal: accrual.journal.clone(),
        company: Some(accrual.company.clone()),
        lines,
    }
}

async fn link_entry(handle: &Handle, accrual: &AccrualRow, entry: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('accrual', $id) SET entry = type::record('journal_entry', $entry)
             WHERE entry = NONE;",
        )
        .bind("id", accrual.id.clone())
        .bind("entry", entry.to_string())
        .run()
        .await
        .map(|_| ())
}

async fn ensure_entry(ctx: &Ctx, accrual: &AccrualRow, preview: &Preview) -> Result<String> {
    if let Some(entry) = &accrual.entry {
        return Ok(entry.clone());
    }
    let handle = ctx.handle();
    let by = &ctx.principal().user;
    let key = format!("accrual:{}", accrual.id);
    if let Some(entry) = journal_entry(handle, &key, &accrual.company).await? {
        link_entry(handle, accrual, &entry).await?;
        return Ok(entry);
    }
    ledger::ensure_postable(handle, &accrual.day, by).await?;
    let accounts = accounts(handle, preview.direction).await?;
    let written = ledger::write(handle, by, draft(accrual, preview, &accounts)).await;
    let entry = match written {
        Ok(entry) => entry,
        Err(error) => match journal_entry(handle, &key, &accrual.company).await? {
            Some(entry) => entry,
            None => return Err(error.with("accrual", accrual.id.clone())),
        },
    };
    link_entry(handle, accrual, &entry).await?;
    Ok(entry)
}

async fn link_reversal(handle: &Handle, accrual: &AccrualRow, reversal: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('accrual', $id)
             SET reversal = type::record('journal_entry', $reversal)
             WHERE reversal = NONE;",
        )
        .bind("id", accrual.id.clone())
        .bind("reversal", reversal.to_string())
        .run()
        .await
        .map(|_| ())
}

async fn ensure_reversal(ctx: &Ctx, accrual: &AccrualRow, entry: &str) -> Result<String> {
    if let Some(reversal) = &accrual.reversal {
        return Ok(reversal.clone());
    }
    let handle = ctx.handle();
    let by = &ctx.principal().user;
    let key = format!("reversal:{entry}");
    if let Some(reversal) = journal_entry(handle, &key, &accrual.company).await? {
        link_reversal(handle, accrual, &reversal).await?;
        return Ok(reversal);
    }
    ledger::ensure_postable(handle, &accrual.reversal_day, by).await?;
    let written = ledger::reverse_entry(handle, by, entry, &accrual.reversal_day, None).await;
    let reversal = match written {
        Ok(reversal) => reversal,
        Err(error) => match journal_entry(handle, &key, &accrual.company).await? {
            Some(reversal) => reversal,
            None => {
                return Err(error
                    .with("accrual", accrual.id.clone())
                    .with("entry", entry.to_string()));
            }
        },
    };
    link_reversal(handle, accrual, &reversal).await?;
    Ok(reversal)
}

async fn resume(ctx: &Ctx, accrual: AccrualRow, preview: &Preview) -> Result<PostedPair> {
    let entry = ensure_entry(ctx, &accrual, preview).await?;
    let reversal = ensure_reversal(ctx, &accrual, &entry).await?;
    Ok(PostedPair {
        id: accrual.id,
        entry,
        reversal,
        day: accrual.day,
        reversal_day: accrual.reversal_day,
    })
}

/// Post a freshly recalculated preview and its exact next-day reversal. The
/// source-line keys make the intent idempotent; existing journal keys let a
/// retry adopt either half already written before an interruption.
pub async fn post(
    ctx: &Ctx,
    expected: &Preview,
    current: Preview,
    cutoff: &str,
    journal: &str,
) -> Result<PostedPair> {
    let day = chrono::NaiveDate::parse_from_str(cutoff, "%Y-%m-%d")
        .map_err(|_| AppError::new("accounting.accrual_bad_cutoff").on_field("cutoff"))?;
    let cutoff = day.to_string();
    let reversal_day = (day + Duration::days(1)).to_string();
    let first = expected
        .orders
        .first()
        .ok_or_else(|| AppError::new("accounting.accrual_empty").on_field("orders"))?;
    if expected
        .orders
        .iter()
        .any(|order| order.company != first.company)
    {
        return Err(AppError::new("accounting.accrual_cross_company").on_field("orders"));
    }
    let company = company::write_company(ctx.handle(), Some(&first.company))?;
    if let Some(found) = existing(ctx.handle(), expected, &cutoff, &company).await? {
        return resume(ctx, found, expected).await;
    }
    if &current != expected {
        return Err(AppError::conflict("accounting.accrual_preview_stale").on_field("preview"));
    }
    if !ledger::JOURNALS.contains(&journal) {
        return Err(AppError::new("accounting.accrual_bad_journal").on_field("journal"));
    }
    let by = &ctx.principal().user;
    ledger::ensure_postable(ctx.handle(), &cutoff, by).await?;
    ledger::ensure_postable(ctx.handle(), &reversal_day, by).await?;
    accounts(ctx.handle(), expected.direction).await?;
    let accrual = reserve(
        ctx.handle(),
        by,
        expected,
        &cutoff,
        &reversal_day,
        journal,
        &company,
    )
    .await?;
    resume(ctx, accrual, expected).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    fn line(id: &str, fulfilled: &str, invoiced: &str, price: &str) -> SourceLine {
        SourceLine {
            id: id.into(),
            position: 1,
            description: format!("Line {id}"),
            kind: LineKind::Standard,
            fulfilled: d(fulfilled),
            invoiced: d(invoiced),
            returned: Decimal::ZERO,
            unit_price: d(price),
            discount: Decimal::ZERO,
            credited: Decimal::ZERO,
        }
    }

    fn order(lines: Vec<SourceLine>) -> SourceOrder {
        SourceOrder {
            id: "so1".into(),
            code: "SIP-2026-0001".into(),
            direction: Direction::Sale,
            state: OrderState::Confirmed,
            company: "the".into(),
            version: 3,
            currency: Currency {
                code: "TRY".into(),
                places: 2,
            },
            rate: Decimal::ONE,
            lines,
        }
    }

    #[test]
    fn discounts_returns_and_credit_notes_reduce_the_worked_line() {
        let mut line = line("l1", "10", "3", "0.005");
        line.discount = d("10");
        line.returned = d("2");
        line.credited = d("0.001");
        let preview = preview(
            Direction::Sale,
            vec![order(vec![line])],
            Currency {
                code: "TRY".into(),
                places: 2,
            },
        )
        .expect("preview");
        let line = &preview.orders[0].lines[0];
        assert_eq!(line.quantity, d("5"));
        assert_eq!(line.unit_price_minor, 0);
        // 5 * 0.005 * 90% - 0.001 = 0.0215 TL, half up to 2 minor units.
        assert_eq!(line.amount_minor, 2);
        assert_eq!(preview.total_minor, 2);
    }

    #[test]
    fn half_kurus_lines_round_half_up_individually_before_the_sum() {
        let preview = preview(
            Direction::Sale,
            vec![order(vec![
                line("l1", "1", "0", "0.005"),
                line("l2", "1", "0", "0.005"),
                line("l3", "1", "0", "0.0049"),
            ])],
            Currency {
                code: "TRY".into(),
                places: 2,
            },
        )
        .expect("preview");
        let amounts: Vec<i64> = preview.orders[0]
            .lines
            .iter()
            .map(|line| line.amount_minor)
            .collect();
        assert_eq!(amounts, vec![1, 1]);
        assert_eq!(preview.total_minor, 2);
    }

    #[test]
    fn an_existing_rate_is_applied_without_a_float_or_a_major_unit_step() {
        let mut order = order(vec![line("l1", "2", "0", "1.005")]);
        order.currency.code = "USD".into();
        order.rate = d("40.125");
        let preview = preview(
            Direction::Sale,
            vec![order],
            Currency {
                code: "TRY".into(),
                places: 2,
            },
        )
        .expect("preview");
        // 2 * 1.005 * 40.125 = 80.65125 TL, rounded once to 8065 minor units.
        assert_eq!(preview.total_minor, 8065);
        assert_eq!(preview.orders[0].lines[0].unit_price_minor, 101);
    }

    #[test]
    fn fully_invoiced_undelivered_down_payment_and_cancelled_lines_are_excluded() {
        let mut down = line("down", "2", "0", "10");
        down.kind = LineKind::DownPayment;
        let mut cancelled = order(vec![line("cancelled", "2", "0", "10")]);
        cancelled.id = "so2".into();
        cancelled.state = OrderState::Cancelled;
        let preview = preview(
            Direction::Sale,
            vec![
                order(vec![
                    line("full", "2", "2", "10"),
                    line("none", "0", "0", "10"),
                    down,
                ]),
                cancelled,
            ],
            Currency {
                code: "TRY".into(),
                places: 2,
            },
        )
        .expect("preview");
        assert!(preview.orders.is_empty());
        assert_eq!(preview.total_minor, 0);
    }

    #[test]
    fn mixed_currencies_and_directions_are_refused() {
        let mut euro = order(vec![line("l1", "1", "0", "1")]);
        euro.currency.code = "EUR".into();
        let error = preview(
            Direction::Sale,
            vec![order(vec![line("l1", "1", "0", "1")]), euro],
            Currency {
                code: "TRY".into(),
                places: 2,
            },
        )
        .expect_err("mixed currencies");
        assert_eq!(error.code, "accounting.accrual_mixed_currencies");

        let error = preview(
            Direction::Purchase,
            vec![order(vec![line("l1", "1", "0", "1")])],
            Currency {
                code: "TRY".into(),
                places: 2,
            },
        )
        .expect_err("mixed directions");
        assert_eq!(error.code, "accounting.accrual_mixed_directions");
    }
}
