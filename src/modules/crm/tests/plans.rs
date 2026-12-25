//! The forecast, activity plans, recurring plans and duplicate suggestions
//! (spec 196), tried against a workspace.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_crm::deals;
use xlarge_module_crm::depth::{self, NewTeam};
use xlarge_module_crm::duplicates::{self, PartnerBook, Suggestion};
use xlarge_module_crm::forecast;
use xlarge_module_crm::model::{At, NewDeal, Winning};
use xlarge_module_crm::pipeline;
use xlarge_module_crm::plans::{self, Apply, NewPlan, NewRecurringPlan, NewStep, RecurringDraft};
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

async fn lead(
    ctx: &Ctx,
    title: &str,
    worth: &str,
    likelihood: i64,
    closes_on: &str,
    company: Option<&str>,
) -> Result<xlarge_module_crm::model::LeadRow> {
    let mut sent = json!({
        "title": title,
        "worth": worth,
        "likelihood": likelihood,
        "closesOn": closes_on,
        "salesperson": "seller@example.com",
    });
    if let Some(company) = company {
        sent["company"] = json!(company);
    }
    pipeline::create(ctx, serde_json::from_value(sent).expect("a lead")).await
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

#[tokio::test]
async fn a_forecast_groups_expected_revenue_by_month_person_and_team() -> Result<()> {
    let world = ready().await?;
    let east = depth::save_team(
        &world.handle,
        NewTeam {
            name: "East".into(),
            members: vec!["seller@example.com".into()],
        },
    )
    .await?;
    assert_eq!(east.name, "East");

    lead(
        &world.seller,
        "November",
        "100.00",
        50,
        "2026-11-20",
        Some("Delta Labs"),
    )
    .await?;
    lead(&world.seller, "December", "40.00", 25, "2026-12-01", None).await?;
    // A won lead is not pipeline; a lead with no expected close is not in a month.
    let won = lead(&world.seller, "Won", "999.00", 100, "2026-11-01", None).await?;
    pipeline::win(
        &world.seller,
        Winning {
            id: won.id,
            version: won.version,
            pipeline: None,
        },
    )
    .await?;
    pipeline::create(
        &world.seller,
        serde_json::from_value(json!({ "title": "No close" })).expect("a lead"),
    )
    .await?;

    let shown = forecast::forecast(&world.seller).await?;
    assert_eq!(shown.leads, 2);
    assert_eq!(shown.worth_kurus, 14000);
    assert_eq!(shown.weighted_kurus, 5000 + 1000);
    assert_eq!(shown.rows.len(), 2);
    let november = shown
        .rows
        .iter()
        .find(|row| row.month == "2026-11")
        .expect("November");
    assert_eq!(november.salesperson.as_deref(), Some("seller@example.com"));
    assert_eq!(november.team.as_deref(), Some("East"));
    assert_eq!(november.leads, 1);
    assert_eq!(november.worth_kurus, 10000);
    assert_eq!(november.weighted_kurus, 5000);
    let december = shown
        .rows
        .iter()
        .find(|row| row.month == "2026-12")
        .expect("December");
    assert_eq!(december.team.as_deref(), Some("East"));
    assert_eq!(december.weighted_kurus, 1000);
    Ok(())
}

/// Each lead is converted to whole kurus and weighted half up before the
/// database sums it. Pipeline and forecast therefore return the same figure.
#[tokio::test]
async fn pipeline_and_forecast_sum_the_same_per_lead_weighted_values() -> Result<()> {
    let world = ready().await?;
    lead(&world.seller, "Half", "0.01", 50, "2026-11-20", None).await?;
    lead(&world.seller, "Other half", "0.02", 25, "2026-12-01", None).await?;

    let pipeline = pipeline::pipeline(&world.seller).await?;
    assert_eq!(
        (pipeline.worth, pipeline.weighted),
        (money("0.03"), money("0.02"))
    );
    assert_eq!(
        pipeline
            .stages
            .iter()
            .map(|stage| stage.weighted)
            .sum::<Decimal>(),
        pipeline.weighted,
        "grouping does not change the sum"
    );
    let forecast = forecast::forecast(&world.seller).await?;
    assert_eq!((forecast.worth_kurus, forecast.weighted_kurus), (3, 2));
    assert_eq!(
        forecast
            .rows
            .iter()
            .map(|row| row.weighted_kurus)
            .sum::<i64>(),
        forecast.weighted_kurus,
        "month grouping does not change the sum"
    );
    assert_eq!(
        pipeline.weighted,
        Decimal::from(forecast.weighted_kurus) / Decimal::from(100)
    );
    Ok(())
}

#[tokio::test]
async fn an_activity_plan_writes_every_step_on_a_lead_in_one_step() -> Result<()> {
    let world = ready().await?;
    let plan = plans::add_plan(
        &world.handle,
        NewPlan {
            name: "  Qualification  ".into(),
        },
    )
    .await?;
    assert_eq!(plan.name, "Qualification");
    let twice = plans::add_plan(
        &world.handle,
        NewPlan {
            name: "Qualification".into(),
        },
    )
    .await
    .expect_err("the same name again");
    assert_eq!(code(&twice), "crm.plan_taken");

    plans::add_step(
        &world.handle,
        NewStep {
            plan: plan.id.clone(),
            id: None,
            kind: "call".into(),
            summary: "Call and qualify".into(),
            days_after: Some(0),
            assignee: None,
            person: None,
        },
    )
    .await?;
    plans::add_step(
        &world.handle,
        NewStep {
            plan: plan.id.clone(),
            id: None,
            kind: "meeting".into(),
            summary: "Show the laboratory".into(),
            days_after: Some(3),
            assignee: Some("person".into()),
            person: Some("owner@example.com".into()),
        },
    )
    .await?;
    let blank = plans::add_step(
        &world.handle,
        NewStep {
            plan: plan.id.clone(),
            id: None,
            kind: "call".into(),
            summary: "   ".into(),
            days_after: None,
            assignee: None,
            person: None,
        },
    )
    .await
    .expect_err("no words");
    assert_eq!(code(&blank), "crm.plan_summary");
    let named = plans::add_step(
        &world.handle,
        NewStep {
            plan: plan.id.clone(),
            id: None,
            kind: "todo".into(),
            summary: "Write the offer".into(),
            days_after: None,
            assignee: Some("person".into()),
            person: None,
        },
    )
    .await
    .expect_err("person but nobody named");
    assert_eq!(code(&named), "crm.plan_person");

    let full = plans::plan(&world.handle, &plan.id).await?;
    assert_eq!(full.row.steps, 2);
    assert_eq!(full.steps[0].kind, "call");
    assert_eq!(full.steps[1].days_after, 3);

    let waiting = lead(&world.seller, "A lead", "0", 0, "2026-11-01", None).await?;
    let applied = plans::apply(
        &world.seller,
        Apply {
            plan: plan.id.clone(),
            id: None,
            lead: waiting.id.clone(),
            on: Some("2026-10-13".into()),
        },
    )
    .await?;
    assert_eq!(applied.made, 2);
    let opened = pipeline::lead(&world.seller, &waiting.id).await?;
    assert_eq!(opened.activities.len(), 2);
    assert_eq!(opened.activities[0].kind, "call");
    assert_eq!(opened.activities[0].due_on.as_deref(), Some("2026-10-13"));
    assert_eq!(
        opened.activities[0].person.as_deref(),
        Some("seller@example.com")
    );
    assert_eq!(opened.activities[1].due_on.as_deref(), Some("2026-10-16"));
    assert_eq!(
        opened.activities[1].person.as_deref(),
        Some("owner@example.com")
    );

    let empty = plans::add_plan(
        &world.handle,
        NewPlan {
            name: "Empty".into(),
        },
    )
    .await?;
    let refused = plans::apply(
        &world.seller,
        Apply {
            plan: empty.id,
            id: None,
            lead: waiting.id,
            on: None,
        },
    )
    .await
    .expect_err("nothing to apply");
    assert_eq!(code(&refused), "crm.plan_empty");
    Ok(())
}

#[tokio::test]
async fn a_recurring_plan_turns_its_period_into_monthly_revenue() -> Result<()> {
    let world = ready().await?;
    let sown = plans::recurring_plans(&world.handle).await?;
    let names: Vec<&str> = sown.iter().map(|plan| plan.name.as_str()).collect();
    assert!(names.contains(&"crm.plan.monthly"));
    assert!(names.contains(&"crm.plan.yearly"));
    let yearly = sown
        .iter()
        .find(|plan| plan.name == "crm.plan.yearly")
        .expect("the yearly plan")
        .id
        .clone();
    let added = plans::add_recurring_plan(
        &world.handle,
        NewRecurringPlan {
            name: "Two years".into(),
            months: 24,
        },
    )
    .await?;
    assert_eq!(added.months, 24);
    let bad = plans::add_recurring_plan(
        &world.handle,
        NewRecurringPlan {
            name: "Never".into(),
            months: 5000,
        },
    )
    .await
    .expect_err("too many months");
    assert_eq!(code(&bad), "crm.bad_months");

    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let deal = deals::open_deal(&world.seller, opening("A yearly", &customer, "100.00")).await?;
    let set = plans::set_recurring_plan(
        &world.seller,
        RecurringDraft {
            id: deal.id.clone(),
            version: deal.version,
            plan: Some(yearly.clone()),
            amount: Some(money("1200.00")),
        },
    )
    .await?;
    assert_eq!(set.recurring_kurus, Some(120000));
    assert_eq!(set.monthly_kurus, Some(10000));
    assert_eq!(set.recurring_plan.as_deref(), Some(yearly.as_str()));
    assert_eq!(set.recurring_plan_name.as_deref(), Some("crm.plan.yearly"));
    let won = deals::win_deal(
        &world.seller,
        At {
            id: set.id.clone(),
            version: set.version,
        },
    )
    .await?;
    assert_eq!(depth::mrr(&world.seller).await?.monthly_kurus, 10000);

    // A monthly figure from before the plans stays exactly as it was, and a
    // deal with no plan is not given one by the carry.
    let legacy = deals::open_deal(&world.seller, opening("Legacy", &customer, "10.00")).await?;
    let plain = depth::set_recurring(
        &world.seller,
        depth::RecurringDraft {
            id: legacy.id.clone(),
            version: legacy.version,
            monthly: Some(money("30.00")),
        },
    )
    .await?;
    assert_eq!(plain.monthly_kurus, Some(3000));
    plans::carry(&world.handle).await?;
    assert!(
        plans::recurring_plans(&world.handle)
            .await?
            .iter()
            .any(|plan| plan.name == "crm.plan.monthly")
    );
    let reopened = deals::deal(&world.seller, &legacy.id).await?;
    assert_eq!(reopened.row.recurring_plan, None);
    assert_eq!(reopened.row.monthly_kurus, Some(3000));

    let won = deals::deal(&world.seller, &won.id).await?;
    let cleared = plans::set_recurring_plan(
        &world.seller,
        RecurringDraft {
            id: won.row.id.clone(),
            version: won.row.version,
            plan: None,
            amount: None,
        },
    )
    .await?;
    assert_eq!(cleared.recurring_plan, None);
    assert_eq!(cleared.monthly_kurus, None);
    assert_eq!(depth::mrr(&world.seller).await?.monthly_kurus, 0);
    Ok(())
}

struct Partners;

impl PartnerBook for Partners {
    fn find<'a>(
        &'a self,
        _handle: &'a Handle,
        _email: &'a str,
        _phone: &'a str,
        _company: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<Suggestion>>> + Send + 'a>>
    {
        Box::pin(async move {
            Ok(vec![Suggestion {
                kind: "partner".into(),
                id: "delta".into(),
                name: "Delta Labs".into(),
                same_email: true,
                same_phone: true,
                same_company: true,
            }])
        })
    }
}

static PARTNERS: Partners = Partners;

#[tokio::test]
async fn a_lead_is_offered_the_leads_and_partners_that_share_its_details() -> Result<()> {
    let world = ready().await?;
    duplicates::wire(&PARTNERS);
    let source = lead(
        &world.seller,
        "Delta inquiry",
        "10.00",
        10,
        "2026-11-01",
        Some("Delta Labs"),
    )
    .await?;
    // The same details on two rows, and one that shares nothing.
    pipeline::create(
        &world.seller,
        serde_json::from_value(json!({
            "title": "Delta by e-mail",
            "email": "info@delta.example",
            "company": "Delta Labs",
        }))
        .expect("a lead"),
    )
    .await?;
    pipeline::create(
        &world.seller,
        serde_json::from_value(json!({
            "title": "Another by phone",
            "phone": "0212 555 00 00",
        }))
        .expect("a lead"),
    )
    .await?;
    pipeline::create(
        &world.seller,
        serde_json::from_value(json!({ "title": "Nothing shared" })).expect("a lead"),
    )
    .await?;
    let shown = pipeline::lead(&world.seller, &source.id).await?;
    let set = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": source.id,
            "version": shown.row.version,
            "email": "info@delta.example",
            "phone": "0212 555 00 00",
        }))
        .expect("an update"),
    )
    .await?;
    assert_eq!(set.company.as_deref(), Some("Delta Labs"));

    let customer = xlarge_module_partners::published::new_customer(
        &world.handle,
        "Delta Labs",
        Some("info@delta.example".into()),
        Some("0212 555 00 00".into()),
    )
    .await?;
    assert!(!customer.is_empty());

    let found = duplicates::suggestions(&world.handle, &source.id).await?;
    let via_lead = found
        .iter()
        .find(|row| row.kind == "lead" && row.name == "Delta by e-mail")
        .expect("the lead that shares both");
    assert!(via_lead.same_email && via_lead.same_company);
    assert!(!via_lead.same_phone);
    let via_phone = found
        .iter()
        .find(|row| row.kind == "lead" && row.name == "Another by phone")
        .expect("the lead that shares the phone");
    assert!(via_phone.same_phone);
    let partner = found
        .iter()
        .find(|row| row.kind == "partner")
        .expect("the customer");
    assert!(partner.same_email && partner.same_phone && partner.same_company);
    assert!(found.iter().all(|row| row.name != "Nothing shared"));
    Ok(())
}

