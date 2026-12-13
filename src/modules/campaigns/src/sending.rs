//! Campaigns (spec 123): an e-mail to the partners and addresses chosen,
//! sent once at its time to those whose consent to be written to stands on
//! that day, through the platform's outbox and its limits, a campaign taking
//! no more than its share of the day; every mail with a link that records the
//! withdrawal; and what a campaign cost against what it brought back.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::outgoing::{self, Limits, Outgoing};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::mailing;
use crate::model::{
    Adding, At, Attributing, Campaign, CampaignRow, Change, Consent, Consenting, Filter,
    NewCampaign, Recipient, Scheduling, Sent, Settings, SettingsChange, Withdrawing,
};
use crate::trial;

const FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, title, subject, body, state, send_at, cost, created_at, version, readers, purpose, retention_until";

const RECIPIENT_FIELDS: &str = "address, name, state, reason";
const SENDING_RECIPIENT_FIELDS: &str = "record::id(id) AS id, address, IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, name, state, reason, \
     queued_on, opened_at, clicked_at, bounced_on, bounce_kind";

const CONSENT_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, address, IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, given_on, how, withdrawn_on, version";
/// How many consents one screen shows. This is the cap the list already had.
/// The next page is the same size, asked with the cursor. The platform page
/// stops at 200, and a smaller page would hide consents this screen shows today.
const CONSENT_PAGE: usize = 2000;

const STALE: &str = "{\"code\":\"campaigns.stale\",\"field\":\"version\"}";

/// The share of the server's daily mail a campaign may take, in per cent,
/// unless the operator says otherwise (`XLARGE_CAMPAIGN_SHARE`): a quarter, so
/// one campaign cannot use up what a whole company sends.
pub const SHARE: &str = "XLARGE_CAMPAIGN_SHARE";
pub const DEFAULT_SHARE: i64 = 25;

pub fn share_from_environment() -> i64 {
    std::env::var(SHARE)
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|share| (1..=100).contains(share))
        .unwrap_or(DEFAULT_SHARE)
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn day_id(company_id: &str, day: &str) -> String {
    if company_id == "the" {
        day.to_string()
    } else {
        format!("{company_id}:{day}")
    }
}

fn folded(address: &str) -> String {
    address.trim().to_lowercase()
}

fn an_address(text: &str) -> bool {
    let text = text.trim();
    text.len() <= 254
        && text.split_once('@').is_some_and(|(name, host)| {
            !name.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
        })
        && !text.contains(char::is_whitespace)
}

// ───────────────────────────── settings ─────────────────────────────

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let company_id = company::write_company(handle, None)?;
    settings_in(handle, &company_id).await
}

async fn settings_in(handle: &Handle, company_id: &str) -> Result<Settings> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT sending_on, version FROM type::record('campaigns_settings', $id)
             WHERE company = type::record('company', $company) {READ_AND}"
        ))
        .bind(("id", company_id.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or(Settings {
        sending_on: false,
        version: 0,
    }))
}

/// Sending turned on or off, by the owner alone: it writes to people outside.
pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    if ctx.role() != xlarge_platform::identity::Role::Owner {
        return Err(AppError::forbidden("campaigns.owner_sets_this"));
    }
    let company_id = company::write_company(ctx.handle(), None)?;
    let guarded = if change.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('campaigns_settings', $id)) {{ THROW '{STALE}' }};
             CREATE type::record('campaigns_settings', $id) SET company = type::record('company', $company), sending_on = $on;"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('campaigns_settings', $id)
                 SET sending_on = $on, version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("id", &company_id)
        .bind("company", &company_id)
        .bind("on", change.sending_on)
        .bind("version", change.version)
        .run()
        .await?;
    settings(ctx.handle()).await
}

// ───────────────────────────── campaigns ─────────────────────────────

pub async fn row(handle: &Handle, id: &str) -> Result<CampaignRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('campaign', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<CampaignRow> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("campaigns.no_such_campaign").with("id", id))
}

