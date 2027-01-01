//! Booths booked one by one (spec 190).

use xlarge_module_company_events::agenda;
use xlarge_module_company_events::booths;
use xlarge_module_company_events::exhibit;
use xlarge_module_company_events::model::{BookAsk, NewBooth, NewBoothSpot, NewEvent};
use xlarge_module_payment::engine::{self, Step};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::published;
use xlarge_module_payment::settings;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant;

/// Before the June 2027 event, and fixed so an abandoned hold is a fact about
/// the fixture rather than about the day the test runs.
const FIXED_NOW: &str = "2026-12-01T09:00:00Z";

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
            base_currency: Some("TRY".into()),
            state: None,
        },
    )
    .await?;
    for module in [
        "company_events",
        "teams",
        "employees",
        "departments",
        "payment",
    ] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_teams::migrate(&handle).await?;
    xlarge_module_company_events::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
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

fn meeting(title: &str) -> NewEvent {
    NewEvent {
        title: title.into(),
        starts_at: Some("2027-06-01T09:30".into()),
        ends_at: Some("2027-06-01T17:00".into()),
        day: None,
        place: Some("Hall".into()),
        note: None,
        audience: None,
        department: None,
        team: None,
        event_type: None,
    }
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

pub(crate) async fn demo(db: &Db, key: &str) -> Result<Ctx> {
    plan::keep(db, key, trial()).await?;
    let ctx = Ctx::system(db, &Store::in_memory(), key).await?;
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

#[tokio::test]
async fn two_bookings_cannot_hold_one_booth_and_a_paid_one_uses_the_engine() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    engine::clear_script();
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let payer = demo(&db, "acme").await?;
    let event = agenda::create(&manager, meeting("Open day")).await?;
    let free_type = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.row.id.clone(),
            name: "Shell".into(),
            price_kurus: 0,
            count: 1,
        },
    )
    .await?;
    let paid_type = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.row.id.clone(),
            name: "Island".into(),
            price_kurus: 150_000,
            count: 1,
        },
    )
    .await?;
    let free = booths::add_spot(
        &manager,
        NewBoothSpot {
            id: event.row.id.clone(),
            booth_type: free_type.id.clone(),
            name: "A1".into(),
        },
    )
    .await?;
    assert_eq!(free.state, "free");
    assert_eq!(free.price_kurus, 0);
    let again = booths::add_spot(
        &manager,
        NewBoothSpot {
            id: event.row.id.clone(),
            booth_type: free_type.id,
            name: "A2".into(),
        },
    )
    .await;
    assert_eq!(
        again.expect_err("the type has one booth").code,
        "company_events.booths_of_type_full"
    );

    let paid = booths::add_spot(
        &manager,
        NewBoothSpot {
            id: event.row.id.clone(),
            booth_type: paid_type.id,
            name: "B1".into(),
        },
    )
    .await?;
    assert_eq!(paid.price_kurus, 150_000);

    let mut work = Vec::new();
    for n in 0..2 {
        let own = handle.own_session().await?;
        let booth = free.id.clone();
        work.push(tokio::spawn(async move {
            booths::claim(
                &own,
                &booth,
                &format!("Person {n}"),
                &format!("p{n}@example.com"),
            )
            .await
        }));
    }
    let mut booked = 0;
    let mut held = 0;
    for task in work {
        match task.await.expect("the task ran") {
            Ok(one) if one.state == "booked" => booked += 1,
            Err(err) if err.code == "company_events.booth_held" => held += 1,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!((booked, held), (1, 1));
    let spot = booths::spots(&handle, &event.row.id)
        .await?
        .into_iter()
        .find(|spot| spot.id == free.id)
        .expect("the booth");
    assert_eq!(spot.state, "booked");

    let refused = handle
        .conn()
        .query(
            "CREATE event_booth_booking SET event = type::record('event', $event),
                 booth = type::record('event_booth', $booth), name = 'Raw',
                 email = 'raw@example.com', price_kurus = 0, state = 'booked'",
        )
        .bind(("event", event.row.id.clone()))
        .bind(("booth", free.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .expect_err("the booth is held")
        .to_string();
    assert!(refused.contains("company_events.booth_held"), "{refused}");

    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let failed = booths::book(
        &payer,
        &paid.id,
        BookAsk {
            name: "Ada".into(),
            email: "ada@example.com".into(),
            provider: "demo".into(),
            payer: None,
            callback: None,
        },
    )
    .await;
    assert_eq!(
        failed.expect_err("the payment failed").code,
        "company_events.booths.payment_failed"
    );
    let freed = booths::spots(&handle, &event.row.id)
        .await?
        .into_iter()
        .find(|spot| spot.id == paid.id)
        .expect("the paid booth");
    assert_eq!(freed.state, "free");

    engine::clear_script();
    let done = booths::book(
        &payer,
        &paid.id,
        BookAsk {
            name: "Bea".into(),
            email: "bea@example.com".into(),
            provider: "demo".into(),
            payer: None,
            callback: None,
        },
    )
    .await?;
    assert_eq!(done.state, "booked");
    assert_eq!(done.price_kurus, 150_000);
    let payment = done.payment.expect("the attempt");
    let opened = published::opened(&payer, &payment).await?;
    assert_eq!(opened.document_kind, "event_booth");
    assert_eq!(opened.document_id, done.id);
    assert_eq!(opened.amount_kurus, 150_000);
    assert_eq!(opened.state, "done");
    let second = booths::book(
        &payer,
        &paid.id,
        BookAsk {
            name: "Cem".into(),
            email: "cem@example.com".into(),
            provider: "demo".into(),
            payer: None,
            callback: None,
        },
    )
    .await;
    assert_eq!(
        second.expect_err("already held").code,
        "company_events.booth_held"
    );

    let page = booths::listed(&manager, &event.row.id)
        .await?
        .expect("a page");
    let html = booths::list_html("en", &page, Some("company_events.booths.done"));
    assert!(html.contains("Book a booth"), "{html}");
    assert!(html.contains("The booth is booked."), "{html}");
    assert!(html.contains("A1"), "{html}");
    assert!(html.contains("B1"), "{html}");
    assert!(!html.contains("name=\"booth\""), "{html}");
    // turkish-on-purpose: Check the translated booth button and booking status.
    let turkish = booths::list_html("tr", &page, None);
    assert!(turkish.contains("Stand ayırt"), "{turkish}");
    assert!(turkish.contains("Tutuldu"), "{turkish}");
    let german = booths::list_html("de", &page, None);
    assert!(german.contains("Stand buchen"), "{german}");
    assert!(german.contains("Gebucht"), "{german}");
    xlarge_module_company_events::extend(&handle).await?;
    engine::refund(&payer, &payment, 150_000).await?;
    assert!(
        booths::spots(&handle, &event.row.id)
            .await?
            .iter()
            .any(|s| s.id == paid.id && s.state == "free")
    );
    assert!(
        booths::list_html(
            "en",
            &booths::listed(&manager, &event.row.id)
                .await?
                .expect("paid purchase"),
            None
        )
        .contains("name=\"booth\"")
    );
    let again = booths::book(
        &payer,
        &paid.id,
        BookAsk {
            name: "Bea".into(),
            email: "bea@example.com".into(),
            provider: "demo".into(),
            payer: None,
            callback: None,
        },
    )
    .await?;
    assert_eq!(again.state, "booked");
    assert_ne!(again.payment.as_deref(), Some(payment.as_str()));
    Ok(())
}

#[tokio::test]
async fn an_older_booth_type_is_kept_when_spots_arrive() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = agenda::create(&manager, meeting("Open day")).await?;
    let kind = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.row.id.clone(),
            name: "Shell".into(),
            price_kurus: 250_000,
            count: 4,
        },
    )
    .await?;
    handle
        .conn()
        .query("UPDATE _schema_version:company_events SET version = 15, fingerprint = NONE;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(
        xlarge_module_company_events::migrate(&handle).await?,
        "an older workspace is brought forward"
    );
    let still = exhibit::booths(&handle, &event.row.id).await?;
    assert_eq!(still.len(), 1);
    assert_eq!(still[0].id, kind.id);
    assert_eq!(still[0].price_kurus, 250_000);
    assert_eq!(still[0].count, 4);
    let spot = booths::add_spot(
        &manager,
        NewBoothSpot {
            id: event.row.id,
            booth_type: kind.id,
            name: "A1".into(),
        },
    )
    .await?;
    assert_eq!(spot.state, "free");
    assert_eq!(spot.price_kurus, 250_000);
    Ok(())
}

