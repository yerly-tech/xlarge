//! Loyalty money and history stay with the document's company (spec 199).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_loyalty::actions;
use xlarge_module_loyalty::model::{
    Apply, CardFilter, CodeFilter, Earn, Filter, NewCard, NewCode, NewProgram, NewReward, NewRule,
    ProgramChange,
};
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
    customer: String,
}

struct Wall {
    world: World,
    b_program: String,
    b_card: String,
    b_code: String,
    a_document: String,
    b_document: String,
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

async fn ready() -> Result<(World, String)> {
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
    xlarge_module_loyalty::migrate(&handle).await?;
    xlarge_module_loyalty::extend(&handle).await?;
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
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    Ok((
        World {
            handle,
            a,
            b,
            multi,
            user,
            customer,
        },
        token,
    ))
}

fn program(kind: &str) -> NewProgram {
    NewProgram {
        code: kind.to_uppercase(),
        name: kind.into(),
        kind: kind.into(),
        points_per_kurus: Some(d("0.01")),
        percent: Some(d("10")),
        buy_qty: None,
        get_qty: None,
        product: None,
    }
}

async fn quote(world: &World, id: &str, code: &str, company: &str) -> Result<String> {
    world
        .handle
        .guarded(
            "CREATE type::record('quote', $id) SET
                 code = $code, partner = type::record('partner', $partner),
                 company = type::record('company', $company),
                 currency = 'TRY', state = 'draft',
                 created_by = type::record('app_user', $by);
             CREATE quote_line SET quote = type::record('quote', $id), position = 1,
                 description = 'Work', qty = 1dec, unit_price = 100dec,
                 discount = 0dec, vat_code = 'KDV20', vat_rate = 20dec;",
        )
        .bind("id", id.to_string())
        .bind("code", code.to_string())
        .bind("partner", world.customer.clone())
        .bind("company", company.to_string())
        .bind("by", world.user.clone())
        .run()
        .await?;
    Ok(id.to_string())
}

async fn make_wall() -> Result<Wall> {
    let (world, _token) = ready().await?;

    let a_points = actions::add_program(world.a.handle(), program("points")).await?;
    let a_discount = actions::add_program(world.a.handle(), program("discount")).await?;
    let b_points = actions::add_program(world.b.handle(), program("points")).await?;
    let b_discount = actions::add_program(world.b.handle(), program("discount")).await?;
    for (ctx, program) in [(&world.a, &a_points), (&world.b, &b_points)] {
        actions::add_rule(
            ctx.handle(),
            NewRule {
                program: program.id.clone(),
                name: "Earn".into(),
                kind: "earn".into(),
                min_spend_kurus: None,
                points: Some(1),
                percent: None,
            },
        )
        .await?;
        actions::add_reward(
            ctx.handle(),
            NewReward {
                program: program.id.clone(),
                name: "Reward".into(),
                kind: "discount".into(),
                points_cost: 10,
                percent: Some(d("10")),
                amount_kurus: None,
                product: None,
            },
        )
        .await?;
        actions::issue_card(
            ctx.handle(),
            NewCard {
                code: "SHARED-CARD".into(),
                program: program.id.clone(),
                partner: Some(world.customer.clone()),
                kind: Some("points".into()),
                points: None,
                balance_kurus: None,
            },
            Some(&world.user),
        )
        .await?;
        actions::issue_card(
            ctx.handle(),
            NewCard {
                code: format!(
                    "{}-CARD-ONLY",
                    if program.company == "the" { "A" } else { "B" }
                ),
                program: program.id.clone(),
                partner: Some(world.customer.clone()),
                kind: Some("points".into()),
                points: None,
                balance_kurus: None,
            },
            Some(&world.user),
        )
        .await?;
    }
    let a_shared_code = actions::issue_code(
        world.a.handle(),
        NewCode {
            code: "SHARED-CODE".into(),
            program: a_discount.id.clone(),
            partner: None,
            percent: None,
            single_use: true,
        },
    )
    .await?;
    let b_shared_code = actions::issue_code(
        world.b.handle(),
        NewCode {
            code: "SHARED-CODE".into(),
            program: b_discount.id.clone(),
            partner: None,
            percent: None,
            single_use: true,
        },
    )
    .await?;
    for (ctx, program, text) in [
        (&world.a, &a_discount, "A-ONLY"),
        (&world.b, &b_discount, "B-ONLY"),
    ] {
        actions::issue_code(
            ctx.handle(),
            NewCode {
                code: text.into(),
                program: program.id.clone(),
                partner: None,
                percent: None,
                single_use: true,
            },
        )
        .await?;
    }
    let b_card = actions::card_by_code(world.b.handle(), "SHARED-CARD").await?;
    let a_document = quote(&world, "quote-a", "Q-A", "the").await?;
    let b_document = quote(&world, "quote-b", "Q-B", "south").await?;
    for (ctx, document) in [(&world.a, &a_document), (&world.b, &b_document)] {
        actions::apply(
            ctx,
            Apply {
                code: "SHARED-CODE".into(),
                document_kind: "quote".into(),
                document: document.clone(),
                amount_kurus: None,
            },
        )
        .await?;
        let earned = actions::earn(
            ctx,
            Earn {
                card: "SHARED-CARD".into(),
                document_kind: "quote".into(),
                document: document.clone(),
            },
        )
        .await?;
        assert_eq!(earned.points, 108);
    }
    assert_eq!(a_shared_code.company, "the");
    Ok(Wall {
        world,
        b_program: b_points.id,
        b_card: b_card.id,
        b_code: b_shared_code.id,
        a_document,
        b_document,
    })
}

#[tokio::test]
async fn a_company_cannot_read_spend_or_reference_another_companys_loyalty() -> Result<()> {
    let wall = make_wall().await?;
    let world = &wall.world;
    let programs = actions::programs(world.a.handle(), page(), Filter::default()).await?;
    assert_eq!(programs.rows.len(), 2);
    assert!(programs.rows.iter().all(|row| row.company == "the"));
    assert!(
        actions::program(world.a.handle(), &wall.b_program)
            .await
            .is_err()
    );
    assert!(actions::card(world.a.handle(), &wall.b_card).await.is_err());
    assert!(actions::code(world.a.handle(), &wall.b_code).await.is_err());
    assert_eq!(
        actions::card_by_code(world.a.handle(), "SHARED-CARD")
            .await?
            .company,
        "the"
    );
    let both = actions::programs(world.multi.handle(), page(), Filter::default()).await?;
    assert_eq!(both.rows.len(), 4);
    assert_eq!(
        actions::program(world.multi.handle(), &wall.b_program)
            .await?
            .company,
        "south"
    );
    assert_eq!(
        actions::cards(world.a.handle(), page(), CardFilter::default())
            .await?
            .rows
            .len(),
        2
    );
    assert_eq!(
        actions::codes(
            world.a.handle(),
            page(),
            CodeFilter {
                include_used: true,
                ..CodeFilter::default()
            },
        )
        .await?
        .rows
        .len(),
        2
    );
    assert_eq!(
        actions::rules(world.a.handle(), page(), Filter::default())
            .await?
            .rows
            .len(),
        1
    );
    assert_eq!(
        actions::rewards(world.a.handle(), page(), Filter::default())
            .await?
            .rows
            .len(),
        1
    );
    assert!(
        actions::history(world.a.handle(), page(), Filter::default())
            .await?
            .rows
            .iter()
            .all(|row| row.program != wall.b_program)
    );

    let referenced = actions::add_rule(
        world.a.handle(),
        NewRule {
            program: wall.b_program.clone(),
            name: "Stolen".into(),
            kind: "earn".into(),
            min_spend_kurus: None,
            points: None,
            percent: None,
        },
    )
    .await;
    assert_eq!(
        referenced.expect_err("B's program").code,
        "loyalty.no_such_program"
    );
    let spent = actions::apply(
        &world.a,
        Apply {
            code: "B-ONLY".into(),
            document_kind: "quote".into(),
            document: wall.a_document.clone(),
            amount_kurus: None,
        },
    )
    .await;
    assert_eq!(
        spent.expect_err("B's code on A's document").code,
        "loyalty.no_such_card"
    );
    let earned = actions::earn(
        &world.a,
        Earn {
            card: "B-CARD-ONLY".into(),
            document_kind: "quote".into(),
            document: wall.a_document.clone(),
        },
    )
    .await;
    assert_eq!(
        earned.expect_err("B's card on A's document").code,
        "loyalty.no_such_card"
    );
    let crossed = actions::apply(
        &world.multi,
        Apply {
            code: "A-ONLY".into(),
            document_kind: "quote".into(),
            document: wall.b_document.clone(),
            amount_kurus: None,
        },
    )
    .await;
    assert_eq!(
        crossed.expect_err("A's code on B's document").code,
        "loyalty.no_such_card"
    );

    let reading = world.a.handle().company_read();
    for table in [
        "loyalty_program",
        "loyalty_rule",
        "loyalty_reward",
        "loyalty_card",
        "loyalty_code",
        "loyalty_redemption",
        "loyalty_history",
    ] {
        let mut response = reading
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) FROM {table}"
            ))
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert!(!companies.is_empty(), "{table}");
        assert!(companies.iter().all(|company| company == "the"), "{table}");
    }
    reading
        .conn()
        .query(
            "UPDATE type::record('loyalty_program', $id) SET
                 name = 'Stolen', version = version + 1",
        )
        .bind(("id", wall.b_program.clone()))
        .await
        .ok();
    reading
        .conn()
        .query("DELETE type::record('loyalty_program', $id)")
        .bind(("id", wall.b_program.clone()))
        .await
        .ok();
    let kept = actions::program(&world.handle, &wall.b_program).await?;
    assert_eq!(kept.name, "points");
    let changed = actions::change_program(
        world.multi.handle(),
        ProgramChange {
            id: wall.b_program.clone(),
            version: kept.version,
            name: Some("South points".into()),
            active: None,
        },
    )
    .await?;
    assert_eq!(changed.name, "South points");
    assert_eq!(changed.company, "south");
    Ok(())
}

