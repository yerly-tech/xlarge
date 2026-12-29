//! What the laboratory does with a customer's portal link, and what the
//! customer may read through it.

use xlarge_platform::clock::LocalDay;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::ids;
use xlarge_platform::lookup;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{AboutSample, ForPartner, Issued, Link, Opening};

/// How long a link lives before the laboratory has to issue another.
pub const LINK_DAYS: i64 = 90;

const LINK_FIELDS: &str = "record::id(id) AS id, record::id(partner) AS partner, \
                           partner.name AS partner_name, \
                           IF issued_by = NONE THEN NONE ELSE issued_by.email END AS issued_by, \
                           issued_at, expires_at, withdrawn_at, last_opened_at";

/// Issue a customer's link in the company the caller is writing in. **One live
/// link per customer in that company**: a link issued again replaces the one
/// before it — withdrawn, with every session it opened ended, in the same
/// breath — so a link that was forwarded somewhere it should not have been
/// stops working the moment a new one is sent.
pub async fn issue(ctx: &Ctx, input: ForPartner) -> Result<Issued> {
    let partner = input.partner.trim().to_string();
    let company = company::write_company(ctx.handle(), None)?;
    // The chain says which link this one replaced, as its before-image (the
    // phase-3 audit): the id and the dates, never a secret, which is not kept.
    let replaced = withdraw_live(ctx.handle(), &partner, &company).await?;
    if let Some(before) = &replaced {
        ctx.remember(before);
    }
    let issued = store_link(
        ctx.handle(),
        &partner,
        &company,
        replaced.as_ref().map(|before| before.id.clone()),
        Some(ctx.principal().user.as_str()),
    )
    .await?;
    Ok(issued)
}

/// A customer signing up on the site gets a link with nobody in the
/// laboratory named on it, in the workspace's first company. The same
/// one-live-link rule as [`issue`].
pub async fn issue_self(handle: &Handle, partner: &str) -> Result<Issued> {
    let partner = partner.trim().to_string();
    let company = company::write_company(handle, None)?;
    let _replaced = withdraw_live(handle, &partner, &company).await?;
    store_link(handle, &partner, &company, None, None).await
}

