//! Mailing lists, saved segments and bounces (spec 178, gap B43).
//!
//! A list is names and addresses somebody keeps. A segment is a saved filter
//! over the contacts whose consent to be written to stands; adding either to a
//! campaign still takes only those who agreed on that day. A hard bounce marks
//! an address and stops every later mail to it; a soft one is counted and does
//! not.

use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{
    ListAdding, ListChange, MailingList, NewList, NewSegment, Segment, SegmentChange,
};

const LIST_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, name, description, archived, version";

const SEGMENT_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, name, list, kind, city, query, archived, version";

fn folded(address: &str) -> String {
    address.trim().to_lowercase()
}

fn plain(record: &str) -> String {
    let record = record.trim();
    record
        .split_once(':')
        .map(|(_, id)| id)
        .unwrap_or(record)
        .to_string()
}

fn an_address(text: &str) -> bool {
    let text = text.trim();
    text.len() <= 254
        && text.split_once('@').is_some_and(|(name, host)| {
            !name.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
        })
        && !text.contains(char::is_whitespace)
}

fn checked_name(text: &str) -> Result<String> {
    let name = text.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(AppError::new("campaigns.say_it").on_field("name"));
    }
    Ok(name.to_string())
}

fn description(text: Option<String>) -> Result<Option<String>> {
    match tidy(text) {
        Some(text) if text.chars().count() > 1000 => {
            Err(AppError::new("campaigns.too_long").on_field("description"))
        }
        other => Ok(other),
    }
}

// ───────────────────────────── lists ─────────────────────────────

pub async fn lists(handle: &Handle, query: Option<String>) -> Result<Vec<MailingList>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LIST_FIELDS} FROM mailing_list WHERE archived = false {READ_AND} ORDER BY name"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let wanted = tidy(query).map(|query| folded(&query));
    let mut out = Vec::new();
    for row in rows {
        let name = row["name"].as_str().unwrap_or_default().to_string();
        if wanted
            .as_ref()
            .is_some_and(|wanted| !folded(&name).contains(wanted))
        {
            continue;
        }
        let list = list_of(&row)?;
        out.push(MailingList {
            members: members_of(handle, &list.id, &list.company).await?,
            ..list
        });
    }
    Ok(out)
}

fn list_of(row: &serde_json::Value) -> Result<MailingList> {
    Ok(MailingList {
        id: row["id"]
            .as_str()
            .ok_or_else(|| AppError::internal("campaigns.bad_row"))?
            .to_string(),
        company: row["company"].as_str().unwrap_or("the").to_string(),
        name: row["name"].as_str().unwrap_or_default().to_string(),
        description: row["description"].as_str().map(str::to_string),
        archived: row["archived"].as_bool().unwrap_or(false),
        version: row["version"].as_i64().unwrap_or(0),
        members: 0,
    })
}

async fn members_of(handle: &Handle, list: &str, company_id: &str) -> Result<i64> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT count() AS n FROM mailing_list_member
             WHERE record::id(list) = $id AND company = type::record('company', $company)
               {READ_AND} GROUP ALL"
        ))
        .bind(("id", list.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows.first().and_then(|row| row["n"].as_i64()).unwrap_or(0))
}

async fn list_row(handle: &Handle, id: &str) -> Result<MailingList> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LIST_FIELDS} FROM type::record('mailing_list', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::not_found("campaigns.no_such_list"))?;
    let list = list_of(&row)?;
    Ok(MailingList {
        members: members_of(handle, &list.id, &list.company).await?,
        ..list
    })
}

pub async fn create_list(handle: &Handle, input: NewList) -> Result<MailingList> {
    let name = checked_name(&input.name)?;
    let description = description(input.description)?;
    let id = ids::new_id();
    let company_id = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('mailing_list', $id) SET company = type::record('company', $company),
                 name = $name, description = $description ?? NONE;",
        )
        .bind("company", company_id)
        .bind("id", id.clone())
        .bind("name", name)
        .bind("description", description)
        .run()
        .await?;
    list_row(handle, &id).await
}

