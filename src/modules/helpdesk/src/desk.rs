//! The helpdesk (spec 121): a customer's tickets numbered DST-2026-0001, due
//! by the company's hours for their priority, moved at the version read and
//! reopened within the owner's days; their thread, an internal note never
//! shown to the customer; the portal's side of it, the customer's own tickets
//! alone; and the knowledge base, drafted, published with every text kept,
//! searched by folded words.

use chrono::Duration;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    Article, ArticleFilter, ArticleRef, ArticleWriting, Assigning, At, Linking, Message, Moving,
    NewTicket, PortalOpening, PortalWriting, Replying, Settings, SettingsChange, Ticket,
    TicketFilter, TicketRow,
};

/// The series a ticket is numbered from: DST-2026-0001.
pub const SERIES: &str = "helpdesk.ticket";

const TICKET_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, code, record::id(partner) AS partner, \
     partner.name AS partner_name, title, priority, due_on, \
     IF assignee = NONE THEN NONE ELSE record::id(assignee) END AS assignee, \
     assignee.email AS assignee_email, state, settled_on, \
     articles.map(|$a| record::id($a)) AS articles, from_portal, \
     sender_unproved ?? false AS sender_unproved, created_at, version";

const MESSAGE_FIELDS: &str = "record::id(id) AS id, body, internal, from_portal, \
     fn::named(author) AS author, files, created_at";

const ARTICLE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, title, category, tags, body, \
     published_title, published_body, revision, published_on, archived, version";

const STALE: &str = "{\"code\":\"helpdesk.stale\",\"field\":\"version\"}";

const PRIORITIES: [&str; 4] = ["low", "normal", "high", "urgent"];

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "helpdesk.admin")
}

/// The customer a portal session was opened for.
fn customer(ctx: &Ctx) -> Result<String> {
    ctx.principal()
        .portal
        .clone()
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))
}

fn body_of(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 8000 {
        return Err(AppError::new("helpdesk.say_something").on_field("body"));
    }
    Ok(text.to_string())
}

fn subject_of(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 {
        return Err(AppError::new("helpdesk.say_the_subject").on_field("title"));
    }
    Ok(text.to_string())
}

// ───────────────────────────── settings ─────────────────────────────

fn settings_id(company_id: &str) -> &str {
    company_id
}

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
            "SELECT hours_low, hours_normal, hours_high, hours_urgent, reopen_days,
                    portal_articles, version
                 FROM type::record('helpdesk_settings', $id)
                 WHERE company = type::record('company', $company) {READ_AND}"
        ))
        .bind(("id", settings_id(company_id)))
        .bind(("company", company_id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or_default())
}

/// At least one hour. The schema says the same; this names the field.
fn hour_count(hours: Option<i64>, field: &'static str) -> Result<Option<i64>> {
    if hours.is_some_and(|hours| hours < 1) {
        return Err(AppError::new("helpdesk.bad_hours").on_field(field));
    }
    Ok(hours)
}

