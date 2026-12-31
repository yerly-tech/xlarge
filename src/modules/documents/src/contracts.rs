//! Contracts (spec 021).
//!
//! A customer's or a supplier's agreement, numbered from the `SZL-` series,
//! with a partner that exists (docs/invariants.md 834). It starts as a draft
//! (847) and moves draft → active → expired or terminated, expired → active
//! when renewed (846), a step moving nothing else (845). Once it is no longer a
//! draft, a change to its terms keeps the terms before in its amendment trail;
//! the database writes that row, so no write skips it. Expiring soon is worked
//! out when asked (821), and the managers are told thirty days before a
//! contract ends.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::documents::{a_day, numbered, partner_named, tidy};
use crate::model::{
    Amendment, At, Contract, ContractChange, ContractFilter, ContractRow, NewContract,
};

const SERIES: &str = "documents.contract";
const KINDS: [&str; 3] = ["customer", "supplier", "other"];
const RENEWALS: [&str; 3] = ["none", "automatic", "notice"];

const FIELDS: &str = "record::id(id) AS id, number, title, record::id(partner) AS partner, \
     partner.name AS partner_name, kind, starts_on, ends_on, value, currency, renewal, renewal_months, \
     IF document = NONE THEN NONE ELSE record::id(document) END AS document, \
     IF document = NONE THEN NONE ELSE document.number END AS document_number, \
     note, state, version";

const AMENDMENT_FIELDS: &str = "record::id(id) AS id, title, partner.name AS partner_name, kind, \
     starts_on, ends_on, value, currency, renewal, renewal_months, note, replaced_in_version, \
     <string> replaced_at AS replaced_at";

fn in_thirty_days(today: &str) -> Result<String> {
    let day = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d")
        .map_err(|_| AppError::internal("documents.bad_day"))?;
    Ok((day + chrono::Duration::days(30))
        .format("%Y-%m-%d")
        .to_string())
}

/// Active and ending within thirty days, or past its end and not yet expired
/// or renewed (821).
fn expiring(row: &ContractRow, horizon: &str) -> bool {
    row.state == "active"
        && ((row.renewal == "automatic" && row.renewal_months.is_none())
            || row.ends_on.as_deref().is_some_and(|ends| ends <= horizon))
}

async fn row(handle: &Handle, id: &str) -> Result<ContractRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('contract', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ContractRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("documents.no_such_contract").on_field("id"))
}

/// A contract, whether it ends soon, and its amendment trail.
pub async fn get(ctx: &Ctx, id: &str) -> Result<Contract> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {AMENDMENT_FIELDS} FROM contract_amendment
             WHERE contract = type::record('contract', $id) ORDER BY replaced_at DESC"
        ))
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let amendments: Vec<Amendment> = response.take(0).map_err(AppError::from)?;
    let today = ctx.today().to_string();
    let horizon = in_thirty_days(&today)?;
    Ok(Contract {
        expiring: expiring(&row, &horizon),
        missing_term: matches!(row.state.as_str(), "draft" | "active")
            && row.renewal == "automatic"
            && row.renewal_months.is_none(),
        suggested_months: row
            .ends_on
            .as_deref()
            .and_then(|end| suggestion(&row.starts_on, end)),
        draft: row.state == "draft",
        active: row.state == "active",
        expired: row.state == "expired",
        open: row.state != "terminated",
        amendments,
        row,
    })
}

/// A page of contracts, newest first, by number, title or counterparty, by
/// state and kind, and the ones expiring soon.
pub async fn list(ctx: &Ctx, page: Page, filter: ContractFilter) -> Result<Listing<ContractRow>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(kind) = tidy(filter.kind).filter(|kind| kind != "all") {
        conditions.push("kind = $kind");
        binds.push(("kind", serde_json::json!(kind)));
    }
    if tidy(filter.expiring).as_deref() == Some("yes") {
        conditions.push("state = 'active' AND ((ends_on != NONE AND ends_on <= $horizon) OR (renewal = 'automatic' AND renewal_months = NONE))");
        binds.push((
            "horizon",
            serde_json::json!(in_thirty_days(&ctx.today().to_string())?),
        ));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "contract",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ContractRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// A partner's contracts, for the card on its screen.
pub async fn of_partner(handle: &Handle, partner: &str) -> Result<Listing<ContractRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM contract WHERE partner = type::record('partner', $partner)
             ORDER BY number DESC LIMIT 200"
        ))
        .bind(("partner", partner.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    Ok(Listing {
        rows: response.take(0).map_err(AppError::from)?,
        next_cursor: None,
    })
}

fn one_of(
    given: Option<String>,
    allowed: &[&str],
    fallback: &str,
    field: &str,
    code: &str,
) -> Result<String> {
    let value = tidy(given).unwrap_or_else(|| fallback.to_string());
    if allowed.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(AppError::new(code).on_field(field))
    }
}

