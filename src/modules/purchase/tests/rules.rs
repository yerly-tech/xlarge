//! Purchase orders, receipts and material requests (spec 019), with a test
//! for each thing that must not happen: an order approved by the person who
//! asked, or by fewer people than its tier wants; an approved order whose cost
//! moved without a new yes; goods received past what was ordered or into the
//! wrong unit; a request decided by its own requester or out of order.

use rust_decimal::Decimal;
use xlarge_module_purchase::model::{
    At, LineChange, NewBilling, NewLine, NewOrder, NewRequest, NewSupplierPrice, Order,
    OrderChange, Ordering, Receiving,
};
use xlarge_module_purchase::{orders, prices, requests};
use xlarge_platform::approval::{self, Outcome};
use xlarge_platform::clock::LocalDay;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

pub(super) struct World {
    pub(super) db: Db,
    pub(super) handle: Handle,
    pub(super) buyer: Ctx,
    pub(super) manager: Ctx,
    pub(super) boss: Ctx,
    pub(super) supplier: String,
}

pub(super) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

pub(super) async fn ready() -> Result<World> {
    ready_in("TRY").await
}

pub(super) async fn ready_in(currency: &str) -> Result<World> {
    let db = Db::in_memory().await?;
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
    for module in ["stock", "purchase"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed_locations(&handle).await?;
    xlarge_module_purchase::migrate(&handle).await?;
    xlarge_module_purchase::seed(&handle).await?;
    // A return to a supplier writes its invoice (spec 025).
    xlarge_module_invoice::migrate(&handle).await?;
    for (email, role) in [
        ("buyer@example.com", Role::Operator),
        ("manager@example.com", Role::Manager),
        ("boss@example.com", Role::Owner),
        ("staff@example.com", Role::Staff),
    ] {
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
    }
    let supplier = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({
            "name": "Reagent Co", "kind": "supplier", "taxNumber": "1111111114",
        }))
        .expect("a supplier"),
    )
    .await?
    .id;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let buyer = acting_as(&db, &handle, "buyer@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    let boss = acting_as(&db, &handle, "boss@example.com").await?;
    Ok(World {
        db,
        handle,
        buyer,
        manager,
        boss,
        supplier,
    })
}

pub(super) async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

/// A draft for the supplier with one line: `qty` of acid in `unit` at `price`.
pub(super) async fn an_order(world: &World, qty: &str, unit: &str, price: &str) -> Result<Order> {
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d(qty),
            unit: Some(unit.into()),
            unit_price: d(price),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    orders::get(&world.handle, &order.row.id).await
}

pub(super) fn at(order: &Order) -> At {
    At {
        id: order.row.id.clone(),
        version: order.row.version,
    }
}

/// The step a request waits on.
pub(super) async fn step_of(handle: &Handle, order: &str) -> Result<String> {
    let steps: Vec<String> = handle
        .conn()
        .query(
            "LET $request = (SELECT VALUE request FROM type::record('purchase_order', $id))[0];
             SELECT VALUE record::id(id) FROM approval_step
                 WHERE request = type::record('approval_request', $request) AND decision = NONE
                 ORDER BY position LIMIT 1;",
        )
        .bind(("id", order.to_string()))
        .await
        .map_err(AppError::from)?
        .take(1)
        .map_err(AppError::from)?;
    steps
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("no step waiting"))
}

pub(super) async fn decide(world: &World, who: &Ctx, order: &str) -> Result<Outcome> {
    let step = step_of(&world.handle, order).await?;
    approval::decide(
        who,
        &xlarge_module_purchase::approvals::definitions(),
        &step,
        "approved",
    )
    .await
}

/// A draft is numbered, sent, waits for a manager, and is approved with who
/// said yes and when; the person who asked cannot say it.
// invariant 323
// invariant 324
// invariant 325
// invariant 326
// invariant 328
// invariant 329
#[tokio::test]
async fn an_order_is_sent_and_approved_by_somebody_else() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "10", "KG", "12").await?;
    assert!(order.row.code.starts_with("SAS-"), "{}", order.row.code);
    assert_eq!(order.row.state, "draft");
    assert_eq!(order.net, d("120.00"));

    let sent = orders::submit(&world.buyer, at(&order)).await?;
    assert_eq!(sent.row.state, "waiting");
    let refused = orders::submit(&world.buyer, at(&sent))
        .await
        .expect_err("sent twice");
    assert_eq!(refused.code, "purchase.order_not_draft");
    let refused = decide(&world, &world.buyer, &order.row.id)
        .await
        .expect_err("the buyer approved their own order");
    assert_eq!(refused.code, "approvals.asker_cannot_decide");

    assert_eq!(
        decide(&world, &world.manager, &order.row.id).await?,
        Outcome::Approved
    );
    let approved = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(approved.row.state, "approved");
    assert_eq!(
        approved.row.approved_by.as_deref(),
        Some("manager@example.com")
    );
    assert!(approved.row.approved_at.is_some());
    Ok(())
}

/// With the first tier at a thousand, a small order is approved as it is
/// sent; one past ten thousand wants a manager and then the owner.
// invariant 162
// invariant 335
#[tokio::test]
async fn the_tiers_decide_who_must_say_yes() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "DELETE approval_policy WHERE subject = 'purchase.order';
             CREATE approval_policy SET subject = 'purchase.order', from_amount = 1000dec,
                 steps = ['manager'];
             CREATE approval_policy SET subject = 'purchase.order', from_amount = 10000dec,
                 steps = ['manager', 'owner'];",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let small = an_order(&world, "5", "KG", "10").await?;
    let small = orders::submit(&world.buyer, at(&small)).await?;
    assert_eq!(small.row.state, "approved");
    assert_eq!(small.row.approved_by, None);

    let large = an_order(&world, "1000", "KG", "15").await?;
    orders::submit(&world.buyer, at(&large)).await?;
    assert_eq!(
        decide(&world, &world.manager, &large.row.id).await?,
        Outcome::StillWaiting { steps_left: 1 }
    );
    assert_eq!(
        orders::get(&world.handle, &large.row.id).await?.row.state,
        "waiting"
    );
    assert_eq!(
        decide(&world, &world.boss, &large.row.id).await?,
        Outcome::Approved
    );
    assert_eq!(
        orders::get(&world.handle, &large.row.id).await?.row.state,
        "approved"
    );
    Ok(())
}

/// A manager takes an order waiting on the owner while the owner's delegation
/// to them runs — the order was sent before it began — and the order records
/// the manager, the one who decided, as its approver (spec 025).
// invariant 126
// invariant 161
#[tokio::test]
async fn a_delegate_approves_an_order_sent_before_the_delegation_and_is_recorded() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "DELETE approval_policy WHERE subject = 'purchase.order';
             CREATE approval_policy SET subject = 'purchase.order', from_amount = 0dec,
                 steps = ['owner'];",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let order = an_order(&world, "10", "KG", "12").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    let refused = decide(&world, &world.manager, &order.row.id)
        .await
        .expect_err("a manager on their own");
    assert_eq!(refused.code, "approvals.not_senior_enough");

    let today = world.boss.today().to_string();
    xlarge_platform::delegation::lend(
        &world.boss,
        xlarge_platform::delegation::Lending {
            delegate: "manager@example.com".into(),
            starts_on: today.clone(),
            ends_on: today,
            reason: "On leave".into(),
        },
    )
    .await?;
    assert_eq!(
        decide(&world, &world.manager, &order.row.id).await?,
        Outcome::Approved
    );
    let approved = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(approved.row.state, "approved");
    assert_eq!(
        approved.row.approved_by.as_deref(),
        Some("manager@example.com"),
        "the delegate, not the lender (126)"
    );
    Ok(())
}

/// The company's rule: an approved order whose price or quantity
/// changes waits again, at the tier of its new net; one whose note changes
/// does not.
#[tokio::test]
async fn an_approved_order_that_costs_more_is_approved_again() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "10", "KG", "12").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let approved = orders::get(&world.handle, &order.row.id).await?;

    let noted = orders::update(
        &world.buyer,
        OrderChange {
            id: approved.row.id.clone(),
            version: approved.row.version,
            partner: None,
            currency: None,
            note: Some(Some("Mornings only".into())),
            supplier_despatch: None,
        },
    )
    .await?;
    assert_eq!(noted.row.state, "approved", "a note asked for a new yes");

    let line = &noted.lines[0];
    orders::update_line(
        &world.buyer,
        LineChange {
            id: line.id.clone(),
            version: line.version,
            qty: None,
            unit_price: Some(d("13")),
            discount: None,
            expected_on: None,
        },
    )
    .await?;
    let again = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(again.row.state, "waiting", "a new price kept the old yes");
    assert_eq!(again.row.approved_by, None);
    assert_eq!(
        decide(&world, &world.manager, &order.row.id).await?,
        Outcome::Approved
    );
    Ok(())
}

/// Two tonnes ordered: received a tonne at a time onto the shelf, in the
/// supplier's batch, as a thousand kilograms each, valued net of VAT, so the
/// average is the price a kilogram; a third tonne is refused. A second order
/// at another price moves the average, which is never stored.
// invariant 218
// invariant 221
// invariant 222
// invariant 242
// invariant 327
// invariant 337
#[tokio::test]
async fn goods_arrive_in_the_unit_ordered_and_move_the_average() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "2", "TON", "1000").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let line = order.lines[0].id.clone();
    let receiving = |qty: &str| Receiving {
        id: line.clone(),
        qty: d(qty),
        place: "STOCK".into(),
        lot: Some("L-1".into()),
        produced_on: None,
        expires_on: Some("2027-12-31".into()),
    };
    let first = orders::receive(&world.buyer, receiving("1")).await?;
    assert_eq!((first.received, first.left), (d("1"), d("1")));
    assert_eq!(
        orders::get(&world.handle, &order.row.id).await?.row.state,
        "partly_received"
    );
    orders::receive(&world.buyer, receiving("1")).await?;
    assert_eq!(
        orders::get(&world.handle, &order.row.id).await?.row.state,
        "received"
    );
    let refused = orders::receive(&world.buyer, receiving("1"))
        .await
        .expect_err("a third tonne of two");
    assert_eq!(refused.code, "purchase.order_not_approved");

    // A thousand kilograms a tonne, in batch L-1, from the supplier's place.
    let moves: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query(
            "SELECT location.kind AS kind, <string> qty AS qty, lot.code AS lot, reason,
                    reference, <string> value AS value
             FROM stock_move WHERE location.code = 'STOCK' ORDER BY at",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(moves.len(), 2, "{moves:?}");
    for one in &moves {
        assert_eq!(one["qty"], "1000");
        assert_eq!(one["lot"], "L-1");
        assert_eq!(one["reason"], "receipt");
        assert_eq!(one["reference"].as_str(), Some(order.row.code.as_str()));
        assert_eq!(one["value"], "1000");
    }
    let cost = xlarge_module_stock::actions::cost(&world.handle, "ACID").await?;
    assert_eq!(cost.average, Some(d("1")));

    // Each receipt enters the books with it, owed to the supplier (spec 079).
    let due: Vec<xlarge_platform::books::Due> = xlarge_platform::event::pending(&world.handle)
        .await?
        .into_iter()
        .filter(|event| event.name == xlarge_platform::books::DUE)
        .map(|event| xlarge_platform::books::read(&event.payload))
        .collect::<Result<_>>()?;
    assert_eq!(due.len(), 2, "{due:?}");
    for one in &due {
        assert!(one.document.starts_with("receipt:"), "{one:?}");
        assert_eq!(one.kind, "receipt.stock");
        assert_eq!(one.reference, order.row.code);
        assert_eq!(one.partner.as_deref(), Some(world.supplier.as_str()));
        assert_eq!(one.amount, d("1000"));
    }
    assert_ne!(due[0].document, due[1].document);

    let dearer = an_order(&world, "1000", "KG", "2").await?;
    orders::submit(&world.buyer, at(&dearer)).await?;
    decide(&world, &world.manager, &dearer.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: dearer.lines[0].id.clone(),
            qty: d("1000"),
            place: "STOCK".into(),
            lot: Some("L-2".into()),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let cost = xlarge_module_stock::actions::cost(&world.handle, "ACID").await?;
    // 2000 for 2000 kg, then 2000 for 1000 kg: 4000 for 3000.
    assert_eq!(
        cost.average.map(|average| average.round_dp(4)),
        Some(d("1.3333"))
    );
    Ok(())
}

/// An order in dollars is costed at the rate of the receipt's own day, and the
/// move names the currency, the rate and its day.
#[tokio::test]
async fn a_receipt_in_dollars_is_costed_at_its_own_day_s_rate() -> Result<()> {
    dollar_receipt(false).await
}

#[tokio::test]
async fn goods_day_receipt_uses_the_rate_before_the_change() -> Result<()> {
    dollar_receipt(true).await
}

async fn dollar_receipt(late: bool) -> Result<()> {
    let world = ready().await?;
    world.db.set_clock(
        xlarge_platform::clock::Clock::fixed("2026-12-29T09:00:00Z").expect("fixed December clock"),
    );
    let today = world.buyer.today().to_string();
    xlarge_module_currency::actions::set_rate(
        &world.handle,
        serde_json::from_value(
            serde_json::json!({ "currency": "USD", "day": today, "rate": "40" }),
        )
        .expect("a rate"),
        "TRY",
        &today,
        &world.buyer.principal().user,
    )
    .await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: Some("USD".into()),
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("10"),
            unit: None,
            unit_price: d("3"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    if late {
        world.db.advance_days(2);
        let entered = world.buyer.today().to_string();
        xlarge_module_currency::actions::set_rate(
            &world.handle,
            serde_json::from_value(serde_json::json!({"currency":"USD","day":entered,"rate":"50"}))
                .expect("USD rate input"),
            "TRY",
            &entered,
            &world.buyer.principal().user,
        )
        .await?;
        let receive = xlarge_module_purchase::actions::definitions()
            .into_iter()
            .find(|a| a.name == "purchase.receive")
            .expect("purchase.receive action");
        (receive.handler)(
            world.buyer.clone(),
            serde_json::json!({
                "id":order.lines[0].id, "qty":"10","place":"STOCK","movedOn":today
            }),
        )
        .await?;
    } else {
        orders::receive(
            &world.buyer,
            Receiving {
                id: order.lines[0].id.clone(),
                qty: d("10"),
                place: "STOCK".into(),
                lot: None,
                produced_on: None,
                expires_on: None,
            },
        )
        .await?;
    }
    let moved: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query(
            "SELECT <string> value AS value, value_currency, <string> value_rate AS rate,
                    value_rate_day FROM stock_move WHERE location.code = 'STOCK'",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(moved[0]["value"], "1200", "{moved:?}");
    assert_eq!(moved[0]["value_currency"], "USD");
    assert_eq!(moved[0]["rate"], "40");
    assert_eq!(moved[0]["value_rate_day"].as_str(), Some(today.as_str()));
    Ok(())
}

async fn decision_buttons(ctx: &Ctx, id: &str, expected: bool) -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/request.toml"))
        .expect("valid screen");
    let read = xlarge_module_purchase::actions::definitions()
        .into_iter()
        .find(|a| a.name == screen.query.as_ref().expect("registered action").action)
        .expect("registered action");
    let value = (read.handler)(ctx.clone(), serde_json::json!({"id":id})).await?;
    let data = serde_json::json!({"request":value});
    for id in ["approve", "reject"] {
        let button = screen
            .components
            .iter()
            .find(|c| c.id == id)
            .expect("matching component");
        assert_eq!(
            data.pointer(button.properties["when"].as_str().expect("text value"))
                .expect("text value"),
            expected
        );
    }
    Ok(())
}

/// A request is more than nought; a manager decides it, never their own and
/// never a person who is not one; the store prepares, readies and delivers it
/// in that order, each stamped; an approved request becomes one draft order.
// invariant 475
// invariant 522
// invariant 553
#[tokio::test]
async fn a_material_request_is_decided_and_delivered_in_order() -> Result<()> {
    let world = ready().await?;
    let staff = acting_as(&world.db, &world.handle, "staff@example.com").await?;
    let asking = |qty: &str| NewRequest {
        product: "ACID".into(),
        qty: d(qty),
        unit: None,
        note: None,
        needed_by: None,
    };
    let refused = requests::raise(&staff, asking("0"))
        .await
        .expect_err("a request for nothing");
    assert_eq!(refused.code, "purchase.quantity_must_be_positive");
    let raised = requests::raise(&staff, asking("3")).await?;
    assert!(raised.request.code.starts_with("TAL-"));
    assert_eq!(raised.request.requester, "staff@example.com");
    let at = |view: &xlarge_module_purchase::model::RequestView| At {
        id: view.request.id.clone(),
        version: view.request.version,
    };
    decision_buttons(&world.buyer, &raised.request.id, false).await?;
    decision_buttons(&world.manager, &raised.request.id, true).await?;
    let refused = requests::approve(&world.buyer, at(&raised))
        .await
        .expect_err("an operator decided");
    assert_eq!(refused.code, "purchase.managers_decide");
    let own = requests::raise(&world.manager, asking("1")).await?;
    decision_buttons(&world.manager, &own.request.id, false).await?;
    let refused = requests::approve(&world.manager, at(&own))
        .await
        .expect_err("a manager decided their own request");
    assert_eq!(refused.code, "purchase.own_request");

    let refused = requests::advance(&world.manager, at(&raised))
        .await
        .expect_err("prepared before it was decided");
    assert_eq!(refused.code, "purchase.request_cannot_move");
    let approved = requests::approve(&world.manager, at(&raised)).await?;
    decision_buttons(&world.manager, &approved.request.id, false).await?;
    assert_eq!(
        approved.request.decided_by.as_deref(),
        Some("manager@example.com")
    );
    assert!(approved.request.decided_at.is_some());

    let ordered = requests::order(
        &world.manager,
        Ordering {
            id: approved.request.id.clone(),
            partner: world.supplier.clone(),
        },
    )
    .await?;
    assert_eq!(ordered.row.state, "draft");
    assert_eq!(ordered.lines.len(), 1);
    assert_eq!(ordered.lines[0].qty, d("3"));
    let refused = requests::order(
        &world.manager,
        Ordering {
            id: approved.request.id.clone(),
            partner: world.supplier.clone(),
        },
    )
    .await
    .expect_err("ordered twice");
    assert_eq!(refused.code, "purchase.request_not_orderable");

    let mut now = requests::get(&world.handle, &approved.request.id).await?;
    for expected in ["preparing", "ready", "delivered"] {
        now = requests::advance(&world.buyer, at(&now)).await?;
        assert_eq!(now.request.state, expected);
    }
    assert!(now.request.preparing_at.is_some() && now.request.ready_at.is_some());
    assert!(now.request.delivered_at.is_some());
    let refused = requests::advance(&world.buyer, at(&now))
        .await
        .expect_err("delivered twice");
    assert_eq!(refused.code, "purchase.request_cannot_move");
    Ok(())
}

async fn a_partner(world: &World, name: &str, kind: &str) -> Result<String> {
    Ok(xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "name": name, "kind": kind }))
            .expect("a partner"),
    )
    .await?
    .id)
}

