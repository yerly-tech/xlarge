//! One booth, booked by one exhibitor (spec 190).
//!
//! A booth type says the price and how many there are. Each booth is its own
//! record: a name, that type, and free, reserved or booked. A free price is
//! booked at once. A paid one is reserved and paid through the payment engine
//! (spec 185). Demo is collected in this request. A
//! card payment holds the booth for about fifteen minutes. A failed attempt
//! frees the booth. Two active bookings cannot hold one booth:
//! the hold key serializes them and the table refuses the second.

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{BookAsk, BoothBooking, BoothSpot, BoothType, NewBoothSpot};

const SPOT_FIELDS: &str = "record::id(id) AS id, record::id(event) AS event, \
     record::id(booth_type) AS booth_type, name, price_kurus, state, created_at";

const BOOKING_FIELDS: &str = "record::id(id) AS id, record::id(event) AS event, \
     record::id(booth) AS booth, name, email, price_kurus, state, payment, \
     NONE AS page_url";

/// The booths of an event, the one added first first.
pub async fn spots(handle: &Handle, event: &str) -> Result<Vec<BoothSpot>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {SPOT_FIELDS} FROM event_booth
             WHERE event = type::record('event', $event) ORDER BY created_at, id"
        ))
        .bind(("event", event.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Put one named booth of a type on the floor, while the event is open.
/// The organiser, or a manager. The type's count is how many it may have.
pub async fn add_spot(ctx: &Ctx, input: NewBoothSpot) -> Result<BoothSpot> {
    let event = open(ctx, &input.id).await?;
    let kind = booth_type(ctx.handle(), &input.booth_type).await?;
    if kind.event != event.id {
        return Err(AppError::new("company_events.booth_not_on_event").on_field("boothType"));
    }
    let name = tidy(Some(input.name))
        .ok_or_else(|| AppError::new("company_events.booth_name_needed").on_field("name"))?;
    if name.chars().count() > 120 {
        return Err(AppError::new("company_events.booth_name_long").on_field("name"));
    }
    let already = spots(ctx.handle(), &event.id).await?;
    if already.iter().any(|spot| spot.name == name) {
        return Err(AppError::new("company_events.booth_name_taken").on_field("name"));
    }
    let of_type = already
        .iter()
        .filter(|spot| spot.booth_type == kind.id)
        .count();
    if of_type >= usize::try_from(kind.count).unwrap_or(0) {
        return Err(AppError::new("company_events.booths_of_type_full").on_field("boothType"));
    }
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('event_booth', $id) SET
                 event = type::record('event', $event),
                 booth_type = type::record('event_booth_type', $kind),
                 name = $name,
                 price_kurus = type::record('event_booth_type', $kind).price_kurus,
                 state = 'free';",
        )
        .bind("id", &id)
        .bind("event", event.id)
        .bind("kind", kind.id)
        .bind("name", name)
        .run()
        .await?;
    one(ctx.handle(), &id).await
}

/// Book a free booth. A free price is booked at once. A paid one is reserved
/// and taken through the payment engine.
pub async fn book(ctx: &Ctx, booth: &str, ask: BookAsk) -> Result<BoothBooking> {
    let spot = one(ctx.handle(), booth).await?;
    if spot.price_kurus > 0 {
        if !ctx.workspace_has("payment") || ask.provider.trim().eq_ignore_ascii_case("transfer") {
            return Err(AppError::new("company_events.booths.no_payment").on_field("provider"));
        }
        xlarge_module_payment::published::ask_before_the_money(ctx, "event_booth")?;
    }
    let made = claim(ctx.handle(), booth, &ask.name, &ask.email).await?;
    if made.price_kurus == 0 {
        return Ok(made);
    }
    settle(ctx, made, &ask).await
}

/// The database booking, with no payment. Two at once cannot both hold the
/// booth: the hold key is written first, and the table counts the active
/// bookings.
pub async fn claim(handle: &Handle, booth: &str, name: &str, email: &str) -> Result<BoothBooking> {
    let spot = one(handle, booth).await?;
    let id = ids::new_id();
    reserve(handle, spot, name, email, &id, None)
        .await?
        .run()
        .await?;
    booking(handle, &id).await
}

async fn reserve<'a>(
    handle: &'a Handle,
    spot: BoothSpot,
    name: &str,
    email: &str,
    id: &str,
    payment: Option<&str>,
) -> Result<xlarge_platform::db::Guarded<'a>> {
    let event = crate::agenda::row(handle, &spot.event).await?;
    if !crate::agenda::is_open(&event.state) {
        return Err(AppError::new("company_events.while_planned").on_field("booth"));
    }
    if spot.state != "free" {
        return Err(AppError::new("company_events.booth_held").on_field("booth"));
    }
    let name = tidy(Some(name.to_string()))
        .ok_or_else(|| AppError::new("company_events.registration_name_needed").on_field("name"))?;
    let email = tidy(Some(email.to_string()))
        .ok_or_else(|| AppError::new("company_events.bad_email").on_field("email"))?;
    if !email_ok(&email) {
        return Err(AppError::new("company_events.bad_email").on_field("email"));
    }
    let next = if spot.price_kurus == 0 {
        "booked"
    } else {
        "reserved"
    };
    let booking_state = if spot.price_kurus == 0 {
        "booked"
    } else {
        "pending_payment"
    };
    let now = handle.now();
    Ok(handle
        .guarded(
            "UPSERT type::record('event_booth_hold', $booth) SET at = <datetime>$now;
             LET $moved = (UPDATE type::record('event_booth', $booth) SET state = $next
                 WHERE state = 'free' RETURN VALUE id);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"company_events.booth_held\",\"field\":\"booth\"}'
             };
             CREATE type::record('event_booth_booking', $booking_id) SET payment=$booking_payment ?? NONE,
                 event = type::record('event', $event),
                 booth = type::record('event_booth', $booth),
                 name = $name, email = $email, price_kurus = $price, state = $booking,
                 booked_at = <datetime>$now;",
        )
        .bind("booking_id", id)
        .bind("booking_payment", payment)
        .bind("booth", spot.id)
        .bind("event", spot.event)
        .bind("name", name)
        .bind("email", email)
        .bind("price", spot.price_kurus)
        .bind("next", next)
        .bind("booking", booking_state)
        .bind("now", now))
}

