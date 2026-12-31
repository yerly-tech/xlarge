//! Expenses (spec 178): a company card pays and settles to its
//! own account, an approved claim is re-invoiced to a customer once as a sales
//! line or a draft invoice, and an advance is settled against an approved claim.

use rust_decimal::Decimal;
use xlarge_module_expense::model::{
    AdvanceFilter, At, CardOnClaim, NewAdvance, NewCard, NewClaim, NewLine, Paying, ReInvoicing,
    Settling,
};
use xlarge_module_expense::{advances, cards, claims};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn check_reinvoice(ctx: &Ctx, id: &str, expected: bool) -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/claim.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let data = serde_json::json!({"claim":claims::claim(ctx,id).await?});
    assert_eq!(
        data.pointer(
            control("reinvoice")["when"]
                .as_str()
                .expect("visibility path")
        ),
        Some(&serde_json::json!(expected))
    );
    Ok(())
}
async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["expense", "tax"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::seed(&handle).await?;
    xlarge_module_expense::migrate(&handle).await?;
    xlarge_module_expense::seed(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

fn at(claim: &xlarge_module_expense::model::Claim) -> At {
    At {
        id: claim.listed.row.id.clone(),
        version: claim.listed.row.version,
    }
}

async fn a_submitted_claim(ada: &Ctx, gross: &str) -> Result<xlarge_module_expense::model::Claim> {
    let claim = claims::create(
        ada,
        NewClaim {
            title: "Ankara visit".into(),
            period: Some("2026-10".into()),
        },
    )
    .await?;
    let claim = claims::add_line(
        ada,
        NewLine {
            id: claim.listed.row.id.clone(),
            day: "2026-10-02".into(),
            category: "travel".into(),
            gross: d(gross),
            vat_code: Some("KDV20A".into()),
            note: None,
            file: None,
        },
    )
    .await?;
    claims::submit(ada, at(&claim)).await
}

async fn approved(
    ada: &Ctx,
    manager: &Ctx,
    gross: &str,
) -> Result<xlarge_module_expense::model::Claim> {
    let claim = a_submitted_claim(ada, gross).await?;
    claims::approve(manager, at(&claim)).await
}

#[tokio::test]
async fn a_company_card_pays_from_its_own_account() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;

    let card = cards::add(
        &manager,
        NewCard {
            name: "Travel card".into(),
            account: Some("329".into()),
            last_four: Some("4242".into()),
        },
    )
    .await?;
    assert_eq!(card.account, "329");

    let claim = claims::create(
        &ada,
        NewClaim {
            title: "Ankara visit".into(),
            period: Some("2026-10".into()),
        },
    )
    .await?;
    let claim = cards::set_on_claim(
        &ada,
        CardOnClaim {
            id: claim.listed.row.id.clone(),
            version: claim.listed.row.version,
            card: Some("Travel card".into()),
        },
    )
    .await?;
    assert_eq!(claim.listed.row.card.as_deref(), Some(card.id.as_str()));
    assert_eq!(claim.listed.row.card_account.as_deref(), Some("329"));

    let claim = claims::add_line(
        &ada,
        NewLine {
            id: claim.listed.row.id.clone(),
            day: "2026-10-02".into(),
            category: "travel".into(),
            gross: d("1200"),
            vat_code: Some("KDV20A".into()),
            note: None,
            file: None,
        },
    )
    .await?;
    let claim = claims::submit(&ada, at(&claim)).await?;
    let claim = claims::approve(&manager, at(&claim)).await?;
    let claim = claims::pay(
        &manager,
        Paying {
            id: claim.listed.row.id.clone(),
            version: claim.listed.row.version,
            account: None,
            day: None,
        },
    )
    .await?;
    assert_eq!(claim.listed.row.state, "paid");
    check_reinvoice(&manager, &claim.listed.row.id, true).await?;
    assert_eq!(claim.listed.row.paid_from.as_deref(), Some("329"));
    Ok(())
}

/// Partners, a unit, a currency, products, sales and invoices, then expenses.
/// Re-invoicing writes a sales line, so the small expense workspace is not enough.
async fn selling(db: &Db, key: &str) -> Result<Handle> {
    let handle = workspace(db, key).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    Ok(handle)
}

async fn customer(handle: &Handle, name: &str) -> Result<String> {
    xlarge_module_partners::published::new_customer(handle, name, None, None).await
}

async fn reinvoice_product(ctx: &Ctx, sku: &str) -> Result<()> {
    let id = xlarge_module_products::published::bring(
        ctx.handle(),
        xlarge_module_products::published::Brought {
            sku: sku.into(),
            name: "Recharged travel".into(),
            barcode: None,
            customs_code: None,
            kind: "service".into(),
            unit: "PCS".into(),
        },
    )
    .await?;
    xlarge_module_sales::actions::set_price(
        ctx,
        xlarge_module_sales::model::SettingPrice {
            id: format!("product:{id}"),
            version: None,
            price: Some(Some(d("1.00"))),
            vat: Some(Some("KDV20".into())),
        },
    )
    .await?;
    let travel = xlarge_module_expense::categories::get(ctx.handle(), "travel").await?;
    xlarge_module_expense::categories::update(
        ctx.handle(),
        xlarge_module_expense::model::CategoryChange {
            id: travel.id,
            version: Some(travel.version),
            name: None,
            account: None,
            reinvoice_product: Some(sku.into()),
        },
    )
    .await?;
    Ok(())
}

async fn confirmed_order(ctx: &Ctx, partner: &str) -> Result<xlarge_module_sales::orders::Order> {
    let id = xlarge_module_sales::published::draft_order(
        ctx,
        xlarge_module_sales::published::DraftOrder {
            partner: partner.into(),
            note: None,
            lines: vec![xlarge_module_sales::published::DraftLine {
                product: Some("REINV".into()),
                description: "A visit".into(),
                qty: d("1"),
                unit_price: d("10.00"),
                vat_code: Some("KDV20".into()),
            }],
        },
    )
    .await?;
    let order = xlarge_module_sales::orders::get(ctx, &id).await?;
    xlarge_module_sales::orders::confirm(
        ctx,
        xlarge_module_sales::model::At {
            id: order.row.id,
            version: order.row.version,
        },
    )
    .await
}

fn asking(
    claim: &xlarge_module_expense::model::Claim,
    customer: &str,
    order: Option<&str>,
) -> ReInvoicing {
    ReInvoicing {
        id: claim.listed.row.id.clone(),
        customer: customer.into(),
        project: Some("Ankara office".into()),
        order: order.map(str::to_string),
    }
}

#[tokio::test]
async fn an_approved_claim_is_re_invoiced_to_a_customer_once() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = selling(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let partner = customer(&handle, "Ankara Ltd").await?;
    reinvoice_product(&manager, "REINV").await?;

    let claim = approved(&ada, &manager, "1200").await?;
    check_reinvoice(&manager, &claim.listed.row.id, true).await?;
    check_reinvoice(&ada, &claim.listed.row.id, false).await?;
    let net = claim.lines[0].net;
    assert_eq!(net, d("1000.00"));
    let claim =
        xlarge_module_expense::reinvoice::reinvoice(&manager, asking(&claim, &partner, None))
            .await?;
    assert_eq!(claim.listed.row.bill_to.as_deref(), Some("Ankara Ltd"));
    assert_eq!(claim.listed.row.project.as_deref(), Some("Ankara office"));
    check_reinvoice(&manager, &claim.listed.row.id, false).await?;
    let advice = claim.listed.row.reinvoice.clone().expect("a re-invoice");
    let made = xlarge_module_expense::reinvoice::row(&handle, &advice).await?;
    assert_eq!(made.customer, "Ankara Ltd");
    assert_eq!(made.project.as_deref(), Some("Ankara office"));
    assert_eq!(made.amount, net);
    assert_eq!(made.state, "invoiced");
    assert!(made.sales_order.is_none());
    let invoice = xlarge_module_invoice::invoices::get(
        &handle,
        made.invoice.as_deref().expect("a draft invoice"),
    )
    .await?;
    assert_eq!(invoice.row.state, "draft");
    assert_eq!(invoice.row.note.as_deref(), Some("Ankara office"));
    assert_eq!(invoice.lines.len(), 1);
    let line = &invoice.lines[0];
    assert_eq!(line.row.product.as_deref(), Some("REINV"));
    assert_eq!(line.row.qty, d("1"));
    assert_eq!(line.row.unit_price, net);
    assert_eq!(line.row.vat_code, "KDV20");

    let again =
        xlarge_module_expense::reinvoice::reinvoice(&manager, asking(&claim, &partner, None)).await;
    assert_eq!(
        again.expect_err("a second re-invoice").code,
        "expense.invoiced_already"
    );
    let still = xlarge_module_invoice::invoices::get(&handle, &invoice.row.id).await?;
    assert_eq!(still.lines.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_category_without_a_re_invoice_product_is_refused() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = selling(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let partner = customer(&handle, "Ankara Ltd").await?;
    let claim = approved(&ada, &manager, "1200").await?;
    let err = xlarge_module_expense::reinvoice::reinvoice(&manager, asking(&claim, &partner, None))
        .await
        .expect_err("no product");
    assert_eq!(err.code, "expense.reinvoice_product_needed");
    assert_eq!(
        err.params.get("setting").map(String::as_str),
        Some("re-invoice product")
    );
    Ok(())
}

#[tokio::test]
async fn an_open_order_takes_the_line_and_its_vat_can_change() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = selling(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let partner = customer(&handle, "Ankara Ltd").await?;
    reinvoice_product(&manager, "REINV").await?;
    let open = confirmed_order(&manager, &partner).await?;
    let before = open.lines.len();

    let claim = approved(&ada, &manager, "1200").await?;
    let claim =
        xlarge_module_expense::reinvoice::reinvoice(&manager, asking(&claim, &partner, None))
            .await?;
    let advice = xlarge_module_expense::reinvoice::row(
        &handle,
        claim.listed.row.reinvoice.as_deref().expect("a re-invoice"),
    )
    .await?;
    assert_eq!(advice.state, "ordered");
    assert!(advice.invoice.is_none());
    assert_eq!(advice.sales_order.as_deref(), Some(open.row.id.as_str()));
    let order = xlarge_module_sales::orders::get(&manager, &open.row.id).await?;
    assert_eq!(order.lines.len(), before + 1);
    let line = order.lines.last().expect("the expense");
    assert_eq!(line.row.unit_price, d("1000.00"));
    assert_eq!(line.row.vat_code, "KDV20");

    let changed = xlarge_module_sales::orders::update_line(
        &manager,
        xlarge_module_sales::model::LineChange {
            id: line.row.id.clone(),
            version: line.row.version,
            description: None,
            qty: None,
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: Some("KDV10".into()),
            dropship: None,
        },
    )
    .await?;
    let line = changed
        .lines
        .iter()
        .find(|one| one.row.id == line.row.id)
        .expect("the line");
    assert_eq!(line.row.vat_code, "KDV10");
    let err = xlarge_module_sales::orders::update_line(
        &manager,
        xlarge_module_sales::model::LineChange {
            id: line.row.id.clone(),
            version: line.row.version,
            description: None,
            qty: Some(d("4")),
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
            dropship: None,
        },
    )
    .await
    .expect_err("quantity stays");
    assert_eq!(err.code, "sales.order_not_draft");
    Ok(())
}

#[tokio::test]
async fn several_open_orders_ask_for_a_choice() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = selling(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let partner = customer(&handle, "Ankara Ltd").await?;
    reinvoice_product(&manager, "REINV").await?;
    let first = confirmed_order(&manager, &partner).await?;
    let second = confirmed_order(&manager, &partner).await?;
    let claim = approved(&ada, &manager, "1200").await?;
    let err = xlarge_module_expense::reinvoice::reinvoice(&manager, asking(&claim, &partner, None))
        .await
        .expect_err("a choice");
    assert_eq!(err.code, "expense.choose_an_order");
    assert!(
        err.params.get("orders").is_some_and(
            |orders| orders.contains(&first.row.code) && orders.contains(&second.row.code)
        ),
        "{err:?}"
    );

    let claim = xlarge_module_expense::reinvoice::reinvoice(
        &manager,
        asking(&claim, &partner, Some(&second.row.code)),
    )
    .await?;
    let advice = xlarge_module_expense::reinvoice::row(
        &handle,
        claim.listed.row.reinvoice.as_deref().expect("a re-invoice"),
    )
    .await?;
    assert_eq!(advice.state, "ordered");
    assert_eq!(advice.sales_order.as_deref(), Some(second.row.id.as_str()));
    let first = xlarge_module_sales::orders::get(&manager, &first.row.id).await?;
    assert_eq!(first.lines.len(), 1);
    let second = xlarge_module_sales::orders::get(&manager, &second.row.id).await?;
    assert_eq!(second.lines.len(), 2);
    Ok(())
}

#[tokio::test]
async fn an_invoiced_order_is_not_a_target() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = selling(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let partner = customer(&handle, "Ankara Ltd").await?;
    reinvoice_product(&manager, "REINV").await?;
    let open = confirmed_order(&manager, &partner).await?;
    xlarge_module_invoice::invoices::from_order(&manager, &open.row.id).await?;

    let claim = approved(&ada, &manager, "1200").await?;
    let claim =
        xlarge_module_expense::reinvoice::reinvoice(&manager, asking(&claim, &partner, None))
            .await?;
    let advice = xlarge_module_expense::reinvoice::row(
        &handle,
        claim.listed.row.reinvoice.as_deref().expect("a re-invoice"),
    )
    .await?;
    assert_eq!(advice.state, "invoiced");
    assert!(advice.sales_order.is_none());
    let written = advice.invoice.expect("a draft invoice");
    let draft = xlarge_module_invoice::invoices::get(&handle, &written).await?;
    assert_eq!(draft.row.state, "draft");
    assert_eq!(draft.lines.len(), 1);
    assert_eq!(draft.lines[0].row.unit_price, d("1000.00"));

    let err = xlarge_module_sales::published::add_priced_line(
        &manager,
        xlarge_module_sales::published::PricedLine {
            order: Some(open.row.id.clone()),
            product: Some("REINV".into()),
            description: None,
            qty: d("1"),
            unit_price: d("10.00"),
            vat_code: Some("KDV20".into()),
        },
    )
    .await
    .expect_err("invoiced");
    assert_eq!(err.code, "invoice.order_already_invoiced");
    let line = open.lines.last().expect("the original line");
    let err = xlarge_module_sales::orders::update_line(
        &manager,
        xlarge_module_sales::model::LineChange {
            id: line.row.id.clone(),
            version: line.row.version,
            description: None,
            qty: None,
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: Some("KDV10".into()),
            dropship: None,
        },
    )
    .await
    .expect_err("vat stays");
    assert_eq!(err.code, "invoice.order_already_invoiced");
    Ok(())
}

#[tokio::test]
async fn an_advance_is_settled_against_an_approved_claim_once() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;

    let advance = advances::grant(
        &manager,
        NewAdvance {
            person: "ada@example.com".into(),
            amount: d("1000"),
            day: Some("2026-10-01".into()),
            account: Some("100".into()),
            note: None,
        },
    )
    .await?;
    assert_eq!(advance.remaining, d("1000"));
    assert_eq!(advance.state, "open");

    let claim = approved(&ada, &manager, "800").await?;
    let settled = advances::settle(
        &manager,
        Settling {
            advance: advance.id.clone(),
            claim: claim.listed.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(settled.remaining, d("200"));
    assert_eq!(settled.state, "open");

    let again = advances::settle(
        &manager,
        Settling {
            advance: advance.id.clone(),
            claim: claim.listed.row.id.clone(),
        },
    )
    .await;
    assert_eq!(
        again.expect_err("the same claim again").code,
        "expense.settled_already"
    );

    let too_big = approved(&ada, &manager, "500").await?;
    let short = advances::settle(
        &manager,
        Settling {
            advance: advance.id.clone(),
            claim: too_big.listed.row.id.clone(),
        },
    )
    .await;
    match short {
        Err(err) => assert_eq!(err.code, "expense.advance_short", "{err:?}"),
        Ok(answer) => panic!("expected a short advance, got {answer:?}"),
    }
    Ok(())
}

/// A person in one company does not list or read another's advance, and the
/// company session hides it even with no helper filter. Settling a claim of
/// another company is refused.
#[tokio::test]
async fn a_person_in_one_company_does_not_touch_anothers_advance() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let advance = advances::grant(
        &manager,
        NewAdvance {
            person: "ada@example.com".into(),
            amount: d("1000"),
            day: Some("2026-10-01".into()),
            account: Some("100".into()),
            note: None,
        },
    )
    .await?;
    assert_eq!(advance.company, "the");

    let session = manager.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        manager.actor(),
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let lee = identity::create_user(
        &handle,
        NewUser {
            email: "lee@south.example".into(),
            name: "Lee".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &lee.id).await?;
    let grant = identity::sign_in(&handle, "lee@south.example", "a long enough password").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;

    // Nor is money of the first company given to somebody of south alone.
    let refused = advances::grant(
        &manager,
        NewAdvance {
            person: "lee@south.example".into(),
            amount: d("10"),
            day: None,
            account: None,
            note: None,
        },
    )
    .await;
    assert_eq!(
        refused.expect_err("somebody of another company").code,
        "expense.no_such_person"
    );

    let hidden = advances::row(south.handle(), &advance.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the advance").code,
        "expense.no_such_advance"
    );
    let listed = advances::list(&south, AdvanceFilter::default()).await?;
    assert!(listed.rows.iter().all(|row| row.id != advance.id));

    let reading = south.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT code FROM expense_advance")
        .await?;
    let seen: Vec<serde_json::Value> = response.take(0)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        !seen.contains(&advance.code),
        "a query on the company session still hides the other company's advance; saw {seen}"
    );
    reading
        .conn()
        .query(
            "UPDATE type::record('expense_advance', $id) SET note = 'stolen', version = version + 1",
        )
        .bind(("id", advance.id.clone()))
        .await
        .ok();
    let kept = advances::row(&handle, &advance.id).await?;
    assert_eq!(kept.note, None);

    identity::add_company_member(&handle, "the", ada.actor()).await?;
    identity::add_company_member(&handle, "south", ada.actor()).await?;
    let ada_grant = identity::sign_in(&handle, "ada@example.com", "a long enough password").await?;
    let ada_home = Ctx::open(&db, &Store::in_memory(), "acme", &ada_grant.token).await?;
    let ada_session = ada_home.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &ada_session, ada.actor(), "south").await?;
    let ada_south = Ctx::open(&db, &Store::in_memory(), "acme", &ada_grant.token).await?;
    let manager_grant =
        identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
    let both = Ctx::open(&db, &Store::in_memory(), "acme", &manager_grant.token).await?;
    let claim = approved(&ada_south, &both, "100").await?;
    assert_eq!(claim.listed.row.company, "south");
    let across = advances::settle(
        &both,
        Settling {
            advance: advance.id.clone(),
            claim: claim.listed.row.id,
        },
    )
    .await;
    assert_eq!(
        across.expect_err("another company's claim").code,
        "expense.other_company"
    );
    Ok(())
}

/// An advance written before the field reads as the workspace's first
/// company, and a migrate leaves it readable.
#[tokio::test]
async fn an_advance_from_before_the_field_still_reads() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON expense_advance")
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "CREATE expense_advance:old SET code = 'ADV-OLD',
                 person = type::record('app_user', $person), currency = 'TRY',
                 amount = 10dec, remaining = 10dec, given_on = '2026-10-01';",
        )
        .bind(("person", manager.actor().to_string()))
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON expense_advance TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;
    let old = advances::row(&handle, "old").await?;
    assert_eq!(old.code, "ADV-OLD");
    assert_eq!(old.company, "the");
    xlarge_module_expense::migrate(&handle).await?;
    let old = advances::row(&handle, "old").await?;
    assert_eq!(old.code, "ADV-OLD");
    assert_eq!(old.company, "the");
    Ok(())
}

