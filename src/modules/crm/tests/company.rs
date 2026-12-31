//! CRM records, messages and figures stay with their legal company (spec 199).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_crm::depth::{self, Assign, NewRule, NewTeam};
use xlarge_module_crm::model::{DealFilter, LeadFilter, LeadRow, NewActivity, NewDeal, NewLead};
use xlarge_module_crm::{deals, forecast, pipeline, thread};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    a: Ctx,
    b: Ctx,
    multi: Ctx,
    user: String,
    partner: String,
}

struct Wall {
    world: World,
    a_lead: LeadRow,
    b_lead: LeadRow,
    b_deal: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn page() -> Page {
    Page {
        limit: Some(100),
        ..Page::default()
    }
}

async fn person(db: &Db, handle: &Handle, email: &str) -> Result<(Ctx, String)> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ok((
        Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?,
        grant.token,
    ))
}

async fn ready() -> Result<World> {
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
    xlarge_module_crm::migrate(&handle).await?;
    xlarge_module_crm::seed(&handle).await?;
    let (owner, token) = person(&db, &handle, "owner@example.com").await?;
    let user = owner.principal().user.clone();
    let session = owner.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "the").await?;
    let multi = Ctx::open(&db, &Store::in_memory(), "acme", &token).await?;
    let (a, _) = person(&db, &handle, "a@example.com").await?;
    let (b, _) = person(&db, &handle, "b@example.com").await?;
    identity::add_company_member(&handle, "the", &a.principal().user).await?;
    identity::add_company_member(&handle, "south", &b.principal().user).await?;
    let a_grant = identity::sign_in(&handle, "a@example.com", "a long enough password").await?;
    let b_grant = identity::sign_in(&handle, "b@example.com", "a long enough password").await?;
    let a = Ctx::open(&db, &Store::in_memory(), "acme", &a_grant.token).await?;
    let b = Ctx::open(&db, &Store::in_memory(), "acme", &b_grant.token).await?;
    pipeline::sow(b.handle()).await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    Ok(World {
        handle,
        a,
        b,
        multi,
        user,
        partner,
    })
}

fn lead(title: &str, employer: &str, worth: &str) -> NewLead {
    serde_json::from_value(json!({
        "title": title,
        "company": employer,
        "contact": format!("{title} contact"),
        "email": format!("{}@example.com", title.to_lowercase()),
        "worth": worth,
        "likelihood": 50,
        "closesOn": "2026-12-15"
    }))
    .expect("a lead")
}

async fn make_wall() -> Result<Wall> {
    let world = ready().await?;
    let a_lead = pipeline::create(&world.a, lead("A lead", "A Employer", "100")).await?;
    let b_lead = pipeline::create(&world.b, lead("B lead", "B Employer", "300")).await?;
    let a_deal = deals::open_deal(
        &world.a,
        NewDeal {
            title: "A deal".into(),
            partner: world.partner.clone(),
            amount: Some(d("1000")),
            contact: Some("A deal contact".into()),
            pipeline: None,
            salesperson: None,
            email: None,
            phone: None,
            note: None,
        },
    )
    .await?;
    let b_deal = deals::open_deal(
        &world.b,
        NewDeal {
            title: "B deal".into(),
            partner: world.partner.clone(),
            amount: Some(d("3000")),
            contact: Some("B deal contact".into()),
            pipeline: None,
            salesperson: None,
            email: None,
            phone: None,
            note: None,
        },
    )
    .await?;
    for (ctx, lead, prefix) in [(&world.a, &a_lead, "a"), (&world.b, &b_lead, "b")] {
        pipeline::add_activity(
            ctx,
            NewActivity {
                id: lead.id.clone(),
                kind: "todo".into(),
                text: format!("{prefix} private activity"),
                due_on: Some("2026-10-14".into()),
                person: None,
            },
        )
        .await?;
        ctx.handle()
            .guarded(
                "CREATE type::record('crm_whatsapp_thread', $thread) SET
                     company_ref = type::record('company', $company),
                     user_id = $user, lead = type::record('crm_lead', $lead);
                 CREATE type::record('crm_whatsapp_message', $message) SET
                     company_ref = type::record('company', $company), meta_id = $meta,
                     thread = type::record('crm_whatsapp_thread', $thread),
                     lead = type::record('crm_lead', $lead), kind = 'text', body = $body,
                     arrived_at = time::now();",
            )
            .bind("company", if prefix == "a" { "the" } else { "south" })
            .bind("thread", format!("{prefix}-thread"))
            .bind("message", format!("{prefix}-message"))
            .bind("user", format!("{prefix}-user"))
            .bind("lead", lead.id.clone())
            .bind("meta", format!("{prefix}-meta"))
            .bind("body", format!("{prefix} private message"))
            .run()
            .await?;
    }
    assert_eq!(a_deal.amount, d("1000"));
    Ok(Wall {
        world,
        a_lead,
        b_lead,
        b_deal: b_deal.id,
    })
}

