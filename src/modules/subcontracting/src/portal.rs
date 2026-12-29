//! The subcontractor's own door (spec 178, C27): a link the workshop gives
//! them, the orders sent to them, and what they say came back.
//!
//! A link is one per subcontractor. Its secret is shown once and only the
//! digest is kept; issuing another ends the sessions the first opened, so a
//! link that was forwarded stops working. A portal session is a subject of
//! its own — `subcontractor:<partner>` — and every action here asks for it,
//! so a customer's portal session can never answer for a supplier.

use chrono::Duration;
use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    ForSubcontractor, IssuedLink, Opened, Opening, OrderRow, PortalOrder, RecordingReturn, Returned,
};
use crate::orders::{self, FIELDS};

/// How long a subcontractor's link lives before the workshop issues another.
pub const LINK_DAYS: i64 = 90;

const RETURN_FIELDS: &str = "record::id(order) AS order, qty, lot, note, returned_on, \
     recorded_by, recorded_at, version";

fn subject(partner: &str) -> String {
    format!("subcontractor:{partner}")
}

/// The subcontractor this portal session answers for. Anything else — a
/// person, a customer's portal, an agent — has no supplier here.
fn mine(ctx: &Ctx) -> Result<String> {
    let portal = ctx
        .principal()
        .portal
        .clone()
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))?;
    portal
        .strip_prefix("subcontractor:")
        .map(str::to_string)
        .filter(|partner| !partner.is_empty())
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))
}

async fn fetch(handle: &Handle, id: &str) -> Result<Option<Returned>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {RETURN_FIELDS} FROM type::record('subcontract_return', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// An order sent to this subcontractor, whichever company of the workspace
/// sent it: their own link is what lets them read it.
async fn sent_to(handle: &Handle, subcontractor: &str, id: &str) -> Result<OrderRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('subcontract_order', $id)
             WHERE subcontractor = type::record('subcontractor', $subcontractor)"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("subcontractor", subcontractor.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<OrderRow> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("subcontracting.no_such_order").with("id", id))
}

/// Issue a subcontractor's link, replacing the one before it and ending every
/// session it opened.
pub async fn issue(ctx: &Ctx, input: ForSubcontractor) -> Result<IssuedLink> {
    let subcontractor = orders::subcontractor(ctx.handle(), input.subcontractor.trim()).await?;
    if subcontractor.archived {
        return Err(AppError::new("subcontracting.archived").on_field("subcontractor"));
    }
    let partner = subcontractor.partner.clone();
    identity::end_portal_sessions(ctx.handle(), &subject(&partner)).await?;
    let (secret, kept) = identity::new_link_secret();
    let expires_at = chrono::Utc::now() + Duration::days(LINK_DAYS);
    ctx.handle()
        .guarded(
            "UPSERT type::record('subcontractor_link', $subcontractor) SET
                 subcontractor = type::record('subcontractor', $subcontractor),
                 link_hash = $hash, expires_at = <datetime> $expires,
                 withdrawn_at = NONE,
                 issued_by = type::record('app_user', $me), issued_at = time::now(),
                 version = (version ?? 0) + 1;",
        )
        .bind("subcontractor", &subcontractor.id)
        .bind("hash", kept)
        .bind("expires", expires_at.to_rfc3339())
        .bind("me", ctx.actor())
        .run()
        .await?;
    Ok(IssuedLink {
        subcontractor: subcontractor.id.clone(),
        link: subcontractor.id,
        secret_link: format!("/#subcontractor={secret}"),
        secret,
        expires_at,
    })
}

