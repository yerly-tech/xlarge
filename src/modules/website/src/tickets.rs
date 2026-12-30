//! An event's public page (spec 188). The visitor sees the tickets on sale
//! and registers with a name and an e-mail. A free ticket is confirmed by
//! the registration itself. A paid ticket opens one attempt on the payment
//! engine (spec 185) and is confirmed only when that attempt is done: Demo
//! is collected in the request that opened it, and iyzico only by its signed
//! notice. Coming back to the page confirms nothing. A failed or abandoned
//! attempt frees the seat after [`HOLD`].
//!
//! Nothing on this page is a withdrawal, a distance-sales contract or a
//! preliminary information form. The lawyer has not answered that question.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::draw::{self, AgendaLine, BoothLine, EventOffer, EventTickets, SponsorLine};
use crate::tender::Tender;

/// How long a paid seat stays held while the payment is not done.
pub const HOLD: chrono::TimeDelta = chrono::TimeDelta::minutes(15);

/// One session on the public agenda, still in UTC until the page is drawn
/// in the workspace's zone.
#[derive(Debug, Clone)]
pub struct Agenda {
    pub id: String,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub ends_at: chrono::DateTime<chrono::Utc>,
    pub room: Option<String>,
    pub speakers: Vec<String>,
    pub cards: Vec<xlarge_module_company_events::published::Speaker>,
    pub tags: Vec<String>,
    pub quiz: Option<String>,
    /// The published course's questions, without the answers. Empty until the
    /// session has ended and the port has a sheet.
    pub questions: Vec<draw::AgendaQuestion>,
    /// How many people are counted, once the quiz is open.
    pub attendance: i64,
    pub live: Option<String>,
}

/// What the page shows. Prices stay whole minor units. `zone` is where the agenda's
/// times are printed; a load leaves it `UTC` until the site names the workspace.
#[derive(Debug)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub place: Option<String>,
    pub offers: Vec<EventOffer>,
    pub can_pay: bool,
    pub agenda: Vec<Agenda>,
    pub sponsors: Vec<xlarge_module_company_events::published::Sponsor>,
    pub booths: Vec<xlarge_module_company_events::published::BoothType>,
    pub zone: String,
    /// How many places the prices' currency has. Two until the host says, as
    /// it says the zone.
    pub places: u32,
    /// The instant this page was loaded, from the clock the database was
    /// given. The drawn page reads this for live now and quiz open, so a
    /// test fixes them with the same clock as the load.
    pub now: chrono::DateTime<chrono::Utc>,
}

/// What the visitor sent.
pub struct SignUp {
    pub ticket: String,
    pub name: String,
    pub email: String,
}

/// How a paid ticket is taken. Demo needs no payer. iyzico does, and its
/// callback is this event's page, which does not confirm the ticket.
pub struct PayAsk {
    pub provider: String,
    pub payer: Option<xlarge_module_payment::published::Payer>,
    pub callback: Option<String>,
}

/// A registration that took. `ticket_href` is set only once the place is
/// confirmed, and it is the ticket page addressed by the code. `page_url`
/// is the provider's page, when the attempt is still open there.
#[derive(Debug)]
pub struct Outcome {
    pub waiting: bool,
    pub pending: bool,
    pub ticket_href: Option<String>,
    pub page_url: Option<String>,
}