#[tokio::test]
async fn a_program_from_before_the_company_field_reads_as_the_first_company() -> Result<()> {
    let (world, _token) = ready().await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON loyalty_program;
             CREATE loyalty_program:old SET code = 'OLD', name = 'Old', kind = 'points',
                 points_per_kurus = 0dec, percent = 0dec, buy_qty = 0, get_qty = 0,
                 active = true, version = 1;
             UPDATE _schema_version:loyalty SET fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_loyalty::migrate(&world.handle).await?;
    let old = actions::program(&world.handle, "old").await?;
    assert_eq!(old.company, "the");
    assert_eq!(old.code, "OLD");
    Ok(())
}

/// A workspace that never had a till has none of its tables: a sale is refused
/// in words, its event earns nothing and does not fail, and a quote earns as
/// it always did.
#[tokio::test]
async fn a_sale_is_refused_where_there_never_was_a_till() -> Result<()> {
    let (world, _) = ready().await?;
    let made = actions::add_program(world.a.handle(), program("points")).await?;
    let card = NewCard {
        code: "POINTS".into(),
        program: made.id,
        partner: Some(world.customer.clone()),
        kind: Some("points".into()),
        points: None,
        balance_kurus: None,
    };
    let card = actions::issue_card(world.a.handle(), card, Some(&world.user)).await?;
    let earn = |kind: &str, document: &str| Earn {
        card: "POINTS".into(),
        document_kind: kind.into(),
        document: document.into(),
    };
    let apply = Apply {
        code: "POINTS".into(),
        document_kind: "sale".into(),
        document: "one".into(),
        amount_kurus: None,
    };
    let refusals = [
        actions::apply(&world.a, apply).await.map(|_| ()),
        actions::earn(&world.a, earn("sale", "one"))
            .await
            .map(|_| ()),
    ];
    for refused in refusals {
        assert_eq!(
            refused.expect_err("no till").code,
            "entitlement.not_enabled"
        );
    }
    crate::rules::a_sale_was_completed(&world.a, "one", &world.customer).await?;
    let after = actions::card(world.a.handle(), &card.id).await?;
    assert_eq!(after.points, 0);

    let quote = quote(&world, "one", "TKF-1", "the").await?;
    assert!(actions::earn(&world.a, earn("quote", &quote)).await?.points > 0);
    Ok(())
}