#[tokio::test]
async fn a_company_cannot_read_write_quote_or_aggregate_another_companys_crm() -> Result<()> {
    let wall = make_wall().await?;
    let world = &wall.world;
    let a_leads = pipeline::leads(&world.a, page(), LeadFilter::default()).await?;
    assert_eq!(a_leads.rows.len(), 1);
    assert_eq!(a_leads.rows[0].company.as_deref(), Some("A Employer"));
    assert!(
        pipeline::lead_row(world.a.handle(), &wall.b_lead.id)
            .await
            .is_err()
    );
    assert!(
        deals::deal_row(world.a.handle(), &wall.b_deal)
            .await
            .is_err()
    );

    let both = pipeline::leads(&world.multi, page(), LeadFilter::default()).await?;
    assert_eq!(both.rows.len(), 2);
    assert_eq!(
        pipeline::lead_row(world.multi.handle(), &wall.b_lead.id)
            .await?
            .company
            .as_deref(),
        Some("B Employer")
    );
    assert_eq!(
        deals::deal_row(world.multi.handle(), &wall.b_deal)
            .await?
            .contact
            .as_deref(),
        Some("B deal contact")
    );

    let a_deals = deals::deals(&world.a, page(), DealFilter::default()).await?;
    assert_eq!(a_deals.rows.len(), 1);
    assert_eq!(a_deals.rows[0].amount, d("1000"));
    let a_figures = deals::figures(world.a.handle()).await?;
    let all_figures = deals::figures(world.multi.handle()).await?;
    assert_eq!(
        a_figures
            .stages
            .iter()
            .map(|row| row.amount)
            .sum::<Decimal>(),
        d("1000")
    );
    assert_eq!(
        all_figures
            .stages
            .iter()
            .map(|row| row.amount)
            .sum::<Decimal>(),
        d("4000")
    );
    let a_pipeline = pipeline::pipeline(&world.a).await?;
    let all_pipeline = pipeline::pipeline(&world.multi).await?;
    assert_eq!(a_pipeline.worth, d("100"));
    assert_eq!(all_pipeline.worth, d("400"));
    let a_forecast = forecast::forecast(&world.a).await?;
    let all_forecast = forecast::forecast(&world.multi).await?;
    assert_eq!(a_forecast.worth_kurus, 10000);
    assert_eq!(all_forecast.worth_kurus, 40000);

    let a_thread = thread::show(&world.a, json!({ "lead": wall.a_lead.id })).await?;
    assert_eq!(a_thread["rows"][0]["body"], "a private message");
    let b_thread = thread::show(&world.multi, json!({ "lead": wall.b_lead.id })).await?;
    assert_eq!(b_thread["rows"][0]["body"], "b private message");
    assert!(
        thread::show(&world.a, json!({ "lead": wall.b_lead.id }))
            .await
            .is_err()
    );

    let changed = pipeline::update(
        &world.a,
        serde_json::from_value(json!({
            "id": wall.b_lead.id, "version": wall.b_lead.version, "title": "Stolen"
        }))
        .expect("a change"),
    )
    .await;
    assert!(changed.is_err());
    let crossed = pipeline::add_activity(
        &world.a,
        NewActivity {
            id: wall.b_lead.id.clone(),
            kind: "note".into(),
            text: "Stolen".into(),
            due_on: None,
            person: None,
        },
    )
    .await;
    assert!(crossed.is_err());
    let b_stages = pipeline::open_stages(world.b.handle(), &page()).await?;
    let referenced = pipeline::create(
        &world.a,
        NewLead {
            stage: b_stages.rows.first().map(|stage| stage.id.clone()),
            ..lead("Crossed", "Cross Employer", "1")
        },
    )
    .await;
    assert!(referenced.is_err());

    let reading = world.a.handle().company_read();
    for table in [
        "crm_lead",
        "crm_deal",
        "crm_activity",
        "crm_pipeline",
        "crm_stage",
        "crm_whatsapp_thread",
        "crm_whatsapp_message",
    ] {
        let mut response = reading
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company_ref ?? type::record('company', 'the')) FROM {table}"
            ))
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert!(!companies.is_empty(), "{table}");
        assert!(companies.iter().all(|company| company == "the"), "{table}");
    }
    reading
        .conn()
        .query("UPDATE type::record('crm_lead', $id) SET title = 'Stolen', version = version + 1")
        .bind(("id", wall.b_lead.id.clone()))
        .await
        .ok();
    reading
        .conn()
        .query("DELETE type::record('crm_lead', $id)")
        .bind(("id", wall.b_lead.id.clone()))
        .await
        .ok();
    let raw_create = reading
        .conn()
        .query(
            "CREATE crm_lead SET company_ref = company:south, title = 'Stolen',
                 company = 'Wrong Employer', source = 'manual',
                 stage = type::record('crm_stage', $stage)",
        )
        .bind(("stage", wall.a_lead.stage.clone()))
        .await
        .map_err(AppError::from)?;
    let mut raw_create = raw_create.check().map_err(AppError::from)?;
    let created: Vec<serde_json::Value> = raw_create.take(0).map_err(AppError::from)?;
    assert!(created.is_empty());
    assert_eq!(
        pipeline::leads(&world.multi, page(), LeadFilter::default())
            .await?
            .rows
            .len(),
        2
    );
    let kept = pipeline::lead_row(&world.handle, &wall.b_lead.id).await?;
    assert_eq!(kept.title, "B lead");
    Ok(())
}