/// How many days a customer may reopen, the hours a priority is due by, and
/// whether the knowledge base is shown in the portal: the owner's alone.
pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    if !ctx.administers_workspace() {
        return Err(AppError::forbidden("helpdesk.owner_sets_this"));
    }
    if change
        .reopen_days
        .is_some_and(|days| !(1..=365).contains(&days))
    {
        return Err(AppError::new("helpdesk.bad_reopen_days").on_field("reopenDays"));
    }
    let hours_low = hour_count(change.hours_low, "hoursLow")?;
    let hours_normal = hour_count(change.hours_normal, "hoursNormal")?;
    let hours_high = hour_count(change.hours_high, "hoursHigh")?;
    let hours_urgent = hour_count(change.hours_urgent, "hoursUrgent")?;
    let company_id = company::write_company(ctx.handle(), None)?;
    let id = settings_id(&company_id);
    let guarded = if change.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('helpdesk_settings', $id)) {{ THROW '{STALE}' }};
             CREATE type::record('helpdesk_settings', $id)
                 SET company = type::record('company', $company),
                     reopen_days = $days ?? 14, portal_articles = $portal ?? false,
                     hours_low = $hours_low ?? 120, hours_normal = $hours_normal ?? 48,
                     hours_high = $hours_high ?? 24, hours_urgent = $hours_urgent ?? 4;"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('helpdesk_settings', $id)
                 SET reopen_days = $days ?? reopen_days,
                     portal_articles = $portal ?? portal_articles,
                     hours_low = $hours_low ?? hours_low,
                     hours_normal = $hours_normal ?? hours_normal,
                     hours_high = $hours_high ?? hours_high,
                     hours_urgent = $hours_urgent ?? hours_urgent,
                     version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("id", id)
        .bind("company", company_id)
        .bind("days", change.reopen_days)
        .bind("portal", change.portal_articles)
        .bind("hours_low", hours_low)
        .bind("hours_normal", hours_normal)
        .bind("hours_high", hours_high)
        .bind("hours_urgent", hours_urgent)
        .bind("version", change.version)
        .run()
        .await?;
    settings(ctx.handle()).await
}

/// The day a ticket of a priority is due by: today, plus the whole days of
/// the company's hours for it.
async fn due_on(ctx: &Ctx, priority: &str, company_id: &str) -> Result<String> {
    let set = settings_in(ctx.handle(), company_id).await?;
    let hours = match priority {
        "low" => set.hours_low,
        "high" => set.hours_high,
        "urgent" => set.hours_urgent,
        _ => set.hours_normal,
    };
    Ok((ctx.today().date + Duration::days(hours / 24))
        .format("%Y-%m-%d")
        .to_string())
}

// ────────────────────────────── tickets ──────────────────────────────

async fn the_series(handle: &Handle, company_id: &str) -> Result<String> {
    let key = company::series_key(SERIES, company_id);
    series::ensure(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: "DST-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| key)
}

pub async fn row(handle: &Handle, id: &str) -> Result<TicketRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {TICKET_FIELDS} FROM type::record('ticket', $id) WHERE true {READ_AND}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<TicketRow> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("helpdesk.no_such_ticket").with("id", id))
}

/// A ticket with its thread; the internal notes only where they may be shown.
async fn shown(ctx: &Ctx, row: TicketRow, internal_too: bool) -> Result<Ticket> {
    let handle = ctx.handle();
    company::write_company(handle, Some(&row.company))?;
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {MESSAGE_FIELDS} FROM ticket_message
                 WHERE ticket = type::record('ticket', $id)
                   AND company = type::record('company', $company)
                   AND (internal = false OR $all) {READ_AND}
                 ORDER BY created_at, id"
        ))
        .bind(("id", row.id.clone()))
        .bind(("company", row.company.clone()))
        .bind(("all", internal_too))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let messages: Vec<Message> = found.take(0).map_err(AppError::from)?;
    let mut linked = Vec::new();
    for article in &row.articles {
        if let Ok(found) = article_row(handle, article).await
            && (internal_too || found.published_body.is_some())
        {
            linked.push(ArticleRef {
                id: found.id,
                title: found.published_title.unwrap_or(found.title),
            });
        }
    }
    let today = today(ctx);
    let settled = matches!(row.state.as_str(), "solved" | "closed");
    let days = settings_in(handle, &row.company).await?.reopen_days;
    let may_reopen = settled
        && row.settled_on.as_deref().is_some_and(|settled_on| {
            chrono::NaiveDate::parse_from_str(settled_on, "%Y-%m-%d")
                .is_ok_and(|day| ctx.today().date - day <= Duration::days(days))
        });
    Ok(Ticket {
        late: !settled && row.due_on.as_str() < today.as_str(),
        settled,
        may_reopen,
        messages,
        linked,
        row,
    })
}

pub async fn ticket(ctx: &Ctx, id: &str) -> Result<Ticket> {
    let row = row(ctx.handle(), id).await?;
    shown(ctx, row, true).await
}