async fn document_named(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('document', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("documents.no_such_document").on_field("document"))
}

async fn resume_contracts(handle: &Handle, year: &str) -> Result<()> {
    series::resume(handle, SERIES, year, async {
        handle
            .conn()
            .query("SELECT VALUE number FROM contract")
            .await?
            .check()
    })
    .await
}

/// A new contract, always a draft (847).
pub async fn create(ctx: &Ctx, input: NewContract) -> Result<Contract> {
    let handle = ctx.handle();
    let title =
        tidy(Some(input.title)).ok_or_else(|| AppError::new("field.required").on_field("title"))?;
    let partner = partner_named(handle, &input.partner).await?;
    let kind = one_of(
        input.kind,
        &KINDS,
        "customer",
        "kind",
        "documents.no_such_kind",
    )?;
    let renewal = one_of(
        input.renewal,
        &RENEWALS,
        "none",
        "renewal",
        "documents.no_such_renewal",
    )?;
    if input.renewal_months.is_some() && renewal != "automatic" {
        return Err(AppError::new("documents.term_requires_automatic").on_field("renewalMonths"));
    }
    let starts_on = a_day(&input.starts_on, "startsOn")?;
    let ends_on = match tidy(input.ends_on) {
        Some(day) => Some(a_day(&day, "endsOn")?),
        None => None,
    };
    let document = match tidy(input.document) {
        Some(document) => Some(document_named(handle, &document).await?),
        None => None,
    };
    let id = ids::new_id();
    let take = numbered(ctx, SERIES, "SZL-", &starts_on).await?;
    let _one_at_a_time = series::hold(handle).await;
    resume_contracts(handle, &starts_on[..4]).await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('contract', $id) SET number = $number, title = $title,
                 partner = type::record('partner', $partner), kind = $kind,
                 starts_on = $starts_on, ends_on = $ends_on ?? NONE,
                 value = IF ($value ?? NONE) = NONE THEN NONE ELSE type::decimal($value) END,
                 currency = $currency ?? NONE, renewal = $renewal, renewal_months = $months ?? NONE,
                 document = IF ($document ?? NONE) = NONE THEN NONE
                            ELSE type::record('document', $document) END,
                 note = $note ?? NONE, created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("title", title)
        .bind("partner", partner)
        .bind("kind", kind)
        .bind("starts_on", starts_on)
        .bind("ends_on", ends_on)
        .bind("months", input.renewal_months)
        .bind(
            "value",
            input.value.map(|value| value.normalize().to_string()),
        )
        .bind(
            "currency",
            tidy(input.currency).map(|code| code.to_ascii_uppercase()),
        )
        .bind("renewal", renewal)
        .bind("document", document)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(ctx, &id).await
}

