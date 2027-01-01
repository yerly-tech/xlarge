//! An event's tickets (spec 188): the kinds it sells, and who registered for
//! one.
//!
//! The tables are the rule: a price is whole minor units and nought is free, a seat
//! limit is positive, and a sale window ends after it opens. This file makes a
//! ticket type and reads the ones an event has.

use std::collections::HashMap;

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{
    CheckIn, GivenAnswer, NewTicket, NewTicketType, Registering, Registration, TicketType,
};

const TICKET_FIELDS: &str = "record::id(id) AS id, record::id(event) AS event, name, \
     price_kurus, seat_limit, sale_from, sale_until, created_at";

const REGISTRATION_FIELDS: &str = "record::id(id) AS id, record::id(event) AS event, \
     record::id(ticket) AS ticket, name, email, company, price_kurus, state, \
     NONE AS ticket_code, registered_at, confirmed_at, cancelled_at, checked_in_at, payment";

/// One ticket type, by its id.
pub async fn ticket_type(handle: &Handle, id: &str) -> Result<TicketType> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TICKET_FIELDS} FROM type::record('event_ticket_type', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<TicketType> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("company_events.no_such_ticket").with("id", id))
}

/// The ticket types a visitor can take now. The event is still open on the
/// board, and the moment is inside the sale window. An open end of that
/// window stays open.
pub async fn on_sale(handle: &Handle, event: &str) -> Result<Vec<TicketType>> {
    let row = crate::agenda::row(handle, event).await?;
    if !crate::agenda::is_open(&row.state) {
        return Ok(Vec::new());
    }
    let now = handle.now();
    let all = ticket_types(handle, event).await?;
    Ok(all
        .into_iter()
        .filter(|kind| {
            !kind.sale_from.is_some_and(|from| now < from)
                && !kind.sale_until.is_some_and(|until| now > until)
        })
        .collect())
}