/// Where a new ticket comes from.
#[derive(Default)]
struct Origin<'a> {
    /// The customer opened it through the portal.
    from_portal: bool,
    /// The company it belongs to, when the caller's is not the one.
    source_company: Option<&'a str>,
    /// The id to write it under: an inbound letter's, the same on every try.
    id: Option<&'a str>,
    /// Opened from a letter whose sender the receiving server did not prove.
    sender_unproved: bool,
}

/// A new ticket, open and numbered, due by its priority's hours; its first
/// message where one is written.
async fn open(
    ctx: &Ctx,
    partner: &str,
    title: &str,
    priority: &str,
    body: Option<String>,
    origin: Origin<'_>,
) -> Result<String> {
    let handle = ctx.handle();
    let from_portal = origin.from_portal;
    if !PRIORITIES.contains(&priority) {
        return Err(AppError::new("helpdesk.no_such_priority").on_field("priority"));
    }
    let company_id = company::write_company(handle, origin.source_company)?;
    let due = due_on(ctx, priority, &company_id).await?;
    let series_key = the_series(handle, &company_id).await?;
    let period = series::period_now(handle, &series_key, ctx.timezone()).await?;
    let take = series::taking(&series_key, &period, "code")?;
    let id = origin
        .id
        .map_or_else(xlarge_platform::ids::new_id, str::to_string);
    let me = (!from_portal).then(|| ctx.actor().to_string());
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('ticket', $id) SET company = type::record('company', $company),
                 code = $code, partner = type::record('partner', $partner), title = $title,
                 priority = $priority, due_on = $due, from_portal = $portal,
                 sender_unproved = $unproved,
                 created_by = IF ($me ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $me) END;
             IF ($body ?? NONE) != NONE {{
                 CREATE ticket_message SET company = type::record('company', $company),
                     ticket = type::record('ticket', $id),
                     partner = type::record('partner', $partner), body = $body,
                     from_portal = $portal,
                     author = IF ($me ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $me) END;
             }};"
        ))
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("partner", partner)
        .bind("title", title)
        .bind("priority", priority)
        .bind("due", due)
        .bind("portal", from_portal)
        .bind("unproved", origin.sender_unproved)
        .bind("me", me)
        .bind("body", body)
        .run()
        .await?;
    drop(_one_at_a_time);
    Ok(id)
}

/// A ticket opened by the staff for a partner.
pub async fn create(ctx: &Ctx, input: NewTicket) -> Result<Ticket> {
    let id = create_with(ctx, input, Origin::default()).await?;
    ticket(ctx, &id).await
}

/// A ticket opened from an inbound letter, written under the letter's record
/// id: a letter read again finds it there and opens no second one.
/// `sender_unproved` marks a letter whose sender the receiving
/// server did not prove; staff see it on the ticket.
pub async fn create_from_mail(
    ctx: &Ctx,
    id: &str,
    input: NewTicket,
    sender_unproved: bool,
) -> Result<String> {
    let company_id = company::write_company(ctx.handle(), None)?;
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM type::record('ticket', $id)
             WHERE company = type::record('company', $company)",
        )
        .bind(("id", id.to_string()))
        .bind(("company", company_id))
        .await
        .map_err(AppError::from)?;
    let written: Vec<String> = found.take(0).map_err(AppError::from)?;
    if !written.is_empty() {
        return Ok(id.to_string());
    }
    create_with(
        ctx,
        input,
        Origin {
            id: Some(id),
            sender_unproved,
            ..Origin::default()
        },
    )
    .await
}

