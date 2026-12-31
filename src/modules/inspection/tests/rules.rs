//! An inspection is planned, given to an authorised inspector, done against a
//! checklist copied at the start, and frozen as a report (spec 158). Each
//! refusal is tried: the wrong region, the missing scheme, a required item
//! left, a photo taken off an issued report, a second signature.

use serde_json::json;
use xlarge_module_inspection::model::{
    Amending, Assigning, At, Authorising, Cancelling, Changing, Conclusion, Filter, Issuing,
    NewInspection, NewItem, Photo, PhotoGone, Reviewing, Ticking,
};
use xlarge_module_inspection::{photos, published, register, reports, retention, visits};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::report::Block;
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
    a: Ctx,
    b: Ctx,
    card_a: String,
    card_b: String,
    user_a: String,
    user_b: String,
    partner: String,
    marmara: String,
    ege: String,
    lifting: String,
    electrical: String,
    template: String,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-30T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_inspection::migrate(&handle).await?;
    let store = Store::in_memory();
    let owner = person(&db, &handle, &store, "owner@example.com", Role::Owner).await?;
    let a = person(&db, &handle, &store, "aylin@example.com", Role::Operator).await?;
    let b = person(&db, &handle, &store, "berk@example.com", Role::Operator).await?;
    let card_a = hire(&handle, &owner, "Aylin Kaya", &a.principal().user).await?;
    let card_b = hire(&handle, &owner, "Berk Demir", &b.principal().user).await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    let marmara = register::add_region(&owner, "Marmara").await?.id;
    let ege = register::add_region(&owner, "Ege").await?.id;
    let lifting = register::add_scheme(&owner, "Lifting").await?.id;
    let electrical = register::add_scheme(&owner, "Electrical").await?.id;
    let template = register::add_template(&owner, "Pressure").await?.id;
    register::add_item(
        &owner,
        NewItem {
            template: template.clone(),
            text: "The hook".into(),
            required: Some(true),
        },
    )
    .await?;
    register::add_item(
        &owner,
        NewItem {
            template: template.clone(),
            text: "The paint".into(),
            required: Some(false),
        },
    )
    .await?;
    Ok(World {
        db,
        handle,
        user_a: a.principal().user.clone(),
        user_b: b.principal().user.clone(),
        owner,
        a,
        b,
        card_a,
        card_b,
        partner,
        marmara,
        ege,
        lifting,
        electrical,
        template,
    })
}

async fn person(db: &Db, handle: &Handle, store: &Store, email: &str, role: Role) -> Result<Ctx> {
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
    Ctx::open(db, store, "acme", &grant.token).await
}

async fn hire(handle: &Handle, owner: &Ctx, name: &str, user: &str) -> Result<String> {
    let card = xlarge_module_employees::actions::create(
        handle,
        &owner.principal().user,
        serde_json::from_value(json!({ "name": name })).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        handle,
        serde_json::from_value(json!({
            "id": card.id, "version": card.version, "user": user,
        }))
        .expect("a link"),
    )
    .await?;
    Ok(card.id)
}

fn refused<T: std::fmt::Debug>(result: Result<T>, code: &str) {
    match result {
        Ok(value) => panic!("expected {code}, but the write went through: {value:?}"),
        Err(err) => assert!(
            err.code == code || format!("{err:?}").contains(code),
            "expected {code}, got {err:?}"
        ),
    }
}

async fn direct(handle: &Handle, statement: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(statement)
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

fn told(notices: Vec<xlarge_platform::notify::Notification>, code: &str) -> usize {
    notices
        .into_iter()
        .filter(|notice| notice.code == code)
        .count()
}

async fn authorise(world: &World, card: &str, scheme: &str, region: &str) -> Result<()> {
    register::authorise(
        &world.owner,
        Authorising {
            employee: card.into(),
            scheme: scheme.into(),
            regions: vec![region.into()],
            basis: Some("the scheme's own course".into()),
        },
    )
    .await?;
    Ok(())
}

fn planned<'a>(
    world: &'a World,
    region: &'a str,
    scheme: &'a str,
    inspector: Option<&str>,
) -> NewInspection {
    NewInspection {
        partner: world.partner.clone(),
        item: "the crane in hall 2".into(),
        site: Some("Gebze".into()),
        region: region.into(),
        scheme: scheme.into(),
        template: world.template.clone(),
        planned_on: "2026-10-30".into(),
        inspector: inspector.map(str::to_string),
    }
}

fn issuing(id: &str, version: i64) -> Issuing {
    Issuing {
        id: id.to_string(),
        version,
        purpose: "Customer equipment safety".into(),
        retention_until: "2027-10-30T09:00:00Z".into(),
    }
}

async fn picture(ctx: &Ctx, content_type: &str, retention: Retention) -> Result<files::Attachment> {
    files::attach(
        ctx.handle(),
        ctx.files(),
        ctx.tenant(),
        &ctx.principal().user,
        files::NewAttachment {
            name: "hook.jpg",
            content_type,
            bytes: b"a photograph".to_vec(),
            about: None,
            retention,
        },
    )
    .await
}

