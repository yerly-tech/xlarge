//! The counter sale (spec 088): every rule with a test that tries to break it.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_pos::counter;
use xlarge_module_pos::model::{
    Closing, Discounting, LineGone, NewLine, NewQuickKey, NewSale, NewSession, NewTill, Paying,
    PinSet, QuickKeyFilter, QuickKeyGone, Reversing, SettingCourse, Signing, TillChange,
};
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
    pub(crate) owner: Ctx,
    pub(crate) clerk: Ctx,
    pub(crate) till: String,
}

pub(crate) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn person(db: &Db, handle: &Handle, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: match role {
                Role::Owner => "Store owner",
                _ => "Cashier",
            }
            .into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

pub(crate) async fn ready() -> Result<World> {
    ready_in("TRY").await
}

pub(crate) async fn ready_in(currency: &str) -> Result<World> {
    stocked(currency, None).await
}

pub(crate) async fn stocked(currency: &str, lot: Option<String>) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: Some(currency.into()),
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_accounting::posting::seed(&handle).await?;
    xlarge_module_pos::migrate(&handle).await?;
    xlarge_module_pos::extend(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "pos", Some("a test".into()), None).await?;
    let owner = person(&db, &handle, "owner@example.com", Role::Owner).await?;
    let clerk = person(&db, &handle, "clerk@example.com", Role::Operator).await?;
    let product = xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    xlarge_module_sales::actions::set_price(
        &owner,
        serde_json::from_value(json!({
            "id": format!("product:{}", product.id), "price": "100", "vat": "KDV20"
        }))
        .expect("a price"),
    )
    .await?;
    if lot.is_some() {
        handle
            .conn()
            .query("UPDATE product SET stock_lot_tracked=true, version += 1 WHERE sku='PAPER'")
            .await?
            .check()?;
    }
    // Five on the shelf at 40.00 each: what a sale's cost is read at.
    xlarge_module_stock::published::receive(
        &handle,
        &owner.principal().user,
        xlarge_module_stock::published::Receiving {
            sku: "PAPER".into(),
            lot,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d("5"),
            unit: None,
            value: d("200"),
            reference: "R-1".into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await?;
    let till = counter::add_till(
        &handle,
        NewTill {
            name: "Front counter".into(),
            shelf: "STOCK".into(),
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?
    .id;
    counter::open_session(
        &owner,
        NewSession {
            till: till.clone(),
            opening_cash: Some(d("0")),
            pin: None,
        },
    )
    .await?;
    Ok(World {
        db,
        handle,
        owner,
        clerk,
        till,
    })
}

pub(crate) fn code(err: &AppError) -> &str {
    err.code.as_str()
}

async fn count_sales(handle: &Handle) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("RETURN count(SELECT id FROM pos_sale)")
        .await
        .map_err(AppError::from)?;
    Ok(response
        .take::<Option<i64>>(0)
        .map_err(AppError::from)?
        .unwrap_or(0))
}

pub(crate) async fn on_the_shelf(handle: &Handle) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_move
                 WHERE location = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0]);",
        )
        .await
        .map_err(AppError::from)?;
    let found: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// What the books were told, kept as the ledger's subscriber keeps it, then
/// posted: the lines of one document's entry.
async fn posted(world: &World, document: &str) -> Result<Vec<(String, Decimal, Decimal)>> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    let payloads: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    for payload in payloads {
        xlarge_module_accounting::intake::keep(&world.owner, &payload).await?;
    }
    xlarge_module_accounting::posting::run(&world.owner).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE document = $document AND (ledger ?? 'VUK') = 'VUK'")
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let Some(id) = ids.first() else {
        return Ok(Vec::new());
    };
    let entry = xlarge_module_accounting::ledger::entry(&world.handle, id).await?;
    Ok(entry
        .lines
        .into_iter()
        .map(|line| (line.account, line.debit, line.credit))
        .collect())
}

pub(crate) async fn a_sale_of(world: &World, qty: &str) -> Result<xlarge_module_pos::model::Sale> {
    let sale = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d(qty),
            price: None,
        },
    )
    .await
}

#[tokio::test]
async fn a_cash_and_card_sale_leaves_the_shelf_and_posts_one_balanced_entry_each() -> Result<()> {
    let world = ready().await?;
    let draft = a_sale_of(&world, "3").await?;
    // invariant 1048: the total is its lines': 3 × 100 + 20 % VAT.
    assert_eq!(
        (draft.net, draft.vat, draft.gross),
        (d("300.00"), d("60.00"), d("360.00"))
    );
    let refused = counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(d("100")),
            card: Some(d("100")),
            transfer: None,
        },
    )
    .await
    .expect_err("not paid");
    assert_eq!(code(&refused), "pos.not_paid");
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(d("200")),
            card: Some(d("160")),
            transfer: None,
        },
    )
    .await?;
    assert_eq!(sold.row.state, "completed");
    assert_eq!(sold.row.code.as_deref(), Some("SAT-2026-0001"));
    assert_eq!(sold.row.change, Some(d("0")));
    // The old system's rule 1060: the goods left the shelf when it was completed.
    assert_eq!(on_the_shelf(&world.handle).await?, d("2"));
    // The old system's rule 898: the cash half and the card half, each balanced.
    let cash = posted(&world, &format!("pos_sale:{}:cash", draft.row.id)).await?;
    let (debit, credit) = cash
        .iter()
        .fold((Decimal::ZERO, Decimal::ZERO), |(dr, cr), (_, d, c)| {
            (dr + d, cr + c)
        });
    assert_eq!(debit, credit, "{cash:?}");
    assert!(
        cash.contains(&("100".into(), d("200.00"), d("0"))),
        "{cash:?}"
    );
    assert!(
        cash.iter()
            .any(|(account, _, credit)| account == "391" && *credit > Decimal::ZERO)
    );
    let card = posted(&world, &format!("pos_sale:{}:card", draft.row.id)).await?;
    assert!(
        card.contains(&("108".into(), d("160.00"), d("0"))),
        "{card:?}"
    );
    let revenue: Decimal = cash
        .iter()
        .chain(card.iter())
        .filter(|(account, _, _)| account == "600")
        .map(|(_, _, credit)| *credit)
        .sum();
    let vat: Decimal = cash
        .iter()
        .chain(card.iter())
        .filter(|(account, _, _)| account == "391")
        .map(|(_, _, credit)| *credit)
        .sum();
    assert_eq!((revenue, vat), (d("300.00"), d("60.00")));
    // A completed sale is never edited.
    let edited = counter::add_line(
        &world.clerk,
        NewLine {
            id: sold.row.id.clone(),
            version: sold.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await
    .expect_err("completed");
    assert_eq!(code(&edited), "pos.not_a_draft");
    Ok(())
}

#[tokio::test]
async fn a_sale_the_shelf_cannot_cover_leaves_the_shelf_as_it_was() -> Result<()> {
    let world = ready().await?;
    let sale = a_sale_of(&world, "2").await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("10"),
            price: None,
        },
    )
    .await?;
    // invariant 243
    // invariant 256
    // Five on the shelf, twelve asked for.
    let refused = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("2000")),
            card: None,
            transfer: None,
        },
    )
    .await
    .expect_err("short");
    assert!(refused.code.starts_with("stock."), "{refused:?}");
    assert_eq!(
        on_the_shelf(&world.handle).await?,
        d("5"),
        "the first line was put back"
    );
    let now = counter::sale(&world.clerk, &sale.row.id).await?;
    assert_eq!(now.row.state, "failed");
    assert_eq!(
        now.row.code.as_deref(),
        Some("SAT-2026-0001"),
        "its number is kept"
    );
    Ok(())
}

