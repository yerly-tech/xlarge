//! Customer complaints and their log (spec 022).
//!
//! A complaint, `SK-2026-0001`, numbered per year (docs/invariants.md 733),
//! moves new → in review → investigating → action → resolved → closed one
//! step at a time from the state the person saw, or is rejected with a reason
//! (713, 737); closed or rejected, it changes no more (722). Every call, mail,
//! letter or meeting with the customer is logged once and never changed.

use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::issues::{a_day, numbered, tidy};
use crate::model::{
    At, Complaint, ComplaintChange, ComplaintRow, Message, NewComplaint, NewMessage, Rejecting,
    StateFilter,
};

const SERIES: &str = "quality.complaint";
const DIRECTIONS: [&str; 2] = ["from_customer", "to_customer"];
const CHANNELS: [&str; 5] = ["phone", "email", "letter", "meeting", "other"];

const FIELDS: &str = "record::id(id) AS id, number, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, customer_name, title, \
     description, about, received_on, state, answer, reject_reason, \
     IF closed_at = NONE THEN NONE ELSE <string> closed_at END AS closed_at, capa_opened, version";

const MESSAGE_FIELDS: &str = "record::id(id) AS id, record::id(complaint) AS complaint, \
     happened_on, direction, channel, text, recorded_by.email AS recorded_by, \
     <string> recorded_at AS recorded_at";

/// The step after this one; none after closed, and none for rejected.
pub fn next_of(state: &str) -> Option<&'static str> {
    match state {
        "new" => Some("in_review"),
        "in_review" => Some("investigating"),
        "investigating" => Some("action"),
        "action" => Some("resolved"),
        "resolved" => Some("closed"),
        _ => None,
    }
}

fn open(state: &str) -> bool {
    !matches!(state, "closed" | "rejected")
}

async fn row(handle: &Handle, id: &str) -> Result<ComplaintRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('complaint', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ComplaintRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("quality.no_such_complaint").on_field("id"))
}

pub async fn get(handle: &Handle, id: &str) -> Result<Complaint> {
    let row = row(handle, id).await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {MESSAGE_FIELDS} FROM complaint_message
             WHERE complaint = type::record('complaint', $id) ORDER BY recorded_at"
        ))
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let messages: Vec<Message> = response.take(0).map_err(AppError::from)?;
    Ok(Complaint {
        open: open(&row.state),
        next_state: next_of(&row.state).map(str::to_string),
        messages,
        row,
    })
}