/// A paid booth that nobody pays for is free again. The form asks for the
/// buyer before that booking starts.
#[tokio::test]
async fn an_abandoned_booth_is_released_and_the_form_asks_for_the_buyer() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = agenda::create(&manager, meeting("Open day")).await?;
    let kind = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.row.id.clone(),
            name: "Island".into(),
            price_kurus: 150_000,
            count: 1,
        },
    )
    .await?;
    let spot = booths::add_spot(
        &manager,
        NewBoothSpot {
            id: event.row.id.clone(),
            booth_type: kind.id,
            name: "B1".into(),
        },
    )
    .await?;
    let mut page = booths::listed(&manager, &event.row.id)
        .await?
        .expect("a page");
    assert!(page.providers.is_empty());
    page.providers.push("iyzico");
    let html = booths::list_html("en", &page, None);
    assert!(html.contains("name=\"payer_name\""), "{html}");
    assert!(html.contains("name=\"identity_number\""), "{html}");
    // turkish-on-purpose: Check the buyer field label on the Turkish form.
    assert!(
        booths::list_html("tr", &page, None).contains("Kimlik numarası"),
        "the buyer fields are in Turkish too"
    );
    assert!(!html.contains("Pay now"), "no page until a booking");

    let held = booths::claim(&handle, &spot.id, "Ada", "ada@example.com").await?;
    assert_eq!(held.state, "pending_payment");
    assert!(held.payment.is_none());
    let freed =
        booths::release_before(&manager, handle.now() + chrono::Duration::minutes(1)).await?;
    assert_eq!(freed, 1);
    let spot = booths::spots(&handle, &event.row.id)
        .await?
        .into_iter()
        .find(|one| one.id == spot.id)
        .expect("the booth");
    assert_eq!(spot.state, "free");
    let again =
        booths::release_before(&manager, handle.now() + chrono::Duration::minutes(1)).await?;
    assert_eq!(again, 0, "a second pass frees nothing");
    Ok(())
}