#[tokio::test]
async fn only_a_manager_sells_at_another_price_and_reverses_a_sale_with_a_reason() -> Result<()> {
    let world = ready().await?;
    let sale = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let refused = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: Some(d("80")),
        },
    )
    .await
    .expect_err("the list's price");
    assert_eq!(code(&refused), "pos.price_is_the_list_s");
    let sale = counter::add_line(
        &world.owner,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: Some(d("80")),
        },
    )
    .await?;
    assert_eq!(sale.views[0].line.list_price, d("100"));
    assert_eq!(sale.views[0].line.price, d("80"));
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let sale = counter::remove_line(
        &world.clerk,
        LineGone {
            id: sale.row.id.clone(),
            version: sale.row.version,
            position: 2,
        },
    )
    .await?;
    assert_eq!(sale.views.len(), 1);
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("100")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    assert_eq!(sold.row.change, Some(d("4.00")), "96.00 paid with 100");
    assert_eq!(on_the_shelf(&world.handle).await?, d("4"));
    let refused = counter::reverse(
        &world.owner,
        Reversing {
            id: sold.row.id.clone(),
            version: sold.row.version,
            reason: " ".into(),
        },
    )
    .await
    .expect_err("a reason");
    assert_eq!(code(&refused), "pos.reason_needed");
    let reversed = counter::reverse(
        &world.owner,
        Reversing {
            id: sold.row.id.clone(),
            version: sold.row.version,
            reason: "Wrong product".into(),
        },
    )
    .await?;
    assert_eq!(reversed.row.state, "reversed");
    assert_eq!(
        on_the_shelf(&world.handle).await?,
        d("5"),
        "back on the shelf"
    );
    let back = posted(&world, &format!("pos_sale:{}:cash_back", sold.row.id)).await?;
    assert!(
        back.contains(&("100".into(), d("0"), d("96.00"))),
        "{back:?}"
    );
    let day = counter::day(&world.clerk, Default::default()).await?;
    assert_eq!(day.sales, 0, "a reversed sale is not today's takings");
    Ok(())
}

fn values_of(printed: &serde_json::Value, key: &str) -> Vec<String> {
    printed["printed"][key]
        .as_array()
        .expect("lines")
        .iter()
        .map(|line| line["value"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The receipt names the sale, the totals and the VAT by rate, and the
/// workspace's fiscal identity only where invoicing is on (spec 088).
#[tokio::test]
async fn a_receipt_names_the_sale_its_totals_and_the_vat_by_rate() -> Result<()> {
    let world = ready().await?;
    let draft = a_sale_of(&world, "3").await?;
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(d("200")),
            card: Some(d("160")),
            transfer: None,
        },
    )
    .await?;
    let bare = counter::receipt(&world.owner, &sold.row.id).await?;
    let heading = values_of(&bare, "heading");
    let code = sold.row.code.clone().expect("a number");
    assert!(heading.contains(&code), "{heading:?}");
    assert!(
        !heading.iter().any(|value| value.contains("1234567890")),
        "no fiscal identity before it is set: {heading:?}"
    );
    let closing = values_of(&bare, "closing");
    assert!(closing.iter().any(|value| value == "300.00"), "{closing:?}");
    assert!(
        closing.iter().any(|value| value == "20% 60.00"),
        "{closing:?}"
    );
    assert!(
        closing.iter().any(|value| value == "360.00 TRY"),
        "{closing:?}"
    );

    xlarge_platform::entitlement::grant_in(
        &world.owner.platform().await?,
        "acme",
        "invoice",
        None,
        None,
    )
    .await?;
    xlarge_module_invoice::identity::set(
        &world.owner,
        serde_json::from_value(json!({
            "legalName": "Acme Lab",
            "taxNumber": "1234567890",
        }))
        .expect("an identity"),
    )
    .await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert!(owner.workspace_has("invoice"));
    let named = counter::receipt(&owner, &sold.row.id).await?;
    let heading = values_of(&named, "heading");
    assert!(heading.contains(&code), "{heading:?}");
    assert!(
        heading.iter().any(|value| value == "Acme Lab"),
        "{heading:?}"
    );
    assert!(
        heading.iter().any(|value| value == "1234567890"),
        "{heading:?}"
    );
    Ok(())
}

fn money(amount: Decimal) -> Decimal {
    let mut amount = amount;
    amount.rescale(2);
    amount
}

async fn journal_rows(handle: &Handle, document: &str) -> Result<usize> {
    let mut response = handle
        .conn()
        .query(
            "SELECT count() AS n FROM journal_entry
             WHERE document = $document AND source = 'posting' AND (ledger ?? 'VUK') = 'VUK' GROUP ALL",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let counted: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(counted.and_then(|row| row["n"].as_u64()).unwrap_or(0) as usize)
}

/// An invoice from a sale is a paid e-Archive draft, the posting run adds
/// nothing for it, and a second invoice for the same sale is refused
/// (spec 088, decision 7).
#[tokio::test]
async fn an_invoice_from_a_sale_is_a_paid_e_archive_draft_posted_once() -> Result<()> {
    let world = ready().await?;
    let customer = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?;
    let sale = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: Some(customer.id.clone()),
        },
    )
    .await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("3"),
            price: None,
        },
    )
    .await?;
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("200")),
            card: Some(d("160")),
            transfer: None,
        },
    )
    .await?;
    assert!(!counter::sale(&world.clerk, &sold.row.id).await?.invoiceable);
    let refused = counter::invoice(&world.clerk, &sold.row.id)
        .await
        .expect_err("invoicing is off");
    assert_eq!(refused.code, "pos.no_invoice");

    xlarge_platform::entitlement::grant_in(
        &world.owner.platform().await?,
        "acme",
        "invoice",
        None,
        None,
    )
    .await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert!(counter::sale(&owner, &sold.row.id).await?.invoiceable);

    sale_buttons(&owner, &sold.row.id, &[("invoice", true)]).await?;
    let made = counter::invoice(&owner, &sold.row.id).await?;
    assert_eq!(made.profile, "earsiv");
    assert!(made.paid);
    let invoice = xlarge_module_invoice::invoices::get(&world.handle, &made.invoice).await?;
    assert_eq!(invoice.row.state, "draft");
    assert_eq!(invoice.row.profile.as_deref(), Some("earsiv"));
    assert_eq!(invoice.payment_state, "paid");
    assert!(invoice.open.is_zero(), "{}", invoice.open);
    assert_eq!(money(invoice.gross), d("360.00"));
    assert_eq!(money(invoice.net), d("300.00"));
    assert_eq!(money(invoice.vat), d("60.00"));
    assert_eq!(invoice.lines.len(), 1);
    assert_eq!(invoice.lines[0].row.product.as_deref(), Some("PAPER"));
    assert_eq!(money(invoice.lines[0].row.qty), d("3.00"));

    let mut owed = world
        .handle
        .conn()
        .query("SELECT owed FROM type::record('invoice', $id)")
        .bind(("id", made.invoice.clone()))
        .await
        .map_err(AppError::from)?;
    let owed: Vec<serde_json::Value> = owed.take(0).map_err(AppError::from)?;
    let raw = match owed.first().and_then(|row| row.get("owed")) {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    };
    let parsed: Decimal = raw.parse().unwrap_or_else(|_| d("1"));
    assert!(parsed.is_zero(), "owed {raw}");

    let cash = posted(&world, &format!("pos_sale:{}:cash", sold.row.id)).await?;
    assert!(!cash.is_empty(), "the sale is in the journal");
    xlarge_module_invoice::identity::set(
        &owner,
        serde_json::from_value(
            serde_json::json!({ "legalName": "Acme", "taxNumber": "1234567890" }),
        )
        .expect("an identity"),
    )
    .await?;
    let issued = xlarge_module_invoice::invoices::issue(
        &owner,
        xlarge_module_invoice::model::Issuing {
            id: invoice.row.id.clone(),
            version: invoice.row.version,
            rate: None,
        },
    )
    .await?;
    assert_eq!(issued.row.state, "issued");
    assert_eq!(issued.row.profile.as_deref(), Some("earsiv"));
    assert_eq!(issued.payment_state, "paid");
    assert!(issued.open.is_zero());
    xlarge_module_accounting::posting::run(&owner).await?;
    assert_eq!(
        journal_rows(&world.handle, &format!("invoice:{}", made.invoice)).await?,
        0,
        "the invoice is not posted again"
    );
    assert_eq!(
        journal_rows(&world.handle, &format!("pos_sale:{}:cash", sold.row.id)).await?,
        1
    );

    sale_buttons(&owner, &sold.row.id, &[("invoice", false)]).await?;
    let again = counter::invoice(&owner, &sold.row.id).await;
    assert_eq!(
        again.expect_err("one invoice").code,
        "pos.sale_has_an_invoice"
    );
    // Many invoices name no sale: the unique index skips none (ADR 0014).
    let plain = |partner: &str| xlarge_module_invoice::model::NewInvoice {
        partner: partner.to_string(),
        currency: None,
        payment_days: None,
        note: None,
    };
    let first = xlarge_module_invoice::invoices::create(&owner, plain(&customer.id)).await?;
    let second = xlarge_module_invoice::invoices::create(&owner, plain(&customer.id)).await?;
    assert_ne!(first.row.id, second.row.id);

    let bare = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let bare = counter::add_line(
        &world.clerk,
        NewLine {
            id: bare.row.id.clone(),
            version: bare.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let bare = counter::complete(
        &world.clerk,
        Paying {
            id: bare.row.id.clone(),
            version: bare.row.version,
            cash: Some(bare.gross),
            card: None,
            transfer: None,
        },
    )
    .await?;
    assert!(!counter::sale(&owner, &bare.row.id).await?.invoiceable);
    sale_buttons(&owner, &bare.row.id, &[("invoice", false)]).await?;
    let no_customer = counter::invoice(&owner, &bare.row.id).await;
    assert_eq!(no_customer.expect_err("a customer").code, "pos.no_customer");

    let registered = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "E Fatura A.S.", "kind": "customer", "taxNumber": "10000000146",
        }))
        .expect("a partner"),
    )
    .await?;
    xlarge_module_invoice::identity::set_partner_fiscal(
        &owner,
        xlarge_module_invoice::model::PartnerFiscalChange {
            id: registered.id.clone(),
            version: 0,
            e_invoice: Some(true),
            e_despatch: None,
            e_profile: None,
            tax_office: None,
            country: None,
            fiscal_position: None,
        },
    )
    .await?;
    let marked = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: Some(registered.id),
        },
    )
    .await?;
    let marked = counter::add_line(
        &world.clerk,
        NewLine {
            id: marked.row.id.clone(),
            version: marked.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let marked = counter::complete(
        &world.clerk,
        Paying {
            id: marked.row.id.clone(),
            version: marked.row.version,
            cash: Some(marked.gross),
            card: None,
            transfer: None,
        },
    )
    .await?;
    sale_buttons(&owner, &marked.row.id, &[("invoice", false)]).await?;
    let not_archive = counter::invoice(&owner, &marked.row.id).await;
    assert_eq!(
        not_archive.expect_err("e-invoice").code,
        "invoice.not_earsiv"
    );
    Ok(())
}

/// A discounted sale has an e-Archive invoice that says what the customer
/// paid; the receipt, the Z report, the payment and the ledger say the same
/// amount (spec 088, spec 200).
#[tokio::test]
async fn a_discounted_sales_invoice_receipt_z_payment_and_ledger_agree() -> Result<()> {
    let world = ready().await?;
    let customer = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?;
    let till = counter::till(&world.handle, &world.till).await?;
    counter::change_till(
        &world.handle,
        TillChange {
            id: till.id.clone(),
            version: Some(till.version),
            name: None,
            active: None,
            discount_limit: Some(d("100")),
            discount_percent: Some(d("10")),
            discount_product: None,
            sms_template: None,
        },
    )
    .await?;

    let sale = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: Some(customer.id.clone()),
        },
    )
    .await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    // Ten per cent off the line, then ten per cent off the receipt: 81.00 net,
    // 16.20 VAT. A loyalty code then takes 5.00 off the gross.
    counter::discount(
        &world.clerk,
        Discounting {
            id: sale.row.id.clone(),
            version: sale.row.version,
            scope: "line".into(),
            position: Some(1),
            percent: Some(d("10")),
        },
    )
    .await?;
    let sale = counter::sale(&world.clerk, &sale.row.id).await?;
    counter::discount(
        &world.clerk,
        Discounting {
            id: sale.row.id.clone(),
            version: sale.row.version,
            scope: "receipt".into(),
            position: None,
            percent: Some(d("10")),
        },
    )
    .await?;
    let sale = counter::sale(&world.clerk, &sale.row.id).await?;
    world
        .handle
        .guarded(xlarge_module_pos::published::loyalty_discount_statement())
        .bind("document", sale.row.id.clone())
        .bind("amount", 500i64)
        .run()
        .await?;
    let sale = counter::sale(&world.clerk, &sale.row.id).await?;
    assert_eq!(
        (sale.net, sale.vat, sale.gross),
        (d("76.83"), d("15.37"), d("92.20"))
    );

    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("100")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    assert_eq!(sold.due, d("92.20"));
    assert_eq!(sold.row.change, Some(d("7.80")));

    xlarge_platform::entitlement::grant_in(
        &world.owner.platform().await?,
        "acme",
        "invoice",
        None,
        None,
    )
    .await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;

    let made = counter::invoice(&owner, &sold.row.id).await?;
    let invoice = xlarge_module_invoice::invoices::get(&world.handle, &made.invoice).await?;
    assert_eq!(money(invoice.net), d("76.83"));
    assert_eq!(money(invoice.vat), d("15.37"));
    assert_eq!(money(invoice.gross), d("92.20"));
    assert!(invoice.open.is_zero(), "{}", invoice.open);
    assert_eq!(money(invoice.paid), d("92.20"));
    assert_eq!(invoice.payment_state, "paid");

    let printed = counter::receipt(&owner, &sold.row.id).await?;
    let closing = values_of(&printed, "closing");
    assert!(
        closing.iter().any(|value| value == "92.20 TRY"),
        "{closing:?}"
    );

    let session = counter::current_session(&owner, &world.till)
        .await?
        .expect("an open session");
    let z = counter::close_session(
        &owner,
        Closing {
            id: session.row.id.clone(),
            version: session.row.version,
            counted_cash: d("92.20"),
            pin: None,
        },
    )
    .await?;
    assert_eq!(
        (money(z.z.net), money(z.z.vat), money(z.z.gross)),
        (d("76.83"), d("15.37"), d("92.20"))
    );

    let cash = posted(&world, &format!("pos_sale:{}:cash", sold.row.id)).await?;
    assert!(
        cash.contains(&("100".into(), d("92.20"), d("0"))),
        "{cash:?}"
    );
    assert!(
        cash.contains(&("600".into(), d("0"), d("76.83"))),
        "{cash:?}"
    );
    assert!(
        cash.contains(&("391".into(), d("0"), d("15.37"))),
        "{cash:?}"
    );
    Ok(())
}