/// Its terms changed, at the version read; past the draft, the terms before
/// are kept in its trail, and a terminated contract changes no more.
pub async fn update(ctx: &Ctx, change: ContractChange) -> Result<Contract> {
    let handle = ctx.handle();
    let found = row(handle, &change.id).await?;
    if found.version != change.version {
        return Err(AppError::conflict("documents.stale").on_field("version"));
    }
    if found.state == "terminated" {
        return Err(AppError::new("documents.contract_closed").on_field("state"));
    }
    let partner = match tidy(change.partner) {
        Some(partner) => Some(partner_named(handle, &partner).await?),
        None => None,
    };
    let kind = match change.kind {
        Some(kind) => Some(one_of(
            Some(kind),
            &KINDS,
            "",
            "kind",
            "documents.no_such_kind",
        )?),
        None => None,
    };
    let renewal = match change.renewal {
        Some(renewal) => Some(one_of(
            Some(renewal),
            &RENEWALS,
            "",
            "renewal",
            "documents.no_such_renewal",
        )?),
        None => None,
    };
    if change.renewal_months.is_some()
        && renewal.as_deref().unwrap_or(&found.renewal) != "automatic"
    {
        return Err(AppError::new("documents.term_requires_automatic").on_field("renewalMonths"));
    }
    let starts_on = match tidy(change.starts_on) {
        Some(day) => Some(a_day(&day, "startsOn")?),
        None => None,
    };
    let ends_on = match change.ends_on.clone().map(tidy) {
        Some(Some(day)) => Some(Some(a_day(&day, "endsOn")?)),
        Some(None) => Some(None),
        None => None,
    };
    let document = match change.document.clone().map(tidy) {
        Some(Some(document)) => Some(Some(document_named(handle, &document).await?)),
        Some(None) => Some(None),
        None => None,
    };
    let moving = starts_on
        .as_ref()
        .filter(|day| found.state == "draft" && day[..4] != found.starts_on[..4]);
    let _turn = if moving.is_some() {
        Some(series::hold(handle).await)
    } else {
        None
    };
    let take = if let Some(day) = moving {
        let take = numbered(ctx, SERIES, "SZL-", day).await?;
        resume_contracts(handle, &found.starts_on[..4]).await?;
        resume_contracts(handle, &day[..4]).await?;
        take
    } else {
        String::new()
    };
    handle
        .guarded(take + "
             LET $changed = (UPDATE type::record('contract', $id) SET number = $number ?? number,
                 title = $title ?? title,
                 partner = IF ($partner ?? NONE) = NONE THEN partner
                           ELSE type::record('partner', $partner) END,
                 renewal_anchor = IF ($starts_on ?? starts_on) != starts_on
                     OR ($set_ends AND ($ends_on ?? NONE) != ends_on)
                     THEN NONE ELSE renewal_anchor END,
                 kind = $kind ?? kind, starts_on = $starts_on ?? starts_on,
                 renewal_months = IF ($renewal ?? renewal) = 'automatic' THEN $months ?? renewal_months ELSE NONE END,
                 ends_on = IF $set_ends THEN $ends_on ?? NONE ELSE ends_on END,
                 value = IF $set_value = false THEN value
                         ELSE IF ($value ?? NONE) = NONE THEN NONE ELSE type::decimal($value) END,
                 currency = IF $set_currency THEN $currency ?? NONE ELSE currency END,
                 renewal = $renewal ?? renewal,
                 document = IF $set_document = false THEN document
                            ELSE IF ($document ?? NONE) = NONE THEN NONE
                            ELSE type::record('document', $document) END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"documents.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("title", tidy(change.title))
        .bind("partner", partner)
        .bind("kind", kind)
        .bind("starts_on", starts_on)
        .bind("months", change.renewal_months)
        .bind("set_ends", ends_on.is_some())
        .bind("ends_on", ends_on.flatten())
        .bind("set_value", change.value.is_some())
        .bind(
            "value",
            change
                .value
                .flatten()
                .map(|value| value.normalize().to_string()),
        )
        .bind("set_currency", change.currency.is_some())
        .bind(
            "currency",
            tidy(change.currency.flatten()).map(|code| code.to_ascii_uppercase()),
        )
        .bind("renewal", renewal)
        .bind("set_document", document.is_some())
        .bind("document", document.flatten())
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .run()
        .await?;
    get(ctx, &found.id).await
}

/// One step of a contract's life, from the state it is expected to be in
/// (846); nothing else moves with it (845).
pub async fn step(ctx: &Ctx, at: At, from: &[&str], to: &str) -> Result<Contract> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("documents.stale").on_field("version"));
    }
    if !from.contains(&found.state.as_str()) {
        return Err(AppError::new("documents.contract_cannot_move").on_field("state"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('contract', $id) SET state = $to, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"documents.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", found.id.clone())
        .bind("to", to.to_string())
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx, &found.id).await
}

/// A draft thrown away; past the draft, a contract is kept.
pub async fn delete_draft(ctx: &Ctx, at: At) -> Result<()> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("documents.stale").on_field("version"));
    }
    if found.state != "draft" {
        return Err(AppError::new("documents.contract_kept").on_field("state"));
    }
    handle
        .guarded("DELETE type::record('contract', $id);")
        .bind("id", found.id)
        .run()
        .await
        .map(|_| ())
}

/// A form default only. The job never infers a term from dates.
fn suggestion(start: &str, end: &str) -> Option<i64> {
    use chrono::{Datelike, Months, NaiveDate};
    let start = start.parse::<NaiveDate>().ok()?;
    let after = end.parse::<NaiveDate>().ok()?.succ_opt()?;
    let months = (after.year() - start.year()) * 12 + after.month() as i32 - start.month() as i32;
    (months > 0 && start.checked_add_months(Months::new(months as u32))? == after)
        .then_some(i64::from(months))
}