/// A request for quotation (spec 025): only a supplier offers, the cheapest is
/// worked out, one winner moved by picking another, an awarded request raises
/// its purchase order once, and then the choice stays.
// invariant 319
// invariant 322
// invariant 331
#[tokio::test]
async fn a_request_for_quotation_is_awarded_and_raises_its_order_once() -> Result<()> {
    use xlarge_module_purchase::model::{NewQuote, NewRfq};
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let other = a_partner(&world, "Glassware Ltd", "both").await?;
    let customer = a_partner(&world, "A customer", "customer").await?;
    let asked = rfqs::add(
        &world.buyer,
        NewRfq {
            product: "ACID".into(),
            qty: d("20"),
            unit: Some("KG".into()),
            currency: None,
            needed_by: Some("2026-11-01".into()),
            note: None,
        },
    )
    .await?;
    assert!(asked.row.code.starts_with("TT-"), "{}", asked.row.code);
    assert_eq!(asked.row.state, "draft");
    let offer = |partner: &str, price: &str| NewQuote {
        currency: None,
        id: asked.row.id.clone(),
        partner: partner.to_string(),
        unit_price: Some(d(price)),
        discount: None,
        line_prices: Vec::new(),
        lead_days: Some(5),
        note: None,
    };
    let err = rfqs::add_quote(&world.buyer, offer(&world.supplier, "10"))
        .await
        .expect_err("a draft takes no offers");
    assert_eq!(err.code, "purchase.rfq_not_open");
    let opened = rfqs::open(
        &world.buyer,
        At {
            id: asked.row.id.clone(),
            version: asked.row.version,
        },
    )
    .await?;
    assert_eq!(opened.row.state, "open");
    let err = rfqs::add_quote(&world.buyer, offer(&customer, "8"))
        .await
        .expect_err("a customer does not offer");
    assert_eq!(err.code, "purchase.not_a_supplier");
    prices::set(
        &world.buyer,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: other.clone(),
            currency: None,
            min_qty: d("20"),
            unit_price: d("99"),
            lead_days: Some(30),
            supplier_code: None,
            valid_from: None,
            valid_to: None,
        },
    )
    .await?;
    let dear = rfqs::add_quote(&world.buyer, offer(&world.supplier, "12.5")).await?;
    let cheap = rfqs::add_quote(&world.buyer, offer(&other, "11.75")).await?;
    let found = rfqs::get(&world.buyer, &asked.row.id).await?;
    assert_eq!(found.cheapest_name.as_deref(), Some("Glassware Ltd"));
    assert_eq!(found.cheapest_price, Some(d("11.75")));
    // Nothing stored says which is cheapest: a cheaper offer moves it (319).
    let cheaper = rfqs::add_quote(&world.buyer, offer(&world.supplier, "11")).await?;
    assert!(rfqs::quote(&world.buyer, &cheaper.id).await?.cheapest);
    assert!(!rfqs::quote(&world.buyer, &cheap.id).await?.cheapest);

    rfqs::award(&world.buyer, &dear.id).await?;
    let awarded = rfqs::get(&world.buyer, &asked.row.id).await?;
    assert_eq!(awarded.row.state, "awarded");
    assert_eq!(awarded.row.winner.as_deref(), Some(dear.id.as_str()));
    // Picking another moves the choice: one winner (331).
    rfqs::award(&world.buyer, &cheap.id).await?;
    let moved = rfqs::get(&world.buyer, &asked.row.id).await?;
    assert_eq!(moved.row.winner.as_deref(), Some(cheap.id.as_str()));
    assert_eq!(moved.quotes.iter().filter(|quote| quote.winner).count(), 1);

    let order = rfqs::order(&world.buyer, &asked.row.id, Some("KDV20A")).await?;
    assert_eq!(order.row.partner, other);
    assert_eq!(order.lines.len(), 1);
    assert_eq!(order.lines[0].unit_price, d("11.75"));
    assert_eq!(order.lines[0].unit.as_deref(), Some("KG"));
    assert_eq!(
        order.lines[0].expected_on,
        Some(
            world
                .buyer
                .today()
                .date
                .checked_add_days(chrono::Days::new(5))
                .unwrap()
                .to_string()
        )
    );
    let edit = |version, unit_price| LineChange {
        id: order.lines[0].id.clone(),
        version,
        qty: Some(d("21")),
        unit_price,
        discount: None,
        expected_on: None,
    };
    let edited =
        orders::update_line(&world.buyer, edit(order.lines[0].version, Some(d("13")))).await?;
    assert_eq!(edited.line.unit_price, d("13"));
    let kept = orders::update_line(&world.buyer, edit(edited.line.version, None)).await?;
    assert_eq!(kept.line.unit_price, d("13"));
    for _ in 0..2 {
        xlarge_module_purchase::migrate(&world.handle).await?;
        let saved = orders::get(&world.handle, &order.row.id).await?;
        assert_eq!(saved.row.code, order.row.code);
        assert_eq!(saved.lines[0].unit_price, d("13"));
    }
    let err = rfqs::order(&world.buyer, &asked.row.id, Some("KDV20A"))
        .await
        .expect_err("ordered once");
    assert_eq!(err.code, "purchase.rfq_not_orderable");
    let err = rfqs::award(&world.buyer, &dear.id)
        .await
        .expect_err("the choice stays once ordered");
    assert_eq!(err.code, "purchase.offer_not_pickable");
    Ok(())
}

/// Further lines on a draft request (spec 178): an offer prices each of them,
/// the screen compares line by line, and the winner's order carries one line
/// per product at the offered price. A one-product request is the test above.
#[tokio::test]
async fn a_request_compares_each_line_and_orders_them_at_the_offered_prices() -> Result<()> {
    use xlarge_module_purchase::model::{NewQuote, NewRfq, NewRfqLine};
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "BASE".into(),
            name: "Sodium hydroxide".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let other = a_partner(&world, "Glassware Ltd", "both").await?;
    let asked = rfqs::add(
        &world.buyer,
        NewRfq {
            product: "ACID".into(),
            qty: d("2"),
            unit: Some("KG".into()),
            currency: None,
            needed_by: None,
            note: None,
        },
    )
    .await?;
    let lined = rfqs::add_line(
        &world.buyer,
        NewRfqLine {
            id: asked.row.id.clone(),
            version: asked.row.version,
            product: "BASE".into(),
            qty: d("5"),
            unit: None,
        },
    )
    .await?;
    assert_eq!(lined.row.version, asked.row.version + 1);
    let opened = rfqs::open(
        &world.buyer,
        At {
            id: asked.row.id.clone(),
            version: lined.row.version,
        },
    )
    .await?;
    let err = rfqs::add_line(
        &world.buyer,
        NewRfqLine {
            id: asked.row.id.clone(),
            version: opened.row.version,
            product: "BASE".into(),
            qty: d("1"),
            unit: None,
        },
    )
    .await
    .expect_err("lines stay once the request is open");
    assert_eq!(err.code, "purchase.rfq_lines_draft");
    let err = world
        .handle
        .conn()
        .query("UPDATE type::record('rfq', $id) SET lines = [], version = version + 1")
        .bind(("id", asked.row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a writer cannot change the lines once open");
    assert_eq!(err.code, "purchase.rfq_lines_draft");
    let offer = |partner: &str, price: &str, line: &str| NewQuote {
        currency: None,
        id: asked.row.id.clone(),
        partner: partner.to_string(),
        unit_price: Some(d(price)),
        discount: None,
        line_prices: vec![Some(d(line))],
        lead_days: None,
        note: None,
    };
    let err = rfqs::add_quote(
        &world.buyer,
        NewQuote {
            currency: None,
            id: asked.row.id.clone(),
            partner: world.supplier.clone(),
            unit_price: Some(d("8")),
            discount: None,
            line_prices: Vec::new(),
            lead_days: None,
            note: None,
        },
    )
    .await
    .expect_err("an offer prices the further line");
    assert_eq!(err.code, "purchase.quote_lines");
    priced_by_one_supplier(&world).await?;
    let supplier = rfqs::add_quote(&world.buyer, offer(&world.supplier, "10", "4")).await?;
    let glass = rfqs::add_quote(&world.buyer, offer(&other, "9", "6")).await?;
    let found = rfqs::get(&world.buyer, &asked.row.id).await?;
    assert_eq!(found.cheapest_name.as_deref(), Some("Glassware Ltd"));
    assert_eq!(found.cheapest_price, Some(d("9")));
    let cheap = |product: &str| {
        found
            .comparison
            .iter()
            .find(|row| row.product == product && row.cheapest)
            .unwrap_or_else(|| panic!("{product} has a cheapest offer"))
    };
    assert_eq!(cheap("ACID").partner_name, "Glassware Ltd");
    assert_eq!(cheap("ACID").unit_price, d("9"));
    assert_eq!(cheap("BASE").partner_name, "Reagent Co");
    assert_eq!(cheap("BASE").unit_price, d("4"));
    assert_eq!(
        found
            .comparison
            .iter()
            .filter(|row| row.product == "BASE")
            .count(),
        2
    );
    rfqs::award(&world.buyer, &supplier.id).await?;
    let _ = glass;
    let order = rfqs::order(&world.buyer, &asked.row.id, Some("KDV20A")).await?;
    assert_eq!(order.lines.len(), 2);
    assert_eq!(order.lines[0].product, "ACID");
    assert_eq!(order.lines[0].qty, d("2"));
    assert_eq!(order.lines[0].unit_price, d("10"));
    assert_eq!(order.lines[1].product, "BASE");
    assert_eq!(order.lines[1].qty, d("5"));
    assert_eq!(order.lines[1].unit_price, d("4"));
    Ok(())
}

/// An offer of another request is never the winner, whoever writes the row.
// invariant 333
#[tokio::test]
async fn an_offer_of_another_request_is_never_the_winner() -> Result<()> {
    use xlarge_module_purchase::model::{NewQuote, NewRfq};
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let mut opened = Vec::new();
    for _ in 0..2 {
        let asked = rfqs::add(
            &world.buyer,
            NewRfq {
                product: "ACID".into(),
                qty: d("1"),
                unit: None,
                currency: None,
                needed_by: None,
                note: None,
            },
        )
        .await?;
        rfqs::open(
            &world.buyer,
            At {
                id: asked.row.id.clone(),
                version: asked.row.version,
            },
        )
        .await?;
        opened.push(asked.row.id);
    }
    let theirs = rfqs::add_quote(
        &world.buyer,
        NewQuote {
            currency: None,
            id: opened[1].clone(),
            partner: world.supplier.clone(),
            unit_price: Some(d("3")),
            discount: None,
            line_prices: Vec::new(),
            lead_days: None,
            note: None,
        },
    )
    .await?;
    let err = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('rfq', $id) SET state = 'awarded',
                 winner = type::record('rfq_quote', $offer), version = version + 1",
        )
        .bind(("id", opened[0].clone()))
        .bind(("offer", theirs.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("an offer of another request");
    assert_eq!(err.code, "purchase.offer_of_another_request");
    assert_eq!(rfqs::get(&world.buyer, &opened[0]).await?.row.winner, None);
    Ok(())
}

/// A supplier is scored once a period, only a supplier, and the scorecard's
/// averages are the rows' (spec 025).
// invariant 320
// invariant 332
// invariant 334
#[tokio::test]
async fn a_supplier_is_scored_once_a_period_and_averaged_from_the_rows() -> Result<()> {
    use xlarge_module_purchase::model::NewEvaluation;
    use xlarge_module_purchase::scorecards;
    let world = ready().await?;
    let customer = a_partner(&world, "A customer", "customer").await?;
    let score = |partner: &str, period: &str, q: i64, dlv: i64, p: i64| NewEvaluation {
        partner: partner.to_string(),
        period: period.to_string(),
        quality: q,
        delivery: dlv,
        price: p,
        note: None,
    };
    scorecards::evaluate(&world.buyer, score(&world.supplier, "2026-q2", 4, 5, 3)).await?;
    let err = scorecards::evaluate(&world.buyer, score(&world.supplier, "2026-Q2", 1, 1, 1))
        .await
        .expect_err("twice for one period");
    assert_eq!(err.code, "purchase.evaluated_for_period");
    let err = world
        .handle
        .conn()
        .query(
            "CREATE supplier_evaluation SET partner = type::record('partner', $partner),
                 period = '2026-Q2', quality = 1, delivery = 1, price = 1,
                 by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
        )
        .bind(("partner", world.supplier.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from);
    assert!(
        err.is_err(),
        "the database refuses a second score for a period too"
    );
    let err = scorecards::evaluate(&world.buyer, score(&customer, "2026-Q2", 3, 3, 3))
        .await
        .expect_err("a customer is not scored");
    assert_eq!(err.code, "purchase.not_a_supplier");
    let err = scorecards::evaluate(&world.buyer, score(&world.supplier, "2026-Q3", 6, 3, 3))
        .await
        .expect_err("out of 1 to 5");
    assert_eq!(err.code, "purchase.score_one_to_five");
    scorecards::evaluate(&world.buyer, score(&world.supplier, "2026-Q3", 2, 4, 4)).await?;

    let cards = scorecards::scorecard(&world.handle).await?;
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.periods, 2);
    assert_eq!(card.quality, d("3"));
    assert_eq!(card.delivery, d("4.5"));
    assert_eq!(card.price, d("3.5"));
    assert_eq!(card.overall, d("3.67"));
    Ok(())
}

/// Goods of a receipt go back to their supplier (spec 025): never more than
/// is left of it, off the shelf at the cost they came in at, and with the
/// invoice their returner issues — of type IADE, to the supplier, naming the
/// supplier's invoice, its line the purchase's VAT and price for the quantity
/// sent back, which nobody changes by hand.
#[tokio::test]
async fn a_return_to_the_supplier_moves_the_stock_out_and_writes_the_iade_invoice() -> Result<()> {
    use xlarge_module_purchase::model::NewReturn;
    use xlarge_module_purchase::returns;
    let world = ready().await?;
    let order = an_order(&world, "10", "KG", "12").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("10"),
            place: "STOCK".into(),
            lot: Some("L-9".into()),
            produced_on: None,
            expires_on: Some("2027-12-31".into()),
        },
    )
    .await?;
    let receipts: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_receipt")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let receipt = receipts[0].clone();
    let sending = |qty: &str| NewReturn {
        receipt: receipt.clone(),
        qty: d(qty),
        reason: "Broken seal".into(),
        supplier_invoice_number: "ABC2026000000123".into(),
        supplier_invoice_date: "2026-10-01".into(),
    };
    let err = returns::send_back(&world.buyer, sending("11"))
        .await
        .expect_err("more than was received");
    assert_eq!(err.code, "purchase.returns_more_than_received");

    let back = returns::send_back(&world.buyer, sending("4")).await?;
    assert!(back.code.starts_with("TIA-"), "{}", back.code);
    // The receipt's cost, 120, prorated: four of ten.
    assert_eq!(back.value, d("48.00"));
    // The value leaves the average with the quantity it belongs to: six of the
    // ten kilograms remain, worth 72.00, at 12.00 each. Written positive, the
    // return looked like a receipt and left 6 kg at 168.00, an average of 28.
    let cost = xlarge_module_stock::actions::cost(&world.handle, "ACID").await?;
    assert_eq!(cost.on_hand_qty, d("6"), "{cost:?}");
    assert_eq!(cost.on_hand_value, d("72.00"), "{cost:?}");
    assert_eq!(cost.average, Some(d("12.00")), "{cost:?}");
    let moved: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query("SELECT reason, reference FROM stock_move WHERE reference = $code")
        .bind(("code", back.code.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(moved.len(), 2, "off the shelf onto the supplier's place");
    assert!(moved.iter().all(|row| row["reason"] == "return"));

    let invoice = back.invoice.clone().expect("its invoice");
    let written = xlarge_module_invoice::invoices::get(&world.handle, &invoice).await?;
    assert_eq!(written.row.kind, "return");
    assert_eq!(written.row.partner, world.supplier);
    assert_eq!(
        written.row.refers_to_number.as_deref(),
        Some("ABC2026000000123")
    );
    assert_eq!(written.row.refers_to_date.as_deref(), Some("2026-10-01"));
    assert_eq!(written.lines.len(), 1);
    assert_eq!(written.lines[0].row.qty, d("4"));
    assert_eq!(written.lines[0].row.unit_price, d("12"));
    assert_eq!(written.lines[0].row.vat_rate, d("20"));
    assert_eq!(written.gross, d("57.60"), "the purchase's VAT, prorated");
    assert!(written.draft && !written.editable);
    let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
    let ubl = xlarge_module_invoice::ubl::document(&written, &seller);
    assert!(
        ubl.contains("<cbc:InvoiceTypeCode>IADE</cbc:InvoiceTypeCode>"),
        "{ubl}"
    );
    assert!(
        ubl.contains("<cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>ABC2026000000123</cbc:ID><cbc:IssueDate>2026-10-01</cbc:IssueDate>"),
        "{ubl}"
    );

    // Nobody changes its lines by hand: not through the invoice's actions,
    // and not straight to the table.
    let err = xlarge_module_invoice::invoices::remove_line(&world.buyer, &written.lines[0].row.id)
        .await
        .expect_err("a return's line");
    assert_eq!(err.code, "invoice.return_from_the_purchase");
    let err = world
        .handle
        .conn()
        .query("UPDATE type::record('invoice_line', $line) SET unit_price = 1dec")
        .bind(("line", written.lines[0].row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a sealed line");
    assert_eq!(err.code, "invoice.return_from_the_purchase");

    // The rest of the receipt may go back, and then nothing more.
    returns::send_back(&world.buyer, sending("6")).await?;
    let err = returns::send_back(&world.buyer, sending("1"))
        .await
        .expect_err("nothing left");
    assert_eq!(err.code, "purchase.returns_more_than_received");
    Ok(())
}

/// What a refused return would leave behind: its lines on the stock ledger,
/// its invoice and its own row.
async fn left_by_returns(world: &World) -> Result<(i64, i64, i64)> {
    let mut response = world
        .handle
        .conn()
        .query(
            "RETURN count(SELECT id FROM stock_move WHERE reason = 'return');
             RETURN count(SELECT id FROM invoice WHERE kind = 'return');
             RETURN count(SELECT id FROM purchase_return);",
        )
        .await
        .map_err(AppError::from)?;
    let moves: Option<i64> = response.take(0).map_err(AppError::from)?;
    let invoices: Option<i64> = response.take(1).map_err(AppError::from)?;
    let returns: Option<i64> = response.take(2).map_err(AppError::from)?;
    Ok((
        moves.unwrap_or_default(),
        invoices.unwrap_or_default(),
        returns.unwrap_or_default(),
    ))
}

/// An order of `qty` received in one go onto STOCK: its receipt.
async fn received_in_full(world: &World, qty: &str) -> Result<String> {
    let order = an_order(world, qty, "KG", "12").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(world, &world.manager, &order.row.id).await?;
    orders::receive(&world.buyer, acid_on(&order.lines[0].id, qty)).await?;
    let receipts: Vec<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM purchase_receipt
             WHERE order_line = type::record('purchase_order_line', $line)",
        )
        .bind(("line", order.lines[0].id.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(receipts.into_iter().next().expect("its receipt"))
}

pub(super) fn sending_back(receipt: &str, qty: &str) -> xlarge_module_purchase::model::NewReturn {
    xlarge_module_purchase::model::NewReturn {
        receipt: receipt.to_string(),
        qty: d(qty),
        reason: "Broken seal".into(),
        supplier_invoice_number: "ABC2026000000123".into(),
        supplier_invoice_date: "2026-10-01".into(),
    }
}

/// The supplier's card, saying what they are to the workspace.
async fn partner_is(world: &World, kind: &str) -> Result<()> {
    let card = xlarge_module_partners::actions::get(&world.handle, &world.supplier).await?;
    xlarge_module_partners::actions::update(
        &world.handle,
        &card.id,
        serde_json::from_value(serde_json::json!({ "version": card.version, "kind": kind }))
            .expect("a change of kind"),
    )
    .await
    .map(|_| ())
}

/// A return whose invoice is refused sends no goods back, however often it is
/// tried: the supplier's card says customer, so there is nobody to write the
/// return invoice to. With the card put right the receipt's ten go back once,
/// under the first number of the series, and no more than them.
#[tokio::test]
async fn a_return_whose_invoice_is_refused_moves_no_goods() -> Result<()> {
    use xlarge_module_purchase::returns;
    let world = ready().await?;
    let receipt = received_in_full(&world, "10").await?;
    received_in_full(&world, "20").await?;
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("30"));

    partner_is(&world, "customer").await?;
    for _ in 0..2 {
        let refused = returns::send_back(&world.buyer, sending_back(&receipt, "10"))
            .await
            .expect_err("no supplier to write the invoice to");
        assert_eq!(refused.code, "invoice.not_a_supplier");
        assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("30"));
        assert_eq!(left_by_returns(&world).await?, (0, 0, 0));
    }

    partner_is(&world, "supplier").await?;
    let back = returns::send_back(&world.buyer, sending_back(&receipt, "10")).await?;
    assert!(back.code.ends_with("-0001"), "{}", back.code);
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("20"));
    let refused = returns::send_back(&world.buyer, sending_back(&receipt, "10"))
        .await
        .expect_err("the receipt's goods all went back");
    assert_eq!(refused.code, "purchase.returns_more_than_received");
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("20"));
    // Two lines: off the shelf and onto the supplier's place.
    assert_eq!(left_by_returns(&world).await?, (2, 1, 1));
    Ok(())
}

/// A return stopped at its own row, after its goods and its invoice were
/// written, leaves none of them and gives its number back. Sent again, the
/// goods go back once, with one sealed invoice that names the return.
#[tokio::test]
async fn a_return_stopped_half_way_leaves_nothing() -> Result<()> {
    use xlarge_module_purchase::returns;
    let world = ready().await?;
    let receipt = received_in_full(&world, "10").await?;
    // The stop: the return's own write fails, as a crash or the receipt's
    // rule there would, after the goods and the invoice.
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT stopped_here ON TABLE purchase_return WHEN $event = 'CREATE'
             THEN { THROW '{\"code\":\"test.stopped_here\"}' };",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let stopped = returns::send_back(&world.buyer, sending_back(&receipt, "4"))
        .await
        .expect_err("the return was stopped");
    assert_eq!(stopped.code, "test.stopped_here");
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("10"));
    assert_eq!(left_by_returns(&world).await?, (0, 0, 0));

    world
        .handle
        .conn()
        .query("REMOVE EVENT stopped_here ON TABLE purchase_return;")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let back = returns::send_back(&world.buyer, sending_back(&receipt, "4")).await?;
    assert!(back.code.ends_with("-0001"), "{}", back.code);
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("6"));
    assert_eq!(left_by_returns(&world).await?, (2, 1, 1));
    let invoice = back.invoice.clone().expect("its invoice");
    let written = xlarge_module_invoice::invoices::get(&world.handle, &invoice).await?;
    assert!(written.draft && !written.editable);
    assert_eq!(
        written.row.note,
        Some(format!("{}: Broken seal", back.code))
    );
    Ok(())
}

/// Ten kilograms of acid ordered at `price`, received in one go and billed at
/// what the paper says: the receipt and the supplier's invoice.
async fn billed_at(
    world: &World,
    price: &str,
    net: Option<&str>,
    vat: Option<&str>,
) -> Result<(String, String)> {
    let order = an_order(world, "10", "KG", price).await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(world, &world.manager, &order.row.id).await?;
    orders::receive(&world.buyer, acid_on(&order.lines[0].id, "10")).await?;
    let receipts: Vec<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM purchase_receipt
             WHERE order_line = type::record('purchase_order_line', $line)",
        )
        .bind(("line", order.lines[0].id.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    // The number `sending_back` names, typed another way.
    let bill = xlarge_module_purchase::supplier_invoices::enter(
        &world.buyer,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "abc 2026 000000123".into(),
            day: world.buyer.today().to_string(),
            net: net.map(|net| Some(d(net))),
            vat: vat.map(|vat| Some(d(vat))),
        },
    )
    .await?;
    Ok((receipts.into_iter().next().expect("its receipt"), bill.id))
}

