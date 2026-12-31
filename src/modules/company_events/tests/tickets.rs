//! The tickets an event sells (spec 188), and what the database keeps about
//! them.

use chrono::{DateTime, Utc};
use serde_json::json;
use xlarge_module_company_events::agenda;
use xlarge_module_company_events::model::{NewEvent, NewTicketType, Registering};
use xlarge_module_company_events::tickets;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

/// A fixed instant before the fixture event, so the tickets here sell and
/// expire by the clock the test gives the database, not by today.
const FIXED_NOW: &str = "2026-10-18T09:00:00Z";

async fn fresh() -> Result<Db> {
    Ok(Db::in_memory()
        .await?
        .with_clock(Clock::fixed(FIXED_NOW).expect("an instant")))
}

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["company_events", "teams", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_teams::migrate(&handle).await?;
    xlarge_module_company_events::migrate(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn an_event(ctx: &Ctx, title: &str) -> Result<String> {
    Ok(agenda::create(
        ctx,
        NewEvent {
            title: title.into(),
            starts_at: Some("2026-10-20T09:30".into()),
            ends_at: Some("2026-10-20T11:00".into()),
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

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .expect("a moment")
        .with_timezone(&Utc)
}

fn a_ticket(name: &str, price_kurus: i64, seat_limit: i64) -> NewTicketType {
    NewTicketType {
        name: name.into(),
        price_kurus,
        seat_limit,
        sale_from: None,
        sale_until: None,
    }
}

#[tokio::test]
async fn an_event_sells_a_free_and_a_paid_ticket_inside_a_sale_window() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 20)).await?;
    assert_eq!(
        (free.name.as_str(), free.price_kurus, free.seat_limit),
        ("Free", 0, 20)
    );
    let paid = tickets::create_ticket_type(
        &manager,
        &event,
        NewTicketType {
            sale_from: Some(at("2026-10-01T00:00:00Z")),
            sale_until: Some(at("2026-10-19T00:00:00Z")),
            ..a_ticket("Standard", 25_000, 2)
        },
    )
    .await?;
    assert_eq!(paid.price_kurus, 25_000);
    assert_eq!(paid.sale_from, Some(at("2026-10-01T00:00:00Z")));
    assert_eq!(paid.sale_until, Some(at("2026-10-19T00:00:00Z")));
    let listed = tickets::ticket_types(&handle, &event).await?;
    assert_eq!(
        listed
            .iter()
            .map(|one| one.name.as_str())
            .collect::<Vec<_>>(),
        ["Free", "Standard"],
        "the one made first first"
    );
    assert_eq!(
        tickets::ticket_type(&handle, &paid.id).await?.name,
        "Standard"
    );
    Ok(())
}

#[tokio::test]
async fn a_ticket_type_is_the_organiser_s_and_obeys_its_own_numbers() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let operator = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let event = an_event(&manager, "Open day").await?;
    let refused = tickets::create_ticket_type(&operator, &event, a_ticket("Free", 0, 10))
        .await
        .expect_err("not the organiser");
    assert_eq!(refused.code, "company_events.not_yours");

    let fixed = NewTicketType {
        sale_from: Some(at("2026-10-02T00:00:00Z")),
        sale_until: Some(at("2026-10-01T00:00:00Z")),
        ..a_ticket("Standard", 25_000, 2)
    };
    let refused = tickets::create_ticket_type(&manager, &event, fixed)
        .await
        .expect_err("the window closes before it opens");
    assert_eq!(refused.code, "company_events.bad_sale_window");
    let refused = tickets::create_ticket_type(&manager, &event, a_ticket("Standard", -1, 2))
        .await
        .expect_err("a price is nought or more");
    assert_eq!(refused.code, "company_events.bad_price");
    let refused = tickets::create_ticket_type(&manager, &event, a_ticket("Standard", 1, 0))
        .await
        .expect_err("at least one seat");
    assert_eq!(refused.code, "company_events.bad_seat_limit");
    let refused = tickets::create_ticket_type(&manager, &event, a_ticket("  ", 0, 2))
        .await
        .expect_err("a name is needed");
    assert_eq!(refused.code, "company_events.ticket_name_needed");

    let one = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 10)).await?;
    let refused = handle
        .conn()
        .query("DELETE type::record('event_ticket_type', $id)")
        .bind(("id", one.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .expect_err("a ticket type is kept")
        .to_string();
    assert!(
        refused.contains("company_events.ticket_type_kept"),
        "{refused}"
    );
    assert_eq!(
        tickets::ticket_types(&handle, &event).await?.len(),
        1,
        "and it is still there"
    );
    Ok(())
}

#[tokio::test]
async fn another_workspace_sees_none_of_these_tickets() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let ticket = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 10)).await?;
    let elsewhere = workspace(&db, "globex").await?;
    let theirs = signed_in(&db, &elsewhere, "globex", "gus@example.com", Role::Manager).await?;
    assert!(tickets::ticket_types(&elsewhere, &event).await?.is_empty());
    let refused = tickets::ticket_type(&elsewhere, &ticket.id)
        .await
        .expect_err("another workspace's ticket");
    assert_eq!(refused.code, "company_events.no_such_ticket");
    assert_eq!(tickets::ticket_types(&handle, &event).await?.len(), 1);
    let _ = theirs;
    Ok(())
}