/// The event, when a visitor may see it. A missing or cancelled event is
/// nothing, so the site answers 404. A done event is still its page, with
/// no tickets on sale.
pub async fn load(ctx: &Ctx, event: &str) -> Result<Option<Page>> {
    if !ctx.workspace_has("company_events") {
        return Ok(None);
    }
    let handle = ctx.handle();
    let row = match xlarge_module_company_events::published::event(handle, event).await {
        Ok(row) => row,
        Err(err) if err.code == "company_events.no_such_event" => return Ok(None),
        Err(err) => return Err(err),
    };
    if row.state == "cancelled" {
        return Ok(None);
    }
    let offers = xlarge_module_company_events::published::on_sale(handle, event).await?;
    let sessions = xlarge_module_company_events::published::sessions(handle, event).await?;
    let sponsors = xlarge_module_company_events::published::sponsors(handle, event).await?;
    let booths = xlarge_module_company_events::published::booths(handle, event).await?;
    let now = handle.now();
    let mut agenda = Vec::with_capacity(sessions.len());
    for session in sessions {
        let mut questions = Vec::new();
        let mut attendance = 0;
        if now >= session.ends_at
            && let Some(code) = session.quiz.as_deref()
            && let Some(sheet) = xlarge_module_company_events::published::sheet(ctx, code).await?
        {
            attendance =
                xlarge_module_company_events::published::attendance_of(handle, &session.id).await?;
            questions = sheet
                .questions
                .into_iter()
                .map(|ask| draw::AgendaQuestion {
                    prompt: ask.prompt,
                    choices: ask.choices,
                })
                .collect();
        }
        agenda.push(Agenda {
            id: session.id,
            title: session.title,
            starts_at: session.starts_at,
            ends_at: session.ends_at,
            room: session.room,
            speakers: session.speakers,
            cards: session.cards,
            tags: session.tags,
            quiz: session.quiz,
            questions,
            attendance,
            live: session.live,
        });
    }
    Ok(Some(Page {
        id: row.id,
        title: row.title,
        place: row.place,
        can_pay: ctx.workspace_has("payment"),
        offers: offers
            .into_iter()
            .map(|kind| EventOffer {
                id: kind.id,
                name: kind.name,
                price_kurus: kind.price_kurus,
            })
            .collect(),
        agenda,
        sponsors,
        booths,
        zone: "UTC".into(),
        places: 2,
        now,
    }))
}

/// Count the visitor at a session's quiz. The form posts `quizSession`, so
/// this is not a ticket registration. The quiz is read through the port.
pub async fn count_in(
    ctx: &Ctx,
    event: &str,
    session: &str,
    name: &str,
    email: &str,
) -> Result<()> {
    if !ctx.workspace_has("company_events") {
        return Err(AppError::not_found("website.event.closed"));
    }
    xlarge_module_company_events::published::attend_wired(
        ctx,
        event,
        session,
        name,
        email,
        ctx.now(),
    )
    .await?;
    Ok(())
}

/// Register the visitor for one ticket on sale. A free ticket comes back
/// confirmed. A paid ticket is refused here, so a caller that has not opened
/// a payment cannot confirm one, and no seat is held.
pub async fn sign_up(ctx: &Ctx, event: &str, input: SignUp) -> Result<Outcome> {
    let Some(page) = load(ctx, event).await? else {
        return Err(AppError::not_found("website.event.closed"));
    };
    let Some(offer) = page.offers.iter().find(|offer| offer.id == input.ticket) else {
        return Err(AppError::new("website.event.not_on_sale").on_field("ticket"));
    };
    if offer.price_kurus > 0 {
        return Err(AppError::new("website.event.not_free").on_field("ticket"));
    }
    let row = register(ctx.handle(), input).await?;
    Ok(outcome_of(&row, None))
}

/// The form. A free ticket is confirmed at once. A paid one starts a payment
/// and is confirmed only when that payment is done.
pub async fn submit(ctx: &Ctx, event: &str, input: SignUp, ask: PayAsk) -> Result<Outcome> {
    let Some(page) = load(ctx, event).await? else {
        return Err(AppError::not_found("website.event.closed"));
    };
    let Some(offer) = page.offers.iter().find(|offer| offer.id == input.ticket) else {
        return Err(AppError::new("website.event.not_on_sale").on_field("ticket"));
    };
    if offer.price_kurus == 0 {
        let row = register(ctx.handle(), input).await?;
        return Ok(outcome_of(&row, None));
    }
    pay(ctx, offer.price_kurus, input, ask).await
}

/// A visitor coming back to the page. This reads the registration and
/// confirms nothing: the seat moves when the engine says the payment is
/// done, or when the hold times out.
pub async fn returned(
    handle: &Handle,
    id: &str,
) -> Result<xlarge_module_company_events::published::Registration> {
    xlarge_module_company_events::published::registration(handle, id).await
}

/// A signed iyzico notice. An event payment that is done confirms that
/// registration. Any other notice, including one for a cart, changes no ticket.
pub async fn noted(
    ctx: &Ctx,
    notice: xlarge_module_payment::published::NoticeIn,
) -> Result<Option<String>> {
    let attempt = xlarge_module_payment::published::webhook(ctx, notice).await?;
    let opened = xlarge_module_payment::published::opened(ctx, &attempt.id).await?;
    if opened.document_kind != "event" || !opened.can_finish {
        return Ok(None);
    }
    let row =
        xlarge_module_company_events::published::confirm(ctx.handle(), &opened.document_id).await?;
    Ok(row.ticket_code)
}