/// The return invoice a return wrote.
async fn return_invoice(
    world: &World,
    back: &xlarge_module_purchase::model::PurchaseReturn,
) -> Result<xlarge_module_invoice::model::Invoice> {
    let id = back.invoice.clone().expect("its invoice");
    xlarge_module_invoice::invoices::get(&world.handle, &id).await
}

/// Goods ordered at 100 and billed at 110 all go back: the return invoice is
/// the bill's 130, VAT and all, so the bill asks for nothing more and no
/// payment of it is taken.
#[tokio::test]
async fn a_full_return_leaves_nothing_open_on_a_bill_at_another_price() -> Result<()> {
    use xlarge_module_purchase::model::NewSupplierPayment;
    use xlarge_module_purchase::{payments, returns};
    // The VAT left empty is the order's 20, so the paper's own rate is not the
    // line's; a VAT at the line's rate; a paper below the order; one that asks
    // no VAT at all; and one whose share of a kilogram never ends.
    for (net, vat, gross) in [
        ("110", None, "130"),
        ("110", Some("22"), "132"),
        ("90", Some("18"), "108"),
        ("110", Some("0"), "110"),
        ("108.33", Some("21.67"), "130"),
        ("33.37", Some("6.66"), "40.03"),
        ("0", Some("0"), "0"),
    ] {
        let world = ready().await?;
        let (receipt, bill) = billed_at(&world, "10", Some(net), vat).await?;
        assert_eq!(
            payments::settled(&world.handle, &bill).await?.open,
            d(gross)
        );

        let back = returns::send_back(&world.buyer, sending_back(&receipt, "10")).await?;
        let written = return_invoice(&world, &back).await?;
        assert_eq!(written.net, d(net), "{net} and {vat:?}");
        assert_eq!(written.gross, d(gross), "{net} and {vat:?}");
        let settled = payments::settled(&world.handle, &bill).await?;
        assert_eq!(settled.returned, d(gross), "{net} and {vat:?}");
        assert!(settled.open.is_zero(), "{net} and {vat:?}: {settled:?}");
        assert!(settled.credit.is_zero(), "{net} and {vat:?}: {settled:?}");

        let refused = payments::record(
            &world.buyer,
            NewSupplierPayment {
                id: bill.clone(),
                paid_on: world.buyer.today().to_string(),
                amount: d("0.01"),
                method: "cash".into(),
                reference: None,
            },
        )
        .await
        .expect_err("the goods all went back");
        assert_eq!(refused.code, "purchase.pays_more_than_open");
        // The goods leave at the cost they came in at, whatever the paper said.
        assert_eq!(back.value, d("100"));
    }
    Ok(())
}

/// Four of ten kilograms billed at 1050 take four tenths of the bill's goods
/// and of its VAT, and the other six the rest.
#[tokio::test]
async fn a_return_takes_its_share_of_the_bill_it_names() -> Result<()> {
    use xlarge_module_purchase::{payments, returns};
    for (vat, share, open) in [(None, "80", "750"), (Some("210"), "84", "756")] {
        let world = ready().await?;
        let (receipt, bill) = billed_at(&world, "100", Some("1050"), vat).await?;
        let back = returns::send_back(&world.buyer, sending_back(&receipt, "4")).await?;
        let written = return_invoice(&world, &back).await?;
        assert_eq!((written.net, written.vat), (d("420"), d(share)));
        assert_eq!(written.lines[0].row.unit_price, d("105"));
        if vat.is_some() {
            assert_eq!(
                written.lines[0].row.vat_rate,
                d("20"),
                "the line's own rate"
            );
        }
        let settled = payments::settled(&world.handle, &bill).await?;
        assert_eq!(settled.returned, written.gross);
        assert_eq!(settled.open, d(open));

        returns::send_back(&world.buyer, sending_back(&receipt, "6")).await?;
        let settled = payments::settled(&world.handle, &bill).await?;
        assert!(settled.open.is_zero(), "{settled:?}");
        assert!(settled.credit.is_zero(), "{settled:?}");
    }
    Ok(())
}