pub async fn update_list(handle: &Handle, change: ListChange) -> Result<MailingList> {
    let was = list_row(handle, &change.id).await?;
    company::write_company(handle, Some(&was.company))?;
    let name = match change.name.as_deref() {
        Some(name) => Some(checked_name(name)?),
        None => None,
    };
    let set_description = change.description.is_some();
    let description = description(change.description)?;
    let mut found = handle
        .conn()
        .query(format!(
            "UPDATE type::record('mailing_list', $id)
             SET name = $name ?? name,
                 description = IF $set_description THEN $description ELSE description END,
                 version = version + 1
             WHERE version = $version AND company = type::record('company', $company) RETURN {LIST_FIELDS}"
        ))
        .bind(("company", was.company.clone()))
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("name", name))
        .bind(("set_description", set_description))
        .bind(("description", description))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    if rows.is_empty() {
        return Err(AppError::new("campaigns.stale").on_field("version"));
    }
    list_row(handle, &change.id).await
}

pub async fn archive_list(handle: &Handle, id: &str, version: i64) -> Result<MailingList> {
    let was = list_row(handle, id).await?;
    company::write_company(handle, Some(&was.company))?;
    let mut found = handle
        .conn()
        .query(format!(
            "UPDATE type::record('mailing_list', $id) SET archived = true, version = version + 1
             WHERE version = $version AND company = type::record('company', $company) RETURN {LIST_FIELDS}"
        ))
        .bind(("company", was.company.clone()))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    if rows.is_empty() {
        return Err(AppError::new("campaigns.stale").on_field("version"));
    }
    list_row(handle, id).await
}

/// Addresses added to a list: typed, or the partners of a kind and a city
/// through partners' door. A list may hold an address that has not agreed;
/// sending it still asks the consent of that day.
pub async fn add_list_members(handle: &Handle, input: ListAdding) -> Result<MailingList> {
    let list = list_row(handle, &input.list).await?;
    company::write_company(handle, Some(&list.company))?;
    let mut wanted: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    let kind = tidy(input.kind).filter(|kind| kind != "none");
    let city = tidy(input.city);
    if kind.is_some() || city.is_some() {
        for partner in
            xlarge_module_partners::published::reachable(handle, kind.as_deref(), city.as_deref())
                .await?
        {
            wanted.push((folded(&partner.email), Some(partner.id), Some(partner.name)));
        }
    }
    for typed in tidy(input.addresses)
        .unwrap_or_default()
        .split(['\n', ',', ';'])
        .map(str::trim)
        .filter(|typed| !typed.is_empty())
    {
        if !an_address(typed) {
            return Err(AppError::new("campaigns.not_an_address")
                .with("address", typed)
                .on_field("addresses"));
        }
        wanted.push((folded(typed), None, None));
    }
    if wanted.is_empty() {
        return Err(AppError::new("campaigns.nobody_chosen").on_field("addresses"));
    }
    let rows: Vec<serde_json::Value> = wanted
        .into_iter()
        .map(|(address, partner, name)| {
            serde_json::json!({ "address": address, "partner": partner, "name": name })
        })
        .collect();
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('mailing_list', $id)
                 SET version = version + 1
                 WHERE archived = false AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"campaigns.no_such_list\"}' };
             FOR $one IN $rows {
                 IF array::len(SELECT VALUE id FROM mailing_list_member
                         WHERE record::id(list) = $id
                           AND company = type::record('company', $company)
                           AND address = $one.address) = 0 {
                     CREATE mailing_list_member SET company = type::record('company', $company),
                         list = type::record('mailing_list', $id),
                         address = $one.address, partner = IF $one.partner = NONE THEN NONE ELSE type::record('partner', $one.partner) END,
                         name = $one.name ?? NONE;
                 };
             };",
        )
        .bind("company", list.company.clone())
        .bind("id", list.id.clone())
        .bind("rows", rows)
        .run()
        .await?;
    list_row(handle, &list.id).await
}

// ───────────────────────────── segments ─────────────────────────────

pub async fn segments(ctx: &Ctx, query: Option<String>) -> Result<Vec<Segment>> {
    let handle = ctx.handle();
    let today = ctx.today().to_string();
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {SEGMENT_FIELDS} FROM mailing_segment WHERE archived = false {READ_AND} ORDER BY name"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let wanted = tidy(query).map(|query| folded(&query));
    let mut out = Vec::new();
    for row in rows {
        let name = row["name"].as_str().unwrap_or_default().to_string();
        if wanted
            .as_ref()
            .is_some_and(|wanted| !folded(&name).contains(wanted))
        {
            continue;
        }
        let segment = segment_of(&row)?;
        let members = chosen_from_in(handle, &segment.company, None, Some(&segment.id), &today)
            .await?
            .len() as i64;
        out.push(Segment { members, ..segment });
    }
    Ok(out)
}