/// A till session (spec 178, A46): opened with counted cash, its sales, a
/// close over the counted drawer, one difference posted, and a Z report that
/// cannot change.
#[tokio::test]
async fn a_session_opens_with_cash_and_closes_to_a_z_report_that_cannot_change() -> Result<()> {
    let world = ready().await?;
    let again = counter::open_session(
        &world.owner,
        NewSession {
            till: world.till.clone(),
            opening_cash: Some(d("0")),
            pin: None,
        },
    )
    .await;
    assert_eq!(
        again.expect_err("one open session").code,
        "pos.session_open"
    );

    let first = a_sale_of(&world, "3").await?;
    let first = counter::complete(
        &world.clerk,
        Paying {
            id: first.row.id.clone(),
            version: first.row.version,
            cash: Some(d("400")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    let second = a_sale_of(&world, "1").await?;
    let second = counter::complete(
        &world.clerk,
        Paying {
            id: second.row.id.clone(),
            version: second.row.version,
            cash: Some(d("120")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    let session = counter::current_session(&world.owner, &world.till)
        .await?
        .expect("an open session");
    assert_eq!(session.row.state, "open");
    assert_eq!(session.cash, d("480.00"));
    let taken = counter::session(&world.owner, &session.row.id).await?;
    assert_eq!(taken.row.receipts, Some(2));
    assert_eq!(taken.gross, d("480.00"));

    let z = counter::close_session(
        &world.owner,
        Closing {
            id: session.row.id.clone(),
            version: session.row.version,
            counted_cash: d("470"),
            pin: None,
        },
    )
    .await?;
    assert_eq!(z.z.receipts, 2);
    assert_eq!(z.z.first_code.as_deref(), Some("SAT-2026-0001"));
    assert_eq!(z.z.last_code.as_deref(), Some("SAT-2026-0002"));
    assert_eq!(
        (z.z.gross, z.z.net, z.z.vat),
        (d("480.00"), d("400.00"), d("80.00"))
    );
    assert_eq!(z.z.expected_cash, d("480.00"));
    assert_eq!(z.z.counted_cash, d("470.00"));
    assert_eq!(z.z.difference, d("-10.00"), "short by ten");
    assert!(
        z.z.methods
            .iter()
            .any(|method| method.method == "cash" && method.amount == d("480.00")),
        "{:?}",
        z.z.methods
    );
    assert!(
        z.z.rates
            .iter()
            .any(|rate| rate.rate == d("20") && rate.net == d("400.00") && rate.vat == d("80.00")),
        "{:?}",
        z.z.rates
    );
    // The shortfall is posted once, as the ledger's 197 against the till.
    let short = posted(
        &world,
        &format!("pos_session:{}:difference", session.row.id),
    )
    .await?;
    assert!(
        short.contains(&("197".into(), d("10.00"), d("0"))),
        "{short:?}"
    );
    assert!(
        short.contains(&("100".into(), d("0"), d("10.00"))),
        "{short:?}"
    );
    let again = posted(
        &world,
        &format!("pos_session:{}:difference", session.row.id),
    )
    .await?;
    assert_eq!(again, short, "a second run changes nothing");
    assert_eq!(
        journal_rows(
            &world.handle,
            &format!("pos_session:{}:difference", session.row.id)
        )
        .await?,
        1,
        "the difference is posted once"
    );

    // Closed is final: the session and its Z report refuse every change.
    let changed = world
        .handle
        .guarded("UPDATE type::record('pos_session', $id) SET counted_cash = 999dec")
        .bind("id", session.row.id.clone())
        .run()
        .await
        .err()
        .expect("closed");
    assert_eq!(changed.code, "pos.session_closed");
    let zed = world
        .handle
        .guarded(
            "UPDATE pos_z SET first_code = 'X' WHERE session_id = type::record('pos_session', $id)",
        )
        .bind("id", session.row.id.clone())
        .run()
        .await
        .err()
        .expect("kept");
    assert_eq!(zed.code, "pos.z_is_kept");
    let closed = counter::close_session(
        &world.owner,
        Closing {
            id: session.row.id.clone(),
            version: z.session.version,
            counted_cash: d("470"),
            pin: None,
        },
    )
    .await;
    assert_eq!(closed.expect_err("closed").code, "pos.session_closed");
    let after = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await;
    assert_eq!(
        after.expect_err("no open session").code,
        "pos.no_open_session"
    );
    // The close frees the till for a new session, one at a time still.
    let reopened = counter::open_session(
        &world.owner,
        NewSession {
            till: world.till.clone(),
            opening_cash: Some(d("20")),
            pin: None,
        },
    )
    .await?;
    assert_eq!(reopened.row.state, "open");
    assert_eq!(reopened.row.opening_cash, d("20.00"));
    assert_eq!(first.row.state, "completed");
    assert_eq!(second.row.state, "completed");
    Ok(())
}

/// The close screen was opened before a sale somebody else rang: it closes
/// with that sale in its figures. A second press is told it is closed.
#[tokio::test]
async fn a_session_closes_from_a_screen_older_than_its_last_sale() -> Result<()> {
    let world = ready().await?;
    let screen = counter::current_session(&world.owner, &world.till)
        .await?
        .expect("an open session");
    let closing = |version| Closing {
        id: screen.row.id.clone(),
        version,
        counted_cash: d("120"),
        pin: None,
    };
    let sale = a_sale_of(&world, "1").await?;
    counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("120")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    sale_buttons(
        &world.owner,
        &sale.row.id,
        &[("reverse", true), ("sms", false)],
    )
    .await?;
    let unread = counter::close_session(&world.owner, closing(screen.row.version + 9)).await;
    assert_eq!(unread.expect_err("no such version").code, "pos.stale");
    let z = counter::close_session(&world.owner, closing(screen.row.version)).await?;
    sale_buttons(
        &world.owner,
        &sale.row.id,
        &[("reverse", false), ("receipt", true), ("receipt_a4", true)],
    )
    .await?;
    assert_eq!((z.z.receipts, z.z.gross), (1, d("120.00")));
    assert_eq!(z.z.difference, d("0.00"));
    let again = counter::close_session(&world.owner, closing(screen.row.version)).await;
    assert_eq!(again.expect_err("closed").code, "pos.session_closed");
    Ok(())
}

/// The cashier counts more than the sales said: the over is posted as the
/// till's own entry, and the difference keeps its sign.
#[tokio::test]
async fn a_session_can_close_over_the_count_and_posts_the_surplus_once() -> Result<()> {
    let world = ready().await?;
    let session = counter::current_session(&world.owner, &world.till)
        .await?
        .expect("an open session");
    let z = counter::close_session(
        &world.owner,
        Closing {
            id: session.row.id.clone(),
            version: session.row.version,
            counted_cash: d("5"),
            pin: None,
        },
    )
    .await?;
    assert_eq!(z.z.receipts, 0);
    assert_eq!(z.z.difference, d("5.00"));
    assert!(z.z.first_code.is_none());
    let over = posted(
        &world,
        &format!("pos_session:{}:difference", session.row.id),
    )
    .await?;
    assert!(
        over.contains(&("100".into(), d("5.00"), d("0"))),
        "{over:?}"
    );
    assert!(
        over.contains(&("397".into(), d("0"), d("5.00"))),
        "{over:?}"
    );
    Ok(())
}

/// A sale whose invoice link fails is answered with that refusal even when the
/// draft cannot be dropped; the leftover is named in the log (design rule 7).
#[tokio::test]
async fn an_invoice_whose_link_fails_is_answered_even_when_its_draft_cannot_be_dropped()
-> Result<()> {
    let world = ready().await?;
    let customer = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
        }))
        .expect("a partner"),
    )
    .await?;
    let sale = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: Some(customer.id.clone()),
        },
    )
    .await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("120")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant_in(
        &world.owner.platform().await?,
        "acme",
        "invoice",
        None,
        None,
    )
    .await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;

    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_invoice_link ON TABLE invoice
             WHEN $event = 'UPDATE' AND $after.pos_sale != NONE
             THEN { THROW '{\"code\":\"test.refused\"}' };
             DEFINE EVENT OVERWRITE test_refuses_invoice_delete ON TABLE invoice
             WHEN $event = 'DELETE' THEN { THROW '{\"code\":\"test.refused\"}' };",
        )
        .await?
        .check()?;

    let refused = counter::invoice(&owner, &sold.row.id)
        .await
        .expect_err("the link to the sale fails");
    assert!(!refused.code.is_empty());

    let mut response = world
        .handle
        .conn()
        .query("SELECT count() FROM invoice GROUP ALL")
        .await?;
    let counted: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(counted[0]["count"], 1, "the refused cleanup left the draft");
    Ok(())
}