/// A bill entered at the order's own figures, a bill from before bills kept
/// those figures, and a number nobody entered a bill under all send goods back
/// at the order's price and rate.
#[tokio::test]
async fn a_return_on_a_bill_at_the_order_s_figures_is_priced_by_the_order() -> Result<()> {
    use xlarge_module_purchase::{payments, returns};
    let world = ready().await?;
    // 100.0333 and its VAT round to 100.03 and 20.01 on the paper.
    let (receipt, bill) = billed_at(&world, "10.00333", None, None).await?;
    let before = payments::settled(&world.handle, &bill).await?;
    assert_eq!(before.gross, d("120.04"));
    let back = returns::send_back(&world.buyer, sending_back(&receipt, "4")).await?;
    let written = return_invoice(&world, &back).await?;
    assert_eq!(written.lines[0].row.unit_price, d("10.00333"));
    assert_eq!(written.lines[0].row.vat_rate, d("20"));
    assert_eq!((written.net, written.vat), (d("40.01"), d("8.00")));
    let after = payments::settled(&world.handle, &bill).await?;
    assert_eq!(after.returned, d("48.01"));

    // What the paper would have been at the order's prices is kept with it.
    let Err(changed) = world
        .handle
        .guarded(
            "UPDATE type::record('purchase_invoice', $id)
             SET at_price = 1dec, version = version + 1",
        )
        .bind("id", bill.clone())
        .run()
        .await
    else {
        panic!("a bill's own figures were changed");
    };
    assert_eq!(changed.code, "db.readonly");

    let world = ready().await?;
    let (receipt, bill) = billed_at(&world, "10", Some("110"), None).await?;
    world
        .handle
        .conn()
        .query(
            "LET $old = (SELECT * OMIT id, owed, at_price, at_rates
                 FROM ONLY type::record('purchase_invoice', $id));
             CREATE purchase_invoice:old CONTENT object::extend($old, { number: 'OLD-1' });",
        )
        .bind(("id", bill.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let mut old = sending_back(&receipt, "5");
    old.supplier_invoice_number = "OLD-1".into();
    let back = returns::send_back(&world.buyer, old).await?;
    assert_eq!(return_invoice(&world, &back).await?.gross, d("60"));
    let settled = payments::settled(&world.handle, "old").await?;
    assert_eq!((settled.returned, settled.open), (d("60"), d("70")));

    let mut unknown = sending_back(&receipt, "5");
    unknown.supplier_invoice_number = "NOBODY-1".into();
    let back = returns::send_back(&world.buyer, unknown).await?;
    assert_eq!(return_invoice(&world, &back).await?.gross, d("60"));
    assert_eq!(
        payments::settled(&world.handle, &bill).await?.open,
        d("130")
    );
    Ok(())
}

/// Two people changing one order at the version they both read: one note is
/// kept and the other is told the order moved, not that it was saved (spec
/// 072).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_changes_at_one_version_keep_one_and_refuse_the_other() -> Result<()> {
    let world = ready().await?;
    for round in 0..10 {
        let order = orders::create(
            &world.buyer,
            NewOrder {
                partner: world.supplier.clone(),
                currency: None,
                note: None,
            },
        )
        .await?;
        let mut tasks = Vec::new();
        for note in ["Mornings only", "Afternoons only"] {
            let ctx = world.buyer.clone();
            let change = OrderChange {
                id: order.row.id.clone(),
                version: order.row.version,
                partner: None,
                currency: None,
                note: Some(Some(note.into())),
                supplier_despatch: None,
            };
            tasks.push(tokio::spawn(async move {
                orders::update(&ctx, change).await.map(|_| ())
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
            vec![Ok(()), Err("purchase.stale".to_string())],
            "round {round}"
        );
    }
    let _ = &world.db;
    Ok(())
}

/// The books' entries a supplier's invoice told, by kind, with their amounts.
async fn told_by_invoices(handle: &Handle) -> Result<Vec<(String, Decimal, String)>> {
    Ok(xlarge_platform::event::pending(handle)
        .await?
        .into_iter()
        .filter(|event| event.name == xlarge_platform::books::DUE)
        .map(|event| xlarge_platform::books::read(&event.payload))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|due| due.document.starts_with("supplier_invoice:"))
        .map(|due| (due.kind, due.amount, due.partner.unwrap_or_default()))
        .collect())
}

/// A supplier's invoice bills what arrived on an order, once: its VAT from the
/// lines unless the paper says otherwise, and what it asks beyond or below
/// what the goods were received at, told to the books with the invoice; the
/// same number from the same supplier is entered once (spec 079).
#[tokio::test]
async fn a_supplier_s_invoice_bills_what_arrived_once() -> Result<()> {
    use xlarge_module_purchase::model::NewSupplierInvoice;
    use xlarge_module_purchase::supplier_invoices;
    let world = ready().await?;
    let received = |order: &Order, qty: &str| Receiving {
        id: order.lines[0].id.clone(),
        qty: d(qty),
        place: "STOCK".into(),
        lot: None,
        produced_on: None,
        expires_on: None,
    };
    let approved = |qty: &'static str, price: &'static str| {
        let world = &world;
        async move {
            let order = an_order(world, qty, "KG", price).await?;
            orders::submit(&world.buyer, at(&order)).await?;
            decide(world, &world.manager, &order.row.id).await?;
            orders::get(&world.handle, &order.row.id).await
        }
    };
    let today = world.buyer.today().to_string();
    // What the form sends: a box left empty is the order's own figure.
    let sent: NewSupplierInvoice = xlarge_platform::wire::read(serde_json::json!({
        "id": "X", "number": "N-1", "day": today, "net": "1.050,50", "vat": "",
    }))?;
    assert_eq!((sent.net, sent.vat), (Some(Some(d("1050.50"))), Some(None)));
    let bill = |order: &Order, number: &str, net: Option<&str>| NewSupplierInvoice {
        id: order.row.id.clone(),
        number: number.into(),
        day: today.clone(),
        net: Some(net.map(d)),
        vat: None,
    };

    // Ten kilograms at 100, arriving in two receipts: 1000 received.
    let order = approved("10", "100").await?;
    orders::receive(&world.buyer, received(&order, "4")).await?;
    orders::receive(&world.buyer, received(&order, "6")).await?;
    assert!(orders::get(&world.handle, &order.row.id).await?.billable);

    // The paper asks 1050 for them; its VAT is the line's rate.
    let rate = order.lines[0].vat_rate;
    let invoice =
        supplier_invoices::enter(&world.buyer, bill(&order, "ABC2026000000012", Some("1050")))
            .await?;
    let vat = d("1000") * rate / Decimal::ONE_HUNDRED;
    assert_eq!((invoice.net, invoice.vat), (d("1050"), vat));
    assert_eq!((invoice.received, invoice.difference), (d("1000"), d("50")));
    // The VAT line and the price line are written together. The outbox
    // lists them oldest first, and two written in one moment can share
    // that time. No screen shows this pair, so the test sorts.
    let mut told = told_by_invoices(&world.handle).await?;
    told.sort();
    let mut expected = vec![
        ("supplier.vat".to_string(), vat, world.supplier.clone()),
        (
            "supplier.dearer".to_string(),
            d("50"),
            world.supplier.clone(),
        ),
    ];
    expected.sort();
    assert_eq!(told, expected);
    let after = orders::get(&world.handle, &order.row.id).await?;
    assert!(!after.billable && after.invoiced, "{:?}", after.invoices);

    // Nothing left to bill; and the supplier's number is theirs once,
    // however it is typed.
    let err = supplier_invoices::enter(&world.buyer, bill(&order, "X-1", None))
        .await
        .expect_err("billed");
    assert_eq!(err.code, "purchase.nothing_to_bill");
    let second = approved("5", "100").await?;
    orders::receive(&world.buyer, received(&second, "5")).await?;
    let err = supplier_invoices::enter(&world.buyer, bill(&second, " abc2026 000000012", None))
        .await
        .expect_err("entered");
    assert_eq!(err.code, "purchase.invoice_already_entered");

    // Asking less than received comes off the goods; at the order's own
    // prices there is no difference to tell.
    let cheaper =
        supplier_invoices::enter(&world.buyer, bill(&second, "ABC2026000000013", Some("480")))
            .await?;
    assert_eq!(cheaper.difference, d("-20"));
    // Events written in one transaction share a time, so their order back is
    // not fixed: look for the difference among them, not at the last one.
    let told = told_by_invoices(&world.handle).await?;
    assert!(
        told.iter()
            .any(|(kind, amount, _)| kind == "supplier.cheaper" && *amount == d("20")),
        "the difference is told: {told:?}"
    );
    let third = approved("1", "100").await?;
    orders::receive(&world.buyer, received(&third, "1")).await?;
    supplier_invoices::enter(&world.buyer, bill(&third, "ABC2026000000014", None)).await?;
    let more = told_by_invoices(&world.handle).await?;
    assert_eq!(
        more.len(),
        told.len() + 1,
        "only the VAT: the paper says what the order did"
    );

    // An invoice is kept as it was entered.
    let Err(err) = world.handle.guarded("DELETE purchase_invoice;").run().await else {
        panic!("an invoice was deleted");
    };
    assert_eq!(err.code, "purchase.invoice_is_kept");
    Ok(())
}

#[tokio::test]
async fn a_material_request_past_its_day_rings_its_asker_once() -> Result<()> {
    let world = ready().await?;
    let staff = acting_as(&world.db, &world.handle, "staff@example.com").await?;
    let asking = |needed_by: Option<&str>| NewRequest {
        product: "ACID".into(),
        qty: d("2"),
        unit: None,
        note: None,
        needed_by: needed_by.map(str::to_string),
    };
    let late = requests::raise(&staff, asking(Some("2020-01-01"))).await?;
    assert_eq!(late.request.needed_by.as_deref(), Some("2020-01-01"));
    requests::raise(&staff, asking(Some("2999-01-01"))).await?;
    requests::raise(&staff, asking(None)).await?;
    let refused = requests::raise(&staff, asking(Some("soon")))
        .await
        .expect_err("not a day");
    assert_eq!(refused.code, "purchase.bad_day");

    let told = || async {
        let mut found = world
            .handle
            .conn()
            .query("SELECT VALUE code FROM notification WHERE user = $user")
            .bind(("user", staff.actor().to_string()))
            .await
            .map_err(AppError::from)?;
        let codes: Vec<String> = found.take(0).map_err(AppError::from)?;
        Ok::<_, AppError>(codes)
    };
    // However often the rules run, the asker is told of the late one once.
    xlarge_platform::notify::evaluate(&world.manager).await?;
    xlarge_platform::notify::evaluate(&world.manager).await?;
    assert_eq!(told().await?, vec!["purchase.alert.request_overdue"]);
    Ok(())
}

/// A payment settles the supplier invoice, never above what is open. A return
/// that names the invoice lowers what is open. The row is voided with a
/// reason and never edited or deleted. Two payments of the same remainder at
/// once leave one (spec 142).
#[tokio::test]
async fn a_supplier_payment_never_takes_more_than_is_open_and_is_voided_never_deleted() -> Result<()>
{
    use xlarge_module_purchase::model::{NewReturn, NewSupplierPayment, VoidSupplierPayment};
    use xlarge_module_purchase::{payments, returns, supplier_invoices};
    let world = ready().await?;
    let today = world.buyer.today().to_string();
    let received = |order: &Order| Receiving {
        id: order.lines[0].id.clone(),
        qty: d("10"),
        place: "STOCK".into(),
        lot: None,
        produced_on: None,
        expires_on: None,
    };
    let paying = |id: &str, amount: &str, on: &str| NewSupplierPayment {
        id: id.to_string(),
        paid_on: on.to_string(),
        amount: d(amount),
        method: "cash".into(),
        reference: None,
    };

    let order = an_order(&world, "10", "KG", "100").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(&world.buyer, received(&order)).await?;
    let invoice = supplier_invoices::enter(
        &world.buyer,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "SUP-100".into(),
            day: today.clone(),
            net: None,
            vat: None,
        },
    )
    .await?;
    let rate = order.lines[0].vat_rate;
    let gross = d("1000") + d("1000") * rate / Decimal::ONE_HUNDRED;
    let open = payments::settled(&world.handle, &invoice.id).await?;
    assert_eq!(open.gross, gross);
    assert_eq!(open.open, gross);
    assert_eq!(open.returned, d("0"));
    assert!(open.credit.is_zero());

    for (amount, on, code) in [
        ("0", today.as_str(), "purchase.amount_must_be_positive"),
        ("1000.001", today.as_str(), "purchase.amount_places"),
        ("10", "tomorrow", "purchase.bad_day"),
    ] {
        let err = payments::record(&world.buyer, paying(&invoice.id, amount, on))
            .await
            .expect_err(code);
        assert_eq!(err.code, code, "{amount} on {on}");
    }
    let err = payments::record(&world.buyer, paying(&invoice.id, "1", "2999-01-01"))
        .await
        .expect_err("the future");
    assert_eq!(err.code, "purchase.paid_in_the_future");
    let mut barter = paying(&invoice.id, "10", &today);
    barter.method = "barter".into();
    let err = payments::record(&world.buyer, barter)
        .await
        .expect_err("no such way");
    assert_eq!(err.code, "purchase.no_such_method");
    let err = payments::record(&world.buyer, paying(&invoice.id, "999999", &today))
        .await
        .expect_err("more than open");
    assert_eq!(err.code, "purchase.pays_more_than_open");

    let first = payments::record(&world.buyer, paying(&invoice.id, "500", &today)).await?;
    assert!(first.live);
    assert_eq!(first.invoice_number.as_deref(), Some("SUP-100"));
    let now = payments::settled(&world.handle, &invoice.id).await?;
    assert_eq!(now.open, gross - d("500"));
    assert_eq!(now.paid, d("500"));

    // A return that names another invoice does not lower this one. One that
    // names it does, by its gross, and what is open is never stored.
    let receipts: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_receipt")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let receipt = receipts[0].clone();
    let sending = |qty: &str, number: &str| NewReturn {
        receipt: receipt.clone(),
        qty: d(qty),
        reason: "Broken seal".into(),
        supplier_invoice_number: number.into(),
        supplier_invoice_date: "2026-10-01".into(),
    };
    returns::send_back(&world.buyer, sending("1", "OTHER-1")).await?;
    let still = payments::settled(&world.handle, &invoice.id).await?;
    assert_eq!(
        still.open,
        gross - d("500"),
        "a different number does not count"
    );
    returns::send_back(&world.buyer, sending("4", "SUP - 100")).await?;
    let line = d("4") * d("100");
    let returned = line + line * rate / Decimal::ONE_HUNDRED;
    let after_return = payments::settled(&world.handle, &invoice.id).await?;
    assert_eq!(after_return.returned, returned);
    assert_eq!(after_return.open, gross - d("500") - returned);
    assert!(after_return.credit.is_zero());

    let rest = after_return.open.normalize().to_string();
    let second = payments::record(&world.buyer, paying(&invoice.id, &rest, &today)).await?;
    let closed = payments::settled(&world.handle, &invoice.id).await?;
    assert!(closed.open.is_zero());
    let err = payments::record(&world.buyer, paying(&invoice.id, "1", &today))
        .await
        .expect_err("nothing open");
    assert_eq!(err.code, "purchase.pays_more_than_open");

    let over = world
        .handle
        .guarded(
            "CREATE purchase_payment SET invoice = type::record('purchase_invoice', $id),
                 paid_on = $day, amount = 1dec, method = 'cash',
                 created_by = type::record('app_user', $by)",
        )
        .bind("id", invoice.id.clone())
        .bind("day", today.clone())
        .bind("by", world.buyer.principal().user.clone())
        .run()
        .await;
    let Err(over) = over else {
        panic!("the database took a payment above what is open");
    };
    assert_eq!(over.code, "purchase.pays_more_than_open");
    let removed = world
        .handle
        .guarded("DELETE type::record('purchase_payment', $id)")
        .bind("id", second.id.clone())
        .run()
        .await;
    let Err(removed) = removed else {
        panic!("a payment was deleted");
    };
    assert_eq!(removed.code, "purchase.payment_kept");
    let edited = world
        .handle
        .guarded("UPDATE type::record('purchase_payment', $id) SET version = version + 1")
        .bind("id", second.id.clone())
        .run()
        .await;
    let Err(edited) = edited else {
        panic!("a payment was edited");
    };
    assert_eq!(edited.code, "purchase.void_needs_a_reason");
    let rewritten = world
        .handle
        .guarded("UPDATE type::record('purchase_invoice', $id) SET version = version + 2")
        .bind("id", invoice.id.clone())
        .run()
        .await;
    let Err(rewritten) = rewritten else {
        panic!("an invoice was rewritten");
    };
    assert_eq!(rewritten.code, "purchase.invoice_is_kept");
    world
        .handle
        .guarded("UPDATE type::record('purchase_invoice', $id) SET version = version + 1")
        .bind("id", invoice.id.clone())
        .run()
        .await?;

    let err = payments::void(
        &world.buyer,
        VoidSupplierPayment {
            id: first.id.clone(),
            version: first.version,
            void_reason: Some("Wrong invoice".into()),
        },
    )
    .await
    .expect_err("an operator does not void");
    assert_eq!(err.code, "purchase.void_needs_a_manager");
    let err = payments::void(
        &world.manager,
        VoidSupplierPayment {
            id: second.id.clone(),
            version: second.version,
            void_reason: Some("  ".into()),
        },
    )
    .await
    .expect_err("a reason");
    assert_eq!(err.code, "purchase.void_needs_a_reason");
    let voided = payments::void(
        &world.manager,
        VoidSupplierPayment {
            id: second.id.clone(),
            version: second.version,
            void_reason: Some("Recorded on the wrong invoice".into()),
        },
    )
    .await?;
    assert!(!voided.live);
    assert_eq!(voided.amount, second.amount, "the row stays as it was");
    assert_eq!(voided.voided_by.as_deref(), Some("manager@example.com"));
    let reopened = payments::settled(&world.handle, &invoice.id).await?;
    assert_eq!(reopened.open, after_return.open);
    let err = payments::void(
        &world.boss,
        VoidSupplierPayment {
            id: voided.id,
            version: voided.version,
            void_reason: Some("Again".into()),
        },
    )
    .await
    .expect_err("once");
    assert_eq!(err.code, "purchase.already_voided");

    // The same remainder, paid twice at once, leaves one payment.
    let other = an_order(&world, "1", "KG", "100").await?;
    orders::submit(&world.buyer, at(&other)).await?;
    decide(&world, &world.manager, &other.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: other.lines[0].id.clone(),
            qty: d("1"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let second_invoice = supplier_invoices::enter(
        &world.buyer,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: other.row.id.clone(),
            number: "SUP-200".into(),
            day: today.clone(),
            net: None,
            vat: None,
        },
    )
    .await?;
    let owing = payments::settled(&world.handle, &second_invoice.id).await?;
    let amount = owing.open.normalize().to_string();
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let ctx = world.buyer.clone();
        let input = paying(&second_invoice.id, &amount, &today);
        tasks.push(tokio::spawn(async move {
            payments::record(&ctx, input).await.map(|_| ())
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
    let failed: Vec<&String> = outcomes
        .iter()
        .filter_map(|outcome| outcome.as_ref().err())
        .collect();
    assert_eq!(
        outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
        1,
        "{outcomes:?}"
    );
    assert!(
        failed.len() == 1
            && matches!(
                failed[0].as_str(),
                "purchase.pays_more_than_open" | "purchase.stale" | "purchase.invoice_is_kept"
            ),
        "{outcomes:?}"
    );
    let left = payments::settled(&world.handle, &second_invoice.id).await?;
    assert_eq!(
        left.payments.iter().filter(|payment| payment.live).count(),
        1
    );
    assert!(left.open.is_zero());
    Ok(())
}

/// A supplier payment posts 320 against 100, 102 or 103, once, and names the
/// supplier. The invoice's VAT stays on 191 and a price difference stays on
/// 153. Voiding reverses only the payment. A payment dated in a closed month
/// is refused and is a finding; the month stays closed and the day is not
/// moved (spec 142).
#[tokio::test]
async fn a_supplier_payment_posts_320_against_the_money_and_a_closed_month_refuses_it() -> Result<()>
{
    use xlarge_module_accounting::model::Closing;
    use xlarge_module_accounting::{check, ledger};
    use xlarge_module_purchase::model::{
        NewSupplierInvoice, NewSupplierPayment, VoidSupplierPayment,
    };
    use xlarge_module_purchase::{payments, supplier_invoices};
    let mut world = ready().await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "accounting", None, None).await?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    xlarge_module_accounting::extend(&world.handle).await?;
    xlarge_module_accounting::ledger::seed(&world.handle).await?;
    xlarge_module_accounting::posting::seed(&world.handle).await?;
    world.buyer = acting_as(&world.db, &world.handle, "buyer@example.com").await?;
    world.manager = acting_as(&world.db, &world.handle, "manager@example.com").await?;
    world.boss = acting_as(&world.db, &world.handle, "boss@example.com").await?;

    let today = world.buyer.today().to_string();
    let order = an_order(&world, "10", "KG", "100").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("10"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let invoice = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "SUP-PAY".into(),
            day: today.clone(),
            net: Some(Some(d("1100"))),
            vat: None,
        },
    )
    .await?;
    let pay = |amount: &str, method: &str| NewSupplierPayment {
        id: invoice.id.clone(),
        paid_on: today.clone(),
        amount: d(amount),
        method: method.into(),
        reference: None,
    };
    let before = post_due(&world).await?;
    assert!(before.posted >= 1, "{before:?}");
    let owed = xlarge_module_accounting::statements::payables(&world.boss).await?;
    assert_eq!(
        (owed.total, owed.partners),
        (d("1300"), 1),
        "the receipt, its VAT and the price difference are owed"
    );

    let cash = payments::record(&world.buyer, pay("100", "cash")).await?;
    let transfer = payments::record(&world.buyer, pay("80", "transfer")).await?;
    let card = payments::record(&world.buyer, pay("70", "card")).await?;
    let cheque = payments::record(&world.buyer, pay("60", "cheque")).await?;
    let other = payments::record(&world.buyer, pay("50", "other")).await?;

    let ran = post_due(&world).await?;
    assert!(ran.posted >= 5 && ran.refused.is_empty(), "{ran:?}");
    let again = post_due(&world).await?;
    assert_eq!((again.posted, again.reversed), (0, 0), "{again:?}");
    let owed = xlarge_module_accounting::statements::payables(&world.boss).await?;
    assert_eq!(
        (owed.total, owed.partners),
        (d("940"), 1),
        "the payments bring what suppliers are owed down"
    );

    let supplier = Some(world.supplier.clone());
    assert_eq!(
        posted_lines(&world.handle, &format!("supplier_payment:{}", cash.id)).await?,
        vec![
            ("320".into(), d("100"), d("0"), supplier.clone()),
            ("100".into(), d("0"), d("100"), None),
        ]
    );
    assert_eq!(
        posted_lines(&world.handle, &format!("supplier_payment:{}", transfer.id)).await?,
        vec![
            ("320".into(), d("80"), d("0"), supplier.clone()),
            ("102".into(), d("0"), d("80"), None),
        ]
    );
    assert_eq!(
        posted_lines(&world.handle, &format!("supplier_payment:{}", card.id)).await?,
        vec![
            ("320".into(), d("70"), d("0"), supplier.clone()),
            ("102".into(), d("0"), d("70"), None),
        ]
    );
    assert_eq!(
        posted_lines(&world.handle, &format!("supplier_payment:{}", cheque.id)).await?,
        vec![
            ("320".into(), d("60"), d("0"), supplier.clone()),
            ("103".into(), d("0"), d("60"), None),
        ],
        "a cheque given posts to 103, never 101"
    );
    assert_eq!(
        posted_lines(&world.handle, &format!("supplier_payment:{}", other.id)).await?,
        vec![
            ("320".into(), d("50"), d("0"), supplier.clone()),
            ("100".into(), d("0"), d("50"), None),
        ]
    );
    let vat_doc = format!("supplier_invoice:{}", invoice.id);
    let price_doc = format!("supplier_invoice:{}:price", invoice.id);
    let vat_lines = posted_lines(&world.handle, &vat_doc).await?;
    let price_lines = posted_lines(&world.handle, &price_doc).await?;
    assert!(
        vat_lines
            .iter()
            .any(|line| line.0 == "191" && line.1 > Decimal::ZERO),
        "191 holds the deductible VAT: {vat_lines:?}"
    );
    assert!(
        price_lines
            .iter()
            .any(|line| line.0 == "153" && line.1 == d("100")),
        "the price difference stays on 153: {price_lines:?}"
    );
    let cash_day = posted_day(&world.handle, &format!("supplier_payment:{}", cash.id)).await?;
    assert_eq!(cash_day, today);

    ledger::close(
        &world.boss,
        Closing {
            id: today[..7].to_string(),
        },
    )
    .await?;
    xlarge_platform::entitlement::revoke(&world.db, "acme", "accounting").await?;
    let off = acting_as(&world.db, &world.handle, "buyer@example.com").await?;
    use xlarge_module_purchase::intercompany_pay::{self, IntercompanyPay};
    let across = intercompany_pay::pay(
        &off,
        IntercompanyPay {
            invoice: invoice.id.clone(),
            payer_company: "north".into(),
            currency: "TRY".into(),
            bank_account: "one".into(),
            ledger_account: "102".into(),
            amount: d("10"),
            paid_on: today.clone(),
            reference: None,
        },
    )
    .await;
    let ordinary = payments::record(&off, pay("10", "cash")).await;
    assert_eq!(
        (across.err().map(|e| e.code), ordinary.err().map(|e| e.code)),
        (
            Some("purchase.month_closed".into()),
            Some("purchase.month_closed".into())
        )
    );
    xlarge_platform::entitlement::grant(&world.db, "acme", "accounting", None, None).await?;
    let err = payments::record(&world.buyer, pay("10", "cash"))
        .await
        .expect_err("a closed month");
    assert_eq!(err.code, "purchase.month_closed");
    assert_eq!(err.field.as_deref(), Some("paidOn"));
    assert_eq!(
        err.params.get("period").map(String::as_str),
        Some(&today[..7])
    );
    assert_eq!(
        payments::settled(&world.handle, &invoice.id)
            .await?
            .payments
            .len(),
        5
    );
    assert!(ledger::closed(&world.handle, &today[..7]).await?);

    let held = post_due(&world).await?;
    assert_eq!((held.posted, held.waiting), (0, 0), "{held:?}");
    let found = check::findings(&world.buyer).await?;
    assert!(
        found.iter().any(|finding| {
            finding.kind == "closed_month"
                && finding.severity == "error"
                && finding.day == today
                && finding.reference == "SUP-PAY"
                && finding.amount == d("10")
        }),
        "{found:?}"
    );
    let documents = journal_documents(&world.handle).await?;
    assert!(
        documents
            .iter()
            .all(|document| !document.starts_with("supplier_payment_refused")),
        "a refused payment is not posted: {documents:?}"
    );

    payments::void(
        &world.manager,
        VoidSupplierPayment {
            id: cash.id.clone(),
            version: cash.version,
            void_reason: Some("Wrong day".into()),
        },
    )
    .await?;
    let reversed = post_due(&world).await?;
    assert!(
        reversed.posted >= 1 && reversed.refused.is_empty(),
        "{reversed:?}"
    );
    let void_day = posted_day(&world.handle, &format!("supplier_payment:{}:void", cash.id)).await?;
    assert_ne!(
        &void_day[..7],
        &today[..7],
        "the reversal is in an open month"
    );
    assert_eq!(
        posted_day(&world.handle, &format!("supplier_payment:{}", cash.id)).await?,
        today,
        "the closed month's payment stays"
    );
    assert_eq!(
        posted_lines(&world.handle, &format!("supplier_payment:{}:void", cash.id)).await?,
        vec![
            ("100".into(), d("100"), d("0"), None),
            ("320".into(), d("0"), d("100"), supplier),
        ]
    );
    assert_eq!(posted_lines(&world.handle, &vat_doc).await?, vat_lines);
    assert_eq!(posted_lines(&world.handle, &price_doc).await?, price_lines);
    let quiet = post_due(&world).await?;
    assert_eq!((quiet.posted, quiet.reversed), (0, 0), "{quiet:?}");
    Ok(())
}

/// The same workspace with the books open: accounting granted, its chart and
/// its posting profiles sown.
async fn ready_with_books() -> Result<World> {
    let mut world = ready().await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "accounting", None, None).await?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    xlarge_module_accounting::extend(&world.handle).await?;
    xlarge_module_accounting::ledger::seed(&world.handle).await?;
    xlarge_module_accounting::posting::seed(&world.handle).await?;
    world.buyer = acting_as(&world.db, &world.handle, "buyer@example.com").await?;
    world.manager = acting_as(&world.db, &world.handle, "manager@example.com").await?;
    world.boss = acting_as(&world.db, &world.handle, "boss@example.com").await?;
    Ok(world)
}

/// Ten kilograms of acid ordered at 100 and received: 1000 on the shelf.
async fn ten_received(world: &World) -> Result<String> {
    let order = an_order(world, "10", "KG", "100").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(world, &world.manager, &order.row.id).await?;
    orders::receive(&world.buyer, acid_on(&order.lines[0].id, "10")).await?;
    Ok(order.row.id)
}

async fn billed(world: &World, order: &str, number: &str, net: &str) -> Result<String> {
    let bill = xlarge_module_purchase::supplier_invoices::enter(
        &world.buyer,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: order.into(),
            number: number.into(),
            day: world.buyer.today().to_string(),
            net: Some(Some(d(net))),
            vat: None,
        },
    )
    .await?;
    Ok(bill.id)
}

/// Goods off the shelf to a customer, at the average of their moment.
async fn delivered(world: &World, qty: &str) -> Result<()> {
    xlarge_module_stock::published::sell(
        &world.handle,
        &world.buyer.principal().user,
        xlarge_module_stock::published::Selling {
            sku: "ACID".into(),
            lot: None,
            shelf: "STOCK".into(),
            qty: d(qty),
            reference: "SALE".into(),
        },
        &world.buyer.today().to_string(),
    )
    .await
}

/// After a posting run: what 153 holds, what 621 does, and what stock's own
/// valuation says the shelves are worth today.
async fn books_and_shelves(world: &World) -> Result<(Decimal, Decimal, Decimal)> {
    let ran = post_due(world).await?;
    assert!(ran.refused.is_empty(), "{ran:?}");
    let books = xlarge_module_accounting::statements::trial_balance(
        &world.boss,
        xlarge_module_accounting::statements::Range::default(),
    )
    .await?;
    let balance = |code: &str| {
        books
            .rows
            .iter()
            .filter(|row| row.code == code)
            .map(|row| row.balance)
            .sum::<Decimal>()
    };
    let worth = xlarge_module_stock::worth::on_day(
        &world.handle,
        world.buyer.today().date,
        world.buyer.timezone(),
    )
    .await?
    .iter()
    .map(|row| row.value)
    .sum();
    Ok((balance("153"), balance("621"), worth))
}

/// What a supplier's bill asks beyond or below the receipt is on the shelf as
/// it is in the books: the valuation and 153 move by the same amount, the
/// average with them, and what is sold afterwards leaves both at nought.
#[tokio::test]
async fn a_bill_s_price_difference_moves_the_stock_value_with_153() -> Result<()> {
    for (net, unit) in [("1050", "105"), ("950", "95")] {
        let world = ready_with_books().await?;
        let order = ten_received(&world).await?;
        assert_eq!(
            books_and_shelves(&world).await?,
            (d("1000"), d("0"), d("1000"))
        );
        billed(&world, &order, "SUP-1", net).await?;
        assert_eq!(
            books_and_shelves(&world).await?,
            (d(net), d("0"), d(net)),
            "153, 621 and the shelves after a bill of {net}"
        );
        let cost = xlarge_module_stock::actions::cost(&world.handle, "ACID").await?;
        assert_eq!(cost.moving, Some(d(unit)), "{cost:?}");

        delivered(&world, "10").await?;
        assert_eq!(
            books_and_shelves(&world).await?,
            (d("0"), d(net), d("0")),
            "everything sold at the billed cost"
        );
    }
    Ok(())
}

/// Four of the ten were sold before the bill came. The whole difference goes
/// onto the six still there, as a landed cost does, and leaves with them.
#[tokio::test]
async fn a_bill_after_some_goods_left_is_carried_by_what_is_still_there() -> Result<()> {
    for (net, shelf) in [("1050", "650"), ("950", "550")] {
        let world = ready_with_books().await?;
        let order = ten_received(&world).await?;
        delivered(&world, "4").await?;
        billed(&world, &order, "SUP-1", net).await?;
        assert_eq!(
            books_and_shelves(&world).await?,
            (d(shelf), d("400"), d(shelf)),
            "153, 621 and the shelves after a bill of {net}"
        );
        delivered(&world, "6").await?;
        assert_eq!(
            books_and_shelves(&world).await?,
            (d("0"), d(net), d("0")),
            "the last six take the difference with them"
        );
    }
    Ok(())
}

/// What the shelf cannot carry is the cost of the goods that already left:
/// all of it when nothing is there, and the part that would take the value
/// below nought when the bill is cheaper than what remains is worth.
#[tokio::test]
async fn a_difference_the_shelf_cannot_carry_goes_to_the_cost_of_goods() -> Result<()> {
    for (sold, net) in [("10", "1050"), ("10", "950"), ("9", "850")] {
        let world = ready_with_books().await?;
        let order = ten_received(&world).await?;
        delivered(&world, sold).await?;
        let bill = billed(&world, &order, "SUP-1", net).await?;
        assert_eq!(
            books_and_shelves(&world).await?,
            (d("0"), d(net), d("0")),
            "153, 621 and the shelves with {sold} sold and a bill of {net}"
        );
        // The supplier is owed what the paper says, whatever was sold.
        let price = posted_lines(&world.handle, &format!("supplier_invoice:{bill}:price")).await?;
        let owed: Decimal = price
            .iter()
            .filter(|line| line.0 == "320")
            .map(|line| line.2 - line.1)
            .sum();
        assert_eq!(owed, d(net) - d("1000"), "{price:?}");
        // The next receipt starts from its own price.
        ten_received(&world).await?;
        let cost = xlarge_module_stock::actions::cost(&world.handle, "ACID").await?;
        let left = d("10") - d(sold);
        assert_eq!(
            (cost.on_hand_qty, cost.on_hand_value),
            (d("10") + left, d("1000")),
            "{cost:?}"
        );
    }
    Ok(())
}

/// One bill for goods of two products: the difference is spread by what each
/// receipt was worth, the last one takes the remainder, and the sum is the
/// difference to the minor unit.
#[tokio::test]
async fn a_bill_s_difference_is_spread_over_its_receipts_by_their_value() -> Result<()> {
    let world = ready_with_books().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "BASE".into(),
            name: "Sodium hydroxide".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let order = an_order(&world, "10", "KG", "100").await?;
    let second = orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "BASE".into(),
            variant: None,
            qty: d("10"),
            unit: Some("KG".into()),
            unit_price: d("50"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(&world.buyer, acid_on(&order.lines[0].id, "10")).await?;
    orders::receive(&world.buyer, acid_on(&second.line.id, "10")).await?;

    // 1000 and 500 received, 1500.10 billed: 0.06 and 0.04.
    billed(&world, &order.row.id, "SUP-1", "1500.10").await?;
    let acid = xlarge_module_stock::actions::cost(&world.handle, "ACID").await?;
    let base = xlarge_module_stock::actions::cost(&world.handle, "BASE").await?;
    assert_eq!(
        (acid.on_hand_value, base.on_hand_value),
        (d("1000.06"), d("500.04"))
    );
    assert_eq!(
        books_and_shelves(&world).await?,
        (d("1500.10"), d("0"), d("1500.10"))
    );
    Ok(())
}

/// The bill, its books entry and the stock value are one transaction: stopped
/// after the stock value moved, none of them is there.
#[tokio::test]
async fn a_bill_stopped_half_way_leaves_the_stock_value_alone() -> Result<()> {
    let world = ready_with_books().await?;
    let order = ten_received(&world).await?;
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT stopped_here ON TABLE stock_value_share WHEN $event = 'CREATE'
             THEN { THROW '{\"code\":\"test.stopped\"}' };",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let err = billed(&world, &order, "SUP-1", "1050")
        .await
        .expect_err("stopped");
    assert_eq!(err.code, "test.stopped");
    assert_eq!(
        books_and_shelves(&world).await?,
        (d("1000"), d("0"), d("1000"))
    );
    world
        .handle
        .conn()
        .query("REMOVE EVENT stopped_here ON TABLE stock_value_share;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    billed(&world, &order, "SUP-1", "1050").await?;
    assert_eq!(
        books_and_shelves(&world).await?,
        (d("1050"), d("0"), d("1050"))
    );
    Ok(())
}

/// A discount is a percent taken off the line, half up at the currency's
/// places, and a line still open past its day is late (spec 178).
#[tokio::test]
async fn a_discount_changes_what_arrives_and_a_late_line_is_listed() -> Result<()> {
    let world = ready().await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let refused = orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("1"),
            unit: None,
            unit_price: d("10.01"),
            discount: Some(d("101")),
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await
    .expect_err("a discount past 100");
    assert_eq!(refused.code, "purchase.discount_out_of_range");

    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("1"),
            unit: None,
            unit_price: d("10.01"),
            discount: Some(d("10")),
            expected_on: Some("2020-01-01".into()),
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("4"),
            unit: None,
            unit_price: d("5"),
            discount: None,
            expected_on: Some("2099-01-01".into()),
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let drafted = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(drafted.lines[0].discount, d("10"));
    assert_eq!(drafted.lines[0].net, d("9.01"));
    assert_eq!(drafted.lines[1].discount, d("0"));
    assert_eq!(drafted.lines[1].net, d("20.00"));
    // 9.01 + 20.00, half up at two places.
    assert_eq!(drafted.net, d("29.01"));

    orders::submit(&world.buyer, at(&drafted)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let late = orders::late(&world.handle, "2026-11-11").await?;
    assert_eq!(late.len(), 1, "{late:?}");
    assert_eq!(late[0].product, "ACID");
    assert_eq!(late[0].expected_on, "2020-01-01");
    assert_eq!(late[0].left, d("1"));
    assert_eq!(late[0].code, drafted.row.code);

    let arrived = orders::receive(
        &world.buyer,
        Receiving {
            id: drafted.lines[0].id.clone(),
            qty: d("1"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    assert_eq!(arrived.value, d("9.01"));
    let still = orders::late(&world.handle, "2026-11-11").await?;
    assert!(
        still.is_empty(),
        "a line that arrived, or one not yet due, stayed late: {still:?}"
    );
    Ok(())
}

/// A purchase line takes the supplier's break that the quantity reaches, valid
/// that day; a typed price stands when no row covers it (spec 178).
#[tokio::test]
async fn a_line_takes_its_price_from_the_suppliers_list() -> Result<()> {
    let world = ready().await?;
    let today = world.buyer.today();
    let yesterday = today
        .date
        .checked_sub_days(chrono::Days::new(1))
        .expect("a day")
        .to_string();
    let tomorrow = today
        .date
        .checked_add_days(chrono::Days::new(1))
        .expect("a day")
        .to_string();
    let today = today.to_string();
    let price = |partner: &str, min: &str, unit: &str, from: Option<&str>, to: Option<&str>| {
        NewSupplierPrice {
            product: "ACID".into(),
            partner: partner.to_string(),
            currency: None,
            min_qty: d(min),
            unit_price: d(unit),
            lead_days: Some(5),
            supplier_code: Some("SUP-ACID".into()),
            valid_from: from.map(str::to_string),
            valid_to: to.map(str::to_string),
        }
    };
    let too_fine = prices::set(
        &world.buyer,
        price(&world.supplier, "1", "10.555", None, None),
    )
    .await
    .expect_err("three places");
    assert_eq!(too_fine.code, "purchase.amount_places");
    let customer = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "name": "A customer", "kind": "customer" }))
            .expect("a customer"),
    )
    .await?
    .id;
    let not_supplier = prices::set(&world.buyer, price(&customer, "1", "10", None, None))
        .await
        .expect_err("a customer");
    assert_eq!(not_supplier.code, "purchase.not_a_supplier");
    let window = prices::set(
        &world.buyer,
        price(&world.supplier, "1", "10", Some(&today), Some(&yesterday)),
    )
    .await
    .expect_err("ends before it starts");
    assert_eq!(window.code, "purchase.price_window");

    let first = prices::set(
        &world.buyer,
        price(&world.supplier, "1", "10", Some("2020-01-01"), None),
    )
    .await?;
    assert_eq!(first.lead_days, Some(5));
    assert_eq!(first.supplier_code.as_deref(), Some("SUP-ACID"));
    prices::set(
        &world.buyer,
        price(&world.supplier, "1", "10.50", Some(&today), None),
    )
    .await?;
    prices::set(
        &world.buyer,
        price(&world.supplier, "10", "8", Some(&today), None),
    )
    .await?;
    prices::set(
        &world.buyer,
        price(&world.supplier, "1", "3", Some(&tomorrow), None),
    )
    .await?;
    prices::set(
        &world.buyer,
        price(&world.supplier, "1", "4", None, Some(&yesterday)),
    )
    .await?;
    let corrected = prices::set(
        &world.buyer,
        price(&world.supplier, "1", "11", Some(&today), None),
    )
    .await?;
    assert_eq!(corrected.unit_price, d("11"));
    assert_eq!(corrected.version, 2, "the same break is corrected");
    let other = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "name": "Other Co", "kind": "supplier" }))
            .expect("a supplier"),
    )
    .await?
    .id;
    prices::set(&world.buyer, price(&other, "1", "1", Some(&today), None)).await?;

    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let few = orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("2"),
            unit: None,
            unit_price: d("99"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    assert_eq!(few.line.unit_price, d("11"), "the later valid break");
    let many = orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("12"),
            unit: None,
            unit_price: d("99"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    assert_eq!(
        many.line.unit_price,
        d("8"),
        "the break the quantity reaches"
    );
    let below = orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("0.5"),
            unit: None,
            unit_price: d("4"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    assert_eq!(below.line.unit_price, d("4"), "below every minimum");
    let crossed = orders::update_line(
        &world.buyer,
        LineChange {
            id: few.line.id.clone(),
            version: few.line.version,
            qty: Some(d("12")),
            unit_price: Some(d("99")),
            discount: None,
            expected_on: None,
        },
    )
    .await?;
    assert_eq!(crossed.line.unit_price, d("8"));

    let elsewhere = orders::create(
        &world.buyer,
        NewOrder {
            partner: other,
            currency: None,
            note: None,
        },
    )
    .await?;
    let theirs = orders::add_line(
        &world.buyer,
        NewLine {
            id: elsewhere.row.id,
            product: "ACID".into(),
            variant: None,
            qty: d("2"),
            unit: None,
            unit_price: d("6"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    assert_eq!(theirs.line.unit_price, d("1"), "that supplier's own price");
    let kept = world.handle.guarded("DELETE supplier_price").run().await;
    let Err(kept) = kept else {
        panic!("a price stays");
    };
    assert_eq!(kept.code, "purchase.supplier_price_kept");
    Ok(())
}

/// Billed by what was ordered, a short receipt warns and the billable
/// quantity stays the line. Locking refuses a new line and a new note.
#[tokio::test]
async fn billing_follows_the_ordered_quantity_and_a_lock_holds_the_order() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "10", "KG", "5").await?;
    assert_eq!(order.row.billing, "received");
    assert_eq!(order.billable_qty, d("0"));
    assert!(!order.qty_warns);

    let ordered = orders::set_billing(
        &world.buyer,
        NewBilling {
            id: order.row.id.clone(),
            version: order.row.version,
            billing: "ordered".into(),
        },
    )
    .await?;
    assert_eq!(ordered.billable_qty, d("10"));
    assert!(!ordered.qty_warns);

    orders::submit(&world.buyer, at(&ordered)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let line = ordered.lines[0].id.clone();
    orders::receive(
        &world.buyer,
        Receiving {
            id: line,
            qty: d("4"),
            place: "STOCK".into(),
            lot: Some("L-BILL".into()),
            produced_on: None,
            expires_on: Some("2027-12-31".into()),
        },
    )
    .await?;
    let short = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(short.billable_qty, d("10"));
    assert!(short.qty_warns);
    let by_receipt = orders::set_billing(
        &world.buyer,
        NewBilling {
            id: short.row.id.clone(),
            version: short.row.version,
            billing: "received".into(),
        },
    )
    .await?;
    assert_eq!(by_receipt.billable_qty, d("4"));
    assert!(!by_receipt.qty_warns);

    let draft = an_order(&world, "1", "KG", "5").await?;
    let held = orders::lock(&world.buyer, at(&draft)).await?;
    assert!(held.row.locked);
    assert!(!held.open);
    let refused = orders::add_line(
        &world.buyer,
        NewLine {
            id: held.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("1"),
            unit: None,
            unit_price: d("5"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await
    .expect_err("a locked order takes no line");
    assert_eq!(refused.code, "purchase.locked");
    let refused = orders::update(
        &world.buyer,
        OrderChange {
            id: held.row.id.clone(),
            version: held.row.version,
            partner: None,
            currency: None,
            note: Some(Some("held".into())),
            supplier_despatch: None,
        },
    )
    .await
    .expect_err("a locked order keeps its note");
    assert_eq!(refused.code, "purchase.locked");
    let open = orders::unlock(&world.buyer, at(&held)).await?;
    assert!(!open.row.locked);
    orders::add_line(
        &world.buyer,
        NewLine {
            id: open.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("1"),
            unit: None,
            unit_price: d("5"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    Ok(())
}

pub(super) async fn post_due(world: &World) -> Result<xlarge_module_accounting::posting::Ran> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    let payloads: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    for payload in payloads {
        xlarge_module_accounting::intake::keep(&world.buyer, &payload).await?;
    }
    xlarge_module_accounting::posting::run(&world.buyer).await
}

pub(super) async fn posted_lines(
    handle: &Handle,
    document: &str,
) -> Result<Vec<(String, Decimal, Decimal, Option<String>)>> {
    let entry = posted_entry(handle, document).await?;
    Ok(entry
        .lines
        .into_iter()
        .map(|line| (line.account, line.debit, line.credit, line.partner))
        .collect())
}

async fn posted_day(handle: &Handle, document: &str) -> Result<String> {
    Ok(posted_entry(handle, document).await?.day)
}

/// A quarter's on-time percent is the dated receipts that arrived on or
/// before the line's day, and the analysis groups the approved month.
#[tokio::test]
async fn on_time_comes_from_the_receipts_and_the_month_is_analysed() -> Result<()> {
    use xlarge_module_purchase::model::NewEvaluation;
    use xlarge_module_purchase::scorecards;
    let world = ready().await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let add = |qty: &str, expected: Option<&str>| {
        orders::add_line(
            &world.buyer,
            NewLine {
                id: order.row.id.clone(),
                product: "ACID".into(),
                variant: None,
                qty: d(qty),
                unit: Some("KG".into()),
                unit_price: d("5"),
                discount: None,
                expected_on: expected.map(str::to_string),
                vat_code: "KDV20A".into(),
                description: None,
            },
        )
    };
    let late = add("10", Some("2020-01-01")).await?;
    let early = add("4", Some("2099-01-01")).await?;
    let undated = add("1", None).await?;
    let draft = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: draft.row.id,
            product: "ACID".into(),
            variant: None,
            qty: d("99"),
            unit: Some("KG".into()),
            unit_price: d("5"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let current = orders::get(&world.handle, &order.row.id).await?;
    orders::submit(&world.buyer, at(&current)).await?;
    decide(&world, &world.manager, &current.row.id).await?;
    let take = |id: String, qty: &str| {
        orders::receive(
            &world.buyer,
            Receiving {
                id,
                qty: d(qty),
                place: "STOCK".into(),
                lot: Some("L-TIME".into()),
                produced_on: None,
                expires_on: Some("2027-12-31".into()),
            },
        )
    };
    take(late.line.id, "6").await?;
    take(early.line.id, "4").await?;
    take(undated.line.id, "1").await?;
    let days: Vec<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE received_on FROM purchase_receipt
             WHERE order_line.purchase_order = type::record('purchase_order', $id)",
        )
        .bind(("id", order.row.id.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let day = days.first().expect("a receipt day");
    let year = &day[..4];
    let month_number: u8 = day[5..7].parse().expect("a month");
    let quarter = match month_number {
        1..=3 => "Q1",
        4..=6 => "Q2",
        7..=9 => "Q3",
        _ => "Q4",
    };
    let period = format!("{year}-{quarter}");
    let empty = if period.ends_with("Q1") {
        format!("{year}-Q2")
    } else {
        format!("{year}-Q1")
    };
    let scored = scorecards::evaluate(
        &world.buyer,
        NewEvaluation {
            partner: world.supplier.clone(),
            period: period.clone(),
            quality: 4,
            delivery: 4,
            price: 4,
            note: None,
        },
    )
    .await?;
    assert_eq!(scored.on_time, Some(50), "{period} {days:?}");
    let quiet = scorecards::evaluate(
        &world.buyer,
        NewEvaluation {
            partner: world.supplier.clone(),
            period: empty,
            quality: 3,
            delivery: 3,
            price: 3,
            note: None,
        },
    )
    .await?;
    assert_eq!(quiet.on_time, None);
    let card = scorecards::scorecard(&world.handle)
        .await?
        .into_iter()
        .next()
        .expect("a card");
    assert_eq!(card.on_time, Some(d("50")));
    let approved = orders::get(&world.handle, &order.row.id).await?;
    let month = LocalDay::of(
        approved.row.approved_at.expect("approved"),
        world.buyer.timezone(),
    )
    .date
    .format("%Y-%m")
    .to_string();
    let rows = orders::analysis(&world.handle, world.buyer.timezone()).await?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].partner, world.supplier);
    assert_eq!(rows[0].product, "ACID");
    assert_eq!(rows[0].month, month);
    assert_eq!(rows[0].unit.as_deref(), Some("KG"));
    assert_eq!(rows[0].ordered, d("15"));
    assert_eq!(rows[0].received, d("11"));
    assert_eq!(rows[0].value, d("75.00"));
    Ok(())
}

/// An approval just after midnight where the workspace is falls in the new
/// month, though UTC still calls it the old one: 00:30 on 1 January in
/// Europe/Istanbul is 21:30 on 31 December in UTC.
#[tokio::test]
async fn an_approval_after_local_midnight_is_in_the_local_month() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "10", "KG", "12").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('purchase_order', $id)
             SET approved_at = d'2025-12-31T21:30:00Z',
                 version = version + 1;",
        )
        .bind(("id", order.row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows = orders::analysis(&world.handle, world.buyer.timezone()).await?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].month, "2026-01");
    Ok(())
}

async fn posted_entry(
    handle: &Handle,
    document: &str,
) -> Result<xlarge_module_accounting::model::Entry> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE document = $document AND source = 'posting' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let id = ids.first().cloned().unwrap_or_default();
    xlarge_module_accounting::ledger::entry(handle, &id).await
}

async fn journal_documents(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE document FROM journal_entry WHERE document != NONE AND (ledger ?? 'VUK') = 'VUK'")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn order_count(handle: &Handle) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("SELECT count() FROM purchase_order GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row.get("count"))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0))
}

/// Spec 178, C18: one supplier price raises a dropship order. The goods are
/// not received. The supplier's invoice is the cost of goods, never 153.
#[tokio::test]
async fn a_dropship_is_bought_once_and_billed_to_the_cost_of_goods() -> Result<()> {
    use xlarge_module_purchase::model::NewSupplierInvoice;
    use xlarge_module_purchase::{published, supplier_invoices};
    let world = ready().await?;
    let today = world.buyer.today().to_string();
    let before = order_count(&world.handle).await?;
    assert!(
        published::raise_dropship(&world.buyer, "ACID", d("2"), "sale-1", None)
            .await?
            .is_none()
    );
    assert_eq!(order_count(&world.handle).await?, before);
    prices::set(
        &world.buyer,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: world.supplier.clone(),
            currency: None,
            min_qty: d("1"),
            unit_price: d("100"),
            lead_days: None,
            supplier_code: None,
            valid_from: None,
            valid_to: None,
        },
    )
    .await?;
    let code = published::raise_dropship(&world.buyer, "ACID", d("2"), "sale-1", None)
        .await?
        .expect("one supplier");
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_order WHERE code = $code")
        .bind(("code", code.clone()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let id = ids.into_iter().next().expect("the order");
    let order = orders::get(&world.handle, &id).await?;
    assert!(order.row.dropship);
    assert_eq!(order.row.origin.as_deref(), Some("sale-1"));
    assert!(order.row.note.is_none());
    assert_eq!(order.lines.len(), 1);
    assert_eq!(order.lines[0].qty, d("2"));
    assert_eq!(order.lines[0].unit_price, d("100"));
    assert!(!order.receivable);

    let other = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "name": "Other Co", "kind": "supplier" }))
            .expect("a supplier"),
    )
    .await?
    .id;
    prices::set(
        &world.buyer,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: other,
            currency: None,
            min_qty: d("1"),
            unit_price: d("90"),
            lead_days: None,
            supplier_code: None,
            valid_from: None,
            valid_to: None,
        },
    )
    .await?;
    let held = order_count(&world.handle).await?;
    assert!(
        published::raise_dropship(&world.buyer, "ACID", d("2"), "sale-2", None)
            .await?
            .is_none()
    );
    assert_eq!(order_count(&world.handle).await?, held);

    let invoice = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: id.clone(),
            number: "DS-1".into(),
            day: today.clone(),
            net: None,
            vat: None,
        },
    )
    .await?;
    let rate = order.lines[0].vat_rate;
    assert_eq!(invoice.net, d("200"));
    assert_eq!(invoice.vat, d("200") * rate / Decimal::ONE_HUNDRED);
    let kept: Option<bool> = world
        .handle
        .conn()
        .query(
            "RETURN (SELECT VALUE at_price = net AND at_rates = vat
                 FROM ONLY type::record('purchase_invoice', $id))",
        )
        .bind(("id", invoice.id.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(kept, Some(true), "what the order's prices ask is kept");
    assert_eq!(invoice.received, Decimal::ZERO);
    let mut told = told_by_invoices(&world.handle).await?;
    told.sort();
    let mut expected = vec![
        (
            "dropship.cost".to_string(),
            d("200"),
            world.supplier.clone(),
        ),
        (
            "supplier.vat".to_string(),
            invoice.vat,
            world.supplier.clone(),
        ),
    ];
    expected.sort();
    assert_eq!(told, expected);
    assert!(told.iter().all(|(kind, _, _)| kind != "receipt.stock"
        && kind != "supplier.dearer"
        && kind != "supplier.cheaper"));
    let again = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: id.clone(),
            number: "DS-2".into(),
            day: today,
            net: None,
            vat: None,
        },
    )
    .await
    .expect_err("billed once");
    assert_eq!(again.code, "purchase.nothing_to_bill");
    let stayed = orders::get(&world.handle, &id).await?;
    assert_eq!(stayed.row.state, "draft");

    let refused = orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("1"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await
    .expect_err("a dropship stays off the shelf");
    assert_eq!(refused.code, "purchase.dropship_stays_off_the_shelf");

    let noted = orders::note_despatch(&world.buyer, &id, "IRS2026000001").await?;
    assert_eq!(
        noted.row.supplier_despatch.as_deref(),
        Some("IRS2026000001")
    );
    let locked = orders::lock(&world.buyer, at(&noted)).await?;
    let later = orders::note_despatch(&world.buyer, &id, "IRS2026000002").await?;
    assert!(locked.row.locked);
    assert_eq!(
        later.row.supplier_despatch.as_deref(),
        Some("IRS2026000002")
    );
    Ok(())
}