fn segment_of(row: &serde_json::Value) -> Result<Segment> {
    Ok(Segment {
        id: row["id"]
            .as_str()
            .ok_or_else(|| AppError::internal("campaigns.bad_row"))?
            .to_string(),
        company: row["company"].as_str().unwrap_or("the").to_string(),
        name: row["name"].as_str().unwrap_or_default().to_string(),
        list: row["list"].as_str().map(|list| {
            list.strip_prefix("mailing_list:")
                .unwrap_or(list)
                .to_string()
        }),
        kind: row["kind"].as_str().map(str::to_string),
        city: row["city"].as_str().map(str::to_string),
        query: row["query"].as_str().map(str::to_string),
        archived: row["archived"].as_bool().unwrap_or(false),
        version: row["version"].as_i64().unwrap_or(0),
        members: 0,
    })
}

async fn segment_row(handle: &Handle, id: &str) -> Result<Segment> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {SEGMENT_FIELDS} FROM type::record('mailing_segment', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::not_found("campaigns.no_such_segment"))?;
    segment_of(&row)
}

pub async fn create_segment(handle: &Handle, input: NewSegment) -> Result<Segment> {
    let name = checked_name(&input.name)?;
    let list = tidy(input.list).map(|list| plain(&list));
    let company_id = company::write_company(handle, None)?;
    if let Some(list_id) = &list {
        let parent = list_row(handle, list_id).await?;
        if parent.company != company_id {
            return Err(AppError::not_found("campaigns.no_such_list"));
        }
    }
    let kind = tidy(input.kind).filter(|kind| kind != "none");
    let city = tidy(input.city);
    let query = tidy(input.query);
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('mailing_segment', $id) SET company = type::record('company', $company),
                 name = $name,
                 list = IF ($list ?? NONE) = NONE THEN NONE ELSE type::record('mailing_list', $list) END,
                 kind = $kind ?? NONE, city = $city ?? NONE, query = $query ?? NONE;",
        )
        .bind("company", company_id)
        .bind("id", id.clone())
        .bind("name", name)
        .bind("list", list)
        .bind("kind", kind)
        .bind("city", city)
        .bind("query", query)
        .run()
        .await?;
    segment_row(handle, &id).await
}

pub async fn update_segment(handle: &Handle, change: SegmentChange) -> Result<Segment> {
    let was = segment_row(handle, &change.id).await?;
    company::write_company(handle, Some(&was.company))?;
    let name = match change.name.as_deref() {
        Some(name) => Some(checked_name(name)?),
        None => None,
    };
    let set_list = change.list.is_some();
    let set_kind = change.kind.is_some();
    let set_city = change.city.is_some();
    let set_query = change.query.is_some();
    let list = tidy(change.list).map(|list| plain(&list));
    if set_list && let Some(list_id) = &list {
        let parent = list_row(handle, list_id).await?;
        if parent.company != was.company {
            return Err(AppError::not_found("campaigns.no_such_list"));
        }
    }
    let kind = tidy(change.kind).filter(|kind| kind != "none");
    let city = tidy(change.city);
    let query = tidy(change.query);
    let mut found = handle
        .conn()
        .query(format!(
            "UPDATE type::record('mailing_segment', $id)
             SET name = $name ?? name,
                 list = IF $set_list THEN (IF ($list ?? NONE) = NONE THEN NONE ELSE type::record('mailing_list', $list) END) ELSE list END,
                 kind = IF $set_kind THEN $kind ELSE kind END,
                 city = IF $set_city THEN $city ELSE city END,
                 query = IF $set_query THEN $query ELSE query END,
                 version = version + 1
             WHERE version = $version AND company = type::record('company', $company) RETURN {SEGMENT_FIELDS}"
        ))
        .bind(("company", was.company.clone()))
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("name", name))
        .bind(("set_list", set_list))
        .bind(("list", list))
        .bind(("set_kind", set_kind))
        .bind(("kind", kind))
        .bind(("set_city", set_city))
        .bind(("city", city))
        .bind(("set_query", set_query))
        .bind(("query", query))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    if rows.is_empty() {
        return Err(AppError::new("campaigns.stale").on_field("version"));
    }
    segment_row(handle, &change.id).await
}

pub async fn archive_segment(handle: &Handle, id: &str, version: i64) -> Result<Segment> {
    let was = segment_row(handle, id).await?;
    company::write_company(handle, Some(&was.company))?;
    let mut found = handle
        .conn()
        .query(format!(
            "UPDATE type::record('mailing_segment', $id) SET archived = true, version = version + 1
             WHERE version = $version AND company = type::record('company', $company) RETURN {SEGMENT_FIELDS}"
        ))
        .bind(("company", was.company.clone()))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    if rows.is_empty() {
        return Err(AppError::new("campaigns.stale").on_field("version"));
    }
    segment_row(handle, id).await
}

