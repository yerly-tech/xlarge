//! Future drafts post on their own day (spec 196).
//!
//! A number is given only when the entry is posted, so the gaps a resequence
//! wizard repairs do not arise. A draft invoice always has a partner, and
//! both must opt in. A journal draft with no partner posts on the document's
//! opt-in alone. Vendor bills are posted by purchase through [`DueBills`].

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::ledger::{self, Draft, DraftLine};
use crate::model::SimpleEntry;

/// What one daily run posted.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Posted {
    pub drafts: u32,
    pub invoices: u32,
    pub bills: u32,
}

/// A journal draft waiting for its day.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub id: String,
    pub day: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
struct StoredLine {
    account: String,
    #[serde(default)]
    partner: Option<String>,
    debit: Decimal,
    credit: Decimal,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Waiting {
    year_end: Option<String>,
    id: String,
    day: String,
    description: String,
    journal: String,
    lines: Vec<StoredLine>,
    #[serde(default)]
    partner: Option<String>,
    /// The company the draft was held in. None is a row from before the field.
    #[serde(default)]
    company: Option<String>,
}

/// Purchase posts supplier bills whose day has arrived. Accounting does not
/// depend on purchase (ADR 0050): purchase implements this and the host wires it.
pub trait DueBills: Send + Sync {
    fn post_due<'a>(
        &'a self,
        ctx: &'a Ctx,
    ) -> Pin<Box<dyn Future<Output = Result<u32>> + Send + 'a>>;
}

static BILLS: OnceLock<&'static dyn DueBills> = OnceLock::new();

/// The host calls this once. A second call is ignored.
pub fn wire(port: &'static dyn DueBills) {
    let _ = BILLS.set(port);
}

pub fn is_wired() -> bool {
    BILLS.get().is_some()
}

async fn post_bills(ctx: &Ctx) -> Result<u32> {
    match BILLS.get() {
        Some(port) if ctx.workspace_has("purchase") => port.post_due(ctx).await,
        _ => Ok(0),
    }
}

/// Journal drafts, then invoices, then vendor bills. An invoice that is
/// refused stays a draft and says why itself. A journal draft or a bill has no
/// screen to say it on, so its refusal is this run's own answer, once
/// everything else has been posted. A failure that is about no document, a
/// database that is down among them, stops the run where it is.
pub async fn run(ctx: &Ctx) -> Result<Posted> {
    let drafts = refusal(post_drafts(ctx).await)?;
    // Each kind is posted by itself, and one whose module is read-only waits.
    let invoices = if ctx.is_read_only("invoice") {
        0
    } else {
        xlarge_module_invoice::published::autopost_due(ctx).await?
    };
    let bills = if ctx.is_read_only("purchase") {
        Ok(0)
    } else {
        post_bills(ctx).await
    };
    Ok(Posted {
        drafts: drafts?,
        invoices,
        bills: bills?,
    })
}

/// A refusal about one document, to be said at the end; any other failure now.
fn refusal(posted: Result<u32>) -> Result<Result<u32>> {
    match posted {
        Err(err) if err.status >= 500 => Err(err),
        posted => Ok(posted),
    }
}

fn partner_account(code: &str) -> bool {
    ["12", "13", "32", "33", "34"]
        .iter()
        .any(|group| code.trim().starts_with(group))
}

async fn account_id(handle: &Handle, code: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, archived FROM account WHERE code = $code LIMIT 1")
        .bind(("code", code.trim().to_ascii_uppercase()))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Named {
        id: String,
        archived: bool,
    }
    let found: Vec<Named> = response.take(0).map_err(AppError::from)?;
    let found = found.into_iter().next().ok_or_else(|| {
        AppError::not_found("accounting.no_such_account")
            .with("code", code.trim())
            .on_field("lines")
    })?;
    if found.archived {
        return Err(AppError::new("accounting.account_archived")
            .with("code", code.trim())
            .on_field("lines"));
    }
    Ok(found.id)
}

