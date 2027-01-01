//! The event's public page (spec 188): tickets on sale, a name and an e-mail,
//! a free ticket confirmed at once. No withdrawal text.

use chrono::{DateTime, Utc};
use xlarge_module_company_events::agenda;
use xlarge_module_company_events::model::{
    Cancelling, EventChange, NewEvent, NewTicketType, Registering,
};
use xlarge_module_company_events::tickets;
use xlarge_module_payment::engine::{self, Step};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_module_website::tickets as page;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant;

/// The instant every test in this file fixes: inside the 2026-12-01 session
/// window the agenda page was found going live in.
const FIXED_NOW: &str = "2026-12-01T06:45:00Z";

async fn fresh() -> Result<Db> {
    Ok(Db::in_memory()
        .await?
        .with_clock(Clock::fixed(FIXED_NOW).expect("an instant")))
}

async fn workspace(db: &Db) -> Result<(Handle, Ctx)> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(db, "acme", "company_events", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_company_events::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "mia@example.com".into(),
            name: "Mia".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
    let ctx = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((handle, ctx))
}

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .expect("a moment")
        .with_timezone(&Utc)
}

async fn an_event(ctx: &Ctx, title: &str) -> Result<String> {
    Ok(agenda::create(
        ctx,
        NewEvent {
            title: title.into(),
            starts_at: Some("2026-12-01T09:30".into()),
            ends_at: Some("2026-12-01T11:00".into()),
            day: None,
            place: Some("Room 2".into()),
            note: None,
            audience: None,
            department: None,
            team: None,
            event_type: None,
        },
    )
    .await?
    .row
    .id)
}

fn kind(name: &str, price_kurus: i64, seats: i64) -> NewTicketType {
    NewTicketType {
        name: name.into(),
        price_kurus,
        seat_limit: seats,
        sale_from: None,
        sale_until: None,
    }
}

fn no_legal_text(html: &str) {
    let lower = html.to_lowercase();
    for banned in [
        "cayma",
        "withdrawal",
        "distance",
        "preliminary",
        "widerruf",
        "mesafeli",
        // turkish-on-purpose: the Turkish name of the pre-contract notice, the text that must not be drawn.
        "ön bilgilendirme",
        "on bilgilendirme",
    ] {
        assert!(!lower.contains(banned), "{banned} is on the page: {html}");
    }
}

