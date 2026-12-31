//! Field service (spec 090): every rule with a test that tries to break it.
//! The invoice, which reaches the invoice module through the registry's
//! workspace, is walked in the server (`service_walks.rs`).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_service::jobs;
use xlarge_module_service::model::{
    At, Cancelling, Completing, JobFilter, JobRow, NewJob, NewLabour, NewPart,
};
use xlarge_module_service::published;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
    tech: Ctx,
    other: Ctx,
    partner: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

async fn person(db: &Db, tenant: &str, email: &str, role: Role) -> Result<Ctx> {
    let handle = db.tenant(&TenantId::parse(tenant)?).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), tenant, &grant.token).await
}

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_accounting::posting::seed(&handle).await?;
    xlarge_module_service::migrate(&handle).await?;
    Ok(handle)
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    for module in ["sales", "invoice"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    xlarge_module_invoice::identity::set(
        &owner,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    let tech = person(&db, "acme", "tech@example.com", Role::Operator).await?;
    let other = person(&db, "acme", "other@example.com", Role::Operator).await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Aegean Hotels", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    for (sku, price) in [("FILTER", "150"), ("SEAL", "40")] {
        let product = xlarge_module_products::actions::create(
            &handle,
            serde_json::from_value(
                json!({ "sku": sku, "name": format!("{sku} part"), "unit": "PCS" }),
            )
            .expect("a product"),
        )
        .await?;
        xlarge_module_sales::actions::set_price(
            &owner,
            serde_json::from_value(json!({
                "id": format!("product:{}", product.id), "price": price, "vat": "KDV20"
            }))
            .expect("a price"),
        )
        .await?;
        // Two of each in the van at 50.00 each.
        xlarge_module_stock::published::receive(
            &handle,
            &owner.principal().user,
            xlarge_module_stock::published::Receiving {
                sku: sku.into(),
                lot: None,
                produced_on: None,
                expires_on: None,
                to: "STOCK".into(),
                qty: d("2"),
                unit: None,
                value: d("100"),
                reference: "R-1".into(),
                rate: None,
                variant: None,
            },
            "2026-10-13",
        )
        .await?;
    }
    Ok(World {
        db,
        handle,
        owner,
        tech,
        other,
        partner,
    })
}

fn a_job(world: &World, technician: Option<&str>) -> NewJob {
    serde_json::from_value(json!({
        "partner": world.partner,
        "plannedAt": "2026-10-13T14:00",
        "description": "Service the boiler",
        "technician": technician,
    }))
    .expect("a job")
}

async fn started(world: &World) -> Result<JobRow> {
    let job = jobs::plan(&world.owner, a_job(world, Some("tech@example.com"))).await?;
    jobs::start(
        &world.tech,
        At {
            id: job.id.clone(),
            version: job.version,
        },
    )
    .await
}

fn part(job: &JobRow, version: i64, sku: &str, qty: &str, chargeable: bool) -> NewPart {
    serde_json::from_value(json!({
        "id": job.id, "version": version, "product": sku, "qty": qty, "chargeable": chargeable
    }))
    .expect("a part")
}