/// Hold two lines until `day`, which has to be after today. The form is the
/// document's opt-in. A named partner must already have opted in.
pub async fn hold_simple(ctx: &Ctx, input: SimpleEntry) -> Result<Held> {
    let handle = ctx.handle();
    let description = tidy(Some(input.description))
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let day = ledger::a_day(input.day.as_deref().unwrap_or(""), "day")?;
    if day.as_str() <= ctx.today().to_string().as_str() {
        return Err(AppError::new("accounting.hold_is_for_a_future_day").on_field("day"));
    }
    let amount = input.amount;
    if amount <= Decimal::ZERO {
        return Err(AppError::new("accounting.amount_below_zero").on_field("amount"));
    }
    let places = crate::intake::places(ctx).await?;
    if amount.scale() > places && amount.normalize().scale() > places {
        return Err(AppError::new("accounting.amount_places")
            .with("places", places.to_string())
            .on_field("amount"));
    }
    let partner = tidy(input.partner);
    if let Some(partner) = &partner
        && !xlarge_module_partners::published::auto_post(handle, partner).await?
    {
        return Err(AppError::new("accounting.partner_does_not_autopost").on_field("partner"));
    }
    let debit = account_id(handle, &input.debit_account).await?;
    let credit = account_id(handle, &input.credit_account).await?;
    let on_debit = partner
        .clone()
        .filter(|_| partner_account(&input.debit_account));
    let on_credit = partner
        .clone()
        .filter(|_| partner_account(&input.credit_account));
    let lines = vec![
        StoredLine {
            account: debit,
            partner: on_debit,
            debit: amount,
            credit: Decimal::ZERO,
        },
        StoredLine {
            account: credit,
            partner: on_credit,
            debit: Decimal::ZERO,
            credit: amount,
        },
    ];
    let company = company::write_company(handle, None)?;
    let id = ids::new_id();
    let written = handle
        .conn()
        .query(
            "CREATE type::record('journal_draft', $id) SET
                 day = $day, year_end = $year_end ?? NONE, description = $description, journal = 'general',
                 lines = $lines, auto_post = 'at_date',
                 partner = IF ($partner ?? NONE) = NONE THEN NONE
                           ELSE type::record('partner', $partner) END,
                 state = 'draft',
                 company = type::record('company', $company),
                 created_by = $by",
        )
        .bind(("id", id.clone()))
        .bind(("day", day.clone()))
        .bind(("year_end", crate::ledger::year_end(input.year_end)))
        .bind(("description", description))
        .bind(("lines", lines))
        .bind(("partner", partner))
        .bind(("company", company))
        .bind(("by", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?;
    written.check().map_err(AppError::from)?;
    Ok(Held {
        id,
        day,
        state: "draft".into(),
    })
}

/// The entry already written for this posting key, when a retry meets the
/// unique index instead of writing another one.
async fn entry_for_posting(handle: &Handle, posting: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE posting = $posting AND (ledger ?? 'VUK') = 'VUK' AND {READ_IN} ORDER BY id LIMIT 1"
        ))
        .bind(("posting", posting.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Post drafts whose day has arrived. A named partner who has not opted in
/// waits. A draft with no partner posts on the document's opt-in. One that is
/// refused is left, the rest are posted, and the first refusal is the answer.
pub async fn post_drafts(ctx: &Ctx) -> Result<u32> {
    let handle = ctx.handle();
    let today = ctx.today().to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, day, year_end, description, journal, lines,
                    IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner,
                    IF company = NONE THEN NONE ELSE record::id(company) END AS company
             FROM journal_draft
             WHERE state = 'draft' AND auto_post = 'at_date' AND day <= $today
               AND {READ_IN}"
        ))
        .bind(("today", today))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    let mut posted = 0u32;
    let mut first = None;
    for row in waiting {
        if let Some(partner) = &row.partner
            && !xlarge_module_partners::published::auto_post(handle, partner).await?
        {
            continue;
        }
        let posting = format!("draft:{}", row.id);
        let written = ledger::write(
            handle,
            &ctx.principal().user,
            Draft {
                day: row.day.clone(),
                year_end: row.year_end,
                description: row.description.clone(),
                source: "manual",
                posting: Some(posting.clone()),
                reverses: None,
                document: None,
                journal: row.journal.clone(),
                company: row.company.clone().filter(|id| !id.is_empty()),
                lines: row
                    .lines
                    .iter()
                    .map(|line| DraftLine {
                        account: line.account.clone(),
                        partner: line.partner.clone(),
                        debit: line.debit,
                        credit: line.credit,
                        note: None,
                        analytic: Vec::new(),
                    })
                    .collect(),
            },
        )
        .await;
        let entry = match written {
            Ok(id) => id,
            Err(err) if err.code == "db.duplicate" => {
                entry_for_posting(handle, &posting).await?.ok_or(err)?
            }
            Err(err) if err.status >= 500 => return Err(err),
            Err(err) => {
                first.get_or_insert(err);
                continue;
            }
        };
        let (open, companies) = company::bound(handle);
        let written = handle
            .conn()
            .query(format!(
                "UPDATE type::record('journal_draft', $id) SET
                     state = 'posted',
                     entry = type::record('journal_entry', $entry),
                     version = version + 1
                 WHERE state = 'draft' AND {READ_IN}"
            ))
            .bind(("id", row.id))
            .bind(("entry", entry))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?;
        written.check().map_err(AppError::from)?;
        posted += 1;
    }
    first.map_or(Ok(posted), Err)
}
