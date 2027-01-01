//! What the books are owed by the modules that move goods (spec 079).
//!
//! Stock writes a delivery's cost and a customer's return, purchase a
//! receipt's value, each as the platform's `books.entry_due` inside the
//! transaction that moved them. The subscriber keeps each here once — an event
//! may be delivered twice, a document is kept once — and the posting run also
//! collects what is still waiting before reading them beside invoices and
//! posting them by their profile. The ordinary drain still owns event delivery.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::ToPost;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

/// Keep one entry due, unless it is already kept.
pub async fn keep(ctx: &Ctx, payload: &serde_json::Value) -> Result<()> {
    let due = books::read(payload)?;
    ctx.handle()
        .guarded(
            "IF !record::exists(type::record('posting_intake', $document)) {
                 CREATE type::record('posting_intake', $document) SET
                     document = $document, profile = $profile, day = $day,
                     reference = $reference,
                     partner = IF ($partner ?? NONE) = NONE THEN NONE
                               ELSE type::record('partner', $partner) END,
                     amount = type::decimal($amount), vat = type::decimal($vat),
                     other = type::decimal($other),
                     lines = array::map($lines, |$line| {
                         product: $line.product, sku: $line.sku, name: $line.name,
                         qty: type::decimal($line.qty), cost: type::decimal($line.cost)
                     }),
                     account = $account ?? NONE, contra = $contra ?? NONE,
                     company = IF ($company ?? '') = '' THEN NONE
                               ELSE type::record('company', $company) END;
             };",
        )
        .bind(
            "lines",
            due.lines
                .iter()
                .map(|line| {
                    serde_json::json!({
                        "product": line.product, "sku": line.sku, "name": line.name,
                        "qty": line.qty.to_string(), "cost": line.cost.to_string(),
                    })
                })
                .collect::<Vec<_>>(),
        )
        .bind("document", due.document)
        .bind("profile", due.kind)
        .bind("day", due.day)
        .bind("reference", due.reference)
        .bind("partner", due.partner)
        .bind("amount", due.amount.to_string())
        .bind("vat", due.vat.to_string())
        .bind("other", due.other.to_string())
        .bind("account", due.account)
        .bind("contra", due.contra)
        .bind("company", due.company)
        .run()
        .await?;
    Ok(())
}

/// Collect book events the scheduled drain has not reached yet. Keeping them
/// is idempotent; delivery remains the drain's work, and unrelated events stay
/// untouched.
pub(crate) async fn collect_pending(ctx: &Ctx) -> Result<()> {
    for event in xlarge_platform::event::pending(ctx.handle()).await? {
        if event.name == books::DUE {
            keep(ctx, &event.payload).await?;
        }
    }
    Ok(())
}

/// One entry kept, as the posting run and the profitability report read it.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub(crate) struct Kept {
    pub document: String,
    pub profile: String,
    pub day: String,
    pub reference: String,
    pub partner: Option<String>,
    pub partner_name: Option<String>,
    pub amount: Decimal,
    /// The VAT inside the amount, for a counter sale (spec 088).
    #[serde(default)]
    pub vat: Decimal,
    /// A part inside its net, a payroll's social security (spec 130).
    #[serde(default)]
    pub other: Decimal,
    pub lines: Vec<KeptLine>,
    /// The entry's own account, where its profile posts a line to `*`
    /// (spec 113).
    #[serde(default)]
    pub account: Option<String>,
    /// Its other own account, where a profile line names `**` (spec 114).
    #[serde(default)]
    pub contra: Option<String>,
    /// The company whose books this entry belongs in (spec 189). None is a
    /// row written before the field, or a payload that did not name one:
    /// the posting run then uses the company the request is working in.
    #[serde(default)]
    pub company: Option<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub(crate) struct KeptLine {
    pub product: String,
    pub sku: String,
    pub name: String,
    pub qty: Decimal,
    pub cost: Decimal,
}

const KEPT_FIELDS: &str = "document, profile, day, reference,
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner,
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, amount, vat ?? 0dec AS vat, other ?? 0dec AS other,
     lines, account, contra,
     IF company = NONE THEN NONE ELSE record::id(company) END AS company";