async fn store_link(
    handle: &Handle,
    partner: &str,
    company: &str,
    replaced: Option<String>,
    by: Option<&str>,
) -> Result<Issued> {
    company::write_company(handle, Some(company))?;
    let link = ids::new_id();
    let (secret, kept) = identity::new_link_secret();
    let expires_at = chrono::Utc::now() + chrono::Duration::days(LINK_DAYS);
    if let Some(by) = by {
        handle
            .conn()
            .query(
                "CREATE type::record('portal_link', $id) SET
                     partner = type::record('partner', $partner),
                     company = type::record('company', $company), secret_hash = $hash,
                     expires_at = $expires, issued_by = type::record('app_user', $by)",
            )
            .bind(("id", link.clone()))
            .bind(("partner", partner.to_string()))
            .bind(("company", company.to_string()))
            .bind(("hash", kept))
            .bind(("expires", expires_at))
            .bind(("by", by.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(link_refused)?;
    } else {
        handle
            .conn()
            .query(
                "CREATE type::record('portal_link', $id) SET
                     partner = type::record('partner', $partner),
                     company = type::record('company', $company), secret_hash = $hash,
                     expires_at = $expires, issued_by = NONE",
            )
            .bind(("id", link.clone()))
            .bind(("partner", partner.to_string()))
            .bind(("company", company.to_string()))
            .bind(("hash", kept))
            .bind(("expires", expires_at))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(link_refused)?;
    }
    Ok(Issued {
        partner: partner.to_string(),
        link,
        replaced,
        secret_link: format!("/#portal={secret}"),
        secret,
        expires_at,
    })
}

fn link_refused(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.invalid_value" || mapped.code == "db.unexpected" {
        AppError::new("customer_portal.no_such_partner").on_field("partner")
    } else {
        mapped
    }
}

/// Withdraw a customer's live link in the caller's company, and end every
/// session it opened there. The same customer's link in another company stays.
pub async fn withdraw(handle: &Handle, input: ForPartner) -> Result<Option<Link>> {
    let company = company::write_company(handle, None)?;
    withdraw_live(handle, input.partner.trim(), &company).await
}

async fn withdraw_live(handle: &Handle, partner: &str, company: &str) -> Result<Option<Link>> {
    company::write_company(handle, Some(company))?;
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE portal_link SET withdrawn_at = time::now()
             WHERE partner = type::record('partner', $partner)
               AND company = type::record('company', $company)
               AND withdrawn_at IS NONE
             RETURN {LINK_FIELDS}"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Link> = response.take(0).map_err(AppError::from)?;
    identity::end_portal_sessions_in(handle, partner, company).await?;
    Ok(rows.into_iter().next())
}

/// Every link this laboratory has issued in the caller's companies, newest
/// first and by the customer's name (spec 008).
pub async fn links(handle: &Handle, page: Page) -> Result<Listing<Link>> {
    let mut filter: Vec<&str> = vec![company::READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(partner.name) CONTAINS fn::fold_key($query)");
    }
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    // The link table is PERMISSIONS NONE: its rows are read on the editor
    // connection, with the company predicate bound below.
    xlarge_platform::page::read_editor(
        handle,
        xlarge_platform::page::Source {
            table: "portal_link",
            fields: LINK_FIELDS,
            order_by: "issued_at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: true,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Link| Cursor::at(row.issued_at.to_rfc3339(), row.id.clone()),
    )
    .await
}

/// A customer opens their link: a live, unexpired link opens a portal session
/// for that customer; anything else — a link nobody issued, one withdrawn or
/// replaced, one past its day — is the same refusal, so a stranger learns
/// nothing by trying (invariant 873).
///
/// Called at the door, before there is a session: the server lets this one
/// action in with none, beside signing in.
pub async fn open(handle: &Handle, input: Opening) -> Result<Opened> {
    let secret = input.link.trim().trim_start_matches("/#portal=");
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(partner) AS partner,
                     record::id(company ?? type::record('company', 'the')) AS company
              FROM portal_link
             WHERE secret_hash = $hash AND withdrawn_at IS NONE AND expires_at > time::now()
             LIMIT 1",
        )
        .bind(("hash", identity::digest_of(secret)))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let found = found
        .into_iter()
        .next()
        // A refusal, not "no session": the client answers 401 by showing the
        // sign-in screen, which a customer has no account for.
        .ok_or_else(|| AppError::new("customer_portal.no_such_link"))?;
    let partner = found["partner"].as_str().unwrap_or_default().to_string();
    let link = found["id"].as_str().unwrap_or_default().to_string();
    let company = found["company"].as_str().unwrap_or("the").to_string();
    handle
        .conn()
        .query("UPDATE type::record('portal_link', $id) SET last_opened_at = time::now()")
        .bind(("id", link.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let (token, expires_at) = identity::open_portal_session_in(handle, &partner, &company).await?;
    // Withdrawn, or replaced, in the moment between the read above and the
    // session below: the withdrawal ended the sessions it could see, and this
    // one it could not, so it would have lived its eight hours. Asked again
    // now the session exists, and ended if the link is gone (the phase-3
    // audit).
    let still: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT id FROM type::record('portal_link', $id)
             WHERE withdrawn_at IS NONE AND expires_at > time::now()",
        )
        .bind(("id", link.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if still.is_empty() {
        identity::revoke_token(handle, &token).await?;
        return Err(AppError::new("customer_portal.no_such_link"));
    }
    Ok(Opened {
        session: serde_json::json!({ "token": token, "expiresAt": expires_at }),
        link,
        partner,
    })
}

/// What opening a link gave: the session, which is all the browser is told,
/// and which link and whose it was, which the chain is told — an opening the
/// chain recorded as `{}` could not say which customer's link was used (the
/// phase-3 audit).
#[derive(Debug)]
pub struct Opened {
    pub session: serde_json::Value,
    pub link: String,
    pub partner: String,
}

/// The customer this portal session may read. Every portal action asks it
/// first, and an action reached any other way has no customer to answer for.
fn customer(ctx: &Ctx) -> Result<String> {
    ctx.principal()
        .portal
        .clone()
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))
}

/// This customer's samples, newest first — theirs and nobody else's. The
/// samples are the laboratory's (`lab_samples`, a module the portal uses):
/// asked through the platform's lookups by name (spec 207 step 1.4), and none
/// where the workspace has no laboratory.
pub async fn samples(ctx: &Ctx, page: Page) -> Result<Listing<serde_json::Value>> {
    let partner = customer(ctx)?;
    let none = Listing {
        rows: Vec::new(),
        next_cursor: None,
    };
    if !ctx.workspace_has("lab_samples") {
        return Ok(none);
    }
    let found = lookup::ask(
        ctx.handle(),
        "lab_samples.samples_of",
        serde_json::json!({ "partner": partner, "page": page }),
    )
    .await?;
    let mut listing = found.unwrap_or(none);
    for row in &mut listing.rows {
        // An older listing sends the moment instead of the day.
        if row["receivedOn"].is_null()
            && let Some(day) = row["receivedAt"]
                .as_str()
                .and_then(|at| day_of(at, ctx.timezone()))
        {
            row["receivedOn"] = serde_json::json!(day);
        }
    }
    Ok(listing)
}

/// The day this moment falls on where the workspace is. The database writes
/// moments in UTC, whose day is another one for hours every night. A plain
/// date is that day already.
fn day_of(at: &str, timezone: &str) -> Option<String> {
    if at.parse::<chrono::NaiveDate>().is_ok() {
        return Some(at.to_owned());
    }
    let at = chrono::DateTime::parse_from_rfc3339(at).ok()?;
    Some(LocalDay::of(at.to_utc(), timezone).to_string())
}

/// This customer's report for one sample. A sample that is not theirs is not
/// found — the same answer as one nobody has — so the portal says nothing about
/// another customer's work, not even that it exists. A workspace without the
/// laboratory's samples and reports has no sample to find.
pub async fn report(ctx: &Ctx, sample: &str) -> Result<Listing<serde_json::Value>> {
    let partner = customer(ctx)?;
    let no_such = || AppError::not_found("customer_portal.no_such_sample");
    if !ctx.workspace_has("lab_samples") || !ctx.workspace_has("lab_reports") {
        return Err(no_such());
    }
    let theirs = lookup::ask::<Option<String>>(
        ctx.handle(),
        "lab_samples.partner_of",
        serde_json::json!({ "id": sample }),
    )
    .await?
    .flatten();
    if theirs.as_deref() != Some(partner.as_str()) {
        return Err(no_such());
    }
    lookup::ask(
        ctx.handle(),
        "lab_reports.report",
        serde_json::json!({ "sample": sample }),
    )
    .await?
    .ok_or_else(no_such)
}

/// Only the laboratory's answer can select an attachment. Older laboratories
/// return result lines and still use the ordinary table export.
async fn report_answer(listing: Listing<serde_json::Value>) -> Result<serde_json::Value> {
    use serde_json::json;

    let Some(row) = listing.rows.first() else {
        return xlarge_platform::page::answer(listing).await;
    };
    if row["state"].is_null() && row["file"].is_null() {
        return xlarge_platform::page::answer(listing).await;
    }
    // A file leaves only under the one word that says it was issued. A draft,
    // a withdrawn report or a word this build does not know is no report.
    match row["state"].as_str() {
        Some("issued") => {}
        Some(state @ ("no_report_yet" | "rejected")) => {
            let rejected = state == "rejected";
            let code = if rejected {
                "customer_portal.rejected"
            } else {
                "customer_portal.no_report_yet"
            };
            return Ok(json!({
                "rows": [{"unavailable": true, "noReportYet": !rejected, "rejected": rejected}],
                "printed": {"unavailable": code}
            }));
        }
        _ => return Err(AppError::internal("lookup.bad_answer")),
    }

    let file = row["file"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| AppError::not_found("files.not_found"))?;
    let number = row["reportNo"]
        .as_str()
        .ok_or_else(|| AppError::internal("lookup.bad_answer"))?;
    let revision = match &row["revision"] {
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Number(value) => value.to_string(),
        _ => return Err(AppError::internal("lookup.bad_answer")),
    };
    let filename = [number, "-r", &revision, ".pdf"]
        .concat()
        .replace(['/', '\\'], "-");
    Ok(json!({
        "rows": listing.rows,
        "printed": {"issuedFile": file, "issuedFilename": filename}
    }))
}

/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "customer_portal.issue",
        kind: "portal_link",
        id: "id",
    },
    SubjectDef {
        action: "customer_portal.withdraw",
        kind: "portal_link",
        id: "id",
    },
    SubjectDef {
        action: "customer_portal.add_address",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "customer_portal.edit_address",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "customer_portal.prefer_address",
        kind: "partner",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "customer_portal.issue",
            permission: "customer_portal.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Issue a customer's portal link, replacing the one before it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ForPartner = read(input)?;
                    let issued = issue(&ctx, input).await?;
                    serde_json::to_value(issued)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "customer_portal.withdraw",
            permission: "customer_portal.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Withdraw a customer's portal link, ending whatever it opened",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ForPartner = read(input)?;
                    let withdrawn = withdraw(ctx.handle(), input).await?;
                    serde_json::to_value(withdrawn)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "customer_portal.links",
            permission: "customer_portal.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every portal link issued, newest first; never a secret",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let listing = links(ctx.handle(), page).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "customer_portal.samples",
            permission: "customer_portal.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A customer's own samples, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let listing = samples(&ctx, page).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "customer_portal.report",
            permission: "customer_portal.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A customer's report for one of their own samples",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let about: AboutSample = read(input)?;
                    let sample = about
                        .sample
                        .ok_or_else(|| AppError::new("field.required").on_field("sample"))?;
                    report_answer(report(&ctx, &sample).await?).await
                })
            },
        },
    ]
    .into_iter()
    // The customer's quotes and their decision (spec 018).
    .chain(crate::quotes::definitions())
    // The customer's issued invoices (spec 020).
    .chain(crate::invoices::definitions())
    // A project shared with the customer (spec 178, C54).
    .chain(crate::projects::definitions())
    // The customer's orders, addresses and the default (spec 178, B14).
    .chain(crate::account::definitions())
    .collect()
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["customer_portal.issue", "customer_portal.withdraw"],
    };