/// A lead worth 1234.5645, half likely, and a deal of 1234.5645 a year: the
/// forecast, the pipeline, the won report and the monthly revenue are whole
/// minor units at the places the workspace's currency has.
async fn amounts_places(
    currency: &str,
    [worth, weighted, yearly, monthly]: [i64; 4],
    [shown_worth, amount]: [&str; 2],
) -> Result<()> {
    let world = ready_in(currency).await?;
    let one = lead(&world.seller, "One", "1234.5645", 50, "2026-11-10", None).await?;
    let forecast = forecast::forecast(&world.seller).await?;
    assert_eq!(forecast.worth_kurus, worth, "{currency}");
    assert_eq!(forecast.weighted_kurus, weighted, "{currency}");
    let pipeline = pipeline::pipeline(&world.seller).await?;
    assert_eq!(pipeline.worth, money(shown_worth), "{currency}");
    let stage = pipeline
        .stages
        .iter()
        .find(|stage| stage.id == one.stage)
        .expect("the lead's stage");
    assert_eq!(stage.worth, money(shown_worth), "{currency}");

    let plan = plans::recurring_plans(&world.handle)
        .await?
        .into_iter()
        .find(|plan| plan.name == "crm.plan.yearly")
        .expect("the yearly plan")
        .id;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let deal = deals::open_deal(&world.seller, opening("A yearly", &customer, "1234.5645")).await?;
    let set = plans::set_recurring_plan(
        &world.seller,
        RecurringDraft {
            id: deal.id.clone(),
            version: deal.version,
            plan: Some(plan),
            amount: Some(money("1234.5645")),
        },
    )
    .await?;
    assert_eq!(set.recurring_kurus, Some(yearly), "{currency}");
    assert_eq!(set.monthly_kurus, Some(monthly), "{currency}");
    assert_eq!(set.amount.as_deref(), Some(amount), "{currency}");
    let won = deals::win_deal(
        &world.seller,
        At {
            id: set.id,
            version: set.version,
        },
    )
    .await?;
    assert_eq!(depth::mrr(&world.seller).await?.monthly_kurus, monthly);
    let day = won.decided_on.expect("the day it was won");
    let outcomes = depth::outcomes(&world.seller, &day, &day).await?;
    assert_eq!(outcomes[0].won_kurus, worth, "{currency}");
    Ok(())
}