async fn on_the_shelf(handle: &Handle, sku: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_move
                 WHERE product.sku = $sku
                     AND location = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0]);",
        )
        .bind(("sku", sku.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// What the books were told, kept and posted: each account's debit and
/// credit over the entries of stock's moves.
async fn posted(world: &World) -> Result<Vec<(String, Decimal, Decimal)>> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    let payloads: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    for payload in payloads {
        xlarge_module_accounting::intake::keep(&world.owner, &payload).await?;
    }
    xlarge_module_accounting::posting::run(&world.owner).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE string::starts_with(document, 'stock_move:') AND (ledger ?? 'VUK') = 'VUK'")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut lines: Vec<(String, Decimal, Decimal)> = Vec::new();
    for id in ids {
        for line in xlarge_module_accounting::ledger::entry(&world.handle, &id)
            .await?
            .lines
        {
            match lines
                .iter_mut()
                .find(|(account, _, _)| *account == line.account)
            {
                Some(found) => {
                    found.1 += line.debit;
                    found.2 += line.credit;
                }
                None => lines.push((line.account, line.debit, line.credit)),
            }
        }
    }
    lines.sort();
    Ok(lines)
}

#[tokio::test]
async fn a_new_job_is_planned_numbered_and_not_completed() -> Result<()> {
    // invariant 1117
    let world = ready().await?;
    let job = jobs::plan(&world.owner, a_job(&world, None)).await?;
    assert_eq!(job.state, "planned");
    assert_eq!(job.code, "SRV-2026-0001");
    assert!(job.done_at.is_none(), "no completion time");
    assert_eq!(
        job.planned_on, "2026-10-13",
        "the day where the workspace is"
    );
    assert_eq!(job.shelf, "STOCK", "the first place of stock's own");
    let second = jobs::plan(&world.owner, a_job(&world, None)).await?;
    assert_eq!(second.code, "SRV-2026-0002");
    Ok(())
}

#[tokio::test]
async fn a_job_moves_planned_in_progress_done_or_is_cancelled_and_no_other_way() -> Result<()> {
    // invariant 1098
    let world = ready().await?;
    let job = started(&world).await?;
    assert_eq!(job.state, "in_progress");
    let cancelled = jobs::plan(&world.owner, a_job(&world, None)).await?;
    let cancelled = jobs::cancel(
        &world.owner,
        Cancelling {
            id: cancelled.id.clone(),
            version: cancelled.version,
            reason: "The customer asked to postpone".into(),
        },
    )
    .await?;
    assert_eq!(cancelled.state, "cancelled");
    // A cancelled job does not start, nor move back past the code.
    let refused = jobs::start(
        &world.owner,
        At {
            id: cancelled.id.clone(),
            version: cancelled.version,
        },
    )
    .await
    .expect_err("cancelled");
    assert_eq!(code(&refused), "service.stale");
    for (id, state) in [
        (&cancelled.id, "planned"),
        (&job.id, "done"),
        (&job.id, "planned"),
    ] {
        let written = world
            .handle
            .conn()
            .query(
                "UPDATE type::record('service_job', $id) SET state = $state, version = version + 1",
            )
            .bind(("id", id.clone()))
            .bind(("state", state))
            .await
            .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
        assert!(written.is_err(), "to {state}: {written:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_job_is_completed_only_in_progress_with_its_time_and_note() -> Result<()> {
    // invariant 1099
    // invariant 1122
    let world = ready().await?;
    let planned = jobs::plan(&world.owner, a_job(&world, Some("tech@example.com"))).await?;
    let refused = jobs::complete(
        &world.tech,
        Completing {
            id: planned.id.clone(),
            version: planned.version,
            note: "Done".into(),
        },
    )
    .await
    .expect_err("not started");
    assert_eq!(code(&refused), "service.not_in_progress");
    let job = started(&world).await?;
    let refused = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: job.version,
            note: "  ".into(),
        },
    )
    .await
    .expect_err("no note");
    assert_eq!(code(&refused), "service.note_needed");
    // Nor past the code: the schema wants the note.
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('service_job', $id) SET state = 'completing', version = version + 1")
        .bind(("id", job.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(written.is_err(), "completing with no note: {written:?}");
    let done = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: job.version,
            note: "Boiler serviced".into(),
        },
    )
    .await?;
    assert_eq!(done.row.state, "done");
    assert_eq!(done.row.note.as_deref(), Some("Boiler serviced"));
    assert!(done.row.done_at.is_some(), "its completion time");
    // A second time is refused.
    let refused = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: done.row.version,
            note: "Again".into(),
        },
    )
    .await
    .expect_err("done");
    assert_eq!(code(&refused), "service.done");
    Ok(())
}

