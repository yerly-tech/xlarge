//! Hours on a project a service line opened become invoice lines at that
//! line's price, once per timesheet entry, and the project shows their cost
//! against what was invoiced (spec 178, A38).

use rust_decimal::Decimal;
use xlarge_module_project::model::Billing;
use xlarge_module_project::work;
use xlarge_module_sales::published::{DraftLine, DraftOrder};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
    customer: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn line(sku: &str, description: &str) -> DraftLine {
    DraftLine {
        product: Some(sku.into()),
        description: description.into(),
        qty: d("1"),
        unit_price: d("100"),
        vat_code: Some("KDV20".into()),
    }
}

async fn ready() -> Result<World> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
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
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_project::migrate(&handle).await?;
    xlarge_module_project::extend(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "sales", None, None).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "project", None, None).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "invoice", None, None).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "departments", None, None).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "employees", None, None).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let partner = serde_json::from_value(serde_json::json!({
        "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        "address": "Kordon 1", "city": "Izmir",
    }))
    .expect("a partner");
    let customer = xlarge_module_partners::actions::create(&handle, partner)
        .await?
        .id;
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit', kind = 'service',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:product_visit SET product = product:visit, price = 100dec, vat = 'KDV20';",
        )
        .await?
        .check()?;
    Ok(World {
        handle,
        ctx,
        customer,
    })
}

async fn ids(world: &World, query: &str, key: &str, value: &str) -> Result<Vec<String>> {
    let mut response = world
        .handle
        .conn()
        .query(query)
        .bind((key, value.to_string()))
        .await?;
    Ok(response.take(0)?)
}