/// The inspector authorised for the scheme and the region is told. Outside
/// the region, or without the scheme, is refused. Reassigning tells both.
#[tokio::test]
async fn an_authorised_inspector_is_told_and_the_others_are_refused() -> Result<()> {
    let world = ready().await?;
    authorise(&world, &world.card_a, &world.lifting, &world.marmara).await?;
    authorise(&world, &world.card_b, &world.lifting, &world.marmara).await?;

    refused(
        visits::plan(
            &world.owner,
            planned(&world, &world.ege, &world.lifting, Some(&world.card_a)),
        )
        .await,
        "inspection.outside_region",
    );
    refused(
        visits::plan(
            &world.owner,
            planned(
                &world,
                &world.marmara,
                &world.electrical,
                Some(&world.card_a),
            ),
        )
        .await,
        "inspection.not_authorised",
    );

    let open = visits::plan(
        &world.owner,
        planned(&world, &world.marmara, &world.lifting, None),
    )
    .await?;
    assert!(open.row.inspector.is_none());
    assert!(open.row.code.starts_with("INS-2026-"));
    let given = visits::assign(
        &world.owner,
        Assigning {
            id: open.row.id.clone(),
            version: open.row.version,
            inspector: world.card_a.clone(),
        },
    )
    .await?;
    assert_eq!(given.row.inspector.as_deref(), Some(world.card_a.as_str()));
    assert_eq!(
        told(
            xlarge_platform::notify::unread(&world.handle, &world.user_a, Role::Operator).await?,
            "inspection.told.given"
        ),
        1
    );
    assert_eq!(
        told(
            xlarge_platform::notify::unread(
                &world.handle,
                &world.owner.principal().user,
                Role::Owner
            )
            .await?,
            "inspection.told.given"
        ),
        0,
        "the person who gave it is not told"
    );

    let moved = visits::assign(
        &world.owner,
        Assigning {
            id: given.row.id.clone(),
            version: given.row.version,
            inspector: world.card_b.clone(),
        },
    )
    .await?;
    assert_eq!(moved.row.inspector.as_deref(), Some(world.card_b.as_str()));
    assert_eq!(
        told(
            xlarge_platform::notify::unread(&world.handle, &world.user_a, Role::Operator).await?,
            "inspection.told.taken"
        ),
        1
    );
    assert_eq!(
        told(
            xlarge_platform::notify::unread(&world.handle, &world.user_b, Role::Operator).await?,
            "inspection.told.given"
        ),
        1
    );

    refused(
        set_region(&world.handle, &moved.row.id, &world.ege).await,
        "inspection.outside_region",
    );
    refused(
        visits::assign(
            &world.owner,
            Assigning {
                id: moved.row.id,
                version: 0,
                inspector: world.card_a.clone(),
            },
        )
        .await,
        "inspection.stale",
    );
    Ok(())
}

