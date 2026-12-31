//! Every rule this module promises (spec 124), with a test that tries to break
//! it: a meeting held from planned only, at the version read, with its
//! minutes; who attends each once; action items closed with their day and
//! reopened without it, their open count read, deleted only while open and a
//! second deletion no fault; overdue on the person's bell once; a
//! cancellation told and final; and one workspace's never another's.

use xlarge_module_meetings::model::{
    ActionAt, ActionFilter, Cancelling, Holding, Inviting, MeetingChange, MeetingFilter, NewAction,
    NewMeeting,
};
use xlarge_module_meetings::register;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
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
    xlarge_platform::entitlement::grant(db, key, "meetings", None, None).await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_meetings::migrate(&handle).await?;
    xlarge_module_meetings::seed(&handle).await?;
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

async fn at(db: &Db, handle: &Handle, instant: &str, email: &str) -> Result<Ctx> {
    let later = db
        .clone()
        .with_clock(Clock::fixed(instant).expect("an instant"));
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(&later, &Store::in_memory(), "acme", &grant.token).await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

async fn told(handle: &Handle, user: &str) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE code FROM notification WHERE user = $user ORDER BY code")
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let codes: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(codes)
}

async fn a_meeting(ctx: &Ctx, title: &str, starts_at: &str) -> Result<String> {
    let made = register::create(
        ctx,
        NewMeeting {
            title: title.into(),
            starts_at: starts_at.into(),
            ends_at: None,
            place: Some("Room 2".into()),
            agenda: Some("The audit plan".into()),
        },
    )
    .await?;
    Ok(made.row.id)
}

fn invite(id: &str, person: &str) -> Inviting {
    Inviting {
        id: id.into(),
        person: person.into(),
    }
}

fn given(id: &str, person: &str, due_on: &str, text: &str) -> NewAction {
    NewAction {
        id: id.into(),
        person: person.into(),
        due_on: due_on.into(),
        text: text.into(),
    }
}

