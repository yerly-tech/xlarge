//! Mail consent listing, recording, withdrawal, and send-day consent checks.

use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing};
use xlarge_platform::wire::tidy;

use crate::model::{Consent, Consenting, Filter, Withdrawing};

use super::{an_address, checked_text, folded, today};

const CONSENT_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, address, IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, given_on, how, withdrawn_on, version";
/// How many consents one screen shows. This is the cap the list already had.
/// The next page is the same size, asked with the cursor. The platform page
/// stops at 200, and a smaller page would hide consents this screen shows today.
const CONSENT_PAGE: usize = 2000;

pub async fn consents(handle: &Handle, filter: Filter) -> Result<Listing<Consent>> {
    let at = match filter.cursor.as_deref() {
        Some(text) => Some(consent_cursor(text)?),
        None => None,
    };
    let typed = tidy(filter.query).map(|query| folded(&query));
    let mut parts: Vec<&str> = vec![READ_IN];
    if typed.is_some() {
        parts.push("address CONTAINS $query");
    }
    if let Some(at) = &at {
        if at.sort.is_some() {
            parts.push(
                "(address > $after OR (address = $after AND id > type::record('contact_consent', $after_id)))",
            );
        } else {
            parts.push(
                "((address IS NONE AND id > type::record('contact_consent', $after_id)) OR address IS NOT NONE)",
            );
        }
    }
    let where_clause = if parts.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", parts.join(" AND "))
    };
    let timeout = xlarge_platform::db::read_timeout_clause();
    let _permit = handle.list_rows((CONSENT_PAGE as u32) + 1).await?;
    let (open, companies) = company::bound(handle);
    let mut query = handle.conn().query(format!(
        "SELECT {CONSENT_FIELDS} FROM contact_consent
             {where_clause} ORDER BY address, id LIMIT $limit {timeout}"
    ));
    query = query
        .bind(("limit", (CONSENT_PAGE as i64) + 1))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies));
    if let Some(typed) = &typed {
        query = query.bind(("query", typed.clone()));
    }
    if let Some(at) = at {
        query = query
            .bind(("after", at.sort.unwrap_or_default()))
            .bind(("after_id", at.id));
    }
    let mut found = query.await.map_err(AppError::from)?;
    let mut rows: Vec<Consent> = found.take(0).map_err(AppError::from)?;
    let next_cursor = if rows.len() > CONSENT_PAGE {
        rows.truncate(CONSENT_PAGE);
        rows.last().map(|row| match row.address.clone() {
            Some(address) => Cursor::at(address, row.id.clone()).encode(),
            None => Cursor::absent(row.id.clone()).encode(),
        })
    } else {
        None
    };
    Ok(Listing { rows, next_cursor })
}

fn consent_cursor(text: &str) -> Result<Cursor> {
    let at = Cursor::decode(text)?;
    if at.id.is_empty() {
        return Err(AppError::new("page.bad_cursor").on_field("cursor"));
    }
    Ok(at)
}

/// Consent recorded as the business was given it: an address once, given
/// again after a withdrawal with its new day.
pub async fn record_consent(ctx: &Ctx, input: Consenting) -> Result<Vec<Consent>> {
    let address = folded(&input.address);
    if !an_address(&address) {
        return Err(AppError::new("campaigns.not_an_address")
            .with("address", &address)
            .on_field("address"));
    }
    let given = chrono::NaiveDate::parse_from_str(input.given_on.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("campaigns.not_a_day").on_field("givenOn"))?;
    if given > ctx.today().date {
        return Err(AppError::new("campaigns.given_later").on_field("givenOn"));
    }
    let how = checked_text(&input.how, "how", 500)?;
    let address_hash = xlarge_platform::identity::digest_of(&address);
    let company_id = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(
            "LET $kept = (SELECT VALUE id FROM contact_consent
                 WHERE company = type::record('company', $company)
                   AND (address = $address OR address_hash = $address_hash));
             IF array::len($kept) = 0 {
                 CREATE contact_consent SET company = type::record('company', $company),
                     address = $address, address_hash = $address_hash, partner = IF $partner = NONE THEN NONE ELSE type::record('partner', $partner) END,
                     given_on = $given, how = $how;
             } ELSE {
                 UPDATE contact_consent SET address = $address, address_hash = $address_hash,
                     partner = IF $partner = NONE THEN partner ELSE type::record('partner', $partner) END, given_on = $given,
                     how = $how, withdrawn_on = NONE, version = version + 1
                     WHERE company = type::record('company', $company)
                       AND (address = $address OR address_hash = $address_hash);
             };",
        )
        .bind("company", company_id)
        .bind("address", &address)
        .bind("address_hash", address_hash)
        .bind(
            "partner",
            tidy(input.partner)
                .map(|partner| partner.trim().trim_start_matches("partner:").to_string()),
        )
        .bind("given", given.format("%Y-%m-%d").to_string())
        .bind("how", how)
        .run()
        .await?;
    Ok(consents(ctx.handle(), Filter::default()).await?.rows)
}