#[tokio::test]
async fn completing_takes_the_parts_off_the_van_and_tells_the_books_their_cost() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    let with = jobs::add_part(
        &world.tech,
        part(&job, with.row.version, "SEAL", "1", false),
    )
    .await?;
    let with = jobs::add_labour(
        &world.tech,
        NewLabour {
            id: job.id.clone(),
            version: with.row.version,
            description: "Replaced the filter".into(),
            hours: d("1"),
            rate: d("800"),
            vat: "KDV20".into(),
            chargeable: None,
        },
    )
    .await?;
    assert_eq!(with.views.len(), 3);
    // 150 + 40 + 800 net; charged 150 and 800, each with its 20 per cent.
    assert_eq!(with.net, d("990.00"));
    assert_eq!(with.charged, d("1140.00"));
    jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: with.row.version,
            note: "Boiler serviced".into(),
        },
    )
    .await?;
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("1"));
    assert_eq!(on_the_shelf(&world.handle, "SEAL").await?, d("1"));
    // At the moving average, 50.00 each: the charged part to 621, the other
    // to 770, both out of 153.
    assert_eq!(
        posted(&world).await?,
        vec![
            ("153".to_string(), d("0"), d("100.00")),
            ("621".to_string(), d("50.00"), d("0")),
            ("770".to_string(), d("50.00"), d("0")),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn a_part_the_van_has_not_got_refuses_the_completion_and_moves_nothing() -> Result<()> {
    let world = ready().await?;
    xlarge_module_stock::actions::add_location(
        &world.handle,
        xlarge_module_stock::model::NewLocation {
            code: "A-CUSTOMER".into(),
            name: "Local customers".into(),
            kind: "customer".into(),
            issues_to_work: false,
            parent: None,
        },
    )
    .await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    let with = jobs::add_part(&world.tech, part(&job, with.row.version, "SEAL", "5", true)).await?;
    let refused = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: with.row.version,
            note: "Boiler serviced".into(),
        },
    )
    .await
    .expect_err("short");
    assert!(refused.code.starts_with("stock."), "{refused:?}");
    assert_eq!(
        on_the_shelf(&world.handle, "FILTER").await?,
        d("2"),
        "put back"
    );
    assert_eq!(on_the_shelf(&world.handle, "SEAL").await?, d("2"));
    let now = jobs::job_row(&world.handle, &job.id).await?;
    assert_eq!(now.state, "in_progress", "back in progress");
    assert!(now.note.is_none());
    // And the books hold nothing for it: out and back are one cost each way.
    let books = posted(&world).await?;
    let net: Decimal = books
        .iter()
        .map(|(_, debit, credit)| *debit - *credit)
        .sum();
    assert_eq!(net, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn a_done_job_is_kept_as_it_was() -> Result<()> {
    // invariant 1072
    let world = ready().await?;
    let job = started(&world).await?;
    let done = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: job.version,
            note: "Boiler serviced".into(),
        },
    )
    .await?;
    let refused = jobs::add_part(
        &world.tech,
        part(&job, done.row.version, "FILTER", "1", true),
    )
    .await
    .expect_err("done");
    assert_eq!(code(&refused), "service.done");
    let refused = jobs::update(
        &world.owner,
        serde_json::from_value(json!({
            "id": job.id, "version": done.row.version, "description": "Something else"
        }))
        .expect("a change"),
    )
    .await
    .expect_err("done");
    assert_eq!(code(&refused), "service.done");
    // Nor past the code.
    for statement in [
        "UPDATE type::record('service_job', $id) SET description = 'Else', version = version + 1",
        "UPDATE type::record('service_job', $id) SET used += { kind: 'labour', name: 'More', qty: 1dec, price: 1dec, vat: 'KDV20', rate: 20dec, chargeable: true }, version = version + 1",
        "DELETE type::record('service_job', $id)",
    ] {
        let written = world
            .handle
            .conn()
            .query(statement)
            .bind(("id", job.id.clone()))
            .await
            .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
        assert!(written.is_err(), "{statement}: {written:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_line_is_only_added_to_a_job_this_workspace_has() -> Result<()> {
    // invariant 1090
    let world = ready().await?;
    let refused = jobs::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": "nothing", "version": 1, "product": "FILTER", "qty": "1"
        }))
        .expect("a part"),
    )
    .await
    .expect_err("no such job");
    assert_eq!(code(&refused), "service.no_such_job");
    Ok(())
}

#[tokio::test]
async fn one_workspace_never_sees_another_s_jobs() -> Result<()> {
    // invariant 1111
    let world = ready().await?;
    let job = jobs::plan(&world.owner, a_job(&world, None)).await?;
    let other = workspace(&world.db, "beta").await?;
    let theirs = person(&world.db, "beta", "owner@beta.example", Role::Owner).await?;
    let listed = jobs::jobs(&theirs, Page::default(), Default::default()).await?;
    assert!(listed.rows.is_empty(), "another workspace's list is empty");
    let found = jobs::job_row(&other, &job.id)
        .await
        .expect_err("not theirs");
    assert_eq!(code(&found), "service.no_such_job");
    Ok(())
}

