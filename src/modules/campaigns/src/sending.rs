//! Campaigns (spec 123): an e-mail to the partners and addresses chosen,
//! sent once at its time to those whose consent to be written to stands on
//! that day, through the platform's outbox and its limits, a campaign taking
//! no more than its share of the day; every mail with a link that records the
//! withdrawal; and what a campaign cost against what it brought back.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::mailing;
use crate::model::{
    Adding, At, Attributing, Campaign, CampaignRow, Change, Filter, NewCampaign, Recipient,
    Scheduling, Settings, SettingsChange,
};

mod consent;
mod dispatch;
mod tracking;

pub use consent::{consents, record_consent, withdraw, withdraw_by_token};
pub use dispatch::{DEFAULT_SHARE, SHARE, send_due, share_from_environment};
pub use tracking::{clicked, note_bounce, opened, tracked_body};

const FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, title, subject, body, state, send_at, cost, created_at, version, readers, purpose, retention_until";

const RECIPIENT_FIELDS: &str = "address, name, state, reason";

const STALE: &str = "{\"code\":\"campaigns.stale\",\"field\":\"version\"}";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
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
    if !ctx.administers_workspace() {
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
async fn brought(ctx: &Ctx, campaign: &str, company_id: &str) -> Result<(Decimal, usize)> {
    let handle = ctx.handle();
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
    let mut count = 0;
    let leads =
        rows.iter().any(|row| row["kind"] == "lead") && ctx.workspace_keeps_records("crm").await?;
    let orders = rows.iter().any(|row| row["kind"] == "order")
        && ctx.workspace_keeps_records("sales").await?;
    for row in &rows {
        let reference = row["ref"].as_str().unwrap_or_default();
        value += match row["kind"].as_str() {
            Some("lead") if leads => xlarge_module_crm::published::lead_worth(handle, reference)
                .await?
                .unwrap_or_default(),
            Some("order") if orders => xlarge_module_sales::published::order_net(handle, reference)
                .await?
                .unwrap_or_default(),
            _ => continue,
        };
        count += 1;
    }
    Ok((value, count))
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
    let (value, brought) = brought(ctx, &row.id, &row.company).await?;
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

// ───────────────────────────── return ─────────────────────────────

/// A lead or a sales order named as brought by a campaign, once.
pub async fn attribute(ctx: &Ctx, input: Attributing) -> Result<Campaign> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    company::write_company(handle, Some(&was.company))?;
    let reference = input.r#ref.trim().to_string();
    let there = match input.kind.as_str() {
        "lead" if ctx.workspace_has("crm") => {
            xlarge_module_crm::published::lead_worth(handle, &reference)
                .await?
                .is_some()
        }
        "order" if ctx.workspace_has("sales") => {
            xlarge_module_sales::published::order_net(handle, &reference)
                .await?
                .is_some()
        }
        "lead" | "order" => false,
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