#[tokio::test]
async fn a_meeting_of_three_is_held_with_its_minutes_and_its_action_items_kept() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let bob = signed_in(&db, &handle, "acme", "bob@example.com", Role::Staff).await?;
    let id = a_meeting(&mia, "Weekly quality review", "2026-10-15T09:30").await?;
    let first = register::meeting(&mia, &id).await?;
    assert!(
        first.row.code.starts_with("TOP-2026-"),
        "{}",
        first.row.code
    );
    assert_eq!(first.row.state, "planned");
    // Who attends: each once, whoever organised it among them.
    register::invite(&mia, invite(&id, "ada@example.com")).await?;
    register::invite(&mia, invite(&id, "bob@example.com")).await?;
    let three = register::invite(&mia, invite(&id, "ADA@example.com")).await?;
    assert_eq!(three.attendees.len(), 3);
    refused_with(
        register::uninvite(&mia, invite(&id, "mia@example.com")).await,
        "meetings.organiser_attends",
    );
    refused_with(
        register::invite(&ada, invite(&id, "bob@example.com")).await,
        "meetings.not_yours",
    );
    assert!(on_the_month(&mia, "2026-10-15").await?, "on the month");

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/meeting.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let other = signed_in(&db, &handle, "acme", "writer@example.com", Role::Operator).await?;
    let data = serde_json::json!({"meeting":register::meeting(&other,&id).await?});
    for field in ["invite", "uninvite", "hold", "cancel", "add_action"] {
        assert_eq!(
            data.pointer(control(field)["when"].as_str().expect("visibility")),
            Some(&serde_json::json!(false))
        );
    }
    // invariant 899, 959: held from planned only, at the version read, with
    // its minutes.
    refused_with(
        register::hold(
            &mia,
            Holding {
                id: id.clone(),
                version: three.row.version,
                minutes: "  ".into(),
            },
        )
        .await,
        "meetings.minutes_needed",
    );
    refused_with(
        register::hold(
            &mia,
            Holding {
                id: id.clone(),
                version: three.row.version - 1,
                minutes: "The audit moves to November.".into(),
            },
        )
        .await,
        "meetings.stale",
    );
    let held = register::hold(
        &mia,
        Holding {
            id: id.clone(),
            version: three.row.version,
            minutes: "The audit moves to November.".into(),
        },
    )
    .await?;
    assert_eq!(held.row.state, "held");
    for (meeting, plan, action, removable) in [
        (&first, true, true, 0),
        (&three, true, true, 2),
        (&held, false, true, 0),
    ] {
        let data = serde_json::json!({"meeting":meeting});
        for (id, allowed) in [
            ("invite", plan),
            ("uninvite", removable > 0),
            ("hold", plan),
            ("cancel", plan),
            ("add_action", action),
        ] {
            assert_eq!(
                data.pointer(control(id)["when"].as_str().expect("visibility")),
                Some(&serde_json::json!(allowed)),
                "{id}"
            );
        }
        let choices = data
            .pointer(
                control("uninvite_person")["options_at"]
                    .as_str()
                    .expect("choices"),
            )
            .and_then(|v| v.as_array())
            .expect("guests");
        assert_eq!(choices.len(), removable);
        assert!(choices.iter().all(|c| c["person"] != mia.actor()));
    }

    refused_with(
        register::cancel(
            &mia,
            Cancelling {
                id: id.clone(),
                version: held.row.version,
                reason: "Too late".into(),
            },
        )
        .await,
        "meetings.stale",
    );
    refused_with(
        register::update(
            &mia,
            MeetingChange {
                id: id.clone(),
                version: held.row.version,
                title: Some("Renamed".into()),
                place: None,
                agenda: None,
                minutes: None,
            },
        )
        .await,
        "meetings.not_planned",
    );

    // Two action items; the open ones counted from them (901).
    register::add_action(
        &mia,
        given(&id, "ada@example.com", "2026-10-20", "Send the audit plan"),
    )
    .await?;
    let both = register::add_action(
        &mia,
        given(&id, "bob@example.com", "2026-10-16", "Book the auditor"),
    )
    .await?;
    assert_eq!(both.row.open_actions, 2);
    let adas = both
        .actions
        .iter()
        .find(|one| one.row.email.as_deref() == Some("ada@example.com"))
        .expect("Ada's")
        .row
        .clone();
    let bobs = both
        .actions
        .iter()
        .find(|one| one.row.email.as_deref() == Some("bob@example.com"))
        .expect("Bob's")
        .row
        .clone();
    // invariant 960: closed with its day, reopened without it; by its person.
    refused_with(
        register::close_action(
            &bob,
            ActionAt {
                id: adas.id.clone(),
                version: adas.version,
            },
        )
        .await,
        "meetings.not_yours",
    );
    let closed = register::close_action(
        &ada,
        ActionAt {
            id: adas.id.clone(),
            version: adas.version,
        },
    )
    .await?;
    assert_eq!(
        (closed.row.state.as_str(), closed.row.closed_on.as_deref()),
        ("closed", Some("2026-10-14"))
    );
    assert_eq!(register::meeting(&mia, &id).await?.row.open_actions, 1);
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/action.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let read = xlarge_module_meetings::actions::definitions()
        .into_iter()
        .find(|a| a.name == "meetings.action")
        .expect("action");
    for (ctx, move_it, delete) in [
        (&ada, true, false),
        (&bob, false, false),
        (&mia, true, true),
    ] {
        for (item, is_open) in [(&adas, false), (&bobs, true)] {
            let data = serde_json::json!({"action":(read.handler)(ctx.clone(),serde_json::json!({"id":item.id})).await?});
            let can_move = if is_open {
                ctx.actor() == bob.actor() || delete
            } else {
                move_it
            };
            for (button, allowed) in [
                ("close", is_open && can_move),
                ("reopen", !is_open && can_move),
                ("delete", is_open && delete),
            ] {
                assert_eq!(
                    data.pointer(control(button)["when"].as_str().expect("visibility")),
                    Some(&serde_json::json!(allowed)),
                    "{button}"
                );
            }
        }
    }
    let reopened = register::reopen_action(
        &ada,
        ActionAt {
            id: adas.id.clone(),
            version: closed.row.version,
        },
    )
    .await?;
    assert_eq!(
        (reopened.row.state.as_str(), reopened.row.closed_on),
        ("open", None)
    );
    assert_eq!(register::meeting(&mia, &id).await?.row.open_actions, 2);
    let closed = register::close_action(
        &ada,
        ActionAt {
            id: adas.id.clone(),
            version: reopened.row.version,
        },
    )
    .await?;

    // Four days on, Bob's is overdue: banded, and his bell rings once.
    let later = at(&db, &handle, "2026-10-18T09:00:00Z", "mia@example.com").await?;
    let overdue = register::actions(
        &later,
        ActionFilter {
            standing: Some("overdue".into()),
            whose: Some("everybody".into()),
            query: None,
            cursor: None,
            limit: None,
        },
    )
    .await?;
    assert_eq!(overdue.rows.len(), 1);
    assert_eq!(overdue.rows[0].row.id, bobs.id);
    xlarge_platform::notify::evaluate(&later).await?;
    xlarge_platform::notify::evaluate(&later).await?;
    let bob_told = told(&handle, bob.actor()).await?;
    assert_eq!(
        bob_told,
        [
            "meetings.alert.given",
            "meetings.alert.invited",
            "meetings.alert.overdue"
        ]
    );
    assert!(
        !told(&handle, ada.actor())
            .await?
            .contains(&"meetings.alert.overdue".to_string()),
        "a closed item rings nobody"
    );

    // invariant 910: an open one deleted once, a second time no fault; a
    // closed one kept.
    let gone = register::delete_action(&mia, &bobs.id).await?;
    assert_eq!(gone["deleted"], 1);
    let again = register::delete_action(&mia, &bobs.id).await?;
    assert_eq!(again["deleted"], 0);
    refused_with(
        register::delete_action(&mia, &closed.row.id).await,
        "meetings.closed_is_kept",
    );
    assert_eq!(register::meeting(&mia, &id).await?.actions.len(), 1);
    Ok(())
}

