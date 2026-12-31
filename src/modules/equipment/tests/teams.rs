//! A maintenance team, a request that lands on it, a part taken off the shelf,
//! and an instrument assigned to an employee (spec 178, C37).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_equipment::actions;
use xlarge_module_equipment::faults;
use xlarge_module_equipment::model::{
    Assign, At, Moving, NewEquipment, NewFault, NewMember, NewPlan, NewRequest, NewTeam, UsePart,
};
use xlarge_module_equipment::teams;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<(Handle, String)> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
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
    xlarge_module_equipment::migrate(&handle).await?;
    xlarge_module_equipment::seed(&handle).await?;
    let user = identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok((handle, user.id))
}

async fn on_hand(handle: &Handle, product: &str) -> Result<Decimal> {
    let levels = xlarge_module_stock::published::plan_levels(handle, Some(product)).await?;
    Ok(levels
        .into_iter()
        .next()
        .map(|level| level.on_hand)
        .unwrap_or(Decimal::ZERO))
}

fn refused<T>(outcome: Result<T>) -> AppError {
    match outcome {
        Ok(_) => panic!("it went through"),
        Err(err) => err,
    }
}

#[tokio::test]
async fn a_request_lands_on_its_team_and_a_part_leaves_the_shelf() -> Result<()> {
    let (handle, user) = ready().await?;
    let employee = xlarge_module_employees::actions::create(
        &handle,
        &user,
        serde_json::from_value(json!({ "name": "Ada" })).expect("a card"),
    )
    .await?;
    assert_eq!(
        refused(teams::create_team(&handle, NewTeam { name: "  ".into() }).await).code,
        "field.required"
    );
    let team_a = teams::create_team(
        &handle,
        NewTeam {
            name: "Line A".into(),
        },
    )
    .await?;
    let team_b = teams::create_team(
        &handle,
        NewTeam {
            name: "Line B".into(),
        },
    )
    .await?;
    let member = teams::add_member(
        &handle,
        NewMember {
            team: team_a.id.clone(),
            employee: employee.id.clone(),
        },
    )
    .await?;
    let again = teams::add_member(
        &handle,
        NewMember {
            team: team_a.id.clone(),
            employee: employee.id.clone(),
        },
    )
    .await?;
    assert_eq!(again.id, member.id);

    let product = xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(json!({
            "sku": "FILTER", "name": "Filter", "unit": "PCS"
        }))
        .expect("a product"),
    )
    .await?;
    xlarge_module_stock::published::receive(
        &handle,
        &user,
        xlarge_module_stock::published::Receiving {
            sku: "FILTER".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d("2"),
            unit: None,
            value: d("20"),
            reference: "M-1".into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await?;
    assert_eq!(on_hand(&handle, &product.id).await?, d("2"));

    let instrument = actions::create(
        &handle,
        NewEquipment {
            code: "BAL-1".into(),
            name: "Balance".into(),
            category: None,
            serial_no: None,
            location: None,
            parent: None,
            team: Some(team_a.id.clone()),
            meter_unit: None,
        },
    )
    .await?;
    assert_eq!(instrument.team.as_deref(), Some(team_a.id.as_str()));
    assert_eq!(
        refused(
            teams::assign(
                &handle,
                Assign {
                    id: instrument.id.clone(),
                    version: instrument.version,
                    employee: Some("nobody".into()),
                },
            )
            .await
        )
        .code,
        "equipment.no_such_employee"
    );
    let still = actions::get(&handle, &instrument.id).await?;
    assert_eq!(still.version, instrument.version);
    assert!(still.holder.is_none());
    let assigned = teams::assign(
        &handle,
        Assign {
            id: instrument.id.clone(),
            version: instrument.version,
            employee: Some(employee.id.clone()),
        },
    )
    .await?;
    assert_eq!(assigned.holder.as_deref(), Some(employee.id.as_str()));
    assert_eq!(assigned.version, instrument.version + 1);

    let landed = actions::create_request(
        &handle,
        NewRequest {
            equipment: "BAL-1".into(),
            title: "Look at it".into(),
            description: None,
            kind: None,
            priority: None,
            assignee: None,
            team: None,
        },
    )
    .await?;
    assert_eq!(landed.team.as_deref(), Some(team_a.id.as_str()));
    let named = actions::create_request(
        &handle,
        NewRequest {
            equipment: "BAL-1".into(),
            title: "The other team".into(),
            description: None,
            kind: None,
            priority: None,
            assignee: None,
            team: Some(team_b.id.clone()),
        },
    )
    .await?;
    assert_eq!(named.team.as_deref(), Some(team_b.id.as_str()));

    let part_of = |version| UsePart {
        id: landed.id.clone(),
        version,
        product: "FILTER".into(),
        qty: d("1"),
        lot: None,
        shelf: Some("STOCK".into()),
    };
    assert_eq!(
        refused(
            teams::use_part(&handle, &user, "2026-10-13", false, part_of(landed.version)).await
        )
        .code,
        "equipment.no_stock"
    );
    assert_eq!(on_hand(&handle, &product.id).await?, d("2"));
    let mut bad_qty = part_of(landed.version);
    bad_qty.qty = d("0");
    assert_eq!(
        refused(teams::use_part(&handle, &user, "2026-10-13", true, bad_qty).await).code,
        "equipment.bad_qty"
    );
    assert_eq!(on_hand(&handle, &product.id).await?, d("2"));
    let taken = xlarge_platform::db::reply_lost(
        |body| body.contains("CREATE type::record('maintenance_part'"),
        teams::use_part(&handle, &user, "2026-10-13", true, part_of(landed.version)),
    )
    .await?;
    assert_eq!(taken.sku, "FILTER");
    assert_eq!(taken.qty, d("1"));
    assert_eq!(taken.request, landed.id);
    assert_eq!(on_hand(&handle, &product.id).await?, d("1"));

    let stopped = xlarge_platform::db::stopped_after(
        |body| body.contains("CREATE type::record('stock_move'"),
        teams::use_part(&handle, &user, "2026-10-13", true, part_of(landed.version)),
    )
    .await;
    assert!(stopped.is_none());
    let mut rows = handle
        .conn()
        .query(
            "SELECT VALUE sku FROM maintenance_part
             WHERE request = type::record('maintenance_request', $id) AND qty = 1dec",
        )
        .bind(("id", landed.id.clone()))
        .await
        .map_err(AppError::from)?;
    let taken: Vec<String> = rows.take(0).map_err(AppError::from)?;
    assert_eq!(taken, ["FILTER", "FILTER"]);
    assert_eq!(on_hand(&handle, &product.id).await?, Decimal::ZERO);
    let after_part = actions::request(&handle, &landed.id).await?;
    assert_eq!(after_part.version, landed.version);
    assert!(after_part.cost.is_none());

    let cancelled = actions::move_request(
        &handle,
        Moving {
            id: landed.id.clone(),
            state: Some("cancelled".into()),
            stage: None,
            cost: None,
        },
        "2026-10-13",
    )
    .await?;
    assert_eq!(cancelled.state, "cancelled");
    assert_eq!(
        refused(
            teams::use_part(
                &handle,
                &user,
                "2026-10-13",
                true,
                part_of(cancelled.version)
            )
            .await
        )
        .code,
        "equipment.request_closed"
    );
    assert_eq!(on_hand(&handle, &product.id).await?, Decimal::ZERO);

    let plan = actions::create_plan(
        &handle,
        NewPlan {
            equipment: "BAL-1".into(),
            title: "Every month".into(),
            interval_days: 30,
            next_due_on: "2026-10-13".into(),
            interval_meter: None,
        },
    )
    .await?;
    assert!(actions::raise_one(&handle, &plan.id, "2026-10-13").await?);
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM maintenance_request
             WHERE plan = type::record('maintenance_plan', $plan) ORDER BY id LIMIT 1",
        )
        .bind(("plan", plan.id.clone()))
        .await
        .map_err(AppError::from)?;
    let raised_id: Option<String> = response.take(0).map_err(AppError::from)?;
    let raised = actions::request(&handle, &raised_id.expect("the plan's request")).await?;
    assert_eq!(raised.team.as_deref(), Some(team_a.id.as_str()));

    let fault = faults::report(
        &handle,
        &user,
        NewFault {
            title: "It wobbles".into(),
            description: None,
            location: None,
            equipment: Some("BAL-1".into()),
            severity: None,
            stops_use: None,
        },
    )
    .await?;
    let opened = faults::open_request(
        &handle,
        At {
            id: fault.id,
            version: fault.version,
        },
    )
    .await?;
    let from_fault = actions::request(
        &handle,
        opened.request.as_deref().expect("the fault's request"),
    )
    .await?;
    assert_eq!(from_fault.team.as_deref(), Some(team_a.id.as_str()));
    Ok(())
}
