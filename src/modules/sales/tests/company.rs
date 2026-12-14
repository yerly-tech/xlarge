//! A quote and an order belong to one company (spec 189). A person in one
//! company does not list, read, confirm or change another's. A new order
//! takes the company the session is working in. A row written before the
//! field still reads as `company:the`.

use rust_decimal::Decimal;
use xlarge_module_sales::actions;
use xlarge_module_sales::model::{At, Filter, NewLine, NewQuote, QuoteChange};
use xlarge_module_sales::orders::{self, NewOrder, OrderChange};
use xlarge_module_sales::subscriptions::{self, NewSubscription, SubscriptionChange};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;

use crate::rules::ready;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn quote_change(id: &str, version: i64) -> QuoteChange {
    QuoteChange {
        id: id.to_string(),
        version,
        partner: None,
        currency: None,
        valid_until: None,
        note: Some(Some("stolen".into())),
        prepayment_percent: None,
    }
}

fn order_change(id: &str, version: i64) -> OrderChange {
    OrderChange {
        id: id.to_string(),
        version,
        partner: None,
        currency: None,
        note: Some(Some("stolen".into())),
        salesperson: None,
    }
}

async fn company_of(handle: &Handle, table: &str, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company) FROM type::record('{table}', $id)"
        ))
        .bind(("id", id.to_string()))
        .await?;
    response.take(0).map_err(Into::into)
}