/// The ticket types an event sells, the one made first first.
pub async fn ticket_types(handle: &Handle, event: &str) -> Result<Vec<TicketType>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {TICKET_FIELDS} FROM event_ticket_type
             WHERE event = type::record('event', $event) ORDER BY created_at, id"
        ))
        .bind(("event", event.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The organiser's door: the sale window arrives as text in the workspace's
/// zone. A moment that is not one is refused before anything is written.
pub async fn create_for(ctx: &Ctx, input: NewTicket) -> Result<TicketType> {
    let moment =
        |text: &Option<String>, field: &str| -> Result<Option<chrono::DateTime<chrono::Utc>>> {
            let Some(text) = xlarge_platform::wire::tidy(text.clone()) else {
                return Ok(None);
            };
            xlarge_platform::clock::instant(&text, ctx.timezone())
                .map(Some)
                .ok_or_else(|| AppError::new("company_events.bad_moment").on_field(field))
        };
    create_ticket_type(
        ctx,
        &input.event,
        NewTicketType {
            name: input.name,
            price_kurus: input.price_kurus,
            seat_limit: input.seat_limit,
            sale_from: moment(&input.sale_from, "saleFrom")?,
            sale_until: moment(&input.sale_until, "saleUntil")?,
        },
    )
    .await
}

/// The ticket types of an event, for its organiser or a manager.
pub async fn list_for(ctx: &Ctx, event: &str) -> Result<Vec<TicketType>> {
    let was = crate::agenda::row(ctx.handle(), event).await?;
    crate::agenda::may_change(ctx, &was)?;
    ticket_types(ctx.handle(), event).await
}

/// The registrations of an event, the one made first first. The code is read
/// from `event_pass` and put on the row here. The list action strips it
/// before the chain sees the answer.
pub async fn registrations(handle: &Handle, event: &str) -> Result<Vec<Registration>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {REGISTRATION_FIELDS} FROM event_registration
             WHERE event = type::record('event', $event) ORDER BY registered_at, id"
        ))
        .bind(("event", event.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Registration> = found.take(0).map_err(AppError::from)?;
    attach_codes(handle, &mut rows).await?;
    Ok(rows)
}

/// The registrations, once the caller may change the event.
pub async fn registrations_for(ctx: &Ctx, event: &str) -> Result<Vec<Registration>> {
    let was = crate::agenda::row(ctx.handle(), event).await?;
    crate::agenda::may_change(ctx, &was)?;
    registrations(ctx.handle(), event).await
}

/// A kind of ticket for an event: its name, its price in whole minor units (nought
/// is free), how many seats it has and the window it sells in. The event's
/// organiser, or a manager, makes one.
pub async fn create_ticket_type(
    ctx: &Ctx,
    event: &str,
    input: NewTicketType,
) -> Result<TicketType> {
    let handle = ctx.handle();
    let was = crate::agenda::row(handle, event).await?;
    crate::agenda::may_change(ctx, &was)?;
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("company_events.ticket_name_needed").on_field("name"))?;
    if input.price_kurus < 0 {
        return Err(AppError::new("company_events.bad_price").on_field("priceKurus"));
    }
    if input.seat_limit < 1 {
        return Err(AppError::new("company_events.bad_seat_limit").on_field("seatLimit"));
    }
    if let (Some(from), Some(until)) = (input.sale_from, input.sale_until)
        && until <= from
    {
        return Err(AppError::new("company_events.bad_sale_window").on_field("saleUntil"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('event_ticket_type', $id) SET
                 event = type::record('event', $event), name = $name,
                 price_kurus = $price, seat_limit = $seats,
                 sale_from = IF ($from ?? NONE) = NONE THEN NONE ELSE <datetime>$from END,
                 sale_until = IF ($until ?? NONE) = NONE THEN NONE ELSE <datetime>$until END;",
        )
        .bind("id", &id)
        .bind("event", event.to_string())
        .bind("name", name)
        .bind("price", input.price_kurus)
        .bind("seats", input.seat_limit)
        .bind("from", input.sale_from)
        .bind("until", input.sale_until)
        .run()
        .await?;
    ticket_type(handle, &id).await
}

/// One registration, by the code its QR carries. An unknown code is nothing.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<Registration>> {
    let code = code.trim();
    if code.is_empty() {
        return Ok(None);
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(registration) AS registration FROM event_pass
             WHERE code = $code LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<PassId> = found.take(0).map_err(AppError::from)?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    Ok(Some(registration(handle, &row.registration).await?))
}

/// Check a ticket in at the door, once. The organiser of its event, or a
/// manager, scans or types the code. A second scan of one already in answers
/// when that was, and changes nothing. A cancelled ticket, or one still
/// waiting on payment or a seat, is refused.
pub async fn check_in(ctx: &Ctx, code: &str) -> Result<CheckIn> {
    let code = code.trim();
    if code.is_empty() {
        return Err(AppError::not_found("company_events.no_such_ticket_code").on_field("code"));
    }
    let Some(was) = by_code(ctx.handle(), code).await? else {
        return Err(AppError::not_found("company_events.no_such_ticket_code").on_field("code"));
    };
    let event = crate::agenda::row(ctx.handle(), &was.event).await?;
    crate::agenda::may_change(ctx, &event)?;
    match was.state.as_str() {
        "checked_in" => Ok(at_the_door(ctx, &was, true)),
        "refunded" => Err(AppError::new("company_events.ticket_refunded").on_field("code")),
        "cancelled" => Err(AppError::new("company_events.ticket_cancelled").on_field("code")),
        "pending_payment" => Err(AppError::new("company_events.ticket_unpaid").on_field("code")),
        "waiting" => Err(AppError::new("company_events.ticket_not_confirmed").on_field("code")),
        "confirmed" => {
            let now = ctx.now();
            let moved = ctx
                .handle()
                .guarded(
                    "LET $moved = (UPDATE type::record('event_registration', $id) SET
                         state = 'checked_in', checked_in_at = <datetime>$now
                         WHERE state = 'confirmed' RETURN VALUE id);
                     IF array::len($moved) = 0 {
                         THROW '{\"code\":\"company_events.registration_not_now\",\"field\":\"state\"}'
                     };",
                )
                .bind("id", was.id.clone())
                .bind("now", now)
                .run()
                .await;
            if let Err(err) = moved {
                let now = registration(ctx.handle(), &was.id).await?;
                if now.state == "checked_in" {
                    return Ok(at_the_door(ctx, &now, true));
                }
                return Err(err);
            }
            let now = registration(ctx.handle(), &was.id).await?;
            Ok(at_the_door(ctx, &now, false))
        }
        _ => Err(AppError::new("company_events.registration_not_now").on_field("state")),
    }
}

fn at_the_door(ctx: &Ctx, row: &Registration, already: bool) -> CheckIn {
    let at = row
        .checked_in_at
        .or(row.confirmed_at)
        .unwrap_or(row.registered_at);
    CheckIn {
        id: row.id.clone(),
        name: row.name.clone(),
        state: row.state.clone(),
        already,
        checked_in_at: at,
        when: xlarge_platform::clock::stamp(at, ctx.timezone()),
    }
}

/// One registration, by its id.
pub async fn registration(handle: &Handle, id: &str) -> Result<Registration> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {REGISTRATION_FIELDS} FROM type::record('event_registration', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<Registration> = found.take(0).map_err(AppError::from)?;
    let Some(mut one) = one else {
        return Err(AppError::not_found("company_events.no_such_registration").with("id", id));
    };
    attach_codes(handle, std::slice::from_mut(&mut one)).await?;
    Ok(one)
}

fn email_ok(email: &str) -> bool {
    matches!(email.find('@'), Some(at) if at > 0 && at + 1 < email.len())
}

/// A person registers for a ticket type, inside its sale window. A free
/// ticket is confirmed at once; a paid one waits for [`confirm`], the payment
/// confirmation call. When every seat is taken, the person goes on the
/// waiting list and a cancellation moves them in.
///
/// There is no session here: the public page brings a person who is not an
/// account in this workspace.
pub async fn register(handle: &Handle, input: Registering) -> Result<Registration> {
    register_answered(handle, input, &[]).await
}

/// The same registration, with the event's questions answered. An event with
/// no questions takes no answers. Text, one choice and several choices are
/// stored on the registration, once for it or once for each named attendee.
pub async fn register_answered(
    handle: &Handle,
    input: Registering,
    answers: &[GivenAnswer],
) -> Result<Registration> {
    let kind = ticket_type(handle, &input.ticket).await?;
    let now = handle.now();
    if kind.sale_from.is_some_and(|from| now < from) {
        return Err(AppError::new("company_events.sale_not_started").on_field("ticket"));
    }
    if kind.sale_until.is_some_and(|until| now > until) {
        return Err(AppError::new("company_events.sale_ended").on_field("ticket"));
    }
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("company_events.registration_name_needed").on_field("name"))?;
    let email = tidy(Some(input.email))
        .ok_or_else(|| AppError::new("company_events.bad_email").on_field("email"))?;
    if !email_ok(&email) {
        return Err(AppError::new("company_events.bad_email").on_field("email"));
    }
    // A second submit of a paid seat that is still waiting on payment is the
    // same seat. A waiting-list row is not resumed: that person does not hold
    // a seat yet, and a cancelled one may register again.
    if kind.price_kurus > 0
        && let Some(existing) = same_pending(handle, &kind.id, &email).await?
    {
        return Ok(existing);
    }
    let wanted = if kind.price_kurus == 0 {
        "confirmed"
    } else {
        "pending_payment"
    };
    let prepared = crate::questions::prepare(handle, &kind.event, &name, answers).await?;
    let id = ids::new_id();
    // The QR's code: a secret from the platform's source, never an id, because
    // an id runs in sequence inside one millisecond and the next one could be
    // guessed from the last (spec 188).
    let ticket_code = xlarge_platform::identity::new_link_secret().0;
    handle
        .guarded(
            "LET $held = count(SELECT VALUE id FROM event_registration
                 WHERE ticket = type::record('event_ticket_type', $ticket)
                       AND state IN ['pending_payment', 'confirmed', 'checked_in']);
             LET $state = IF $held >= $limit THEN 'waiting' ELSE $wanted END;
             CREATE type::record('event_pass', $id) SET
                 registration = type::record('event_registration', $id),
                 code = $code;
             CREATE type::record('event_registration', $id) SET
                 event = type::record('event', $event),
                 ticket = type::record('event_ticket_type', $ticket),
                 name = $name, email = $email, price_kurus = $price, state = $state,
                 registered_at = <datetime>$now, hold_from = <datetime>$now,
                 confirmed_at = IF $state = 'confirmed' THEN <datetime>$now ELSE NONE END;
             FOR $answer IN $answers {
                 CREATE type::record('event_question_answer', $answer.id) SET
                     event = type::record('event', $event),
                     registration = type::record('event_registration', $id),
                     question = type::record('event_question', $answer.question),
                     attendee = $answer.attendee,
                     text = $answer.text ?? NONE,
                     picked = $answer.picked ?? NONE,
                     picked_many = $answer.picked_many;
             };",
        )
        .bind("id", &id)
        .bind("event", kind.event.clone())
        .bind("ticket", kind.id.clone())
        .bind("name", name)
        .bind("email", email)
        .bind("price", kind.price_kurus)
        .bind("wanted", wanted)
        .bind("code", ticket_code)
        .bind("limit", kind.seat_limit)
        .bind("answers", prepared)
        .bind("now", now)
        .run()
        .await?;
    registration(handle, &id).await
}