/// A payment term on a supplier's invoice (spec 178, A5). The due days are
/// the invoice's own day plus the term. 10.01 split in half leaves the extra
/// minor units on the latest installment. Applying another term replaces the copy.
#[tokio::test]
async fn a_bill_takes_a_payment_term_and_a_second_one_replaces_it() -> Result<()> {
    use xlarge_module_invoice::model::{NewPaymentTerm, PaymentInstallment};
    use xlarge_module_invoice::terms as invoice_terms;
    use xlarge_module_purchase::model::{ApplyBillTerm, NewSupplierInvoice};
    use xlarge_module_purchase::{payments, supplier_invoices, terms};
    let world = ready().await?;
    let order = an_order(&world, "1", "KG", "100").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("1"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let today = world.buyer.today().to_string();
    let bill = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "PAY-178".into(),
            day: today.clone(),
            net: Some(Some(d("10.00"))),
            vat: Some(Some(d("0.01"))),
        },
    )
    .await?;
    let half = |percent: &str, days: i64| PaymentInstallment {
        percent: d(percent),
        days,
    };
    let split = invoice_terms::save(
        &world.buyer,
        NewPaymentTerm {
            name: "Half and half".into(),
            discount_percent: None,
            discount_days: None,
            lines: vec![half("50", 0), half("50", 30)],
        },
    )
    .await?;
    terms::apply(
        &world.buyer,
        ApplyBillTerm {
            id: bill.id.clone(),
            term: split.id,
        },
    )
    .await?;
    let shown = payments::shown(&world.handle, &bill.id).await?;
    let schedule = shown.terms.expect("a schedule");
    let start = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d").expect("the bill's day");
    let due = (start + chrono::Duration::days(30))
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(schedule.lines[0].due_on, today);
    assert_eq!(schedule.lines[0].amount, d("5.00"));
    assert_eq!(schedule.lines[1].due_on, due);
    assert_eq!(schedule.lines[1].amount, d("5.01"));
    assert_eq!(
        schedule.lines[0].amount + schedule.lines[1].amount,
        d("10.01")
    );

    let net = invoice_terms::save(
        &world.buyer,
        NewPaymentTerm {
            name: "Net 30".into(),
            discount_percent: None,
            discount_days: None,
            lines: vec![half("100", 30)],
        },
    )
    .await?;
    terms::apply(
        &world.buyer,
        ApplyBillTerm {
            id: bill.id.clone(),
            term: net.id,
        },
    )
    .await?;
    let mut counted = world
        .handle
        .conn()
        .query("SELECT count() AS n FROM purchase_invoice_term GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = counted.take(0).map_err(AppError::from)?;
    let terms_saved = rows.first().and_then(|row| row["n"].as_u64()).unwrap_or(0);
    assert_eq!(terms_saved, 1, "a second term replaces the copy");
    let shown = payments::shown(&world.handle, &bill.id).await?;
    let schedule = shown.terms.expect("net 30");
    assert_eq!(schedule.lines.len(), 1);
    assert_eq!(schedule.due_on, due);
    assert_eq!(schedule.lines[0].amount, d("10.01"));
    assert_eq!((shown.net, shown.vat), (d("10.00"), d("0.01")));
    Ok(())
}

/// Two kilograms received at twelve lira are two units and twenty-four lira
/// on that day, which is what invoice's purchase margin reads through the port.
#[tokio::test]
async fn a_receipt_is_the_quantity_and_the_total_bought() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "2", "KG", "12").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("2"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let day = world.buyer.today().to_string();
    let rows = xlarge_module_purchase::bought::between(&world.handle, &day, &day).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].product, "ACID");
    assert_eq!(rows[0].qty, d("2"));
    assert_eq!(rows[0].total, d("24.00"));
    let none =
        xlarge_module_purchase::bought::between(&world.handle, "2000-01-01", "2000-01-01").await?;
    assert!(none.is_empty());
    Ok(())
}

