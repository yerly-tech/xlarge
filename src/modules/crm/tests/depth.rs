//! Assignment rules, monthly recurring revenue and the won/lost report
//! (spec 178, A36).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_crm::deals;
use xlarge_module_crm::depth::{self, Assign, NewRule, NewTeam, Outcome, RecurringDraft};
use xlarge_module_crm::model::{At, Losing, NewDeal, Winning};
use xlarge_module_crm::pipeline;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    seller: Ctx,
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

fn money(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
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

async fn ready() -> Result<World> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: None,
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_crm::migrate(&handle).await?;
    xlarge_module_crm::seed(&handle).await?;
    let _owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    let seller = person(&db, "acme", "seller@example.com", Role::Operator).await?;
    Ok(World { handle, seller })
}

fn assign(id: &str, version: i64, region: Option<&str>) -> Assign {
    Assign {
        id: id.into(),
        version,
        region: region.map(str::to_string),
    }
}

async fn lead(ctx: &Ctx, title: &str, worth: &str) -> Result<xlarge_module_crm::model::LeadRow> {
    pipeline::create(
        ctx,
        serde_json::from_value(json!({ "title": title, "worth": worth })).expect("a lead"),
    )
    .await
}

fn opening(title: &str, partner: &str, amount: &str) -> NewDeal {
    NewDeal {
        title: title.into(),
        partner: partner.into(),
        amount: Some(money(amount)),
        pipeline: None,
        salesperson: None,
        contact: None,
        email: None,
        phone: None,
        note: None,
    }
}

fn row<'a>(rows: &'a [Outcome], kind: &str, won: bool) -> &'a Outcome {
    rows.iter()
        .find(|row| row.kind == kind && if won { row.won > 0 } else { row.lost > 0 })
        .unwrap_or_else(|| panic!("no {kind} row"))
}

#[tokio::test]
async fn a_region_rule_walks_the_team_and_the_first_rule_wins() -> Result<()> {
    let world = ready().await?;
    let blank = depth::save_team(
        &world.handle,
        NewTeam {
            name: "  ".into(),
            members: vec!["seller@example.com".into()],
        },
    )
    .await
    .expect_err("no name");
    assert_eq!(code(&blank), "crm.team_name");
    let twice = depth::save_team(
        &world.handle,
        NewTeam {
            name: "East".into(),
            members: vec!["seller@example.com".into(), "seller@example.com".into()],
        },
    )
    .await
    .expect_err("one person twice");
    assert_eq!(code(&twice), "crm.team_member");

    let waiting = lead(&world.seller, "Waiting", "0").await?;
    let none = depth::assign_lead(
        &world.seller,
        assign(&waiting.id, waiting.version, Some("TR")),
    )
    .await
    .expect_err("no rule yet");
    assert_eq!(code(&none), "crm.no_assign_rule");
    assert_eq!(
        pipeline::lead(&world.seller, &waiting.id)
            .await?
            .row
            .salesperson
            .as_deref(),
        Some("seller@example.com")
    );

    let east = depth::save_team(
        &world.handle,
        NewTeam {
            name: "East".into(),
            members: vec!["seller@example.com".into(), "owner@example.com".into()],
        },
    )
    .await?;
    assert_eq!(
        east.members,
        vec![
            "seller@example.com".to_string(),
            "owner@example.com".to_string()
        ]
    );
    let west = depth::save_team(
        &world.handle,
        NewTeam {
            name: "West".into(),
            members: vec!["owner@example.com".into()],
        },
    )
    .await?;
    depth::save_rule(
        &world.handle,
        NewRule {
            sequence: 20,
            region: None,
            team: west.id.clone(),
        },
    )
    .await?;
    depth::save_rule(
        &world.handle,
        NewRule {
            sequence: 10,
            region: Some("TR".into()),
            team: east.id,
        },
    )
    .await?;

    let stale = depth::assign_lead(&world.seller, assign(&waiting.id, 0, Some("TR")))
        .await
        .expect_err("an old version");
    assert_eq!(code(&stale), "crm.stale");

    let first = depth::assign_lead(
        &world.seller,
        assign(&waiting.id, waiting.version, Some("tr")),
    )
    .await?;
    assert_eq!(first.row.salesperson.as_deref(), Some("seller@example.com"));

    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let opened = deals::open_deal(&world.seller, opening("A visit", &customer, "10.00")).await?;
    let deal = depth::assign_deal(
        &world.seller,
        assign(&opened.id, opened.version, Some("TR")),
    )
    .await?;
    assert_eq!(deal.row.salesperson.as_deref(), Some("owner@example.com"));

    let third = lead(&world.seller, "Third", "0").await?;
    let third =
        depth::assign_lead(&world.seller, assign(&third.id, third.version, Some("TR"))).await?;
    assert_eq!(third.row.salesperson.as_deref(), Some("seller@example.com"));

    let other = lead(&world.seller, "Other region", "0").await?;
    let other =
        depth::assign_lead(&world.seller, assign(&other.id, other.version, Some("DE"))).await?;
    assert_eq!(other.row.salesperson.as_deref(), Some("owner@example.com"));

    let again = lead(&world.seller, "Back to the east turn", "0").await?;
    let again =
        depth::assign_lead(&world.seller, assign(&again.id, again.version, Some("TR"))).await?;
    assert_eq!(again.row.salesperson.as_deref(), Some("owner@example.com"));
    Ok(())
}