/// The entries kept whose day falls in a range, both ends counted.
///
/// Profitability reads this, so it keeps to the request's companies. A row
/// with no company is `company:the`, the same rule as the journal. The night
/// run is the machine's and sees every company, so [`to_post`] still gives it
/// every company's goods.
pub(crate) async fn kept_between(ctx: &Ctx, from: &str, to: &str) -> Result<Vec<Kept>> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {KEPT_FIELDS} FROM posting_intake
             WHERE day >= $from AND day <= $to AND {READ_IN}
             ORDER BY day, document"
        ))
        .bind(("from", from.to_string()))
        .bind(("to", to.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The places of the workspace's currency, which the books round to.
pub(crate) async fn places(ctx: &Ctx) -> Result<u32> {
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    Ok(
        xlarge_module_currency::published::by_code(ctx.handle(), &base)
            .await?
            .and_then(|found| u32::try_from(found.places).ok())
            .unwrap_or(2),
    )
}

/// An amount in the books' places.
pub(crate) fn rounded(amount: Decimal, places: u32) -> Decimal {
    let mut amount = Rounding::HalfUp.apply(amount, places);
    amount.rescale(places);
    amount
}

/// What an entry kept posts: the sum of its lines' costs, each rounded, so a
/// profit read product by product meets the ledger to the cent; its own
/// amount, rounded, where nothing moved line by line.
pub(crate) fn posted_amount(kept: &Kept, places: u32) -> Decimal {
    if kept.lines.is_empty() {
        rounded(kept.amount, places)
    } else {
        kept.lines
            .iter()
            .map(|line| rounded(line.cost, places))
            .sum()
    }
}

/// Closed-period findings have no journal entry yet. A refused payment
/// never posts, while a producer retry removes its own wait atomically.
#[derive(Deserialize, SurrealValue)]
pub(crate) struct Refused {
    pub document: String,
    pub reference: String,
    pub day: String,
    pub amount: Decimal,
    pub company: Option<String>,
}

pub(crate) async fn refused(ctx: &Ctx) -> Result<Vec<Refused>> {
    let (open, companies) = company::bound(ctx.handle());
    const FIELDS: &str =
        "document, reference, day, amount, record::id(company ?? company:the) AS company";
    // The table is private. Keep the reader's company predicate on the server connection.
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM posting_intake WHERE profile = $profile AND {READ_IN};
             SELECT {FIELDS} FROM posting_wait WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("profile", books::kind::SUPPLIER_PAYMENT_REFUSED.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Refused> = response.take(0).map_err(AppError::from)?;
    rows.append(&mut response.take(1).map_err(AppError::from)?);
    Ok(rows)
}

/// Every entry kept for the companies this request sees, as the posting run
/// reads a document: standing, in the workspace's currency rounded to its
/// places, its whole amount the gross a profile's lines name.
pub(crate) async fn to_post(ctx: &Ctx) -> Result<Vec<ToPost>> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {KEPT_FIELDS} FROM posting_intake WHERE {READ_IN} ORDER BY day, document"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let kept: Vec<Kept> = response.take(0).map_err(AppError::from)?;
    // A refused payment was never recorded. It stays here so the check can
    // name it, and it is not a document the run posts — opening the month
    // later must not post money that did not leave (spec 142).
    let kept: Vec<Kept> = kept
        .into_iter()
        .filter(|row| row.profile != books::kind::SUPPLIER_PAYMENT_REFUSED)
        .collect();
    if kept.is_empty() {
        return Ok(Vec::new());
    }
    let places = places(ctx).await?;
    Ok(kept
        .into_iter()
        .map(|row| {
            let amount = posted_amount(&row, places);
            let vat = rounded(row.vat, places);
            let other = rounded(row.other, places);
            ToPost {
                document: row.document,
                profile: row.profile,
                day: row.day,
                partner: row.partner.unwrap_or_default(),
                reference: row.reference,
                live: true,
                undone_on: None,
                net: amount - vat,
                vat,
                other,
                gross: amount,
                withheld: Decimal::ZERO,
                account: row.account,
                debit_of: None,
                other_debits: Vec::new(),
                settlement_fx: false,
                contra: row.contra,
                company: row.company.filter(|company| !company.is_empty()),
            }
        })
        .collect())
}