/// Free seats whose payment was not finished within [`HOLD`]. A payment that
/// is already done confirms the ticket instead. Returns how many seats were
/// freed.
pub async fn release_seats(ctx: &Ctx) -> Result<i64> {
    release_before(ctx, ctx.now() - HOLD).await
}

/// The same pass, for registrations made before `cutoff`. The job uses
/// [`release_seats`]; a test passes its own cutoff so it does not wait.
pub async fn release_before(ctx: &Ctx, cutoff: chrono::DateTime<chrono::Utc>) -> Result<i64> {
    if !ctx.workspace_keeps_records("company_events").await? {
        return Ok(0);
    }
    let payments = ctx.workspace_keeps_records("payment").await?;
    let live = ctx.workspace_has("payment");
    let due = xlarge_module_company_events::published::pending_before(ctx.handle(), cutoff).await?;
    let mut freed = 0;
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
                if opened.state == "pending" && !live {
                    return Ok(false);
                }
                if opened.can_finish {
                    xlarge_module_company_events::published::confirm(ctx.handle(), &row.id).await?;
                    return Ok(false);
                }
            }
            xlarge_module_company_events::published::cancel(ctx.handle(), &row.id).await?;
            Ok(true)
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

async fn pay(ctx: &Ctx, price_kurus: i64, input: SignUp, ask: PayAsk) -> Result<Outcome> {
    if !ctx.workspace_has("payment") {
        return Err(AppError::new("website.event.no_payment"));
    }
    let provider = ask.provider.trim();
    if provider.is_empty() {
        return Err(AppError::new("website.event.not_free").on_field("provider"));
    }
    // The seat is held before its payment is opened: asked before both.
    xlarge_module_payment::published::ask_before_the_money(ctx, "event")?;
    let row = register(ctx.handle(), input).await?;
    let currency = currency_of(ctx).await?;
    let attempt = xlarge_module_payment::published::begin(
        ctx,
        provider,
        "event",
        &row.id,
        price_kurus,
        &currency,
    )
    .await?;
    xlarge_module_company_events::published::remember_payment(ctx.handle(), &row.id, &attempt.id)
        .await?;
    let mut page_url = None;
    if attempt.provider == "demo" && attempt.state == "pending" {
        // The engine's answer, in the request that opened the attempt. The
        // visitor coming back to the page does not reach this.
        xlarge_module_payment::published::collect(ctx, &attempt.id).await?;
    } else if attempt.provider == "iyzico"
        && attempt.state == "pending"
        && let (Some(payer), Some(callback)) = (ask.payer, ask.callback.as_deref())
        && !callback.trim().is_empty()
    {
        let started =
            xlarge_module_payment::published::checkout(ctx, &attempt.id, payer, callback).await?;
        page_url = Some(started.url);
    }
    let opened = xlarge_module_payment::published::opened(ctx, &attempt.id).await?;
    let row = if opened.can_finish {
        xlarge_module_company_events::published::confirm(ctx.handle(), &row.id).await?
    } else {
        row
    };
    Ok(outcome_of(&row, page_url))
}

async fn register(
    handle: &Handle,
    input: SignUp,
) -> Result<xlarge_module_company_events::published::Registration> {
    xlarge_module_company_events::published::register(
        handle,
        xlarge_module_company_events::published::Registering {
            ticket: input.ticket,
            name: input.name,
            email: input.email,
        },
    )
    .await
    .map_err(as_visitor)
}

fn outcome_of(
    row: &xlarge_module_company_events::published::Registration,
    page_url: Option<String>,
) -> Outcome {
    let ticket_href = if row.state == "confirmed" {
        row.ticket_code
            .as_ref()
            .map(|code| format!("/events/ticket/{code}"))
    } else {
        None
    };
    Outcome {
        waiting: row.state == "waiting",
        pending: row.state == "pending_payment",
        ticket_href,
        page_url,
    }
}

fn as_visitor(mut err: AppError) -> AppError {
    let mapped = match err.code.as_str() {
        "company_events.registration_name_needed" => "website.event.name_needed",
        "company_events.bad_email" => "website.event.bad_email",
        "company_events.sale_not_started"
        | "company_events.sale_ended"
        | "company_events.no_such_ticket" => "website.event.not_on_sale",
        "company_events.ticket_full" => "website.event.full",
        _ => return err,
    };
    err.code = mapped.to_string();
    err
}