#[tokio::test]
async fn a_technician_works_on_their_own_jobs_and_moves_them_within_the_day() -> Result<()> {
    let world = ready().await?;
    let job = jobs::plan(&world.owner, a_job(&world, Some("tech@example.com"))).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/job.toml"))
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
    for (ctx, can_move, full) in [
        (&world.other, false, false),
        (&world.tech, true, false),
        (&world.owner, true, true),
    ] {
        let data = json!({"job":jobs::job(ctx,&job.id).await?});
        for (field, allowed) in [
            ("reschedule", can_move),
            ("add_part", can_move),
            ("add_labour", can_move),
            ("remove_line", can_move),
            ("start", can_move),
            ("complete", false),
            ("new_time", full),
            ("new_technician", full),
            ("same_day", can_move && !full),
        ] {
            assert_eq!(
                data.pointer(control(field)["when"].as_str().expect("visibility path")),
                Some(&json!(allowed)),
                "{field}"
            );
        }
    }
    assert_eq!(control("same_day")["input"], "text");
    // A time nobody can read is said at the box it was typed in.
    let unread = jobs::reschedule(
        &world.tech,
        serde_json::from_value(json!({
            "id": job.id, "version": job.version, "plannedTime": "after lunch"
        }))
        .expect("a move"),
    )
    .await
    .expect_err("not a time");
    assert_eq!(code(&unread), "service.bad_time");
    assert_eq!(unread.field.as_deref(), Some("plannedTime"));
    // Somebody else's job is not theirs to start.
    let refused = jobs::start(
        &world.other,
        At {
            id: job.id.clone(),
            version: job.version,
        },
    )
    .await
    .expect_err("not theirs");
    assert_eq!(code(&refused), "service.not_your_job");
    // Their own, to later the same day: yes; to another day, or to somebody
    // else: a manager's.
    let later = jobs::reschedule(
        &world.tech,
        serde_json::from_value(json!({
            "id": job.id, "version": job.version, (control("same_day")["field"].as_str().expect("time")): "16:30"
        }))
        .expect("a move"),
    )
    .await?;
    assert_eq!(later.planned_on, "2026-10-13");
    assert_eq!(
        later.planned_at,
        xlarge_platform::clock::instant("2026-10-13T16:30", world.tech.timezone())
            .expect("local time")
    );
    for moving in [
        json!({ "id": job.id, "version": later.version, "plannedAt": "2026-10-14T09:00" }),
        json!({ "id": job.id, "version": later.version, "technician": "other@example.com" }),
    ] {
        let refused =
            jobs::reschedule(&world.tech, serde_json::from_value(moving).expect("a move"))
                .await
                .expect_err("a manager's");
        assert_eq!(code(&refused), "service.not_yours_to_move");
    }
    // Once begun, it is finished by the same two.
    jobs::start(
        &world.tech,
        At {
            id: job.id.clone(),
            version: later.version,
        },
    )
    .await?;
    for (ctx, theirs) in [
        (&world.other, false),
        (&world.tech, true),
        (&world.owner, true),
    ] {
        let data = json!({"job": jobs::job(ctx, &job.id).await?});
        for (field, allowed) in [("start", false), ("complete", theirs)] {
            assert_eq!(
                data.pointer(control(field)["when"].as_str().expect("visibility path")),
                Some(&json!(allowed)),
                "{field} once begun"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_technician_a_job_moves_to_and_from_is_told() -> Result<()> {
    let world = ready().await?;
    let job = jobs::plan(&world.owner, a_job(&world, Some("tech@example.com"))).await?;
    let told = |notices: Vec<xlarge_platform::notify::Notification>, code: &str| {
        notices
            .into_iter()
            .filter(|notice| notice.code == code)
            .count()
    };
    let tech = world.tech.principal().user.clone();
    let other = world.other.principal().user.clone();
    let unread = |user: String| {
        let handle = world.handle.clone();
        async move { xlarge_platform::notify::unread(&handle, &user, Role::Operator).await }
    };
    assert_eq!(
        told(unread(tech.clone()).await?, "service.told.job_given"),
        1
    );
    jobs::reschedule(
        &world.owner,
        serde_json::from_value(json!({
            "id": job.id, "version": job.version, "technician": "other@example.com"
        }))
        .expect("a move"),
    )
    .await?;
    assert_eq!(
        told(unread(tech).await?, "service.told.job_taken"),
        1,
        "the old one"
    );
    assert_eq!(
        told(unread(other).await?, "service.told.job_given"),
        1,
        "the new one"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_completions_at_once_leave_one() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    let mut writers = Vec::new();
    for _ in 0..8 {
        let tech = world.tech.clone();
        let id = job.id.clone();
        let version = with.row.version;
        writers.push(tokio::spawn(async move {
            jobs::complete(
                &tech,
                Completing {
                    id,
                    version,
                    note: "Done".into(),
                },
            )
            .await
        }));
    }
    let mut done = 0;
    for writer in writers {
        if writer.await.expect("a writer").is_ok() {
            done += 1;
        }
    }
    assert_eq!(done, 1, "one completion");
    assert_eq!(
        on_the_shelf(&world.handle, "FILTER").await?,
        d("1"),
        "one part off"
    );
    Ok(())
}

/// An account is named on the item when it is the technician of a job that
/// is not cancelled and the job's words, or a line's name or code, are that
/// item. Case and the space inside the words are folded.
#[tokio::test]
async fn an_account_is_named_on_the_item_it_services() -> Result<()> {
    let world = ready().await?;
    let user = world.tech.principal().user.clone();
    let job = jobs::plan(&world.owner, a_job(&world, Some("tech@example.com"))).await?;
    assert!(published::named_on_item(&world.handle, &user, "  Service   the   BOILER ").await?);
    assert!(!published::named_on_item(&world.handle, &user, "the crane").await?);
    assert!(
        !published::named_on_item(
            &world.handle,
            &world.other.principal().user,
            "Service the boiler"
        )
        .await?
    );
    assert!(!published::named_on_item(&world.handle, &user, "  ").await?);
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    assert!(published::named_on_item(&world.handle, &user, "filter").await?);
    assert!(published::named_on_item(&world.handle, &user, "FILTER part").await?);
    jobs::cancel(
        &world.owner,
        Cancelling {
            id: job.id,
            version: with.row.version,
            reason: "the customer moved".into(),
        },
    )
    .await?;
    assert!(!published::named_on_item(&world.handle, &user, "Service the boiler").await?);
    assert!(!published::named_on_item(&world.handle, &user, "filter").await?);
    Ok(())
}

/// A price with more places than the currency is stored at those places, and
/// the invoice is given that figure. TRY keeps two.
#[tokio::test]
async fn a_price_past_the_currency_s_places_is_stored_rounded_and_invoiced_so() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/job.toml"))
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
    for (id, field) in [("part_price", "price"), ("part_vat", "vat")] {
        assert!(
            screen
                .components
                .iter()
                .any(|c| c.id == id && c.parent.as_deref() == Some("add_part"))
        );
        assert_eq!(control(id)["field"], field);
        assert!(control(id)["default"].is_null());
    }
    xlarge_platform::entitlement::revoke(&world.db, "acme", "sales").await?;
    let without_sales = person(&world.db, "acme", "dispatcher@example.com", Role::Manager).await?;
    let mut missing = part(&job, job.version, "FILTER", "1", true);
    let refused = jobs::add_part(&without_sales, part(&job, job.version, "FILTER", "1", true))
        .await
        .expect_err("no list price");
    assert_eq!(code(&refused), "service.price_needed");
    missing.price = Some(d("10.125"));
    let refused = jobs::add_part(&without_sales, missing)
        .await
        .expect_err("no list VAT");
    assert_eq!(code(&refused), "service.vat_needed");
    let with = jobs::add_part(
        &without_sales,
        serde_json::from_value(json!({
            "id": job.id, "version": job.version, "product": "FILTER", "qty": "1",
            (control("part_price")["field"].as_str().expect("price")): "10.125",
            (control("part_vat")["field"].as_str().expect("VAT")): "KDV20", "chargeable": true,
        }))
        .expect("a part"),
    )
    .await?;
    assert_eq!(with.row.used[0].price, d("10.13"));
    let with = jobs::add_labour(
        &world.tech,
        NewLabour {
            id: job.id.clone(),
            version: with.row.version,
            description: "An hour".into(),
            hours: d("1"),
            rate: d("10.124"),
            vat: "KDV20".into(),
            chargeable: None,
        },
    )
    .await?;
    assert_eq!(with.row.used[1].price, d("10.12"));
    let done = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: with.row.version,
            note: "Done".into(),
        },
    )
    .await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/job.toml"))
        .expect("valid screen");
    let button = screen
        .components
        .iter()
        .find(|c| c.id == "invoice")
        .expect("screen control");
    xlarge_platform::entitlement::revoke(&world.db, "acme", "invoice").await?;
    let without = person(&world.db, "acme", "second@example.com", Role::Owner).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "invoice", None, None).await?;
    for (ctx, allowed) in [(&without, false), (&world.owner, true)] {
        let data = json!({"job": jobs::job(ctx, &job.id).await?});
        assert_eq!(
            data.pointer(button.properties["when"].as_str().expect("visibility path")),
            Some(&json!(allowed))
        );
    }
    let invoiced = jobs::invoice(
        &world.owner,
        At {
            id: job.id,
            version: done.row.version,
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE unit_price FROM invoice_line
                 WHERE invoice = type::record('invoice', $id) ORDER BY position",
        )
        .bind(("id", invoiced.invoice))
        .await
        .map_err(AppError::from)?;
    let prices: Vec<Decimal> = response.take(0).map_err(AppError::from)?;
    assert_eq!(prices, vec![d("10.13"), d("10.12")]);
    Ok(())
}

async fn leave_completing(handle: &Handle, id: &str, extra: &str) -> Result<()> {
    handle
        .guarded(format!(
            "UPDATE type::record('service_job', $id) SET state = 'completing',
                 note = 'Boiler serviced', version = version + 1, {extra}
             WHERE state = 'in_progress'"
        ))
        .bind("id", id)
        .run()
        .await?;
    Ok(())
}

/// A job left in `completing` after its part had already left the shelf
/// finishes, and the part is not issued again.
#[tokio::test]
async fn a_job_left_completing_finishes_without_issuing_the_part_again() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    leave_completing(
        &world.handle,
        &job.id,
        "parts_out = 1, complete_version = version",
    )
    .await?;
    xlarge_module_stock::published::issue(
        &world.handle,
        &world.tech.principal().user,
        xlarge_module_stock::published::Selling {
            sku: "FILTER".into(),
            lot: None,
            shelf: with.row.shelf.clone(),
            qty: d("1"),
            reference: with.row.code.clone(),
        },
        "2026-10-13",
        xlarge_module_stock::published::BooksKinds {
            out: xlarge_platform::books::kind::SERVICE_COST,
            back: xlarge_platform::books::kind::SERVICE_COST_BACK,
        },
    )
    .await?;
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("1"));
    let now = jobs::job_row(&world.handle, &job.id).await?;
    let finished = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: now.version,
            note: "Boiler serviced".into(),
        },
    )
    .await?;
    assert_eq!(finished.row.state, "done");
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("1"));
    Ok(())
}

