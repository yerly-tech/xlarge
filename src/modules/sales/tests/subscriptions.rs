//! Subscriptions, salespeople and targets (spec 018), with a test for each
//! thing that must not happen: a cancelled subscription changed, a period's
//! order written twice, a draft counted as revenue, another person's sales
//! counted as somebody else's.

use rust_decimal::Decimal;
use xlarge_module_sales::model::{At, ById, NewLine};
use xlarge_module_sales::orders::{self, NewOrder, OrderChange};
use xlarge_module_sales::subscriptions::{self, NewSubscription, Subscription, SubscriptionChange};
use xlarge_module_sales::targets::{self, NewTarget, OfMonth};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    db: Db,
    ctx: Ctx,
    handle: Handle,
    customer: String,
}

/// A laboratory on 30 September 2026 that sells a sampling visit for 800 and
/// has a dollar rate of 40 from the 29th, with two salespeople.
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
    for (email, name) in [
        ("manager@example.com", "Manager"),
        ("seller@example.com", "Seller"),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: name.into(),
                role: Role::Manager,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    let grant = identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:product_visit SET product = product:visit,
                 price = 800dec, vat = 'KDV20';",
        )
        .await?
        .check()?;
    xlarge_module_currency::actions::set_rate(
        &handle,
        serde_json::from_value(serde_json::json!({
            "currency": "USD", "day": "2026-09-29", "rate": "40",
        }))
        .expect("a rate"),
        "TRY",
        "2026-09-30",
        &ctx.principal().user,
    )
    .await?;
    Ok(World {
        db,
        ctx,
        handle,
        customer,
    })
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn new_one(world: &World, period: &str, start: &str) -> NewSubscription {
    NewSubscription {
        partner: world.customer.clone(),
        product: "VISIT".into(),
        qty: d("2"),
        unit_price: None,
        vat_code: None,
        currency: None,
        period: period.into(),
        start_on: Some(start.into()),
        note: None,
    }
}

fn at(subscription: &Subscription) -> At {
    At {
        id: subscription.row.id.clone(),
        version: subscription.row.version,
    }
}

/// Draft, active, cancelled: while open its terms change at the version read,
/// a stale version is refused, and a cancelled one changes no more.
#[tokio::test]
async fn a_subscription_is_a_draft_then_active_then_cancelled() -> Result<()> {
    let world = ready().await?;
    let draft = subscriptions::create(&world.ctx, new_one(&world, "monthly", "2026-10-01")).await?;
    assert!(draft.row.code.starts_with("ABO-"), "{}", draft.row.code);
    assert_eq!(
        (draft.row.unit_price, draft.row.vat_code.as_str()),
        (d("800"), "KDV20")
    );
    assert_eq!(
        draft.row.salesperson.as_deref(),
        Some("manager@example.com")
    );
    let active = subscriptions::activate(&world.ctx, at(&draft)).await?;
    assert_eq!(active.row.state, "active");

    let changed = subscriptions::update(
        &world.ctx,
        SubscriptionChange {
            id: active.row.id.clone(),
            version: active.row.version,
            qty: Some(d("3")),
            unit_price: Some(d("750")),
            period: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        (changed.row.qty, changed.row.unit_price),
        (d("3"), d("750"))
    );
    let stale = subscriptions::update(
        &world.ctx,
        SubscriptionChange {
            id: active.row.id.clone(),
            version: active.row.version,
            qty: Some(d("4")),
            unit_price: None,
            period: None,
            note: None,
        },
    )
    .await
    .expect_err("an old version changed it");
    assert_eq!(stale.code, "sales.stale");

    let cancelled = subscriptions::cancel(&world.ctx, at(&changed)).await?;
    assert_eq!(cancelled.row.state, "cancelled");
    let refused = subscriptions::update(
        &world.ctx,
        SubscriptionChange {
            id: cancelled.row.id.clone(),
            version: cancelled.row.version,
            qty: Some(d("5")),
            unit_price: None,
            period: None,
            note: None,
        },
    )
    .await
    .expect_err("a cancelled subscription changed");
    assert_eq!(refused.code, "sales.subscription_cancelled", "{refused:?}");
    let refused = subscriptions::write_now(
        &world.ctx,
        ById {
            id: cancelled.row.id.clone(),
        },
    )
    .await
    .expect_err("a cancelled subscription wrote an order");
    assert_eq!(refused.code, "sales.subscription_not_active");
    Ok(())
}

/// The job writes one draft order for every period due up to today — the end
/// of August and the end of September for one that started on the 31st — and
/// moves the day on to the last day of October; run again, nothing more.
/// "Write it now" writes October's.
#[tokio::test]
async fn the_job_writes_each_period_s_order_once() -> Result<()> {
    let world = ready().await?;
    let draft = subscriptions::create(&world.ctx, new_one(&world, "monthly", "2026-08-31")).await?;
    let active = subscriptions::activate(&world.ctx, at(&draft)).await?;
    // A draft is not written for.
    subscriptions::create(&world.ctx, new_one(&world, "monthly", "2026-08-01")).await?;

    assert_eq!(subscriptions::renew(&world.ctx).await?.written, 2);
    assert_eq!(
        subscriptions::renew(&world.ctx).await?.written,
        0,
        "the second run wrote again"
    );
    let now = subscriptions::get(&world.handle, &active.row.id).await?;
    assert_eq!(now.row.next_on, "2026-10-31");
    let periods: Vec<&str> = now.orders.iter().map(|o| o.period_on.as_str()).collect();
    assert_eq!(periods, ["2026-09-30", "2026-08-31"]);
    assert!(now.orders.iter().all(|o| o.state == "draft"));

    let order = orders::get(&world.ctx, &now.orders[0].id).await?;
    assert_eq!(
        order.row.subscription_code.as_deref(),
        Some(now.row.code.as_str())
    );
    assert_eq!(order.lines.len(), 1);
    assert_eq!(order.net, d("1600.00"));

    let later = subscriptions::write_now(
        &world.ctx,
        ById {
            id: active.row.id.clone(),
        },
    )
    .await?;
    assert_eq!(later.row.next_on, "2026-11-30");
    assert_eq!(later.orders[0].period_on, "2026-10-31");
    Ok(())
}

/// This module's actions and tax's, as the server mounts them.
fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(xlarge_module_tax::actions::definitions())?;
    registry.add(xlarge_module_sales::actions::definitions())?;
    registry.about(xlarge_module_sales::actions::SUBJECTS)?;
    Ok(registry)
}

