//! The consistency check (spec 027; docs/invariants.md 412, 430, 445): every
//! document the ledger posts against what stands for it in the journal. One
//! not posted yet, posted at another amount, undone and not yet reversed, or
//! waiting on a closed month, is a finding — worked out when it is asked,
//! never stored, errors first. So is a shelf below zero, where a till sold
//! goods nobody has entered, and a late sale whose shelf was counted before it
//! arrived. A job runs it twice a day and tells the owner
//! and the accountant of each company with an error of its own.

use rust_decimal::Decimal;
use serde::Serialize;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::identity::Role;
use xlarge_platform::notify;

use std::collections::{BTreeMap, HashMap};

use crate::{ledger, posting};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: String,
    pub document: String,
    pub reference: String,
    pub day: String,
    /// `error` or `info`.
    pub severity: String,
    /// `not_posted`, `not_reversed`, `amount_differs`, `closed_month`,
    /// `withholding_account`, `stock_rebuilt`, `below_zero` or `counted_after`.
    pub kind: String,
    /// What the document comes to, and what stands in the journal for it.
    pub amount: Decimal,
    pub posted: Option<Decimal>,
    /// Whose books the document belongs in; none is the first company's.
    #[serde(skip)]
    pub(crate) company: Option<String>,
}

/// Every finding, errors first, then by day.
pub async fn findings(ctx: &Ctx) -> Result<Vec<Finding>> {
    let handle = ctx.handle();
    let profiles: HashMap<String, posting::Profile> = posting::profiles(handle)
        .await?
        .into_iter()
        .map(|found| (found.id.clone(), found))
        .collect();
    let documents = posting::documents(ctx, &profiles).await?;
    let mut drafter = posting::Drafter::new(handle).await?;
    let mut out = Vec::new();
    for document in documents {
        let standing = posting::standing(handle, &document.document).await?;
        let wanted = posting::wanted(&document);
        let differs = match (&standing, wanted) {
            (Some(posted), true) => {
                !drafter
                    .still_says(handle, posted, &document, &profiles)
                    .await?
            }
            _ => false,
        };
        // The day the run would write it on: a change to something posted
        // (undone, moved, or reversed and never replaced) on the run's day,
        // a document never posted on its own.
        let (day, kind) = match (&standing, wanted) {
            (None, true) if posting::times_posted(handle, &document.document).await? > 0 => {
                (ctx.today().to_string(), "not_posted")
            }
            (None, true) => (document.day.clone(), "not_posted"),
            (Some(_), true) if differs => (ctx.today().to_string(), "amount_differs"),
            (Some(_), false) => (ctx.today().to_string(), "not_reversed"),
            _ => continue,
        };
        // A document whose month is closed is not posted until somebody
        // reopens it, or asks the accountant (2026-10-03).
        let closed = ledger::closed(handle, &day[..7]).await?;
        let (severity, kind) = if closed {
            // A closed month is the finding, even when the withheld line
            // also has no account (spec 163).
            ("error", "closed_month")
        } else if kind == "not_posted"
            && document.withheld > Decimal::ZERO
            && profiles.get(&document.profile).is_some_and(|profile| {
                profile
                    .lines
                    .iter()
                    .any(|line| line.amount == "withheld" && line.account.is_empty())
            })
        {
            ("error", "withholding_account")
        } else if kind == "amount_differs" {
            ("error", kind)
        } else {
            ("info", kind)
        };
        out.push(Finding {
            id: document.document.clone(),
            document: document.document,
            reference: document.reference,
            day,
            severity: severity.into(),
            kind: kind.into(),
            amount: document.gross,
            posted: standing.map(|posted| posted.gross),
            company: document.company,
        });
    }
    // Depreciation awaits its producer to retry.
    // A payment the closed month refused is not among the documents: posting
    // it when the month opens would record money that never left. It is a
    // finding for as long as that month stays closed (spec 142).
    let places = crate::intake::places(ctx).await?;
    for row in crate::intake::refused(ctx).await? {
        let period = row.day.get(..7).unwrap_or("");
        if period.is_empty() || !ledger::closed(handle, period).await? {
            continue;
        }
        out.push(Finding {
            id: row.document.clone(),
            document: row.document,
            reference: row.reference,
            day: row.day,
            severity: "error".into(),
            kind: "closed_month".into(),
            amount: crate::intake::rounded(row.amount, places),
            posted: None,
            company: row.company.filter(|company| !company.is_empty()),
        });
    }
    for repair in xlarge_platform::books::rebuilt(ctx).await? {
        out.push(Finding {
            id: repair.id.clone(),
            document: format!("audit:{}", repair.id),
            reference: repair.sku,
            day: repair.day,
            severity: "info".into(),
            kind: "stock_rebuilt".into(),
            amount: Decimal::ZERO,
            posted: None,
            company: Some(repair.company),
        });
    }
    for shelf in xlarge_platform::books::short_shelves(ctx).await? {
        out.push(Finding {
            id: format!("stock_on_hand:{}", shelf.id),
            document: format!("stock_on_hand:{}", shelf.id),
            reference: format!(
                "{} · {} ({})",
                shelf.sku,
                shelf.place,
                shelf.qty.normalize()
            ),
            day: shelf.day.unwrap_or_else(|| ctx.today().to_string()),
            severity: "error".into(),
            kind: "below_zero".into(),
            amount: Decimal::ZERO,
            posted: None,
            company: Some(shelf.company),
        });
    }
    for line in xlarge_platform::books::recounts(ctx.handle()).await? {
        out.push(Finding {
            id: format!("recount:{}", line.id),
            document: format!("stock_move:{}", line.id),
            reference: format!("{} · {} · {}", line.sale, line.sku, line.place),
            day: line.day.unwrap_or_else(|| ctx.today().to_string()),
            severity: "error".into(),
            kind: "counted_after".into(),
            amount: Decimal::ZERO,
            posted: None,
            company: Some(line.company),
        });
    }
    out.sort_by(|a, b| {
        (a.severity != "error", &a.day, &a.document).cmp(&(
            b.severity != "error",
            &b.day,
            &b.document,
        ))
    });
    Ok(out)
}