/// The shelf was read, then the part left, and the process stopped before the
/// count moved. The next completion sees the shelf and does not issue again.
#[tokio::test]
async fn a_completion_that_stopped_after_the_issue_does_not_issue_twice() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    leave_completing(
        &world.handle,
        &job.id,
        "parts_out = 0, peek_line = 0, peek_qty = 2dec, peek_at = <datetime>'2020-01-01T00:00:00Z',
         complete_version = version",
    )
    .await?;
    xlarge_module_stock::published::issue(
        &world.handle,
        &world.tech.principal().user,
        xlarge_module_stock::published::Selling {
            sku: "FILTER".into(),
            lot: None,
            shelf: with.row.shelf.clone(),
            qty: d("1"),
            reference: with.row.code.clone(),
        },
        "2026-10-13",
        xlarge_module_stock::published::BooksKinds {
            out: xlarge_platform::books::kind::SERVICE_COST,
            back: xlarge_platform::books::kind::SERVICE_COST_BACK,
        },
    )
    .await?;
    let now = jobs::job_row(&world.handle, &job.id).await?;
    let finished = jobs::complete(
        &world.tech,
        Completing {
            id: job.id,
            version: now.version,
            note: "Boiler serviced".into(),
        },
    )
    .await?;
    assert_eq!(finished.row.state, "done");
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("1"));
    Ok(())
}