#[tokio::test]
async fn a_visitor_sees_the_tickets_on_sale_and_a_free_one_is_confirmed() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, kind("Guest", 0, 2)).await?;
    let paid = tickets::create_ticket_type(&manager, &event, kind("Seat", 1500, 5)).await?;
    let mut later = kind("Later", 0, 5);
    later.sale_from = Some(at("2099-01-01T00:00:00Z"));
    tickets::create_ticket_type(&manager, &event, later).await?;
    let mut late = kind("Late", 0, 5);
    late.sale_until = Some(at("2020-01-01T00:00:00Z"));
    tickets::create_ticket_type(&manager, &event, late).await?;

    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    let seller = Ctx::stranger(&db, &Store::in_memory(), "acme").await?;
    let shown = page::load(&seller, &event).await?.expect("the page");
    assert_eq!(shown.title, "Open day");
    assert_eq!(shown.place.as_deref(), Some("Room 2"));
    let names: Vec<&str> = shown
        .offers
        .iter()
        .map(|offer| offer.name.as_str())
        .collect();
    assert_eq!(names, ["Guest", "Seat"]);
    assert_eq!(shown.offers[1].price_kurus, 1500);

    let html = page::html("default", "en", &shown, "TRY", None, None);
    assert!(html.contains("name=\"name\""), "{html}");
    assert!(html.contains("name=\"email\""), "{html}");
    assert!(
        html.contains(&format!("action=\"/events/{event}\"")),
        "{html}"
    );
    assert!(html.contains("Guest"), "{html}");
    assert!(html.contains("15.00 TRY"), "{html}");
    let mut abroad = page::load(&seller, &event).await?.expect("the page");
    for (code, places, price) in [("JPY", 0, "1500 JPY"), ("KWD", 3, "1.500 KWD")] {
        abroad.places = places;
        let html = page::html("default", "en", &abroad, code, None, None);
        assert!(html.contains(price), "{html}");
    }
    assert!(html.contains("Free"), "{html}");
    assert!(!html.contains("Later"), "{html}");
    assert!(!html.contains("Late"), "{html}");
    assert!(!html.contains("name=\"provider\""), "{html}");
    assert!(html.contains("This workspace is not taking payment."));
    // The visitor is told what to do about the ticket that cannot be bought.
    assert!(
        html.contains("Ask the organiser how to get a paid ticket."),
        "{html}"
    );
    no_legal_text(&html);
    assert!(page::html("default", "tr", &shown, "TRY", None, None).contains("Kaydol"));
    assert!(page::html("default", "de", &shown, "TRY", None, None).contains("Anmelden"));

    let refused = page::sign_up(
        &manager,
        &event,
        page::SignUp {
            ticket: paid.id.clone(),
            name: "Ada".into(),
            email: "ada@example.com".into(),
        },
    )
    .await
    .expect_err("a paid ticket is not confirmed on this page");
    assert_eq!(refused.code, "website.event.not_free");
    assert!(tickets::registrations(&handle, &event).await?.is_empty());

    let bad = page::sign_up(
        &manager,
        &event,
        page::SignUp {
            ticket: free.id.clone(),
            name: " ".into(),
            email: "ada@example.com".into(),
        },
    )
    .await
    .expect_err("a name");
    assert_eq!(bad.code, "website.event.name_needed");

    let confirmed = page::sign_up(
        &manager,
        &event,
        page::SignUp {
            ticket: free.id.clone(),
            name: "Ada".into(),
            email: "ada@example.com".into(),
        },
    )
    .await?;
    assert!(!confirmed.waiting);
    let code = tickets::registrations(&handle, &event).await?[0]
        .ticket_code
        .clone()
        .expect("a code");
    let href = format!("/events/ticket/{code}");
    assert_eq!(confirmed.ticket_href.as_deref(), Some(href.as_str()));
    let taken = page::html("default", "en", &shown, "TRY", Some(&confirmed), None);
    assert!(taken.contains("Your place is confirmed."), "{taken}");
    assert!(taken.contains(&format!("/events/ticket/{code}")), "{taken}");
    no_legal_text(&taken);

    let second = page::sign_up(
        &manager,
        &event,
        page::SignUp {
            ticket: free.id.clone(),
            name: "Bea".into(),
            email: "bea@example.com".into(),
        },
    )
    .await?;
    assert!(second.ticket_href.is_some());
    let waiting = page::sign_up(
        &manager,
        &event,
        page::SignUp {
            ticket: free.id.clone(),
            name: "Cem".into(),
            email: "cem@example.com".into(),
        },
    )
    .await?;
    assert!(waiting.waiting);
    assert!(waiting.ticket_href.is_none());
    let held = page::html("default", "en", &shown, "TRY", Some(&waiting), None);
    assert!(held.contains("waiting list"), "{held}");
    assert!(!held.contains("/events/ticket/"), "{held}");

    let finished = an_event(&manager, "Closed day").await?;
    agenda::update(
        &manager,
        EventChange {
            id: finished.clone(),
            version: 1,
            title: None,
            place: None,
            note: None,
            state: Some("done".into()),
        },
    )
    .await?;
    let done = page::load(&manager, &finished)
        .await?
        .expect("still a page");
    assert!(done.offers.is_empty());
    let closed = page::html("default", "en", &done, "TRY", None, None);
    assert!(closed.contains("Tickets are not on sale."), "{closed}");
    assert!(!closed.contains("name=\"email\""), "{closed}");

    let dropped = an_event(&manager, "Called off").await?;
    agenda::cancel(
        &manager,
        Cancelling {
            id: dropped.clone(),
            version: 1,
            reason: "The room is shut.".into(),
        },
    )
    .await?;
    assert!(page::load(&manager, &dropped).await?.is_none());
    assert!(page::load(&manager, "missing").await?.is_none());
    Ok(())
}

fn trial() -> Draft {
    Draft {
        plan: "standart".into(),
        paid_until: None,
        kept_app: None,
        grandfathered: false,
        trial_started: Some("2026-01-01".into()),
        trial_ends: Some("2099-01-01".into()),
        language: Some("en".into()),
        readonly_until: None,
        warned_23: false,
        warned_28: false,
    }
}

fn ask(provider: &str) -> page::PayAsk {
    page::PayAsk {
        provider: provider.into(),
        payer: None,
        callback: Some("https://pay.example.test/events/back".into()),
    }
}