/// A supplier's invoice dated ahead is entered on that day, and only when
/// the supplier opted in. Before the day, and without the opt-in, nothing
/// is entered (spec 196).
#[tokio::test]
async fn a_future_bill_is_entered_on_its_day() -> Result<()> {
    use xlarge_module_purchase::bill_hold;
    use xlarge_module_purchase::model::NewSupplierInvoice;
    use xlarge_platform::clock::Clock;
    let mut world = ready().await?;
    with_the_books(&mut world).await?;
    world
        .db
        .set_clock(Clock::fixed("2026-11-01T09:00:00Z").expect("a day"));
    let order = an_order(&world, "1", "KG", "100").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("1"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let ahead = NewSupplierInvoice {
        id: order.row.id.clone(),
        number: "FUTURE-1".into(),
        day: "2026-12-01".into(),
        net: Some(Some(d("100"))),
        vat: Some(Some(d("20"))),
    };
    offered(&world.buyer, &order.row.id, "hold_bill", false).await?;
    let refused = bill_hold::hold(&world.buyer, ahead.clone())
        .await
        .expect_err("the supplier has not opted in");
    assert_eq!(refused.code, "purchase.partner_does_not_autopost");
    let supplier = xlarge_module_partners::actions::get(&world.handle, &world.supplier).await?;
    xlarge_module_partners::actions::set_auto_post(
        &world.handle,
        &supplier.id,
        supplier.version,
        true,
    )
    .await?;
    offered(&world.buyer, &order.row.id, "hold_bill", true).await?;
    let held = bill_hold::hold(&world.buyer, ahead).await?;
    assert_eq!(held.day, "2026-12-01");
    assert_eq!(bill_hold::post_due(&world.buyer).await?, 0);
    world
        .db
        .set_clock(Clock::fixed("2026-12-01T09:00:00Z").expect("the bill's day"));
    xlarge_module_accounting::autopost::wire(&bill_hold::HELD);
    xlarge_platform::entitlement::revoke(&world.db, "acme", "purchase").await?;
    let off = acting_as(&world.db, &world.handle, "buyer@example.com").await?;
    assert_eq!(
        xlarge_module_accounting::autopost::run(&off).await?.bills,
        0
    );
    xlarge_platform::entitlement::grant(&world.db, "acme", "purchase", None, None).await?;
    assert_eq!(bill_hold::post_due(&world.buyer).await?, 1);
    assert_eq!(bill_hold::post_due(&world.buyer).await?, 0);
    let shown = orders::get(&world.handle, &order.row.id).await?;
    assert!(!shown.billable, "the held bill was entered");
    Ok(())
}

/// A bill that is refused on its day is left, and the others are entered. The
/// refusal is still what the run answers.
#[tokio::test]
async fn a_refused_bill_does_not_hold_the_others() -> Result<()> {
    use xlarge_module_purchase::bill_hold;
    use xlarge_module_purchase::model::NewSupplierInvoice;
    use xlarge_platform::clock::Clock;
    let world = ready().await?;
    world
        .db
        .set_clock(Clock::fixed("2026-11-01T09:00:00Z").expect("a day"));
    let supplier = xlarge_module_partners::actions::get(&world.handle, &world.supplier).await?;
    xlarge_module_partners::actions::set_auto_post(
        &world.handle,
        &supplier.id,
        supplier.version,
        true,
    )
    .await?;
    let mut held = Vec::new();
    for number in ["FUTURE-1", "FUTURE-2"] {
        let order = an_order(&world, "1", "KG", "100").await?;
        orders::submit(&world.buyer, at(&order)).await?;
        decide(&world, &world.manager, &order.row.id).await?;
        bill_hold::hold(
            &world.buyer,
            NewSupplierInvoice {
                id: order.row.id.clone(),
                number: number.into(),
                day: "2026-12-01".into(),
                net: Some(Some(d("100"))),
                vat: Some(Some(d("20"))),
            },
        )
        .await?;
        held.push(order);
    }
    let receive = async |order: &Order| {
        orders::receive(
            &world.buyer,
            Receiving {
                id: order.lines[0].id.clone(),
                qty: d("1"),
                place: "STOCK".into(),
                lot: None,
                produced_on: None,
                expires_on: None,
            },
        )
        .await
        .map(|_| ())
    };
    // Only one of the two was delivered, whichever the run meets first.
    receive(&held[1]).await?;
    world
        .db
        .set_clock(Clock::fixed("2026-12-01T09:00:00Z").expect("the bills' day"));
    let left = bill_hold::post_due(&world.buyer)
        .await
        .expect_err("one was never delivered");
    assert_eq!(left.code, "purchase.nothing_to_bill");
    let entered = orders::get(&world.handle, &held[1].row.id).await?;
    assert!(!entered.billable, "the delivered one was entered");

    receive(&held[0]).await?;
    assert_eq!(bill_hold::post_due(&world.buyer).await?, 1);
    assert_eq!(bill_hold::post_due(&world.buyer).await?, 0);
    Ok(())
}

/// A debit note on a supplier's invoice takes the day the person chose and
/// a number from its own series. What is still open rises by the note
/// (spec 196).
#[tokio::test]
async fn a_supplier_debit_note_is_dated_and_raises_what_is_open() -> Result<()> {
    use xlarge_module_purchase::debit::{self, NewDebit};
    use xlarge_module_purchase::model::NewSupplierInvoice;
    use xlarge_module_purchase::{payments, supplier_invoices};
    let world = ready().await?;
    let order = an_order(&world, "1", "KG", "100").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("1"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let invoice = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "SUP-DEBIT-1".into(),
            day: world.buyer.today().to_string(),
            net: Some(Some(d("100"))),
            vat: Some(Some(d("20"))),
        },
    )
    .await?;
    let before = payments::shown(&world.handle, &invoice.id).await?.open;
    let refused = debit::issue(
        &world.buyer,
        NewDebit {
            id: invoice.id.clone(),
            day: "tomorrow".into(),
            net: d("10"),
            vat: d("2"),
            reason: None,
        },
    )
    .await
    .expect_err("a debit note names a real day");
    assert_eq!(refused.code, "purchase.bad_day");
    let empty = debit::issue(
        &world.buyer,
        NewDebit {
            id: invoice.id.clone(),
            day: "2025-06-01".into(),
            net: d("0"),
            vat: d("0"),
            reason: None,
        },
    )
    .await
    .expect_err("a debit note needs an amount");
    assert_eq!(empty.code, "purchase.debit_empty");
    let note = debit::issue(
        &world.buyer,
        NewDebit {
            id: invoice.id.clone(),
            day: "2025-06-01".into(),
            net: d("100"),
            vat: d("20"),
            reason: Some("price difference".into()),
        },
    )
    .await?;
    assert_eq!(note.number, "DBT2025000000001");
    assert_eq!(note.day, "2025-06-01");
    assert_eq!(note.reason.as_deref(), Some("price difference"));
    let after = payments::shown(&world.handle, &invoice.id).await?.open;
    assert_eq!(after - before, d("120"));
    let current = debit::issue(
        &world.buyer,
        NewDebit {
            id: invoice.id.clone(),
            day: "2026-01-01".into(),
            net: d("1"),
            vat: d("0"),
            reason: None,
        },
    )
    .await?;
    assert_eq!(current.number, "DBT2026000000001");
    let second = debit::issue(
        &world.buyer,
        NewDebit {
            id: invoice.id.clone(),
            day: "2025-06-02".into(),
            net: d("1"),
            vat: d("0"),
            reason: None,
        },
    )
    .await?;
    assert_eq!(second.number, "DBT2025000000002");
    let next = debit::issue(
        &world.buyer,
        NewDebit {
            id: invoice.id.clone(),
            day: "2026-01-02".into(),
            net: d("1"),
            vat: d("0"),
            reason: None,
        },
    )
    .await?;
    assert_eq!(next.number, "DBT2026000000002");

    let due = xlarge_platform::event::pending(&world.handle)
        .await?
        .into_iter()
        .filter(|event| event.name == xlarge_platform::books::DUE)
        .map(|event| xlarge_platform::books::read(&event.payload))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|entry| entry.document == format!("supplier_debit_note:{}", note.id))
        .collect::<Vec<_>>();
    assert_eq!(due.len(), 1, "one note writes one accounting event");
    assert_eq!(due[0].kind, "supplier.debit");
    assert_eq!((due[0].amount, due[0].vat), (d("120"), d("20")));
    assert_eq!(due[0].partner.as_deref(), Some(world.supplier.as_str()));

    xlarge_module_accounting::migrate(&world.handle).await?;
    xlarge_module_accounting::extend(&world.handle).await?;
    xlarge_module_accounting::seed(&world.handle).await?;
    xlarge_module_accounting::posting::run(&world.buyer).await?;
    let open_after_posting = payments::shown(&world.handle, &invoice.id).await?.open;
    assert_eq!(open_after_posting, after + d("3"));
    xlarge_module_accounting::posting::run(&world.buyer).await?;
    assert_eq!(
        payments::shown(&world.handle, &invoice.id).await?.open,
        open_after_posting,
        "a posting retry adds nothing to what can be paid"
    );

    #[derive(Debug, serde::Deserialize, surrealdb::types::SurrealValue)]
    struct Posted {
        id: String,
        ledger: String,
        base: Option<String>,
        debit: Decimal,
        credit: Decimal,
        lines: Vec<PostedLine>,
    }
    #[derive(Debug, serde::Deserialize, surrealdb::types::SurrealValue)]
    struct PostedLine {
        account: String,
        debit: Decimal,
        credit: Decimal,
    }
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, ledger,
                    IF base = NONE THEN NONE ELSE record::id(base) END AS base,
                    math::sum(lines.debit) AS debit, math::sum(lines.credit) AS credit,
                    array::map(lines, |$line| {
                        account: $line.account.code, debit: $line.debit, credit: $line.credit
                    }) AS lines
             FROM journal_entry WHERE document = $document",
        )
        .bind(("document", format!("supplier_debit_note:{}", note.id)))
        .await
        .map_err(AppError::from)?;
    let posted: Vec<Posted> = response.take(0).map_err(AppError::from)?;
    assert_eq!(posted.len(), 2, "a retry leaves one entry in each ledger");
    let vuk = posted
        .iter()
        .find(|entry| entry.ledger == "VUK")
        .expect("the VUK entry");
    let mirror = posted
        .iter()
        .find(|entry| entry.ledger == "TFRS_IFRS")
        .expect("the TFRS/IFRS entry");
    assert_eq!(vuk.base, None);
    assert_eq!(mirror.base.as_deref(), Some(vuk.id.as_str()));
    for entry in [&vuk, &mirror] {
        assert_eq!((entry.debit, entry.credit), (d("120"), d("120")));
        assert_eq!(entry.lines.len(), 3);
        for (account, debit, credit) in [
            ("153", d("100"), Decimal::ZERO),
            ("191", d("20"), Decimal::ZERO),
            ("320", Decimal::ZERO, d("120")),
        ] {
            let line = entry
                .lines
                .iter()
                .find(|line| line.account == account)
                .unwrap_or_else(|| panic!("missing {account}: {:?}", entry.lines));
            assert_eq!((line.debit, line.credit), (debit, credit));
        }
    }
    Ok(())
}

/// What has arrived on the shelf: the moves into it of a product, summed.
async fn on_the_shelf(world: &World, sku: &str, place: &str) -> Result<Decimal> {
    let sums: Vec<Option<Decimal>> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE <decimal> math::sum(qty) FROM stock_move
             WHERE product.sku = $sku AND location.code = $place GROUP ALL",
        )
        .bind(("sku", sku.to_string()))
        .bind(("place", place.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(sums.into_iter().flatten().next().unwrap_or_default())
}

/// How many receipts are owed to the books.
async fn receipts_owed(world: &World) -> Result<usize> {
    Ok(xlarge_platform::event::pending(&world.handle)
        .await?
        .into_iter()
        .filter(|event| event.name == xlarge_platform::books::DUE)
        .map(|event| xlarge_platform::books::read(&event.payload))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|due| due.kind == "receipt.stock")
        .count())
}

fn acid_on(line: &str, qty: &str) -> Receiving {
    Receiving {
        id: line.to_string(),
        qty: d(qty),
        place: "STOCK".into(),
        lot: None,
        produced_on: None,
        expires_on: None,
    }
}

/// Two people receive three of a line of five at the same moment: three
/// arrive on the shelf, in the books and on the order, and the one who came
/// second is told the line has no more to give.
#[tokio::test]
async fn two_receipts_at_once_never_take_more_than_the_line() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "5", "KG", "10").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let line = order.lines[0].id.clone();

    let (one, two) = tokio::join!(
        orders::receive(&world.buyer, acid_on(&line, "3")),
        orders::receive(&world.boss, acid_on(&line, "3"))
    );
    let refused: Vec<String> = [one, two]
        .into_iter()
        .filter_map(Result::err)
        .map(|err| err.code.to_string())
        .collect();
    assert_eq!(
        refused,
        vec!["purchase.receives_more_than_ordered".to_string()]
    );
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("3"));
    assert_eq!(receipts_owed(&world).await?, 1);
    let after = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(
        (after.lines[0].received, after.lines[0].left),
        (d("3"), d("2"))
    );
    assert_eq!(after.row.state, "partly_received");
    Ok(())
}

/// A receipt is written once and never removed: deleting it straight from the
/// table or changing the shelf it names is refused, leaving the row, the
/// goods on the shelf and what is owed to the books as they were.
#[tokio::test]
async fn a_receipt_cannot_be_deleted_or_changed() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "5", "KG", "10").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let line = order.lines[0].id.clone();
    orders::receive(&world.buyer, acid_on(&line, "3")).await?;

    async fn rows(world: &World) -> Result<Vec<serde_json::Value>> {
        let rows: Vec<serde_json::Value> = world
            .handle
            .conn()
            .query("SELECT * FROM purchase_receipt")
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(rows)
    }
    let before = rows(&world).await?;
    assert_eq!(before.len(), 1, "one receipt was written");
    let full = before[0]["id"].as_str().expect("the receipt's id");
    let receipt = full.rsplit_once(':').expect("table and id").1.to_string();

    let deleted = world
        .handle
        .guarded("DELETE type::record('purchase_receipt', $id)")
        .bind("id", receipt.clone())
        .run()
        .await;
    let Err(deleted) = deleted else {
        panic!("a receipt was deleted");
    };
    assert_eq!(deleted.code, "purchase.receipt_is_kept");

    let changed = world
        .handle
        .guarded("UPDATE type::record('purchase_receipt', $id) SET place = 'SUPPLIER'")
        .bind("id", receipt)
        .run()
        .await;
    let Err(changed) = changed else {
        panic!("a receipt's shelf was changed");
    };
    assert_eq!(changed.code, "db.readonly");

    assert_eq!(rows(&world).await?, before, "the receipt row changed");
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("3"));
    assert_eq!(receipts_owed(&world).await?, 1);
    Ok(())
}

/// A receipt stopped after its goods were moved and before it was written
/// leaves nothing behind: no goods on the shelf, nothing owed to the books,
/// and the order as it was. Received again, the goods arrive once.
#[tokio::test]
async fn a_receipt_stopped_half_way_moves_no_goods() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "5", "KG", "10").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let line = order.lines[0].id.clone();

    // The stop: the receipt's own write fails, as a crash or a refusal there
    // would, after stock's move was made.
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT stopped_here ON TABLE purchase_receipt WHEN $event = 'CREATE'
             THEN { THROW '{\"code\":\"test.stopped_here\"}' };",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let stopped = orders::receive(&world.buyer, acid_on(&line, "5"))
        .await
        .expect_err("the receipt was stopped");
    assert_eq!(stopped.code, "test.stopped_here");
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, Decimal::ZERO);
    assert_eq!(receipts_owed(&world).await?, 0);
    let after = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(after.row.state, "approved");
    assert_eq!(after.lines[0].left, d("5"));

    world
        .handle
        .conn()
        .query("REMOVE EVENT stopped_here ON TABLE purchase_receipt;")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    orders::receive(&world.buyer, acid_on(&line, "5")).await?;
    assert_eq!(on_the_shelf(&world, "ACID", "STOCK").await?, d("5"));
    assert_eq!(receipts_owed(&world).await?, 1);
    assert_eq!(
        orders::get(&world.handle, &order.row.id).await?.row.state,
        "received"
    );
    Ok(())
}

/// Keep each bill's write open for a moment, so that two people entering one
/// at once have both read the order before either bill is there. Somebody who
/// reads it later is refused by that read, whose answer is another.
async fn bills_take_a_moment(world: &World) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT takes_a_moment ON TABLE purchase_invoice WHEN $event = 'CREATE'
             THEN { sleep(100ms) };",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// Two people enter a bill on one order at the same moment, each under their
/// number: what each was told, and how many bills the order has after.
async fn billed_by_two(
    world: &World,
    order: &str,
    numbers: [String; 2],
) -> Result<(Vec<std::result::Result<(), String>>, usize)> {
    use xlarge_module_purchase::model::NewSupplierInvoice;
    use xlarge_module_purchase::supplier_invoices;
    let mut tasks = Vec::new();
    for number in numbers {
        let ctx = world.buyer.clone();
        let bill = NewSupplierInvoice {
            id: order.to_string(),
            number,
            day: ctx.today().to_string(),
            net: None,
            vat: Some(Some(d("8"))),
        };
        tasks.push(tokio::spawn(async move {
            supplier_invoices::enter(&ctx, bill).await.map(|_| ())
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
    let (bills, _) = supplier_invoices::of_order(&world.handle, order).await?;
    Ok((outcomes, bills.len()))
}

/// One supplier's price for the acid, which a dropship is raised from.
async fn priced_by_one_supplier(world: &World) -> Result<()> {
    prices::set(
        &world.buyer,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: world.supplier.clone(),
            currency: None,
            min_qty: d("1"),
            unit_price: d("100"),
            lead_days: None,
            supplier_code: None,
            valid_from: None,
            valid_to: None,
        },
    )
    .await?;
    Ok(())
}

/// A dropship of two kilograms for one sale: its order's id.
async fn a_dropship(world: &World, sale: &str) -> Result<String> {
    let code =
        xlarge_module_purchase::published::raise_dropship(&world.buyer, "ACID", d("2"), sale, None)
            .await?
            .expect("one supplier");
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_order WHERE code = $code")
        .bind(("code", code))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(ids.into_iter().next().expect("the order"))
}

/// A dropship has no receipt to hold it to one bill, so the order does: two
/// people billing it at the same moment under different numbers leave one
/// bill, and the cost of the goods is told to the books once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropship_billed_by_two_people_at_once_keeps_one_bill() -> Result<()> {
    let world = ready().await?;
    priced_by_one_supplier(&world).await?;
    bills_take_a_moment(&world).await?;
    for round in 0..10 {
        let order = a_dropship(&world, &format!("sale-{round}")).await?;
        let (outcomes, bills) = billed_by_two(
            &world,
            &order,
            [format!("DS-{round}-A"), format!("DS-{round}-B")],
        )
        .await?;
        assert_eq!(bills, 1, "round {round}: {outcomes:?}");
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("purchase.already_billed".to_string())],
            "round {round}"
        );
    }
    let costs = told_by_invoices(&world.handle)
        .await?
        .into_iter()
        .filter(|(kind, _, _)| kind == "dropship.cost")
        .count();
    assert_eq!(costs, 10, "each order's cost is told once");
    Ok(())
}

/// The same paper entered twice at the same moment on a dropship is told by its
/// number, not by its order: confirming an e-document reads that answer to find
/// the bill that is already there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_paper_entered_twice_at_once_on_a_dropship_is_told_by_its_number() -> Result<()> {
    let world = ready().await?;
    priced_by_one_supplier(&world).await?;
    bills_take_a_moment(&world).await?;
    for round in 0..10 {
        let order = a_dropship(&world, &format!("sale-{round}")).await?;
        let number = format!("DS-{round}");
        let (outcomes, bills) = billed_by_two(&world, &order, [number.clone(), number]).await?;
        assert_eq!(bills, 1, "round {round}: {outcomes:?}");
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("purchase.invoice_already_entered".to_string())],
            "round {round}"
        );
    }
    Ok(())
}

/// A subcontracting service has no receipt either: billed by two people at
/// the same moment under different numbers, it keeps one bill and one VAT.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_service_billed_by_two_people_at_once_keeps_one_bill() -> Result<()> {
    use xlarge_module_purchase::published;
    let world = ready().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "PAINTING".into(),
            name: "Painting".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("service".into()),
        },
    )
    .await?;
    bills_take_a_moment(&world).await?;
    for round in 0..10 {
        let order = published::raise_service(
            &world.buyer,
            &world.supplier,
            "PAINTING",
            d("1"),
            d("50"),
            &format!("job-{round}"),
            "the",
        )
        .await?;
        let (outcomes, bills) = billed_by_two(
            &world,
            &order,
            [format!("SV-{round}-A"), format!("SV-{round}-B")],
        )
        .await?;
        assert_eq!(bills, 1, "round {round}: {outcomes:?}");
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("purchase.already_billed".to_string())],
            "round {round}"
        );
    }
    let vats = told_by_invoices(&world.handle)
        .await?
        .into_iter()
        .filter(|(kind, _, _)| kind == "supplier.vat")
        .count();
    assert_eq!(vats, 10, "each order's VAT is told once");
    Ok(())
}

/// The ledger beside purchase, and purchase's answers wired into invoice's
/// ports, as the server mounts them.
pub(super) async fn with_the_books(world: &mut World) -> Result<()> {
    xlarge_module_invoice::purchases::wire(&xlarge_module_purchase::bought::RECEIPTS);
    // Purchase's own bills, by the name the walks of a shared run wire.
    xlarge_module_invoice::intercompany::wire(&crate::intercompany_issued::Meanwhile);
    xlarge_platform::entitlement::grant(&world.db, "acme", "accounting", None, None).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "invoice", None, None).await?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    xlarge_module_accounting::extend(&world.handle).await?;
    xlarge_module_accounting::ledger::seed(&world.handle).await?;
    xlarge_module_accounting::posting::seed(&world.handle).await?;
    world.buyer = acting_as(&world.db, &world.handle, "buyer@example.com").await?;
    world.manager = acting_as(&world.db, &world.handle, "manager@example.com").await?;
    world.boss = acting_as(&world.db, &world.handle, "boss@example.com").await?;
    xlarge_module_invoice::identity::set(
        &world.boss,
        serde_json::from_value(
            serde_json::json!({ "legalName": "Acme", "taxNumber": "1234567890" }),
        )
        .expect("a seller"),
    )
    .await?;
    Ok(())
}

