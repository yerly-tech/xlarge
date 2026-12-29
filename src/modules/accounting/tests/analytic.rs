// turkish-on-purpose: the lira's minor unit is named in the source on purpose.
//! Analytic plans, a distribution that adds to 100, and the portions the
//! posting run carries onto the journal, in whole kuruş.

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_accounting::analytic::{
    NewAnalyticAccount, NewDistribution, NewModel, NewPlan, ReportQuery, ShareInput,
};
use xlarge_module_accounting::{analytic, intake, ledger, posting};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Invoice, Issuing, NewInvoice, NewLine};
use xlarge_platform::books::kind;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

pub(crate) struct World {
    pub(crate) db: Db,
    pub(crate) handle: Handle,
    pub(crate) ctx: Ctx,
    pub(crate) customer: String,
    supplier: String,
}

pub(crate) async fn ready() -> Result<World> {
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
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    posting::seed(&handle).await?;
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
    xlarge_module_invoice::identity::set(
        &ctx,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    let partner = |body: serde_json::Value| async {
        Ok::<String, AppError>(
            xlarge_module_partners::actions::create(
                &handle,
                serde_json::from_value(body).expect("a partner"),
            )
            .await?
            .id,
        )
    };
    let customer = partner(json!({
        "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
    }))
    .await?;
    let supplier = partner(json!({ "name": "Reagent Co", "kind": "supplier" })).await?;
    Ok(World {
        db,
        handle,
        ctx,
        customer,
        supplier,
    })
}

fn share(account: &str, percent: i64) -> ShareInput {
    ShareInput {
        account: account.into(),
        percent: Decimal::from(percent),
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
pub(crate) struct Bit {
    account: String,
    kurus: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
pub(crate) struct Seen {
    code: String,
    analytic: Vec<Bit>,
}

pub(crate) async fn portions(handle: &Handle, document: &str) -> Result<Vec<Seen>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE array::map(lines, |$line| {
                 code: $line.account.code,
                 analytic: IF ($line.analytic ?? NONE) = NONE THEN [] ELSE $line.analytic END
             }) FROM journal_entry
             WHERE document = $document AND source = 'posting' ORDER BY id LIMIT 1",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Option<Vec<Seen>> = response.take(0).map_err(AppError::from)?;
    Ok(rows.unwrap_or_default())
}

pub(crate) fn of<'a>(rows: &'a [Seen], code: &str) -> &'a [Bit] {
    &rows
        .iter()
        .find(|row| row.code == code)
        .unwrap_or_else(|| panic!("no line {code}"))
        .analytic
}

pub(crate) fn has(bits: &[Bit], account: &str, kurus: i64) -> bool {
    bits.iter()
        .any(|bit| bit.account == account && bit.kurus == kurus)
}

async fn due(world: &World, body: serde_json::Value) -> Result<()> {
    intake::keep(&world.ctx, &body).await
}

async fn open_invoice(world: &World) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: Decimal::from(1),
            unit: None,
            unit_price: Decimal::from(100),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    invoices::get(&world.handle, &draft.row.id).await
}