async fn paying(db: &Db, handle: &Handle) -> Result<Ctx> {
    xlarge_platform::entitlement::grant(db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(handle).await?;
    plan::keep(db, "acme", trial()).await?;
    let ctx = Ctx::system(db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    Ok(ctx)
}

async fn enable_transfers(handle: &Handle, ctx: &Ctx) -> Result<()> {
    xlarge_module_bank::migrate(handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Lira', bank = 'Demo Bank', iban = $iban,
                 currency = 'TRY', ledger_account = '102'",
        )
        .bind(("iban", "TR330006100519786457841326"))
        .await?
        .check()?;
    settings::save(
        ctx,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: Some("TR330006100519786457841326".into()),
            currency: Some("TRY".into()),
            version: 0,
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_late_ticket_transfer_stays_for_review_after_a_stop() -> Result<()> {
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let ctx = paying(&db, &handle).await?;
    enable_transfers(&handle, &ctx).await?;
    let event = an_event(&manager, "Open day").await?;
    let ticket = tickets::create_ticket_type(&manager, &event, kind("Seat", 1500, 1)).await?;
    let row = tickets::register(
        &handle,
        Registering {
            ticket: ticket.id,
            name: "Visitor".into(),
            email: "visitor@example.test".into(),
        },
    )
    .await?;
    let payment = engine::begin(&ctx, "transfer", "event", &row.id, 1500, "TRY").await?;
    tickets::remember_payment(&handle, &row.id, &payment.id).await?;
    assert_eq!(
        page::release_before(&ctx, ctx.now() + chrono::Duration::minutes(16)).await?,
        1
    );
    assert!(
        xlarge_platform::db::stopped_after(
            |s| s.contains("done_on = $day"),
            engine::confirm(&ctx, &payment.id)
        )
        .await
        .is_none()
    );
    let review = engine::look_at(&ctx).await?;
    assert_eq!(review.len(), 1);
    assert_eq!(review[0].why, "payment.ticket_unconfirmed");
    engine::confirm(&ctx, &payment.id).await?;
    assert_eq!(
        tickets::registration(&handle, &row.id).await?.state,
        "cancelled"
    );
    assert_eq!(engine::look_at(&ctx).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn booths_refuse_transfers_before_holding_a_spot() -> Result<()> {
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let ctx = paying(&db, &handle).await?;
    enable_transfers(&handle, &ctx).await?;
    let event = an_event(&manager, "Open day").await?;
    use xlarge_module_company_events::published as events;
    let booth = events::add_booth(
        &manager,
        events::NewBooth {
            id: event.clone(),
            name: "Island".into(),
            price_kurus: 2500,
            count: 4,
        },
    )
    .await?;
    let spot = events::add_spot(
        &manager,
        events::NewBoothSpot {
            id: event.clone(),
            booth_type: booth.id.clone(),
            name: "North".into(),
        },
    )
    .await?;
    for provider in ["transfer", " Transfer "] {
        let result = events::book(
            &ctx,
            &spot.id,
            events::BookAsk {
                name: "Visitor".into(),
                email: "visitor@example.test".into(),
                provider: provider.into(),
                payer: None,
                callback: None,
            },
        )
        .await;
        assert_eq!(result.unwrap_err().code, "company_events.booths.no_payment");
    }
    let bookings: Vec<String> = handle
        .conn()
        .query("SELECT VALUE state FROM event_booth_booking")
        .await?
        .take(0)?;
    assert!(bookings.is_empty());
    let page = events::listed(&ctx, &event).await?.unwrap();
    let html = events::booths_html("en", &page, None);
    assert!(!html.contains(r#"value="transfer""#));
    assert!(html.contains(r#"value="demo""#));
    handle
        .guarded("UPDATE payment_provider SET enabled=false,version+=1 WHERE kind='demo'")
        .run()
        .await?;
    let page = events::listed(&ctx, &event).await?.unwrap();
    let html = events::booths_html("en", &page, None);
    assert!(!html.contains("name=\"provider\""));
    assert!(html.contains("This workspace cannot take a payment."));
    tickets::create_ticket_type(&manager, &event, kind("Seat", 1500, 1)).await?;
    let tickets = page::load(&ctx, &event).await?.unwrap();
    assert!(tickets.providers.is_empty());
    Ok(())
}

/// A paid ticket is confirmed only when the payment is done. Coming back
/// does not collect it. A failed or abandoned one frees the seat once the
/// hold has passed, and the waiting list takes that seat.
#[tokio::test]
async fn a_paid_ticket_is_confirmed_only_when_the_payment_is_done() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    engine::clear_script();
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let ctx = paying(&db, &handle).await?;
    let event = an_event(&manager, "Open day").await?;
    let paid = tickets::create_ticket_type(&manager, &event, kind("Seat", 1500, 2)).await?;

    let held = tickets::register(
        &handle,
        Registering {
            ticket: paid.id.clone(),
            name: "Ada".into(),
            email: "ada@example.com".into(),
        },
    )
    .await?;
    assert_eq!(held.state, "pending_payment");
    let attempt = engine::begin(&ctx, "demo", "event", &held.id, 1500, "TRY").await?;
    assert_eq!(attempt.state, "pending");
    let back = page::returned(&handle, &held.id).await?;
    assert_eq!(back.state, "pending_payment");
    assert_eq!(engine::opened(&ctx, &attempt.id).await?.state, "pending");
    tickets::cancel(&handle, &held.id).await?;

    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let failed = page::submit(
        &ctx,
        &event,
        page::SignUp {
            ticket: paid.id.clone(),
            name: "Bea".into(),
            email: "bea@example.com".into(),
        },
        ask("demo"),
    )
    .await?;
    assert!(failed.pending);
    assert!(failed.ticket_href.is_none());
    let rows = tickets::registrations(&handle, &event).await?;
    let bea = rows
        .iter()
        .find(|row| row.email == "bea@example.com")
        .unwrap();
    assert_eq!(bea.state, "pending_payment");
    let still = page::returned(&handle, &bea.id).await?;
    assert_eq!(still.state, "pending_payment");
    let freed = page::release_before(&ctx, handle.now() + chrono::Duration::minutes(1)).await?;
    assert_eq!(freed, 1);
    let bea = tickets::registration(&handle, &bea.id).await?;
    assert_eq!(bea.state, "cancelled");

    engine::clear_script();
    let done = page::submit(
        &ctx,
        &event,
        page::SignUp {
            ticket: paid.id.clone(),
            name: "Cem".into(),
            email: "cem@example.com".into(),
        },
        ask("demo"),
    )
    .await?;
    assert!(!done.pending);
    assert!(done.ticket_href.is_some());
    let cem = tickets::registrations(&handle, &event)
        .await?
        .into_iter()
        .find(|row| row.email == "cem@example.com")
        .unwrap();
    assert_eq!(cem.state, "confirmed");
    assert!(engine::look_at(&ctx).await?.is_empty());
    assert_eq!(
        engine::opened(&ctx, cem.payment.as_deref().unwrap())
            .await?
            .document_kind,
        "event"
    );
    let page_html = page::html(
        "default",
        "en",
        &page::load(&manager, &event).await?.unwrap(),
        "TRY",
        Some(&done),
        None,
    );
    assert!(
        page_html.contains("Your place is confirmed."),
        "{page_html}"
    );
    no_legal_text(&page_html);
    xlarge_module_company_events::extend(&handle).await?;
    engine::refund(&ctx, cem.payment.as_deref().expect("paid purchase"), 1500).await?;
    let pass = page::pass(&handle, cem.ticket_code.as_deref().expect("paid purchase"))
        .await?
        .expect("paid purchase");
    assert!(pass.qr.is_none());
    assert!(page::pass_html("default", "en", &pass).contains("refunded"));
    let bought_again = page::submit(
        &ctx,
        &event,
        page::SignUp {
            ticket: paid.id.clone(),
            name: "Cem".into(),
            email: "cem@example.com".into(),
        },
        ask("demo"),
    )
    .await?;
    assert!(!bought_again.pending);
    assert!(bought_again.ticket_href.is_some());
    assert_ne!(bought_again.ticket_href, done.ticket_href);

    let full = tickets::create_ticket_type(&manager, &event, kind("Last", 2500, 1)).await?;
    enable_transfers(&handle, &ctx).await?;
    let shown = page::load(&ctx, &event).await?.unwrap();
    assert_eq!(shown.providers, ["demo"]);
    let refused = page::submit(
        &ctx,
        &event,
        page::SignUp {
            ticket: full.id.clone(),
            name: "Visitor".into(),
            email: "visitor@example.test".into(),
        },
        ask("transfer"),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "website.event.no_payment");
    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let waiting_seat = page::submit(
        &ctx,
        &event,
        page::SignUp {
            ticket: full.id.clone(),
            name: "Duygu".into(),
            email: "duygu@example.com".into(),
        },
        ask("demo"),
    )
    .await?;
    assert!(waiting_seat.pending);
    assert!(waiting_seat.ticket_href.is_none());
    let duygu = tickets::registrations(&handle, &event)
        .await?
        .into_iter()
        .find(|row| row.email == "duygu@example.com")
        .unwrap();
    assert_eq!(duygu.state, "pending_payment");
    assert_eq!(
        engine::opened(&ctx, duygu.payment.as_deref().unwrap())
            .await?
            .state,
        "failed"
    );
    let queued = page::submit(
        &ctx,
        &event,
        page::SignUp {
            ticket: full.id.clone(),
            name: "Ece".into(),
            email: "ece@example.com".into(),
        },
        ask("demo"),
    )
    .await?;
    assert!(queued.waiting);
    let queued_row = tickets::registrations(&handle, &event)
        .await?
        .into_iter()
        .find(|r| r.email == "ece@example.com")
        .unwrap();
    assert!(queued_row.payment.is_none());
    let html = page::html(
        "default",
        "en",
        &page::load(&ctx, &event).await?.unwrap(),
        "TRY",
        Some(&waiting_seat),
        None,
    );
    assert!(!html.contains("TR330006100519786457841326"));
    assert!(!html.contains("iyzico"));
    let moved = page::release_before(&ctx, handle.now() + chrono::Duration::minutes(1)).await?;
    assert!(moved >= 1);
    let duygu = tickets::registration(&handle, &duygu.id).await?;
    assert_eq!(duygu.state, "cancelled");
    let ece = tickets::registrations(&handle, &event)
        .await?
        .into_iter()
        .find(|row| row.email == "ece@example.com")
        .unwrap();
    assert_eq!(ece.state, "pending_payment");
    engine::clear_script();
    Ok(())
}

/// The visitor opens the ticket by its code. A confirmed place shows the
/// code as a QR. One still waiting on payment does not.
#[tokio::test]
async fn the_ticket_page_shows_a_confirmed_code_as_a_qr() -> Result<()> {
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, kind("Guest", 0, 5)).await?;
    let paid = tickets::create_ticket_type(&manager, &event, kind("Seat", 1500, 5)).await?;
    let confirmed = page::sign_up(
        &manager,
        &event,
        page::SignUp {
            ticket: free.id,
            name: "Ada".into(),
            email: "ada@example.com".into(),
        },
    )
    .await?;
    let href = confirmed.ticket_href.expect("a ticket");
    let code = href.trim_start_matches("/events/ticket/");
    let pass = page::pass(&handle, code).await?.expect("the ticket");
    assert!(pass.ready);
    assert_eq!(pass.holder, "Ada");
    assert_eq!(pass.title, "Open day");
    let qr = pass.qr.as_deref().expect("a qr");
    assert!(qr.contains("<svg"), "{qr}");
    let html = page::pass_html("default", "en", &pass);
    assert!(html.contains("<svg"), "{html}");
    assert!(html.contains("Ada"), "{html}");
    no_legal_text(&html);

    let waiting = tickets::register(
        &handle,
        Registering {
            ticket: paid.id,
            name: "Bea".into(),
            email: "bea@example.com".into(),
        },
    )
    .await?;
    let code = waiting.ticket_code.expect("a code");
    let pass = page::pass(&handle, &code)
        .await?
        .expect("the pending ticket");
    assert!(!pass.ready);
    assert!(pass.qr.is_none());
    let html = page::pass_html("default", "en", &pass);
    assert!(!html.contains("<svg"), "{html}");
    assert!(html.contains("not ready yet"), "{html}");
    // turkish-on-purpose: the Turkish page's own words are what is checked.
    assert!(page::pass_html("default", "tr", &pass).contains("henüz hazır değil"));
    assert!(page::pass_html("default", "de", &pass).contains("noch nicht bereit"));
    assert!(page::pass(&handle, "no-such-code").await?.is_none());
    Ok(())
}

/// The public page shows each session's time, room and speakers, and a quiz
/// code links to that course. A session without one has no course link. No
/// withdrawal text is drawn.
#[tokio::test]
async fn the_public_page_shows_the_agenda_and_links_the_quiz() -> Result<()> {
    let db = fresh().await?;
    let (_, manager) = workspace(&db).await?;
    let event = an_event(&manager, "Open day").await?;
    xlarge_module_company_events::sessions::add(
        &manager,
        xlarge_module_company_events::model::NewSession {
            id: event.clone(),
            title: "Opening remarks".into(),
            starts_at: "2026-11-30T09:30".into(),
            ends_at: "2026-11-30T10:15".into(),
            room: Some("Hall A".into()),
            speakers: Some("Ada, Can".into()),
            bios: None,
            photos: None,
            tags: None,
            quiz: Some("safety".into()),
            live: Some("https://meet.example/room".into()),
        },
    )
    .await?;
    xlarge_module_company_events::sessions::add(
        &manager,
        xlarge_module_company_events::model::NewSession {
            id: event.clone(),
            title: "Coffee".into(),
            starts_at: "2026-11-30T10:30".into(),
            ends_at: "2026-11-30T10:50".into(),
            room: None,
            speakers: None,
            bios: None,
            photos: None,
            tags: None,
            quiz: None,
            live: Some("meet.example/room".into()),
        },
    )
    .await?;
    let mut shown = page::load(&manager, &event).await?.expect("the page");
    assert_eq!(shown.agenda.len(), 2);
    assert_eq!(shown.agenda[0].quiz.as_deref(), Some("SAFETY"));
    assert!(shown.agenda[1].quiz.is_none());
    shown.zone = "Europe/Istanbul".into();
    let html = page::html("default", "en", &shown, "TRY", None, None);
    assert!(html.contains("Agenda"), "{html}");
    assert!(html.contains("Opening remarks"), "{html}");
    assert!(html.contains("2026-11-30 09:30"), "{html}");
    assert!(html.contains("10:15"), "{html}");
    assert!(html.contains("Hall A"), "{html}");
    assert!(html.contains("Ada, Can"), "{html}");
    assert!(html.contains("href=\"/learn/SAFETY\""), "{html}");
    assert!(html.contains("Coffee"), "{html}");
    assert_eq!(html.matches("/learn/").count(), 1, "{html}");
    assert!(
        html.contains("href=\"https://meet.example/room\""),
        "{html}"
    );
    assert!(html.contains(">Live<"), "{html}");
    assert!(!html.contains("href=\"meet.example/room\""), "{html}");
    assert!(!html.contains("<iframe"), "{html}");
    assert!(!html.contains("<video"), "{html}");
    no_legal_text(&html);
    assert!(page::html("default", "tr", &shown, "TRY", None, None).contains("Program"));
    assert!(page::html("default", "de", &shown, "TRY", None, None).contains("Programm"));
    Ok(())
}

/// A speaker's biography and photo, and the track's tags, are on the public
/// agenda (spec 190).
#[tokio::test]
async fn the_public_page_shows_a_speaker_bio_photo_and_tags() -> Result<()> {
    let db = fresh().await?;
    let (_, manager) = workspace(&db).await?;
    let event = an_event(&manager, "Open day").await?;
    xlarge_module_company_events::sessions::add(
        &manager,
        xlarge_module_company_events::model::NewSession {
            id: event.clone(),
            title: "Opening remarks".into(),
            starts_at: "2026-12-01T09:30".into(),
            ends_at: "2026-12-01T10:15".into(),
            room: Some("Hall A".into()),
            speakers: Some("Ada, Can".into()),
            bios: Some("Wrote the notes\n---\nLeads the lab".into()),
            photos: Some("https://cdn.example/ada.png, https://cdn.example/can.png".into()),
            tags: Some("Safety, Opening".into()),
            quiz: None,
            live: None,
        },
    )
    .await?;
    let shown = page::load(&manager, &event).await?.expect("the page");
    assert_eq!(shown.agenda[0].tags, ["Safety", "Opening"]);
    assert_eq!(
        shown.agenda[0].cards[0].bio.as_deref(),
        Some("Wrote the notes")
    );
    let html = page::html("default", "en", &shown, "TRY", None, None);
    assert!(html.contains("Wrote the notes"), "{html}");
    assert!(html.contains("Leads the lab"), "{html}");
    assert!(
        html.contains("src=\"https://cdn.example/ada.png\""),
        "{html}"
    );
    assert!(html.contains("alt=\"Ada\""), "{html}");
    assert!(html.contains("Tags"), "{html}");
    assert!(html.contains("Safety, Opening"), "{html}");
    assert!(html.contains("Ada, Can"), "{html}");
    no_legal_text(&html);
    // turkish-on-purpose: the Turkish and German pages' own words are what is checked.
    assert!(page::html("default", "tr", &shown, "TRY", None, None).contains("Etiketler"));
    assert!(page::html("default", "de", &shown, "TRY", None, None).contains("Stichwörter"));
    Ok(())
}

/// While a session is on, the public agenda says so and embeds the stream
/// address. A session that has ended keeps the link and embeds nothing.
/// Nothing is broadcast from here (spec 190).
#[tokio::test]
async fn the_public_page_embeds_the_stream_only_while_the_session_is_on() -> Result<()> {
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let event = an_event(&manager, "Open day").await?;
    let now = handle.now();
    xlarge_module_company_events::sessions::add(
        &manager,
        xlarge_module_company_events::model::NewSession {
            id: event.clone(),
            title: "Opening remarks".into(),
            starts_at: (now - chrono::TimeDelta::minutes(5)).to_rfc3339(),
            ends_at: (now + chrono::TimeDelta::minutes(20)).to_rfc3339(),
            room: None,
            speakers: None,
            bios: None,
            photos: None,
            tags: None,
            quiz: None,
            live: Some("https://meet.example/live".into()),
        },
    )
    .await?;
    xlarge_module_company_events::sessions::add(
        &manager,
        xlarge_module_company_events::model::NewSession {
            id: event.clone(),
            title: "Already over".into(),
            starts_at: (now - chrono::TimeDelta::hours(2)).to_rfc3339(),
            ends_at: (now - chrono::TimeDelta::hours(1)).to_rfc3339(),
            room: None,
            speakers: None,
            bios: None,
            photos: None,
            tags: None,
            quiz: None,
            live: Some("https://meet.example/replay".into()),
        },
    )
    .await?;
    let shown = page::load(&manager, &event).await?.expect("the page");
    let html = page::html("default", "en", &shown, "TRY", None, None);
    assert_eq!(html.matches("<iframe").count(), 1, "{html}");
    assert!(html.contains("src=\"https://meet.example/live\""), "{html}");
    assert!(html.contains("Live now"), "{html}");
    assert!(
        html.contains("href=\"https://meet.example/replay\""),
        "{html}"
    );
    assert!(
        !html.contains("src=\"https://meet.example/replay\""),
        "{html}"
    );
    no_legal_text(&html);
    // turkish-on-purpose: the Turkish page's own words are what is checked.
    assert!(page::html("default", "tr", &shown, "TRY", None, None).contains("Şimdi canlı"));
    assert!(page::html("default", "de", &shown, "TRY", None, None).contains("Jetzt live"));
    Ok(())
}

/// After the session, the public page shows the course's questions and a
/// form that counts attendance. Before the end, and when no sheet was read,
/// it keeps the link to the course and does not show the form (spec 190).
#[tokio::test]
async fn the_public_page_shows_the_quiz_only_after_the_session() -> Result<()> {
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let event = an_event(&manager, "Open day").await?;
    let now = handle.now();
    xlarge_module_company_events::sessions::add(
        &manager,
        xlarge_module_company_events::model::NewSession {
            id: event.clone(),
            title: "Already over".into(),
            starts_at: (now - chrono::TimeDelta::hours(2)).to_rfc3339(),
            ends_at: (now - chrono::TimeDelta::hours(1)).to_rfc3339(),
            room: None,
            speakers: None,
            bios: None,
            photos: None,
            tags: None,
            quiz: Some("safety".into()),
            live: None,
        },
    )
    .await?;
    xlarge_module_company_events::sessions::add(
        &manager,
        xlarge_module_company_events::model::NewSession {
            id: event.clone(),
            title: "Still ahead".into(),
            starts_at: (now + chrono::TimeDelta::hours(1)).to_rfc3339(),
            ends_at: (now + chrono::TimeDelta::hours(2)).to_rfc3339(),
            room: None,
            speakers: None,
            bios: None,
            photos: None,
            tags: None,
            quiz: Some("later".into()),
            live: None,
        },
    )
    .await?;
    let mut shown = page::load(&manager, &event).await?.expect("the page");
    assert!(shown.agenda[0].questions.is_empty());
    assert_eq!(shown.agenda[0].attendance, 0);
    let closed = page::html("default", "en", &shown, "TRY", None, None);
    assert!(closed.contains("href=\"/learn/SAFETY\""), "{closed}");
    assert!(!closed.contains("name=\"quizSession\""), "{closed}");
    shown.agenda[0].questions = vec![xlarge_module_website::draw::AgendaQuestion {
        prompt: "Which door?".into(),
        choices: vec!["Left".into(), "Right".into()],
    }];
    shown.agenda[0].attendance = 2;
    shown.agenda[1].questions = shown.agenda[0].questions.clone();
    let html = page::html("default", "en", &shown, "TRY", None, None);
    assert!(html.contains("Which door?"), "{html}");
    assert!(html.contains("Left"), "{html}");
    assert!(html.contains("Attendance 2"), "{html}");
    assert_eq!(html.matches("name=\"quizSession\"").count(), 1, "{html}");
    assert!(html.contains("Count me"), "{html}");
    assert!(html.contains("href=\"/learn/SAFETY\""), "{html}");
    assert!(html.contains("href=\"/learn/LATER\""), "{html}");
    assert!(!html.contains("<iframe"), "{html}");
    no_legal_text(&html);
    // turkish-on-purpose: the Turkish page's own words are what is checked.
    assert!(page::html("default", "tr", &shown, "TRY", None, None).contains("Katılım"));
    assert!(page::html("default", "de", &shown, "TRY", None, None).contains("Teilnahme"));
    Ok(())
}

/// Sponsors (name, level, logo) and booth types (price in kurus, count) are
/// on the public page. No withdrawal text is drawn.
#[tokio::test]
async fn the_public_page_shows_sponsors_and_booths() -> Result<()> {
    let db = fresh().await?;
    let (_, manager) = workspace(&db).await?;
    let event = an_event(&manager, "Open day").await?;
    xlarge_module_company_events::exhibit::add_sponsor(
        &manager,
        xlarge_module_company_events::model::NewSponsor {
            id: event.clone(),
            name: "Northwind".into(),
            level: "Gold".into(),
            logo: Some("https://cdn.example/logo.png".into()),
        },
    )
    .await?;
    xlarge_module_company_events::exhibit::add_booth(
        &manager,
        xlarge_module_company_events::model::NewBooth {
            id: event.clone(),
            name: "Shell".into(),
            price_kurus: 250_000,
            count: 4,
        },
    )
    .await?;
    let shown = page::load(&manager, &event).await?.expect("the page");
    assert_eq!(shown.sponsors.len(), 1);
    assert_eq!(shown.booths[0].price_kurus, 250_000);
    assert_eq!(shown.booths[0].count, 4);
    let html = page::html("default", "en", &shown, "TRY", None, None);
    assert!(html.contains("Sponsors"), "{html}");
    assert!(html.contains("Northwind"), "{html}");
    assert!(html.contains("Gold"), "{html}");
    assert!(
        html.contains("src=\"https://cdn.example/logo.png\""),
        "{html}"
    );
    assert!(html.contains("Booths"), "{html}");
    assert!(html.contains("Shell"), "{html}");
    assert!(html.contains("2500.00 TRY"), "{html}");
    assert!(html.contains(">4<") || html.contains(" 4"), "{html}");
    no_legal_text(&html);
    assert!(page::html("default", "tr", &shown, "TRY", None, None).contains("Sponsorlar"));
    assert!(page::html("default", "de", &shown, "TRY", None, None).contains("Sponsoren"));
    Ok(())
}

#[tokio::test]
async fn seats_follow_the_payment_after_it_is_off() -> Result<()> {
    check_holds(false).await
}

#[tokio::test]
async fn seats_keep_an_unreadable_hold_and_process_the_rest() -> Result<()> {
    check_holds(true).await
}

async fn check_holds(missing: bool) -> Result<()> {
    let db = fresh().await?;
    let (handle, manager) = workspace(&db).await?;
    let ctx = paying(&db, &handle).await?;
    let event = an_event(&manager, "Open day").await?;
    let paid = tickets::create_ticket_type(&manager, &event, kind("Seat", 1500, 4)).await?;
    let mut ids = Vec::new();
    for state in ["missing", "done", "failed", "pending"] {
        if state == "missing" && !missing {
            continue;
        }
        let email = format!("{state}@example.com");
        let held = tickets::register(
            &handle,
            Registering {
                ticket: paid.id.clone(),
                name: state.into(),
                email,
            },
        )
        .await?;
        let payment = engine::begin(&ctx, "demo", "event", &held.id, 1500, "TRY").await?;
        tickets::remember_payment(&handle, &held.id, &payment.id).await?;
        if state == "missing" {
            handle
                .guarded("DELETE type::record('payment_transaction', $id);")
                .bind("id", payment.id.clone())
                .run()
                .await?;
            ids.push(held.id);
            continue;
        }
        if state != "pending" {
            handle.guarded("UPDATE type::record('payment_transaction', $id) SET state = $state, version += 1;")
                .bind("id",payment.id.clone()).bind("state",state).run().await?;
        }
        assert_eq!(engine::opened(&ctx, &payment.id).await?.state, state);
        ids.push(held.id);
    }
    xlarge_platform::entitlement::revoke(&db, "acme", "payment").await?;
    let off = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let cutoff = handle.now() + chrono::Duration::hours(1);
    if missing {
        let err = page::release_before(&off, cutoff)
            .await
            .expect_err("missing payment");
        assert_eq!(err.code, "payment.cannot_move");
    } else {
        assert_eq!(page::release_before(&off, cutoff).await?, 1);
        assert_eq!(page::release_before(&off, cutoff).await?, 0);
    }
    assert!(
        page::load(&off, &event)
            .await?
            .expect("published event")
            .providers
            .is_empty()
    );
    if missing {
        let id = ids.remove(0);
        assert_eq!(
            tickets::registration(&handle, &id).await?.state,
            "pending_payment"
        );
    }
    for (id, state) in ids
        .iter()
        .zip(["confirmed", "cancelled", "pending_payment"])
    {
        assert_eq!(tickets::registration(&handle, id).await?.state, state);
    }
    Ok(())
}
