//! The EPC text on a euro invoice (spec 178, A45).
//!
//! The IBAN is the one live euro account, asked through the invoice's port.
//! The proof is the text the page carries, read back. The picture is not
//! scanned. Two live euro accounts, or none, print nothing.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_bank::banking;
use xlarge_module_bank::euro::{self, ONE_EURO};
use xlarge_module_bank::model::NewAccount;
use xlarge_module_invoice::epc::{self, Decoded};
use xlarge_module_invoice::model::{IdentityChange, Invoice, Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::{identity, invoices};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self as users, NewUser, Role};
use xlarge_platform::tenant;

const EURO: &str = "DE89370400440532013000";
const OTHER: &str = "DE44500105175407324931";

struct World {
    db: Db,
    ctx: Ctx,
    handle: Handle,
    token: String,
    customer: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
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
    users::migrate(&handle).await?;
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
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_bank::migrate(&handle).await?;
    users::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = users::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    xlarge_platform::entitlement::grant(&db, "acme", "bank", None, None).await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    xlarge_module_invoice::identity::set(
        &ctx,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": "1234567890" }))
            .expect("a seller"),
    )
    .await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Ada Kaya", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    Ok(World {
        db,
        ctx,
        handle,
        token: grant.token,
        customer,
    })
}

async fn account(world: &World, name: &str, iban: &str, currency: &str) -> Result<()> {
    account_in(&world.ctx, name, iban, currency).await
}

async fn account_in(ctx: &Ctx, name: &str, iban: &str, currency: &str) -> Result<()> {
    banking::add_account(
        ctx,
        NewAccount {
            name: name.into(),
            bank: "Test".into(),
            iban: iban.into(),
            currency: Some(currency.into()),
            ledger_account: "102".into(),
        },
    )
    .await?;
    Ok(())
}

async fn issued(world: &World, currency: Option<&str>, rate: Option<&str>) -> Result<Invoice> {
    issued_in(&world.ctx, &world.customer, currency, rate).await
}