#[tokio::test]
async fn booths_follow_the_payment_after_it_is_off() -> Result<()> {
    check_holds(false).await
}

#[tokio::test]
async fn booths_keep_an_unreadable_hold_and_process_the_rest() -> Result<()> {
    check_holds(true).await
}

async fn check_holds(missing: bool) -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ctx = demo(&db, "acme").await?;
    let event = agenda::create(&manager, meeting("Open day")).await?.row.id;
    let kind = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.clone(),
            name: "Hall".into(),
            price_kurus: 1500,
            count: 4,
        },
    )
    .await?;
    let mut ids = Vec::new();
    for state in ["missing", "done", "failed", "pending"] {
        if state == "missing" && !missing {
            continue;
        }
        let email = format!("{state}@example.com");
        let spot = booths::add_spot(
            &manager,
            NewBoothSpot {
                id: event.clone(),
                booth_type: kind.id.clone(),
                name: state.into(),
            },
        )
        .await?;
        let held = booths::claim(&handle, &spot.id, state, &email).await?;
        let payment = engine::begin(&ctx, "demo", "event_booth", &held.id, 1500, "TRY").await?;
        handle
            .guarded("UPDATE type::record('event_booth_booking', $id) SET payment = $payment;")
            .bind("id", held.id)
            .bind("payment", payment.id.clone())
            .run()
            .await?;
        if state == "missing" {
            handle
                .guarded("DELETE type::record('payment_transaction', $id);")
                .bind("id", payment.id.clone())
                .run()
                .await?;
            ids.push(spot.id);
            continue;
        }
        if state != "pending" {
            handle.guarded("UPDATE type::record('payment_transaction', $id) SET state = $state, version += 1;")
                .bind("id",payment.id.clone()).bind("state",state).run().await?;
        }
        assert_eq!(engine::opened(&ctx, &payment.id).await?.state, state);
        ids.push(spot.id);
    }
    xlarge_platform::entitlement::revoke(&db, "acme", "payment").await?;
    let off = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let cutoff = handle.now() + chrono::Duration::hours(1);
    if missing {
        let err = booths::release_before(&off, cutoff)
            .await
            .expect_err("missing payment");
        assert_eq!(err.code, "payment.cannot_move");
    } else {
        assert_eq!(booths::release_before(&off, cutoff).await?, 1);
        assert_eq!(booths::release_before(&off, cutoff).await?, 0);
    }
    let list = booths::listed(&off, &event)
        .await?
        .expect("published event");
    assert!(list.providers.is_empty());
    if missing {
        let id = ids.remove(0);
        assert_eq!(
            list.spots
                .iter()
                .find(|s| s.id == id)
                .expect("held booth")
                .state,
            "reserved"
        );
    }
    for (id, state) in ids.iter().zip(["booked", "free", "reserved"]) {
        assert_eq!(
            list.spots
                .iter()
                .find(|s| &s.id == id)
                .expect("listed booth")
                .state,
            state
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_cancelled_event_keeps_its_booth_transfer_for_review() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = agenda::create(&manager, meeting("Open day")).await?.row;
    let kind = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.id.clone(),
            name: "Hall".into(),
            price_kurus: 1500,
            count: 1,
        },
    )
    .await?;
    let spot = booths::add_spot(
        &manager,
        NewBoothSpot {
            id: event.id.clone(),
            booth_type: kind.id,
            name: "North".into(),
        },
    )
    .await?;
    let held = booths::claim(&handle, &spot.id, "One", "one@example.com").await?;
    handle.guarded("CREATE payment_transaction:held SET document_kind='event_booth',document_id=$booking,provider='transfer',amount_kurus=1500,currency='TRY',link='held';
        UPDATE type::record('event_booth_booking',$booking) SET payment='held'")
        .bind("booking",held.id).run().await?;
    agenda::cancel(
        &manager,
        xlarge_module_company_events::model::Cancelling {
            id: event.id,
            version: event.version,
            reason: "Weather".into(),
        },
    )
    .await?;
    let confirm = async {
        for hook in xlarge_module_company_events::hooks::definitions() {
            if hook.action == "payment.confirm"
                && matches!(hook.when, xlarge_platform::registry::When::Before)
            {
                (hook.handler)(manager.clone(), serde_json::json!({"id":"held"}), None).await?;
            }
        }
        engine::confirm(&manager, "held").await
    };
    let paid = confirm.await?;
    assert_eq!(paid.state, "done");
    let hook = xlarge_module_company_events::hooks::definitions()
        .into_iter()
        .find(|h| h.name == "company_events.transfer_confirms")
        .unwrap();
    let _ = (hook.handler)(
        manager.clone(),
        serde_json::json!({}),
        Some(serde_json::json!(paid)),
    )
    .await;
    engine::confirm(&manager, "held").await?;
    let listed = engine::look_at(&manager).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].why, "payment.booth_unconfirmed");
    let booked: Vec<String> = handle
        .conn()
        .query("SELECT VALUE state FROM event_booth_booking WHERE state='booked'")
        .await?
        .take(0)?;
    assert!(booked.is_empty());
    Ok(())
}