/// A split payment: cash, card and transfer add up to the total, the books get
/// one entry for each, and only the cash may be more than its share (spec 178,
/// A47).
#[tokio::test]
async fn a_split_payment_adds_up_and_its_three_halves_are_posted() -> Result<()> {
    let world = ready().await?;
    let draft = a_sale_of(&world, "3").await?;
    // The card and the transfer never exceed the total.
    let refused = counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(d("0")),
            card: Some(d("200")),
            transfer: Some(d("200")),
        },
    )
    .await
    .expect_err("more than the total");
    assert_eq!(code(&refused), "pos.card_over_the_total");
    // The three must cover it.
    let refused = counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(d("200")),
            card: Some(d("100")),
            transfer: Some(d("50")),
        },
    )
    .await
    .expect_err("ten short");
    assert_eq!(code(&refused), "pos.not_paid");
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(d("200")),
            card: Some(d("100")),
            transfer: Some(d("60")),
        },
    )
    .await?;
    assert_eq!(
        (sold.row.cash, sold.row.card, sold.row.transfer),
        (Some(d("200")), Some(d("100")), Some(d("60")))
    );
    assert_eq!(sold.row.change, Some(d("0")));
    let cash = posted(&world, &format!("pos_sale:{}:cash", draft.row.id)).await?;
    let card = posted(&world, &format!("pos_sale:{}:card", draft.row.id)).await?;
    let transfer = posted(&world, &format!("pos_sale:{}:transfer", draft.row.id)).await?;
    assert!(
        cash.contains(&("100".into(), d("200.00"), d("0"))),
        "{cash:?}"
    );
    assert!(
        card.contains(&("108".into(), d("100.00"), d("0"))),
        "{card:?}"
    );
    assert!(
        transfer.contains(&("102".into(), d("60.00"), d("0"))),
        "{transfer:?}"
    );
    let vat: Decimal = cash
        .iter()
        .chain(card.iter())
        .chain(transfer.iter())
        .filter(|(account, _, _)| account == "391")
        .map(|(_, _, credit)| *credit)
        .sum();
    assert_eq!(vat, d("60.00"));
    // The day counts the transfer as its own method.
    let day = counter::day(&world.clerk, Default::default()).await?;
    assert_eq!(
        (day.gross, day.cash, day.card, day.transfer),
        (d("360.00"), d("200.00"), d("100.00"), d("60.00"))
    );
    Ok(())
}