#[tokio::test]
async fn won_recurring_deals_sum_to_mrr_and_outcomes_group_by_stage_and_reason() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let reason = pipeline::reasons(&world.handle).await?[0].id.clone();

    let kept = deals::open_deal(&world.seller, opening("Kept", &customer, "100.00")).await?;
    let negative = depth::set_recurring(
        &world.seller,
        RecurringDraft {
            id: kept.id.clone(),
            version: kept.version,
            monthly: Some(money("-1")),
        },
    )
    .await
    .expect_err("below zero");
    assert_eq!(code(&negative), "crm.bad_mrr");
    let kept = depth::set_recurring(
        &world.seller,
        RecurringDraft {
            id: kept.id.clone(),
            version: kept.version,
            monthly: Some(money("30.00")),
        },
    )
    .await?;
    assert_eq!(kept.monthly_kurus, Some(3000));
    let kept = deals::win_deal(
        &world.seller,
        At {
            id: kept.id.clone(),
            version: kept.version,
        },
    )
    .await?;

    let paused = deals::open_deal(&world.seller, opening("Paused", &customer, "40.00")).await?;
    let paused = depth::set_recurring(
        &world.seller,
        RecurringDraft {
            id: paused.id.clone(),
            version: paused.version,
            monthly: Some(money("25.50")),
        },
    )
    .await?;
    assert_eq!(paused.monthly_kurus, Some(2550));
    let paused = deals::win_deal(
        &world.seller,
        At {
            id: paused.id,
            version: paused.version,
        },
    )
    .await?;
    assert_eq!(depth::mrr(&world.seller).await?.monthly_kurus, 5550);
    deals::reopen_deal(
        &world.seller,
        At {
            id: paused.id,
            version: paused.version,
        },
    )
    .await?;
    assert_eq!(depth::mrr(&world.seller).await?.monthly_kurus, 3000);

    let lost = deals::open_deal(&world.seller, opening("Lost", &customer, "10.00")).await?;
    let lost = depth::set_recurring(
        &world.seller,
        RecurringDraft {
            id: lost.id.clone(),
            version: lost.version,
            monthly: Some(money("9.00")),
        },
    )
    .await?;
    deals::lose_deal(
        &world.seller,
        Losing {
            id: lost.id,
            version: lost.version,
            reason: Some(reason.clone()),
            note: None,
        },
    )
    .await?;
    assert_eq!(depth::mrr(&world.seller).await?.monthly_kurus, 3000);

    let won_lead = lead(&world.seller, "Won lead", "80.00").await?;
    pipeline::win(
        &world.seller,
        Winning {
            id: won_lead.id,
            version: won_lead.version,
            pipeline: None,
        },
    )
    .await?;
    let lost_lead = lead(&world.seller, "Lost lead", "20.00").await?;
    pipeline::lose(
        &world.seller,
        Losing {
            id: lost_lead.id,
            version: lost_lead.version,
            reason: Some(reason.clone()),
            note: None,
        },
    )
    .await?;

    let day = kept.decided_on.clone().expect("the day it was won");
    let rows = depth::outcomes(&world.seller, &day, &day).await?;
    let deal_won = row(&rows, "deal", true);
    assert_eq!(deal_won.won, 1);
    assert_eq!(deal_won.lost, 0);
    assert_eq!(deal_won.won_kurus, 10000);
    assert_eq!(deal_won.reason, None);
    assert_eq!(deal_won.stage, kept.stage);
    let deal_lost = row(&rows, "deal", false);
    assert_eq!(deal_lost.lost, 1);
    assert_eq!(deal_lost.lost_kurus, 1000);
    assert_eq!(deal_lost.reason.as_deref(), Some(reason.as_str()));
    assert_eq!(row(&rows, "lead", true).won_kurus, 8000);
    assert_eq!(row(&rows, "lead", false).lost_kurus, 2000);
    assert!(rows.windows(2).all(|pair| pair[0].kind <= pair[1].kind));

    let quiet = depth::outcomes(&world.seller, "2020-01-01", "2020-01-02").await?;
    assert!(quiet.is_empty());
    let backwards = depth::outcomes(&world.seller, "2026-12-01", "2026-01-01")
        .await
        .expect_err("the end is first");
    assert_eq!(code(&backwards), "crm.outcome_range");
    let bad = depth::outcomes(&world.seller, "yesterday", &day)
        .await
        .expect_err("not a day");
    assert_eq!(code(&bad), "crm.bad_day");
    Ok(())
}