async fn set_region(handle: &Handle, id: &str, region: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('inspection', $id) SET
                 region = type::record('inspection_region', $region), version = version + 1",
        )
        .bind(("id", id.to_string()))
        .bind(("region", region.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

/// Starting copies the checklist. A template changed after that leaves this
/// inspection as it was. A required item left unticked refuses completion.
#[tokio::test]
async fn starting_copies_the_checklist_and_keeps_the_copy() -> Result<()> {
    let world = ready().await?;
    authorise(&world, &world.card_a, &world.lifting, &world.marmara).await?;
    let open = visits::plan(
        &world.owner,
        planned(&world, &world.marmara, &world.lifting, Some(&world.card_a)),
    )
    .await?;
    assert!(open.lines.is_empty(), "the copy waits for the start");
    let started = visits::start(
        &world.a,
        At {
            id: open.row.id.clone(),
            version: open.row.version,
        },
    )
    .await?;
    assert_eq!(started.lines.len(), 2);
    assert_eq!(started.lines[0].text, "The hook");
    assert!(started.lines[0].required);
    assert!(!started.lines[1].required);
    register::add_item(
        &world.owner,
        NewItem {
            template: world.template.clone(),
            text: "Added after the start".into(),
            required: Some(true),
        },
    )
    .await?;
    let still = visits::inspection(&world.handle, &started.row.id).await?;
    assert_eq!(still.lines.len(), 2, "this inspection kept the copy");
    refused(
        visits::complete(
            &world.a,
            At {
                id: still.row.id.clone(),
                version: still.row.version,
            },
        )
        .await,
        "inspection.required_left",
    );
    refused(
        visits::tick(
            &world.b,
            Ticking {
                id: still.row.id.clone(),
                position: 1,
                verdict: "in_order".into(),
                note: None,
            },
        )
        .await,
        "inspection.not_yours",
    );
    let ticked = visits::tick(
        &world.a,
        Ticking {
            id: still.row.id.clone(),
            position: 1,
            verdict: "in_order".into(),
            note: Some("sound".into()),
        },
    )
    .await?;
    assert!(
        ticked.lines[1].verdict.is_none(),
        "an optional item may stay open"
    );
    let done = visits::complete(
        &world.a,
        At {
            id: ticked.row.id,
            version: ticked.row.version,
        },
    )
    .await?;
    assert_eq!(done.row.state, "done");
    refused(
        visits::update(
            &world.owner,
            Changing {
                id: done.row.id.clone(),
                version: done.row.version,
                item: Some("a different crane".into()),
                site: None,
            },
        )
        .await,
        "inspection.not_open",
    );
    Ok(())
}

async fn under_way(world: &World) -> Result<xlarge_module_inspection::model::Inspection> {
    authorise(world, &world.card_a, &world.lifting, &world.marmara).await?;
    let open = visits::plan(
        &world.owner,
        planned(world, &world.marmara, &world.lifting, Some(&world.card_a)),
    )
    .await?;
    visits::start(
        &world.a,
        At {
            id: open.row.id,
            version: open.row.version,
        },
    )
    .await
}

async fn ready_to_issue(world: &World) -> Result<xlarge_module_inspection::model::Inspection> {
    let open = under_way(world).await?;
    let ticked = visits::tick(
        &world.a,
        Ticking {
            id: open.row.id.clone(),
            position: 1,
            verdict: "in_order".into(),
            note: None,
        },
    )
    .await?;
    let completed = visits::complete(
        &world.a,
        At {
            id: ticked.row.id.clone(),
            version: ticked.row.version,
        },
    )
    .await?;
    visits::conclude(
        &world.a,
        Conclusion {
            id: completed.row.id.clone(),
            version: completed.row.version,
            conclusion: "Fit for use.".into(),
        },
    )
    .await
}

async fn later(world: &World, days: i64) -> Result<Ctx> {
    let db = world.db.clone().with_clock(Clock::days_ahead(days));
    Ctx::system(&db, world.owner.files(), "acme").await
}

/// A photo is a regulated image on one item. Before a report it can go.
/// After a report the row and the bytes stay.
#[tokio::test]
async fn a_photo_stays_once_the_report_is_issued() -> Result<()> {
    let world = ready().await?;
    let open = under_way(&world).await?;
    let text = picture(&world.a, "text/plain", Retention::Regulated).await?;
    refused(
        photos::add(
            &world.a,
            Photo {
                id: open.row.id.clone(),
                position: 1,
                file: text.id,
            },
        )
        .await,
        "inspection.not_a_picture",
    );
    let loose = picture(&world.a, "image/jpeg", Retention::Ordinary).await?;
    refused(
        photos::add(
            &world.a,
            Photo {
                id: open.row.id.clone(),
                position: 1,
                file: loose.id,
            },
        )
        .await,
        "inspection.photo_stays",
    );
    let shot = picture(&world.a, "image/jpeg", Retention::Regulated).await?;
    let with = photos::add(
        &world.a,
        Photo {
            id: open.row.id.clone(),
            position: 1,
            file: shot.id.clone(),
        },
    )
    .await?;
    assert_eq!(with.photos.len(), 1);
    assert_eq!(with.photos[0].checksum, shot.checksum);
    let cleared = photos::remove(
        &world.a,
        PhotoGone {
            id: with.row.id.clone(),
            photo: with.photos[0].id.clone(),
        },
    )
    .await?;
    assert!(cleared.photos.is_empty());
    let again = picture(&world.a, "image/jpeg", Retention::Regulated).await?;
    let kept = photos::add(
        &world.a,
        Photo {
            id: cleared.row.id.clone(),
            position: 1,
            file: again.id.clone(),
        },
    )
    .await?;
    let ticked = visits::tick(
        &world.a,
        Ticking {
            id: kept.row.id.clone(),
            position: 1,
            verdict: "in_order".into(),
            note: None,
        },
    )
    .await?;
    let concluded = visits::conclude(
        &world.a,
        Conclusion {
            id: ticked.row.id.clone(),
            version: ticked.row.version,
            conclusion: "Fit for use.".into(),
        },
    )
    .await?;
    let completed = visits::complete(
        &world.a,
        At {
            id: concluded.row.id.clone(),
            version: concluded.row.version,
        },
    )
    .await?;
    let issued = reports::issue(
        &world.owner,
        issuing(&completed.row.id, completed.row.version),
    )
    .await?;
    let photo = issued.photos[0].id.clone();
    let file = issued.reports[0].file.clone();
    refused(
        photos::remove(
            &world.a,
            PhotoGone {
                id: issued.row.id.clone(),
                photo: photo.clone(),
            },
        )
        .await,
        "inspection.photo_kept",
    );
    refused(
        direct(
            &world.handle,
            "DELETE type::record('inspection_photo', $id)",
            &photo,
        )
        .await,
        "inspection.photo_kept",
    );
    refused(
        files::remove(&world.handle, world.a.files(), &file).await,
        "files.kept_by_law",
    );
    refused(
        photos::add(
            &world.a,
            Photo {
                id: issued.row.id,
                position: 1,
                file: again.id,
            },
        )
        .await,
        "inspection.not_open",
    );
    Ok(())
}

/// Issuing freezes one file. An amendment freezes a second that names the
/// first number and the reason, and marks the first replaced.
#[tokio::test]
async fn issuing_freezes_the_report_and_an_amendment_replaces_it() -> Result<()> {
    let world = ready().await?;
    let open = under_way(&world).await?;
    let shot = picture(&world.a, "image/jpeg", Retention::Regulated).await?;
    let with = photos::add(
        &world.a,
        Photo {
            id: open.row.id.clone(),
            position: 1,
            file: shot.id,
        },
    )
    .await?;
    visits::tick(
        &world.a,
        Ticking {
            id: with.row.id.clone(),
            position: 1,
            verdict: "not_in_order".into(),
            note: Some("worn".into()),
        },
    )
    .await?;
    let ready = visits::complete(
        &world.a,
        At {
            id: with.row.id.clone(),
            version: with.row.version,
        },
    )
    .await?;
    refused(
        reports::issue(&world.owner, issuing(&ready.row.id, ready.row.version)).await,
        "inspection.no_conclusion",
    );
    let concluded = visits::conclude(
        &world.a,
        Conclusion {
            id: ready.row.id.clone(),
            version: ready.row.version,
            conclusion: "Not fit until the hook is replaced.".into(),
        },
    )
    .await?;
    let issued = reports::issue(
        &world.owner,
        issuing(&concluded.row.id, concluded.row.version),
    )
    .await?;
    assert_eq!(issued.reports.len(), 1);
    let first = &issued.reports[0];
    assert_eq!(first.number, issued.row.code);
    assert_eq!(first.revision, 0);
    assert!(first.amends.is_none());
    assert!(first.replaced_by.is_none());
    assert_eq!(first.purpose.as_deref(), Some("Customer equipment safety"));
    assert_eq!(first.partner_name.as_deref(), Some("Deniz Su"));
    assert_eq!(first.inspector_name.as_deref(), Some("Aylin Kaya"));
    assert_eq!(first.photo_taker_names.as_deref(), Some("Aylin Kaya"));
    assert_eq!(first.retention_state.as_deref(), Some("active"));
    let (attachment, bytes) = files::read(&world.handle, world.a.files(), &first.file).await?;
    assert_eq!(
        attachment.read_permission.as_deref(),
        Some("inspection.read")
    );
    assert!(bytes.starts_with(b"%PDF-"), "the frozen file is a PDF");
    assert_eq!(attachment.checksum, first.digest);
    let page = reports::page(&world.a, &issued, &issued.row.code, None, None).await?;
    assert!(
        page.rows.iter().any(|row| row["item"] == "The hook"),
        "the page carries the copied checklist"
    );
    assert!(page.blocks.iter().any(|block| matches!(
        block,
        Block::Text { text, .. } if text.contains(&shot.checksum)
    )));
    refused(
        reports::amend(
            &world.owner,
            Amending {
                id: issued.row.id.clone(),
                version: issued.row.version,
                reason: "  ".into(),
            },
        )
        .await,
        "inspection.say_why",
    );
    refused(
        reports::amend(
            &world.a,
            Amending {
                id: issued.row.id.clone(),
                version: issued.row.version,
                reason: "The note was incomplete.".into(),
            },
        )
        .await,
        "inspection.not_yours",
    );
    let amended = reports::amend(
        &world.owner,
        Amending {
            id: issued.row.id.clone(),
            version: issued.row.version,
            reason: "The note was incomplete.".into(),
        },
    )
    .await?;
    assert_eq!(amended.reports.len(), 2);
    let previous = amended
        .reports
        .iter()
        .find(|report| report.revision == 0)
        .expect("the first file");
    let second = amended
        .reports
        .iter()
        .find(|report| report.revision == 1)
        .expect("the amendment");
    assert_eq!(second.amends.as_deref(), Some(issued.row.code.as_str()));
    assert_eq!(second.reason.as_deref(), Some("The note was incomplete."));
    assert_ne!(second.number, issued.row.code);
    assert!(second.number.starts_with("INS-2026-"));
    assert_eq!(previous.replaced_by.as_deref(), Some(second.id.as_str()));
    assert_ne!(previous.digest, second.digest);
    let (_second_file, second_bytes) =
        files::read(&world.handle, world.owner.files(), &second.file).await?;
    assert!(second_bytes.starts_with(b"%PDF-"));
    refused(
        visits::conclude(
            &world.owner,
            Conclusion {
                id: amended.row.id.clone(),
                version: amended.row.version,
                conclusion: "A later sentence.".into(),
            },
        )
        .await,
        "inspection.issued",
    );
    refused(
        photos::remove(
            &world.owner,
            PhotoGone {
                id: amended.row.id.clone(),
                photo: amended.photos[0].id.clone(),
            },
        )
        .await,
        "inspection.photo_kept",
    );
    let signed = reports::sign(&world.owner, &second.id, "the inspector's mark").await?;
    assert_eq!(signed.signature.as_deref(), Some("the inspector's mark"));
    refused(
        reports::sign(&world.owner, &second.id, "again").await,
        "inspection.already_signed",
    );
    refused(
        reports::sign(&world.owner, &first.id, "  ").await,
        "field.required",
    );

    let facts = published::assignment(&world.handle, &amended.row.id)
        .await?
        .expect("the assignment");
    assert_eq!(facts.employee.as_deref(), Some(world.card_a.as_str()));
    assert_eq!(facts.user.as_deref(), Some(world.user_a.as_str()));
    assert_eq!(facts.item, "the crane in hall 2");
    assert_eq!(facts.region, world.marmara);
    assert_eq!(facts.scheme, world.lifting);
    assert_eq!(facts.code, issued.row.code);
    assert_eq!(facts.state, "done");
    assert!(
        published::assignment(&world.handle, "missing")
            .await?
            .is_none()
    );
    Ok(())
}

/// Today is this inspector's open work for the workspace's day, and nothing else.
#[tokio::test]
async fn today_lists_only_this_inspectors_day() -> Result<()> {
    let world = ready().await?;
    authorise(&world, &world.card_a, &world.lifting, &world.marmara).await?;
    authorise(&world, &world.card_b, &world.lifting, &world.marmara).await?;
    let mine = visits::plan(
        &world.owner,
        planned(&world, &world.marmara, &world.lifting, Some(&world.card_a)),
    )
    .await?;
    let mut later = planned(&world, &world.marmara, &world.lifting, Some(&world.card_a));
    later.planned_on = "2026-10-31".into();
    later.item = "tomorrow's crane".into();
    visits::plan(&world.owner, later).await?;
    let mut theirs = planned(&world, &world.marmara, &world.lifting, Some(&world.card_b));
    theirs.item = "the other crane".into();
    visits::plan(&world.owner, theirs).await?;
    let mut dropped = planned(&world, &world.marmara, &world.lifting, Some(&world.card_a));
    dropped.item = "the cancelled crane".into();
    let dropped = visits::plan(&world.owner, dropped).await?;
    visits::cancel(
        &world.owner,
        Cancelling {
            id: dropped.row.id,
            version: dropped.row.version,
            reason: Some("the customer postponed".into()),
        },
    )
    .await?;
    let today = visits::today_s(&world.a).await?;
    assert_eq!(today.len(), 1);
    assert_eq!(today[0].id, mine.row.id);
    assert!(visits::today_s(&world.owner).await?.is_empty());
    assert!(
        visits::today_s(&world.b)
            .await?
            .iter()
            .all(|row| row.id != mine.row.id)
    );
    Ok(())
}

/// This edition has the inspection and no independence type.
#[tokio::test]
async fn the_community_record_has_no_independence_type() -> Result<()> {
    let world = ready().await?;
    let open = visits::plan(
        &world.owner,
        planned(&world, &world.marmara, &world.lifting, None),
    )
    .await?;
    let json = serde_json::to_string(&open).expect("the inspection as json");
    let schema = include_str!("../schema.surql").to_lowercase();
    for word in ["independence", "impartiality", "type_a", "typea"] {
        assert!(
            !json.to_lowercase().contains(word),
            "{word} is on the inspection"
        );
        assert!(!schema.contains(word), "{word} is in the schema");
    }
    Ok(())
}

/// The register refuses an empty region list, a person with no account, a
/// folded duplicate, a scheme put away, and a deleted row.
#[tokio::test]
async fn the_register_refuses_what_it_must() -> Result<()> {
    let world = ready().await?;
    let unlinked = xlarge_module_employees::actions::create(
        &world.handle,
        &world.owner.principal().user,
        serde_json::from_value(json!({ "name": "No account" })).expect("a card"),
    )
    .await?;
    refused(
        register::authorise(
            &world.owner,
            Authorising {
                employee: unlinked.id,
                scheme: world.lifting.clone(),
                regions: vec![world.marmara.clone()],
                basis: None,
            },
        )
        .await,
        "inspection.no_account",
    );
    refused(
        register::authorise(
            &world.owner,
            Authorising {
                employee: world.card_a.clone(),
                scheme: world.lifting.clone(),
                regions: vec![],
                basis: None,
            },
        )
        .await,
        "inspection.say_regions",
    );
    let granted = register::authorise(
        &world.owner,
        Authorising {
            employee: world.card_a.clone(),
            scheme: world.lifting.clone(),
            regions: vec![world.marmara.clone(), world.ege.clone()],
            basis: None,
        },
    )
    .await?;
    assert!(granted.basis.is_none());
    assert_eq!(granted.regions.len(), 2);
    refused(
        register::add_region(&world.owner, "marmara").await,
        "inspection.duplicate",
    );
    direct(
        &world.handle,
        "UPDATE type::record('inspection_scheme', $id) SET active = false, version = version + 1",
        &world.electrical,
    )
    .await?;
    refused(
        visits::plan(
            &world.owner,
            planned(&world, &world.marmara, &world.electrical, None),
        )
        .await,
        "inspection.scheme_put_away",
    );
    let open = visits::plan(
        &world.owner,
        planned(&world, &world.marmara, &world.lifting, None),
    )
    .await?;
    visits::cancel(
        &world.owner,
        Cancelling {
            id: open.row.id.clone(),
            version: open.row.version,
            reason: None,
        },
    )
    .await?;
    refused(
        visits::cancel(
            &world.owner,
            Cancelling {
                id: open.row.id.clone(),
                version: open.row.version + 1,
                reason: None,
            },
        )
        .await,
        "inspection.not_now",
    );
    refused(
        direct(
            &world.handle,
            "DELETE type::record('inspection', $id)",
            &open.row.id,
        )
        .await,
        "inspection.kept",
    );
    refused(
        direct(
            &world.handle,
            "DELETE type::record('inspection_region', $id)",
            &world.marmara,
        )
        .await,
        "inspection.region_kept",
    );
    let _ = Page::default();
    Ok(())
}

/// Two items added at the same moment do not share a place. The next place is
/// counted inside the write, and a lost race is a typed code.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_items_added_at_once_do_not_share_a_place() -> Result<()> {
    let world = ready().await?;
    let template = register::add_template(&world.owner, "Race").await?;
    let mut tasks = Vec::new();
    for n in 0..8 {
        let ctx = world.owner.clone();
        let id = template.id.clone();
        tasks.push(tokio::spawn(async move {
            register::add_item(
                &ctx,
                NewItem {
                    template: id,
                    text: format!("Item {n}"),
                    required: Some(true),
                },
            )
            .await
            .map(|_| ())
        }));
    }
    for task in tasks {
        match task.await.expect("a writer panicked") {
            Ok(()) => {}
            Err(err) => assert_eq!(err.code, "inspection.item_taken", "{err:?}"),
        }
    }
    let found = register::template(&world.owner, &template.id).await?;
    let mut positions: Vec<i64> = found.items.iter().map(|item| item.position).collect();
    positions.sort();
    let expected: Vec<i64> = (1..=positions.len() as i64).collect();
    assert_eq!(positions, expected);
    assert!(!positions.is_empty());
    Ok(())
}

#[tokio::test]
async fn two_issues_leave_only_the_one_report_file() -> Result<()> {
    let world = ready().await?;
    let open = under_way(&world).await?;
    let ticked = visits::tick(
        &world.a,
        Ticking {
            id: open.row.id.clone(),
            position: 1,
            verdict: "in_order".into(),
            note: None,
        },
    )
    .await?;
    let ready = visits::complete(
        &world.a,
        At {
            id: ticked.row.id.clone(),
            version: ticked.row.version,
        },
    )
    .await?;
    let concluded = visits::conclude(
        &world.a,
        Conclusion {
            id: ready.row.id.clone(),
            version: ready.row.version,
            conclusion: "Fit for use.".into(),
        },
    )
    .await?;
    let (first, second) = tokio::join!(
        reports::issue(
            &world.owner,
            issuing(&concluded.row.id, concluded.row.version)
        ),
        reports::issue(
            &world.owner,
            issuing(&concluded.row.id, concluded.row.version)
        )
    );
    assert!(
        first.is_ok() != second.is_ok(),
        "exactly one issue wins: {first:?} {second:?}"
    );
    for err in [first, second].into_iter().filter_map(Result::err) {
        assert_eq!(err.code, "inspection.issued");
    }
    let mut response = world
        .handle
        .conn()
        .query("SELECT retention FROM attachment WHERE about = $about")
        .bind(("about", format!("inspection:{}", concluded.row.id)))
        .await?;
    let files: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(files.len(), 1, "the losing issue leaves no regulated file");
    assert_eq!(files[0]["retention"], "regulated");
    Ok(())
}

#[tokio::test]
async fn the_revision_wall_keeps_reports_from_before_it() -> Result<()> {
    let world = ready().await?;
    let open = under_way(&world).await?;
    let ticked = visits::tick(
        &world.a,
        Ticking {
            id: open.row.id.clone(),
            position: 1,
            verdict: "in_order".into(),
            note: None,
        },
    )
    .await?;
    let ready = visits::complete(
        &world.a,
        At {
            id: ticked.row.id.clone(),
            version: ticked.row.version,
        },
    )
    .await?;
    let concluded = visits::conclude(
        &world.a,
        Conclusion {
            id: ready.row.id.clone(),
            version: ready.row.version,
            conclusion: "Fit for use.".into(),
        },
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE INDEX inspection_report_revision ON inspection_report;
             REMOVE FIELD IF EXISTS report_guard ON inspection_report;
             UPDATE _schema_version SET version = 1 WHERE module = 'inspection';",
        )
        .await?
        .check()?;
    for id in ["first", "second", "third"] {
        world
            .handle
            .conn()
            .query(
                "CREATE type::record('inspection_report', $id) SET
                     inspection = type::record('inspection', $inspection),
                     number = 'INS-2026-0001', revision = 0, file = $file,
                     digest = 'digest', issued_by = type::record('app_user', $by)",
            )
            .bind(("id", id))
            .bind(("inspection", concluded.row.id.clone()))
            .bind(("file", format!("{id}.pdf")))
            .bind(("by", world.user_a.clone()))
            .await?
            .check()?;
    }
    xlarge_module_inspection::migrate(&world.handle).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT record::id(id) AS id,
                    IF replaced_by = NONE THEN NONE ELSE record::id(replaced_by) END AS replaced_by
                 FROM inspection_report ORDER BY id",
        )
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows.len(), 3, "every historical report is kept");
    assert_eq!(rows[0]["replaced_by"], serde_json::Value::Null);
    assert_eq!(rows[1]["replaced_by"], "first");
    assert_eq!(rows[2]["replaced_by"], "second");
    Ok(())
}