/// Putting a part back failed. The job stays `completing` and the person hears
/// the stock refusal. A later call puts the part back and opens the job again,
/// and does not issue it a second time.
#[tokio::test]
async fn a_put_back_that_fails_can_be_finished_later() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    leave_completing(
        &world.handle,
        &job.id,
        "parts_out = 1, undoing = true, hold_code = 'stock.would_go_negative',
         complete_version = version",
    )
    .await?;
    let now = jobs::job_row(&world.handle, &job.id).await?;
    let refused = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: now.version,
            note: "Boiler serviced".into(),
        },
    )
    .await
    .expect_err("the part is not out to put back");
    assert!(code(&refused).starts_with("stock."), "{refused:?}");
    let stuck = jobs::job_row(&world.handle, &job.id).await?;
    assert_eq!(stuck.state, "completing");
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("2"));

    xlarge_module_stock::published::issue(
        &world.handle,
        &world.tech.principal().user,
        xlarge_module_stock::published::Selling {
            sku: "FILTER".into(),
            lot: None,
            shelf: with.row.shelf.clone(),
            qty: d("1"),
            reference: with.row.code.clone(),
        },
        "2026-10-13",
        xlarge_module_stock::published::BooksKinds {
            out: xlarge_platform::books::kind::SERVICE_COST,
            back: xlarge_platform::books::kind::SERVICE_COST_BACK,
        },
    )
    .await?;
    let again = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: stuck.version,
            note: "Boiler serviced".into(),
        },
    )
    .await
    .expect_err("rolled back");
    assert!(code(&again).starts_with("stock."), "{again:?}");
    let open = jobs::job_row(&world.handle, &job.id).await?;
    assert_eq!(open.state, "in_progress");
    assert!(open.note.is_none());
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("2"));
    Ok(())
}

/// A draft left on the job when the mark did not finish is the invoice. A
/// second call does not write another.
#[tokio::test]
async fn a_draft_left_on_the_job_is_the_invoice_and_not_a_second_one() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_labour(
        &world.tech,
        NewLabour {
            id: job.id.clone(),
            version: job.version,
            description: "An hour".into(),
            hours: d("1"),
            rate: d("10"),
            vat: "KDV20".into(),
            chargeable: Some(true),
        },
    )
    .await?;
    let done = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: with.row.version,
            note: "Done".into(),
        },
    )
    .await?;
    let spare = xlarge_module_invoice::published::draft(
        &world.owner,
        xlarge_module_invoice::published::DraftInvoice {
            partner: world.partner.clone(),
            note: Some(format!("{}: {}", done.row.code, done.row.description)),
            lines: vec![xlarge_module_invoice::published::DraftLine {
                product: None,
                description: "An hour".into(),
                qty: d("1"),
                unit_price: d("10"),
                discount: None,
                loyalty_discount: 0,
                vat_code: "KDV20".into(),
            }],
        },
    )
    .await?;
    world
        .handle
        .guarded(
            "UPDATE type::record('service_job', $id) SET spare_draft = $spare, version = version + 1
             WHERE invoice = NONE",
        )
        .bind("id", &job.id)
        .bind("spare", &spare)
        .run()
        .await?;
    let marked = jobs::job_row(&world.handle, &job.id).await?;
    let invoiced = jobs::invoice(
        &world.owner,
        At {
            id: job.id.clone(),
            version: marked.version,
        },
    )
    .await?;
    assert_eq!(invoiced.invoice, spare);
    let mut count = world
        .handle
        .conn()
        .query("RETURN array::len(SELECT VALUE id FROM invoice)")
        .await
        .map_err(AppError::from)?;
    let invoices: Option<i64> = count.take(0).map_err(AppError::from)?;
    assert_eq!(invoices, Some(1));
    let row = jobs::job_row(&world.handle, &job.id).await?;
    assert_eq!(row.invoice.as_deref(), Some(spare.as_str()));
    Ok(())
}