/// Discounts: a line's and the receipt's, taken off before VAT, at once up to
/// the till's cashier limit and only by an approval above it (spec 178, A47).
#[tokio::test]
async fn a_discount_is_taken_before_vat_and_above_the_limit_needs_an_approval() -> Result<()> {
    let world = ready().await?;
    let till = counter::till(&world.handle, &world.till).await?;
    counter::change_till(
        &world.handle,
        TillChange {
            id: till.id.clone(),
            name: None,
            active: None,
            discount_limit: Some(d("10")),
            discount_percent: None,
            discount_product: None,
            sms_template: None,
            version: Some(till.version),
        },
    )
    .await?;
    let sale = a_sale_of(&world, "3").await?;
    counter::discount(
        &world.clerk,
        Discounting {
            id: sale.row.id.clone(),
            version: sale.row.version,
            scope: "line".into(),
            position: Some(1),
            percent: Some(d("10")),
        },
    )
    .await?;
    let line = counter::sale(&world.clerk, &sale.row.id).await?;
    assert_eq!(line.views[0].net, d("270.00"));
    assert_eq!(
        (line.net, line.vat, line.gross),
        (d("270.00"), d("54.00"), d("324.00"))
    );
    counter::discount(
        &world.clerk,
        Discounting {
            id: line.row.id.clone(),
            version: line.row.version,
            scope: "receipt".into(),
            position: None,
            percent: Some(d("5")),
        },
    )
    .await?;
    let receipt = counter::sale(&world.clerk, &line.row.id).await?;
    assert_eq!(
        (receipt.net, receipt.vat, receipt.gross),
        (d("256.50"), d("51.30"), d("307.80"))
    );
    let refused = counter::discount(
        &world.clerk,
        Discounting {
            id: receipt.row.id.clone(),
            version: receipt.row.version,
            scope: "receipt".into(),
            position: None,
            percent: Some(d("101")),
        },
    )
    .await
    .expect_err("over one hundred");
    assert_eq!(code(&refused), "pos.bad_discount");

    // Above the till's ten per cent: the existing approval, and its effect
    // writes the discount on the manager's yes.
    world
        .handle
        .conn()
        .query(
            "CREATE approval_policy SET subject = 'pos.discount', from_amount = 0dec,
                 steps = ['manager']",
        )
        .await?
        .check()?;
    let asking = counter::discount(
        &world.clerk,
        Discounting {
            id: receipt.row.id.clone(),
            version: receipt.row.version,
            scope: "receipt".into(),
            position: None,
            percent: Some(d("20")),
        },
    )
    .await?;
    assert_eq!(asking["waiting"], true);
    let request = asking["request"].as_str().expect("a request").to_string();
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT record::id(id) AS id FROM approval_step
             WHERE request = type::record('approval_request', $request)
             ORDER BY position ASC",
        )
        .bind(("request", request.clone()))
        .await?;
    let steps: Vec<serde_json::Value> = response.take(0)?;
    let step = steps[0]["id"].as_str().expect("a step").to_string();
    xlarge_platform::approval::decide(
        &world.owner,
        &xlarge_module_pos::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    let approved = counter::sale(&world.clerk, &receipt.row.id).await?;
    assert_eq!(approved.row.discount, Some(d("20")));
    assert_eq!(approved.views[0].line.discount, Some(d("10")));
    assert_eq!(
        (approved.net, approved.vat, approved.gross),
        (d("216.00"), d("43.20"), d("259.20"))
    );
    Ok(())
}

/// Quick keys: a till's favourite products, each once, in their order (spec
/// 178, A47).
#[tokio::test]
async fn a_tills_quick_keys_are_its_favourite_products_each_once() -> Result<()> {
    let world = ready().await?;
    let product = xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "PEN", "name": "Pen", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    let key = counter::add_quick_key(
        &world.handle,
        NewQuickKey {
            till: world.till.clone(),
            product: product.id.clone(),
            position: Some(2),
        },
    )
    .await?;
    assert_eq!(
        (key.sku.as_str(), key.name.as_str(), key.position),
        ("PEN", "Pen", 2)
    );
    let again = counter::add_quick_key(
        &world.handle,
        NewQuickKey {
            till: world.till.clone(),
            product: product.id.clone(),
            position: Some(1),
        },
    )
    .await;
    assert_eq!(again.expect_err("once").code, "pos.quick_key_taken");
    let second = counter::add_quick_key(
        &world.handle,
        NewQuickKey {
            till: world.till.clone(),
            product: "01M791761B58058T6RHZEYR3Y8".into(),
            position: None,
        },
    )
    .await;
    assert_eq!(second.expect_err("a product").code, "pos.no_such_product");
    let keys = counter::quick_keys(
        &world.handle,
        QuickKeyFilter {
            till: world.till.clone(),
        },
    )
    .await?;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].id, key.id);
    counter::remove_quick_key(&world.handle, QuickKeyGone { id: key.id.clone() }).await?;
    let keys = counter::quick_keys(
        &world.handle,
        QuickKeyFilter {
            till: world.till.clone(),
        },
    )
    .await?;
    assert!(keys.is_empty());
    Ok(())
}