#[tokio::test]
async fn the_issue_form_needs_authority_over_this_visit() -> Result<()> {
    let world = ready().await?;
    let visit = ready_to_issue(&world).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/one.toml"))
        .expect("valid screen");
    let form = screen
        .components
        .iter()
        .find(|c| c.id == "issue")
        .expect("screen control");
    let read = xlarge_module_inspection::actions::definitions()
        .into_iter()
        .find(|a| a.name == "inspection.get")
        .expect("registered action");
    for (who, offered) in [(&world.b, false), (&world.owner, true)] {
        let view = (read.handler)(who.clone(), json!({"id": visit.row.id})).await?;
        assert_eq!(
            json!({"one": view})
                .pointer(form.properties["when"].as_str().expect("visibility path")),
            Some(&json!(offered))
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_new_report_requires_a_purpose_and_a_finite_future_retention() -> Result<()> {
    let world = ready().await?;
    let ready = ready_to_issue(&world).await?;
    let blank = Issuing {
        purpose: "  ".into(),
        ..issuing(&ready.row.id, ready.row.version)
    };
    refused(reports::issue(&world.owner, blank).await, "field.required");
    let past = Issuing {
        retention_until: "2026-10-29T09:00:00Z".into(),
        ..issuing(&ready.row.id, ready.row.version)
    };
    refused(
        reports::issue(&world.owner, past).await,
        "inspection.retention_future",
    );
    let issued = reports::issue(&world.owner, issuing(&ready.row.id, ready.row.version)).await?;
    let report = &issued.reports[0];
    assert_eq!(report.retention_state.as_deref(), Some("active"));
    assert_eq!(report.purpose.as_deref(), Some("Customer equipment safety"));
    let attachment = files::get(&world.handle, &report.file).await?;
    assert_eq!(
        attachment.read_permission.as_deref(),
        Some("inspection.read")
    );
    files::may_read(world.a.principal(), &attachment)?;
    Ok(())
}

#[tokio::test]
async fn a_legacy_report_waits_for_review_and_never_expires_silently() -> Result<()> {
    let world = ready().await?;
    let ready = ready_to_issue(&world).await?;
    let issued = reports::issue(&world.owner, issuing(&ready.row.id, ready.row.version)).await?;
    let id = issued.reports[0].id.clone();
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('inspection_report', $id) SET
                 retention_state = 'legacy', purpose = NONE, retention_until = NONE,
                 retention_version = 1",
        )
        .bind(("id", id.clone()))
        .await?
        .check()?;
    let later = later(&world, 400).await?;
    let swept = retention::sweep(&later).await?;
    assert_eq!(swept.expired, 0);
    assert!(
        files::get(&world.handle, &issued.reports[0].file)
            .await
            .is_ok()
    );

    let queue = retention::queue(&world.owner, Page::default()).await?;
    assert_eq!(queue.rows.len(), 1);
    assert_eq!(queue.rows[0].id, id);
    let reviewed = retention::review(
        &world.owner,
        Reviewing {
            id: id.clone(),
            version: 1,
            purpose: "Legacy equipment record".into(),
            retention_until: "2027-10-30T09:00:00Z".into(),
            legal_basis: None,
            legal_hold_until: None,
        },
    )
    .await?;
    assert_eq!(reviewed.retention_state.as_deref(), Some("active"));
    assert_eq!(reviewed.retention_version, 2);
    assert!(
        retention::queue(&world.owner, Page::default())
            .await?
            .rows
            .is_empty()
    );
    refused(
        retention::review(
            &world.owner,
            Reviewing {
                id: id.clone(),
                version: 1,
                purpose: "A stale decision".into(),
                retention_until: "2027-10-30T09:00:00Z".into(),
                legal_basis: None,
                legal_hold_until: None,
            },
        )
        .await,
        "inspection.stale",
    );
    let swept = retention::sweep(&later).await?;
    assert_eq!(swept.expired, 1);
    assert_eq!(
        files::get(&world.handle, &reviewed.file)
            .await
            .unwrap_err()
            .code,
        "files.not_found"
    );
    Ok(())
}

#[tokio::test]
async fn a_legal_hold_narrows_readers_and_defers_erasure_until_its_expiry() -> Result<()> {
    let world = ready().await?;
    let ready = ready_to_issue(&world).await?;
    let issued = reports::issue(&world.owner, issuing(&ready.row.id, ready.row.version)).await?;
    let report = &issued.reports[0];
    let held = retention::review(
        &world.owner,
        Reviewing {
            id: report.id.clone(),
            version: report.retention_version,
            purpose: report.purpose.clone().expect("a purpose"),
            retention_until: "2027-10-30T09:00:00Z".into(),
            legal_basis: Some("Court order 2026/123".into()),
            legal_hold_until: Some("2026-11-30T09:00:00Z".into()),
        },
    )
    .await?;
    refused(
        retention::may_read(&world.a, std::slice::from_ref(&held)),
        "inspection.retention_only",
    );
    let attachment = files::get(&world.handle, &held.file).await?;
    refused(
        files::may_read(world.a.principal(), &attachment),
        "files.not_yours",
    );
    files::may_read(world.owner.principal(), &attachment)?;
    let visible = visits::list(&world.a, Page::default(), Filter::default()).await?;
    assert!(
        visible.rows.is_empty(),
        "a held inspection is not in an ordinary list"
    );

    assert_eq!(
        retention::erase_for(&world.owner, "partner", &world.partner).await?,
        1
    );
    let marked = reports::by_id(&world.owner, &held.id).await?;
    assert!(marked.erase_after_hold);
    assert!(files::get(&world.handle, &marked.file).await.is_ok());
    assert_eq!(retention::sweep(&world.owner).await?.expired, 0);

    let later = later(&world, 31).await?;
    assert_eq!(retention::sweep(&later).await?.expired, 1);
    let expired = reports::by_id(&world.owner, &held.id).await?;
    assert_eq!(expired.retention_state.as_deref(), Some("expired"));
    assert!(expired.partner_name.is_none());
    assert!(expired.inspector_name.is_none());
    assert_eq!(
        files::get(&world.handle, &expired.file)
            .await
            .unwrap_err()
            .code,
        "files.not_found"
    );
    assert_eq!(
        retention::erase_for(&world.owner, "partner", &world.partner).await?,
        0
    );
    assert_eq!(retention::sweep(&later).await?.expired, 0);
    Ok(())
}

#[tokio::test]
async fn erasure_without_a_hold_removes_personal_content_and_keeps_anonymous_history() -> Result<()>
{
    let world = ready().await?;
    let ready = ready_to_issue(&world).await?;
    let issued = reports::issue(&world.owner, issuing(&ready.row.id, ready.row.version)).await?;
    let report = issued.reports[0].clone();
    let number = report.number.clone();
    let digest = report.digest.clone();

    assert_eq!(
        retention::erase_for(&world.owner, "employees", &world.card_a).await?,
        1
    );
    let erased = reports::by_id(&world.owner, &report.id).await?;
    assert_eq!(erased.retention_state.as_deref(), Some("expired"));
    assert_eq!(erased.number, number);
    assert_eq!(erased.digest, digest);
    assert!(erased.partner_name.is_none());
    assert!(erased.inspector_name.is_none());
    assert!(erased.reason.is_none());
    assert_eq!(
        files::get(&world.handle, &report.file)
            .await
            .unwrap_err()
            .code,
        "files.not_found"
    );
    assert_eq!(
        retention::erase_for(&world.owner, "employees", &world.card_a).await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn erasure_refuses_a_missing_installed_report_table() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("REMOVE TABLE inspection_report")
        .await?
        .check()?;
    let error = retention::erase_for(&world.owner, "partner", &world.partner)
        .await
        .unwrap_err();
    assert_eq!(error.code, "erasure.missing_table");
    Ok(())
}

#[tokio::test]
async fn late_documents_date_inspections() -> Result<()> {
    let world = ready().await?;
    let mut input = planned(&world, &world.marmara, &world.lifting, None);
    input.planned_on = "2025-12-31".into();
    assert_eq!(
        visits::plan(&world.owner, input).await?.row.code,
        "INS-2025-0001"
    );
    Ok(())
}