/// What each renew left in the chain, oldest first.
async fn renewals(handle: &Handle) -> Result<Vec<serde_json::Value>> {
    Ok(xlarge_platform::audit::all(handle)
        .await?
        .into_iter()
        .filter(|entry| entry.action == "sales.renew_subscriptions")
        .map(|entry| entry.after.unwrap_or_default())
        .collect())
}

/// One subscription whose VAT rate was put away does not stop the ones after
/// it, nor hide the orders written before it: the answer and the chain name
/// the orders and the failure. Run again, nothing more is written and the
/// failure is still named; once its rate is back, its order is written.
#[tokio::test]
async fn one_that_cannot_be_renewed_does_not_stop_the_others() -> Result<()> {
    let world = ready().await?;
    let registry = registry()?;
    for module in ["sales", "tax"] {
        xlarge_platform::entitlement::grant(&world.db, "acme", module, None, None).await?;
    }
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let mut ids = Vec::new();
    for (day, vat) in [
        ("2026-09-28", "KDV20"),
        ("2026-09-29", "KDV10"),
        ("2026-09-30", "KDV20"),
    ] {
        let mut one = new_one(&world, "monthly", day);
        one.vat_code = Some(vat.into());
        let draft = subscriptions::create(&world.ctx, one).await?;
        subscriptions::activate(&world.ctx, at(&draft)).await?;
        ids.push(draft.row.id);
    }
    let rate = xlarge_module_tax::actions::by_code(&world.handle, "KDV10")
        .await?
        .expect("the rate");
    let away = registry
        .call(
            &machine,
            "tax.archive",
            serde_json::json!({ "id": rate.id, "version": rate.version }),
        )
        .await?;

    let renew = || registry.call(&machine, "sales.renew_subscriptions", serde_json::json!({}));
    let first = renew().await?;
    let mut written = Vec::new();
    for (id, orders) in ids.iter().zip([1, 0, 1]) {
        let now = subscriptions::get(&world.handle, id).await?;
        assert_eq!(now.orders.len(), orders, "{}", now.row.next_on);
        written.extend(now.orders.into_iter().map(|order| order.id));
    }
    let failed = serde_json::json!([{ "id": ids[1], "code": "sales.vat_put_away" }]);
    let expected = serde_json::json!({ "written": 2, "orders": written, "failed": failed });
    assert_eq!(first, expected);
    assert_eq!(
        renewals(&world.handle).await?,
        std::slice::from_ref(&expected)
    );

    let second = renew().await?;
    let nothing_more = serde_json::json!({ "written": 0, "orders": [], "failed": failed });
    assert_eq!(second, nothing_more);
    assert_eq!(renewals(&world.handle).await?, [expected, nothing_more]);

    registry
        .call(
            &machine,
            "tax.restore",
            serde_json::json!({ "id": rate.id, "version": away["version"] }),
        )
        .await?;
    let third = renew().await?;
    assert_eq!(third["written"], 1);
    assert_eq!(third["failed"], serde_json::json!([]));
    Ok(())
}