#[tokio::test]
async fn a_distribution_lands_on_the_journal_in_whole_kurus() -> Result<()> {
    let world = ready().await?;
    let plan = analytic::add_plan(
        &world.ctx,
        NewPlan {
            code: "proj".into(),
            name: "Projects".into(),
        },
    )
    .await?;
    let mut opened = Vec::new();
    for (code, name) in [
        ("alpha", "Alpha"),
        ("beta", "Beta"),
        ("gamma", "Gamma"),
        ("delta", "Delta"),
        ("echo", "Echo"),
    ] {
        opened.push(
            analytic::add_account(
                &world.ctx,
                NewAnalyticAccount {
                    plan: plan.id.clone(),
                    code: code.into(),
                    name: name.into(),
                },
            )
            .await?
            .id,
        );
    }
    let alpha = opened[0].clone();
    let beta = opened[1].clone();
    let gamma = opened[2].clone();
    let delta = opened[3].clone();
    let echo = opened[4].clone();

    let refused = analytic::set_distribution(
        &world.ctx,
        NewDistribution {
            document: "expense:claim1".into(),
            line: "1".into(),
            base_kurus: 10_000,
            shares: vec![share(&alpha, 50), share(&beta, 40)],
        },
    )
    .await
    .expect_err("50 and 40 are not 100");
    assert_eq!(refused.code, "accounting.analytic_percent");

    let below = analytic::set_distribution(
        &world.ctx,
        NewDistribution {
            document: "expense:claim1".into(),
            line: "1".into(),
            base_kurus: -1,
            shares: vec![share(&alpha, 100)],
        },
    )
    .await
    .expect_err("a base is not negative");
    assert_eq!(below.code, "accounting.analytic_base");

    analytic::set_distribution(
        &world.ctx,
        NewDistribution {
            document: "expense:claim1".into(),
            line: "1".into(),
            base_kurus: 10_000,
            shares: vec![share(&alpha, 60), share(&beta, 40)],
        },
    )
    .await?;
    analytic::set_distribution(
        &world.ctx,
        NewDistribution {
            document: "bill:1".into(),
            line: "1".into(),
            base_kurus: 5_000,
            shares: vec![share(&echo, 100)],
        },
    )
    .await?;

    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: Decimal::from(1),
            unit: None,
            unit_price: Decimal::from(100),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice_line = draft.lines[0].row.id.clone();
    analytic::set_distribution(
        &world.ctx,
        NewDistribution {
            document: format!("invoice:{}", draft.row.id),
            line: invoice_line,
            base_kurus: 10_000,
            shares: vec![share(&gamma, 70), share(&delta, 30)],
        },
    )
    .await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;

    due(
        &world,
        json!({
            "document": "expense:claim1",
            "kind": kind::EXPENSE_CLAIM,
            "day": "2026-09-30",
            "reference": "EXP-1",
            "amount": "120.00",
            "vat": "20.00",
            "account": "770",
        }),
    )
    .await?;
    due(
        &world,
        json!({
            "document": "bill:1",
            "kind": kind::RECEIPT_STOCK,
            "day": "2026-09-30",
            "reference": "BILL-1",
            "amount": "50.00",
            "partner": world.supplier,
        }),
    )
    .await?;
    posting::run(&world.ctx).await?;

    let expense = portions(&world.handle, "expense:claim1").await?;
    assert_eq!(of(&expense, "770").len(), 2);
    assert!(has(of(&expense, "770"), &alpha, 6_000));
    assert!(has(of(&expense, "770"), &beta, 4_000));
    assert!(of(&expense, "191").is_empty());
    assert!(of(&expense, "335").is_empty());

    let bill = portions(&world.handle, "bill:1").await?;
    assert!(has(of(&bill, "153"), &echo, 5_000));
    assert!(of(&bill, "320").is_empty());

    let sale = portions(&world.handle, &format!("invoice:{}", draft.row.id)).await?;
    assert_eq!(of(&sale, "600").len(), 2);
    assert!(has(of(&sale, "600"), &gamma, 7_000));
    assert!(has(of(&sale, "600"), &delta, 3_000));
    assert!(of(&sale, "120").is_empty());
    assert!(of(&sale, "391").is_empty());

    let report = analytic::report(
        &world.ctx,
        ReportQuery {
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ..ReportQuery::default()
        },
    )
    .await?;
    let shown: Vec<(String, String, i64)> = report
        .iter()
        .map(|row| (row.account.clone(), row.period.clone(), row.kurus))
        .collect();
    assert_eq!(
        shown,
        vec![
            ("ALPHA".into(), "2026-09".into(), 6_000),
            ("BETA".into(), "2026-09".into(), 4_000),
            ("DELTA".into(), "2026-09".into(), -3_000),
            ("ECHO".into(), "2026-09".into(), 5_000),
            ("GAMMA".into(), "2026-09".into(), -7_000),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn a_model_lands_on_the_matching_account() -> Result<()> {
    let world = ready().await?;
    let plan = analytic::add_plan(
        &world.ctx,
        NewPlan {
            code: "proj".into(),
            name: "Projects".into(),
        },
    )
    .await?;
    let mut opened = Vec::new();
    for (code, name) in [("alpha", "Alpha"), ("beta", "Beta"), ("gamma", "Gamma")] {
        opened.push(
            analytic::add_account(
                &world.ctx,
                NewAnalyticAccount {
                    plan: plan.id.clone(),
                    code: code.into(),
                    name: name.into(),
                },
            )
            .await?
            .id,
        );
    }
    let alpha = opened[0].clone();
    let beta = opened[1].clone();
    let gamma = opened[2].clone();

    let refused = analytic::add_model(
        &world.ctx,
        NewModel {
            code: "sale".into(),
            name: "Sales".into(),
            account: Some("600".into()),
            shares: vec![share(&alpha, 60), share(&beta, 30)],
        },
    )
    .await
    .expect_err("60 and 30 are not 100");
    assert_eq!(refused.code, "accounting.analytic_percent");

    let missing = analytic::add_model(
        &world.ctx,
        NewModel {
            code: "gone".into(),
            name: "Missing".into(),
            account: Some("999".into()),
            shares: vec![share(&alpha, 100)],
        },
    )
    .await
    .expect_err("999 is not an account");
    assert_eq!(missing.code, "accounting.no_such_account");

    analytic::add_model(
        &world.ctx,
        NewModel {
            code: "sale".into(),
            name: "Sales".into(),
            account: Some("600".into()),
            shares: vec![share(&alpha, 60), share(&beta, 40)],
        },
    )
    .await?;
    let taken = analytic::add_model(
        &world.ctx,
        NewModel {
            code: "sale".into(),
            name: "Sales again".into(),
            account: None,
            shares: vec![share(&gamma, 100)],
        },
    )
    .await
    .expect_err("sale is taken");
    assert_eq!(taken.code, "accounting.analytic_model_taken");
    analytic::add_model(
        &world.ctx,
        NewModel {
            code: "any".into(),
            name: "Any line".into(),
            account: None,
            shares: vec![share(&gamma, 100)],
        },
    )
    .await?;

    let plain = open_invoice(&world).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: plain.row.id.clone(),
            version: plain.row.version,
            rate: None,
        },
    )
    .await?;

    let kept = open_invoice(&world).await?;
    analytic::set_distribution(
        &world.ctx,
        NewDistribution {
            document: format!("invoice:{}", kept.row.id),
            line: kept.lines[0].row.id.clone(),
            base_kurus: 10_000,
            shares: vec![share(&gamma, 100)],
        },
    )
    .await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: kept.row.id.clone(),
            version: kept.row.version,
            rate: None,
        },
    )
    .await?;

    due(
        &world,
        json!({
            "document": "expense:claim-model",
            "kind": kind::EXPENSE_CLAIM,
            "day": "2026-09-30",
            "reference": "EXP-M",
            "amount": "120.00",
            "vat": "20.00",
            "account": "770",
        }),
    )
    .await?;
    posting::run(&world.ctx).await?;

    let sale = portions(&world.handle, &format!("invoice:{}", plain.row.id)).await?;
    assert_eq!(of(&sale, "600").len(), 2);
    assert!(has(of(&sale, "600"), &alpha, 6_000));
    assert!(has(of(&sale, "600"), &beta, 4_000));
    assert!(!has(of(&sale, "600"), &gamma, 10_000));

    let stored = portions(&world.handle, &format!("invoice:{}", kept.row.id)).await?;
    assert_eq!(of(&stored, "600").len(), 1);
    assert!(has(of(&stored, "600"), &gamma, 10_000));

    let expense = portions(&world.handle, "expense:claim-model").await?;
    assert_eq!(of(&expense, "770").len(), 1);
    assert!(has(of(&expense, "770"), &gamma, 10_000));
    Ok(())
}