/// Two advances do not stop at a silent cap. The action returns the cursor
/// the next page is asked with, and that page is the row the first left out.
#[tokio::test]
async fn advances_page_and_the_action_returns_the_cursor() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    advances::grant(
        &manager,
        NewAdvance {
            person: "mia@example.com".into(),
            amount: d("100"),
            day: Some("2026-10-02".into()),
            account: Some("100".into()),
            note: None,
        },
    )
    .await?;
    // A second grant in the same millisecond shares the number's eight
    // characters. The row is written with its own number so the page is what
    // this test measures.
    handle
        .conn()
        .query(
            "CREATE expense_advance:earlier SET code = 'ADV-2026-EARLIER',
                 company = type::record('company', 'the'),
                 person = type::record('app_user', $person), currency = 'TRY',
                 amount = 50dec, remaining = 50dec, given_on = '2026-10-01';",
        )
        .bind(("person", manager.actor().to_string()))
        .await?
        .check()?;
    let action = xlarge_module_expense::actions::definitions()
        .into_iter()
        .find(|def| def.name == "expense.advances")
        .expect("expense.advances");
    let first = (action.handler)(manager.clone(), serde_json::json!({ "limit": 1 })).await?;
    let rows = first["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "{first}");
    let cursor = first["nextCursor"]
        .as_str()
        .expect("the first page names the next");
    let second =
        (action.handler)(manager, serde_json::json!({ "limit": 1, "cursor": cursor })).await?;
    let more = second["rows"].as_array().expect("rows");
    assert_eq!(more.len(), 1, "{second}");
    assert!(
        second.get("nextCursor").is_none() || second["nextCursor"].is_null(),
        "{second}"
    );
    assert_ne!(rows[0]["id"], more[0]["id"]);
    Ok(())
}