async fn withdraw_address(handle: &Handle, address: &str, today: &str) -> Result<()> {
    let company_id = company::write_company(handle, None)?;
    withdraw_address_in(handle, &company_id, address, today).await
}

async fn withdraw_address_in(
    handle: &Handle,
    company_id: &str,
    address: &str,
    today: &str,
) -> Result<()> {
    company::write_company(handle, Some(company_id))?;
    let address_hash = xlarge_platform::identity::digest_of(address);
    handle
        .guarded(
            "LET $kept = (SELECT VALUE id FROM contact_consent
                 WHERE company = type::record('company', $company)
                   AND (address = $address OR address_hash = $address_hash));
             IF array::len($kept) = 0 {
                 CREATE contact_consent SET company = type::record('company', $company),
                     address = $address, address_hash = $address_hash, given_on = $today,
                     how = 'withdrawn before it was recorded', withdrawn_on = $today;
             } ELSE {
                 UPDATE contact_consent SET withdrawn_on = $today, version = version + 1
                     WHERE company = type::record('company', $company)
                       AND (address = $address OR address_hash = $address_hash)
                       AND withdrawn_on = NONE;
             };",
        )
        .bind("company", company_id)
        .bind("address", address)
        .bind("address_hash", address_hash)
        .bind("today", today)
        .run()
        .await
        .map(|_| ())
}

pub async fn withdraw(ctx: &Ctx, input: Withdrawing) -> Result<Vec<Consent>> {
    let address = folded(&input.address);
    if !an_address(&address) {
        return Err(AppError::new("campaigns.not_an_address")
            .with("address", &address)
            .on_field("address"));
    }
    withdraw_address(ctx.handle(), &address, &today(ctx)).await?;
    Ok(consents(ctx.handle(), Filter::default()).await?.rows)
}

/// What a mail's withdrawal link records: the address its token was sent to
/// no longer consents, from today. Answers whether the token named one.
pub async fn withdraw_by_token(handle: &Handle, token: &str, today: &str) -> Result<bool> {
    let digest = xlarge_platform::identity::digest_of(token.trim());
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT address, record::id(company ?? type::record('company', 'the')) AS company
             FROM campaign_recipient WHERE token_hash = $digest {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("digest", digest))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let Some(row) = rows.first() else {
        return Ok(false);
    };
    let Some(address) = row["address"].as_str() else {
        return Ok(false);
    };
    let company_id = row["company"].as_str().unwrap_or("the");
    company::write_company(handle, Some(company_id))?;
    withdraw_address_in(handle, company_id, address, today).await?;
    Ok(true)
}

/// Why an address may not be written to on a day: no consent recorded by
/// then, or one withdrawn by then; nothing when it stands.
pub(super) async fn consent_on(
    handle: &Handle,
    company_id: &str,
    address: &str,
    day: &str,
) -> Result<Option<&'static str>> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT given_on, withdrawn_on FROM contact_consent
             WHERE company = type::record('company', $company)
               AND (address = $address OR address_hash = $address_hash)
               {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("company", company_id.to_string()))
        .bind(("address", address.to_string()))
        .bind((
            "address_hash",
            xlarge_platform::identity::digest_of(address),
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let Some(consent) = rows.first() else {
        return Ok(Some("no_consent"));
    };
    if consent["given_on"].as_str().is_none_or(|given| given > day) {
        return Ok(Some("no_consent"));
    }
    if consent["withdrawn_on"]
        .as_str()
        .is_some_and(|gone| gone <= day)
    {
        return Ok(Some("withdrawn"));
    }
    Ok(None)
}