#[tokio::test]
async fn service_hours_are_invoiced_once_at_the_line_price_and_the_project_shows_its_profit()
-> Result<()> {
    let world = ready().await?;
    let (project_id, task_id) = service_task(&world).await?;
    let card = xlarge_module_employees::actions::create(
        &world.handle,
        "system",
        serde_json::from_value(serde_json::json!({ "name": "Owner" })).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        &world.handle,
        xlarge_module_employees::model::Linking {
            id: card.id.clone(),
            version: card.version,
            user: Some(Some(world.ctx.principal().user.clone())),
        },
    )
    .await?;
    // Fifty lira an hour.
    xlarge_module_employees::actions::set_hour_cost(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "employee": card.id, "kurus": 5_000, "validFrom": "2026-01-01"
        }))
        .expect("a rate"),
    )
    .await?;

    work::log(
        &world.ctx,
        serde_json::from_value(serde_json::json!({ "task": task_id, "hours": "2" }))
            .expect("hours"),
    )
    .await?;
    work::log(
        &world.ctx,
        serde_json::from_value(serde_json::json!({ "task": task_id, "hours": "1" }))
            .expect("hours"),
    )
    .await?;

    let before = work::project(&world.ctx, &project_id).await?;
    assert_eq!(before.cost_kurus, 15_000, "three hours at fifty lira");
    assert_eq!(before.invoiced_kurus, 0, "nothing billed yet");
    assert_eq!(before.profit_kurus, -15_000);

    let billed = work::bill(
        &world.ctx,
        Billing {
            id: project_id.clone(),
            version: before.row.version,
            until: None,
        },
    )
    .await?;
    assert!(billed.order.is_none(), "a service line bills an invoice");
    let invoice_id = billed.invoice.expect("the draft invoice");
    assert_eq!(billed.lines, 2, "one line per hour entry");
    assert_eq!(billed.hours, d("3"));

    let invoice = xlarge_module_invoice::invoices::get(&world.handle, &invoice_id).await?;
    assert_eq!(invoice.row.state, "draft");
    assert_eq!(invoice.lines.len(), 2);
    let mut qtys: Vec<Decimal> = invoice.lines.iter().map(|line| line.row.qty).collect();
    qtys.sort();
    assert_eq!(qtys, vec![d("1"), d("2")]);
    for line in &invoice.lines {
        assert_eq!(line.row.unit_price, d("100"));
        assert_eq!(line.row.vat_code, "KDV20");
        assert_eq!(line.row.product.as_deref(), Some("VISIT"));
    }

    let current = work::project(&world.ctx, &project_id).await?;
    let again = work::bill(
        &world.ctx,
        Billing {
            id: project_id.clone(),
            version: current.row.version,
            until: None,
        },
    )
    .await
    .expect_err("each entry is billed once");
    assert_eq!(again.code, "project.nothing_to_bill");
    let still = xlarge_module_invoice::invoices::get(&world.handle, &invoice_id).await?;
    assert_eq!(still.lines.len(), 2, "the first invoice is left as it was");

    assert_eq!(current.cost_kurus, 15_000);
    assert_eq!(
        current.invoiced_kurus, 30_000,
        "three hours at a hundred lira"
    );
    assert_eq!(current.profit_kurus, 15_000);

    work::log(
        &world.ctx,
        serde_json::from_value(serde_json::json!({ "task": task_id, "hours": "1" }))
            .expect("hours"),
    )
    .await?;
    let with_more = work::project(&world.ctx, &project_id).await?;
    assert_eq!(
        with_more.cost_kurus, 20_000,
        "the new hour costs before it is billed"
    );
    assert_eq!(with_more.invoiced_kurus, 30_000);
    assert_eq!(with_more.profit_kurus, 10_000);

    let more = work::bill(
        &world.ctx,
        Billing {
            id: project_id.clone(),
            version: with_more.row.version,
            until: None,
        },
    )
    .await?;
    let second = more.invoice.expect("a second draft for the new hour");
    assert_ne!(second, invoice_id);
    assert_eq!(more.lines, 1);
    assert_eq!(more.hours, d("1"));
    let second_invoice = xlarge_module_invoice::invoices::get(&world.handle, &second).await?;
    assert_eq!(second_invoice.lines.len(), 1);
    assert_eq!(second_invoice.lines[0].row.qty, d("1"));
    assert_eq!(second_invoice.lines[0].row.unit_price, d("100"));
    let first_still = xlarge_module_invoice::invoices::get(&world.handle, &invoice_id).await?;
    assert_eq!(first_still.lines.len(), 2);

    let after = work::project(&world.ctx, &project_id).await?;
    assert_eq!(after.cost_kurus, 20_000);
    assert_eq!(after.invoiced_kurus, 40_000);
    assert_eq!(after.profit_kurus, 20_000);
    Ok(())
}

async fn rate_hours(world: &World) -> Result<Billing> {
    let project = work::create(
        &world.ctx,
        serde_json::from_value(serde_json::json!({
            "name": "Rate project",
            "partner": world.customer,
            "rate": "100",
            "service": "visit"
        }))
        .expect("a project"),
    )
    .await?;
    let task = work::add_task(
        &world.ctx,
        serde_json::from_value(serde_json::json!({
            "id": project.id,
            "name": "Billable task"
        }))
        .expect("a task"),
    )
    .await?;
    work::log(
        &world.ctx,
        serde_json::from_value(serde_json::json!({ "task": task.id, "hours": "2" }))
            .expect("hours"),
    )
    .await?;
    let current = work::project(&world.ctx, &project.id).await?;
    Ok(Billing {
        id: project.id,
        version: current.row.version,
        until: None,
    })
}