#[tokio::test]
async fn amounts_places_jpy() -> Result<()> {
    amounts_places("JPY", [1235, 618, 1235, 103], ["1235", "1235"]).await
}

#[tokio::test]
async fn amounts_places_kwd() -> Result<()> {
    amounts_places(
        "KWD",
        [1_234_565, 617_283, 1_234_565, 102_880],
        ["1234.565", "1234.565"],
    )
    .await
}

#[tokio::test]
async fn amounts_places_try() -> Result<()> {
    amounts_places(
        "TRY",
        [123_456, 61_728, 123_456, 10_288],
        ["1234.56", "1234.56"],
    )
    .await
}

/// A monthly figure kept in hundredths of a yen before the places were
/// recorded is read as so many yen, and is not rewritten.
#[tokio::test]
async fn a_monthly_figure_kept_at_two_places_is_read_at_the_currency_s() -> Result<()> {
    let world = ready_in("JPY").await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let old = deals::open_deal(&world.seller, opening("Old", &customer, "10")).await?;
    world
        .handle
        .guarded(
            "UPDATE type::record('crm_deal', $id) SET monthly_kurus = 300000,
                 version = version + 1;",
        )
        .bind("id", &old.id)
        .run()
        .await?;
    let read = deals::deal(&world.seller, &old.id).await?;
    assert_eq!(read.row.monthly_kurus, Some(3000));
    let new = deals::open_deal(&world.seller, opening("New", &customer, "10")).await?;
    let new = depth::set_recurring(
        &world.seller,
        depth::RecurringDraft {
            id: new.id,
            version: new.version,
            monthly: Some(money("30")),
        },
    )
    .await?;
    for (id, version) in [(read.row.id, read.row.version), (new.id, new.version)] {
        let won = deals::win_deal(&world.seller, At { id, version }).await?;
        assert!(won.monthly_kurus.is_some());
    }
    assert_eq!(depth::mrr(&world.seller).await?.monthly_kurus, 3030);
    Ok(())
}