async fn on_the_month(ctx: &Ctx, day: &str) -> Result<bool> {
    let shown = register::calendar(
        ctx,
        xlarge_platform::calendar::range(
            serde_json::json!({ "from": "2026-10-01", "to": "2026-10-31" }),
        )?,
    )
    .await?;
    Ok(shown["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .any(|row| row["day"] == day))
}

#[tokio::test]
async fn a_cancelled_meeting_tells_those_attending_and_stays_as_it_is() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let id = a_meeting(&mia, "Supplier day", "2026-10-21T14:00").await?;
    let invited = register::invite(&mia, invite(&id, "ada@example.com")).await?;
    refused_with(
        register::cancel(
            &mia,
            Cancelling {
                id: id.clone(),
                version: invited.row.version,
                reason: " ".into(),
            },
        )
        .await,
        "meetings.reason_needed",
    );
    let cancelled = register::cancel(
        &mia,
        Cancelling {
            id: id.clone(),
            version: invited.row.version,
            reason: "The supplier cannot come".into(),
        },
    )
    .await?;
    assert_eq!(cancelled.row.state, "cancelled");
    assert_eq!(
        told(&handle, ada.actor()).await?,
        ["meetings.alert.cancelled", "meetings.alert.invited"]
    );
    refused_with(
        register::hold(
            &mia,
            Holding {
                id: id.clone(),
                version: cancelled.row.version,
                minutes: "Held after all".into(),
            },
        )
        .await,
        "meetings.stale",
    );
    refused_with(
        register::add_action(
            &mia,
            given(&id, "ada@example.com", "2026-10-30", "Call them"),
        )
        .await,
        "meetings.cancelled",
    );
    assert!(!on_the_month(&mia, "2026-10-21").await?, "off the month");
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_meetings_are_another_s_never() -> Result<()> {
    // invariant 993: another workspace reads, moves and lists none of this
    // one's meetings or action items.
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let id = a_meeting(&mia, "Board", "2030-01-10T10:00").await?;
    let made = register::add_action(
        &mia,
        given(&id, "mia@example.com", "2030-01-20", "Write the report"),
    )
    .await?;
    let item = made.actions[0].row.clone();
    let other = workspace(&db, "globex").await?;
    let sam = signed_in(&db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        register::meeting(&sam, &id).await,
        "meetings.no_such_meeting",
    );
    refused_with(
        register::add_action(&sam, given(&id, "sam@example.com", "2030-01-20", "Mine")).await,
        "meetings.no_such_meeting",
    );
    refused_with(
        register::close_action(
            &sam,
            ActionAt {
                id: item.id.clone(),
                version: item.version,
            },
        )
        .await,
        "meetings.no_such_action",
    );
    assert!(
        register::list(&sam, MeetingFilter::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        register::actions(
            &sam,
            ActionFilter {
                standing: Some("all".into()),
                whose: Some("everybody".into()),
                query: None,
                cursor: None,
                limit: None,
            },
        )
        .await?
        .rows
        .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_meeting_written_before_the_deal_field_still_reads_with_no_deal() -> Result<()> {
    // Schema 4 adds the deal a meeting was planned from (spec 196). It is
    // optional, so a meeting that stood before it keeps every word and simply
    // has no deal.
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let id = a_meeting(&ada, "The old register", "2026-10-16T09:30").await?;
    let read = register::meeting(&ada, &id).await?;
    assert_eq!(read.row.title, "The old register");
    assert_eq!(read.row.deal, None);
    assert_eq!(
        register::list(&ada, MeetingFilter::default())
            .await?
            .rows
            .len(),
        1
    );
    Ok(())
}

/// Somebody already attending is no change: the version stays, so a form
/// held at that version can still hold the meeting.
#[tokio::test]
async fn inviting_someone_already_attending_leaves_the_version() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let _ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let id = a_meeting(&mia, "Weekly quality review", "2026-10-15T09:30").await?;
    let invited = register::invite(&mia, invite(&id, "ada@example.com")).await?;
    let again = register::invite(&mia, invite(&id, "ADA@example.com")).await?;
    assert_eq!(again.attendees.len(), invited.attendees.len());
    assert_eq!(again.row.version, invited.row.version);
    Ok(())
}

/// The action list is a page ordered by due day, not the first 500 filtered
/// afterwards. The second page starts where the first stopped.
#[tokio::test]
async fn action_items_turn_the_page_by_due_day() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let id = a_meeting(&mia, "Weekly quality review", "2026-10-15T09:30").await?;
    register::add_action(&mia, given(&id, "mia@example.com", "2026-10-20", "Later")).await?;
    register::add_action(&mia, given(&id, "mia@example.com", "2026-10-16", "Sooner")).await?;
    let first = register::actions(
        &mia,
        ActionFilter {
            standing: Some("open".into()),
            whose: Some("everybody".into()),
            query: None,
            cursor: None,
            limit: Some(1),
        },
    )
    .await?;
    assert_eq!(first.rows.len(), 1, "one page, not both rows");
    assert_eq!(first.rows[0].row.text, "Sooner");
    let cursor = first.next_cursor.expect("another page");
    let second = register::actions(
        &mia,
        ActionFilter {
            standing: Some("open".into()),
            whose: Some("everybody".into()),
            query: None,
            cursor: Some(cursor),
            limit: Some(1),
        },
    )
    .await?;
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].row.text, "Later");
    assert!(second.next_cursor.is_none());
    let found = register::actions(
        &mia,
        ActionFilter {
            standing: Some("open".into()),
            whose: Some("everybody".into()),
            query: Some("later".into()),
            cursor: None,
            limit: Some(1),
        },
    )
    .await?;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].row.text, "Later");
    Ok(())
}