/// A page of complaints, newest first, by number, customer or title — the
/// ones not yet closed unless asked.
pub async fn list(
    handle: &Handle,
    page: Page,
    filter: StateFilter,
) -> Result<Listing<ComplaintRow>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.state).as_deref() {
        Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
        None => conditions.push("state NOT IN ['closed', 'rejected']"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(customer_name) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "complaint",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ComplaintRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// A complaint received: from a partner, or somebody named, about something.
pub async fn receive(ctx: &Ctx, input: NewComplaint) -> Result<Complaint> {
    let handle = ctx.handle();
    let title =
        tidy(Some(input.title)).ok_or_else(|| AppError::new("field.required").on_field("title"))?;
    let partner = match tidy(input.partner) {
        Some(partner) => Some(
            xlarge_module_partners::published::fiscal_of(handle, &partner)
                .await?
                .ok_or_else(|| {
                    AppError::not_found("quality.no_such_partner").on_field("partner")
                })?,
        ),
        None => None,
    };
    let customer_name = tidy(input.customer_name)
        .or_else(|| partner.as_ref().map(|found| found.name.clone()))
        .ok_or_else(|| AppError::new("field.required").on_field("customerName"))?;
    let received_on = match tidy(input.received_on) {
        Some(day) => a_day(&day, "receivedOn")?,
        None => ctx.today().to_string(),
    };
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    let _one_at_a_time = series::hold(handle).await;
    let take = numbered(handle, &received_on, SERIES, "SK-").await?;
    series::resume(handle, SERIES, &received_on[..4], async {
        handle
            .conn()
            .query("SELECT VALUE number FROM complaint")
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('complaint', $id) SET number = $number,
                 company = type::record('company', $company),
                 partner = IF ($partner ?? NONE) = NONE THEN NONE
                           ELSE type::record('partner', $partner) END,
                 customer_name = $customer_name, title = $title,
                 description = $description ?? NONE, about = $about ?? NONE,
                 received_on = $received_on, created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("partner", partner.map(|found| found.id))
        .bind("customer_name", customer_name)
        .bind("title", title)
        .bind("description", tidy(input.description))
        .bind("about", tidy(input.about))
        .bind("received_on", received_on)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(handle, &id).await
}

pub async fn update(ctx: &Ctx, change: ComplaintChange) -> Result<Complaint> {
    let handle = ctx.handle();
    let found = row(handle, &change.id).await?;
    if found.version != change.version {
        return Err(AppError::conflict("quality.stale").on_field("version"));
    }
    if !open(&found.state) {
        return Err(AppError::new("quality.closed").on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('complaint', $id) SET
                 title = $title ?? title,
                 description = IF $set_description THEN $description ?? NONE ELSE description END,
                 about = IF $set_about THEN $about ?? NONE ELSE about END,
                 answer = IF $set_answer THEN $answer ?? NONE ELSE answer END,
                 version = version + 1
             WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"quality.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("version", change.version)
        .bind("title", tidy(change.title))
        .bind("set_description", change.description.is_some())
        .bind("description", tidy(change.description.flatten()))
        .bind("set_about", change.about.is_some())
        .bind("about", tidy(change.about.flatten()))
        .bind("set_answer", change.answer.is_some())
        .bind("answer", tidy(change.answer.flatten()))
        .run()
        .await?;
    get(handle, &found.id).await
}

/// The next step, from the state the person saw (713, 737).
pub async fn advance(ctx: &Ctx, at: At) -> Result<Complaint> {
    let handle = ctx.handle();
    let found = row(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("quality.stale").on_field("version"));
    }
    let next = next_of(&found.state)
        .ok_or_else(|| AppError::new("quality.cannot_move").on_field("state"))?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('complaint', $id) SET state = $next,
                 closed_at = IF $next = 'closed' THEN time::now() ELSE closed_at END,
                 version = version + 1
             WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"quality.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("next", next.to_string())
        .bind("version", at.version)
        .run()
        .await?;
    get(handle, &found.id).await
}

/// Rejected, with a reason, from any state but closed.
pub async fn reject(ctx: &Ctx, input: Rejecting) -> Result<Complaint> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    if found.version != input.version {
        return Err(AppError::conflict("quality.stale").on_field("version"));
    }
    if !open(&found.state) {
        return Err(AppError::new("quality.closed").on_field("state"));
    }
    let reason = tidy(input.reject_reason)
        .ok_or_else(|| AppError::new("quality.reject_needs_a_reason").on_field("rejectReason"))?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('complaint', $id) SET state = 'rejected',
                 reject_reason = $reason, version = version + 1
             WHERE version = $version{READ_AND} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"quality.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("reason", reason)
        .bind("version", input.version)
        .run()
        .await?;
    get(handle, &found.id).await
}

/// A call, a mail, a letter or a meeting with the customer, written once.
pub async fn log_message(ctx: &Ctx, input: NewMessage) -> Result<Message> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    if !open(&found.state) {
        return Err(AppError::new("quality.closed").on_field("id"));
    }
    let direction = input.direction.trim().to_string();
    if !DIRECTIONS.contains(&direction.as_str()) {
        return Err(AppError::new("quality.no_such_direction").on_field("direction"));
    }
    let channel = input.channel.trim().to_string();
    if !CHANNELS.contains(&channel.as_str()) {
        return Err(AppError::new("quality.no_such_channel").on_field("channel"));
    }
    let text =
        tidy(Some(input.text)).ok_or_else(|| AppError::new("field.required").on_field("text"))?;
    let happened_on = match tidy(input.happened_on) {
        Some(day) => a_day(&day, "happenedOn")?,
        None => ctx.today().to_string(),
    };
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('complaint_message', $id) SET
                 complaint = type::record('complaint', $complaint), happened_on = $happened_on,
                 direction = $direction, channel = $channel, text = $text,
                 recorded_by = type::record('app_user', $by);",
        )
        .bind("id", id.clone())
        .bind("complaint", found.id)
        .bind("happened_on", happened_on)
        .bind("direction", direction)
        .bind("channel", channel)
        .bind("text", text)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {MESSAGE_FIELDS} FROM type::record('complaint_message', $id)"
        ))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let written: Option<Message> = response.take(0).map_err(AppError::from)?;
    written.ok_or_else(|| AppError::internal("quality.message_not_written"))
}