async fn issued_in(
    ctx: &Ctx,
    customer: &str,
    currency: Option<&str>,
    rate: Option<&str>,
) -> Result<Invoice> {
    let draft = invoices::create(
        ctx,
        NewInvoice {
            partner: customer.to_string(),
            currency: currency.map(str::to_string),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(ctx.handle(), &draft.row.id).await?;
    invoices::issue(
        ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: rate.map(d),
        },
    )
    .await
}

fn payload_of(page: &serde_json::Value) -> Option<&str> {
    page.get("printed")
        .and_then(|printed| printed.get("qr"))
        .and_then(|value| value.as_str())
}

fn decoded(page: &serde_json::Value) -> Decoded {
    epc::decode(payload_of(page).expect("the payload text")).expect("an EPC credit transfer")
}

async fn archive(handle: &Handle, iban: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE bank_account SET archived = true, version = version + 1
             WHERE iban = $iban",
        )
        .bind(("iban", iban.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// A euro invoice prints the one live euro IBAN, the open amount and its
/// number. A lira invoice does not. Two euro accounts print nothing, and
/// archiving the second brings the first one back. The text is decoded; the
/// picture is not.
#[tokio::test]
async fn a_euro_invoice_prints_the_one_euro_account_as_text() -> Result<()> {
    epc::wire(&ONE_EURO);
    let world = ready().await?;
    account(&world, "Euro", EURO, "EUR").await?;

    let euro = issued(&world, Some("EUR"), Some("40")).await?;
    assert_eq!(euro.row.currency, "EUR");
    assert_eq!(euro.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(euro.open, d("120.00"));
    world
        .handle
        .conn()
        .query("UPDATE invoice_identity SET legal_name = NONE, version = version + 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let unnamed = invoices::sheet(&world.ctx, &euro.row.id, None).await?;
    assert!(payload_of(&unnamed).is_none(), "no seller name, so no code");

    identity::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({ "legalName": "Acme Lab" }))
            .expect("a change"),
    )
    .await?;
    let page = invoices::sheet(&world.ctx, &euro.row.id, None).await?;
    let found = decoded(&page);
    assert_eq!(found.name, "Acme Lab");
    assert_eq!(found.iban, EURO);
    assert_eq!(found.amount, "EUR120.00");
    assert_eq!(found.remittance, "EAR2026000000001");
    assert_eq!(page["printed"]["qrLabel"].as_str(), Some("invoice.qr.pay"));
    assert!(
        payload_of(&page)
            .expect("text")
            .starts_with("BCD\n002\n1\nSCT\n\n")
    );

    let lira = issued(&world, None, None).await?;
    assert_eq!(lira.row.currency, "TRY");
    let lira_page = invoices::sheet(&world.ctx, &lira.row.id, None).await?;
    assert!(
        payload_of(&lira_page).is_none(),
        "a lira invoice has no EPC code"
    );

    account(&world, "Other euro", OTHER, "EUR").await?;
    assert!(euro::one_euro_iban(&world.handle, "the").await?.is_none());
    let both = invoices::sheet(&world.ctx, &euro.row.id, None).await?;
    assert!(
        payload_of(&both).is_none(),
        "two euro accounts, so the page does not guess"
    );

    archive(&world.handle, OTHER).await?;
    assert_eq!(
        euro::one_euro_iban(&world.handle, "the").await?.as_deref(),
        Some(EURO)
    );
    let again = invoices::sheet(&world.ctx, &euro.row.id, None).await?;
    assert_eq!(decoded(&again).iban, EURO);
    Ok(())
}

/// A euro invoice prints the euro account of its own company.
/// The owner belongs to both companies. While South has no euro
/// account, South's invoice prints no code: the other company's IBAN would
/// send South's customer's money to another legal company. Once each company
/// holds one euro account, each invoice prints its own, read by a person
/// working in either company.
#[tokio::test]
async fn a_euro_invoice_prints_its_own_companys_account() -> Result<()> {
    epc::wire(&ONE_EURO);
    let world = ready().await?;
    identity::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({ "legalName": "Acme Lab" }))
            .expect("a change"),
    )
    .await?;
    account(&world, "Euro", EURO, "EUR").await?;
    let home = issued(&world, Some("EUR"), Some("40")).await?;

    let user = world.ctx.principal().user.clone();
    let session = world.ctx.principal().session.clone().expect("a session");
    users::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let reopened = Ctx::open(&world.db, &Store::in_memory(), "acme", &world.token).await?;
    let session = reopened.principal().session.clone().expect("a session");
    users::set_current_company(&world.handle, &session, &user, "south").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &world.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let theirs = issued_in(&south, &world.customer, Some("EUR"), Some("40")).await?;
    assert_eq!(
        xlarge_module_invoice::published::company_of(south.handle(), &theirs.row.id).await?,
        "south"
    );

    let page = invoices::sheet(&south, &theirs.row.id, None).await?;
    assert!(
        payload_of(&page).is_none(),
        "South has no euro account, so its invoice prints no other company's IBAN"
    );

    account_in(&south, "South euro", OTHER, "EUR").await?;
    let page = invoices::sheet(&south, &theirs.row.id, None).await?;
    assert_eq!(
        decoded(&page).iban,
        OTHER,
        "South's invoice, South's account"
    );
    let page = invoices::sheet(&south, &home.row.id, None).await?;
    assert_eq!(
        decoded(&page).iban,
        EURO,
        "the first company's invoice, its account"
    );
    let open = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let page = invoices::sheet(&open, &theirs.row.id, None).await?;
    assert_eq!(decoded(&page).iban, OTHER, "the same from the open handle");
    Ok(())
}

#[tokio::test]
async fn a_euro_invoice_keeps_its_account_after_bank_is_off() -> Result<()> {
    epc::wire(&ONE_EURO);
    let world = ready().await?;
    account(&world, "Euro", EURO, "EUR").await?;
    let euro = issued(&world, Some("EUR"), Some("40")).await?;
    let before = invoices::sheet(&world.ctx, &euro.row.id, None).await?;
    assert_eq!(decoded(&before).iban, EURO);
    xlarge_platform::entitlement::revoke(&world.db, "acme", "bank").await?;
    let ctx = Ctx::open(&world.db, &Store::in_memory(), "acme", &world.token).await?;
    let after = invoices::sheet(&ctx, &euro.row.id, None).await?;
    assert_eq!(payload_of(&after), payload_of(&before));
    Ok(())
}