#[tokio::test]
async fn an_old_lead_keeps_its_employer_and_reads_as_the_first_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company_ref ON crm_lead;
             CREATE crm_lead:old SET title = 'Old', company = 'Old Employer',
                 contact = 'Old contact', source = 'manual',
                 stage = type::record('crm_stage', $stage), version = 1;
             UPDATE _schema_version:crm SET fingerprint = NONE;",
        )
        .bind((
            "stage",
            pipeline::first_stage(&world.handle)
                .await?
                .expect("a stage"),
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_crm::migrate(&world.handle).await?;
    let old = pipeline::lead_row(world.a.handle(), "old").await?;
    assert_eq!(old.company.as_deref(), Some("Old Employer"));
    assert!(pipeline::lead_row(world.b.handle(), "old").await.is_err());
    assert_eq!(old.id, "old");
    let _ = &world.user;
    Ok(())
}

/// A lead follows the rules of its own company, whatever another company's
/// rules say, and is owned by its own company's people.
#[tokio::test]
async fn a_lead_is_given_by_its_own_company_s_rules_to_its_own_people() -> Result<()> {
    let wall = make_wall().await?;
    let world = &wall.world;
    // The first company's rule comes first in the list.
    for (ctx, email, sequence) in [
        (&world.a, "a@example.com", 1),
        (&world.b, "b@example.com", 5),
    ] {
        let team = depth::save_team(
            ctx.handle(),
            NewTeam {
                name: "Sellers".into(),
                members: vec![email.into()],
            },
        )
        .await?;
        depth::save_rule(
            ctx.handle(),
            NewRule {
                sequence,
                region: None,
                team: team.id,
            },
        )
        .await?;
    }
    let given = depth::assign_lead(
        &world.multi,
        Assign {
            id: wall.b_lead.id.clone(),
            version: wall.b_lead.version,
            region: None,
        },
    )
    .await?;
    assert_eq!(given.row.salesperson.as_deref(), Some("b@example.com"));

    let owned = |email: &str| {
        serde_json::from_value(json!({
            "id": given.row.id, "version": given.row.version, "salesperson": email,
        }))
        .expect("a change")
    };
    let refused = pipeline::update(&world.multi, owned("a@example.com"))
        .await
        .expect_err("somebody of the first company alone");
    assert_eq!(refused.code, "crm.no_such_person");
    pipeline::update(&world.multi, owned("owner@example.com")).await?;
    let offered = pipeline::people(
        world.multi.handle(),
        &page(),
        serde_json::from_value(json!({ "id": given.row.id })).expect("whose work"),
    )
    .await?;
    let mut offered: Vec<String> = offered.rows.into_iter().map(|row| row.email).collect();
    offered.sort();
    assert_eq!(offered, ["b@example.com", "owner@example.com"]);
    Ok(())
}
