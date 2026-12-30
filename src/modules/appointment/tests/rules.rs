//! Every rule this module promises (spec 125), with a test that tries to break
//! it: a type's grid read from its days and hours; a slot's capacity taken
//! once and given back by a cancellation; one customer a slot once; a start
//! on the grid and not past; whoever takes it never double booked; booked
//! first, then done, cancelled or a no-show; the portal booking only what it
//! may, a customer seeing only their own; and one workspace's never
//! another's.

use xlarge_module_appointment::booking;
use xlarge_module_appointment::model::{
    Assigning, At, Booking, Cancelling, Filter, NewType, SettingsChange, SlotFilter, TypeChange,
    TypeFilter,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["appointment", "partners"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_appointment::migrate(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn a_customer(handle: &Handle, name: &str) -> Result<String> {
    Ok(xlarge_module_partners::actions::create(
        handle,
        serde_json::from_value(serde_json::json!({ "name": name, "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id)
}

/// A portal session for a customer, as their link opens one.
async fn through_the_portal(db: &Db, handle: &Handle, partner: &str) -> Result<Ctx> {
    let (token, _) = identity::open_portal_session(handle, partner).await?;
    Ctx::open(db, &Store::in_memory(), "acme", &token).await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

/// Thirty minutes, two at once, 09:00 to 12:00 on weekdays.
async fn drop_off(ctx: &Ctx, bookable: bool) -> Result<String> {
    Ok(booking::create_type(
        ctx,
        NewType {
            name: "Sample drop-off".into(),
            minutes: 30,
            capacity: Some(2),
            bookable: Some(bookable),
            weekdays: Some("1-5".into()),
            opens: "09:00".into(),
            closes: "12:00".into(),
        },
    )
    .await?
    .row
    .id)
}

fn at(kind: &str, partner: &str, starts_at: &str, taker: Option<&str>) -> Booking {
    Booking {
        kind: kind.into(),
        partner: partner.into(),
        starts_at: starts_at.into(),
        taker: taker.map(str::to_string),
        note: Some("Brings the samples".into()),
    }
}

fn moved(id: &str, version: i64) -> At {
    At {
        id: id.into(),
        version,
    }
}

#[tokio::test]
async fn a_slot_of_two_is_full_after_two_and_a_cancellation_frees_it() -> Result<()> {
    // Wednesday 14 October 2026, six in the morning.
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let kind = drop_off(&mia, false).await?;
    let (a, b, c) = (
        a_customer(&handle, "Acme Foods").await?,
        a_customer(&handle, "Beta Labs").await?,
        a_customer(&handle, "Cem Dairy").await?,
    );
    let row = booking::type_row(&handle, &kind).await?;
    let thursday = chrono::NaiveDate::from_ymd_opt(2026, 10, 15).expect("a day");
    let slots = booking::slots_of(&mia, &row, thursday).await?;
    // Six half hours from nine to twelve, two places each: twelve.
    assert_eq!(slots.len(), 6);
    assert_eq!(slots.iter().map(|one| one.free).sum::<i64>(), 12);
    let saturday = chrono::NaiveDate::from_ymd_opt(2026, 10, 17).expect("a day");
    assert!(booking::slots_of(&mia, &row, saturday).await?.is_empty());

    // invariant 870, 1116: two at once; the third refused; booked first.
    let first = booking::create(&mia, at(&kind, &a, "2026-10-15T09:00", None)).await?;
    assert_eq!(first.row.state, "booked");
    booking::create(&mia, at(&kind, &b, "2026-10-15T09:00", None)).await?;
    refused_with(
        booking::create(&mia, at(&kind, &c, "2026-10-15T09:00", None)).await,
        "appointment.full",
    );
    let slots = booking::slots_of(&mia, &row, thursday).await?;
    assert_eq!((slots[0].free, slots[0].full), (0, true));
    assert_eq!(slots[1].free, 2);
    // invariant 867: one customer a slot once.
    booking::create(&mia, at(&kind, &a, "2026-10-15T09:30", None)).await?;
    refused_with(
        booking::create(&mia, at(&kind, &a, "2026-10-15T09:30", None)).await,
        "appointment.booked_already",
    );
    // invariant 869: on the grid, and not past.
    refused_with(
        booking::create(&mia, at(&kind, &c, "2026-10-15T09:15", None)).await,
        "appointment.off_the_grid",
    );
    refused_with(
        booking::create(&mia, at(&kind, &c, "2026-10-17T09:00", None)).await,
        "appointment.off_the_grid",
    );
    refused_with(
        booking::create(&mia, at(&kind, &c, "2026-10-12T09:00", None)).await,
        "appointment.in_the_past",
    );
    // invariant 1089: a type there is.
    refused_with(
        booking::create(&mia, at("nothing", &c, "2026-10-15T09:00", None)).await,
        "appointment.no_such_type",
    );

    // invariant 874: a cancellation gives the place back.
    let cancelled = booking::cancel(
        &mia,
        Cancelling {
            id: first.row.id.clone(),
            version: first.row.version,
            reason: Some("The customer asked".into()),
        },
    )
    .await?;
    assert_eq!(
        (
            cancelled.row.state.as_str(),
            cancelled.row.cancelled_by.as_deref()
        ),
        ("cancelled", Some("staff"))
    );
    assert_eq!(booking::slots_of(&mia, &row, thursday).await?[0].free, 1);
    let cems = booking::create(&mia, at(&kind, &c, "2026-10-15T09:00", None)).await?;

    // invariant 1097: done or a no-show from booked only. The version just
    // written still matches, so a second close is "not now", not "stale".
    // A version that has already moved is stale.
    let done = booking::done(&mia, moved(&cems.row.id, cems.row.version)).await?;
    assert_eq!(done.row.state, "done");
    refused_with(
        booking::cancel(
            &mia,
            Cancelling {
                id: cems.row.id.clone(),
                version: done.row.version,
                reason: None,
            },
        )
        .await,
        "appointment.not_now",
    );
    refused_with(
        booking::no_show(&mia, moved(&cems.row.id, cems.row.version)).await,
        "appointment.stale",
    );

    // invariant 1061, 1062: whoever takes it is not double booked; a
    // cancelled one does not count, nor the one being changed.
    let adas = booking::create(
        &mia,
        at(&kind, &b, "2026-10-15T10:00", Some("ada@example.com")),
    )
    .await?;
    refused_with(
        booking::create(
            &mia,
            at(&kind, &c, "2026-10-15T10:00", Some("ada@example.com")),
        )
        .await,
        "appointment.taker_busy",
    );
    let again = booking::assign(
        &mia,
        Assigning {
            id: adas.row.id.clone(),
            version: adas.row.version,
            taker: Some("ada@example.com".into()),
        },
    )
    .await?;
    assert_eq!(again.row.taker_email.as_deref(), Some("ada@example.com"));
    booking::cancel(
        &mia,
        Cancelling {
            id: adas.row.id.clone(),
            version: again.row.version,
            reason: None,
        },
    )
    .await?;
    booking::create(
        &mia,
        at(&kind, &c, "2026-10-15T10:00", Some("ada@example.com")),
    )
    .await?;

    // The day's appointments on the month, not the cancelled ones.
    let month = booking::calendar(
        &mia,
        xlarge_platform::calendar::range(
            serde_json::json!({ "from": "2026-10-01", "to": "2026-10-31" }),
        )?,
    )
    .await?;
    assert_eq!(month["rows"].as_array().expect("rows").len(), 4);
    Ok(())
}

#[tokio::test]
async fn a_customer_books_and_cancels_in_the_portal_and_sees_only_their_own() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let olga = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let kind = drop_off(&olga, false).await?;
    let a = a_customer(&handle, "Acme Foods").await?;
    let b = a_customer(&handle, "Beta Labs").await?;
    let acme = through_the_portal(&db, &handle, &a).await?;
    let beta = through_the_portal(&db, &handle, &b).await?;
    let slot = format!("{kind}@2026-10-15T09:00");

    // invariant 868: nothing while the owner has not turned it on, nor for
    // a type not marked for it.
    assert!(
        booking::portal_slots(&acme, SlotFilter::default())
            .await?
            .is_empty()
    );
    refused_with(
        booking::portal_book(&acme, &slot).await,
        "appointment.not_bookable",
    );
    refused_with(
        booking::set_settings(
            &mia,
            SettingsChange {
                id: None,
                version: 0,
                portal_on: Some(true),
                cancel_hours: None,
            },
        )
        .await,
        "appointment.owner_sets_this",
    );
    booking::set_settings(
        &olga,
        SettingsChange {
            id: None,
            version: 0,
            portal_on: Some(true),
            cancel_hours: None,
        },
    )
    .await?;
    refused_with(
        booking::portal_book(&acme, &slot).await,
        "appointment.not_bookable",
    );
    let row = booking::type_row(&handle, &kind).await?;
    booking::update_type(
        &olga,
        TypeChange {
            id: kind.clone(),
            version: row.version,
            name: None,
            capacity: None,
            bookable: Some(true),
            weekdays: None,
            opens: None,
            closes: None,
            archived: None,
        },
    )
    .await?;
    let open = booking::portal_slots(&acme, SlotFilter::default()).await?;
    assert!(open.iter().all(|one| one.open), "only open times");
    assert!(open.iter().any(|one| one.id == slot), "{open:?}");

    // invariant 869: a time off the grid refused in the portal too.
    refused_with(
        booking::portal_book(&acme, &format!("{kind}@2026-10-15T09:10")).await,
        "appointment.off_the_grid",
    );
    let booked = booking::portal_book(&acme, &slot).await?;
    assert!(booked.row.from_portal);
    assert_eq!((booked.row.taker_email, booked.row.note), (None, None));
    // Today's at nine is within the owner's day: too late to cancel.
    let soon = booking::portal_book(&acme, &format!("{kind}@2026-10-14T09:00")).await?;
    let screen =
        xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/portal_appointment.toml"))
            .expect("valid screen");
    let cancel = screen
        .components
        .iter()
        .find(|c| c.id == "cancel")
        .expect("screen control");
    for (id, allowed) in [(&soon.row.id, false), (&booked.row.id, true)] {
        let view = booking::portal_appointment(&acme, id).await?;
        let data = serde_json::json!({"appointment": view});
        assert_eq!(
            data.pointer(cancel.properties["when"].as_str().expect("visibility path")),
            Some(&serde_json::json!(allowed))
        );
    }
    refused_with(
        booking::portal_cancel(&acme, moved(&soon.row.id, soon.row.version)).await,
        "appointment.too_late",
    );

    // invariant 866: another customer sees none of these.
    assert!(
        booking::portal_appointments(&beta, &xlarge_platform::page::Page::default())
            .await?
            .rows
            .is_empty()
    );
    refused_with(
        booking::portal_appointment(&beta, &booked.row.id).await,
        "appointment.no_such_appointment",
    );
    refused_with(
        booking::portal_cancel(&beta, moved(&booked.row.id, booked.row.version)).await,
        "appointment.no_such_appointment",
    );
    assert_eq!(
        booking::portal_appointments(&acme, &xlarge_platform::page::Page::default())
            .await?
            .rows
            .len(),
        2
    );
    let cancelled =
        booking::portal_cancel(&acme, moved(&booked.row.id, booked.row.version)).await?;
    assert_eq!(
        (
            cancelled.row.state.as_str(),
            cancelled.row.cancelled_by.as_deref()
        ),
        ("cancelled", Some("customer"))
    );
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_appointments_are_another_s_never() -> Result<()> {
    // invariant 1110: another workspace sees none of the types or the
    // appointments, and books nothing on another's type.
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let kind = drop_off(&mia, true).await?;
    let a = a_customer(&handle, "Acme Foods").await?;
    let made = booking::create(&mia, at(&kind, &a, "2026-10-15T09:00", None)).await?;
    let other = workspace(&db, "globex").await?;
    let sam = signed_in(&db, &other, "globex", "sam@example.com", Role::Owner).await?;
    let theirs = a_customer(&other, "Globex Partner").await?;
    assert!(
        booking::kinds(&other, TypeFilter::default())
            .await?
            .rows
            .is_empty()
    );
    refused_with(
        booking::appointment(&sam, &made.row.id).await,
        "appointment.no_such_appointment",
    );
    refused_with(
        booking::create(&sam, at(&kind, &theirs, "2026-10-15T09:00", None)).await,
        "appointment.no_such_type",
    );
    Ok(())
}

/// The diary is soonest first across pages. A booking made first for a later
/// day must not sit on page one ahead of one made afterwards for tomorrow.
#[tokio::test]
async fn the_diary_pages_by_when_they_start() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let kind = drop_off(&mia, false).await?;
    let later_customer = a_customer(&handle, "Later Foods").await?;
    let sooner_customer = a_customer(&handle, "Sooner Labs").await?;
    let later = booking::create(&mia, at(&kind, &later_customer, "2026-10-16T09:00", None)).await?;
    let sooner =
        booking::create(&mia, at(&kind, &sooner_customer, "2026-10-15T09:00", None)).await?;
    let first = booking::list(
        &mia,
        Filter {
            limit: Some(1),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(first.rows.len(), 1, "{first:?}");
    assert_eq!(first.rows[0].row.id, sooner.row.id);
    let second = booking::list(
        &mia,
        Filter {
            limit: Some(1),
            cursor: first.next_cursor,
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(second.rows.len(), 1, "{second:?}");
    assert_eq!(second.rows[0].row.id, later.row.id);
    assert!(second.next_cursor.is_none());
    Ok(())
}

fn refused_on(found: Result<impl std::fmt::Debug>, code: &str, field: &str) {
    match found {
        Err(err) => {
            assert_eq!(err.code, code, "{err:?}");
            assert_eq!(err.field.as_deref(), Some(field), "{err:?}");
        }
        Ok(answer) => panic!("expected {code} on {field}, got {answer:?}"),
    }
}

/// A note over 1000 characters and a reason over 500 are refused before the
/// write, naming the field, rather than as a database value error.
#[tokio::test]
async fn a_note_and_a_reason_are_refused_when_they_are_too_long() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let kind = drop_off(&mia, false).await?;
    let customer = a_customer(&handle, "Acme Foods").await?;
    let mut too_long = at(&kind, &customer, "2026-10-15T09:00", None);
    too_long.note = Some("n".repeat(1001));
    refused_on(
        booking::create(&mia, too_long).await,
        "appointment.too_long",
        "note",
    );
    let mut kept = at(&kind, &customer, "2026-10-15T09:00", None);
    kept.note = Some("n".repeat(1000));
    let made = booking::create(&mia, kept).await?;
    assert_eq!(
        made.row
            .note
            .as_deref()
            .map(str::chars)
            .map(Iterator::count),
        Some(1000)
    );
    refused_on(
        booking::cancel(
            &mia,
            Cancelling {
                id: made.row.id.clone(),
                version: made.row.version,
                reason: Some("r".repeat(501)),
            },
        )
        .await,
        "appointment.too_long",
        "reason",
    );
    assert_eq!(
        booking::appointment(&mia, &made.row.id).await?.row.state,
        "booked"
    );
    let cancelled = booking::cancel(
        &mia,
        Cancelling {
            id: made.row.id,
            version: made.row.version,
            reason: Some("r".repeat(500)),
        },
    )
    .await?;
    assert_eq!(
        cancelled
            .row
            .reason
            .as_deref()
            .map(str::chars)
            .map(Iterator::count),
        Some(500)
    );
    Ok(())
}

/// The customer's own list is a page, latest first. The one after the page
/// is the next page, not dropped at a fixed two hundred.
#[tokio::test]
async fn a_customer_s_appointments_are_a_page() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let kind = drop_off(&mia, true).await?;
    let customer = a_customer(&handle, "Acme Foods").await?;
    let sooner = booking::create(&mia, at(&kind, &customer, "2026-10-15T09:00", None)).await?;
    let later = booking::create(&mia, at(&kind, &customer, "2026-10-16T09:00", None)).await?;
    let portal = through_the_portal(&db, &handle, &customer).await?;
    let one = xlarge_platform::page::Page {
        limit: Some(1),
        ..xlarge_platform::page::Page::default()
    };
    let first = booking::portal_appointments(&portal, &one).await?;
    assert_eq!(first.rows.len(), 1, "{first:?}");
    assert_eq!(first.rows[0].row.id, later.row.id);
    let second = booking::portal_appointments(
        &portal,
        &xlarge_platform::page::Page {
            limit: Some(1),
            cursor: first.next_cursor,
            ..xlarge_platform::page::Page::default()
        },
    )
    .await?;
    assert_eq!(second.rows.len(), 1, "{second:?}");
    assert_eq!(second.rows[0].row.id, sooner.row.id);
    assert!(second.next_cursor.is_none());
    Ok(())
}

/// A bookable type past the first page of kinds is still offered: the slot
/// list and the portal do not stop at that page.
#[tokio::test]
async fn a_type_past_the_first_page_is_still_offered() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T06:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let olga = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let kept = booking::create_type(
        &olga,
        NewType {
            name: "The one past the page".into(),
            minutes: 30,
            capacity: Some(1),
            bookable: Some(true),
            weekdays: Some("1-5".into()),
            opens: "09:00".into(),
            closes: "10:00".into(),
        },
    )
    .await?;
    for n in 0..50 {
        let parked = booking::create_type(
            &olga,
            NewType {
                name: format!("Parked {n}"),
                minutes: 30,
                capacity: Some(1),
                bookable: Some(false),
                weekdays: Some("1-5".into()),
                opens: "09:00".into(),
                closes: "10:00".into(),
            },
        )
        .await?;
        booking::update_type(
            &olga,
            TypeChange {
                id: parked.row.id,
                version: parked.row.version,
                name: None,
                capacity: None,
                bookable: None,
                weekdays: None,
                opens: None,
                closes: None,
                archived: Some(true),
            },
        )
        .await?;
    }
    let first = booking::kinds(&handle, TypeFilter::default()).await?;
    assert!(
        first.next_cursor.is_some(),
        "the kept type has to sit past the first page"
    );
    assert!(first.rows.iter().all(|kind| kind.row.id != kept.row.id));
    let offered = booking::slots(&olga, SlotFilter::default(), false).await?;
    assert!(
        offered.iter().any(|slot| slot.kind == kept.row.id),
        "the staff slot list missed the type past the first page: {offered:?}"
    );
    booking::set_settings(
        &olga,
        SettingsChange {
            id: None,
            version: 0,
            portal_on: Some(true),
            cancel_hours: None,
        },
    )
    .await?;
    let customer = a_customer(&handle, "Acme Foods").await?;
    let portal = through_the_portal(&db, &handle, &customer).await?;
    let kinds = booking::portal_kinds(&portal).await?;
    assert!(
        kinds.rows.iter().any(|kind| kind.row.id == kept.row.id),
        "the portal's types missed the one past the first page"
    );
    let open = booking::portal_slots(&portal, SlotFilter::default()).await?;
    assert!(
        open.iter().any(|slot| slot.kind == kept.row.id),
        "the portal's slots missed the type past the first page"
    );
    Ok(())
}