#[tokio::test]
async fn expense_lines_wait_for_the_claim_link() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = selling(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let partner = customer(&handle, "Ankara Ltd").await?;
    reinvoice_product(&manager, "REINV").await?;
    let open = confirmed_order(&manager, &partner).await?;
    let claim = approved(&ada, &manager, "1200").await?;
    let bill =
        || xlarge_module_expense::reinvoice::reinvoice(&manager, asking(&claim, &partner, None));
    handle
        .conn()
        .query("DEFINE EVENT pause_billing ON expense_reinvoice THEN { THROW 'pause' };")
        .await
        .expect("event")
        .check()
        .expect("pause");
    assert!(bill().await.is_err());
    handle
        .conn()
        .query("REMOVE EVENT pause_billing ON expense_reinvoice;")
        .await
        .expect("event")
        .check()
        .expect("resume");
    let stopped = xlarge_platform::db::stopped_after(
        |body| body.contains("CREATE type::record('sales_order_line'"),
        bill(),
    )
    .await;
    assert!(stopped.is_none());
    assert_eq!(
        bill().await.expect_err("already recorded").code,
        "expense.invoiced_already"
    );
    let after = xlarge_module_sales::orders::get(&manager, &open.row.id).await?;
    assert_eq!(after.lines.len(), open.lines.len() + 1);
    Ok(())
}