async fn currency_of(ctx: &Ctx) -> Result<String> {
    let tenant = xlarge_platform::tenant::get_by_handle(ctx).await?;
    let currency = tenant.base_currency.trim().to_ascii_uppercase();
    if currency.len() != 3 {
        return Err(AppError::new("payment.currency").on_field("currency"));
    }
    Ok(currency)
}

/// The ticket a visitor opens with their code.
#[derive(Debug)]
pub struct Pass {
    pub title: String,
    pub ticket_name: String,
    pub holder: String,
    pub ready: bool,
    pub cancelled: bool,
    /// The QR, as SVG, only once the place is confirmed.
    pub qr: Option<String>,
}

/// The ticket page for this code. An unknown code is nothing, so the site
/// answers 404. The QR is drawn only when the place is confirmed.
pub async fn pass(handle: &Handle, code: &str) -> Result<Option<Pass>> {
    let Some(row) = xlarge_module_company_events::published::by_code(handle, code).await? else {
        return Ok(None);
    };
    let event = xlarge_module_company_events::published::event(handle, &row.event).await?;
    let kind = xlarge_module_company_events::published::ticket_type(handle, &row.ticket).await?;
    let ready = row.state == "confirmed" || row.state == "checked_in";
    let qr = if ready {
        let bytes = xlarge_platform::report::qr_svg(code.trim())?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    };
    Ok(Some(Pass {
        title: event.title,
        ticket_name: kind.name,
        holder: row.name,
        ready,
        cancelled: row.state == "cancelled",
        qr,
    }))
}

/// The ticket page.
pub fn pass_html(theme: &str, language: &str, pass: &Pass) -> String {
    draw::event_pass(theme, language, pass)
}

/// The page. `currency` is the workspace's, and a price is drawn from its
/// whole minor units at the page's places. The notice is an error code.
pub fn html(
    theme: &str,
    language: &str,
    page: &Page,
    currency: &str,
    outcome: Option<&Outcome>,
    notice: Option<&str>,
) -> String {
    let zone = page.zone.trim();
    let zone = if zone.is_empty() { "UTC" } else { zone };
    draw::event_tickets(
        theme,
        language,
        &EventTickets {
            id: page.id.clone(),
            title: page.title.clone(),
            place: page.place.clone(),
            offers: page
                .offers
                .iter()
                .filter(|offer| offer.price_kurus == 0 || page.can_pay)
                .cloned()
                .collect(),
            agenda: page
                .agenda
                .iter()
                .map(|line| AgendaLine {
                    id: line.id.clone(),
                    title: line.title.clone(),
                    when: xlarge_module_company_events::published::when_of(
                        line.starts_at,
                        line.ends_at,
                        zone,
                    ),
                    room: line.room.clone(),
                    speakers: line.speakers.join(", "),
                    cards: line
                        .cards
                        .iter()
                        .map(|card| draw::AgendaSpeaker {
                            name: card.name.clone(),
                            bio: card.bio.clone(),
                            photo: card.photo.clone(),
                        })
                        .collect(),
                    tags: line.tags.clone(),
                    quiz: line.quiz.clone(),
                    questions: line.questions.clone(),
                    attendance: line.attendance,
                    quiz_open: page.now >= line.ends_at,
                    live: line.live.clone(),
                    live_now: line.live.as_deref().is_some_and(draw::live_link)
                        && xlarge_module_company_events::published::on_air(
                            line.starts_at,
                            line.ends_at,
                            page.now,
                        ),
                })
                .collect(),
            sponsors: page
                .sponsors
                .iter()
                .map(|sponsor| SponsorLine {
                    name: sponsor.name.clone(),
                    level: sponsor.level.clone(),
                    logo: sponsor.logo.clone(),
                })
                .collect(),
            booths: page
                .booths
                .iter()
                .map(|booth| BoothLine {
                    name: booth.name.clone(),
                    price_kurus: booth.price_kurus,
                    count: booth.count,
                })
                .collect(),
            tender: Tender {
                code: currency.trim().to_ascii_uppercase(),
                places: page.places,
            },
            notice: notice.map(str::to_string),
            ticket_href: outcome.and_then(|outcome| outcome.ticket_href.clone()),
            page_url: outcome.and_then(|outcome| outcome.page_url.clone()),
            waiting: outcome.is_some_and(|outcome| outcome.waiting),
            pending: outcome.is_some_and(|outcome| outcome.pending),
        },
    )
}