fn a_registration(ticket: &str, name: &str, email: &str) -> Registering {
    Registering {
        ticket: ticket.into(),
        name: name.into(),
        email: email.into(),
    }
}

#[tokio::test]
async fn a_free_registration_confirms_at_once_and_a_paid_one_waits_for_the_payment() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let paid =
        tickets::create_ticket_type(&manager, &event, a_ticket("Standard", 25_000, 5)).await?;

    let one = tickets::register(
        &handle,
        a_registration(&free.id, " Ada ", "ada@example.com"),
    )
    .await?;
    assert_eq!(one.state, "confirmed", "a free ticket confirms at once");
    assert_eq!(one.name, "Ada", "trimmed");
    assert!(one.confirmed_at.is_some());
    assert_eq!(one.price_kurus, 0);
    let two =
        tickets::register(&handle, a_registration(&paid.id, "Ben", "ben@example.com")).await?;
    assert_eq!(two.state, "pending_payment", "a paid one waits");
    assert!(two.confirmed_at.is_none());
    assert_eq!(two.price_kurus, 25_000);

    let confirmed = tickets::confirm(&handle, &two.id).await?;
    assert_eq!(confirmed.state, "confirmed");
    assert!(confirmed.confirmed_at.is_some());
    let again = tickets::confirm(&handle, &two.id).await?;
    assert_eq!(again.state, "confirmed", "a second call changes nothing");
    let refused = tickets::confirm(&handle, &one.id)
        .await
        .expect_err("a free one was never waiting");
    assert_eq!(refused.code, "company_events.not_pending_payment");
    Ok(())
}

#[tokio::test]
async fn a_ticket_sells_only_inside_its_window_and_only_to_a_real_address() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let later = tickets::create_ticket_type(
        &manager,
        &event,
        NewTicketType {
            sale_from: Some(handle.now() + chrono::Duration::days(1)),
            ..a_ticket("Early", 10_000, 5)
        },
    )
    .await?;
    let over = tickets::create_ticket_type(
        &manager,
        &event,
        NewTicketType {
            sale_until: Some(handle.now() - chrono::Duration::days(1)),
            ..a_ticket("Late", 10_000, 5)
        },
    )
    .await?;
    let refused = tickets::register(&handle, a_registration(&later.id, "Ada", "ada@example.com"))
        .await
        .expect_err("not on sale yet");
    assert_eq!(refused.code, "company_events.sale_not_started");
    let refused = tickets::register(&handle, a_registration(&over.id, "Ada", "ada@example.com"))
        .await
        .expect_err("no longer on sale");
    assert_eq!(refused.code, "company_events.sale_ended");

    let open = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let refused = tickets::register(&handle, a_registration(&open.id, "Ada", "not-an-address"))
        .await
        .expect_err("no address");
    assert_eq!(refused.code, "company_events.bad_email");
    let refused = tickets::register(&handle, a_registration(&open.id, "  ", "ada@example.com"))
        .await
        .expect_err("no name");
    assert_eq!(refused.code, "company_events.registration_name_needed");
    let refused = tickets::register(&handle, a_registration("nobody", "Ada", "ada@example.com"))
        .await
        .expect_err("no such ticket");
    assert_eq!(refused.code, "company_events.no_such_ticket");
    Ok(())
}

