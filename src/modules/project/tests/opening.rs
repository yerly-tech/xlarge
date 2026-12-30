//! A service line of a sales order opens a project and a task when the order
//! is confirmed (spec 178, A38). The hours on that project are not billed here.

use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_module_sales::published::{DraftLine, DraftOrder};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
    registry: Registry,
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
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    xlarge_module_project::migrate(&handle).await?;
    xlarge_module_project::extend(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "sales", None, None).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "project", None, None).await?;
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
    let partner = serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
        .expect("a partner");
    let customer = xlarge_module_partners::actions::create(&handle, partner)
        .await?
        .id;
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit', kind = 'service',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE product:box SET sku = 'BOX', name = 'A box', kind = 'stocked',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];",
        )
        .await?
        .check()?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_sales::actions::definitions())?;
    registry.add(xlarge_module_project::actions::definitions())?;
    // The hours hook on a thrown-away invoice names that action, so the
    // action has to be in the registry even though this test never calls it.
    registry.add(xlarge_module_invoice::actions::definitions())?;
    registry.add_hooks(xlarge_module_project::hooks::definitions())?;
    Ok(World {
        handle,
        ctx,
        registry,
        customer,
    })
}

impl World {
    async fn order_with(
        &self,
        lines: Vec<DraftLine>,
    ) -> Result<xlarge_module_sales::orders::Order> {
        let id = xlarge_module_sales::published::draft_order(
            &self.ctx,
            DraftOrder {
                partner: self.customer.clone(),
                note: None,
                lines,
            },
        )
        .await?;
        xlarge_module_sales::orders::get(&self.ctx, &id).await
    }

    async fn call(&self, action: &str, input: Value) -> Result<Value> {
        self.registry.call(&self.ctx, action, input).await
    }
}

async fn rows(world: &World, query: &str, line: &str) -> Result<Vec<Value>> {
    let mut response = world
        .handle
        .conn()
        .query(query)
        .bind(("line", line.to_string()))
        .await?;
    Ok(response.take(0)?)
}

#[tokio::test]
async fn a_service_line_opens_a_project_and_a_task_when_the_order_is_confirmed() -> Result<()> {
    let world = ready().await?;
    let long = format!("Install {}", "x".repeat(210));
    assert!(long.chars().count() > 200);
    let order = world
        .order_with(vec![line("VISIT", &long), line("BOX", "A boxed part")])
        .await?;
    let service = order
        .lines
        .iter()
        .find(|line| line.row.description.starts_with("Install"))
        .expect("the service line");
    let stocked = order
        .lines
        .iter()
        .find(|line| line.row.description == "A boxed part")
        .expect("the stocked line");

    let refused = world
        .call("project.arm_sale_line", json!({ "line": stocked.row.id }))
        .await
        .expect_err("a stocked line opens nothing");
    assert_eq!(refused.code, "project.line_not_a_service");
    let missing = world
        .call("project.arm_sale_line", json!({ "line": "missing" }))
        .await
        .expect_err("no such line");
    assert_eq!(missing.code, "project.no_such_line");

    let armed = world
        .call("project.arm_sale_line", json!({ "line": service.row.id }))
        .await?;
    assert_eq!(armed["line"], service.row.id);
    assert!(armed["project"].is_null(), "not opened before confirmation");
    let again = world
        .call("project.arm_sale_line", json!({ "line": service.row.id }))
        .await?;
    assert_eq!(again["id"], armed["id"]);
    assert_eq!(
        again["version"], armed["version"],
        "marking it again changes nothing"
    );

    let confirmed = world
        .call(
            "sales.confirm_order",
            json!({ "id": order.row.id, "version": order.row.version }),
        )
        .await?;
    assert_eq!(confirmed["state"], "confirmed");
    xlarge_module_project::work::open_armed(&world.ctx, &order.row.id).await?;

    let opened = rows(
        &world,
        "SELECT record::id(id) AS id, name, sale_line AS saleLine,
                record::id(partner) AS partner, record::id(service) AS service,
                manager.email AS manager
         FROM project WHERE sale_line = $line",
        &service.row.id,
    )
    .await?;
    assert_eq!(opened.len(), 1, "one project for the line: {opened:?}");
    let opened = &opened[0];
    let name = opened["name"].as_str().expect("a name");
    assert_eq!(name.chars().count(), 200, "the name fits the project");
    assert!(name.starts_with("Install "));
    assert_eq!(opened["partner"].as_str(), Some(world.customer.as_str()));
    assert_eq!(opened["service"].as_str(), Some("visit"));
    assert_eq!(opened["manager"].as_str(), Some("owner@example.com"));
    assert_eq!(opened["saleLine"].as_str(), Some(service.row.id.as_str()));

    let tasks = rows(
        &world,
        "SELECT record::id(id) AS id, name, sale_line AS saleLine,
                record::id(project) AS project
         FROM project_task WHERE sale_line = $line",
        &service.row.id,
    )
    .await?;
    assert_eq!(tasks.len(), 1, "one task for the line: {tasks:?}");
    assert_eq!(tasks[0]["name"], opened["name"]);
    assert_eq!(tasks[0]["project"], opened["id"]);
    assert_eq!(tasks[0]["saleLine"].as_str(), Some(service.row.id.as_str()));

    let link = rows(
        &world,
        "SELECT project_opens, project_id, project_task
         FROM type::record('sales_order_line', $line)",
        &service.row.id,
    )
    .await?;
    assert_eq!(link.len(), 1, "{link:?}");
    assert_eq!(link[0]["project_opens"], true);
    assert_eq!(link[0]["project_id"], opened["id"]);
    assert_eq!(link[0]["project_task"], tasks[0]["id"]);

    let stocked_link = rows(
        &world,
        "SELECT project_opens, project_id FROM type::record('sales_order_line', $line)",
        &stocked.row.id,
    )
    .await?;
    assert_eq!(stocked_link[0]["project_opens"], false);
    assert!(stocked_link[0]["project_id"].is_null());

    let changed = world
        .handle
        .conn()
        .query("UPDATE type::record('sales_order_line', $id) SET qty = 9dec, version = version + 1")
        .bind(("id", service.row.id.clone()))
        .await?
        .check();
    let refused = changed.expect_err("a confirmed line's quantity stays");
    assert!(
        refused.to_string().contains("sales.order_not_draft"),
        "{refused}"
    );

    let plain = world
        .order_with(vec![line("VISIT", "A visit with no project")])
        .await?;
    let plain_line = plain.lines[0].row.id.clone();
    world
        .call(
            "sales.confirm_order",
            json!({ "id": plain.row.id, "version": plain.row.version }),
        )
        .await?;
    let none = rows(
        &world,
        "SELECT id FROM project WHERE sale_line = $line",
        &plain_line,
    )
    .await?;
    assert!(none.is_empty(), "an unmarked line opens nothing: {none:?}");
    let late = world
        .call("project.arm_sale_line", json!({ "line": plain_line }))
        .await
        .expect_err("the order is confirmed");
    assert_eq!(late.code, "project.order_not_draft");

    let mut response = world
        .handle
        .conn()
        .query("RETURN count(SELECT id FROM project)")
        .await?;
    let projects: Option<i64> = response.take(0)?;
    assert_eq!(projects, Some(1), "only the marked line opened a project");
    Ok(())
}