#[tokio::test]
async fn bill_hours_needs_sales_and_a_service_line_also_needs_invoicing() -> Result<()> {
    let world = ready().await?;
    let rate = rate_hours(&world).await?;
    let (service, _) = service_task(&world).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/project.toml"))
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
    let db = world.ctx.db();
    for (remove, ordinary, from_line) in [
        (None, true, true),
        (Some("invoice"), true, false),
        (Some("sales"), false, false),
    ] {
        if let Some(module) = remove {
            xlarge_platform::entitlement::revoke(db, "acme", module).await?;
        }
        let ctx = Ctx::system(db, &Store::in_memory(), "acme").await?;
        for (id, allowed) in [(&rate.id, ordinary), (&service, from_line)] {
            let data = serde_json::json!({"project":work::project(&ctx,id).await?});
            assert_eq!(
                data.pointer(control("bill")["when"].as_str().expect("visibility path")),
                Some(&serde_json::json!(allowed))
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn billing_resumes_a_pending_order_instead_of_drafting_the_hours_again() -> Result<()> {
    let world = ready().await?;
    let billing = rate_hours(&world).await?;
    world
        .handle
        .guarded(
            "UPDATE project_hours SET billed_by = 'project-pending:pending-order', version = version + 1
             WHERE project = type::record('project', $project);",
        )
        .bind("project", &billing.id)
        .run()
        .await?;

    let billed = work::bill(&world.ctx, billing.clone()).await?;
    assert_eq!(billed.order.as_deref(), Some("pending-order"));
    assert_eq!(billed.hours, d("2"));
    let orders = ids(
        &world,
        "SELECT VALUE record::id(id) FROM sales_order WHERE note = $note",
        "note",
        "Rate project",
    )
    .await?;
    assert_eq!(orders, vec!["pending-order"]);
    let marked = ids(
        &world,
        "SELECT VALUE billed_by FROM project_hours WHERE project = type::record('project', $project)",
        "project",
        &billing.id,
    )
    .await?;
    assert_eq!(marked, vec!["pending-order"]);
    Ok(())
}

#[tokio::test]
async fn a_failed_invoice_mark_leaves_no_draft_and_the_retry_bills_once() -> Result<()> {
    let world = ready().await?;
    let order_id = xlarge_module_sales::published::draft_order(
        &world.ctx,
        DraftOrder {
            partner: world.customer.clone(),
            note: None,
            lines: vec![line("VISIT", "Sampling visit")],
        },
    )
    .await?;
    let order = xlarge_module_sales::orders::get(&world.ctx, &order_id).await?;
    let service = order.lines[0].row.id.clone();
    work::arm(&world.ctx, &service).await?;
    xlarge_module_sales::orders::confirm(
        &world.ctx,
        xlarge_module_sales::model::At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    work::open_armed(&world.ctx, &order.row.id).await?;
    let project_id = ids(
        &world,
        "SELECT VALUE record::id(id) FROM project WHERE sale_line = $line",
        "line",
        &service,
    )
    .await?;
    let task_id = ids(
        &world,
        "SELECT VALUE record::id(id) FROM project_task WHERE project = type::record('project', $project)",
        "project",
        &project_id[0],
    )
    .await?;
    work::log(
        &world.ctx,
        serde_json::from_value(serde_json::json!({ "task": task_id[0], "hours": "2" }))
            .expect("hours"),
    )
    .await?;
    let project = work::project(&world.ctx, &project_id[0]).await?;
    let billing = Billing {
        id: project_id[0].clone(),
        version: project.row.version,
        until: None,
    };
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_billing_mark ON TABLE project_hours
             WHEN $event = 'UPDATE' AND $after.billed_by != NONE
             THEN { THROW '{\"code\":\"test.refused_mark\"}' };
             DEFINE EVENT OVERWRITE test_refuses_invoice_cleanup ON TABLE invoice
             WHEN $event = 'DELETE' THEN { THROW '{\"code\":\"test.refused_cleanup\"}' };",
        )
        .await?
        .check()?;

    let failed = work::bill(&world.ctx, billing.clone())
        .await
        .expect_err("the hours mark is forced to fail");
    assert_eq!(failed.code, "test.refused_mark");
    let left = ids(
        &world,
        "SELECT VALUE record::id(id) FROM invoice WHERE note = $note",
        "note",
        &project.row.name,
    )
    .await?;
    assert!(left.is_empty(), "a failed mark leaves no invoice draft");

    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT test_refuses_billing_mark ON TABLE project_hours;
             REMOVE EVENT test_refuses_invoice_cleanup ON TABLE invoice;",
        )
        .await?
        .check()?;
    let billed = work::bill(&world.ctx, billing).await?;
    assert!(billed.invoice.is_some());
    let invoices = ids(
        &world,
        "SELECT VALUE record::id(id) FROM invoice WHERE note = $note",
        "note",
        &project.row.name,
    )
    .await?;
    assert_eq!(invoices.len(), 1, "the retry bills the hours once");
    Ok(())
}

async fn service_task(world: &World) -> Result<(String, String)> {
    let order_id = xlarge_module_sales::published::draft_order(
        &world.ctx,
        DraftOrder {
            partner: world.customer.clone(),
            note: None,
            lines: vec![line("VISIT", "Sampling visit")],
        },
    )
    .await?;
    let order = xlarge_module_sales::orders::get(&world.ctx, &order_id).await?;
    let service = order.lines[0].row.id.clone();
    work::arm(&world.ctx, &service).await?;
    xlarge_module_sales::orders::confirm(
        &world.ctx,
        xlarge_module_sales::model::At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    work::open_armed(&world.ctx, &order.row.id).await?;

    let project_id = ids(
        world,
        "SELECT VALUE record::id(id) FROM project WHERE sale_line = $line",
        "line",
        &service,
    )
    .await?;
    assert_eq!(project_id.len(), 1, "one project for the line");
    let project_id = project_id[0].clone();
    let task_id = ids(
        world,
        "SELECT VALUE record::id(id) FROM project_task WHERE project = type::record('project', $project)",
        "project",
        &project_id,
    )
    .await?;
    assert_eq!(task_id.len(), 1, "one task");
    let task_id = task_id[0].clone();

    Ok((project_id, task_id))
}

#[tokio::test]
async fn currency_places_invoiced_hours() -> Result<()> {
    for (currency, expected) in [("TRY", 30_000), ("JPY", 300), ("KWD", 300_000)] {
        let world = ready_in(currency).await?;
        let (id, task) = service_task(&world).await?;
        work::log(
            &world.ctx,
            serde_json::from_value(serde_json::json!({
                "task": task, "hours": "3"
            }))
            .expect("hours"),
        )
        .await?;
        let before = work::project(&world.ctx, &id).await?;
        work::bill(
            &world.ctx,
            Billing {
                id: id.clone(),
                version: before.row.version,
                until: None,
            },
        )
        .await?;
        let after = work::project(&world.ctx, &id).await?;
        assert_eq!(after.invoiced_kurus, expected, "{currency}");
    }
    Ok(())
}

/// Both roads: hours at the project's rate make an order, hours on a line's
/// project an invoice, each in the project's company while the person works in
/// another.
#[tokio::test]
async fn a_project_s_hours_are_billed_in_its_own_company() -> Result<()> {
    let world = ready().await?;
    let rate = rate_hours(&world).await?;
    let (service, task) = service_task(&world).await?;
    work::log(
        &world.ctx,
        serde_json::from_value(serde_json::json!({ "task": task, "hours": "2" })).expect("hours"),
    )
    .await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let db = world.ctx.db();
    let home = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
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
    let south = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let ordered = work::bill(&south, rate).await?;
    let version = work::project(&south, &service).await?.row.version;
    let invoiced = work::bill(
        &south,
        Billing {
            id: service,
            version,
            until: None,
        },
    )
    .await?;
    for (table, id) in [
        ("sales_order", ordered.order),
        ("invoice", invoiced.invoice),
    ] {
        let company = ids(
            &world,
            "SELECT VALUE record::id(company ?? type::record('company', 'the')) FROM sales_order, invoice
                 WHERE record::id(id) = $id",
            "id",
            &id.unwrap_or_else(|| panic!("no {table}")),
        )
        .await?;
        assert_eq!(company, ["the"], "{table}");
    }
    Ok(())
}