/// `qty` of acid at `price` ordered in `currency` and received in one go:
/// its receipt. A dollar is 30 lira on the day it arrives.
pub(super) async fn received_in(
    world: &World,
    currency: &str,
    qty: &str,
    price: &str,
) -> Result<String> {
    let today = world.buyer.today().to_string();
    if currency != "TRY" {
        xlarge_module_currency::actions::set_rate(
            &world.handle,
            serde_json::from_value(
                serde_json::json!({ "currency": currency, "day": today, "rate": "30" }),
            )
            .expect("a rate"),
            "TRY",
            &today,
            &world.buyer.principal().user,
        )
        .await?;
    }
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: Some(currency.into()),
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d(qty),
            unit: Some("KG".into()),
            unit_price: d(price),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(world, &world.manager, &order.row.id).await?;
    orders::receive(&world.buyer, acid_on(&order.lines[0].id, qty)).await?;
    let receipts: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_receipt")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(receipts.into_iter().next().expect("its receipt"))
}

/// `qty` of the receipt sent back and its IADE issued at `rate`: the
/// document the ledger posts.
pub(super) async fn sent_back_at(
    world: &World,
    receipt: &str,
    qty: &str,
    rate: Option<&str>,
) -> Result<String> {
    let back = xlarge_module_purchase::returns::send_back(&world.buyer, sending_back(receipt, qty))
        .await?;
    issued_at(world, back.invoice.expect("its invoice"), rate).await
}

/// The invoice a return wrote, issued at `rate`: the document the ledger
/// posts.
pub(super) async fn issued_at(world: &World, id: String, rate: Option<&str>) -> Result<String> {
    let draft = xlarge_module_invoice::invoices::get(&world.handle, &id).await?;
    xlarge_module_invoice::invoices::issue(
        &world.buyer,
        xlarge_module_invoice::model::Issuing {
            id: id.clone(),
            version: draft.row.version,
            rate: rate.map(d),
        },
    )
    .await?;
    Ok(format!("invoice:{id}"))
}

/// What an account holds over the whole journal, debits less credits.
pub(super) async fn balance_of(handle: &Handle, account: &str) -> Result<Decimal> {
    let mut balance = Decimal::ZERO;
    for document in journal_documents(handle).await? {
        for (code, debit, credit, _) in posted_lines(handle, &document).await? {
            if code == account {
                balance += debit - credit;
            }
        }
    }
    Ok(balance)
}

/// What all the stock is worth at the end of today.
async fn stock_worth(world: &World) -> Result<Decimal> {
    let total = xlarge_module_stock::worth::totals(
        &world.handle,
        world.buyer.today().date,
        world.buyer.timezone(),
    )
    .await?;
    Ok(total.value)
}

/// One thing done to ten kilograms bought at 10, after they arrived.
#[derive(Debug, Clone, Copy)]
enum Done {
    /// The supplier's bill for all ten is entered, at the case's price.
    Billed,
    Sold(&'static str),
    /// Sent back naming the bill, and the return invoice issued.
    Returned(&'static str),
    /// Sent back under a number nobody entered a bill for.
    ReturnedUnnamed(&'static str),
    /// Sent back, its invoice left a draft until `Issued`.
    Drafted(&'static str),
    Issued,
}

/// Ten kilograms received for 100 and billed at 120 or at 80, and some or all
/// of them sent back, before the bill or after it, naming it or not, with
/// some sold in between. At the end of each: the stock account is what the
/// shelves are worth, at the average and first in, first out, and the cost of
/// goods took the difference the return invoice did not, once.
#[tokio::test]
async fn a_return_after_a_dearer_bill_is_booked_once() -> Result<()> {
    returned_around_a_bill_of("120", 0).await
}

#[tokio::test]
async fn a_return_after_a_cheaper_bill_is_booked_once() -> Result<()> {
    returned_around_a_bill_of("80", 1).await
}

async fn returned_around_a_bill_of(net: &str, at: usize) -> Result<()> {
    use Done::{Billed, Drafted, Issued, Returned, ReturnedUnnamed, Sold};
    // What is done, then the stock account and the cost of goods after a bill
    // of 120 and after one of 80.
    type Case = (&'static [Done], [&'static str; 2], [&'static str; 2]);
    let cases: [Case; 11] = [
        (&[Billed, Returned("10")], ["0", "0"], ["0", "0"]),
        (&[Billed, Returned("4")], ["72", "48"], ["0", "0"]),
        (
            &[Billed, Returned("4"), Returned("6")],
            ["0", "0"],
            ["0", "0"],
        ),
        (
            &[Billed, Sold("4"), Returned("6")],
            ["0", "0"],
            ["48", "32"],
        ),
        (
            &[Sold("4"), Billed, Returned("6")],
            ["0", "0"],
            ["48", "32"],
        ),
        (&[Billed, ReturnedUnnamed("10")], ["0", "0"], ["20", "-20"]),
        (&[Billed, ReturnedUnnamed("4")], ["80", "40"], ["0", "0"]),
        (
            &[Billed, ReturnedUnnamed("4"), Returned("6")],
            ["0", "0"],
            ["8", "-8"],
        ),
        (&[Returned("10"), Billed], ["0", "0"], ["20", "-20"]),
        (
            &[Returned("4"), Billed, Returned("6")],
            ["0", "0"],
            ["8", "-8"],
        ),
        (&[Drafted("10"), Billed, Issued], ["0", "0"], ["20", "-20"]),
    ];
    let mut wrong = Vec::new();
    for (steps, stock, cost) in cases {
        let mut world = ready().await?;
        with_the_books(&mut world).await?;
        let receipt = received_in(&world, "TRY", "10", "10").await?;
        let mut draft = None;
        for step in steps {
            match *step {
                Billed => bill_for(&world, &receipt, net).await?,
                Sold(qty) => delivered(&world, qty).await?,
                Returned(qty) => {
                    sent_back_at(&world, &receipt, qty, None).await?;
                }
                ReturnedUnnamed(qty) => {
                    let mut back = sending_back(&receipt, qty);
                    back.supplier_invoice_number = "ABC2026000000999".into();
                    let back =
                        xlarge_module_purchase::returns::send_back(&world.buyer, back).await?;
                    issued_at(&world, back.invoice.expect("its invoice"), None).await?;
                }
                Drafted(qty) => {
                    draft = xlarge_module_purchase::returns::send_back(
                        &world.buyer,
                        sending_back(&receipt, qty),
                    )
                    .await?
                    .invoice;
                }
                Issued => {
                    issued_at(&world, draft.take().expect("a draft"), None).await?;
                }
            }
        }
        let found = stock_cost_and_shelves(&world).await?;
        // First in, first out the six left are six tenths of the billed
        // lot, whatever price the other four went back at.
        let layers = if d(stock[at]).is_zero() {
            Decimal::ZERO
        } else {
            d(net) * d("0.6")
        };
        let wanted = (d(stock[at]), d(cost[at]), d(stock[at]), layers);
        if found != wanted {
            wrong.push(format!(
                "{steps:?} billed at {net}: {found:?}, not {wanted:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "153, 621, the shelves at the average and first in, first out:\n{}",
        wrong.join("\n")
    );
    Ok(())
}

/// Dollars bought at 30, billed at another price and sent back: 153 gives up
/// what the goods came in at, and what the bill moved goes to the cost of
/// goods once the shelf is empty.
#[tokio::test]
async fn a_dollar_return_after_a_bill_at_another_price_leaves_the_books_with_the_shelf()
-> Result<()> {
    for (net, parts, stock, cost) in [
        ("120", ["10", ""], "0", "600"),
        ("80", ["10", ""], "0", "-600"),
        ("120", ["4", ""], "2400", "0"),
        ("120", ["4", "6"], "0", "600"),
        ("80", ["4", "6"], "0", "-600"),
    ] {
        let mut world = ready().await?;
        with_the_books(&mut world).await?;
        let receipt = received_in(&world, "USD", "10", "10").await?;
        bill_for(&world, &receipt, net).await?;
        for qty in parts.into_iter().filter(|qty| !qty.is_empty()) {
            sent_back_at(&world, &receipt, qty, Some("30")).await?;
        }
        let (books, sold, average, _) = stock_cost_and_shelves(&world).await?;
        assert_eq!(
            (books, sold, average),
            (d(stock), d(cost), d(stock)),
            "{parts:?} billed at {net}"
        );
    }
    Ok(())
}

/// Five sold at a till before the order that brings them is received: its
/// goods settle that sale, in the accounts too, and stock that is gone is worth
/// nothing. One more than was missing is worth its own price. The bill that
/// then asks another price finds none left, or the one.
#[tokio::test]
async fn an_order_received_after_its_goods_were_sold_settles_the_sale() -> Result<()> {
    use xlarge_module_stock::published::{Selling, recorded_sale};
    for (qty, stock, cost, billed_at, stock_then, cost_then) in [
        ("5", "0", "50", "60", "0", "60"),
        ("6", "10", "50", "72", "22", "50"),
    ] {
        let mut world = ready().await?;
        with_the_books(&mut world).await?;
        let day = world.buyer.today().date;
        let sold = Selling {
            sku: "ACID".into(),
            lot: None,
            shelf: "STOCK".into(),
            qty: d("5"),
            reference: "LATE".into(),
        };
        let (by, now) = (&world.buyer.principal().user, chrono::Utc::now());
        recorded_sale(&world.handle, by, "late", vec![sold], now, day, day)
            .await?
            .append_to(world.handle.guarded("LET $other_work = true;"))
            .run()
            .await?;
        let receipt = received_in(&world, "TRY", qty, "10").await?;
        let (stock, cost) = (d(stock), d(cost));
        assert_eq!(
            stock_cost_and_shelves(&world).await?,
            (stock, cost, stock, stock),
            "{qty} received"
        );
        bill_for(&world, &receipt, billed_at).await?;
        let (stock, cost) = (d(stock_then), d(cost_then));
        assert_eq!(
            stock_cost_and_shelves(&world).await?,
            (stock, cost, stock, stock),
            "{qty} billed"
        );
    }
    Ok(())
}

/// The supplier's bill for what one receipt's order brought, under the number
/// `sending_back` names.
async fn bill_for(world: &World, receipt: &str, net: &str) -> Result<()> {
    let order: Option<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(order_line.purchase_order)
             FROM type::record('purchase_receipt', $receipt)",
        )
        .bind(("receipt", receipt.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    billed(world, &order.expect("its order"), "ABC2026000000123", net).await?;
    Ok(())
}

/// After a posting run that refused nothing and a check that found nothing:
/// 153, 621, and the shelves at the average and first in, first out.
pub(super) async fn stock_cost_and_shelves(
    world: &World,
) -> Result<(Decimal, Decimal, Decimal, Decimal)> {
    let ran = post_due(world).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    let again = post_due(world).await?;
    assert_eq!((again.posted, again.reversed), (0, 0), "{again:?}");
    let findings = xlarge_module_accounting::check::findings(&world.buyer).await?;
    assert!(findings.is_empty(), "{findings:?}");
    let worth = xlarge_module_stock::worth::totals(
        &world.handle,
        world.buyer.today().date,
        world.buyer.timezone(),
    )
    .await?;
    Ok((
        balance_of(&world.handle, "153").await?,
        balance_of(&world.handle, "621").await?,
        worth.value,
        worth.fifo,
    ))
}

/// Dollars bought at 30 and sent back at 40: 320 is debited what the IADE
/// says, 153 gives up the 3,000 that left the shelf and not the 4,000 of the
/// IADE's day, and the 1,000 between them is a gain on 646, in one entry.
#[tokio::test]
async fn a_dearer_dollar_on_a_supplier_return_is_a_gain_on_646() -> Result<()> {
    let mut world = ready().await?;
    with_the_books(&mut world).await?;
    let receipt = received_in(&world, "USD", "10", "10").await?;
    let document = sent_back_at(&world, &receipt, "10", Some("40")).await?;

    let ran = post_due(&world).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted_lines(&world.handle, &document).await?,
        vec![
            (
                "320".into(),
                d("4800"),
                d("0"),
                Some(world.supplier.clone())
            ),
            ("153".into(), d("0"), d("3000"), None),
            ("391".into(), d("0"), d("800"), None),
            ("646".into(), d("0"), d("1000"), None),
        ]
    );
    assert_eq!(balance_of(&world.handle, "153").await?, d("0"));
    assert_eq!(stock_worth(&world).await?, d("0"));

    let again = post_due(&world).await?;
    assert_eq!((again.posted, again.reversed), (0, 0), "{again:?}");
    Ok(())
}

/// The other way: at 25 the IADE is worth 500 less than what left the shelf,
/// and that is a loss on 656. The loss is a debit of its own, beyond the
/// IADE's gross, and neither the next run nor the check takes that for an
/// amount that moved.
#[tokio::test]
async fn a_cheaper_dollar_on_a_supplier_return_is_a_loss_on_656() -> Result<()> {
    let mut world = ready().await?;
    with_the_books(&mut world).await?;
    let receipt = received_in(&world, "USD", "10", "10").await?;
    let document = sent_back_at(&world, &receipt, "10", Some("25")).await?;

    let ran = post_due(&world).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted_lines(&world.handle, &document).await?,
        vec![
            (
                "320".into(),
                d("3000"),
                d("0"),
                Some(world.supplier.clone())
            ),
            ("153".into(), d("0"), d("3000"), None),
            ("391".into(), d("0"), d("500"), None),
            ("656".into(), d("500"), d("0"), None),
        ]
    );
    assert_eq!(balance_of(&world.handle, "153").await?, d("0"));
    assert_eq!(stock_worth(&world).await?, d("0"));

    let again = post_due(&world).await?;
    assert_eq!((again.posted, again.reversed), (0, 0), "{again:?}");
    let findings = xlarge_module_accounting::check::findings(&world.buyer).await?;
    assert!(findings.is_empty(), "{findings:?}");
    Ok(())
}

/// A return in the workspace's own currency has no rate to differ by: 153 is
/// credited the IADE's net, as it always was, even where the receipt's
/// rounded cost, prorated, is a kurus away from it (2.01 against 2.00).
#[tokio::test]
async fn a_supplier_return_in_lira_posts_its_own_net() -> Result<()> {
    let mut world = ready().await?;
    with_the_books(&mut world).await?;
    let receipt = received_in(&world, "TRY", "3", "1.002").await?;
    let document = sent_back_at(&world, &receipt, "2", None).await?;

    let ran = post_due(&world).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted_lines(&world.handle, &document).await?,
        vec![
            (
                "320".into(),
                d("2.40"),
                d("0"),
                Some(world.supplier.clone())
            ),
            ("153".into(), d("0"), d("2.00"), None),
            ("391".into(), d("0"), d("0.40"), None),
        ]
    );
    Ok(())
}

/// A return posted before the profile had its gain and loss lines stays as it
/// was written: the lines a later build adds are for what is posted from then
/// on, and the next run neither reverses the entry nor finds fault with it.
#[tokio::test]
async fn a_supplier_return_already_posted_is_left_as_it_was_written() -> Result<()> {
    let mut world = ready().await?;
    with_the_books(&mut world).await?;
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('posting_profile', 'return.supplier') SET lines = [
                 { side: 'debit', amount: 'owed', account: '320', partner: true },
                 { side: 'credit', amount: 'net', account: '153', partner: false },
                 { side: 'credit', amount: 'vat', account: '391', partner: false },
                 { side: 'debit', amount: 'withheld', account: '', partner: false }
             ], version += 1",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let receipt = received_in(&world, "USD", "10", "10").await?;
    let document = sent_back_at(&world, &receipt, "10", Some("25")).await?;
    post_due(&world).await?;
    let before = posted_lines(&world.handle, &document).await?;
    assert_eq!(before.len(), 3, "{before:?}");

    xlarge_module_accounting::posting::seed(&world.handle).await?;
    let again = post_due(&world).await?;
    assert_eq!((again.posted, again.reversed), (0, 0), "{again:?}");
    assert_eq!(posted_lines(&world.handle, &document).await?, before);
    let findings = xlarge_module_accounting::check::findings(&world.buyer).await?;
    assert!(findings.is_empty(), "{findings:?}");
    Ok(())
}

#[tokio::test]
async fn the_waiting_order_names_the_current_role_and_request() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "2", "KG", "25").await?;
    let sent = orders::submit(&world.buyer, at(&order)).await?;
    let step = step_of(&world.handle, &order.row.id).await?;
    let waiting = approval::waiting_on(&world.handle, &step).await?;
    let shown = serde_json::json!(sent);
    assert_eq!(shown["needsRole"], "manager");
    assert_eq!(shown["request"], waiting.request);
    Ok(())
}

#[tokio::test]
async fn the_request_names_its_order_only_as_the_reader_may_see_it() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "2", "KG", "25").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(approval::definitions(&[]))?;
    registry.add(xlarge_module_purchase::actions::definitions())?;
    registry.declare_approval_labels(
        "purchase",
        &xlarge_module_purchase::manifest()?.approval_labels,
    )?;
    let inbox = registry
        .call(&world.manager, "approvals.inbox", serde_json::json!({}))
        .await?;
    let row = &inbox["rows"][0];
    let label = row["label"].as_str().unwrap_or_default();
    assert!(label.contains(&order.row.code), "{row}");
    assert!(
        label.contains("Reagent Co") && label.contains("50.00 TRY"),
        "{row}"
    );
    for query in ["reagent", "50.00", &order.row.code] {
        let found = registry
            .call(
                &world.manager,
                "approvals.inbox",
                serde_json::json!({"query":query}),
            )
            .await?;
        assert_eq!(found["rows"][0]["id"], row["id"]);
    }
    let id = &row["request"];
    let card = registry
        .call(
            &world.buyer,
            "approvals.request",
            serde_json::json!({"id":id}),
        )
        .await?;
    assert_eq!(card["label"], label);
    registry.guard_reads(&xlarge_platform::manifest::ReadPolicyDecl {
        name: "purchase.cost".into(),
        actions: vec!["purchase.order".into()],
        fields: vec!["net".into()],
        hidden_from: vec!["manager".into()],
        recorded_on: None,
        kind: None,
        id: None,
    })?;
    let hidden = registry
        .call(&world.manager, "approvals.inbox", serde_json::json!({}))
        .await?;
    let card = registry
        .call(
            &world.manager,
            "approvals.request",
            serde_json::json!({"id":id}),
        )
        .await?;
    let searched = registry
        .call(
            &world.manager,
            "approvals.inbox",
            serde_json::json!({"query":"50.00"}),
        )
        .await?;
    assert_eq!(searched["rows"], serde_json::json!([]));
    for item in [&hidden["rows"][0], &card] {
        assert!(
            item["label"]
                .as_str()
                .unwrap_or_default()
                .contains(&order.row.code)
        );
        assert!(!item["label"].as_str().unwrap_or_default().contains("50.00"));
        assert!(item["amount"].is_null());
    }
    Ok(())
}

pub(super) async fn offered(ctx: &Ctx, id: &str, button: &str, expected: bool) -> Result<()> {
    use serde_json::json;
    let (source, key) = match button {
        "open" => (include_str!("../surfaces/blanket.toml"), "blanket"),
        "receive" => (include_str!("../surfaces/order_line.toml"), "line"),
        _ => (include_str!("../surfaces/order.toml"), "order"),
    };
    let screen = xlarge_catalog::SurfaceDef::parse(source).expect("purchase screen");
    let read = xlarge_module_purchase::actions::definitions()
        .into_iter()
        .find(|a| a.name == screen.surface)
        .expect("read");
    let data = json!({(key):(read.handler)(ctx.clone(),json!({"id":id})).await?});
    let path = screen
        .components
        .iter()
        .find(|c| c.id == button)
        .expect("button")
        .properties["when"]
        .as_str()
        .expect("path");
    assert_eq!(
        data.pointer(path).and_then(|flag| flag.as_bool()),
        Some(expected),
        "{button} on {id}"
    );
    Ok(())
}

#[tokio::test]
async fn order_controls_follow_the_lines_and_the_lock() -> Result<()> {
    let world = ready().await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;

    offered(&world.buyer, &order.row.id, "submit", false).await?;
    for _ in 0..2 {
        orders::add_line(
            &world.buyer,
            NewLine {
                id: order.row.id.clone(),
                product: "ACID".into(),
                variant: None,
                qty: d("1"),
                unit: Some("KG".into()),
                unit_price: d("12"),
                discount: None,
                expected_on: None,
                vat_code: "KDV20A".into(),
                description: None,
            },
        )
        .await?;
    }
    let order = orders::get(&world.handle, &order.row.id).await?;
    offered(&world.buyer, &order.row.id, "submit", true).await?;
    orders::submit(&world.buyer, at(&order)).await?;
    offered(&world.buyer, &order.row.id, "submit", false).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    let id = &order.lines[0].id;
    offered(&world.buyer, id, "receive", true).await?;
    let receipt = || Receiving {
        id: id.clone(),
        qty: d("1"),
        place: "STOCK".into(),
        lot: None,
        produced_on: None,
        expires_on: None,
    };
    orders::receive(&world.buyer, receipt()).await?;
    offered(&world.buyer, id, "receive", false).await?;
    offered(&world.buyer, &order.lines[1].id, "receive", true).await?;
    assert_eq!(
        orders::receive(&world.buyer, receipt())
            .await
            .expect_err("already received")
            .code,
        "purchase.receives_more_than_ordered"
    );
    let draft = an_order(&world, "1", "KG", "5").await?;
    let locked = orders::lock(&world.buyer, at(&draft)).await?;
    offered(&world.buyer, &locked.row.id, "unlock", true).await?;
    orders::cancel(&world.buyer, at(&locked)).await?;
    offered(&world.buyer, &locked.row.id, "unlock", false).await?;
    Ok(())
}

#[test]
fn partner_choices_match_the_form() {
    let source = include_str!("../surfaces/rfq.toml");
    let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
    let pickers = screen.pickers();
    let picker = pickers
        .iter()
        .find(|p| p.from == "partners.list")
        .expect("filtered partners");
    let read = screen
        .reads
        .iter()
        .find(|r| r.key() == picker.key)
        .expect("picker read");
    assert_eq!(read.action, picker.from);
    let args = read.with.as_ref().expect("picker filters");
    assert_eq!(picker.id, "send_supplier");
    assert_eq!(args["kind"].as_str(), Some("supplier"));
    assert_eq!(args["emailRequired"].as_bool(), Some(true));
    assert!(
        pickers
            .iter()
            .any(|p| p.id == "supplier" && p.from == "partners.suppliers")
    );
}

#[tokio::test]
async fn a_return_keeps_receipt_cost_and_gain_after_purchase_is_off() -> Result<()> {
    use xlarge_module_invoice::purchases;
    let mut world = ready().await?;
    with_the_books(&mut world).await?;
    let receipt = received_in(&world, "USD", "10", "10").await?;
    let document = sent_back_at(&world, &receipt, "10", Some("40")).await?;
    let before = purchases::sent_back(&world.buyer).await?;
    assert_eq!(
        before[document.strip_prefix("invoice:").unwrap()],
        d("3000")
    );
    let bought = purchases::ask(&world.buyer, "2000-01-01", "2099-12-31").await?;
    assert!(bought.is_some());
    xlarge_platform::entitlement::revoke(&world.db, "acme", "purchase").await?;
    world.buyer = acting_as(&world.db, &world.handle, "buyer@example.com").await?;
    assert!(!world.buyer.workspace_has("purchase"));
    let ran = post_due(&world).await?;
    assert!(ran.refused.is_empty(), "{ran:?}");
    let lines = posted_lines(&world.handle, &document).await?;
    for (account, credit) in [("153", "3000"), ("646", "1000")] {
        assert!(
            lines.contains(&(account.into(), d("0"), d(credit), None)),
            "{lines:?}"
        );
    }
    let again = post_due(&world).await?;
    assert_eq!((again.posted, again.reversed), (0, 0));
    assert_eq!(purchases::sent_back(&world.buyer).await?, before);
    assert_eq!(
        purchases::ask(&world.buyer, "2000-01-01", "2099-12-31").await?,
        bought
    );
    Ok(())
}

#[tokio::test]
async fn goods_day_purchase_keeps_the_receipt_and_its_entry_together() -> Result<()> {
    let world = ready().await?;
    world.db.set_clock(
        xlarge_platform::clock::Clock::fixed("2026-12-29T09:00:00Z").expect("fixed test clock"),
    );
    let order = an_order(&world, "2", "KG", "12").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    world.db.advance_days(4);
    let receive = xlarge_module_purchase::actions::definitions()
        .into_iter()
        .find(|action| action.name == "purchase.receive")
        .expect("purchase.receive action");
    (receive.handler)(
        world.buyer.clone(),
        serde_json::json!({
            "id":order.lines[0].id, "place":"STOCK", "qty":"2", "movedOn":"2026-12-30"
        }),
    )
    .await?;
    let mut response=world.handle.conn().query(
        "SELECT VALUE received_on FROM purchase_receipt;
         SELECT VALUE moved_on FROM stock_move WHERE product.sku = 'ACID';
         SELECT VALUE payload.day FROM _outbox WHERE name = 'books.entry_due' AND payload.kind = 'receipt.stock';"
    ).await.map_err(AppError::from)?;
    for (index, n) in [1, 2, 1].into_iter().enumerate() {
        let days: Vec<String> = response.take(index).map_err(AppError::from)?;
        assert_eq!(days, vec!["2026-12-30"; n]);
    }
    Ok(())
}

#[tokio::test]
async fn chosen_offer_distinguishes_a_free_line_from_a_missing_price() -> Result<()> {
    use serde_json::json;
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let ctx = &world.buyer;
    let asked = rfqs::add(
        ctx,
        serde_json::from_value(json!({"product":"ACID","qty":"1","currency":"EUR"})).unwrap(),
    )
    .await?;
    let id = asked.row.id;
    let lined = rfqs::add_line(
        ctx,
        serde_json::from_value(
            json!({"id":id,"version":asked.row.version,"product":"ACID","qty":"10","unit":"KG"}),
        )
        .unwrap(),
    )
    .await?;
    rfqs::open(
        ctx,
        At {
            id: id.clone(),
            version: lined.row.version,
        },
    )
    .await?;
    let offer = rfqs::add_quote(
        ctx,
        xlarge_platform::wire::read(json!({
            "id": id, "partner": world.supplier, "unitPrice": "0",
            "linePrices": [null], "discount": "10", "leadDays": "0"
        }))?,
    )
    .await?;
    rfqs::award(ctx, &offer.id).await?;
    let missing = rfqs::order(ctx, &id, Some("KDV20A")).await.unwrap_err();
    assert_eq!(missing.code, "purchase.rfq_missing_price");
    assert_eq!(missing.params["product"], "ACID");
    for (min, price) in [("1", "20"), ("10", "12"), ("11", "8")] {
        prices::set(
            ctx,
            NewSupplierPrice {
                product: "ACID".into(),
                partner: world.supplier.clone(),
                currency: Some("EUR".into()),
                min_qty: d(min),
                unit_price: d(price),
                lead_days: None,
                supplier_code: None,
                valid_from: None,
                valid_to: None,
            },
        )
        .await?;
    }
    let order = rfqs::order(ctx, &id, Some("KDV20A")).await?;
    assert_eq!(order.row.currency, "EUR");
    assert_eq!(order.lines[0].unit_price, d("0"));
    assert_eq!(order.lines[1].unit_price, d("12"));
    assert_eq!(order.lines[1].discount, d("10"));
    assert_eq!(order.lines[1].expected_on, Some(ctx.today().to_string()));
    let lines = serde_json::to_value(&order.lines).unwrap();
    assert_eq!(lines[0]["listPriceUsed"], false);
    assert_eq!(lines[1]["listPriceUsed"], true);
    Ok(())
}

#[tokio::test]
async fn a_bill_compares_with_the_discounted_offer_and_the_list_stays_put() -> Result<()> {
    use serde_json::json;
    use xlarge_module_purchase::{rfqs, supplier_invoices};
    let world = ready().await?;
    priced_by_one_supplier(&world).await?;
    let ctx = &world.buyer;
    let asked = rfqs::add(
        ctx,
        serde_json::from_value(json!({"product":"ACID","qty":"10"})).unwrap(),
    )
    .await?;
    let id = asked.row.id;
    rfqs::open(
        ctx,
        At {
            id: id.clone(),
            version: asked.row.version,
        },
    )
    .await?;
    let offer = rfqs::add_quote(
        ctx,
        serde_json::from_value(
            json!({"id":id,"partner":world.supplier,"unitPrice":"80","discount":"10"}),
        )
        .unwrap(),
    )
    .await?;
    rfqs::award(ctx, &offer.id).await?;
    let order = rfqs::order(ctx, &id, Some("KDV20A")).await?;
    assert_eq!(order.net, d("720"));
    assert_eq!(
        an_order(&world, "10", "KG", "1").await?.lines[0].unit_price,
        d("100")
    );
    orders::submit(ctx, at(&order)).await?;
    decide(&world, &world.manager, &order.row.id).await?;
    orders::receive(
        ctx,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("10"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let invoice = supplier_invoices::enter(
        ctx,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: order.row.id,
            number: "ABC2026000000012".into(),
            day: ctx.today().to_string(),
            net: Some(Some(d("750"))),
            vat: None,
        },
    )
    .await?;
    assert_eq!((invoice.received, invoice.difference), (d("720"), d("30")));
    Ok(())
}

async fn open_offer_request(world: &World, unit: &str) -> Result<String> {
    use xlarge_module_purchase::rfqs;
    let draft = rfqs::add(
        &world.buyer,
        xlarge_platform::wire::read(serde_json::json!({"product":"ACID","qty":"2","unit":unit}))?,
    )
    .await?;
    rfqs::open(&world.buyer, at_rfq(&draft)).await?;
    Ok(draft.row.id)
}

fn at_rfq(request: &xlarge_module_purchase::model::Rfq) -> At {
    At {
        id: request.row.id.clone(),
        version: request.row.version,
    }
}

async fn offer_terms(
    world: &World,
    id: &str,
    price: Option<&str>,
    discount: &str,
    currency: &str,
) -> Result<xlarge_module_purchase::model::Quote> {
    let input = xlarge_platform::wire::read(serde_json::json!({
        "id": id, "partner": world.supplier, "unitPrice": price,
        "discount": discount, "currency": currency
    }))?;
    xlarge_module_purchase::rfqs::add_quote(&world.buyer, input).await
}

#[tokio::test]
async fn offer_review_cheapest_counts_discount() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let id = open_offer_request(&world, "KG").await?;
    let discounted = offer_terms(&world, &id, Some("100"), "20", "TRY").await?;
    offer_terms(&world, &id, Some("90"), "0", "TRY").await?;
    let found = rfqs::get(&world.buyer, &id).await?;
    assert_eq!(found.cheapest_price, Some(d("80")));
    assert!(found.comparison[0].cheapest);
    assert_eq!(discounted.id, found.quotes[0].id);
    Ok(())
}

#[tokio::test]
async fn offer_review_cheapest_needs_rates() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let id = open_offer_request(&world, "KG").await?;
    let discounted = offer_terms(&world, &id, Some("100"), "20", "TRY").await?;
    let foreign = offer_terms(&world, &id, Some("70"), "0", "EUR").await?;
    let found = rfqs::get(&world.buyer, &id).await?;
    assert!(found.cheapest_name.is_none());
    assert!(found.comparison.iter().all(|line| !line.cheapest));
    assert_eq!(serde_json::to_value(&found).unwrap()["missingRate"], true);
    let today = world.buyer.today().to_string();
    xlarge_module_currency::actions::set_rate(
        &world.handle,
        xlarge_platform::wire::read(serde_json::json!({"currency":"EUR","day":today,"rate":"40"}))?,
        "TRY",
        &today,
        &world.buyer.principal().user,
    )
    .await?;
    assert!(rfqs::quote(&world.buyer, &discounted.id).await?.cheapest);
    rfqs::award(&world.buyer, &foreign.id).await?;
    let order = rfqs::order(&world.buyer, &id, Some("KDV20A")).await?;
    assert_eq!(order.row.currency, "EUR");
    assert_eq!(order.lines[0].unit_price, d("70"));
    Ok(())
}

#[tokio::test]
async fn offer_review_converts_the_break_and_unit_price() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    priced_by_one_supplier(&world).await?;
    prices::set(
        &world.buyer,
        xlarge_platform::wire::read(serde_json::json!({
            "product":"ACID","partner":world.supplier,"unitPrice":"10","minQty":"2000"
        }))?,
    )
    .await?;
    let id = open_offer_request(&world, "TON").await?;
    let offer = offer_terms(&world, &id, None, "10", "TRY").await?;
    rfqs::award(&world.buyer, &offer.id).await?;
    let order = rfqs::order(&world.buyer, &id, Some("KDV20A")).await?;
    assert_eq!(order.lines[0].unit_price, d("10000"));
    assert_eq!(order.net, d("18000"));
    Ok(())
}