/// The partner a letter from this address is filed under: one this company
/// already serves, with a ticket here. In a workspace of one company every
/// partner is its own. None when this company knows nobody at that address,
/// and the caller opens a new customer: a letter is never filed under a
/// partner another company serves because its From line names that partner's
/// address.
pub async fn partner_for_mail(
    handle: &Handle,
    email: &str,
    company_id: &str,
) -> Result<Option<String>> {
    let found = xlarge_module_partners::published::ids_for_email(handle, email).await?;
    if found.is_empty() {
        return Ok(None);
    }
    if xlarge_platform::identity::companies(handle).await?.len() <= 1 {
        return Ok(found.into_iter().next());
    }
    // Only a company the caller writes in: the mailbox's own.
    let company_id = company::write_company(handle, Some(company_id))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(partner) FROM ticket
                 WHERE company = type::record('company', $company)
                   AND record::id(partner) IN $ids
                 ORDER BY id LIMIT 1",
        )
        .bind(("company", company_id))
        .bind(("ids", found))
        .await
        .map_err(AppError::from)?;
    let served: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(served.into_iter().next())
}

async fn create_with(ctx: &Ctx, input: NewTicket, origin: Origin<'_>) -> Result<String> {
    let handle = ctx.handle();
    let partner = input.partner.trim();
    let partner = match xlarge_module_partners::published::by_id(handle, partner).await? {
        Some(found) => found.id,
        None => xlarge_module_partners::published::by_code(handle, partner)
            .await?
            .map(|found| found.id)
            .ok_or_else(|| AppError::not_found("helpdesk.no_such_partner").on_field("partner"))?,
    };
    let title = subject_of(&input.title)?;
    let priority = tidy(input.priority).unwrap_or_else(|| "normal".into());
    let body = tidy(input.body).map(|body| body_of(&body)).transpose()?;
    open(ctx, &partner, &title, &priority, body, origin).await
}

/// The tickets, newest first: by state (open meaning not settled), searched
/// by number, subject and partner.
pub async fn tickets(ctx: &Ctx, filter: TicketFilter) -> Result<Listing<TicketRow>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = vec![READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    match tidy(filter.state).as_deref() {
        None | Some("all") => {}
        Some("unsettled") => conditions.push("state NOTINSIDE ['solved', 'closed']"),
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query)
              OR fn::fold_key(title) CONTAINS fn::fold_key($query)
              OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "ticket",
            fields: TICKET_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &TicketRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// A ticket moved one of its ways at the version read: solving and closing
/// write the day it was settled; reopening is the customer's or the staff's
/// within the owner's days of it.
async fn step(ctx: &Ctx, id: &str, version: i64, to: &str, company_id: &str) -> Result<()> {
    let settles = matches!(to, "solved" | "closed");
    company::write_company(ctx.handle(), Some(company_id))?;
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('ticket', $id)
                 SET state = $to,
                     settled_on = IF $settles THEN $today ELSE IF $to = 'open' THEN NONE ELSE settled_on END,
                     version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", id)
        .bind("company", company_id)
        .bind("version", version)
        .bind("to", to)
        .bind("settles", settles)
        .bind("today", today(ctx))
        .run()
        .await
        .map(|_| ())
}

pub async fn move_to(ctx: &Ctx, input: Moving) -> Result<Ticket> {
    let found = ticket(ctx, &input.id).await?;
    let to = input.to.trim();
    if to == "open" && !found.may_reopen {
        return Err(AppError::new("helpdesk.reopen_too_late").on_field("state"));
    }
    step(ctx, &found.row.id, input.version, to, &found.row.company).await?;
    ticket(ctx, &found.row.id).await
}

pub async fn assign(ctx: &Ctx, input: Assigning) -> Result<Ticket> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    company::write_company(handle, Some(&found.company))?;
    let assignee = match tidy(input.assignee) {
        Some(person) => Some(
            xlarge_platform::identity::person_for_work(handle, &person, &found.company)
                .await
                .map_err(|_| AppError::not_found("helpdesk.no_such_person").on_field("assignee"))?
                .id,
        ),
        None => None,
    };
    handle
        .guarded(format!(
            "LET $done = (UPDATE type::record('ticket', $id)
                 SET assignee = IF ($who ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $who) END,
                     version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &found.id)
        .bind("company", &found.company)
        .bind("version", input.version)
        .bind("who", assignee.clone())
        .run()
        .await?;
    if let Some(person) = assignee
        && person != ctx.actor()
    {
        let message = xlarge_platform::notify::Message::to(
            xlarge_platform::notify::To::Person(person),
            "helpdesk.alert.given",
        )
        .with(serde_json::json!({ "code": found.code, "subject": found.title }))
        .pointing_at("screen:helpdesk.tickets");
        told(handle, message).await;
    }
    ticket(ctx, &found.id).await
}

/// A message from the staff, or an internal note; never changed.
pub async fn reply(ctx: &Ctx, input: Replying) -> Result<Ticket> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    company::write_company(handle, Some(&found.company))?;
    let body = body_of(&input.body)?;
    let files: Vec<String> = match tidy(input.file) {
        Some(file) => vec![xlarge_platform::files::get(handle, &file).await?.id],
        None => Vec::new(),
    };
    handle
        .guarded(
            "CREATE ticket_message SET company = type::record('company', $company),
                 ticket = type::record('ticket', $id),
                 partner = type::record('partner', $partner), body = $body,
                 internal = $internal, author = type::record('app_user', $me), files = $files;",
        )
        .bind("id", &found.id)
        .bind("company", &found.company)
        .bind("partner", &found.partner)
        .bind("body", body)
        .bind("internal", input.internal)
        .bind("me", ctx.actor())
        .bind("files", files.clone())
        .run()
        .await?;
    for file in files {
        xlarge_platform::files::set_about(handle, &file, Some(&format!("ticket:{}", found.id)))
            .await?;
    }
    ticket(ctx, &found.id).await
}