#[derive(surrealdb::types::SurrealValue)]
struct Due {
    id: String,
    version: i64,
    ends_on: String,
    anchor: String,
    renewal_months: i64,
}

/// Preserve the first end's day even after a short month. Editing the end
/// sets a fresh anchor without changing the agreed length.
fn advance(
    end: chrono::NaiveDate,
    anchor: chrono::NaiveDate,
    months: u32,
) -> Option<chrono::NaiveDate> {
    use chrono::{Datelike, Months};
    let first = end.with_day(1)?.checked_add_months(Months::new(months))?;
    let last = first.checked_add_months(Months::new(1))?.pred_opt()?;
    if anchor.succ_opt()?.day() == 1 {
        Some(last)
    } else {
        first.with_day(anchor.day().min(last.day()))
    }
}

async fn renew_one(ctx: &Ctx, row: Due, today: chrono::NaiveDate) -> Result<usize> {
    let (Ok(mut end), Ok(anchor), Ok(months)) = (
        row.ends_on.parse(),
        row.anchor.parse(),
        u32::try_from(row.renewal_months),
    ) else {
        return Ok(0);
    };
    let mut count = 0;
    while end <= today {
        let Some(next) = advance(end, anchor, months).filter(|day| *day > end) else {
            break;
        };
        let ids: Vec<String> = ctx
            .handle()
            .guarded(
                "UPDATE type::record('contract', $id) SET renewal_anchor = $anchor,
                     ends_on = $next, version += 1
                 WHERE version = $version AND state = 'active' AND renewal = 'automatic'
                   AND ends_on = $end AND renewal_months = $months RETURN VALUE record::id(id);",
            )
            .bind("id", row.id.clone())
            .bind("anchor", row.anchor.clone())
            .bind("months", row.renewal_months)
            .bind("version", row.version + count)
            .bind("end", end.to_string())
            .bind("next", next.to_string())
            .run()
            .await?
            .take(0)?;
        if ids.is_empty() {
            break;
        }
        count += 1;
        end = next;
    }
    Ok(count as usize)
}

/// Old automatic contracts lack an explicit term and remain for review.
pub async fn renew_due(ctx: &Ctx) -> Result<usize> {
    let today = ctx.today().date;
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, version, ends_on,
                 renewal_anchor ?? ends_on AS anchor, renewal_months
             FROM contract WHERE state = 'active' AND renewal = 'automatic'
               AND renewal_months != NONE AND ends_on != NONE AND ends_on <= $today",
        )
        .bind(("today", today.to_string()))
        .await?;
    let due: Vec<Due> = found.take(0)?;
    let mut renewed = 0;
    let mut failure = None;
    for row in due {
        match renew_one(ctx, row, today).await {
            Ok(count) => renewed += count,
            Err(err) => failure = Some(err),
        }
    }
    failure.map_or(Ok(renewed), Err)
}

/// Thirty days before an active contract ends the managers are told, once per
/// contract and end day: a renewed contract with a new end is new news.
pub async fn ending_rule(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "documents.contract_ending".into(),
            name: "Contract ending".into(),
            query: "SELECT number, partner.name AS partner, ends_on AS endsOn \
                    FROM contract WHERE state = 'active' AND ends_on != NONE \
                    AND ends_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 30d, '%Y-%m-%d')"
                .into(),
            code: "documents.alert.contract_ending".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:documents.contracts".into()),
        },
    )
    .await
    .map(|_| ())
}

#[test]
fn explicit_term_preserves_the_first_end_and_suggests_only_whole_months() {
    for (first, current, months, want) in [
        ("2027-01-01", "2027-01-01", 12, "2028-01-01"),
        ("2027-02-15", "2027-03-15", 1, "2027-04-15"),
        ("2027-01-31", "2027-02-28", 1, "2027-03-31"),
        ("2027-01-30", "2027-02-28", 1, "2027-03-30"),
        ("2025-02-28", "2025-02-28", 12, "2026-02-28"),
        ("2025-02-28", "2027-02-28", 12, "2028-02-29"),
    ] {
        let next = advance(current.parse().unwrap(), first.parse().unwrap(), months).unwrap();
        assert_eq!(next.to_string(), want);
    }
    assert_eq!(suggestion("2027-01-01", "2027-12-31"), Some(12));
    assert_eq!(suggestion("2027-01-01", "2027-01-14"), None);
}