/// The arm update is the claim. When it matches nothing, the project and the
/// sales-line link are not kept: a second opening that lost the race leaves
/// the line as the winner wrote it.
#[tokio::test]
async fn an_arm_taken_while_opening_keeps_neither_project_nor_link() -> Result<()> {
    let world = ready().await?;
    let order = world
        .order_with(vec![line("VISIT", "Install the meter")])
        .await?;
    let service = order.lines[0].row.id.clone();
    world
        .call("project.arm_sale_line", json!({ "line": service }))
        .await?;
    // Creating the project marks the arm taken first, which is what the other
    // opening's commit does between the read and this update.
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE arm_taken_during_open ON TABLE project
             WHEN $event = 'CREATE' AND $after.sale_line != NONE THEN {
                 UPDATE project_sale_line SET project = 'taken', version = version + 1
                 WHERE line = $after.sale_line AND project = NONE;
             };",
        )
        .await?
        .check()?;
    let opened = xlarge_module_project::work::open_armed(&world.ctx, &order.row.id).await;
    let err = opened.expect_err("the arm was already taken");
    assert_eq!(err.code, "project.stale");
    let projects = rows(
        &world,
        "SELECT id FROM project WHERE sale_line = $line",
        &service,
    )
    .await?;
    assert!(
        projects.is_empty(),
        "the project was not kept: {projects:?}"
    );
    let link = rows(
        &world,
        "SELECT project_id, project_task FROM type::record('sales_order_line', $line)",
        &service,
    )
    .await?;
    assert_eq!(link.len(), 1, "{link:?}");
    assert!(link[0]["project_id"].is_null(), "{link:?}");
    assert!(link[0]["project_task"].is_null(), "{link:?}");
    Ok(())
}

#[tokio::test]
async fn sales_must_be_on_to_arm_another_service_line() -> Result<()> {
    let world = ready().await?;
    let order = world
        .order_with(vec![line("VISIT", "Install"), line("VISIT", "Inspect")])
        .await?;
    xlarge_module_project::work::arm(&world.ctx, &order.lines[0].row.id).await?;
    xlarge_platform::entitlement::revoke(world.ctx.db(), "acme", "sales").await?;
    let off = Ctx::system(world.ctx.db(), world.ctx.files(), "acme").await?;
    let error = xlarge_module_project::work::arm(&off, &order.lines[1].row.id)
        .await
        .unwrap_err();
    assert_eq!(error.code, "project.no_sales");
    Ok(())
}
