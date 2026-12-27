//! A settlement of a formula-taxed invoice pays the amount the invoice asks
//! for, and the database takes it: its `owed` is the
//! invoice's own arithmetic, so the payment is not refused and nothing is
//! left owed.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_module_payment::engine;
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_module_tax::model::NewRecord;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

const PASSWORD: &str = "a long enough password";

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

#[tokio::test]
async fn a_formula_taxed_invoice_settled_in_full_is_paid() -> Result<()> {
    let db = Db::in_memory().await?;
    let key = "acme";
    tenant::create(
        &db,
        NewTenant {
            key: key.into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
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
    xlarge_module_invoice::seed(&handle).await?;
    for module in ["payment", "partners", "sales", "invoice"] {
        xlarge_platform::entitlement::grant(&db, key, module, None, None).await?;
    }
    identity::create_user(
        &handle,
        NewUser {
            email: format!("owner@{key}.test"),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    plan::keep(
        &db,
        key,
        Draft {
            plan: "standart".into(),
            paid_until: None,
            kept_app: None,
            grandfathered: false,
            trial_started: Some("2026-01-01".into()),
            trial_ends: Some("2099-01-01".into()),
            language: Some("en".into()),
            readonly_until: None,
            warned_23: false,
            warned_28: false,
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, &format!("owner@{key}.test"), PASSWORD).await?;
    let owner = Ctx::open(&db, &Store::in_memory(), key, &grant.token).await?;
    settings::save(
        &owner,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    // A rate of 20 per cent whose amount is a formula: 30 per cent of the net.
    xlarge_module_tax::actions::create(
        &handle,
        NewRecord {
            code: "THIRTY".into(),
            name: "THIRTY".into(),
            rate: d("20"),
            side: "sale".into(),
            declaration_tag: None,
            formula: Some("base * 30 / 100".into()),
        },
    )
    .await?;
    xlarge_module_invoice::identity::set(
        &owner,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    let draft = invoices::create(
        &owner,
        NewInvoice {
            partner: customer,
            currency: None,
            payment_days: Some(30),
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &owner,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("1000"),
            discount: None,
            vat_code: "THIRTY".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&handle, &draft.row.id).await?;
    let issued = invoices::issue(
        &owner,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    assert_eq!(issued.open, d("1300.00"));
    let opened = engine::begin(&owner, "demo", "invoice", &issued.row.id, 130_000, "TRY").await?;
    handle
        .conn()
        .query(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', fee_kurus = 0, version = version + 1",
        )
        .bind(("id", opened.id.clone()))
        .await?
        .check()?;
    let done = engine::collect(&owner, &opened.id).await?;
    assert_eq!(done.state, "done");
    let paid = invoices::get(&handle, &issued.row.id).await?;
    assert_eq!(
        paid.payments.len(),
        1,
        "the settlement is recorded on the invoice"
    );
    assert_eq!(
        (paid.open, paid.payment_state.as_str()),
        (d("0.00"), "paid")
    );
    let mut response = handle
        .conn()
        .query("SELECT VALUE owed FROM type::record('invoice', $id)")
        .bind(("id", issued.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let owed: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    assert_eq!(
        owed,
        Some(d("0.00")),
        "nothing is left owed in the database"
    );
    Ok(())
}