/// What the leads and sales orders naming a campaign are worth, read through
/// their modules' doors, and how many there are.
async fn brought(handle: &Handle, campaign: &str, company_id: &str) -> Result<(Decimal, usize)> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT kind, ref FROM campaign_return
             WHERE campaign = type::record('campaign', $id)
               AND company = type::record('company', $company) {READ_AND}"
        ))
        .bind(("id", campaign.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let mut value = Decimal::ZERO;
    for row in &rows {
        let reference = row["ref"].as_str().unwrap_or_default();
        value += match row["kind"].as_str() {
            Some("lead") => xlarge_module_crm::published::lead_worth(handle, reference)
                .await?
                .unwrap_or_default(),
            Some("order") => xlarge_module_sales::published::order_net(handle, reference)
                .await?
                .unwrap_or_default(),
            _ => Decimal::ZERO,
        };
    }
    Ok((value, rows.len()))
}

pub async fn campaign(ctx: &Ctx, id: &str) -> Result<Campaign> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    company::write_company(handle, Some(&row.company))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RECIPIENT_FIELDS} FROM campaign_recipient
                 WHERE campaign = type::record('campaign', $id)
                   AND company = type::record('company', $company) {READ_AND}
                 ORDER BY address LIMIT 2000"
        ))
        .bind(("id", row.id.clone()))
        .bind(("company", row.company.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let recipients: Vec<Recipient> = found.take(0).map_err(AppError::from)?;
    // The list above stops at 2000. The counts are the whole campaign, so an
    // open past that page is still an open.
    let counts = recipient_counts(handle, &row.id, &row.company).await?;
    let (value, brought) = brought(handle, &row.id, &row.company).await?;
    let sending_on = settings_in(handle, &row.company).await?.sending_on;
    let roi = (row.cost > Decimal::ZERO)
        .then(|| xlarge_platform::money::Rounding::HalfUp.apply((value - row.cost) / row.cost, 4));
    let opened = counts.opened;
    let clicked = counts.clicked;
    let hard_bounced = counts.hard_bounced;
    let soft_bounced = counts.soft_bounced;
    let queued = counts.queued;
    let share = |part: usize| {
        (queued > 0).then(|| {
            xlarge_platform::money::Rounding::HalfUp
                .apply(Decimal::from(part) / Decimal::from(queued), 4)
        })
    };
    Ok(Campaign {
        waiting: counts.waiting,
        queued,
        skipped: counts.skipped,
        opened,
        clicked,
        bounced: hard_bounced + soft_bounced,
        hard_bounced,
        soft_bounced,
        open_rate: share(opened),
        click_rate: share(clicked),
        value,
        brought,
        roi,
        draft: row.state == "draft",
        scheduled: row.state == "scheduled",
        sending_on,
        sending_off: !sending_on,
        recipients,
        row,
    })
}

#[derive(serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct SendingRecipient {
    id: String,
    address: Option<String>,
    partner: Option<String>,
    state: String,
    reason: Option<String>,
}

struct RecipientCounts {
    waiting: usize,
    queued: usize,
    skipped: usize,
    opened: usize,
    clicked: usize,
    hard_bounced: usize,
    soft_bounced: usize,
}