/// The week and one person's day stay bounded even on an unusually full calendar.
#[tokio::test]
async fn the_week_and_my_day_have_a_row_cap() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "FOR $n IN 1..=2001 {
                 CREATE service_job SET code = 'BULK-' + <string>$n,
                     partner = type::record('partner', $partner),
                     technician = type::record('app_user', $technician),
                     planned_at = <datetime>'2026-10-13T09:00:00Z', planned_on = '2026-10-13',
                     shelf = 'STOCK', description = 'Bulk work', state = 'planned'
             }",
        )
        .bind(("partner", world.partner.clone()))
        .bind(("technician", world.tech.principal().user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert_eq!(jobs::today_s(&world.tech).await?.len(), 2000);
    let days = jobs::days(&world.tech).await?;
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].jobs, 2000);
    Ok(())
}

/// A job and its number belong to the company where the job was planned.
#[tokio::test]
async fn a_job_stays_behind_its_company() -> Result<()> {
    let world = ready().await?;
    let home_job = jobs::plan(&world.owner, a_job(&world, Some("tech@example.com"))).await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let home = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&world.handle, &session, &user, "south").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    xlarge_module_stock::warehouses::add_warehouse(
        south.handle(),
        xlarge_module_stock::warehouses::NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    let south_job = jobs::plan(&south, a_job(&world, None)).await?;
    assert_eq!(south_job.code, home_job.code);

    identity::add_company_member(&world.handle, "the", &world.other.principal().user).await?;
    let other_grant =
        identity::sign_in(&world.handle, "other@example.com", "a long enough password").await?;
    let only_the = Ctx::open(&world.db, &Store::in_memory(), "acme", &other_grant.token).await?;
    let hidden = jobs::job_row(only_the.handle(), &south_job.id).await;
    match hidden {
        Err(err) => assert_eq!(err.code, "service.no_such_job"),
        Ok(_) => panic!("another company's job was visible"),
    }
    let cancelled = jobs::cancel(
        &only_the,
        Cancelling {
            id: south_job.id.clone(),
            version: south_job.version,
            reason: "Must not cross the company wall".into(),
        },
    )
    .await;
    match cancelled {
        Err(err) => assert_eq!(err.code, "service.no_such_job"),
        Ok(_) => panic!("another company's job was cancelled"),
    }
    let listed = jobs::jobs(&only_the, Page::default(), JobFilter::default()).await?;
    assert!(listed.rows.iter().any(|job| job.id == home_job.id));
    assert!(listed.rows.iter().all(|job| job.id != south_job.id));
    Ok(())
}

/// The invoice of a job is its own company's, whichever company whoever makes
/// it is working in, and the job is given to that company's people alone.
#[tokio::test]
async fn a_job_s_invoice_and_people_are_its_own_company_s() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    let done = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: with.row.version,
            note: "Done".into(),
        },
    )
    .await?;
    let planned = jobs::plan(&world.owner, a_job(&world, None)).await?;

    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let home = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::add_company_member(&world.handle, "the", world.tech.actor()).await?;
    identity::add_company_member(&world.handle, "south", world.other.actor()).await?;
    identity::set_current_company(&world.handle, &session, &user, "south").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));

    let invoiced = jobs::invoice(
        &south,
        At {
            id: job.id,
            version: done.row.version,
        },
    )
    .await?;
    let mut found = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM type::record('invoice', $id)")
        .bind(("id", invoiced.invoice))
        .await
        .map_err(AppError::from)?;
    let company: Option<String> = found.take(0).map_err(AppError::from)?;
    assert_eq!(company.as_deref(), Some("the"));

    let moving = |technician: &str| {
        serde_json::from_value(json!({
            "id": planned.id, "version": planned.version, "technician": technician,
        }))
        .expect("a change")
    };
    let refused = jobs::reschedule(&south, moving("other@example.com"))
        .await
        .expect_err("somebody of south alone");
    assert_eq!(code(&refused), "service.no_such_person");
    let offered = jobs::people(
        south.handle(),
        &Page::default(),
        identity::WorkOf {
            id: Some(planned.id.clone()),
        },
    )
    .await?;
    let mut offered: Vec<String> = offered.rows.into_iter().map(|row| row.email).collect();
    offered.sort();
    assert_eq!(offered, ["owner@example.com", "tech@example.com"]);
    jobs::reschedule(&south, moving("tech@example.com")).await?;
    Ok(())
}