#[tokio::test]
async fn offer_review_units_must_fit_on_both_forms() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let error = open_offer_request(&world, "unknown").await.unwrap_err();
    assert_eq!(error.params["product"], "ACID");
    let draft = rfqs::add(
        &world.buyer,
        xlarge_platform::wire::read(serde_json::json!({"product":"ACID","qty":"1"}))?,
    )
    .await?;
    let error = rfqs::add_line(
        &world.buyer,
        xlarge_platform::wire::read(serde_json::json!({
            "id":draft.row.id,"version":draft.row.version,"product":"ACID","qty":"2","unit":"ADET"
        }))?,
    )
    .await
    .unwrap_err();
    assert_eq!(error.params["product"], "ACID");
    Ok(())
}

#[tokio::test]
async fn offer_review_uses_active_buying_rates() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let rate = xlarge_module_tax::published::by_code(&world.handle, "KDV20A")
        .await?
        .unwrap();
    xlarge_module_tax::actions::archive(&world.handle, &rate.id, 1).await?;
    xlarge_module_tax::actions::create(
        &world.handle,
        xlarge_platform::wire::read(serde_json::json!({
            "code":"KDV22A","name":"Buying 22","rate":"22","side":"purchase"
        }))?,
    )
    .await?;
    for own in [false, true] {
        if own {
            world
                .handle
                .conn()
                .query("UPDATE product SET tax = 'KDV1A', version = version + 1 WHERE sku = 'ACID'")
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
        }
        let id = open_offer_request(&world, "KG").await?;
        let offer = offer_terms(&world, &id, Some("1"), "0", "TRY").await?;
        rfqs::award(&world.buyer, &offer.id).await?;
        let request = rfqs::get(&world.buyer, &id).await?;
        assert_eq!(request.needs_vat, !own);
        if !own {
            let err = rfqs::order(&world.buyer, &id, None).await.unwrap_err();
            assert_eq!(err.code, "purchase.no_buying_rate");
            let archived = rfqs::order(&world.buyer, &id, Some("KDV20A"))
                .await
                .unwrap_err();
            assert_eq!(archived.code, "purchase.vat_not_for_buying");
        }
        let order = rfqs::order(&world.buyer, &id, (!own).then_some("KDV22A")).await?;
        assert_eq!(
            order.lines[0].vat_code,
            if own { "KDV1A" } else { "KDV22A" }
        );
        assert_eq!(order.lines[0].vat_rate, if own { d("1") } else { d("22") });
    }
    Ok(())
}

#[test]
fn offer_review_tables_and_help_explain_the_discount() {
    let form = include_str!("../surfaces/rfq.toml");
    assert_eq!(form.matches("field = \"discount\"").count(), 3);
}

#[test]
fn offer_review_help_explains_fallback_discount() {
    for (help, words) in [
        (include_str!("../help/rfq.en.md"), "discount also"),
        (include_str!("../help/rfq.de.md"), "Rabatt gilt auch"),
        (include_str!("../help/rfq.tr.md"), "iskonto liste"),
    ] {
        assert!(help.contains(words));
    }
}

#[test]
fn offer_review_prices_keep_their_position() {
    for dictionary in [
        include_str!("../i18n/en.toml"),
        include_str!("../i18n/de.toml"),
        include_str!("../i18n/tr.toml"),
    ] {
        assert!(
            dictionary
                .lines()
                .find(|line| line.contains("purchase.quote_lines"))
                .unwrap()
                .contains("{count}")
        );
    }
}

#[tokio::test]
async fn award_terms_a_whole_dozen_reaches_the_break() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let ctx = &world.buyer;
    xlarge_module_uom::actions::create(
        &world.handle,
        xlarge_platform::wire::read(serde_json::json!({
            "code":"DOZ","name":"Dozen","category":"count","factor":"12"
        }))?,
    )
    .await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_platform::wire::read(serde_json::json!({
            "sku":"PENS","name":"Pens","unit":"DOZ"
        }))?,
    )
    .await?;
    prices::set(
        ctx,
        xlarge_platform::wire::read(serde_json::json!({
            "product":"PENS","partner":world.supplier,"minQty":"1","unitPrice":"120"
        }))?,
    )
    .await?;
    let draft = rfqs::add(
        ctx,
        xlarge_platform::wire::read(serde_json::json!({
            "product":"PENS","qty":"12","unit":"PCS"
        }))?,
    )
    .await?;
    rfqs::open(ctx, at_rfq(&draft)).await?;
    let offer = offer_terms(&world, &draft.row.id, None, "0", "TRY").await?;
    rfqs::award(ctx, &offer.id).await?;
    let order = rfqs::order(ctx, &draft.row.id, Some("KDV20A")).await?;
    assert_eq!(order.lines[0].unit_price, d("10"));
    assert_eq!(order.net, d("120"));
    Ok(())
}

#[tokio::test]
async fn award_terms_no_implicit_buying_rate() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let id = open_offer_request(&world, "KG").await?;
    let offer = offer_terms(&world, &id, Some("100"), "0", "TRY").await?;
    rfqs::award(&world.buyer, &offer.id).await?;
    let err = rfqs::order(&world.buyer, &id, None).await.unwrap_err();
    assert_eq!(err.params["product"], "Sulphuric acid");
    assert_eq!(err.field.as_deref(), Some("vatCode"));
    Ok(())
}

#[tokio::test]
async fn award_terms_empty_foreign_offer_does_not_block_comparison() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let id = open_offer_request(&world, "KG").await?;
    offer_terms(&world, &id, Some("10.01"), "10", "TRY").await?;
    offer_terms(&world, &id, None, "0", "EUR").await?;
    let found = rfqs::get(&world.buyer, &id).await?;
    assert_eq!(found.cheapest_price, Some(d("9.009")));
    assert!(found.comparison[0].cheapest);
    Ok(())
}

async fn grams(listed: &str, price: &str, net: &str) -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let ctx = &world.buyer;
    prices::set(
        ctx,
        xlarge_platform::wire::read(serde_json::json!({
            "product":"ACID","partner":world.supplier,"minQty":"0.5","unitPrice":listed
        }))?,
    )
    .await?;
    let draft = rfqs::add(
        ctx,
        xlarge_platform::wire::read(serde_json::json!({
            "product":"ACID","qty":"500","unit":"G"
        }))?,
    )
    .await?;
    rfqs::open(ctx, at_rfq(&draft)).await?;
    let offer = offer_terms(&world, &draft.row.id, None, "0", "TRY").await?;
    rfqs::award(ctx, &offer.id).await?;
    let order = rfqs::order(ctx, &draft.row.id, Some("KDV20A")).await?;
    assert_eq!(order.net, d(net));
    assert_eq!(order.lines[0].unit_price, d(price));
    Ok(())
}

#[tokio::test]
async fn award_terms_grams_are_not_free() -> Result<()> {
    grams("2.50", "0.0025", "1.25").await
}

#[tokio::test]
async fn award_terms_grams_are_not_doubled() -> Result<()> {
    grams("5.00", "0.005", "2.50").await
}

#[tokio::test]
async fn award_terms_cheapest_gram_keeps_its_precision() -> Result<()> {
    use xlarge_module_purchase::rfqs;
    let world = ready().await?;
    let id = open_offer_request(&world, "G").await?;
    offer_terms(&world, &id, Some("0.005"), "50", "TRY").await?;
    let found = rfqs::get(&world.buyer, &id).await?;
    assert_eq!(found.cheapest_price, Some(d("0.0025")));
    Ok(())
}

#[tokio::test]
async fn stopping_either_side_releases_the_order_and_the_request() -> Result<()> {
    let world = ready().await?;
    for route in ["refusal", "withdrawal", "draft"] {
        let order = an_order(&world, "2", "KG", "25").await?;
        let sent = orders::submit(&world.buyer, at(&order)).await?;
        let step = step_of(&world.handle, &order.row.id).await?;
        if route == "draft" {
            orders::withdraw(&world.buyer, at(&sent)).await?;
        } else {
            let who = if route == "refusal" {
                &world.manager
            } else {
                &world.buyer
            };
            approval::decide(
                who,
                &xlarge_module_purchase::approvals::definitions(),
                &step,
                "rejected",
            )
            .await?;
        }
        let again = orders::get(&world.handle, &order.row.id).await?;
        assert_eq!(again.row.state, "draft", "{route}");
        assert!(again.row.request.is_none());
        assert!(
            approval::inbox(&world.handle, world.manager.actor())
                .await?
                .is_empty()
        );
    }
    Ok(())
}

/// A workspace whose orders were waiting before the upgrade takes it twice,
/// and its orders are released like any other. An older no never unlocks an
/// order that was sent again since.
#[tokio::test]
async fn an_order_waiting_through_two_upgrades_is_released_by_its_own_request_alone() -> Result<()>
{
    let world = ready().await?;
    let order = an_order(&world, "2", "KG", "25").await?;
    orders::submit(&world.buyer, at(&order)).await?;
    for _ in 0..2 {
        xlarge_platform::identity::migrate(&world.handle).await?;
        xlarge_module_purchase::migrate(&world.handle).await?;
        xlarge_module_purchase::extend(&world.handle).await?;
    }
    let waiting = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(waiting.row.state, "waiting");
    let step = step_of(&world.handle, &order.row.id).await?;
    let request = waiting.row.request.clone().expect("a request");
    let refuse = async || {
        approval::decide(
            &world.manager,
            &xlarge_module_purchase::approvals::definitions(),
            &step,
            "rejected",
        )
        .await
    };
    // Waiting on a newer request: the older one ends and leaves it be.
    let points_at = async |request: &str| {
        world
            .handle
            .conn()
            .query(
                "UPDATE type::record('purchase_order', $id) SET request = $request, version += 1",
            )
            .bind(("id", order.row.id.clone()))
            .bind(("request", request.to_owned()))
            .await?
            .check()?;
        Result::Ok(())
    };
    points_at("a-newer-one").await?;
    refuse().await?;
    let kept = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(kept.row.state, "waiting");
    // The ended request opens nothing twice.
    points_at(&request).await?;
    assert!(refuse().await.is_err());
    // An order left waiting on a request that is gone can still be taken back.
    let back = orders::get(&world.handle, &order.row.id).await?;
    let draft = orders::withdraw(&world.buyer, at(&back)).await?;
    assert_eq!(draft.row.state, "draft");
    Ok(())
}