/// A meeting planned from a deal is one write: the deal and everyone invited
/// are on the row at version 1. A second write for the deal, then one per
/// guest, is how a failure in the middle left a meeting that named no deal.
#[tokio::test]
async fn a_meeting_planned_from_a_deal_keeps_the_deal_and_the_guests_in_one_write() -> Result<()> {
    use xlarge_module_crm::published::{DealMeetings, NewDealMeeting};
    use xlarge_module_meetings::deal_meetings::DEAL_MEETINGS;

    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let _ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let made = DEAL_MEETINGS
        .schedule(
            &mia,
            NewDealMeeting {
                deal: "crm_deal:one".into(),
                title: "Kick-off".into(),
                starts_at: "2026-11-20T10:00".into(),
                ends_at: Some("2026-11-20T11:00".into()),
                attendees: vec!["ada@example.com".into(), "mia@example.com".into()],
            },
        )
        .await?;
    assert_eq!(made.deal.as_deref(), Some("crm_deal:one"));
    assert!(
        made.attendees
            .iter()
            .any(|email| email == "ada@example.com")
    );
    assert!(
        made.attendees
            .iter()
            .any(|email| email == "mia@example.com")
    );
    let kept = register::meeting(&mia, &made.id).await?;
    assert_eq!(
        kept.row.version, 1,
        "the deal and the guests are the create"
    );
    assert_eq!(kept.row.deal.as_deref(), Some("crm_deal:one"));
    assert_eq!(kept.attendees.len(), 2);
    let mut counted = handle
        .conn()
        .query("SELECT count() AS n FROM meeting WHERE deal = $deal GROUP ALL")
        .bind(("deal", "crm_deal:one".to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = counted.take(0).map_err(AppError::from)?;
    assert_eq!(rows.first().and_then(|row| row["n"].as_i64()), Some(1));
    let bells = told(&handle, _ada.actor()).await?;
    assert!(
        bells.iter().any(|code| code == "meetings.alert.invited"),
        "{bells:?}"
    );
    Ok(())
}

#[tokio::test]
async fn late_documents_date_meetings_locally() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-12-31T21:30:00Z").expect("instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let id = a_meeting(&mia, "Close", "2025-12-31T23:30").await?;
    assert_eq!(
        register::meeting(&mia, &id).await?.row.code,
        "TOP-2025-0001"
    );
    Ok(())
}
