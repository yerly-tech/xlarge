//! Operation dependencies and a centre's day (gap list C, task 24). A full
//! centre gives the operation to its alternative. Starting waits for the
//! operation it names. The day's minutes come from the centre's calendar.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_attendance::calendar::{self, Saving, SpanIn};
use xlarge_module_manufacturing::making;
use xlarge_module_manufacturing::model::{At, OnStep};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn world(with_attendance: bool) -> Result<(Handle, Ctx, String)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_manufacturing::migrate(&handle).await?;
    if with_attendance {
        xlarge_platform::entitlement::grant(&db, "acme", "attendance", None, None).await?;
        xlarge_module_attendance::migrate(&handle).await?;
    }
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
    xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(json!({ "sku": "BOX", "name": "Box", "unit": "PCS" }))
            .expect("fixture json"),
    )
    .await?;
    xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(json!({ "sku": "CARD", "name": "Card", "unit": "PCS" }))
            .expect("fixture json"),
    )
    .await?;
    making::add_centre(
        &handle,
        serde_json::from_value(json!({
            "code": "PRESS", "name": "Press", "rate": "100", "minutesADay": 60
        }))
        .expect("fixture json"),
    )
    .await?;
    making::add_centre(
        &handle,
        serde_json::from_value(json!({
            "code": "SPARE", "name": "Spare", "rate": "80", "minutesADay": 480
        }))
        .expect("fixture json"),
    )
    .await?;
    let bill = making::add_bill(
        &handle,
        serde_json::from_value(json!({ "product": "BOX", "name": "Box", "yields": "1" }))
            .expect("fixture json"),
    )
    .await?;
    let bill = making::add_part(
        &handle,
        serde_json::from_value(json!({
            "id": bill.id, "version": bill.version, "product": "CARD", "qty": "1"
        }))
        .expect("fixture json"),
    )
    .await?;
    let bill = making::add_step(
        &handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version, "name": "Cut",
            "centre": "PRESS", "minutes": "120", "alternative": "SPARE"
        }))
        .expect("fixture json"),
    )
    .await?;
    let bill = making::add_step(
        &handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version, "name": "Pack",
            "centre": "PRESS", "minutes": "10", "dependsOn": "Cut"
        }))
        .expect("fixture json"),
    )
    .await?;
    // A step with nothing to wait for, so the order can be in progress
    // while Cut is still planned and can be skipped.
    let bill = making::add_step(
        &handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version, "name": "Hold",
            "centre": "PRESS", "minutes": "0"
        }))
        .expect("fixture json"),
    )
    .await?;
    Ok((handle, ctx, bill.row.id))
}

fn at(id: &str, version: i64) -> At {
    At {
        id: id.to_string(),
        version,
    }
}

fn step(id: &str, version: i64, position: i64) -> OnStep {
    OnStep {
        id: id.to_string(),
        version,
        position,
        minutes: None,
    }
}

#[tokio::test]
async fn a_full_centre_gives_the_operation_away_and_a_start_waits() -> Result<()> {
    let (handle, ctx, bill) = world(false).await?;
    let order = making::make(
        &ctx,
        serde_json::from_value(json!({
            "bill": bill, "qty": "1", "plannedOn": "2026-10-13"
        }))
        .unwrap(),
    )
    .await?;
    let order = making::confirm(&ctx, at(&order.id, order.version)).await?;
    assert_eq!(order.copied_steps[0].name, "Cut");
    assert_eq!(order.copied_steps[0].centre, "SPARE");
    assert_eq!(order.copied_steps[0].centre_name, "Spare");
    assert_eq!(order.copied_steps[0].rate, d("80"));
    assert_eq!(order.copied_steps[0].alternative.as_deref(), Some("SPARE"));
    assert_eq!(order.copied_steps[1].centre, "PRESS");
    assert_eq!(order.copied_steps[1].depends_on.as_deref(), Some("Cut"));

    use super::rules::{ORDER, controls, screen_row};
    controls(
        ORDER,
        &screen_row(&ctx, ORDER, &order.id).await?,
        &[("start_step", json!([1, 3]))],
    );
    let waited = making::on_step(&ctx, step(&order.id, order.version, 2), "started").await;
    assert_eq!(
        waited.expect_err("pack waits for cut").code,
        "manufacturing.step_waits"
    );
    let holding = making::on_step(&ctx, step(&order.id, order.version, 3), "started").await?;
    let skipped = making::on_step(
        &ctx,
        step(&holding.row.id, holding.row.version, 1),
        "skipped",
    )
    .await?;
    controls(
        ORDER,
        &screen_row(&ctx, ORDER, &order.id).await?,
        &[("start_step", json!([2]))],
    );
    let started = making::on_step(
        &ctx,
        step(&skipped.row.id, skipped.row.version, 2),
        "started",
    )
    .await?;
    assert_eq!(started.row.copied_steps[1].state, "started");
    let _ = handle;
    Ok(())
}

#[tokio::test]
async fn the_day_comes_from_the_centres_calendar() -> Result<()> {
    let (handle, ctx, bill) = world(true).await?;
    let press = making::centres(
        &handle,
        xlarge_platform::page::Page {
            cursor: None,
            limit: Some(20),
            query: None,
        },
    )
    .await?
    .rows
    .into_iter()
    .find(|centre| centre.code == "PRESS")
    .expect("the press");
    calendar::save(
        &ctx,
        Saving {
            name: "Press week".into(),
            tz: Some("Europe/Istanbul".into()),
            flexible: Some(false),
            hours_per_day: None,
            lunch_from: Some("12:00".into()),
            lunch_to: Some("13:00".into()),
            person: None,
            centre: Some(press.id),
            spans: (1..=5)
                .map(|weekday| SpanIn {
                    weekday,
                    hour_from: "08:00".into(),
                    hour_to: "17:00".into(),
                })
                .collect(),
        },
    )
    .await?;
    let order = making::make(
        &ctx,
        serde_json::from_value(json!({
            "bill": bill, "qty": "1", "plannedOn": "2026-10-13"
        }))
        .unwrap(),
    )
    .await?;
    let order = making::confirm(&ctx, at(&order.id, order.version)).await?;
    // Tuesday is an eight-hour day on the calendar, so 120 minutes stay.
    assert_eq!(order.copied_steps[0].centre, "PRESS");
    let load = making::load(&ctx).await?;
    let press_day = load
        .iter()
        .find(|row| row.centre == "PRESS" && row.day == "2026-10-13")
        .expect("the press that day");
    assert_eq!(press_day.capacity, Some(8 * 60));
    Ok(())
}