/// The job looks every hour: a run that finds nothing due leaves no entry.
#[tokio::test]
async fn a_run_with_nothing_due_leaves_no_entry() -> Result<()> {
    let world = ready().await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "sales", None, None).await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let draft = subscriptions::create(&world.ctx, new_one(&world, "monthly", "2026-10-01")).await?;
    subscriptions::activate(&world.ctx, at(&draft)).await?;
    let answer = registry()?
        .call(&machine, "sales.renew_subscriptions", serde_json::json!({}))
        .await?;
    assert_eq!(answer["written"], 0);
    assert!(renewals(&world.handle).await?.is_empty());
    Ok(())
}

/// What the active subscriptions bring in a month: a yearly one as a twelfth,
/// a dollar one at the day's rate; a draft is counted as a draft and nothing
/// more.
#[tokio::test]
async fn the_recurring_revenue_counts_what_is_active() -> Result<()> {
    let world = ready().await?;
    let monthly =
        subscriptions::create(&world.ctx, new_one(&world, "monthly", "2026-10-01")).await?;
    subscriptions::activate(&world.ctx, at(&monthly)).await?;
    let mut yearly = new_one(&world, "yearly", "2026-10-01");
    yearly.qty = d("1");
    yearly.unit_price = Some(d("1200"));
    let yearly = subscriptions::create(&world.ctx, yearly).await?;
    subscriptions::activate(&world.ctx, at(&yearly)).await?;
    let mut dollars = new_one(&world, "monthly", "2026-10-01");
    dollars.qty = d("1");
    dollars.unit_price = Some(d("10"));
    dollars.currency = Some("USD".into());
    let dollars = subscriptions::create(&world.ctx, dollars).await?;
    subscriptions::activate(&world.ctx, at(&dollars)).await?;
    subscriptions::create(&world.ctx, new_one(&world, "monthly", "2026-10-01")).await?;

    let figures = subscriptions::figures(&world.ctx).await?;
    // 2 × 800, 1200 ÷ 12, 10 × 40.
    assert_eq!(figures.mrr, d("2100.00"));
    assert_eq!((figures.active, figures.draft, figures.unrated), (3, 1, 0));
    Ok(())
}