/// A stop after a successful put-back but before its count moved does not put
/// the same part back again on the next call.
#[tokio::test]
async fn a_completion_that_stopped_after_the_put_back_does_not_return_twice() -> Result<()> {
    let world = ready().await?;
    let job = started(&world).await?;
    let with = jobs::add_part(&world.tech, part(&job, job.version, "FILTER", "1", true)).await?;
    leave_completing(
        &world.handle,
        &job.id,
        "parts_out = 1, undoing = true, hold_code = 'stock.would_go_negative',
         peek_line = 0, peek_qty = 1dec, peek_at = <datetime>'2020-01-01T00:00:00Z',
         complete_version = version",
    )
    .await?;
    let selling = xlarge_module_stock::published::Selling {
        sku: "FILTER".into(),
        lot: None,
        shelf: with.row.shelf.clone(),
        qty: d("1"),
        reference: with.row.code.clone(),
    };
    let kinds = xlarge_module_stock::published::BooksKinds {
        out: xlarge_platform::books::kind::SERVICE_COST,
        back: xlarge_platform::books::kind::SERVICE_COST_BACK,
    };
    xlarge_module_stock::published::issue(
        &world.handle,
        &world.tech.principal().user,
        selling.clone(),
        "2026-10-13",
        kinds,
    )
    .await?;
    xlarge_module_stock::published::put_back(
        &world.handle,
        &world.tech.principal().user,
        selling,
        "2026-10-13",
        kinds,
    )
    .await?;
    let now = jobs::job_row(&world.handle, &job.id).await?;
    let refused = jobs::complete(
        &world.tech,
        Completing {
            id: job.id.clone(),
            version: now.version,
            note: "Boiler serviced".into(),
        },
    )
    .await
    .expect_err("rolled back");
    assert_eq!(code(&refused), "stock.would_go_negative");
    let open = jobs::job_row(&world.handle, &job.id).await?;
    assert_eq!(open.state, "in_progress");
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("2"));
    Ok(())
}

/// A job takes its parts from a shelf of its own company: when it is planned,
/// and when its card is changed by somebody with another company open.
#[tokio::test]
async fn a_job_takes_a_shelf_of_its_own_company() -> Result<()> {
    let world = ready().await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let open = async || Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await;
    let home = open().await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    let mine = ["the".to_string()];
    let (handle, named) = (&world.handle, Some("the"));
    identity::add_company(
        handle,
        Some(&session),
        &user,
        &mine,
        named,
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(handle, &session, &user, "south").await?;
    let south = open().await?;
    let depot = json!({ "code": "SOUTH", "name": "South depot" });
    let depot = serde_json::from_value(depot).expect("a warehouse");
    xlarge_module_stock::warehouses::add_warehouse(south.handle(), depot).await?;
    identity::set_current_company(handle, &session, &user, "the").await?;
    let home = open().await?;

    let from = |shelf: &str| {
        let mut job = a_job(&world, None);
        job.shelf = Some(shelf.into());
        job
    };
    for (who, theirs, own) in [
        (&home, "SOUTH-STOCK", "STOCK"),
        (&south, "STOCK", "SOUTH-STOCK"),
    ] {
        let refused = jobs::plan(who, from(theirs)).await.expect_err(theirs);
        assert_eq!(code(&refused), "service.no_such_shelf");
        assert_eq!(refused.field.as_deref(), Some("shelf"));
        assert_eq!(jobs::plan(who, from(own)).await?.shelf, own);
    }
    // South's job, its card changed with the first company open.
    let job = jobs::plan(&south, from("SOUTH-STOCK")).await?;
    let change = |shelf: &str| {
        let change = json!({ "id": job.id, "version": job.version, "shelf": shelf });
        serde_json::from_value(change).expect("a change")
    };
    let refused = jobs::update(&home, change("STOCK"))
        .await
        .expect_err("STOCK");
    assert_eq!(code(&refused), "service.no_such_shelf");
    let changed = jobs::update(&home, change("south-stock")).await?;
    assert_eq!(changed.shelf, "SOUTH-STOCK");

    // And ended with the first company open: the part leaves south's shelf.
    xlarge_module_stock::published::receive(
        south.handle(),
        &user,
        xlarge_module_stock::published::Receiving {
            sku: "FILTER".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "SOUTH-STOCK".into(),
            qty: d("1"),
            unit: None,
            value: d("20"),
            reference: "S-1".into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await?;
    let at = At {
        id: changed.id.clone(),
        version: changed.version,
    };
    let job = jobs::start(&south, at).await?;
    let with = jobs::add_part(&south, part(&job, job.version, "FILTER", "1", true)).await?;
    let before = on_the_shelf(handle, "FILTER").await?;
    let done = Completing {
        id: job.id.clone(),
        version: with.row.version,
        note: "Boiler serviced".into(),
    };
    assert_eq!(jobs::complete(&home, done).await?.row.state, "done");
    let left = xlarge_module_stock::published::qty_of(handle, "FILTER", "SOUTH-STOCK", None);
    assert_eq!(left.await?, d("0"));
    assert_eq!(on_the_shelf(handle, "FILTER").await?, before);
    Ok(())
}

#[tokio::test]
async fn late_documents_date_service_visits() -> Result<()> {
    let world = ready().await?;
    let mut input = a_job(&world, None);
    input.planned_at = "2025-12-31T14:00".into();
    assert_eq!(jobs::plan(&world.owner, input).await?.code, "SRV-2025-0001");
    Ok(())
}