async fn settle(ctx: &Ctx, made: BoothBooking, ask: &BookAsk) -> Result<BoothBooking> {
    let provider = ask.provider.trim();
    if provider.is_empty() {
        release(ctx.handle(), &made.id).await?;
        return Err(AppError::new("company_events.booths.provider_needed").on_field("provider"));
    }
    let currency = currency_of(ctx).await?;
    let result = xlarge_module_payment::published::begin(
        ctx,
        provider,
        "event_booth",
        &made.id,
        made.price_kurus,
        &currency,
    )
    .await;
    let attempt = match result {
        Ok(attempt) => attempt,
        Err(err) => {
            if err.code != "db.outcome_unknown" {
                release(ctx.handle(), &made.id).await?;
            }
            return Err(err);
        }
    };
    remember(ctx.handle(), &made.id, &attempt.id).await?;
    let mut page_url = None;
    if attempt.provider == "demo" && attempt.state == "pending" {
        xlarge_module_payment::published::collect(ctx, &attempt.id).await?;
    } else if attempt.provider == "iyzico" && attempt.state == "pending" {
        let callback = ask.callback.as_deref().unwrap_or("").trim();
        let Some(payer) = ask.payer.clone() else {
            release(ctx.handle(), &made.id).await?;
            return Err(AppError::new("company_events.booths.payer_needed").on_field("payer"));
        };
        if callback.is_empty() {
            release(ctx.handle(), &made.id).await?;
            return Err(AppError::new("company_events.booths.payer_needed").on_field("callback"));
        }
        match xlarge_module_payment::published::checkout(ctx, &attempt.id, payer, callback).await {
            Ok(page) => page_url = Some(page.url),
            Err(err) => {
                release(ctx.handle(), &made.id).await?;
                return Err(err);
            }
        }
    }
    let opened = xlarge_module_payment::published::opened(ctx, &attempt.id).await?;
    let mut row = if opened.can_finish {
        confirm_paid(ctx.handle(), &made.id).await?
    } else if opened.state == "failed" {
        release(ctx.handle(), &made.id).await?;
        return Err(AppError::new("company_events.booths.payment_failed").on_field("provider"));
    } else {
        booking(ctx.handle(), &made.id).await?
    };
    row.page_url = page_url;
    Ok(row)
}