/// The payment confirmation call: a paid registration waiting on payment is
/// confirmed. One already confirmed is answered as it is, so a payment
/// provider that calls twice changes nothing.
pub async fn confirm(handle: &Handle, id: &str) -> Result<Registration> {
    let was = registration(handle, id).await?;
    if was.state == "confirmed" && was.price_kurus > 0 {
        return Ok(was);
    }
    if was.state != "pending_payment" {
        return Err(AppError::new("company_events.not_pending_payment").on_field("state"));
    }
    let now = handle.now();
    let write = handle
        .guarded(
            "LET $moved = (UPDATE type::record('event_registration', $id) SET
                 state = 'confirmed', confirmed_at = <datetime>$now
                 WHERE state = 'pending_payment' AND event.state != 'cancelled' RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"company_events.not_pending_payment\",\"field\":\"state\"}'
             };",
        )
        .bind("id", id.to_string())
        .bind("now", now);
    let write = match was.payment.as_deref() {
        Some(payment) => xlarge_module_payment::published::confirm_ticket(handle, write, payment),
        None => write,
    };
    write.run().await?;
    registration(handle, id).await
}

/// The people waiting for a seat on a ticket type, the one who registered
/// first first.
pub async fn waiting(handle: &Handle, ticket: &str) -> Result<Vec<Registration>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {REGISTRATION_FIELDS} FROM event_registration
             WHERE ticket = type::record('event_ticket_type', $ticket) AND state = 'waiting'
             ORDER BY registered_at, id"
        ))
        .bind(("ticket", ticket.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Registration> = found.take(0).map_err(AppError::from)?;
    attach_codes(handle, &mut rows).await?;
    Ok(rows)
}

/// The organiser, or a manager, cancels one registration.
pub async fn cancel_for(ctx: &Ctx, id: &str) -> Result<Registration> {
    let was = registration(ctx.handle(), id).await?;
    let event = crate::agenda::row(ctx.handle(), &was.event).await?;
    crate::agenda::may_change(ctx, &event)?;
    cancel(ctx.handle(), id).await
}

/// A registration cancelled, and the seat it held freed to the first person
/// on the waiting list. One already cancelled is answered as it is. A
/// cancellation of somebody who was waiting frees nothing.
pub async fn cancel(handle: &Handle, id: &str) -> Result<Registration> {
    let was = registration(handle, id).await?;
    if was.state == "cancelled" {
        return Ok(was);
    }
    if was.state != "waiting" && was.state != "pending_payment" && was.state != "confirmed" {
        return Err(AppError::new("company_events.registration_not_now").on_field("state"));
    }
    let now = handle.now();
    handle
        .guarded(
            "UPSERT type::record('event_ticket_key', $ticket) SET at = <datetime>$now;
             LET $freed = (UPDATE type::record('event_registration', $id) SET
                 state = 'cancelled', cancelled_at = <datetime>$now
                 WHERE state IN ['pending_payment', 'confirmed'] RETURN VALUE id);
             IF array::len($freed) > 0 {
                 LET $next = (SELECT VALUE id FROM event_registration
                     WHERE ticket = type::record('event_ticket_type', $ticket)
                           AND state = 'waiting'
                     ORDER BY registered_at, id LIMIT 1);
                 IF array::len($next) > 0 {
                     UPDATE type::record('event_registration', $next[0]) SET
                         state = IF price_kurus = 0 THEN 'confirmed' ELSE 'pending_payment' END,
                         confirmed_at = IF price_kurus = 0 THEN <datetime>$now ELSE confirmed_at END,
                         hold_from = IF price_kurus = 0 THEN hold_from ELSE <datetime>$now END
                     WHERE state = 'waiting';
                 };
             };",
        )
        .bind("id", id.to_string())
        .bind("ticket", was.ticket.clone())
        .bind("now", now)
        .run()
        .await?;
    registration(handle, id).await
}

/// Remember which payment attempt holds this seat. A second note of the same
/// attempt changes nothing. The ticket is not confirmed here.
pub async fn remember_payment(handle: &Handle, id: &str, payment: &str) -> Result<Registration> {
    let payment = payment.trim();
    if payment.is_empty() {
        return Err(AppError::new("company_events.no_such_registration").on_field("payment"));
    }
    let now = handle.now();
    handle
        .guarded(
            "LET $row = (SELECT payment FROM ONLY type::record('event_registration', $id));
             IF $row IS NOT NONE {
                 UPDATE type::record('event_registration', $id) SET
                     payment = $payment,
                     hold_from = IF $row.payment = NONE THEN <datetime>$now ELSE hold_from END
                 WHERE payment = NONE OR payment = $payment;
             };",
        )
        .bind("id", id.to_string())
        .bind("payment", payment.to_string())
        .bind("now", now)
        .run()
        .await?;
    registration(handle, id).await
}

/// Paid registrations still waiting, whose hold started before `before`.
/// `registered_at` stays the moment they first asked, including a person who
/// waited on the list. The hold that has run out is cancelled by the caller,
/// which frees the seat.
pub async fn pending_before(
    handle: &Handle,
    before: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<Registration>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {REGISTRATION_FIELDS} FROM event_registration
             WHERE state = 'pending_payment' AND (hold_from ?? registered_at) < $before
             ORDER BY registered_at, id"
        ))
        .bind(("before", before))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Registration> = found.take(0).map_err(AppError::from)?;
    attach_codes(handle, &mut rows).await?;
    Ok(rows)
}