/// iyzico's notice, the buyer coming back and the pass can bring the same
/// payment at once: each of them hears that the booth is booked.
#[tokio::test]
async fn a_payment_told_by_several_at_once_books_its_booth_for_all_of_them() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = agenda::create(&manager, meeting("Open day")).await?.row.id;
    let kind = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.clone(),
            name: "Hall".into(),
            price_kurus: 1500,
            count: 5,
        },
    )
    .await?;
    for name in ["a", "b", "c", "d", "e"] {
        let spot = booths::add_spot(
            &manager,
            NewBoothSpot {
                id: event.clone(),
                booth_type: kind.id.clone(),
                name: name.into(),
            },
        )
        .await?;
        let held = booths::claim(&handle, &spot.id, name, "one@example.com")
            .await?
            .id;
        handle
            .guarded(
                "CREATE type::record('payment_transaction', $name) SET document_kind = 'event_booth',
                     document_id = $booking, provider = 'iyzico', amount_kurus = 1500,
                     currency = 'TRY', link = $name, state = 'done';
                 UPDATE type::record('event_booth_booking', $booking) SET payment = $name;",
            )
            .bind("name", name)
            .bind("booking", held.clone())
            .run()
            .await?;
        let told = tokio::join!(
            booths::confirm_paid(&handle, &held),
            booths::confirm_paid(&handle, &held),
            booths::confirm_paid(&handle, &held),
            booths::confirm_paid(&handle, &held),
        );
        for one in [told.0, told.1, told.2, told.3] {
            assert_eq!(one?.state, "booked", "{name}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn old_booth_transfers_book_only_a_free_spot_after_fifteen_minutes() -> Result<()> {
    let db = fresh().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let event = agenda::create(&manager, meeting("Open day")).await?.row.id;
    let kind = exhibit::add_booth(
        &manager,
        NewBooth {
            id: event.clone(),
            name: "Hall".into(),
            price_kurus: 1500,
            count: 4,
        },
    )
    .await?;
    let mut ids = vec![];
    for name in ["confirm", "stop", "refuse", "taken"] {
        let spot = booths::add_spot(
            &manager,
            NewBoothSpot {
                id: event.clone(),
                booth_type: kind.id.clone(),
                name: name.into(),
            },
        )
        .await?;
        let held = booths::claim(&handle, &spot.id, name, "one@example.com").await?;
        handle.guarded(
            "CREATE type::record('payment_transaction', $name) SET document_kind = 'event_booth',
                 document_id = $booking, provider = 'transfer', amount_kurus = 1500,
                 currency = 'TRY', link = $name, created_at = <datetime>$opened;
             UPDATE type::record('event_booth_booking', $booking) SET payment = $name;"
        )
        .bind("opened", manager.now())
        .bind("name", name)
        .bind("booking", held.id)
        .run()
        .await?;
        ids.push(spot.id);
    }
    db.set_clock(Clock::Fixed(manager.now() + chrono::Duration::minutes(15)));
    assert_eq!(booths::release_abandoned(&manager).await?, 0);
    engine::confirm(&manager, "stop").await?;
    handle
        .guarded("UPDATE payment_transaction:refuse SET state='failed',version+=1")
        .run()
        .await?;
    db.set_clock(Clock::Fixed(manager.now() + chrono::Duration::seconds(1)));
    assert_eq!(booths::release_abandoned(&manager).await?, 3);
    booths::claim(&handle, &ids[3], "Another", "two@example.com").await?;
    db.advance_days(8);
    let paid = engine::confirm(&manager, "confirm").await?;
    let hook = xlarge_module_company_events::hooks::definitions()
        .into_iter()
        .find(|h| h.name == "company_events.transfer_confirms")
        .expect("transfer hook");
    (hook.handler)(
        manager.clone(),
        serde_json::json!({}),
        Some(serde_json::json!(paid)),
    )
    .await?;
    let state = |id: &str| {
        let id = id.to_owned();
        let handle = &handle;
        let event = &event;
        async move {
            booths::spots(handle, event)
                .await
                .unwrap()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap()
                .state
        }
    };
    assert_eq!(state(&ids[0]).await, "booked");
    assert_eq!(state(&ids[1]).await, "booked");
    assert_eq!(state(&ids[2]).await, "free");
    assert!(engine::look_at(&manager).await?.is_empty());
    let taken = engine::confirm(&manager, "taken").await?;
    let _ = (hook.handler)(
        manager.clone(),
        serde_json::json!({}),
        Some(serde_json::json!(taken)),
    )
    .await;
    assert_eq!(state(&ids[3]).await, "reserved");
    let review = engine::look_at(&manager).await?;
    assert_eq!(review.len(), 1);
    assert_eq!(review[0].order, "taken");
    assert_eq!(review[0].why, "payment.booth_unconfirmed");
    assert!(review[0].may_be_dealt_with);
    Ok(())
}