pub(crate) async fn check_event(handle: &Handle, id: &str) -> Result<()> {
    let booking = booking(handle, id).await?;
    if crate::agenda::row(handle, &booking.event).await?.state == "cancelled" {
        return Err(AppError::new("company_events.booths.cancelled"));
    }
    Ok(())
}

/// A paid booking whose payment is done becomes booked, and the booth with it.
/// One already booked is answered as it is.
pub async fn confirm_paid(handle: &Handle, id: &str) -> Result<BoothBooking> {
    let was = booking(handle, id).await?;
    if was.state == "booked" {
        return Ok(was);
    }
    // A released booking is final. A late transfer can take a new booking
    // only through the same free-booth check as any other exhibitor.
    let replacement;
    let (booking_id, write) = match was.state.as_str() {
        "pending_payment" => (id, handle.guarded("")),
        "cancelled" if was.payment.is_some() => {
            replacement = ids::new_id();
            let spot = one(handle, &was.booth).await?;
            let write = reserve(
                handle,
                spot,
                &was.name,
                &was.email,
                &replacement,
                was.payment.as_deref(),
            )
            .await?;
            (replacement.as_str(), write)
        }
        _ => return Err(AppError::new("company_events.booth_not_now").on_field("state")),
    };
    let write = write.and(
            r#"LET $booked = (UPDATE type::record('event_booth_booking', $confirmed) SET state = 'booked'
                 WHERE state = 'pending_payment' RETURN VALUE id);
             LET $spot = (UPDATE type::record('event_booth', $spot_id) SET state = 'booked'
                 WHERE state = 'reserved' RETURN VALUE id);
             IF array::len($booked) = 0 OR array::len($spot) = 0 {
                 THROW '{"code":"company_events.booth_not_now","field":"state"}'
             }"#,
        )
        .bind("confirmed", booking_id)
        .bind("spot_id", was.booth);
    let write = match was.payment.as_deref() {
        Some(payment) => {
            xlarge_module_payment::published::confirm_booth(handle, write, payment, id, booking_id)
        }
        None => write,
    };
    if let Err(err) = write.run().await {
        // The same payment can be told twice at once: the other one booked it.
        let now = booking(handle, id).await?;
        return if now.state == "booked" {
            Ok(now)
        } else {
            Err(err)
        };
    }
    booking(handle, booking_id).await
}

async fn release(handle: &Handle, id: &str) -> Result<BoothBooking> {
    let was = booking(handle, id).await?;
    release_with(handle, id, was.payment.as_deref()).await
}

async fn release_with(handle: &Handle, id: &str, expected: Option<&str>) -> Result<BoothBooking> {
    let was = booking(handle, id).await?;
    if was.state != "pending_payment" || was.payment.as_deref() != expected {
        return Ok(was);
    }
    let write = handle
        .guarded(
            "LET $released = (UPDATE type::record('event_booth_booking', $id) SET state = 'cancelled'
                 WHERE state = 'pending_payment' AND payment = ($expected ?? NONE) RETURN VALUE id);
             IF array::len($released) > 0 {
                 UPDATE type::record('event_booth', $booth) SET state = 'free' WHERE state = 'reserved';
             };",
        )
        .bind("id", id.to_string())
        .bind("booth", was.booth)
        .bind("expected", expected);
    write.run().await?;
    booking(handle, id).await
}

async fn remember(handle: &Handle, id: &str, payment: &str) -> Result<()> {
    handle
        .guarded(
            "UPDATE type::record('event_booth_booking', $id) SET payment = $payment
                 WHERE payment = NONE OR payment = $payment;",
        )
        .bind("id", id.to_string())
        .bind("payment", payment.to_string())
        .run()
        .await?;
    Ok(())
}