/// Withdraw a subcontractor's link and end every session it opened.
pub async fn withdraw(ctx: &Ctx, input: ForSubcontractor) -> Result<bool> {
    let subcontractor = orders::subcontractor(ctx.handle(), input.subcontractor.trim()).await?;
    ctx.handle()
        .conn()
        .query(
            "UPDATE type::record('subcontractor_link', $subcontractor)
                 SET withdrawn_at = time::now(), version = version + 1
                 WHERE withdrawn_at = NONE",
        )
        .bind(("subcontractor", subcontractor.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    identity::end_portal_sessions(ctx.handle(), &subject(&subcontractor.partner)).await?;
    Ok(true)
}

/// Open a portal session from a live link. Called at the door, before there is
/// a session.
pub async fn open(handle: &Handle, input: Opening) -> Result<Opened> {
    let secret = input.link.trim().trim_start_matches("/#subcontractor=");
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(subcontractor) AS subcontractor, record::id(id) AS id
             FROM subcontractor_link
             WHERE link_hash = $hash AND withdrawn_at = NONE AND expires_at > time::now()
             LIMIT 1",
        )
        .bind(("hash", identity::digest_of(secret)))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let found = found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("subcontracting.no_such_link"))?;
    let subcontractor = found["subcontractor"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let link = found["id"].as_str().unwrap_or_default().to_string();
    handle
        .conn()
        .query(
            "UPDATE type::record('subcontractor_link', $id)
                 SET last_opened_at = time::now(), version = version + 1",
        )
        .bind(("id", link.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let (token, expires_at) =
        identity::open_portal_session(handle, &subject(&subcontractor)).await?;
    Ok(Opened {
        session: serde_json::json!({ "token": token, "expiresAt": expires_at }),
        link,
        subcontractor,
    })
}

/// The orders sent to this subcontractor by any company, newest first, each with what they
/// said came back.
pub async fn orders_for(ctx: &Ctx, page: Page) -> Result<Listing<PortalOrder>> {
    let partner = mine(ctx)?;
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "subcontract_order",
            fields: orders::FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &["subcontractor = type::record('subcontractor', $subcontractor)"],
        },
        &page,
        vec![("subcontractor", serde_json::Value::String(partner))],
        |row: &OrderRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let mut rows = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        let returned = fetch(ctx.handle(), &row.id).await?;
        rows.push(PortalOrder { row, returned });
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

/// One order sent to this subcontractor. Another's is not found.
pub async fn order_for(ctx: &Ctx, id: &str) -> Result<PortalOrder> {
    let partner = mine(ctx)?;
    let row = sent_to(ctx.handle(), &partner, id).await?;
    let returned = fetch(ctx.handle(), &row.id).await?;
    Ok(PortalOrder { row, returned })
}

/// What the subcontractor says came back: how many, which batch and a note.
/// One row per order; a second answer replaces the first while the order is
/// still at the subcontractor.
pub async fn record_return(ctx: &Ctx, input: RecordingReturn) -> Result<Returned> {
    let partner = mine(ctx)?;
    let row = sent_to(ctx.handle(), &partner, &input.id).await?;
    if row.state != "sent" {
        return Err(AppError::new("subcontracting.return_not_open").on_field("state"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("subcontracting.qty_positive").on_field("qty"));
    }
    let day = ctx.today().date.format("%Y-%m-%d").to_string();
    let by = ctx.principal().user.clone();
    ctx.handle()
        .guarded(
            "LET $had = record::exists(type::record('subcontract_return', $id));
             IF $had {
                 UPDATE type::record('subcontract_return', $id) SET
                     qty = <decimal> $qty, lot = $lot ?? NONE, note = $note ?? NONE,
                     returned_on = $day, recorded_by = $by, version = version + 1;
             } ELSE {
                 CREATE type::record('subcontract_return', $id) SET
                     order = type::record('subcontract_order', $id), qty = <decimal> $qty,
                     lot = $lot ?? NONE, note = $note ?? NONE, returned_on = $day,
                     recorded_by = $by;
             };",
        )
        .bind("id", row.id.clone())
        .bind("qty", input.qty.to_string())
        .bind("lot", tidy(input.lot))
        .bind("note", tidy(input.note))
        .bind("day", day)
        .bind("by", by)
        .run()
        .await?;
    fetch(ctx.handle(), &row.id)
        .await?
        .ok_or_else(|| AppError::internal("subcontracting.return_not_recorded"))
}