fn labels_of(printed: &serde_json::Value, key: &str) -> Vec<String> {
    printed["printed"][key]
        .as_array()
        .expect("lines")
        .iter()
        .map(|line| line["label"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The receipt is one printable page (80 mm with `paper=roll`) and every word
/// on it is in tr, en and de (spec 178, A47).
#[tokio::test]
async fn every_word_on_the_receipt_is_in_three_languages() -> Result<()> {
    let world = ready().await?;
    let draft = a_sale_of(&world, "1").await?;
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(d("60")),
            card: Some(d("30")),
            transfer: Some(d("30")),
        },
    )
    .await?;
    let printed = counter::receipt(&world.owner, &sold.row.id).await?;
    let keys: Vec<String> = labels_of(&printed, "heading")
        .into_iter()
        .chain(labels_of(&printed, "closing"))
        .chain(["pos.title.receipt".to_string()])
        .collect();
    for language in ["en", "tr", "de"] {
        let words = xlarge_module_pos::dictionary(language);
        for key in &keys {
            assert!(
                words.contains(&format!("\"{key}\"")),
                "{key} is not in {language}"
            );
        }
    }
    let closing = values_of(&printed, "closing");
    assert_eq!(
        closing.iter().filter(|value| *value == "30").count(),
        2,
        "the card and the transfer halves: {closing:?}"
    );
    assert!(closing.iter().any(|value| value == "60"), "{closing:?}");
    Ok(())
}

/// A cashier signs in to a till with a four-to-six-digit PIN, kept only as an
/// argon2 hash; five wrong tries lock it for fifteen minutes, and the session
/// and every receipt carry the cashier (spec 178, A50).
#[tokio::test]
async fn a_cashier_pin_is_hashed_locks_after_five_tries_and_signs_a_session() -> Result<()> {
    let world = ready().await?;
    let clerk = world.clerk.principal().user.clone();
    let pin = counter::enroll_cashier(
        &world.owner,
        PinSet {
            user: Some(clerk.clone()),
            pin: "1234".into(),
        },
    )
    .await?;
    assert_eq!(pin.user, clerk);
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE pin_hash FROM pos_cashier WHERE user = type::record('app_user', $user)",
        )
        .bind(("user", clerk.clone()))
        .await?;
    let hash: Option<String> = response.take(0)?;
    let hash = hash.expect("a hash");
    assert!(hash.starts_with("$argon2"), "{hash}");
    assert!(!hash.contains("1234"), "the PIN is not stored as itself");
    for _ in 0..4 {
        let refused = counter::sign_in(
            &world.clerk,
            Signing {
                till: world.till.clone(),
                pin: "9999".into(),
            },
        )
        .await
        .expect_err("wrong");
        assert_eq!(refused.code, "pos.pin_wrong");
    }
    let fifth = counter::sign_in(
        &world.clerk,
        Signing {
            till: world.till.clone(),
            pin: "9999".into(),
        },
    )
    .await
    .expect_err("the fifth");
    assert_eq!(fifth.code, "pos.pin_locked");
    let locked = counter::sign_in(
        &world.clerk,
        Signing {
            till: world.till.clone(),
            pin: "1234".into(),
        },
    )
    .await
    .expect_err("locked");
    assert_eq!(locked.code, "pos.pin_locked");

    let mut response = world
        .handle
        .conn()
        .query("SELECT locked_until FROM pos_cashier WHERE user = type::record('app_user', $user)")
        .bind(("user", clerk.clone()))
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    let until = rows[0]["locked_until"]
        .as_str()
        .expect("an instant")
        .parse::<chrono::DateTime<chrono::Utc>>()
        .expect("an instant");
    let left = until - chrono::Utc::now();
    assert!(
        left > chrono::Duration::minutes(14) && left < chrono::Duration::minutes(16),
        "fifteen minutes: {left}"
    );
    // Once the fifteen minutes have passed, the PIN opens again.
    world
        .handle
        .guarded("UPDATE pos_cashier SET locked_until = time::now() - 1s WHERE user = type::record('app_user', $user)")
        .bind("user", clerk.clone())
        .run()
        .await?;
    let signed = counter::sign_in(
        &world.clerk,
        Signing {
            till: world.till.clone(),
            pin: "1234".into(),
        },
    )
    .await?;
    assert_eq!(signed["user"], clerk);

    // A new till, opened by the cashier with the PIN: the session carries who.
    let second = counter::add_till(
        &world.handle,
        NewTill {
            name: "Back counter".into(),
            shelf: "STOCK".into(),
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?;
    let session = counter::open_session(
        &world.clerk,
        NewSession {
            till: second.id.clone(),
            opening_cash: Some(d("50")),
            pin: Some("1234".into()),
        },
    )
    .await?;
    assert_eq!(session.row.cashier.as_deref(), Some(clerk.as_str()));
    let sale = counter::open(
        &world.clerk,
        NewSale {
            till: second.id.clone(),
            partner: None,
        },
    )
    .await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let sold = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("120")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    assert_eq!(sold.row.cashier.as_deref(), Some(clerk.as_str()));
    let printed = counter::receipt(&world.clerk, &sold.row.id).await?;
    let heading = values_of(&printed, "heading");
    assert!(
        heading.iter().any(|value| value == "Cashier"),
        "{heading:?}"
    );

    // A person with no PIN, and a PIN that is not four to six digits.
    let none = counter::sign_in(
        &world.owner,
        Signing {
            till: world.till.clone(),
            pin: "1234".into(),
        },
    )
    .await;
    assert_eq!(none.expect_err("no pin").code, "pos.no_pin");
    for bad in ["123", "1234567", "12a4"] {
        let refused = counter::enroll_cashier(
            &world.owner,
            PinSet {
                user: Some(clerk.clone()),
                pin: bad.into(),
            },
        )
        .await;
        assert_eq!(refused.expect_err("a bad pin").code, "pos.bad_pin", "{bad}");
    }
    Ok(())
}

fn price_rule(
    sequence: i64,
    basis: &str,
    amount: &str,
    partner: Option<String>,
) -> xlarge_module_sales::prices::PriceRuleChange {
    xlarge_module_sales::prices::PriceRuleChange {
        id: None,
        version: None,
        sequence,
        product: None,
        partner,
        partner_tag: None,
        price_list: None,
        min_qty: None,
        valid_from: None,
        valid_to: None,
        basis: basis.into(),
        amount: d(amount),
        min_margin_kurus: None,
        archived: false,
    }
}

/// A rule is the till's price. The customer's rule beats a later rule for
/// everyone. A typed price other than that still needs a manager.
#[tokio::test]
async fn a_price_rule_is_what_the_till_charges() -> Result<()> {
    let world = ready().await?;
    let customer = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?;
    xlarge_module_sales::prices::set(
        &world.owner,
        price_rule(1, "list", "50", Some(customer.id.clone())),
    )
    .await?;
    xlarge_module_sales::prices::set(&world.owner, price_rule(5, "list", "80", None)).await?;

    let open = |partner: Option<String>| {
        let till = world.till.clone();
        let clerk = &world.clerk;
        async move { counter::open(clerk, NewSale { till, partner }).await }
    };
    let sale = open(Some(customer.id.clone())).await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let line = &sale.row.lines[0];
    assert_eq!(
        xlarge_module_sales::published::kurus_of(line.price, 2).expect("price"),
        5_000
    );
    assert_eq!(
        xlarge_module_sales::published::kurus_of(line.list_price, 2).expect("list"),
        10_000
    );

    let walk = open(None).await?;
    let walk = counter::add_line(
        &world.clerk,
        NewLine {
            id: walk.row.id,
            version: walk.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    assert_eq!(
        xlarge_module_sales::published::kurus_of(walk.row.lines[0].price, 2).expect("walk-in"),
        8_000
    );

    let typed = open(Some(customer.id)).await?;
    let refused = counter::add_line(
        &world.clerk,
        NewLine {
            id: typed.row.id.clone(),
            version: typed.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: Some(d("40")),
        },
    )
    .await;
    assert_eq!(
        refused.expect_err("a clerk").code,
        "pos.price_is_the_list_s"
    );
    let allowed = counter::add_line(
        &world.owner,
        NewLine {
            id: typed.row.id,
            version: typed.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: Some(d("40")),
        },
    )
    .await?;
    assert_eq!(
        xlarge_module_sales::published::kurus_of(allowed.row.lines[0].price, 2).expect("owner"),
        4_000
    );
    Ok(())
}

// ─────────────────────── the restaurant and the QR menu ───────────────────────

#[tokio::test]
async fn a_table_sends_each_course_to_the_kitchen_and_takes_a_tip() -> Result<()> {
    use xlarge_module_pos::model::{NewFloor, NewTable, Sending, Tipping};
    use xlarge_module_pos::restaurant;

    let world = ready().await?;
    let floor = restaurant::add_floor(
        &world.handle,
        NewFloor {
            name: "Ground floor".into(),
        },
    )
    .await?;
    let table = restaurant::add_table(
        &world.handle,
        NewTable {
            floor: floor.id.clone(),
            till: world.till.clone(),
            name: "Table 4".into(),
            seats: Some(4),
        },
    )
    .await?;
    assert!(table.qr_token.len() >= 16, "a QR token, not a table id");

    let order = restaurant::open_table(&world.owner, &table.id).await?;
    let order = counter::add_line(
        &world.clerk,
        NewLine {
            id: order.row.id.clone(),
            version: order.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let order = restaurant::set_course(
        &world.owner,
        SettingCourse {
            id: order.row.id.clone(),
            version: order.row.version,
            position: 1,
            course: "starter".into(),
        },
    )
    .await?;
    let order = counter::add_line(
        &world.clerk,
        NewLine {
            id: order.row.id.clone(),
            version: order.row.version,
            product: "PAPER".into(),
            qty: d("2"),
            price: None,
        },
    )
    .await?;

    let tickets = restaurant::send_to_kitchen(
        &world.owner,
        Sending {
            id: order.row.id.clone(),
            version: order.row.version,
            course: Some("starter".into()),
        },
    )
    .await?;
    assert_eq!(tickets.len(), 1);
    assert_eq!(tickets[0].course, "starter");
    assert_eq!(tickets[0].lines.len(), 1);

    let order = counter::sale(&world.owner, &order.row.id).await?;
    let tickets = restaurant::send_to_kitchen(
        &world.owner,
        Sending {
            id: order.row.id.clone(),
            version: order.row.version,
            course: None,
        },
    )
    .await?;
    assert_eq!(tickets[0].course, "main");
    assert_eq!(tickets[0].lines.len(), 1);
    let again = restaurant::send_to_kitchen(
        &world.owner,
        Sending {
            id: order.row.id.clone(),
            version: order.row.version,
            course: None,
        },
    )
    .await
    .expect_err("nothing is sent twice");
    assert_eq!(again.code, "pos.nothing_to_send");

    let tipped = restaurant::tip(
        &world.owner,
        Tipping {
            id: order.row.id.clone(),
            version: order.row.version,
            tip: d("100"),
        },
    )
    .await?;
    assert_eq!(tipped.tip, d("100.00"));
    assert_eq!(tipped.due, tipped.gross + d("100.00"));

    let completed = counter::complete(
        &world.owner,
        Paying {
            id: tipped.row.id.clone(),
            version: tipped.row.version,
            cash: Some(tipped.due),
            card: None,
            transfer: None,
        },
    )
    .await?;
    assert_eq!(completed.row.state, "completed");
    Ok(())
}

#[tokio::test]
async fn a_bill_splits_into_two_that_add_up() -> Result<()> {
    use xlarge_module_pos::model::Splitting;
    use xlarge_module_pos::restaurant;

    let world = ready().await?;
    let draft = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let draft = counter::add_line(
        &world.clerk,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let draft = counter::add_line(
        &world.clerk,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "PAPER".into(),
            qty: d("2"),
            price: None,
        },
    )
    .await?;
    let split = restaurant::split(
        &world.owner,
        Splitting {
            id: draft.row.id.clone(),
            version: draft.row.version,
            positions: vec![2],
        },
    )
    .await?;
    assert_eq!(split.original.row.lines.len(), 1);
    assert_eq!(split.split.row.lines.len(), 1);
    assert_eq!(split.original.gross + split.split.gross, draft.gross);
    Ok(())
}

/// The new bill and the lines leaving the first are one transaction: a THROW
/// after the CREATE rolls both back, and the original still has both lines.
#[tokio::test]
async fn a_split_that_fails_the_second_half_writes_nothing() -> Result<()> {
    use xlarge_module_pos::model::Splitting;
    use xlarge_module_pos::restaurant;

    let world = ready().await?;
    let draft = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let draft = counter::add_line(
        &world.clerk,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let draft = counter::add_line(
        &world.clerk,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "PAPER".into(),
            qty: d("2"),
            price: None,
        },
    )
    .await?;
    let before = count_sales(&world.handle).await?;
    let err = restaurant::split_then_fail(
        &world.owner,
        Splitting {
            id: draft.row.id.clone(),
            version: draft.row.version,
            positions: vec![2],
        },
    )
    .await
    .expect_err("the second half failed");
    assert_eq!(err.code, "pos.split_failed");
    let still = counter::sale(&world.clerk, &draft.row.id).await?;
    assert_eq!(still.row.lines.len(), 2, "the original kept both lines");
    assert_eq!(still.gross, draft.gross);
    assert_eq!(
        count_sales(&world.handle).await?,
        before,
        "nothing was written"
    );
    Ok(())
}

#[tokio::test]
async fn a_guest_orders_from_the_qr_menu_and_staff_confirm_it() -> Result<()> {
    use xlarge_module_pos::model::{
        GuestDecide, GuestLine, GuestOrderInput, NewFloor, NewTable, Sending,
    };
    use xlarge_module_pos::restaurant;

    let world = ready().await?;
    let floor = restaurant::add_floor(
        &world.handle,
        NewFloor {
            name: "Terrace".into(),
        },
    )
    .await?;
    let table = restaurant::add_table(
        &world.handle,
        NewTable {
            floor: floor.id,
            till: world.till.clone(),
            name: "Table 9".into(),
            seats: Some(2),
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT * FROM type::record('pos_table', $id)")
        .bind(("id", table.id.clone()))
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    let on_the_row = rows[0]
        .get("qr_token")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    assert!(
        on_the_row.is_empty(),
        "the QR code is not a column on the table"
    );
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE code FROM pos_menu_code WHERE table = type::record('pos_table', $id)")
        .bind(("id", table.id.clone()))
        .await?;
    let codes: Vec<String> = response.take(0)?;
    assert_eq!(codes, vec![table.qr_token.clone()]);
    let menu = xlarge_module_pos::published::menu(&world.handle, &table.qr_token)
        .await?
        .expect("a menu");
    assert!(menu.items.iter().any(|item| item.sku == "PAPER"));

    let guest = xlarge_module_pos::published::guest_order(
        &world.handle,
        &table.qr_token,
        GuestOrderInput {
            lines: vec![GuestLine {
                sku: "PAPER".into(),
                qty: d("2"),
                course: Some("main".into()),
            }],
            note: Some("No sauce".into()),
        },
    )
    .await?;
    assert_eq!(guest.state, "pending");
    assert_eq!(guest.title, "Table 9");
    assert_eq!(guest.lines.len(), 1);
    assert!(
        !guest.lines[0].product.is_empty(),
        "the product id is kept on the guest line"
    );

    let sale = restaurant::accept_guest_order(
        &world.owner,
        GuestDecide {
            id: guest.id.clone(),
            version: guest.version,
        },
    )
    .await?;
    assert_eq!(sale.row.table.as_deref(), Some(table.id.as_str()));
    assert_eq!(sale.row.lines[0].product, guest.lines[0].product);
    assert!(sale.row.lines[0].guest);
    assert!(sale.row.lines[0].confirmed);
    let twice = restaurant::accept_guest_order(
        &world.owner,
        GuestDecide {
            id: guest.id.clone(),
            version: guest.version,
        },
    )
    .await
    .expect_err("staff confirm a guest order once");
    assert_eq!(twice.code, "pos.guest_order_decided");
    let still = counter::sale(&world.owner, &sale.row.id).await?;
    assert_eq!(still.row.lines.len(), 1);
    let order = xlarge_module_pos::published::guest_order_row(&world.handle, &guest.id).await?;
    assert_eq!(order.state, "accepted");

    // The line the guest sent is a line the kitchen may receive, and it does
    // not go twice.
    let sent = restaurant::send_to_kitchen(
        &world.owner,
        Sending {
            id: sale.row.id.clone(),
            version: sale.row.version,
            course: None,
        },
    )
    .await?;
    assert_eq!(sent.len(), 1);
    Ok(())
}

/// A counter kiosk has no table. The guest chooses eat-in or take-away, pays
/// at the counter, and is given an order number. Staff confirm it the way
/// they confirm a QR-menu order. The code is not a column of the till.
#[tokio::test]
async fn a_kiosk_order_has_no_table_and_waits_for_staff() -> Result<()> {
    use xlarge_module_pos::model::{GuestDecide, GuestLine, KioskAsk};
    use xlarge_module_pos::published::{self, KIOSK_IDLE_SECONDS};
    use xlarge_module_pos::restaurant;

    assert_eq!(KIOSK_IDLE_SECONDS, 90);
    let world = ready().await?;
    let opened = restaurant::open_kiosk(&world.handle, &world.till).await?;
    assert!(opened.code.len() >= 16, "a kiosk code, not a till id");
    assert_ne!(opened.code, world.till);
    let again = restaurant::open_kiosk(&world.handle, &world.till).await?;
    assert_eq!(again.code, opened.code, "the same screen keeps its code");
    let mut response = world
        .handle
        .conn()
        .query("SELECT * FROM type::record('pos_till', $id)")
        .bind(("id", world.till.clone()))
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert!(
        !rows[0].to_string().contains(&opened.code),
        "the kiosk code is not a column on the till"
    );

    let menu = published::kiosk_menu(&world.handle, &opened.code)
        .await?
        .expect("a menu");
    assert!(menu.items.iter().any(|item| item.sku == "PAPER"));
    assert!(
        published::kiosk_menu(&world.handle, "not-a-kiosk")
            .await?
            .is_none()
    );

    let before = count_guest_orders(&world.handle).await?;
    let refused = published::kiosk_order(
        &world.owner,
        &opened.code,
        KioskAsk {
            lines: vec![GuestLine {
                sku: "PAPER".into(),
                qty: d("1"),
                course: None,
            }],
            note: None,
            service: "delivery".into(),
            pay: "counter".into(),
        },
    )
    .await
    .expect_err("eat-in or take-away");
    assert_eq!(refused.code, "pos.bad_service");
    assert_eq!(count_guest_orders(&world.handle).await?, before);

    let guest = published::kiosk_order(
        &world.owner,
        &opened.code,
        KioskAsk {
            lines: vec![GuestLine {
                sku: "PAPER".into(),
                qty: d("2"),
                course: None,
            }],
            note: Some("No ice".into()),
            service: "eat_in".into(),
            pay: "counter".into(),
        },
    )
    .await?;
    assert_eq!(guest.order.state, "pending");
    assert!(guest.order.table.is_empty(), "a kiosk order has no table");
    assert_eq!(guest.order.service.as_deref(), Some("eat_in"));
    assert_eq!(guest.order.pay_how.as_deref(), Some("counter"));
    assert_eq!(guest.order.order_number.as_deref(), Some("1"));
    assert_eq!(guest.order.title, "1");
    assert!(guest.order.link.is_none());
    assert!(guest.qr.is_empty());
    assert_eq!(
        on_the_shelf(&world.handle).await?,
        d("5"),
        "waiting is not a sale"
    );

    let second = published::kiosk_order(
        &world.owner,
        &opened.code,
        KioskAsk {
            lines: vec![GuestLine {
                sku: "PAPER".into(),
                qty: d("1"),
                course: None,
            }],
            note: None,
            service: "take_away".into(),
            pay: "counter".into(),
        },
    )
    .await?;
    assert_eq!(second.order.order_number.as_deref(), Some("2"));

    let sale = restaurant::accept_guest_order(
        &world.owner,
        GuestDecide {
            id: guest.order.id.clone(),
            version: guest.order.version,
        },
    )
    .await?;
    assert!(sale.row.table.is_none());
    assert!(sale.row.lines[0].guest);
    assert!(sale.row.lines[0].confirmed);
    assert_eq!(sale.row.lines[0].qty, d("2"));
    let mut response = world
        .handle
        .conn()
        .query("SELECT service, kiosk_number FROM type::record('pos_sale', $id)")
        .bind(("id", sale.row.id.clone()))
        .await?;
    let kept: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(kept[0]["service"], "eat_in");
    assert_eq!(kept[0]["kiosk_number"], "1");
    let twice = restaurant::accept_guest_order(
        &world.owner,
        GuestDecide {
            id: guest.order.id.clone(),
            version: guest.order.version,
        },
    )
    .await
    .expect_err("staff confirm a kiosk order once");
    assert_eq!(twice.code, "pos.guest_order_decided");
    Ok(())
}

async fn count_guest_orders(handle: &Handle) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("RETURN count(SELECT id FROM pos_guest_order)")
        .await
        .map_err(AppError::from)?;
    Ok(response
        .take::<Option<i64>>(0)
        .map_err(AppError::from)?
        .unwrap_or(0))
}

/// A queue sent twice writes each sale once: the second flush answers the
/// same ids and adds no row.
#[tokio::test]
async fn an_offline_queue_sent_twice_writes_each_sale_once() -> Result<()> {
    use xlarge_module_pos::model::{OfflineQueue, QueuedLine, QueuedSale};
    use xlarge_module_pos::offline;

    let world = ready().await?;
    let item = QueuedSale {
        sold_at: None,
        key: "till-front-1".into(),
        local_code: "T1-1".into(),
        partner: None,
        lines: vec![QueuedLine {
            product: "PAPER".into(),
            qty: d("1"),
            name: Some("Filter paper".into()),
            price: Some(d("100")),
        }],
        cash: Some(d("120")),
        card: None,
        transfer: None,
    };
    let printed = offline::queued_receipt(&item, "TRY");
    let heading = labels_of(&printed, "heading");
    assert!(
        heading.iter().any(|label| label == "pos.field.local_code"),
        "{heading:?}"
    );
    assert_eq!(printed["localCode"], "T1-1");
    let queue = OfflineQueue {
        till_now: None,
        till: world.till.clone(),
        sales: vec![item.clone()],
    };
    let first = offline::flush(&world.owner, queue.clone()).await?;
    assert_eq!(first.sales.len(), 1);
    assert!(!first.sales[0].repeated);
    assert_eq!(first.sales[0].local_code, "T1-1");
    assert_eq!(first.sales[0].sale.row.state, "completed");
    assert_eq!(first.sales[0].sale.row.local_code.as_deref(), Some("T1-1"));
    let receipt = counter::receipt(&world.owner, &first.sales[0].sale.row.id).await?;
    let labels = labels_of(&receipt, "heading");
    assert!(
        labels.iter().any(|label| label == "pos.field.local_code"),
        "{labels:?}"
    );
    let before = count_sales(&world.handle).await?;
    let second = offline::flush(&world.owner, queue).await?;
    assert_eq!(second.sales.len(), 1);
    assert!(second.sales[0].repeated);
    assert_eq!(second.sales[0].sale.row.id, first.sales[0].sale.row.id);
    assert_eq!(count_sales(&world.handle).await?, before);
    Ok(())
}

/// The customer display is the till's current draft, read-only, and it
/// updates when a line is added (the follow bus watches this row).
#[tokio::test]
async fn the_customer_display_shows_the_current_sale_live() -> Result<()> {
    use xlarge_module_pos::display;

    let world = ready().await?;
    let empty = display::customer_display(&world.clerk, &world.till).await?;
    assert!(empty.empty);
    assert!(empty.items.is_empty());
    let draft = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let shown = display::customer_display(&world.clerk, &world.till).await?;
    assert!(
        shown.empty,
        "an empty draft has nothing to show the customer"
    );
    let draft = counter::add_line(
        &world.clerk,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let shown = display::customer_display(&world.clerk, &world.till).await?;
    assert!(!shown.empty);
    assert_eq!(shown.sale.as_deref(), Some(draft.row.id.as_str()));
    assert_eq!(shown.items.len(), 1);
    assert_eq!(shown.gross, draft.due);
    assert!(shown.version > empty.version);
    let draft = counter::add_line(
        &world.clerk,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let again = display::customer_display(&world.clerk, &world.till).await?;
    assert_eq!(again.items.len(), 2);
    assert_eq!(again.gross, draft.due);
    assert!(again.version > shown.version);
    counter::complete(
        &world.clerk,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(draft.due),
            card: None,
            transfer: None,
        },
    )
    .await?;
    let after = display::customer_display(&world.clerk, &world.till).await?;
    assert!(after.empty);
    assert!(after.items.is_empty());
    Ok(())
}

/// A tip of 4.5645 is kept at the places the till's currency has, and is what
/// the bill grows by.
async fn tip_places(currency: &str, kept: &str) -> Result<()> {
    use xlarge_module_pos::model::Tipping;
    use xlarge_module_pos::restaurant;

    let world = ready_in(currency).await?;
    let order = a_sale_of(&world, "1").await?;
    let tipped = restaurant::tip(
        &world.owner,
        Tipping {
            id: order.row.id.clone(),
            version: order.row.version,
            tip: d("4.5645"),
        },
    )
    .await?;
    assert_eq!(tipped.row.tip, d(kept), "{currency}");
    assert_eq!(tipped.due, order.due + d(kept), "{currency}");
    Ok(())
}

#[tokio::test]
async fn tip_places_jpy() -> Result<()> {
    tip_places("JPY", "5").await
}

#[tokio::test]
async fn tip_places_kwd() -> Result<()> {
    tip_places("KWD", "4.565").await
}

#[tokio::test]
async fn tip_places_try() -> Result<()> {
    tip_places("TRY", "4.56").await
}

pub(crate) async fn sale_buttons(ctx: &Ctx, id: &str, buttons: &[(&str, bool)]) -> Result<()> {
    use serde_json::json;
    let screen =
        xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/sale.toml")).expect("sale");
    let read = xlarge_module_pos::actions::definitions()
        .into_iter()
        .find(|a| a.name == screen.surface)
        .expect("sale read");
    let data = json!({"sale":(read.handler)(ctx.clone(),json!({"id":id})).await?});
    for &(button, expected) in buttons {
        let path = screen
            .components
            .iter()
            .find(|c| c.id == button)
            .expect("control")
            .properties["when"]
            .as_str()
            .expect("path");
        assert_eq!(
            data.pointer(path).and_then(|v| v.as_bool()),
            Some(expected),
            "{button}"
        );
    }
    Ok(())
}

#[test]
fn partner_choices_match_the_form() {
    let source = include_str!("../surfaces/sale_form.toml");
    let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
    let pickers = screen.pickers();
    let picker = pickers
        .iter()
        .find(|p| p.from == "partners.list")
        .expect("partner picker");
    assert!(
        !screen
            .reads
            .iter()
            .any(|r| r.key() == picker.key && r.with.is_some()),
        "all partner kinds are eligible"
    );
}

#[tokio::test]
async fn tills_on_both_screens_page_by_session() -> Result<()> {
    let w = ready().await?;
    for n in 0..12 {
        let till = counter::add_till(
            &w.handle,
            serde_json::from_value(json!({"name":format!("Station {n:02}"),"shelf":"STOCK"}))
                .expect("valid input"),
        )
        .await?;
        if n % 2 == 0 {
            counter::open_session(
                &w.owner,
                NewSession {
                    till: till.id.clone(),
                    opening_cash: None,
                    pin: None,
                },
            )
            .await?;
        }
        if n < 2 {
            counter::change_till(
                &w.handle,
                serde_json::from_value(json!({"id":till.id,"active":false})).expect("valid input"),
            )
            .await?;
        }
    }
    for (source, start) in [
        (include_str!("../surfaces/sales.toml"), 3),
        (include_str!("../surfaces/sale_form.toml"), 2),
    ] {
        let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
        let picker = screen
            .pickers()
            .into_iter()
            .find(|p| p.from == "pos.tills")
            .expect("matching component");
        let read = screen
            .reads
            .iter()
            .find(|r| r.key() == picker.key)
            .expect("till read");
        let action = xlarge_module_pos::actions::definitions()
            .into_iter()
            .find(|a| a.name == read.action)
            .expect("registered action");
        let mut input = serde_json::to_value(&read.with).expect("picker filters");
        input["limit"] = json!(4);
        input["query"] = json!("stat");
        let mut names = Vec::new();
        for _ in 0..2 {
            let page = (action.handler)(w.owner.clone(), input.clone()).await?;
            for row in page["rows"].as_array().expect("array of choices") {
                names.push(row["name"].as_str().expect("text value").to_string());
            }
            input["cursor"] = page["nextCursor"].clone();
        }
        assert!(input["cursor"].is_null());
        assert_eq!(
            names,
            (0..5)
                .map(|n| format!("Station {:02}", start + 2 * n))
                .collect::<Vec<_>>()
        );
    }
    Ok(())
}