/// An approved claim goes onto an open order of its own company, and where
/// that company has none, onto an invoice draft of it: another company's open
/// order to the same customer is not a target.
#[tokio::test]
async fn a_claim_is_re_invoiced_in_its_own_company() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = selling(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let partner = customer(&handle, "Ankara Ltd").await?;
    reinvoice_product(&manager, "REINV").await?;
    let first = approved(&ada, &manager, "1200").await?;
    assert_eq!(first.listed.row.company, "the");

    let session = manager.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        manager.actor(),
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let grant = identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
    let home = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let session = home.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, manager.actor(), "south").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let open = confirmed_order(&south, &partner).await?;

    let claim =
        xlarge_module_expense::reinvoice::reinvoice(&south, asking(&first, &partner, None)).await?;
    let advice = xlarge_module_expense::reinvoice::row(
        &handle,
        claim.listed.row.reinvoice.as_deref().expect("a re-invoice"),
    )
    .await?;
    assert_eq!(advice.sales_order, None, "south's order took the line");
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM type::record('invoice', $id)")
        .bind(("id", advice.invoice.expect("a draft invoice")))
        .await?;
    let company: Option<String> = found.take(0)?;
    assert_eq!(company.as_deref(), Some("the"));
    let still = xlarge_module_sales::orders::get(&south, &open.row.id).await?;
    assert_eq!(still.lines.len(), open.lines.len());
    Ok(())
}

#[tokio::test]
async fn year_end_draft_claim_takes_a_fresh_number() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(xlarge_platform::clock::Clock::fixed("2026-12-01T09:00:00Z").unwrap());
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let draft = || NewClaim {
        title: "Journey".into(),
        period: Some("2026-12".into()),
    };
    let old = claims::create(&ada, draft()).await?.listed.row;
    use xlarge_platform::series;
    let version = series::shown_one(&handle, "expense.claim", "UTC")
        .await?
        .unwrap()
        .version;
    series::change(
        &handle,
        "UTC",
        series::Changing {
            id: "expense.claim".into(),
            prefix: Some("EXP-".into()),
            padding: None,
            next_count: None,
            version,
        },
    )
    .await?;
    let moved = claims::update(
        &ada,
        xlarge_module_expense::model::ClaimChange {
            id: old.id,
            version: Some(old.version),
            title: None,
            period: Some("2027-01".into()),
        },
    )
    .await?;
    assert_eq!(moved.listed.row.code, "EXP-2027-0001");
    assert_eq!(
        claims::create(&ada, draft()).await?.listed.row.code,
        "EXP-2026-0002"
    );
    Ok(())
}