/// An article of the knowledge base pointed to from a ticket, once.
pub async fn link_article(ctx: &Ctx, input: Linking) -> Result<Ticket> {
    let article = article_row(ctx.handle(), &input.article).await?;
    let found = row(ctx.handle(), &input.id).await?;
    if article.company != found.company {
        return Err(AppError::not_found("helpdesk.no_such_article").with("id", input.article));
    }
    company::write_company(ctx.handle(), Some(&found.company))?;
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('ticket', $id)
                 SET articles = array::union(articles, [type::record('kb_article', $article)]),
                     version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &found.id)
        .bind("company", &found.company)
        .bind("version", input.version)
        .bind("article", &article.id)
        .run()
        .await?;
    ticket(ctx, &found.id).await
}

/// Who may be given a ticket: the people of its company, or with none named,
/// of the one being worked in.
pub async fn people(
    handle: &Handle,
    page: &Page,
    work: xlarge_platform::identity::WorkOf,
) -> Result<Listing<crate::model::Pickable>> {
    let company = match work.id {
        Some(id) if company::several(handle) => Some(row(handle, &id).await?.company),
        _ => None,
    };
    let listing =
        xlarge_platform::identity::people_for_work_in(handle, page, company.as_deref()).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| crate::model::Pickable {
                id: user.id,
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

// ─────────────────────────────── portal ───────────────────────────────

/// The company carried by the portal link. Links written before companies
/// belonged to a session keep the first company.
async fn portal_company(ctx: &Ctx) -> Result<String> {
    customer(ctx)?;
    let session = ctx
        .principal()
        .session
        .as_deref()
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))?;
    Ok(
        xlarge_platform::identity::current_company_of(ctx.handle(), session, "")
            .await?
            .unwrap_or_else(|| "the".to_string()),
    )
}

/// The customer's own ticket, and no other's: another's is as not there.
async fn theirs(ctx: &Ctx, id: &str) -> Result<TicketRow> {
    let partner = customer(ctx)?;
    let company_id = portal_company(ctx).await?;
    let found = row(ctx.handle(), id).await?;
    if found.partner != partner || found.company != company_id {
        return Err(AppError::not_found("helpdesk.no_such_ticket").with("id", id));
    }
    Ok(found)
}

/// The row has already moved. A bell that cannot be written does not pretend
/// the ticket failed to open: the caller would then open a second one.
async fn told(handle: &Handle, message: xlarge_platform::notify::Message<'_>) {
    if let Err(err) = xlarge_platform::notify::raise(handle, message).await {
        tracing::warn!(code = %err.code, "a person was not told about a ticket");
    }
}