#[tokio::test]
async fn a_person_in_one_company_does_not_touch_anothers_quotes_or_orders() -> Result<()> {
    let world = ready().await?;
    let quote = actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: Some("2026-10-31".into()),
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("A visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(
        company_of(&world.handle, "quote", &quote.row.id).await?,
        Some("the".to_string())
    );
    assert_eq!(
        company_of(&world.handle, "sales_order", &order.row.id).await?,
        Some("the".to_string())
    );

    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(
        &world.handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &ada.id).await?;
    let grant =
        identity::sign_in(&world.handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;

    let hidden = actions::get(south.handle(), &quote.row.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the quote").code,
        "sales.quote_not_found"
    );
    let quotes = actions::list(south.handle(), Page::default(), Filter::default()).await?;
    assert!(quotes.rows.iter().all(|row| row.id != quote.row.id));
    let sent = actions::send(
        &south,
        At {
            id: quote.row.id.clone(),
            version: quote.row.version,
        },
    )
    .await;
    assert_eq!(
        sent.expect_err("south does not send the quote").code,
        "sales.quote_not_found"
    );
    let changed = actions::update(&south, quote_change(&quote.row.id, quote.row.version)).await;
    assert_eq!(
        changed.expect_err("south does not change the quote").code,
        "sales.quote_not_found"
    );

    let hidden = orders::get(south.handle(), &order.row.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the order").code,
        "sales.order_not_found"
    );
    let orders = orders::list(south.handle(), Page::default(), Filter::default()).await?;
    assert!(orders.rows.iter().all(|row| row.id != order.row.id));
    let confirmed = orders::confirm(
        &south,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await;
    assert_eq!(
        confirmed
            .expect_err("south does not confirm the order")
            .code,
        "sales.order_not_found"
    );
    let changed = orders::update(&south, order_change(&order.row.id, order.row.version)).await;
    assert_eq!(
        changed.expect_err("south does not change the order").code,
        "sales.order_not_found"
    );

    // The company session hides the other company even with no helper filter.
    let reading = south.handle().company_read();
    let mut response = reading.conn().query("SELECT code FROM quote").await?;
    let seen: Vec<serde_json::Value> = response.take(0)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        !seen.contains(&quote.row.code),
        "a query on the company session still hides the other company's quote; saw {seen}"
    );
    reading
        .conn()
        .query("UPDATE type::record('quote', $id) SET note = 'stolen', version = version + 1")
        .bind(("id", quote.row.id.clone()))
        .await
        .ok();
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE note FROM type::record('quote', $id)")
        .bind(("id", quote.row.id.clone()))
        .await?;
    let note: Option<String> = response.take(0)?;
    assert_eq!(note, None);

    // The same number may be used in the other company. Its series starts at one.
    let theirs = actions::create(
        &south,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    assert_eq!(theirs.row.code, quote.row.code);
    assert_eq!(
        company_of(south.handle(), "quote", &theirs.row.id).await?,
        Some("south".to_string())
    );
    let theirs_order = orders::create(
        &south,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(theirs_order.row.code, order.row.code);
    assert_eq!(
        company_of(south.handle(), "sales_order", &theirs_order.row.id).await?,
        Some("south".to_string())
    );

    // A new order takes the company the session is working in.
    let manager = world.ctx.principal().user.clone();
    identity::add_company_member(&world.handle, "the", &manager).await?;
    identity::add_company_member(&world.handle, "south", &manager).await?;
    let grant = identity::sign_in(
        &world.handle,
        "manager@example.com",
        "a long enough password",
    )
    .await?;
    let in_south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(in_south.current_company().as_deref(), Some("south"));
    let switched = orders::create(
        &in_south,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        company_of(&world.handle, "sales_order", &switched.row.id).await?,
        Some("south".to_string())
    );
    let session = in_south.principal().session.clone().expect("a session");
    identity::set_current_company(&world.handle, &session, &manager, "the").await?;
    let back = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(back.current_company().as_deref(), Some("the"));
    let home = orders::create(
        &back,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        company_of(&world.handle, "sales_order", &home.row.id).await?,
        Some("the".to_string())
    );
    Ok(())
}

/// The order a subscription writes takes the company the subscription
/// belongs to, and the person who wrote it reads it back through the wall.
#[tokio::test]
async fn a_subscription_writes_its_order_in_its_own_company_and_reads_it_back() -> Result<()> {
    let world = ready().await?;
    let draft = subscriptions::create(
        &world.ctx,
        NewSubscription {
            partner: world.customer.clone(),
            product: "VISIT".into(),
            qty: d("2"),
            unit_price: None,
            vat_code: None,
            currency: None,
            period: "monthly".into(),
            start_on: Some("2026-10-01".into()),
            note: None,
        },
    )
    .await?;
    assert_eq!(
        draft.row.company, "the",
        "a new subscription takes a company"
    );
    let active = subscriptions::activate(
        &world.ctx,
        At {
            id: draft.row.id.clone(),
            version: draft.row.version,
        },
    )
    .await?;
    let written = subscriptions::write_now(
        &world.ctx,
        xlarge_module_sales::model::ById {
            id: active.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(
        written.orders.len(),
        1,
        "the person who wrote the order does not read it back"
    );
    let order = &written.orders[0];
    assert_eq!(
        company_of(&world.handle, "sales_order", &order.id).await?,
        Some(draft.row.company.clone()),
        "the order a subscription wrote is not the subscription's company's"
    );
    // The screen reads the subscription through the person's narrowed handle.
    let read = subscriptions::get(world.ctx.handle(), &active.row.id).await?;
    assert_eq!(read.orders.len(), 1);
    assert!(order.code.starts_with("SIP-"), "{}", order.code);
    Ok(())
}

/// The daily job has no company of its own. It writes each subscription's
/// order in the subscription's company, numbered from that company's series,
/// not into the workspace's first company.
#[tokio::test]
async fn the_job_writes_a_subscriptions_order_in_the_subscriptions_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(
        &world.handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &ada.id).await?;
    let grant =
        identity::sign_in(&world.handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let draft = subscriptions::create(
        &south,
        NewSubscription {
            partner: world.customer.clone(),
            product: "VISIT".into(),
            qty: d("2"),
            unit_price: None,
            vat_code: None,
            currency: None,
            period: "monthly".into(),
            start_on: Some("2026-08-31".into()),
            note: None,
        },
    )
    .await?;
    assert_eq!(draft.row.company, "south");
    subscriptions::activate(
        &south,
        At {
            id: draft.row.id.clone(),
            version: draft.row.version,
        },
    )
    .await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    assert_eq!(subscriptions::renew(&machine).await?.written, 2);
    let read = subscriptions::get(&world.handle, &draft.row.id).await?;
    assert_eq!(read.orders.len(), 2);
    for order in &read.orders {
        assert_eq!(
            company_of(&world.handle, "sales_order", &order.id).await?,
            Some("south".to_string()),
            "the job wrote the order into another company"
        );
        assert!(
            order.code.starts_with("SIP-"),
            "the order took no number: {}",
            order.code
        );
    }
    Ok(())
}

/// A person's own renew writes for the companies they are in: another
/// company's due subscription is neither written, nor counted as a failure,
/// nor named.
#[tokio::test]
async fn a_person_renews_only_their_own_company_s_subscriptions() -> Result<()> {
    let world = ready().await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "sales", None, None).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(
        &world.handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &ada.id).await?;
    let grant =
        identity::sign_in(&world.handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let due = async |ctx: &Ctx, vat: &str| -> Result<String> {
        let draft = subscriptions::create(
            ctx,
            NewSubscription {
                partner: world.customer.clone(),
                product: "VISIT".into(),
                qty: d("1"),
                unit_price: None,
                vat_code: Some(vat.into()),
                currency: None,
                period: "monthly".into(),
                start_on: Some("2026-09-30".into()),
                note: None,
            },
        )
        .await?;
        let at = At {
            id: draft.row.id.clone(),
            version: draft.row.version,
        };
        subscriptions::activate(ctx, at).await?;
        Ok(draft.row.id)
    };
    // The other company's: one that would be written and one that would fail.
    let theirs = [
        due(&world.ctx, "KDV20").await?,
        due(&world.ctx, "KDV10").await?,
    ];
    let hers = due(&south, "KDV20").await?;
    let rate = xlarge_module_tax::actions::by_code(&world.handle, "KDV10")
        .await?
        .expect("the rate");
    xlarge_module_tax::actions::archive(&world.handle, &rate.id, rate.version).await?;

    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.about(actions::SUBJECTS)?;
    let answer = registry
        .call(&south, "sales.renew_subscriptions", serde_json::json!({}))
        .await?;
    let read = subscriptions::get(&world.handle, &hers).await?;
    assert_eq!(read.orders.len(), 1);
    assert_eq!(
        answer,
        serde_json::json!({ "written": 1, "orders": [read.orders[0].id], "failed": [] })
    );
    for id in &theirs {
        let read = subscriptions::get(&world.handle, id).await?;
        assert!(read.orders.is_empty(), "she wrote another company's order");
    }
    Ok(())
}

/// A person in one company does not list, read, change or count another's
/// subscription. The company session hides it even with no helper filter.
#[tokio::test]
async fn a_person_in_one_company_does_not_touch_anothers_subscription() -> Result<()> {
    let world = ready().await?;
    let draft = subscriptions::create(
        &world.ctx,
        NewSubscription {
            partner: world.customer.clone(),
            product: "VISIT".into(),
            qty: d("1"),
            unit_price: Some(d("100")),
            vat_code: Some("KDV20".into()),
            currency: None,
            period: "monthly".into(),
            start_on: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(draft.row.company, "the");

    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(
        &world.handle,
        NewUser {
            email: "ada-sub@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &ada.id).await?;
    let grant = identity::sign_in(
        &world.handle,
        "ada-sub@south.example",
        "a long enough password",
    )
    .await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;

    let hidden = subscriptions::get(south.handle(), &draft.row.id).await;
    assert_eq!(
        hidden
            .expect_err("south does not open the subscription")
            .code,
        "sales.no_such_subscription"
    );
    let listed = subscriptions::list(south.handle(), Page::default()).await?;
    assert!(listed.rows.iter().all(|row| row.id != draft.row.id));
    let figures = subscriptions::figures(&south).await?;
    assert_eq!(figures.draft, 0);
    assert_eq!(figures.active, 0);
    let changed = subscriptions::update(
        &south,
        SubscriptionChange {
            id: draft.row.id.clone(),
            version: draft.row.version,
            qty: Some(d("9")),
            unit_price: None,
            period: None,
            note: None,
        },
    )
    .await;
    assert_eq!(
        changed
            .expect_err("south does not change the subscription")
            .code,
        "sales.no_such_subscription"
    );

    let reading = south.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT code FROM sales_subscription")
        .await?;
    let seen: Vec<serde_json::Value> = response.take(0)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        !seen.contains(&draft.row.code),
        "a query on the company session still hides the other company's subscription; saw {seen}"
    );
    reading
        .conn()
        .query(
            "UPDATE type::record('sales_subscription', $id) SET note = 'stolen', version = version + 1",
        )
        .bind(("id", draft.row.id.clone()))
        .await
        .ok();
    let kept = subscriptions::get(&world.handle, &draft.row.id).await?;
    assert_eq!(kept.row.note, None);
    Ok(())
}

/// A subscription written before the field reads as the workspace's first
/// company, and a migrate leaves it readable.
#[tokio::test]
async fn a_subscription_from_before_the_field_still_reads() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON sales_subscription")
        .await?
        .check()?;
    let by = world.ctx.principal().user.clone();
    world
        .handle
        .conn()
        .query(
            "CREATE sales_subscription:old SET code = 'ABO-OLD',
                 partner = type::record('partner', $partner),
                 product = type::record('product', 'visit'),
                 description = 'VISIT Sampling visit', qty = 2dec, unit_price = 800dec,
                 vat_code = 'KDV20', currency = 'TRY', period = 'monthly',
                 start_on = '2026-10-01', next_on = '2026-10-01',
                 salesperson = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);",
        )
        .bind(("partner", world.customer.clone()))
        .bind(("by", by))
        .await?
        .check()?;
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON sales_subscription TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;
    let old = subscriptions::get(&world.handle, "old").await?;
    assert_eq!(old.row.code, "ABO-OLD");
    assert_eq!(old.row.company, "the");
    xlarge_module_sales::migrate(&world.handle).await?;
    let old = subscriptions::get(&world.handle, "old").await?;
    assert_eq!(old.row.code, "ABO-OLD");
    assert_eq!(old.row.company, "the");
    Ok(())
}

#[tokio::test]
async fn a_quote_and_an_order_from_before_the_field_still_read() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON quote")
        .await?
        .check()?;
    world
        .handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON sales_order")
        .await?
        .check()?;
    let by = world.ctx.principal().user.clone();
    world
        .handle
        .conn()
        .query(
            "CREATE quote:old SET code = 'TKF-OLD', partner = type::record('partner', $partner),
                 currency = 'TRY', created_by = type::record('app_user', $by);
             CREATE sales_order:old SET code = 'SIP-OLD',
                 partner = type::record('partner', $partner), currency = 'TRY',
                 salesperson = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);",
        )
        .bind(("partner", world.customer.clone()))
        .bind(("by", by))
        .await?
        .check()?;
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON quote TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');
             DEFINE FIELD OVERWRITE company ON sales_order TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;
    let quote = actions::get(&world.handle, "old").await?;
    assert_eq!(quote.row.code, "TKF-OLD");
    let order = orders::get(&world.handle, "old").await?;
    assert_eq!(order.row.code, "SIP-OLD");
    xlarge_module_sales::migrate(&world.handle).await?;
    let quote = actions::get(world.ctx.handle(), "old").await?;
    assert_eq!(quote.row.code, "TKF-OLD");
    let order = orders::get(world.ctx.handle(), "old").await?;
    assert_eq!(order.row.code, "SIP-OLD");
    Ok(())
}

/// A line is reached through its order. Another company reads no price, no
/// order, no lines and no sale. The order's own company, and an open handle,
/// still do (spec 189).
#[tokio::test]
async fn a_line_of_another_company_has_no_price_and_names_no_sale() -> Result<()> {
    let world = ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: Some("A sampling visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    let line = &order.lines[0].row.id;
    let seller = world.ctx.principal().user.clone();

    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(
        &world.handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &ada.id).await?;
    let grant =
        identity::sign_in(&world.handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;

    assert!(
        xlarge_module_sales::published::line_price(south.handle(), line)
            .await?
            .is_none()
    );
    assert!(
        xlarge_module_sales::published::order_of_line(south.handle(), line)
            .await?
            .is_none()
    );
    assert!(
        xlarge_module_sales::published::line_prices(south.handle(), &order.row.id)
            .await?
            .is_empty()
    );
    assert!(
        !xlarge_module_sales::published::named_on_item(south.handle(), &seller, "VISIT").await?
    );

    let home = world.ctx.handle();
    let price = xlarge_module_sales::published::line_price(home, line)
        .await?
        .expect("the order's company reads its line");
    assert_eq!(price.unit_price, d("100"));
    assert_eq!(
        xlarge_module_sales::published::order_of_line(home, line).await?,
        Some(order.row.id.clone())
    );
    assert_eq!(
        xlarge_module_sales::published::line_prices(home, &order.row.id)
            .await?
            .len(),
        1
    );
    assert!(xlarge_module_sales::published::named_on_item(home, &seller, "VISIT").await?);

    let open = xlarge_module_sales::published::line_price(&world.handle, line).await?;
    assert!(open.is_some(), "an open handle still reads every company");
    Ok(())
}