async fn recipient_counts(
    handle: &Handle,
    campaign: &str,
    company_id: &str,
) -> Result<RecipientCounts> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT count(state = 'waiting') AS waiting,
                    count(state = 'queued') AS queued,
                    count(state = 'skipped') AS skipped,
                    count(opened_at != NONE) AS opened,
                    count(clicked_at != NONE) AS clicked,
                    count(bounce_kind = 'hard') AS hard,
                    count(bounce_kind = 'soft') AS soft
             FROM campaign_recipient
             WHERE campaign = type::record('campaign', $id)
               AND company = type::record('company', $company) {READ_AND}
             GROUP ALL"
        ))
        .bind(("id", campaign.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let row = rows.first();
    let n = |name: &str| {
        row.and_then(|row| row.get(name))
            .and_then(|value| value.as_i64())
            .unwrap_or(0) as usize
    };
    Ok(RecipientCounts {
        waiting: n("waiting"),
        queued: n("queued"),
        skipped: n("skipped"),
        opened: n("opened"),
        clicked: n("clicked"),
        hard_bounced: n("hard"),
        soft_bounced: n("soft"),
    })
}

pub async fn campaigns(handle: &Handle, filter: Filter) -> Result<Listing<CampaignRow>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    match tidy(filter.state).as_deref() {
        None | Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(title) CONTAINS fn::fold_key($query)
              OR fn::fold_key(subject) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "campaign",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &CampaignRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

fn checked_text(text: &str, field: &str, limit: usize) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > limit {
        return Err(AppError::new("campaigns.say_it").on_field(field));
    }
    Ok(text.to_string())
}

pub async fn create(ctx: &Ctx, input: NewCampaign) -> Result<Campaign> {
    let title = checked_text(&input.title, "title", 200)?;
    let subject = checked_text(&input.subject, "subject", 200)?;
    let body = checked_text(&input.body, "body", 20000)?;
    let cost = input.cost.unwrap_or_default();
    if cost < Decimal::ZERO {
        return Err(AppError::new("campaigns.bad_cost").on_field("cost"));
    }
    let policy = crate::privacy::Policy::choose(ctx, &input.purpose, &input.retention_until)?;
    let id = xlarge_platform::ids::new_id();
    let company_id = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(
            "CREATE type::record('campaign', $id) SET company = type::record('company', $company),
                 title = $title, subject = $subject,
                 body = $body, cost = <decimal> $cost, created_by = type::record('app_user', $me),
                 readers = 'campaigns.read', purpose = $purpose,
                 retention_until = type::datetime($retention_until);",
        )
        .bind("id", &id)
        .bind("company", company_id)
        .bind("title", title)
        .bind("subject", subject)
        .bind("body", body)
        .bind("cost", cost.to_string())
        .bind("me", ctx.actor())
        .bind("purpose", policy.purpose)
        .bind("retention_until", policy.retention_until.to_rfc3339())
        .run()
        .await?;
    campaign(ctx, &id).await
}

/// A draft's words or its cost changed at the version read; the cost may
/// still be corrected once it is sent, the words not.
pub async fn update(ctx: &Ctx, change: Change) -> Result<Campaign> {
    let was = row(ctx.handle(), &change.id).await?;
    company::write_company(ctx.handle(), Some(&was.company))?;
    let words = change.title.is_some() || change.subject.is_some() || change.body.is_some();
    if words && was.state != "draft" {
        return Err(AppError::new("campaigns.not_a_draft").on_field("state"));
    }
    let title = tidy(change.title)
        .map(|text| checked_text(&text, "title", 200))
        .transpose()?;
    let subject = tidy(change.subject)
        .map(|text| checked_text(&text, "subject", 200))
        .transpose()?;
    let body = tidy(change.body)
        .map(|text| checked_text(&text, "body", 20000))
        .transpose()?;
    if change.cost.is_some_and(|cost| cost < Decimal::ZERO) {
        return Err(AppError::new("campaigns.bad_cost").on_field("cost"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('campaign', $id)
                 SET title = $title ?? title, subject = $subject ?? subject, body = $body ?? body,
                     cost = IF ($cost ?? NONE) = NONE THEN cost ELSE <decimal> $cost END,
                     version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("company", &was.company)
        .bind("version", change.version)
        .bind("title", title)
        .bind("subject", subject)
        .bind("body", body)
        .bind("cost", change.cost.map(|cost| cost.to_string()))
        .run()
        .await?;
    campaign(ctx, &was.id).await
}

/// Recipients added to a draft, each address once: the partners of a kind
/// and a city that have one, through partners' door, and addresses typed.
pub async fn add_recipients(ctx: &Ctx, input: Adding) -> Result<Campaign> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    company::write_company(handle, Some(&was.company))?;
    if was.state != "draft" {
        return Err(AppError::new("campaigns.not_a_draft").on_field("state"));
    }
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
    // A list or a saved segment brings its addresses whose consent stands
    // today (gap B43).
    if input.list.is_some() || input.segment.is_some() {
        for (address, partner, name) in mailing::chosen_from_in(
            handle,
            &was.company,
            tidy(input.list).as_deref(),
            tidy(input.segment).as_deref(),
            &today(ctx),
        )
        .await?
        {
            wanted.push((address, partner, name));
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
    // The campaign's row moves with what is added, while it is a draft, in
    // the same statement: an adding and a scheduling at once meet on it, and
    // two addings of one address at once too.
    handle
        .guarded(
            "LET $draft = (UPDATE type::record('campaign', $id) SET version = version + 1
                 WHERE state = 'draft' AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($draft) = 0 { THROW '{\"code\":\"campaigns.not_a_draft\",\"field\":\"state\"}' };
             FOR $one IN $rows {
                 IF array::len(SELECT VALUE id FROM campaign_recipient
                         WHERE campaign = type::record('campaign', $id)
                           AND company = type::record('company', $company)
                           AND address = $one.address) = 0 {
                     CREATE campaign_recipient SET company = type::record('company', $company),
                         campaign = type::record('campaign', $id),
                         address = $one.address, partner = IF $one.partner = NONE THEN NONE ELSE type::record('partner', $one.partner) END,
                         name = $one.name ?? NONE;
                 };
             };",
        )
        .bind("id", &was.id)
        .bind("company", &was.company)
        .bind("rows", rows)
        .run()
        .await?;
    campaign(ctx, &was.id).await
}

/// A day and a time in the workspace's zone, as the instant it names.
fn instant(ctx: &Ctx, text: &str) -> Result<chrono::DateTime<chrono::Utc>> {
    use chrono::TimeZone;
    let local = chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%dT%H:%M")
        .map_err(|_| AppError::new("campaigns.not_a_time").on_field("sendAt"))?;
    let zone: chrono_tz::Tz = ctx
        .timezone()
        .parse()
        .unwrap_or(chrono_tz::Europe::Istanbul);
    zone.from_local_datetime(&local)
        .earliest()
        .map(|at| at.with_timezone(&chrono::Utc))
        .ok_or_else(|| AppError::new("campaigns.not_a_time").on_field("sendAt"))
}

async fn step(
    ctx: &Ctx,
    id: &str,
    version: i64,
    to: &str,
    send_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<()> {
    let was = row(ctx.handle(), id).await?;
    company::write_company(ctx.handle(), Some(&was.company))?;
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('campaign', $id)
                 SET state = $to,
                     send_at = IF ($at ?? NONE) = NONE THEN send_at ELSE <datetime> $at END,
                     version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", id)
        .bind("company", &was.company)
        .bind("version", version)
        .bind("to", to)
        .bind("at", send_at.map(|at| at.to_rfc3339()))
        .run()
        .await
        .map(|_| ())
}

pub async fn schedule(ctx: &Ctx, input: Scheduling) -> Result<Campaign> {
    let was = row(ctx.handle(), &input.id).await?;
    let send_at = instant(ctx, &input.send_at)?;
    let found = campaign(ctx, &was.id).await?;
    if found.recipients.is_empty() {
        return Err(AppError::new("campaigns.nobody_chosen").on_field("sendAt"));
    }
    step(ctx, &was.id, input.version, "scheduled", Some(send_at)).await?;
    campaign(ctx, &was.id).await
}

pub async fn unschedule(ctx: &Ctx, at: At) -> Result<Campaign> {
    step(ctx, &at.id, at.version, "draft", None).await?;
    campaign(ctx, &at.id).await
}

pub async fn cancel(ctx: &Ctx, at: At) -> Result<Campaign> {
    step(ctx, &at.id, at.version, "cancelled", None).await?;
    campaign(ctx, &at.id).await
}

// ───────────────────────────── consent ─────────────────────────────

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
        .bind("partner", tidy(input.partner).map(|partner| partner.trim().trim_start_matches("partner:").to_string()))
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

// ───────────────────────────── opens and clicks ─────────────────────────────

/// The mail-safe body with every http link pointed at this server's click
/// route and the invisible pixel that records an open (gap B43). The recipient
/// secret is the one the withdrawal link already carries; a link is named by
/// the digest of its address, so the click route can only move to a link this
/// campaign really holds.
pub async fn tracked_body(
    handle: &Handle,
    campaign: &str,
    body: &str,
    base: &str,
    token: &str,
) -> Result<String> {
    let source = row(handle, campaign).await?;
    company::write_company(handle, Some(&source.company))?;
    let mut out = String::with_capacity(body.len() + 256);
    let mut rest = body;
    while let Some(at) = rest.find("href=\"") {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let start = "href=\"".len();
        let Some(end) = after[start..].find('"') else {
            out.push_str(after);
            rest = "";
            break;
        };
        let url = &after[start..start + end];
        out.push_str("href=\"");
        match tracked_link(handle, campaign, &source.company, url, base, token).await? {
            Some(tracked) => out.push_str(&tracked),
            None => out.push_str(url),
        }
        out.push('"');
        rest = &after[start + end + 1..];
    }
    out.push_str(rest);
    out.push_str(&format!(
        "<img src=\"{base}/mail/open?t={token}\" width=\"1\" height=\"1\" alt=\"\" \
         style=\"display:none\" />"
    ));
    Ok(out)
}

async fn tracked_link(
    handle: &Handle,
    campaign: &str,
    company_id: &str,
    url: &str,
    base: &str,
    token: &str,
) -> Result<Option<String>> {
    company::write_company(handle, Some(company_id))?;
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://"))
        || url.len() > 2000
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '<' || c == '>')
    {
        return Ok(None);
    }
    let digest = xlarge_platform::identity::digest_of(url);
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM campaign_link
                    WHERE campaign = type::record('campaign', $campaign)
                      AND company = type::record('company', $company)
                      AND digest = $digest) = 0 {
                 CREATE campaign_link SET company = type::record('company', $company),
                     campaign = type::record('campaign', $campaign),
                     digest = $digest, url = $url;
             };",
        )
        .bind("campaign", campaign.to_string())
        .bind("company", company_id)
        .bind("digest", digest.clone())
        .bind("url", url.to_string())
        .run()
        .await?;
    Ok(Some(format!("{base}/mail/click?t={token}&l={digest}")))
}

/// An open recorded once a recipient. Answers whether this call counted one.
pub async fn opened(handle: &Handle, token: &str) -> Result<bool> {
    let digest = xlarge_platform::identity::digest_of(token.trim());
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "UPDATE campaign_recipient SET opened_at = time::now()
             WHERE token_hash = $digest AND opened_at IS NONE {READ_AND}
             RETURN VALUE record::id(id)"
        ))
        .bind(("digest", digest))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let counted: Vec<String> = found.take(0).map_err(AppError::from)?;
    let Some(id) = counted.into_iter().next() else {
        return Ok(false);
    };
    // The rate is `opened_at`. The trial counts `opened` and `opens_a` /
    // `opens_b`. One pixel has to move both, or the subject people opened
    // cannot win.
    crate::trial::count_open(handle, &id).await?;
    Ok(true)
}

/// A click recorded once a recipient, and the address it moves to. A link the
/// campaign does not hold answers nothing.
pub async fn clicked(handle: &Handle, token: &str, link: &str) -> Result<Option<String>> {
    let digest = xlarge_platform::identity::digest_of(token.trim());
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT record::id(campaign) AS campaign,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM campaign_recipient WHERE token_hash = $digest {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("digest", digest.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let Some(campaign) = row["campaign"].as_str() else {
        return Ok(None);
    };
    let company_id = row["company"].as_str().unwrap_or("the");
    company::write_company(handle, Some(company_id))?;
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE url FROM campaign_link
             WHERE campaign = type::record('campaign', $id)
               AND company = type::record('company', $company)
               AND digest = $link {READ_AND} LIMIT 1"
        ))
        .bind(("id", campaign.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("link", link.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let urls: Vec<String> = found.take(0).map_err(AppError::from)?;
    let Some(url) = urls.into_iter().next() else {
        return Ok(None);
    };
    handle
        .guarded(format!(
            "UPDATE campaign_recipient
                 SET opened_at = IF opened_at IS NONE THEN time::now() ELSE opened_at END,
                     clicked_at = time::now()
             WHERE token_hash = $digest AND company = type::record('company', $company)
               AND clicked_at IS NONE {READ_AND};"
        ))
        .bind("digest", digest)
        .bind("company", company_id)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    Ok(Some(url))
}

/// A bounce: a hard one marks the address, a soft one is counted. Answers
/// whether it was new to the campaign.
pub async fn note_bounce(
    ctx: &Ctx,
    campaign: Option<&str>,
    address: &str,
    hard: bool,
    why: Option<&str>,
) -> Result<bool> {
    mailing::record_bounce(ctx.handle(), campaign, address, hard, why, &today(ctx)).await
}

// ───────────────────────────── return ─────────────────────────────

/// A lead or a sales order named as brought by a campaign, once.
pub async fn attribute(ctx: &Ctx, input: Attributing) -> Result<Campaign> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    company::write_company(handle, Some(&was.company))?;
    let reference = input.r#ref.trim().to_string();
    let there = match input.kind.as_str() {
        "lead" => xlarge_module_crm::published::lead_worth(handle, &reference)
            .await?
            .is_some(),
        "order" => xlarge_module_sales::published::order_net(handle, &reference)
            .await?
            .is_some(),
        _ => return Err(AppError::new("campaigns.lead_or_order").on_field("kind")),
    };
    if !there {
        return Err(AppError::not_found("campaigns.no_such_record").on_field("ref"));
    }
    let made = handle
        .guarded(
            "CREATE campaign_return SET company = type::record('company', $company),
                 campaign = type::record('campaign', $id), kind = $kind, ref = $ref;",
        )
        .bind("company", &was.company)
        .bind("id", &was.id)
        .bind("kind", &input.kind)
        .bind("ref", &reference)
        .run()
        .await;
    if let Err(err) = made {
        if err.code == "db.duplicate" || err.status == 409 {
            return Err(AppError::conflict("campaigns.brought_already").on_field("ref"));
        }
        return Err(err);
    }
    campaign(ctx, &was.id).await
}

// ───────────────────────────── sending ─────────────────────────────

/// The withdrawal line every mail ends with, in Turkish and in English.
fn ending(link: &str) -> String {
    // turkish-on-purpose: the line is read by Turkish recipients as written.
    format!("\n\n--\nBu e-postaları almak istemiyorsanız: {link}\nTo stop these mails: {link}\n")
}

/// One pass of the sending, run by the job: campaigns whose time has come
/// start, once (their row moved to sending at the version read); each sending
/// one queues its waiting recipients whose consent stands today, no more than
/// each company's share of the day's limit left, the rest waiting for the
/// next pass or the next day; one with nobody left waiting is sent. Nothing
/// at all while the owner has not turned sending on.
pub async fn send_due(ctx: &Ctx, limits: Limits, share: i64) -> Result<Sent> {
    let handle = ctx.handle();
    let mut done = Sent::default();
    let day = today(ctx);
    // What the outbox already learned about these mails: a held address is a
    // hard bounce, a given-up one soft (gap B43).
    let _ = mailing::sweep_bounces(handle, &day).await?;
    let now = ctx.now();
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, version,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM campaign
             WHERE state = 'scheduled' AND send_at <= <datetime> $now
               AND retention_until > <datetime> $now {READ_AND}"
        ))
        .bind(("now", now.to_rfc3339()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let due: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    for one in due {
        let (Some(id), Some(version), Some(company_id)) = (
            one["id"].as_str(),
            one["version"].as_i64(),
            one["company"].as_str(),
        ) else {
            continue;
        };
        if !settings_in(handle, company_id).await?.sending_on {
            continue;
        }
        if step(ctx, id, version, "sending", None).await.is_ok() {
            done.started += 1;
        }
    }
    // The campaigns' share of the server's day, kept by the day's counter in
    // the statement that claims each recipient; none where the server sets no
    // daily limit.
    let cap: Option<i64> = limits.per_day.map(|per_day| (per_day * share / 100).max(1));
    let mut full = std::collections::HashSet::new();
    let base = xlarge_platform::mail::address_of(ctx.tenant()).unwrap_or_default();
    let mut sending = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM campaign WHERE state = 'sending'
               AND retention_until > type::datetime($now) {READ_AND}
             ORDER BY send_at, id"
        ))
        .bind(("now", now.to_rfc3339()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let sending: Vec<CampaignRow> = sending.take(0).map_err(AppError::from)?;
    for campaign in sending {
        if full.contains(&campaign.company)
            || !settings_in(handle, &campaign.company).await?.sending_on
        {
            continue;
        }
        company::write_company(handle, Some(&campaign.company))?;
        // No trial: the loop below sends `campaign.subject`, as it always did.
        let trying = trial::on(handle, &campaign.id).await?;
        let (open, companies) = company::bound(handle);
        let mut found = handle
            .conn()
            .query(format!(
                "SELECT {SENDING_RECIPIENT_FIELDS} FROM campaign_recipient
                     WHERE campaign = type::record('campaign', $id) AND state = 'waiting'
                       AND company = type::record('company', $company) {READ_AND}
                     ORDER BY address LIMIT 500"
            ))
            .bind(("id", campaign.id.clone()))
            .bind(("company", campaign.company.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?;
        let waiting: Vec<SendingRecipient> = found.take(0).map_err(AppError::from)?;
        let mut left_waiting = waiting.len();
        for recipient in waiting {
            // An erased recipient has no address, and is written to by nobody.
            // A hard bounce stops every later mail to that address.
            let standing = match &recipient.address {
                Some(address) => {
                    match consent_on(handle, &campaign.company, address, &day).await? {
                        Some(reason) => Some(reason),
                        None if mailing::hard_bounced_in(handle, &campaign.company, address)
                            .await? =>
                        {
                            Some("bounced")
                        }
                        None => None,
                    }
                }
                None => Some("withdrawn"),
            };
            if let Some(reason) = standing {
                handle
                    .guarded(
                        "UPDATE type::record('campaign_recipient', $id)
                             SET state = 'skipped', reason = $reason
                             WHERE state = 'waiting' AND company = type::record('company', $company);",
                    )
                    .bind("id", &recipient.id)
                    .bind("company", &campaign.company)
                    .bind("reason", reason)
                    .run()
                    .await?;
                done.skipped += 1;
                left_waiting -= 1;
                continue;
            }
            let slot = if trying {
                let Some(slot) = trial::choose(ctx, &campaign).await? else {
                    // The sample has gone and the wait has not. This recipient
                    // stays waiting, and the campaign stays sending.
                    continue;
                };
                slot
            } else {
                trial::Slot::plain(campaign.subject.clone())
            };
            // Claimed before its mail is queued: one pass takes a recipient,
            // at its state, and counts it on the day, or none does.
            let (secret, kept) = xlarge_platform::identity::new_link_secret();
            let counter = day_id(&campaign.company, &day);
            let claimed = handle
                .guarded(
                    "LET $counted = (UPSERT type::record('campaign_day', $counter)
                         SET company = type::record('company', $company), queued += 1
                         RETURN VALUE queued);
                     IF ($cap ?? NONE) != NONE AND $counted[0] > $cap { THROW '{\"code\":\"campaigns.day_full\"}' };
                     LET $taken = (UPDATE type::record('campaign_recipient', $id)
                         SET state = 'queued', queued_on = $day, token_hash = $kept
                         WHERE state = 'waiting' AND company = type::record('company', $company) RETURN VALUE id);
                     IF array::len($taken) = 0 { THROW '{\"code\":\"campaigns.taken\"}' };",
                )
                .bind("id", &recipient.id)
                .bind("counter", &counter)
                .bind("company", &campaign.company)
                .bind("day", &day)
                .bind("cap", cap)
                .bind("kept", kept)
                .run()
                .await;
            match claimed {
                Ok(_) => {}
                Err(err) if err.code == "campaigns.day_full" => {
                    trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                        .await?;
                    full.insert(campaign.company.clone());
                    break;
                }
                Err(err) if err.code == "campaigns.taken" => {
                    trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                        .await?;
                    left_waiting -= 1;
                    continue;
                }
                Err(err) => {
                    trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                        .await?;
                    return Err(err);
                }
            }
            if let Err(err) = trial::keep(ctx, &recipient.id, &campaign.company, &slot).await {
                trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                    .await?;
                handle
                    .guarded(
                        "UPDATE type::record('campaign_recipient', $id)
                             SET state = 'waiting', queued_on = NONE, token_hash = NONE
                             WHERE state = 'queued' AND company = type::record('company', $company);
                         UPDATE type::record('campaign_day', $counter) SET queued -= 1
                             WHERE company = type::record('company', $company) AND queued > 0;",
                    )
                    .bind("id", &recipient.id)
                    .bind("counter", &counter)
                    .bind("company", &campaign.company)
                    .bind("day", &day)
                    .run()
                    .await?;
                return Err(err);
            }
            let link = format!("{base}/mail/unsubscribe?t={secret}");
            let body = tracked_body(handle, &campaign.id, &campaign.body, &base, &secret).await?;
            let queued = outgoing::queue(
                ctx,
                Outgoing {
                    kind: "campaign".into(),
                    about: format!("campaign:{}:{}", campaign.company, campaign.id),
                    address: recipient.address.clone().unwrap_or_default(),
                    subject: slot.subject.clone(),
                    body: format!("{}{}", body, ending(&link)),
                    files: Vec::new(),
                    draft: false,
                    for_whom: recipient
                        .partner
                        .as_ref()
                        .map(|partner| format!("partner:{partner}")),
                },
            )
            .await;
            if let Err(err) = queued {
                // Not queued: the recipient waits again and the day gives its
                // place back. A sample place comes back with it.
                trial::give_back(ctx, &campaign.id, &campaign.company, &recipient.id, &slot)
                    .await?;
                handle
                    .guarded(
                        "UPDATE type::record('campaign_recipient', $id)
                             SET state = 'waiting', queued_on = NONE, token_hash = NONE
                             WHERE state = 'queued' AND company = type::record('company', $company);
                         UPDATE type::record('campaign_day', $counter) SET queued -= 1
                             WHERE company = type::record('company', $company) AND queued > 0;",
                    )
                    .bind("id", &recipient.id)
                    .bind("counter", &counter)
                    .bind("company", &campaign.company)
                    .bind("day", &day)
                    .run()
                    .await?;
                return Err(err);
            }
            done.queued += 1;
            left_waiting -= 1;
        }
        // The 500 above are one pass, not the list. A page that finished can
        // still leave people waiting, and `sent` does not come back to
        // `sending`, so the rest would never be mailed.
        if left_waiting == 0 && !still_waiting(handle, &campaign.id, &campaign.company).await? {
            let fresh = row(handle, &campaign.id).await?;
            if step(ctx, &fresh.id, fresh.version, "sent", None)
                .await
                .is_ok()
            {
                done.finished += 1;
            }
        }
    }
    Ok(done)
}

/// Whether a recipient of this campaign is still `waiting`. The pass reads
/// 500, so finishing that page is not the same as finishing the campaign.
async fn still_waiting(handle: &Handle, campaign: &str, company_id: &str) -> Result<bool> {
    company::write_company(handle, Some(company_id))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT count() AS n FROM campaign_recipient
                 WHERE campaign = type::record('campaign', $id) AND state = 'waiting'
                   AND company = type::record('company', $company) {READ_AND}
                 GROUP ALL"
        ))
        .bind(("id", campaign.to_string()))
        .bind(("company", company_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row.get("n"))
        .and_then(|value| value.as_i64())
        .unwrap_or(0)
        > 0)
}

/// Why an address may not be written to on a day: no consent recorded by
/// then, or one withdrawn by then; nothing when it stands.
async fn consent_on(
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