/// Whom a customer's message tells: the person the ticket is given to, or
/// the managers of its company while it is nobody's.
async fn tell_staff(handle: &Handle, row: &TicketRow, code: &'static str) {
    let to = match &row.assignee {
        Some(person) => xlarge_platform::notify::To::Person(person.clone()),
        None => xlarge_platform::notify::To::Role(xlarge_platform::identity::Role::Manager),
    };
    let message = xlarge_platform::notify::Message::to(to, code)
        .with(serde_json::json!({ "code": row.code, "subject": row.title }))
        .pointing_at("screen:helpdesk.tickets")
        .in_company(row.company.clone());
    told(handle, message).await;
}

/// The customer's own tickets, newest first, one page at a time.
pub async fn portal_tickets(ctx: &Ctx, page: &Page) -> Result<Listing<TicketRow>> {
    let partner = customer(ctx)?;
    let company_id = portal_company(ctx).await?;
    let mut binds = vec![
        ("partner", serde_json::json!(partner)),
        ("company", serde_json::json!(company_id)),
    ];
    company::extend_binds(ctx.handle(), &mut binds);
    let mut listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "ticket",
            fields: TICKET_FIELDS,
            order_by: "created_at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: true,
            filter: &[
                "partner = type::record('partner', $partner)",
                "company = type::record('company', $company)",
                READ_IN,
            ],
        },
        page,
        binds,
        |row: &TicketRow| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()),
    )
    .await?;
    // Whom it is given to is the workspace's business.
    for row in &mut listing.rows {
        row.assignee = None;
        row.assignee_email = None;
    }
    Ok(listing)
}

/// A ticket of the customer's, with every message but the internal notes.
pub async fn portal_ticket(ctx: &Ctx, id: &str) -> Result<Ticket> {
    let mut found = theirs(ctx, id).await?;
    found.assignee = None;
    found.assignee_email = None;
    let mut shown = shown(ctx, found, false).await?;
    for message in &mut shown.messages {
        message.author = None;
    }
    Ok(shown)
}

pub async fn portal_open(ctx: &Ctx, input: PortalOpening) -> Result<Ticket> {
    let partner = customer(ctx)?;
    let company_id = portal_company(ctx).await?;
    let title = subject_of(&input.title)?;
    let body = body_of(&input.body)?;
    let id = open(
        ctx,
        &partner,
        &title,
        "normal",
        Some(body),
        Origin {
            from_portal: true,
            source_company: Some(&company_id),
            ..Origin::default()
        },
    )
    .await?;
    tell_staff(
        ctx.handle(),
        &row(ctx.handle(), &id).await?,
        "helpdesk.alert.opened",
    )
    .await;
    portal_ticket(ctx, &id).await
}

pub async fn portal_write(ctx: &Ctx, input: PortalWriting) -> Result<Ticket> {
    let found = theirs(ctx, &input.id).await?;
    company::write_company(ctx.handle(), Some(&found.company))?;
    let body = body_of(&input.body)?;
    let reopen = found.state == "closed";
    ctx.handle()
        .guarded(format!(
            "CREATE ticket_message SET company = type::record('company', $company),
                 ticket = type::record('ticket', $id),
                 partner = type::record('partner', $partner), body = $body, from_portal = true;
             IF $reopen {{
                 LET $done = (UPDATE type::record('ticket', $id)
                     SET state = 'open', settled_on = NONE, version = version + 1
                     WHERE state = 'closed' AND version = $version RETURN VALUE id);
                 IF array::len($done) = 0 {{ THROW '{STALE}' }};
             }};"
        ))
        .bind("id", &found.id)
        .bind("company", &found.company)
        .bind("partner", &found.partner)
        .bind("body", body)
        .bind("reopen", reopen)
        .bind("version", found.version)
        .run()
        .await?;
    tell_staff(ctx.handle(), &found, "helpdesk.alert.written").await;
    portal_ticket(ctx, &found.id).await
}