#[tokio::test]
async fn a_cancellation_moves_the_first_on_the_waiting_list_in() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Solo", 0, 1)).await?;
    let first =
        tickets::register(&handle, a_registration(&free.id, "Ada", "ada@example.com")).await?;
    let second =
        tickets::register(&handle, a_registration(&free.id, "Ben", "ben@example.com")).await?;
    let third =
        tickets::register(&handle, a_registration(&free.id, "Cem", "cem@example.com")).await?;
    assert_eq!(first.state, "confirmed");
    assert_eq!(second.state, "waiting", "the seat is taken");
    assert_eq!(third.state, "waiting");
    assert!(second.confirmed_at.is_none());
    assert_eq!(
        tickets::waiting(&handle, &free.id)
            .await?
            .iter()
            .map(|one| one.name.as_str())
            .collect::<Vec<_>>(),
        ["Ben", "Cem"],
        "the one who registered first first"
    );

    tickets::cancel(&handle, &first.id).await?;
    let promoted = tickets::registration(&handle, &second.id).await?;
    assert_eq!(
        promoted.state, "confirmed",
        "a freed seat moves the first in"
    );
    assert!(promoted.confirmed_at.is_some());
    assert_eq!(
        tickets::registration(&handle, &third.id).await?.state,
        "waiting"
    );

    tickets::cancel(&handle, &second.id).await?;
    assert_eq!(
        tickets::registration(&handle, &third.id).await?.state,
        "confirmed"
    );

    // Somebody who was waiting frees no seat when they leave.
    let other = tickets::create_ticket_type(&manager, &event, a_ticket("Other", 0, 1)).await?;
    let one =
        tickets::register(&handle, a_registration(&other.id, "Ada", "ada@example.com")).await?;
    let queued =
        tickets::register(&handle, a_registration(&other.id, "Ben", "ben@example.com")).await?;
    let behind =
        tickets::register(&handle, a_registration(&other.id, "Cem", "cem@example.com")).await?;
    tickets::cancel(&handle, &queued.id).await?;
    assert_eq!(
        tickets::registration(&handle, &one.id).await?.state,
        "confirmed"
    );
    assert_eq!(
        tickets::registration(&handle, &behind.id).await?.state,
        "waiting",
        "nothing was freed"
    );

    // A paid ticket moved in waits for its payment, not confirmed.
    let paid = tickets::create_ticket_type(&manager, &event, a_ticket("Paid", 25_000, 1)).await?;
    let paid_first =
        tickets::register(&handle, a_registration(&paid.id, "Ada", "ada@example.com")).await?;
    let paid_next =
        tickets::register(&handle, a_registration(&paid.id, "Ben", "ben@example.com")).await?;
    assert_eq!(paid_first.state, "pending_payment");
    assert_eq!(paid_next.state, "waiting");
    tickets::cancel(&handle, &paid_first.id).await?;
    let moved_in = tickets::registration(&handle, &paid_next.id).await?;
    assert_eq!(moved_in.state, "pending_payment");
    assert!(moved_in.confirmed_at.is_none());
    Ok(())
}