/// The addresses a list or a segment chooses, keeping only those whose consent
/// to be written to stands today. A segment without a list starts from every
/// consent recorded; a partner kind and city narrow it through partners' door.
pub async fn chosen_from(
    handle: &Handle,
    list: Option<&str>,
    segment: Option<&str>,
    today: &str,
) -> Result<Vec<(String, Option<String>, Option<String>)>> {
    let company_id = company::write_company(handle, None)?;
    chosen_from_in(handle, &company_id, list, segment, today).await
}

pub(crate) async fn chosen_from_in(
    handle: &Handle,
    company_id: &str,
    list: Option<&str>,
    segment: Option<&str>,
    today: &str,
) -> Result<Vec<(String, Option<String>, Option<String>)>> {
    company::write_company(handle, Some(company_id))?;
    let mut list_id = list.map(plain);
    let mut kind = None;
    let mut city = None;
    let mut query = None;
    if let Some(id) = segment {
        let row = segment_row(handle, id).await?;
        if row.archived || row.company != company_id {
            return Err(AppError::not_found("campaigns.no_such_segment"));
        }
        list_id = row.list.clone().or(list_id);
        kind = row.kind.clone();
        city = row.city.clone();
        query = row.query.clone();
    }

    if let Some(list_id) = &list_id {
        let parent = list_row(handle, list_id).await?;
        if parent.company != company_id {
            return Err(AppError::not_found("campaigns.no_such_list"));
        }
    }

    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT address, IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner FROM contact_consent
             WHERE company = type::record('company', $company)
               AND address != NONE AND withdrawn_on IS NONE AND given_on <= $today {READ_AND}"
        ))
        .bind(("company", company_id.to_string()))
        .bind(("today", today.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let consents: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let mut allowed: std::collections::HashMap<String, Option<String>> =
        std::collections::HashMap::new();
    for row in consents {
        if let Some(address) = row["address"].as_str() {
            allowed.insert(folded(address), row["partner"].as_str().map(str::to_string));
        }
    }

    if let Some(list) = &list_id {
        let mut found = handle
            .conn()
            .query(format!(
                "SELECT address, IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, name FROM mailing_list_member
                 WHERE record::id(list) = $id AND company = type::record('company', $company)
                   {READ_AND}"
            ))
            .bind(("id", list.to_string()))
            .bind(("company", company_id.to_string()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?;
        let members: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
        let mut on_list = std::collections::HashMap::new();
        for row in members {
            if let Some(address) = row["address"].as_str() {
                let address = folded(address);
                if allowed.contains_key(&address) {
                    let partner = row["partner"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| allowed.get(&address).cloned().flatten());
                    on_list.insert(address, (partner, row["name"].as_str().map(str::to_string)));
                }
            }
        }
        allowed = allowed
            .into_keys()
            .filter(|address| on_list.contains_key(address))
            .map(|address| {
                let (partner, _) = on_list.get(&address).cloned().unwrap_or((None, None));
                (address, partner)
            })
            .collect();
    }

    let mut names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    if kind.is_some() || city.is_some() {
        let mut reach = std::collections::HashSet::new();
        for partner in
            xlarge_module_partners::published::reachable(handle, kind.as_deref(), city.as_deref())
                .await?
        {
            let address = folded(&partner.email);
            reach.insert(address.clone());
            names.insert(address, partner.name);
        }
        allowed.retain(|address, _| reach.contains(address));
    }

    let wanted = tidy(query).map(|query| folded(&query));
    let mut out: Vec<(String, Option<String>, Option<String>)> = allowed
        .into_iter()
        .filter(|(address, _)| {
            wanted
                .as_ref()
                .is_none_or(|wanted| address.contains(wanted.as_str()))
        })
        .map(|(address, partner)| {
            let name = names.get(&address).cloned();
            (address, partner, name)
        })
        .collect();
    out.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(out)
}

// ───────────────────────────── bounces ─────────────────────────────

/// A hard bounce marks the address and stops every later mail to it; a soft
/// one is counted. Once a campaign and address, whatever the mail server says
/// again.
pub async fn record_bounce(
    handle: &Handle,
    campaign: Option<&str>,
    address: &str,
    hard: bool,
    why: Option<&str>,
    today: &str,
) -> Result<bool> {
    let address = folded(address);
    if !an_address(&address) {
        return Err(AppError::new("campaigns.not_an_address").on_field("address"));
    }
    let kind = if hard { "hard" } else { "soft" };
    let company_id = match campaign {
        Some(id) => {
            crate::sending::row(handle, plain(id).as_str())
                .await?
                .company
        }
        None => company::write_company(handle, None)?,
    };
    company::write_company(handle, Some(&company_id))?;
    let kept = match campaign {
        Some(id) => {
            let id = plain(id);
            let mut found = handle
                .conn()
                .query(
                    "SELECT VALUE record::id(id) FROM campaign_bounce
                     WHERE campaign = type::record('campaign', $id)
                       AND company = type::record('company', $company)
                       AND address = $address LIMIT 1",
                )
                .bind(("company", company_id.clone()))
                .bind(("id", id.to_string()))
                .bind(("address", address.clone()))
                .await
                .map_err(AppError::from)?;
            let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
            if !rows.is_empty() {
                return Ok(false);
            }
            handle
                .guarded(
                    "CREATE campaign_bounce SET company = type::record('company', $company),
                         campaign = type::record('campaign', $id),
                         address = $address, kind = $kind, why = $why ?? NONE;
                     UPDATE campaign_recipient SET state = 'skipped', reason = 'bounced',
                         bounced_on = $today, bounce_kind = $kind
                         WHERE campaign = type::record('campaign', $id) AND address = $address
                           AND company = type::record('company', $company)
                           AND bounced_on IS NONE;",
                )
                .bind("company", company_id.clone())
                .bind("id", id.to_string())
                .bind("address", address.clone())
                .bind("kind", kind)
                .bind("why", why.map(str::to_string))
                .bind("today", today.to_string())
                .run()
                .await?;
            true
        }
        None => true,
    };
    handle
        .guarded(
            "LET $kept = (SELECT VALUE id FROM address_bounce
                 WHERE company = type::record('company', $company) AND address = $address LIMIT 1);
             IF array::len($kept) = 0 {
                 CREATE address_bounce SET company = type::record('company', $company),
                     address = $address, hard = $hard, soft = $soft,
                     why = $why ?? NONE, last_on = $today;
             } ELSE {
                 UPDATE address_bounce SET hard = hard OR $hard, soft = soft + $soft,
                     why = $why ?? why, last_on = $today
                     WHERE company = type::record('company', $company) AND address = $address;
             };",
        )
        .bind("company", company_id)
        .bind("address", address)
        .bind("hard", hard)
        .bind("soft", i64::from(!hard))
        .bind("why", why.map(str::to_string))
        .bind("today", today.to_string())
        .run()
        .await?;
    Ok(kept)
}

/// Whether a hard bounce has marked this address. A later mail to it is skipped.
pub async fn hard_bounced(handle: &Handle, address: &str) -> Result<bool> {
    let company_id = company::write_company(handle, None)?;
    hard_bounced_in(handle, &company_id, address).await
}

pub(crate) async fn hard_bounced_in(
    handle: &Handle,
    company_id: &str,
    address: &str,
) -> Result<bool> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT VALUE hard FROM address_bounce
             WHERE company = type::record('company', $company) AND address = $address
               {READ_AND} LIMIT 1"
        ))
        .bind(("company", company_id.to_string()))
        .bind(("address", folded(address)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<bool> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().unwrap_or(false))
}

/// What the outbox already knows: a mail it held back is a hard bounce, one it
/// gave up on is soft. Read once a pass, and only the campaign's own mails.
pub async fn sweep_bounces(handle: &Handle, today: &str) -> Result<usize> {
    // The outbox's door, not its table: a module reads the platform through
    // what the platform publishes (contract rule 10).
    let listing = xlarge_platform::outgoing::page(
        handle,
        &xlarge_platform::page::Page {
            cursor: None,
            limit: Some(500),
            query: None,
        },
    )
    .await?;
    let mut counted = 0;
    for mail in listing.rows {
        if mail.kind != "campaign" || !matches!(mail.state.as_str(), "held" | "given_up") {
            continue;
        }
        let Some(address) = mail.address.as_deref() else {
            continue;
        };
        let Some(about) = mail.about.strip_prefix("campaign:") else {
            continue;
        };
        let campaign = about.rsplit_once(':').map_or(about, |(_, id)| id);
        let hard = mail.state == "held";
        if record_bounce(
            handle,
            Some(campaign),
            address,
            hard,
            mail.last_error.as_deref(),
            today,
        )
        .await?
        {
            counted += 1;
        }
    }
    Ok(counted)
}