pub async fn portal_reopen(ctx: &Ctx, at: At) -> Result<Ticket> {
    let found = theirs(ctx, &at.id).await?;
    let shown = shown(ctx, found.clone(), false).await?;
    if !shown.may_reopen {
        return Err(AppError::new("helpdesk.reopen_too_late").on_field("state"));
    }
    step(ctx, &found.id, at.version, "open", &found.company).await?;
    tell_staff(ctx.handle(), &found, "helpdesk.alert.reopened").await;
    portal_ticket(ctx, &found.id).await
}

/// The published articles, where the owner shows them in the portal.
pub async fn portal_articles(ctx: &Ctx, filter: ArticleFilter) -> Result<Listing<Article>> {
    customer(ctx)?;
    let company_id = portal_company(ctx).await?;
    if !settings_in(ctx.handle(), &company_id)
        .await?
        .portal_articles
    {
        return Ok(Listing {
            rows: Vec::new(),
            next_cursor: None,
        });
    }
    let mut listing = articles_in(ctx.handle(), filter, true, Some(&company_id)).await?;
    for article in &mut listing.rows {
        // The draft is the workspace's; the customer reads what was published.
        article.body = article.published_body.clone().unwrap_or_default();
        article.title = article
            .published_title
            .clone()
            .unwrap_or_else(|| article.title.clone());
    }
    Ok(listing)
}

// ─────────────────────────── knowledge base ───────────────────────────

pub async fn article_row(handle: &Handle, id: &str) -> Result<Article> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ARTICLE_FIELDS} FROM type::record('kb_article', $id) WHERE true {READ_AND}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Article> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("helpdesk.no_such_article").with("id", id))
}

/// Staff search folds the draft. The portal folds the published title and
/// the published body only, so a draft renamed and not republished is not a
/// search key. Either way the database keeps the bodies and returns one page.
const STAFF_WORDS: &str = "array::len($words) = 0 OR array::all($words, |$word| \
     fn::fold_key(string::concat(title, ' ', category ?? '', ' ', array::join(tags, ' '), ' ', body)) \
     CONTAINS fn::fold_key($word))";
const PORTAL_WORDS: &str = "published_body IS NOT NONE AND (array::len($words) = 0 OR \
     array::all($words, |$word| fn::fold_key(string::concat(published_title ?? '', ' ', published_body ?? '')) \
     CONTAINS fn::fold_key($word)))";

/// The articles, one page, searched by folded words. The portal searches the
/// published title and the published body only.
pub async fn articles(
    handle: &Handle,
    filter: ArticleFilter,
    published_only: bool,
) -> Result<Listing<Article>> {
    articles_in(handle, filter, published_only, None).await
}

async fn articles_in(
    handle: &Handle,
    filter: ArticleFilter,
    published_only: bool,
    company_id: Option<&str>,
) -> Result<Listing<Article>> {
    let words: Vec<String> = tidy(filter.query)
        .map(|query| query.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    // The words are the filter. Leaving them on the page would make a short
    // search drop the title order and the cursor.
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: None,
    };
    let mut binds = vec![("words", serde_json::json!(words))];
    if let Some(company_id) = company_id {
        binds.push(("company", serde_json::json!(company_id)));
    }
    company::extend_binds(handle, &mut binds);
    let filters = [
        "archived = false",
        READ_IN,
        if published_only {
            PORTAL_WORDS
        } else {
            STAFF_WORDS
        },
        if company_id.is_some() {
            "company = type::record('company', $company)"
        } else {
            "true"
        },
    ];
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "kb_article",
            fields: ARTICLE_FIELDS,
            order_by: "title",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filters,
        },
        &page,
        binds,
        |row: &Article| Cursor::at(row.title.clone(), row.id.clone()),
    )
    .await
}