/// The code on each registration, read from `event_pass`. An id with no pass
/// is absent. The registration table does not carry the code.
pub(crate) async fn codes_of(handle: &Handle, ids: &[String]) -> Result<HashMap<String, String>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(registration) AS registration, code FROM event_pass
             WHERE record::id(registration) IN $ids",
        )
        .bind(("ids", ids.to_vec()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<PassCode> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.registration, row.code))
        .collect())
}

async fn attach_codes(handle: &Handle, rows: &mut [Registration]) -> Result<()> {
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let codes = codes_of(handle, &ids).await?;
    for row in rows {
        row.ticket_code = codes.get(&row.id).cloned();
    }
    Ok(())
}

async fn same_pending(handle: &Handle, ticket: &str, email: &str) -> Result<Option<Registration>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {REGISTRATION_FIELDS} FROM event_registration
             WHERE ticket = type::record('event_ticket_type', $ticket)
                   AND email = $email AND state = 'pending_payment'
             ORDER BY registered_at, id LIMIT 1"
        ))
        .bind(("ticket", ticket.to_string()))
        .bind(("email", email.to_string()))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Registration> = found.take(0).map_err(AppError::from)?;
    attach_codes(handle, &mut rows).await?;
    Ok(rows.into_iter().next())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PassId {
    registration: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PassCode {
    registration: String,
    code: String,
}