/// The public list for one event. A cancelled event is nothing.
pub async fn listed(ctx: &Ctx, event: &str) -> Result<Option<BoothList>> {
    let handle = ctx.handle();
    let row = match crate::agenda::row(handle, event).await {
        Ok(row) => row,
        Err(err) if err.code == "company_events.no_such_event" => return Ok(None),
        Err(err) => return Err(err),
    };
    if row.state == "cancelled" {
        return Ok(None);
    }
    let spots = spots(handle, &row.id).await?;
    let providers = if let Some(spot) = spots.iter().find(|s| s.price_kurus > 0) {
        xlarge_module_payment::published::booth_methods(
            ctx,
            &currency_of(ctx).await?,
            spot.price_kurus,
        )
        .await?
    } else {
        vec![]
    };
    Ok(Some(BoothList {
        id: row.id.clone(),
        title: row.title,
        open: crate::agenda::is_open(&row.state),
        providers,
        spots,
        page_url: None,
    }))
}

/// Pending bookings whose hold started before `cutoff`. A payment that is
/// already done confirms the booth. Releasing a hold leaves its payment
/// available for a late confirmation.
pub async fn release_before(ctx: &Ctx, cutoff: chrono::DateTime<chrono::Utc>) -> Result<i64> {
    let payments = ctx.workspace_keeps_records("payment").await?;
    let live = ctx.workspace_has("payment");
    let due = due_bookings(ctx.handle(), cutoff).await?;
    let mut freed = 0i64;
    let mut refused = None;
    for row in due {
        let release = async {
            // A missing payment record cannot establish that a hold is safe to free.
            if row.payment.is_some() && !payments {
                return Ok(false);
            }
            if let Some(payment) = row.payment.as_deref() {
                let opened = xlarge_module_payment::published::opened(ctx, payment).await?;
                // While Payment is off, an outstanding charge can still settle.
                if opened.state == "pending" && !live && opened.provider != "transfer" {
                    return Ok(false);
                }
                if opened.can_finish {
                    confirm_paid(ctx.handle(), &row.id).await?;
                    return Ok(false);
                }
            }
            Ok(release_with(ctx.handle(), &row.id, row.payment.as_deref())
                .await?
                .state
                == "cancelled")
        }
        .await;
        match release {
            Ok(true) => freed += 1,
            Ok(false) => {}
            Err(err) => refused = refused.or(Some(err)),
        }
    }
    refused.map_or(Ok(freed), Err)
}

/// The same pass, for a hold older than fifteen minutes.
pub async fn release_abandoned(ctx: &Ctx) -> Result<i64> {
    release_before(ctx, ctx.now() - chrono::Duration::minutes(15)).await
}

/// What the public page shows.
#[derive(Debug, Clone)]
pub struct BoothList {
    pub id: String,
    pub title: String,
    pub open: bool,
    pub providers: Vec<&'static str>,
    pub spots: Vec<BoothSpot>,
    /// A card page from the booking just made. None on a plain list.
    pub page_url: Option<String>,
}

/// The booth page. `notice` is an error code or a result code, drawn as words.
pub fn list_html(language: &str, page: &BoothList, notice: Option<&str>) -> String {
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    let title = escape(&page.title);
    let heading = escape(&word(language, "company_events.booths.title"));
    let mut body = format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{heading}</h1><p>{title}</p>"
    );
    if let Some(code) = notice {
        let text = escape(&word(language, code));
        body.push_str(&format!("<p>{text}</p>"));
    }
    if let Some(url) = page.page_url.as_deref() {
        let href = escape(url);
        let pay = escape(&word(language, "company_events.booths.pay"));
        body.push_str(&format!("<p><a href=\"{href}\">{pay}</a></p>"));
    }
    body.push_str("<ul>");
    for spot in &page.spots {
        let name = escape(&spot.name);
        let state = escape(&word(
            language,
            match spot.state.as_str() {
                "reserved" => "company_events.booths.reserved",
                "booked" => "company_events.booths.booked",
                _ => "company_events.booths.free",
            },
        ));
        body.push_str(&format!("<li><span>{name}</span> <span>{state}</span>"));
        if page.open && spot.state == "free" {
            if spot.price_kurus > 0 && page.providers.is_empty() {
                body.push_str(&escape(&word(language, "company_events.booths.no_payment")));
            } else {
                body.push_str(&form(language, page, spot));
            }
        }
        body.push_str("</li>");
    }
    body.push_str("</ul></body></html>");
    body
}