fn tags_of(text: Option<String>) -> Result<Vec<String>> {
    let tags: Vec<String> = tidy(text)
        .map(|text| {
            text.split(',')
                .map(|tag| tag.trim().to_string())
                .filter(|tag| !tag.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if tags.iter().any(|tag| tag.chars().count() > 40) || tags.len() > 20 {
        return Err(AppError::new("helpdesk.bad_tags").on_field("tags"));
    }
    Ok(tags)
}

/// A new draft, or a draft changed at the version read: a field not sent
/// keeps what it was.
pub async fn write_article(ctx: &Ctx, input: ArticleWriting) -> Result<Article> {
    let title = tidy(input.title);
    if title
        .as_deref()
        .is_some_and(|title| title.chars().count() > 200)
    {
        return Err(AppError::new("helpdesk.say_the_title").on_field("title"));
    }
    let body = tidy(input.body);
    if body
        .as_deref()
        .is_some_and(|body| body.chars().count() > 40000)
    {
        return Err(AppError::new("helpdesk.too_long").on_field("body"));
    }
    let tags = input.tags.map(|tags| tags_of(Some(tags))).transpose()?;
    let category = tidy(input.category);
    match tidy(input.id) {
        None => {
            let title =
                title.ok_or_else(|| AppError::new("helpdesk.say_the_title").on_field("title"))?;
            let id = xlarge_platform::ids::new_id();
            let company_id = company::write_company(ctx.handle(), None)?;
            ctx.handle()
                .guarded(
                    "CREATE type::record('kb_article', $id) SET
                         company = type::record('company', $company), title = $title,
                         category = $category ?? NONE, tags = $tags ?? [], body = $body ?? '';",
                )
                .bind("id", &id)
                .bind("company", company_id)
                .bind("title", title)
                .bind("category", category)
                .bind("tags", tags)
                .bind("body", body)
                .run()
                .await?;
            article_row(ctx.handle(), &id).await
        }
        Some(id) => {
            let existing = article_row(ctx.handle(), &id).await?;
            company::write_company(ctx.handle(), Some(&existing.company))?;
            let version = input.version.unwrap_or(existing.version);
            ctx.handle()
                .guarded(format!(
                    "LET $done = (UPDATE type::record('kb_article', $id)
                         SET title = $title ?? title, category = $category ?? category,
                             tags = $tags ?? tags, body = $body ?? body, version = version + 1
                         WHERE version = $version AND company = type::record('company', $company) RETURN VALUE id);
                     IF array::len($done) = 0 {{ THROW '{STALE}' }};"
                ))
                .bind("id", &id)
                .bind("company", &existing.company)
                .bind("version", version)
                .bind("title", title)
                .bind("category", category)
                .bind("tags", tags)
                .bind("body", body)
                .run()
                .await?;
            article_row(ctx.handle(), &id).await
        }
    }
}

/// The draft published: its text the article's published one, a revision
/// kept as it was, numbered, with who and when.
pub async fn publish(ctx: &Ctx, at: At) -> Result<Article> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("helpdesk.admin_only"));
    }
    let article = article_row(ctx.handle(), &at.id).await?;
    company::write_company(ctx.handle(), Some(&article.company))?;
    if article.body.trim().is_empty() {
        return Err(AppError::new("helpdesk.nothing_to_publish").on_field("body"));
    }
    // Published already as it is: nothing changes, and it is no fault (497).
    if article.published_body.as_deref() == Some(article.body.as_str())
        && article.published_title.as_deref() == Some(article.title.as_str())
    {
        return Ok(article);
    }
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('kb_article', $id)
                 SET published_title = title, published_body = body, revision = revision + 1,
                     published_on = $today, version = version + 1
                 WHERE version = $version AND company = type::record('company', $company) RETURN AFTER);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};
             CREATE kb_revision SET company = type::record('company', $company),
                 article = type::record('kb_article', $id),
                 revision = $done[0].revision, title = $done[0].title, body = $done[0].body,
                 by = type::record('app_user', $me);"
        ))
        .bind("id", &article.id)
        .bind("company", &article.company)
        .bind("version", at.version)
        .bind("today", today(ctx))
        .bind("me", ctx.actor())
        .run()
        .await?;
    article_row(ctx.handle(), &article.id).await
}