/// What one check found, and whether anybody was told.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    pub errors: usize,
    pub notes: usize,
}

/// The check run by the job: the owner and the accountant of a company are told
/// how many errors are in its books. A producer wait has its own lifetime,
/// independent of the daily reminder for other errors.
pub async fn check(ctx: &Ctx) -> Result<Checked> {
    let found = findings(ctx).await?;
    let mut wrong = BTreeMap::<_, usize>::new();
    let mut waits = BTreeMap::<_, Vec<_>>::new();
    let mut errors = 0;
    for finding in found.iter().filter(|f| f.severity == "error") {
        errors += 1;
        let company = finding.company.as_deref().unwrap_or("the");
        if finding.kind == "closed_month" && finding.document.starts_with("fixed_asset:") {
            waits.entry(company).or_default().push(finding);
        } else {
            *wrong.entry(company).or_default() += 1;
        }
    }
    for (company, rows) in waits {
        tell_waits(ctx, company, &rows).await?;
    }
    let checked = Checked {
        errors,
        notes: found.len() - errors,
    };
    let today = ctx.today().to_string();
    for (company, count) in wrong {
        let told = [Role::Owner, Role::Accountant];
        for role in notify::roles_to_tell(ctx.handle(), company, &told).await? {
            let message = notify::Message::to(notify::To::Role(role), "accounting.alert.findings")
                .at(notify::Level::Danger)
                .with(serde_json::json!({ "count": count }))
                .pointing_at("screen:accounting.findings")
                .in_company(company)
                .once_about(
                    "accounting.findings",
                    company::series_key(&format!("{today}:{}", role.as_str()), company),
                );
            notify::raise(ctx.handle(), message).await?;
        }
    }
    Ok(checked)
}

// A role notice also reaches higher roles. Address each reader once and
// keep their read receipt independent of everyone else's.
async fn tell_waits(ctx: &Ctx, company: &str, rows: &[&Finding]) -> Result<()> {
    let handle = ctx.handle();
    let items: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                row.document.as_str(),
                format!("{} ({})", row.reference, &row.day[..7]),
            )
        })
        .collect();
    xlarge_platform::books::WAITS
        .tell_roles(handle, company, &[Role::Owner, Role::Accountant], &items)
        .await
}