/// A paid person pulled off the waiting list is not cancelled on the strength
/// of when they first asked, and a second submit of the same e-mail is that
/// same seat.
#[tokio::test]
async fn a_promoted_paid_waiter_keeps_a_fresh_hold_and_the_same_seat() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let paid = tickets::create_ticket_type(&manager, &event, a_ticket("Seat", 25_000, 1)).await?;
    let holder =
        tickets::register(&handle, a_registration(&paid.id, "Ada", "ada@example.com")).await?;
    assert_eq!(holder.state, "pending_payment");
    handle
        .conn()
        .query(
            "CREATE type::record('event_pass', $id) SET
                 registration = type::record('event_registration', $id),
                 code = 'waiter-hold-code-0001';
             CREATE type::record('event_registration', $id) SET
                 event = type::record('event', $event),
                 ticket = type::record('event_ticket_type', $ticket),
                 name = 'Ece', email = 'ece@example.com', price_kurus = 25000,
                 state = 'waiting',
                 registered_at = <datetime>'2026-10-17T07:00:00Z',
                 hold_from = <datetime>'2026-10-17T07:00:00Z';",
        )
        .bind(("id", "ece-waiting".to_string()))
        .bind(("event", event.clone()))
        .bind(("ticket", paid.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    tickets::cancel(&handle, &holder.id).await?;
    let promoted = tickets::registration(&handle, "ece-waiting").await?;
    assert_eq!(promoted.state, "pending_payment");
    let due =
        tickets::pending_before(&handle, handle.now() - chrono::Duration::minutes(15)).await?;
    assert!(
        due.iter().all(|row| row.id != "ece-waiting"),
        "the old ask is not the hold: {due:?}"
    );
    let again =
        tickets::register(&handle, a_registration(&paid.id, "Ece", "ece@example.com")).await?;
    assert_eq!(
        again.id, promoted.id,
        "the same pending seat, not a new row"
    );
    assert_eq!(again.state, "pending_payment");
    let rows = tickets::registrations(&handle, &event).await?;
    assert_eq!(rows.len(), 2, "Ada cancelled and Ece still waiting to pay");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_registrations_at_once_leave_one_seat() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    for round in 0..20 {
        let ticket =
            tickets::create_ticket_type(&manager, &event, a_ticket(&format!("Solo {round}"), 0, 1))
                .await?;
        let mut work = Vec::new();
        for n in 0..2 {
            let own = handle.own_session().await?;
            let ticket = ticket.id.clone();
            work.push(tokio::spawn(async move {
                tickets::register(
                    &own,
                    a_registration(
                        &ticket,
                        &format!("Person {n}"),
                        &format!("p{n}@example.com"),
                    ),
                )
                .await
            }));
        }
        let (mut seats, mut queued) = (0, 0);
        for task in work {
            match task.await.expect("the task ran") {
                Ok(one) if one.state == "confirmed" => seats += 1,
                Ok(one) if one.state == "waiting" => queued += 1,
                Ok(one) => panic!("a registration in {}", one.state),
                Err(err) => panic!("{}", err.code),
            }
        }
        assert_eq!((seats, queued), (1, 1), "round {round}");
        assert_eq!(tickets::waiting(&handle, &ticket.id).await?.len(), 1);
        if round == 0 {
            // The table itself refuses a held seat past the limit, whatever
            // way the row arrived.
            let refused = handle
                .guarded(
                    "CREATE type::record('event_pass', $id) SET
                         registration = type::record('event_registration', $id),
                         code = 'raw-over-limit-code-01';
                     CREATE type::record('event_registration', $id) SET
                         event = type::record('event', $event),
                         ticket = type::record('event_ticket_type', $ticket), name = 'Raw',
                         email = 'raw@example.com', price_kurus = 0, state = 'confirmed';",
                )
                .bind("id", "raw-over-limit".to_string())
                .bind("event", event.clone())
                .bind("ticket", ticket.id.clone())
                .run()
                .await;
            let Err(refused) = refused else {
                panic!("the one seat is taken");
            };
            assert_eq!(refused.code, "company_events.ticket_full");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_registration_moves_one_way_and_a_cancelled_one_is_kept() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;

    // A row written straight into the table still obeys the two rules about
    // payment: free confirms at once, paid waits.
    let refused = handle
        .conn()
        .query(
            "CREATE event_registration SET event = type::record('event', $event),
                 ticket = type::record('event_ticket_type', $ticket), name = 'Raw',
                 email = 'raw@example.com', price_kurus = 0, state = 'pending_payment'",
        )
        .bind(("event", event.clone()))
        .bind(("ticket", free.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .expect_err("a free one does not wait")
        .to_string();
    assert!(
        refused.contains("company_events.free_confirms_at_once"),
        "{refused}"
    );

    let one =
        tickets::register(&handle, a_registration(&free.id, "Ada", "ada@example.com")).await?;
    let refused = handle
        .conn()
        .query("UPDATE type::record('event_registration', $id) SET state = 'checked_in'")
        .bind(("id", one.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .expect_err("a check-in names its time")
        .to_string();
    assert!(
        refused.contains("company_events.checked_in_needs_a_time"),
        "{refused}"
    );
    handle
        .conn()
        .query(
            "UPDATE type::record('event_registration', $id) SET state = 'checked_in',
                 checked_in_at = <datetime>'2026-10-18T09:00:00Z'",
        )
        .bind(("id", one.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert_eq!(
        tickets::registration(&handle, &one.id).await?.state,
        "checked_in"
    );
    let refused = tickets::cancel(&handle, &one.id)
        .await
        .expect_err("one who is in is not cancelled");
    assert_eq!(refused.code, "company_events.registration_not_now");
    let refused = handle
        .conn()
        .query("UPDATE type::record('event_registration', $id) SET state = 'pending_payment'")
        .bind(("id", one.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .expect_err("checked in is final")
        .to_string();
    assert!(
        refused.contains("company_events.registration_not_now"),
        "{refused}"
    );

    let two =
        tickets::register(&handle, a_registration(&free.id, "Ben", "ben@example.com")).await?;
    let cancelled = tickets::cancel(&handle, &two.id).await?;
    assert_eq!(cancelled.state, "cancelled");
    assert!(cancelled.cancelled_at.is_some());
    let again = tickets::cancel(&handle, &two.id).await?;
    assert_eq!(again.state, "cancelled", "a second cancel changes nothing");
    let refused = handle
        .conn()
        .query("UPDATE type::record('event_registration', $id) SET name = 'Ben Again'")
        .bind(("id", two.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .expect_err("cancelled is final")
        .to_string();
    assert!(
        refused.contains("company_events.registration_cancelled"),
        "{refused}"
    );
    let refused = handle
        .conn()
        .query("DELETE type::record('event_registration', $id)")
        .bind(("id", two.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .expect_err("a registration is kept")
        .to_string();
    assert!(
        refused.contains("company_events.registration_kept"),
        "{refused}"
    );
    Ok(())
}

#[tokio::test]
async fn every_registration_gets_a_secret_ticket_code_that_never_changes() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let one =
        tickets::register(&handle, a_registration(&free.id, "Ada", "ada@example.com")).await?;
    let two =
        tickets::register(&handle, a_registration(&free.id, "Ben", "ben@example.com")).await?;
    let code = one.ticket_code.clone().expect("a ticket code");
    let other = two.ticket_code.clone().expect("a ticket code");
    assert_eq!(code.len(), 64, "a 32-byte secret, hex");
    assert!(code.chars().all(|c| c.is_ascii_hexdigit()), "{code}");
    assert_ne!(code, other, "each registration its own");
    assert_ne!(code, one.id, "never an id, which runs in sequence");

    let refused = handle
        .conn()
        .query(
            "CREATE type::record('event_pass', $id) SET
                 registration = type::record('event_registration', $id),
                 code = $code",
        )
        .bind(("id", "same-code".to_string()))
        .bind(("code", code.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("one code, one ticket");
    assert_eq!(refused.code, "db.duplicate");

    let refused = handle
        .conn()
        .query("UPDATE type::record('event_pass', $id) SET code = $code")
        .bind(("id", one.id.clone()))
        .bind(("code", "f".repeat(32)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a code never changes");
    assert_eq!(refused.code, "company_events.ticket_code_stays");

    let refused = handle
        .conn()
        .query(
            "CREATE event_registration SET event = type::record('event', $event),
                 ticket = type::record('event_ticket_type', $ticket), name = 'No code',
                 email = 'none@example.com', price_kurus = 0, state = 'confirmed'",
        )
        .bind(("event", event.clone()))
        .bind(("ticket", free.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a registration needs a code");
    assert_eq!(refused.code, "company_events.ticket_code_needed");
    Ok(())
}

#[tokio::test]
async fn a_registration_from_before_the_code_is_given_one_and_kept() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let one =
        tickets::register(&handle, a_registration(&free.id, "Ada", "ada@example.com")).await?;
    let kept = one.ticket_code.clone().expect("a ticket code");
    // A workspace from before the code existed: the create rule is not there,
    // the row carries no code, and the schema is at the version before this
    // one. The bring-forward runs the recompute below the definitions.
    handle
        .conn()
        .query(
            "REMOVE EVENT event_registration_starts_where_it_should ON TABLE event_registration;
             UPDATE _schema_version:company_events SET version = 5, fingerprint = NONE;
             CREATE event_registration SET event = type::record('event', $event),
                 ticket = type::record('event_ticket_type', $ticket), name = 'Old',
                 email = 'old@example.com', price_kurus = 0, state = 'confirmed';",
        )
        .bind(("event", event.clone()))
        .bind(("ticket", free.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(
        xlarge_module_company_events::migrate(&handle).await?,
        "an older workspace is brought forward"
    );
    let rows = tickets::registrations(&handle, &event).await?;
    let old = rows
        .iter()
        .find(|row| row.name == "Old")
        .expect("the row is kept");
    assert_eq!(old.state, "confirmed");
    let code = old.ticket_code.as_deref().expect("a code, filled");
    assert!(code.len() >= 16, "{code}");
    assert_eq!(
        tickets::registration(&handle, &one.id)
            .await?
            .ticket_code
            .as_deref(),
        Some(kept.as_str()),
        "the row that had a code keeps it"
    );
    assert!(
        !xlarge_module_company_events::migrate(&handle).await?,
        "a second bring-forward changes nothing"
    );
    assert_eq!(
        tickets::registration(&handle, &one.id)
            .await?
            .ticket_code
            .as_deref(),
        Some(kept.as_str())
    );
    Ok(())
}

/// A cancelled registration from before the code moved still gives its code
/// to `event_pass`, and the column an alert can read is left empty. Cancelling
/// is final, so that clear is the one update a cancelled row accepts.
#[tokio::test]
async fn a_cancelled_registration_gives_up_its_code_and_stays_cancelled() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let code = "ab".repeat(16);
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE ticket_code ON event_registration TYPE option<string>;
             REMOVE EVENT event_registration_starts_where_it_should ON TABLE event_registration;
             UPDATE _schema_version:company_events SET version = 5, fingerprint = NONE;
             CREATE event_registration SET event = type::record('event', $event),
                 ticket = type::record('event_ticket_type', $ticket), name = 'Old',
                 email = 'old@example.com', price_kurus = 0, state = 'cancelled',
                 ticket_code = $code;",
        )
        .bind(("event", event.clone()))
        .bind(("ticket", free.id.clone()))
        .bind(("code", code.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(
        xlarge_module_company_events::migrate(&handle).await?,
        "an older workspace is brought forward"
    );
    let rows = tickets::registrations(&handle, &event).await?;
    let old = rows
        .iter()
        .find(|row| row.name == "Old")
        .expect("the row is kept");
    assert_eq!(old.state, "cancelled");
    assert_eq!(old.ticket_code.as_deref(), Some(code.as_str()));
    let mut stored = handle
        .conn()
        .query("SELECT VALUE ticket_code FROM event_registration WHERE name = 'Old'")
        .await
        .map_err(AppError::from)?;
    let column: Option<String> = stored.take(0).map_err(AppError::from)?;
    assert!(
        column.is_none(),
        "the readable column is empty, got {column:?}"
    );
    let refused = handle
        .conn()
        .query("UPDATE event_registration SET name = 'Changed' WHERE name = 'Old'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a cancelled registration stays cancelled");
    assert_eq!(refused.code, "company_events.registration_cancelled");
    Ok(())
}

async fn door() -> Result<(Db, Handle, Ctx, String)> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    Ok((db, handle, manager, event))
}

/// A confirmed ticket is checked in once. The row from before this field
/// existed is still that registration, with no check-in time.
#[tokio::test]
async fn a_ticket_is_checked_in_once_at_the_door() -> Result<()> {
    let (_db, handle, manager, event) = door().await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let one =
        tickets::register(&handle, a_registration(&free.id, "Ada", "ada@example.com")).await?;
    let code = one.ticket_code.clone().expect("a code");
    assert!(one.checked_in_at.is_none());

    handle
        .conn()
        .query("UPDATE _schema_version:company_events SET version = 7, fingerprint = NONE;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(xlarge_module_company_events::migrate(&handle).await?);
    let kept = tickets::registration(&handle, &one.id).await?;
    assert_eq!(kept.state, "confirmed");
    assert_eq!(kept.ticket_code.as_deref(), Some(code.as_str()));
    assert!(
        kept.checked_in_at.is_none(),
        "an old row has no check-in time"
    );

    let done = tickets::check_in(&manager, &code).await?;
    assert!(!done.already);
    assert_eq!(done.name, "Ada");
    assert_eq!(done.state, "checked_in");
    assert!(!done.when.is_empty());
    let row = tickets::registration(&handle, &one.id).await?;
    assert_eq!(row.state, "checked_in");
    assert_eq!(row.checked_in_at, Some(done.checked_in_at));
    Ok(())
}

/// A second scan does not check the ticket in again. It says when the first
/// one did, and the door's action carries that sentence.
#[tokio::test]
async fn a_second_scan_says_when_the_ticket_was_checked_in() -> Result<()> {
    let (_db, handle, manager, event) = door().await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let one =
        tickets::register(&handle, a_registration(&free.id, "Ada", "ada@example.com")).await?;
    let code = one.ticket_code.clone().expect("a code");
    let first = tickets::check_in(&manager, &code).await?;
    let second = tickets::check_in(&manager, &code).await?;
    assert!(second.already);
    assert_eq!(second.checked_in_at, first.checked_in_at);
    assert_eq!(second.when, first.when);
    assert_eq!(
        tickets::registration(&handle, &one.id).await?.state,
        "checked_in"
    );

    let mut registry = Registry::new();
    registry.add(xlarge_module_company_events::actions::definitions())?;
    let said = registry
        .call(&manager, "company_events.check_in", json!({ "code": code }))
        .await?;
    assert_eq!(said["said"]["code"], "company_events.already_checked_in");
    assert_eq!(said["said"]["params"]["when"], first.when);
    assert_eq!(said["said"]["params"]["name"], "Ada");
    Ok(())
}

#[tokio::test]
async fn a_cancelled_ticket_is_refused_at_the_door() -> Result<()> {
    let (_db, handle, manager, event) = door().await?;
    let free = tickets::create_ticket_type(&manager, &event, a_ticket("Free", 0, 5)).await?;
    let one =
        tickets::register(&handle, a_registration(&free.id, "Ada", "ada@example.com")).await?;
    let code = one.ticket_code.clone().expect("a code");
    tickets::cancel(&handle, &one.id).await?;
    let refused = tickets::check_in(&manager, &code)
        .await
        .expect_err("a cancelled ticket stays out");
    assert_eq!(refused.code, "company_events.ticket_cancelled");
    assert_eq!(
        tickets::registration(&handle, &one.id).await?.state,
        "cancelled"
    );
    Ok(())
}

#[tokio::test]
async fn an_unpaid_ticket_is_refused_at_the_door() -> Result<()> {
    let (_db, handle, manager, event) = door().await?;
    let paid = tickets::create_ticket_type(&manager, &event, a_ticket("Seat", 1500, 5)).await?;
    let one =
        tickets::register(&handle, a_registration(&paid.id, "Ada", "ada@example.com")).await?;
    assert_eq!(one.state, "pending_payment");
    let code = one.ticket_code.clone().expect("a code");
    let refused = tickets::check_in(&manager, &code)
        .await
        .expect_err("an unpaid ticket stays out");
    assert_eq!(refused.code, "company_events.ticket_unpaid");
    assert_eq!(
        tickets::registration(&handle, &one.id).await?.state,
        "pending_payment"
    );
    Ok(())
}

#[tokio::test]
async fn a_late_payment_cannot_confirm_a_cancelled_events_ticket() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "manager@example.com", Role::Manager).await?;
    let event = an_event(&manager, "Open day").await?;
    let paid =
        tickets::create_ticket_type(&manager, &event, a_ticket("Standard", 25000, 5)).await?;
    let seat = tickets::register(
        &handle,
        a_registration(&paid.id, "Guest", "guest@example.com"),
    )
    .await?;
    let version = agenda::row(&handle, &event).await?.version;
    agenda::cancel(
        &manager,
        xlarge_module_company_events::model::Cancelling {
            id: event,
            version,
            reason: "Weather".into(),
        },
    )
    .await?;
    assert!(tickets::confirm(&handle, &seat.id).await.is_err());
    Ok(())
}