/// A salesperson's month: the orders confirmed under their name, their net,
/// the target, the share reached and the commission. A draft counts for
/// nobody, and an order handed to another salesperson counts for them.
#[tokio::test]
async fn a_salesperson_s_month_is_their_confirmed_orders_against_their_target() -> Result<()> {
    let world = ready().await?;
    let write = |qty: &str| {
        let ctx = world.ctx.clone();
        let customer = world.customer.clone();
        let qty = d(qty);
        async move {
            let order = orders::create(
                &ctx,
                NewOrder {
                    partner: customer,
                    currency: None,
                    note: None,
                },
            )
            .await?;
            orders::add_line(
                &ctx,
                NewLine {
                    id: order.row.id.clone(),
                    version: None,
                    panel: None,
                    product: Some("VISIT".into()),
                    variant: None,
                    description: None,
                    qty,
                    unit: None,
                    unit_price: None,
                    discount: None,
                    vat_code: None,
                },
            )
            .await?;
            orders::get(&ctx, &order.row.id).await
        }
    };
    let mine = write("2").await?;
    orders::confirm(
        &world.ctx,
        At {
            id: mine.row.id.clone(),
            version: mine.row.version,
        },
    )
    .await?;
    let theirs = write("1").await?;
    let theirs = orders::update(
        &world.ctx,
        OrderChange {
            id: theirs.row.id.clone(),
            version: theirs.row.version,
            partner: None,
            currency: None,
            note: None,
            salesperson: Some("seller@example.com".into()),
        },
    )
    .await?;
    assert_eq!(
        theirs.row.salesperson.as_deref(),
        Some("seller@example.com")
    );
    orders::confirm(
        &world.ctx,
        At {
            id: theirs.row.id.clone(),
            version: theirs.row.version,
        },
    )
    .await?;
    write("5").await?;
    targets::set_target(
        &world.ctx,
        NewTarget {
            person: "manager@example.com".into(),
            month: "2026-09".into(),
            amount: d("2000"),
            commission_rate: Some(d("5")),
        },
    )
    .await?;

    let month = targets::month(
        &world.ctx,
        OfMonth {
            month: Some("2026-09".into()),
        },
    )
    .await?;
    let row = |email: &str| {
        month
            .rows
            .iter()
            .find(|row| row.person == email)
            .cloned()
            .unwrap_or_else(|| panic!("{email} has no row"))
    };
    let manager = row("manager@example.com");
    assert_eq!((manager.orders, manager.revenue), (1, d("1600.00")));
    assert_eq!(manager.target, Some(d("2000")));
    assert_eq!(manager.reached, Some(d("80.0")));
    assert_eq!(manager.commission, Some(d("80.00")));
    let seller = row("seller@example.com");
    assert_eq!(
        (seller.orders, seller.revenue, seller.target),
        (1, d("800.00"), None)
    );

    let refused = targets::set_target(
        &world.ctx,
        NewTarget {
            person: "manager@example.com".into(),
            month: "2026-13".into(),
            amount: d("1"),
            commission_rate: None,
        },
    )
    .await
    .expect_err("a thirteenth month");
    assert_eq!(refused.code, "sales.not_a_month");
    Ok(())
}

/// A loyalty amount taken off a confirmed order is part of that salesperson's
/// month. The order screen already takes it off. The month used to add the
/// lines alone, so commission was paid on the gross before the discount.
#[tokio::test]
async fn a_salespersons_month_takes_off_the_loyalty_discount() -> Result<()> {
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
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
        },
    )
    .await?;
    let statement = xlarge_module_sales::published::loyalty_discount_statement("order")
        .expect("an order takes a loyalty discount");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", order.row.id.clone()))
        .bind(("amount", 9600))
        .await?
        .check()?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(order.row.loyalty_discount, 9600);
    // 800 net and 160 VAT, less 96 spread across the line: 720 net.
    assert_eq!(order.net, d("720.00"));
    orders::confirm(
        &world.ctx,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;

    let month = targets::month(
        &world.ctx,
        OfMonth {
            month: Some("2026-09".into()),
        },
    )
    .await?;
    let manager = month
        .rows
        .iter()
        .find(|row| row.person == "manager@example.com")
        .expect("the manager sold it");
    assert_eq!((manager.orders, manager.revenue), (1, d("720.00")));
    Ok(())
}

/// Two people changing one subscription at the version they both read: one
/// change is kept and the other is told it moved. The second used to find
/// the version moved, change nothing, and be told it was saved (spec 072).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_changes_at_one_version_keep_one_and_refuse_the_other() -> Result<()> {
    let world = ready().await?;
    for round in 0..10 {
        let draft =
            subscriptions::create(&world.ctx, new_one(&world, "monthly", "2026-10-01")).await?;
        let mut tasks = Vec::new();
        for qty in ["3", "4"] {
            let ctx = world.ctx.clone();
            let change = SubscriptionChange {
                id: draft.row.id.clone(),
                version: draft.row.version,
                qty: Some(d(qty)),
                unit_price: None,
                period: None,
                note: None,
            };
            tasks.push(tokio::spawn(async move {
                subscriptions::update(&ctx, change).await.map(|_| ())
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(
                task.await
                    .expect("a writer panicked")
                    .map_err(|err| err.code),
            );
        }
        outcomes.sort();
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("sales.stale".to_string())],
            "round {round}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn late_documents_date_each_renewal_by_period() -> Result<()> {
    let world = ready().await?;
    let draft = subscriptions::create(&world.ctx, new_one(&world, "monthly", "2025-12-31")).await?;
    let active = subscriptions::activate(&world.ctx, at(&draft)).await?;
    let first = subscriptions::write_now(&world.ctx, ById { id: active.row.id }).await?;
    assert_eq!(first.orders[0].code, "SIP-2025-0001");
    assert_eq!(draft.row.code, "ABO-2025-0001");
    Ok(())
}