fn payer_fields(language: &str) -> String {
    let field = |key: &str, name: &str| {
        let label = escape(&word(language, key));
        format!("<label>{label} <input name=\"{name}\"></label> ")
    };
    format!(
        "{}{}{}{}{}{}{}{}{}{}",
        field("company_events.booths.payer_name", "payer_name"),
        field("company_events.booths.payer_surname", "payer_surname"),
        field("company_events.booths.payer_id", "payer_id"),
        field("company_events.booths.payer_email", "payer_email"),
        field("company_events.booths.identity", "identity_number"),
        field("company_events.booths.payer_address", "payer_address"),
        field("company_events.booths.payer_city", "payer_city"),
        field("company_events.booths.payer_country", "payer_country"),
        field("company_events.booths.payer_zip", "payer_zip"),
        field("company_events.booths.payer_ip", "payer_ip"),
    )
}

fn form(language: &str, page: &BoothList, spot: &BoothSpot) -> String {
    let action = escape(&format!("/events/{}/booths", page.id));
    let booth = escape(&spot.id);
    let name = escape(&word(language, "company_events.booths.name"));
    let email = escape(&word(language, "company_events.booths.email"));
    let book = escape(&word(language, "company_events.booths.book"));
    let mut form = format!(
        "<form method=\"post\" action=\"{action}\"><input type=\"hidden\" name=\"booth\" value=\"{booth}\"><label>{name} <input name=\"name\"></label> <label>{email} <input name=\"email\"></label> "
    );
    if spot.price_kurus > 0 {
        let provider = escape(&word(language, "company_events.booths.provider"));
        form.push_str(&format!(r#"<label>{provider} <select name="provider">"#));
        for kind in &page.providers {
            let label = if *kind == "demo" { "Demo" } else { "iyzico" };
            form.push_str(&format!(r#"<option value="{kind}">{label}</option>"#));
        }
        form.push_str("</select></label> ");
        if page.providers.contains(&"iyzico") {
            form.push_str(&payer_fields(language));
        }
    }
    form.push_str(&format!("<button type=\"submit\">{book}</button></form>"));
    form
}

fn word(language: &str, code: &str) -> String {
    xlarge_platform::i18n::say_from(crate::dictionary, language, code, &[])
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn open(ctx: &Ctx, event: &str) -> Result<crate::model::EventRow> {
    let was = crate::agenda::row(ctx.handle(), event).await?;
    crate::agenda::may_change(ctx, &was)?;
    if !crate::agenda::is_open(&was.state) {
        return Err(AppError::new("company_events.while_planned").on_field("id"));
    }
    Ok(was)
}

async fn booth_type(handle: &Handle, id: &str) -> Result<BoothType> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(event) AS event, name, price_kurus, count, created_at
             FROM type::record('event_booth_type', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<BoothType> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("company_events.no_such_booth").with("id", id))
}

async fn one(handle: &Handle, id: &str) -> Result<BoothSpot> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {SPOT_FIELDS} FROM type::record('event_booth', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<BoothSpot> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("company_events.no_such_booth_spot").with("id", id))
}

async fn booking(handle: &Handle, id: &str) -> Result<BoothBooking> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {BOOKING_FIELDS} FROM type::record('event_booth_booking', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<BoothBooking> = found.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("company_events.no_such_booth_booking").with("id", id))
}

async fn currency_of(ctx: &Ctx) -> Result<String> {
    let tenant = xlarge_platform::tenant::get_by_handle(ctx).await?;
    let currency = tenant.base_currency.trim().to_ascii_uppercase();
    if currency.len() != 3 {
        return Err(AppError::new("company_events.booths.no_payment").on_field("currency"));
    }
    Ok(currency)
}

fn email_ok(email: &str) -> bool {
    matches!(email.find('@'), Some(at) if at > 0 && at + 1 < email.len())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct DueBooking {
    id: String,
    payment: Option<String>,
}

async fn due_bookings(
    handle: &Handle,
    before: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<DueBooking>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, payment, booked_at FROM event_booth_booking
             WHERE state = 'pending_payment' AND booked_at < $before
             ORDER BY booked_at, id",
        )
        .bind(("before", before))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}
