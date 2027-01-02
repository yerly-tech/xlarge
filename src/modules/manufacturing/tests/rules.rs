//! Bills of materials and manufacturing orders (spec 092): every rule with a
//! test that tries to break it. Eight completions at once over two servers
//! are `just rehearse manufacturing`.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_manufacturing::making;
use xlarge_module_manufacturing::model::{
    At, BillRow, Byproduct, Completing, MergeWith, OrderRow, SplitAt,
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
    db: Db,
    handle: Handle,
    owner: Ctx,
    bill: BillRow,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

async fn person(db: &Db, tenant: &str, email: &str, role: Role) -> Result<Ctx> {
    let handle = db.tenant(&TenantId::parse(tenant)?).await?;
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
    let grant = identity::sign_in(&handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), tenant, &grant.token).await
}

async fn workspace(db: &Db, key: &str, currency: &str) -> Result<Handle> {
    let handle = before_shelves(db, key, currency).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    Ok(handle)
}
async fn before_shelves(db: &Db, key: &str, currency: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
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
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_accounting::posting::seed(&handle).await?;
    xlarge_module_manufacturing::migrate(&handle).await?;
    Ok(handle)
}

async fn product(handle: &Handle, sku: &str, unit: &str, batches: bool) -> Result<()> {
    xlarge_module_products::actions::create(
        handle,
        serde_json::from_value(json!({ "sku": sku, "name": format!("{sku} goods"), "unit": unit }))
            .expect("a product"),
    )
    .await?;
    if batches {
        xlarge_module_stock::actions::keep_in_batches(
            handle,
            xlarge_module_stock::model::KeepingInBatches {
                sku: sku.into(),
                batches: true,
            },
        )
        .await?;
    }
    Ok(())
}

async fn receive(
    world_handle: &Handle,
    by: &str,
    sku: &str,
    lot: Option<&str>,
    expires: Option<&str>,
    qty: &str,
    value: &str,
) -> Result<()> {
    xlarge_module_stock::published::receive(
        world_handle,
        by,
        xlarge_module_stock::published::Receiving {
            sku: sku.into(),
            lot: lot.map(str::to_string),
            produced_on: None,
            expires_on: expires.map(str::to_string),
            to: "STOCK".into(),
            qty: d(qty),
            unit: None,
            value: d(value),
            reference: "R-1".into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await
}

/// A bill making 10 of KIT from 2 kg of A and 1 of B a run, through 30
/// minutes at a work centre at 120.00 an hour; A in two batches, B loose.
async fn ready() -> Result<World> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<World> {
    stocked(currency, false).await
}

async fn stocked(currency: &str, exact: bool) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", currency).await?;
    let owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    product(&handle, "KIT", "PCS", true).await?;
    product(&handle, "A", "KG", true).await?;
    product(&handle, "B", "PCS", false).await?;
    let by = owner.principal().user.clone();
    if exact {
        receive(
            &handle,
            &by,
            "A",
            Some("B-LATE"),
            Some("2027-06-30"),
            "2",
            "20",
        )
        .await?;
        receive(&handle, &by, "B", None, None, "1", "4").await?;
    } else {
        // A: 10 kg at 10.00 in B-LATE, 10 kg at 10.00 in B-SOON; B: 5 at 4.00.
        receive(
            &handle,
            &by,
            "A",
            Some("B-LATE"),
            Some("2027-06-30"),
            "10",
            "100",
        )
        .await?;
        receive(
            &handle,
            &by,
            "A",
            Some("B-SOON"),
            Some("2026-12-31"),
            "10",
            "100",
        )
        .await?;
        receive(&handle, &by, "B", None, None, "5", "20").await?;
    }
    making::add_centre(
        &handle,
        serde_json::from_value(json!({ "code": "fill", "name": "Filling", "rate": "120" }))
            .expect("a centre"),
    )
    .await?;
    let bill = making::add_bill(
        &handle,
        serde_json::from_value(json!({ "product": "KIT", "name": "Kit", "yields": "10" }))
            .expect("a bill"),
    )
    .await?;
    let bill = making::add_part(
        &handle,
        serde_json::from_value(
            json!({ "id": bill.id, "version": bill.version, "product": "A", "qty": "2" }),
        )
        .expect("a part"),
    )
    .await?;
    let bill = making::add_part(
        &handle,
        serde_json::from_value(
            json!({ "id": bill.row.id, "version": bill.row.version, "product": "B", "qty": "1" }),
        )
        .expect("a part"),
    )
    .await?;
    let bill = making::add_step(
        &handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version, "name": "Fill", "centre": "FILL", "minutes": "30"
        }))
        .expect("a step"),
    )
    .await?;
    Ok(World {
        db,
        handle,
        owner,
        bill: bill.row,
    })
}

async fn an_order(world: &World, qty: &str) -> Result<OrderRow> {
    making::make(
        &world.owner,
        serde_json::from_value(json!({ "bill": world.bill.id, "qty": qty })).expect("an order"),
    )
    .await
}

fn at(order: &OrderRow) -> At {
    At {
        id: order.id.clone(),
        version: order.version,
    }
}

async fn started(world: &World, qty: &str) -> Result<OrderRow> {
    let order = an_order(world, qty).await?;
    let order = making::confirm(&world.owner, at(&order)).await?;
    making::step(&world.owner, at(&order), &["confirmed"], "in_progress").await
}

fn completing(order: &OrderRow, picks: Option<&str>, scrap: &str) -> Completing {
    Completing {
        id: order.id.clone(),
        version: order.version,
        picks: picks.map(str::to_string),
        scrap: Some(d(scrap)),
        ..Default::default()
    }
}

async fn on_the_shelf(handle: &Handle, sku: &str) -> Result<Decimal> {
    Ok(xlarge_module_stock::actions::cost(handle, sku)
        .await?
        .on_hand_qty)
}

/// Stock's worth and the books' 153, after the posting run.
async fn worth_and_153(world: &World) -> Result<(Decimal, Decimal)> {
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
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK'")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut account = Decimal::ZERO;
    for id in ids {
        for line in xlarge_module_accounting::ledger::entry(&world.handle, &id)
            .await?
            .lines
        {
            if line.account == "153" {
                account += line.debit - line.credit;
            }
        }
    }
    // What the workspace holds now, at the moving average: the sum over its
    // products. (Stock's worth on a day picks each product's last line of
    // that day by its moment, and on a test clock that stands still every
    // line has the same one.)
    let mut worth = Decimal::ZERO;
    for sku in ["A", "B", "KIT"] {
        worth += xlarge_module_stock::actions::cost(&world.handle, sku)
            .await?
            .on_hand_value;
    }
    Ok((worth, account))
}

#[tokio::test]
async fn a_new_bill_is_active_yields_one_unless_said_and_takes_this_workspace_s_parts() -> Result<()>
{
    // invariant 297
    // invariant 316
    // invariant 299
    // invariant 300
    let world = ready().await?;
    assert!(world.bill.active);
    assert_eq!(world.bill.version, 4, "written, then three lines added");
    let one = making::add_bill(
        &world.handle,
        serde_json::from_value(json!({ "product": "B", "name": "Loose" })).expect("a bill"),
    )
    .await?;
    assert_eq!((one.yields, one.version, one.active), (d("1"), 1, true));
    let refused = making::add_part(
        &world.handle,
        serde_json::from_value(
            json!({ "id": one.id, "version": one.version, "product": "NOTHING", "qty": "1" }),
        )
        .expect("a part"),
    )
    .await
    .expect_err("no such product");
    assert_eq!(code(&refused), "manufacturing.no_such_product");
    let refused = making::add_step(
        &world.handle,
        serde_json::from_value(json!({ "id": one.id, "version": one.version, "name": "X", "centre": "NONE", "minutes": "1" }))
            .expect("a step"),
    )
    .await
    .expect_err("no such centre");
    assert_eq!(code(&refused), "manufacturing.no_such_centre");
    // Past the code: a component or a centre this workspace has not got.
    for statement in [
        "UPDATE type::record('mfg_bill', $id) SET parts += { product: product:nothing, sku: 'X', name: 'X', qty: 1dec }, version = version + 1",
        "UPDATE type::record('mfg_bill', $id) SET steps += { name: 'X', centre: mfg_centre:nothing, minutes: 1dec }, version = version + 1",
    ] {
        let written = world
            .handle
            .conn()
            .query(statement)
            .bind(("id", one.id.clone()))
            .await
            .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
        assert!(written.is_err(), "{statement}: {written:?}");
    }
    // Nor of itself.
    let refused = making::add_part(
        &world.handle,
        serde_json::from_value(
            json!({ "id": one.id, "version": one.version, "product": "B", "qty": "1" }),
        )
        .expect("a part"),
    )
    .await
    .expect_err("itself");
    assert_eq!(code(&refused), "manufacturing.made_of_itself");
    Ok(())
}

#[tokio::test]
async fn a_new_work_centre_has_no_daily_limit_until_one_is_set() -> Result<()> {
    // invariant 313
    let world = ready().await?;
    let centres = making::centres(&world.handle, Page::default()).await?;
    assert_eq!(centres.rows[0].minutes_a_day, None);
    let refused = making::add_centre(
        &world.handle,
        serde_json::from_value(json!({ "code": "FILL", "name": "Again", "rate": "1" }))
            .expect("a centre"),
    )
    .await
    .expect_err("taken");
    assert_eq!(code(&refused), "manufacturing.centre_taken");
    Ok(())
}

#[tokio::test]
async fn a_new_order_is_a_draft_of_its_bill_s_product_and_moves_one_step_at_a_time() -> Result<()> {
    // invariant 308
    // invariant 315
    // invariant 304
    // invariant 306
    // invariant 307
    let world = ready().await?;
    let order = an_order(&world, "20").await?;
    assert_eq!((order.state.as_str(), order.sku.as_str()), ("draft", "KIT"));
    assert_eq!(order.code, "URT-2026-0001");
    // Out of turn: starting a draft, completing a confirmed one.
    let refused = making::step(&world.owner, at(&order), &["confirmed"], "in_progress")
        .await
        .expect_err("a draft does not start");
    assert_eq!(code(&refused), "manufacturing.not_now");
    let confirmed = making::confirm(&world.owner, at(&order)).await?;
    let refused = making::complete(&world.owner, completing(&confirmed, None, "0"))
        .await
        .expect_err("not started");
    assert_eq!(code(&refused), "manufacturing.not_now");
    let refused = making::confirm(&world.owner, at(&confirmed))
        .await
        .expect_err("twice");
    assert_eq!(code(&refused), "manufacturing.not_now");
    // Nor past the code.
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('mfg_order', $id) SET state = 'done', version = version + 1")
        .bind(("id", order.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(written.is_err(), "confirmed to done: {written:?}");
    let cancelled = making::step(
        &world.owner,
        at(&confirmed),
        &["draft", "confirmed", "in_progress"],
        "cancelled",
    )
    .await?;
    assert_eq!(cancelled.state, "cancelled");
    Ok(())
}

#[tokio::test]
async fn confirming_copies_the_bill_scaled_once_and_keeps_it() -> Result<()> {
    // invariant 281
    // invariant 292
    // invariant 293
    // invariant 294
    let world = ready().await?;
    let order = an_order(&world, "20").await?;
    let order = making::confirm(&world.owner, at(&order)).await?;
    let parts: Vec<(String, Decimal)> = order
        .copied_parts
        .iter()
        .map(|part| (part.sku.clone(), part.qty))
        .collect();
    assert_eq!(
        parts,
        vec![("A".to_string(), d("4")), ("B".to_string(), d("2"))]
    );
    assert_eq!(order.copied_steps.len(), 1);
    assert_eq!(order.copied_steps[0].minutes, d("60"));
    assert_eq!(order.copied_steps[0].centre_name, "Filling");
    assert_eq!(order.copied_steps[0].rate, d("120"));
    // The bill changed: the order's copy is as it was.
    let bill = making::bill_row(&world.handle, &world.bill.id).await?;
    making::add_part(
        &world.handle,
        serde_json::from_value(
            json!({ "id": bill.id, "version": bill.version, "product": "B", "qty": "9" }),
        )
        .expect("a part"),
    )
    .await?;
    let now = making::order_row(&world.handle, &order.id).await?;
    assert_eq!(now.copied_parts.len(), 2, "the copy kept");
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('mfg_order', $id) SET copied_parts = [], version = version + 1")
        .bind(("id", order.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(written.is_err(), "the copy rewritten: {written:?}");
    Ok(())
}

#[tokio::test]
async fn a_component_past_its_removal_day_is_unavailable_for_production() -> Result<()> {
    let world = ready().await?;
    let component = xlarge_module_products::published::by_sku(&world.handle, "A")
        .await?
        .expect("component A");
    xlarge_module_stock::levels::set_item(
        &world.handle,
        serde_json::from_value(json!({ "id": component.id, "removalDays": 90 }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    let draft = an_order(&world, "100").await?;
    let stock = making::availability(&world.owner, &draft.id).await?;
    let part = stock.items.iter().find(|part| part.sku == "A").expect("A");
    assert_eq!(part.on_hand, d("10"));
    assert!(part.short);

    let order = started(&world, "20").await?;
    let shown = making::order(&world.owner, &order.id).await?;
    assert!(shown.parts[0].batches.starts_with("B-LATE"));
    assert!(!shown.parts[0].batches.contains("B-SOON"));
    let refused = making::complete(&world.owner, completing(&order, Some("A=B-SOON"), "0"))
        .await
        .expect_err("the batch left the list");
    assert_eq!(code(&refused), "stock.batch_past_removal");
    making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    Ok(())
}

#[tokio::test]
async fn completing_uses_the_components_and_makes_the_goods_at_what_they_cost() -> Result<()> {
    // invariant 277
    // invariant 280
    // invariant 282
    // invariant 283
    // invariant 291
    // invariant 305
    // invariant 318
    // invariant 415
    let world = ready().await?;
    let (worth_before, books_before) = worth_and_153(&world).await?;
    let order = started(&world, "20").await?;
    // A component kept by batch needs its batch.
    let refused = making::complete(&world.owner, completing(&order, None, "1"))
        .await
        .expect_err("which batch");
    assert_eq!(code(&refused), "manufacturing.pick_a_batch");
    // The batches offered, the earliest to expire first.
    let shown = making::order(&world.owner, &order.id).await?;
    assert!(
        shown.parts[0].batches.starts_with("B-SOON"),
        "{}",
        shown.parts[0].batches
    );
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "1")).await?;
    assert_eq!(done.row.state, "done");
    assert!(done.row.done_at.is_some());
    assert_eq!(
        done.row.produced,
        Some(d("19")),
        "the order's less its scrap"
    );
    assert_eq!(done.row.scrap, Some(d("1")));
    assert_eq!(
        done.row.lot.as_deref(),
        Some("URT-2026-0001"),
        "the batch it made"
    );
    // A and B fewer by what was copied; A out of the batch picked.
    assert_eq!(on_the_shelf(&world.handle, "A").await?, d("16"));
    assert_eq!(on_the_shelf(&world.handle, "B").await?, d("3"));
    let late = xlarge_module_stock::published::batches_on(
        &world.handle,
        "A",
        "STOCK",
        &world.owner.today().to_string(),
    )
    .await?;
    assert!(
        late.iter()
            .any(|batch| batch.code == "B-LATE" && batch.qty == d("6")),
        "{late:?}"
    );
    // 4 kg at 10.00 and 2 at 4.00 is 48.00, and the hour at 120.00: the 19
    // carry 168.00, the scrap nothing more, and the average moves by exactly
    // that.
    assert_eq!(done.row.materials, Some(d("48.00")));
    assert_eq!(done.row.conversion, Some(d("120.00")));
    let kit = xlarge_module_stock::actions::cost(&world.handle, "KIT").await?;
    assert_eq!((kit.on_hand_qty, kit.on_hand_value), (d("19"), d("168.00")));
    // The books: 153 moved by the operations' 120.00 against 373, as stock's
    // worth did; the components' cost left and came back inside stock.
    let (worth_after, books_after) = worth_and_153(&world).await?;
    assert_eq!(worth_after - worth_before, d("120.00"));
    assert_eq!(books_after - books_before, worth_after - worth_before);
    // A second time is refused.
    let refused = making::complete(
        &world.owner,
        Completing {
            id: order.id.clone(),
            version: done.row.version,
            picks: Some("A=B-LATE".into()),
            ..Default::default()
        },
    )
    .await
    .expect_err("done");
    assert_eq!(code(&refused), "manufacturing.not_now");
    Ok(())
}

fn line(share: &str) -> Byproduct {
    Byproduct {
        sku: "OFF".into(),
        name: "Off".into(),
        qty: d("1"),
        share: d(share),
    }
}

#[test]
fn a_by_product_share_is_cut_down_to_the_cent_and_the_goods_keep_the_rest() {
    let (values, goods) = making::cost_shares(d("0.01"), &[line("50"), line("50")], 2);
    assert_eq!(values, vec![d("0.00"), d("0.00")]);
    assert_eq!(goods, d("0.01"));
    let (values, goods) = making::cost_shares(d("168.00"), &[line("33.33"), line("33.33")], 2);
    assert_eq!(values, vec![d("55.99"), d("55.99")]);
    assert_eq!(goods, d("56.02"));
    assert_eq!(values.iter().copied().sum::<Decimal>() + goods, d("168.00"));
    let (values, goods) = making::cost_shares(d("84.00"), &[], 2);
    assert!(values.is_empty());
    assert_eq!(goods, d("84.00"));
}

#[tokio::test]
async fn a_finished_order_puts_its_by_products_into_stock_at_their_share() -> Result<()> {
    let world = ready().await?;
    product(&world.handle, "OFFCUT", "KG", false).await?;
    product(&world.handle, "DUST", "KG", false).await?;
    let refused = making::add_byproduct(
        &world.handle,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version,
            "product": "OFFCUT", "qty": "1", "share": "33.333"
        }))
        .expect("a line"),
    )
    .await
    .expect_err("too fine");
    assert_eq!(code(&refused), "manufacturing.bad_share");
    let refused = making::add_byproduct(
        &world.handle,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version,
            "product": "KIT", "qty": "1", "share": "10"
        }))
        .expect("itself"),
    )
    .await
    .expect_err("itself");
    assert_eq!(code(&refused), "manufacturing.made_of_itself");
    let bill = making::add_byproduct(
        &world.handle,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version,
            "product": "OFFCUT", "qty": "1", "share": "60"
        }))
        .expect("a line"),
    )
    .await?;
    let refused = making::add_byproduct(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version,
            "product": "DUST", "qty": "1", "share": "50"
        }))
        .expect("too much"),
    )
    .await
    .expect_err("over 100");
    assert_eq!(code(&refused), "manufacturing.shares_over");
    let bill = making::remove_line(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version, "position": "1"
        }))
        .expect("gone"),
        "byproducts",
    )
    .await?;
    assert!(bill.row.byproducts.is_empty());
    let bill = making::add_byproduct(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version,
            "product": "OFFCUT", "qty": "1", "share": "25"
        }))
        .expect("offcut"),
    )
    .await?;
    let bill = making::add_byproduct(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version,
            "product": "DUST", "qty": "2", "share": "10"
        }))
        .expect("dust"),
    )
    .await?;
    assert_eq!(bill.numbered_byproducts.len(), 2);
    let order = started(&world, "10").await?;
    assert_eq!(
        order
            .copied_byproducts
            .iter()
            .map(|line| (line.sku.clone(), line.qty, line.share))
            .collect::<Vec<_>>(),
        vec![
            ("OFFCUT".to_string(), d("1"), d("25")),
            ("DUST".to_string(), d("2"), d("10")),
        ]
    );
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    // 2 kg of A at 10.00 and 1 of B at 4.00 is 24.00, and half an hour at
    // 120.00 is 60.00. 25% and 10% of 84.00 are 21.00 and 8.40; the 10 kits
    // keep 54.60.
    assert_eq!(done.row.materials, Some(d("24.00")));
    assert_eq!(done.row.conversion, Some(d("60.00")));
    let kit = xlarge_module_stock::actions::cost(&world.handle, "KIT").await?;
    let offcut = xlarge_module_stock::actions::cost(&world.handle, "OFFCUT").await?;
    let dust = xlarge_module_stock::actions::cost(&world.handle, "DUST").await?;
    assert_eq!((kit.on_hand_qty, kit.on_hand_value), (d("10"), d("54.60")));
    assert_eq!(
        (offcut.on_hand_qty, offcut.on_hand_value),
        (d("1"), d("21.00"))
    );
    assert_eq!((dust.on_hand_qty, dust.on_hand_value), (d("2"), d("8.40")));
    assert_eq!(
        kit.on_hand_value + offcut.on_hand_value + dust.on_hand_value,
        d("84.00")
    );
    let by = world.owner.principal().user.clone();
    for (sku, qty, value, lot) in [
        ("KIT", "10", "54.60", done.row.lot.clone()),
        ("OFFCUT", "1", "21.00", None),
        ("DUST", "2", "8.40", None),
    ] {
        xlarge_module_stock::published::put_back_what_was_made(
            &world.handle,
            &by,
            xlarge_module_stock::published::Producing {
                sku: sku.into(),
                lot,
                produced_on: None,
                expires_on: None,
                shelf: "STOCK".into(),
                qty: d(qty),
                value: d(value),
                reference: done.row.code.clone(),
            },
            "2026-10-13",
        )
        .await?;
        let back = xlarge_module_stock::actions::cost(&world.handle, sku).await?;
        assert_eq!(
            (back.on_hand_qty, back.on_hand_value),
            (d("0"), d("0.00")),
            "{sku} put back"
        );
    }
    Ok(())
}

#[test]
fn scrap_adds_its_percentage_to_the_quantity_copied() {
    assert_eq!(making::with_scrap(d("2"), d("10")), d("2.2"));
    assert_eq!(making::with_scrap(d("4"), d("0")), d("4"));
}

#[tokio::test]
async fn a_line_allows_for_scrap_and_an_operation_keeps_a_picture_or_a_pdf() -> Result<()> {
    let world = ready().await?;
    let refused = making::add_part(
        &world.handle,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version,
            "product": "B", "qty": "1", "scrapPct": "10.555"
        }))
        .expect("a part"),
    )
    .await
    .expect_err("too fine");
    assert_eq!(code(&refused), "manufacturing.bad_scrap_pct");
    let note = xlarge_platform::files::attach(
        world.owner.handle(),
        world.owner.files(),
        world.owner.tenant(),
        world.owner.actor(),
        xlarge_platform::files::NewAttachment {
            name: "seal.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.7\nseal".to_vec(),
            about: None,
            retention: xlarge_platform::files::Retention::Ordinary,
        },
    )
    .await?;
    let words = xlarge_platform::files::attach(
        world.owner.handle(),
        world.owner.files(),
        world.owner.tenant(),
        world.owner.actor(),
        xlarge_platform::files::NewAttachment {
            name: "notes.txt",
            content_type: "text/plain",
            bytes: b"notes".to_vec(),
            about: None,
            retention: xlarge_platform::files::Retention::Ordinary,
        },
    )
    .await?;
    let refused = making::add_step(
        &world.handle,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version,
            "name": "Seal", "centre": "FILL", "minutes": "5",
            "instruction": words.id
        }))
        .expect("a step"),
    )
    .await
    .expect_err("not a picture");
    assert_eq!(code(&refused), "manufacturing.instruction_file");
    let bill = making::add_part(
        &world.handle,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version,
            "product": "B", "qty": "1", "scrapPct": "10"
        }))
        .expect("a part"),
    )
    .await?;
    assert_eq!(bill.row.parts.last().expect("the line").scrap_pct, d("10"));
    let bill = making::add_step(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version,
            "name": "Seal", "centre": "FILL", "minutes": "5",
            "instruction": note.id
        }))
        .expect("a step"),
    )
    .await?;
    assert_eq!(
        bill.row
            .steps
            .last()
            .expect("the step")
            .instruction
            .as_deref(),
        Some(note.id.as_str())
    );
    let order = started(&world, "10").await?;
    let bee = order
        .copied_parts
        .iter()
        .find(|part| part.sku == "B" && part.scrap_pct == d("10"))
        .expect("B");
    assert_eq!(bee.qty, d("1.1"));
    let seal = order
        .copied_steps
        .iter()
        .find(|step| step.name == "Seal")
        .expect("seal");
    assert_eq!(seal.instruction.as_deref(), Some(note.id.as_str()));
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    // A is 2 kg at 10.00. B is the bill's 1 and this line's 1.1, at 4.00.
    assert_eq!(done.row.materials, Some(d("28.40")));
    assert_eq!(on_the_shelf(&world.handle, "B").await?, d("2.9"));
    Ok(())
}

#[tokio::test]
async fn a_batch_kept_component_is_used_from_a_named_batch_only() -> Result<()> {
    // invariant 1128
    let world = ready().await?;
    let order = started(&world, "10").await?;
    let refused = making::complete(&world.owner, completing(&order, Some("B=ANY"), "0"))
        .await
        .expect_err("A has no batch");
    assert_eq!(code(&refused), "manufacturing.pick_a_batch");
    assert_eq!(
        on_the_shelf(&world.handle, "A").await?,
        d("20"),
        "nothing moved"
    );
    Ok(())
}

#[tokio::test]
async fn a_component_short_refuses_the_completion_and_moves_nothing() -> Result<()> {
    let world = ready().await?;
    // 60 make 12 of A and 6 of B: B has 5.
    let order = started(&world, "60").await?;
    let refused = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0"))
        .await
        .expect_err("short");
    assert!(refused.code.starts_with("stock."), "{refused:?}");
    assert_eq!(
        on_the_shelf(&world.handle, "A").await?,
        d("20"),
        "A put back"
    );
    assert_eq!(on_the_shelf(&world.handle, "B").await?, d("5"));
    assert_eq!(on_the_shelf(&world.handle, "KIT").await?, d("0"));
    let now = making::order_row(&world.handle, &order.id).await?;
    assert_eq!(now.state, "in_progress", "back in progress");
    // A's average is what it was.
    let a = xlarge_module_stock::actions::cost(&world.handle, "A").await?;
    assert_eq!(a.on_hand_value, d("200.00"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_completions_at_once_leave_one() -> Result<()> {
    let world = ready().await?;
    let order = started(&world, "10").await?;
    let mut writers = Vec::new();
    for _ in 0..8 {
        let owner = world.owner.clone();
        let order = order.clone();
        writers.push(tokio::spawn(async move {
            making::complete(&owner, completing(&order, Some("A=B-LATE"), "0")).await
        }));
    }
    let mut done = 0;
    for writer in writers {
        match writer.await.expect("a writer") {
            Ok(_) => done += 1,
            Err(err) => assert!(
                [
                    "manufacturing.stale",
                    "manufacturing.not_now",
                    "db.conflict",
                    "db.busy"
                ]
                .contains(&err.code.as_str()),
                "{err:?}"
            ),
        }
    }
    assert_eq!(done, 1);
    assert_eq!(on_the_shelf(&world.handle, "KIT").await?, d("10"));
    assert_eq!(on_the_shelf(&world.handle, "A").await?, d("18"));
    Ok(())
}

#[tokio::test]
async fn one_workspace_never_reaches_another_s_centres_bills_or_orders() -> Result<()> {
    // invariant 309
    // invariant 311
    let world = ready().await?;
    let order = an_order(&world, "10").await?;
    let other = workspace(&world.db, "beta", "TRY").await?;
    let theirs = person(&world.db, "beta", "owner@beta.example", Role::Owner).await?;
    assert!(
        making::centres(&other, Page::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        making::bills(&other, Page::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        making::orders(&other, Page::default(), Default::default())
            .await?
            .rows
            .is_empty()
    );
    let refused = making::confirm(&theirs, at(&order))
        .await
        .expect_err("not theirs");
    assert_eq!(code(&refused), "manufacturing.no_such_order");
    let refused = making::bill_row(&other, &world.bill.id)
        .await
        .expect_err("not theirs");
    assert_eq!(code(&refused), "manufacturing.no_such_bill");
    Ok(())
}

#[tokio::test]
async fn a_component_or_an_operation_is_taken_off_a_bill_by_its_line() -> Result<()> {
    let world = ready().await?;
    let gone = |position: i64, version: i64| {
        serde_json::from_value::<xlarge_module_manufacturing::model::LineGone>(json!({
            "id": world.bill.id, "version": version, "position": position.to_string()
        }))
        .expect("a line")
    };
    let bill = making::remove_line(&world.handle, gone(1, world.bill.version), "parts").await?;
    let parts: Vec<&str> = bill
        .row
        .parts
        .iter()
        .map(|part| part.sku.as_str())
        .collect();
    assert_eq!(parts, ["B"], "the first line went");
    assert_eq!(bill.row.steps.len(), 1, "the operations are as they were");
    let bill = making::remove_line(&world.handle, gone(1, bill.row.version), "steps").await?;
    assert!(bill.row.steps.is_empty());
    let refused = making::remove_line(&world.handle, gone(5, bill.row.version), "parts")
        .await
        .expect_err("no such line");
    assert_eq!(code(&refused), "manufacturing.no_such_line");
    Ok(())
}

fn on_step(
    order: &OrderRow,
    position: i64,
    minutes: Option<&str>,
) -> xlarge_module_manufacturing::model::OnStep {
    serde_json::from_value(json!({
        "id": order.id, "version": order.version, "position": position.to_string(), "minutes": minutes
    }))
    .expect("a step")
}

/// The fixture's bill with a second operation of 20 minutes at the same
/// centre: 30 and 20 planned a run of 10.
async fn two_steps(world: &World) -> Result<()> {
    let bill = making::bill_row(&world.handle, &world.bill.id).await?;
    making::add_step(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.id, "version": bill.version, "name": "Seal", "centre": "FILL", "minutes": "20"
        }))
        .expect("a step"),
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn operations_recorded_one_by_one_cost_the_minutes_they_took() -> Result<()> {
    // invariant 301
    // invariant 302
    let world = ready().await?;
    two_steps(&world).await?;
    let order = an_order(&world, "10").await?;
    let order = making::confirm(&world.owner, at(&order)).await?;
    // Done before it was started: refused.
    let refused = making::on_step(&world.owner, on_step(&order, 1, Some("40")), "done")
        .await
        .expect_err("not started");
    assert_eq!(
        code(&refused),
        "manufacturing.not_now",
        "the order is not in progress yet"
    );
    // Starting the first starts the order.
    let shown = making::on_step(&world.owner, on_step(&order, 1, None), "started").await?;
    assert_eq!(shown.row.state, "in_progress");
    let refused = making::on_step(&world.owner, on_step(&shown.row, 2, Some("25")), "done")
        .await
        .expect_err("the second was not started");
    assert_eq!(code(&refused), "manufacturing.operation_not_now");
    // Completing with one started and not done is refused.
    let refused = making::complete(&world.owner, completing(&shown.row, Some("A=B-LATE"), "0"))
        .await
        .expect_err("an operation open");
    assert_eq!(code(&refused), "manufacturing.operation_open");
    let refused = making::on_step(&world.owner, on_step(&shown.row, 1, None), "done")
        .await
        .expect_err("no minutes");
    assert_eq!(code(&refused), "manufacturing.minutes_needed");
    let one = making::on_step(&world.owner, on_step(&shown.row, 1, Some("40")), "done").await?;
    let two = making::on_step(&world.owner, on_step(&one.row, 2, None), "started").await?;
    let two = making::on_step(&world.owner, on_step(&two.row, 2, Some("25")), "done").await?;
    // 40 and 25 where 30 and 20 were planned: 65 minutes at 120.00 an hour.
    assert_eq!(two.operations_cost, d("130.00"));
    let done = making::complete(&world.owner, completing(&two.row, Some("A=B-LATE"), "0")).await?;
    assert_eq!(done.row.conversion, Some(d("130.00")));
    assert_eq!(
        done.row.copied_steps[0].by.as_deref(),
        Some("owner@example.com")
    );
    Ok(())
}

#[tokio::test]
async fn an_operation_skipped_costs_nothing() -> Result<()> {
    let world = ready().await?;
    two_steps(&world).await?;
    let order = started(&world, "10").await?;
    let skipped = making::on_step(&world.owner, on_step(&order, 2, None), "skipped").await?;
    // Only the first, at its planned 30 minutes: 60.00.
    assert_eq!(skipped.operations_cost, d("60.00"));
    let refused = making::on_step(&world.owner, on_step(&skipped.row, 2, None), "started")
        .await
        .expect_err("skipped");
    assert_eq!(code(&refused), "manufacturing.operation_not_now");
    let done = making::complete(
        &world.owner,
        completing(&skipped.row, Some("A=B-LATE"), "0"),
    )
    .await?;
    assert_eq!(done.row.conversion, Some(d("60.00")));
    Ok(())
}

#[tokio::test]
async fn a_centre_s_load_is_its_open_orders_minutes_on_each_day() -> Result<()> {
    // invariant 284
    let world = ready().await?;
    let centre = making::centres(&world.handle, Page::default())
        .await?
        .rows
        .remove(0);
    making::update_centre(
        &world.handle,
        serde_json::from_value(
            json!({ "id": centre.id, "version": centre.version, "minutesADay": "480" }),
        )
        .expect("a change"),
    )
    .await?;
    // Two orders of 100 on one day: 300 minutes each at 30 a run of 10.
    for _ in 0..2 {
        let order = making::make(
            &world.owner,
            serde_json::from_value(
                json!({ "bill": world.bill.id, "qty": "100", "plannedOn": "2026-10-15" }),
            )
            .expect("an order"),
        )
        .await?;
        making::confirm(&world.owner, at(&order)).await?;
    }
    // A draft counts nothing.
    making::make(
        &world.owner,
        serde_json::from_value(
            json!({ "bill": world.bill.id, "qty": "100", "plannedOn": "2026-10-15" }),
        )
        .expect("an order"),
    )
    .await?;
    let load = making::load(&world.owner).await?;
    assert_eq!(load.len(), 1, "{load:?}");
    assert_eq!(
        (load[0].minutes, load[0].capacity, load[0].over),
        (d("600"), Some(480), true)
    );
    Ok(())
}

#[tokio::test]
async fn a_batch_s_tree_is_read_both_ways_from_the_moves_under_its_orders() -> Result<()> {
    // invariant 261
    // invariant 262
    // invariant 263
    // invariant 276
    let world = ready().await?;
    // A third product kept by batch, made here from A: its batch then goes
    // into KIT beside A's own.
    product(&world.handle, "MID", "PCS", true).await?;
    let mid = making::add_bill(
        &world.handle,
        serde_json::from_value(json!({ "product": "MID", "name": "Middle" })).expect("a bill"),
    )
    .await?;
    making::add_part(
        &world.handle,
        serde_json::from_value(
            json!({ "id": mid.id, "version": mid.version, "product": "A", "qty": "1" }),
        )
        .expect("a part"),
    )
    .await?;
    let mid_order = making::make(
        &world.owner,
        serde_json::from_value(json!({ "bill": mid.id, "qty": "2" })).expect("an order"),
    )
    .await?;
    let mid_order = making::confirm(&world.owner, at(&mid_order)).await?;
    let mid_order =
        making::step(&world.owner, at(&mid_order), &["confirmed"], "in_progress").await?;
    let mid_done = making::complete(
        &world.owner,
        Completing {
            lot: Some("MID-1".into()),
            ..completing(&mid_order, Some("A=B-SOON"), "0")
        },
    )
    .await?;
    assert_eq!(mid_done.row.lot.as_deref(), Some("MID-1"));
    // KIT from A (B-LATE), B, and MID-1.
    let bill = making::bill_row(&world.handle, &world.bill.id).await?;
    making::add_part(
        &world.handle,
        serde_json::from_value(
            json!({ "id": bill.id, "version": bill.version, "product": "MID", "qty": "1" }),
        )
        .expect("a part"),
    )
    .await?;
    let kit = started(&world, "10").await?;
    let kit_done = making::complete(
        &world.owner,
        completing(&kit, Some("A=B-LATE, MID=MID-1"), "0"),
    )
    .await?;
    let made = xlarge_module_stock::published::LotRef {
        sku: "KIT".into(),
        code: kit_done.row.lot.clone().expect("a batch"),
    };
    // Made from: A's B-LATE and MID-1 at the first level, A's B-SOON under MID-1.
    let (down, cut) = making::made_from(&world.handle, &made).await?;
    let seen: Vec<(usize, String, String)> = down
        .iter()
        .map(|line| (line.level, line.sku.clone(), line.lot.clone()))
        .collect();
    assert!(!cut);
    assert!(seen.contains(&(1, "A".into(), "B-LATE".into())), "{seen:?}");
    assert!(
        seen.contains(&(1, "MID".into(), "MID-1".into())),
        "{seen:?}"
    );
    assert!(seen.contains(&(2, "A".into(), "B-SOON".into())), "{seen:?}");
    // Went into: B-SOON went into MID-1, which went into the KIT batch.
    let soon = xlarge_module_stock::published::LotRef {
        sku: "A".into(),
        code: "B-SOON".into(),
    };
    let (up, _) = making::went_into(&world.handle, &soon).await?;
    let seen: Vec<(usize, String)> = up
        .iter()
        .map(|line| (line.level, line.lot.clone()))
        .collect();
    assert!(seen.contains(&(1, "MID-1".into())), "{seen:?}");
    assert!(seen.contains(&(2, made.code.clone())), "{seen:?}");
    // The batch made says so in its own history.
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE note FROM stock_lot_event WHERE what = 'produced' AND lot.code = $code",
        )
        .bind(("code", made.code.clone()))
        .await
        .map_err(AppError::from)?;
    let notes: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    assert_eq!(notes, vec![Some(kit_done.row.code.clone())]);
    Ok(())
}

#[tokio::test]
async fn manufacturing_reads_a_hand_entered_hour_cost() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    let card = xlarge_module_employees::actions::create(
        &handle,
        "system",
        serde_json::from_value(serde_json::json!({"name": "Ayla"})).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::set_hour_cost(
        &handle,
        serde_json::from_value(
            json!({"employee": card.id, "kurus": 15050, "validFrom": "2026-01-01"}),
        )
        .expect("a rate"),
    )
    .await?;
    xlarge_module_employees::actions::set_hour_cost(
        &handle,
        serde_json::from_value(
            json!({"employee": card.id, "kurus": 18000, "validFrom": "2026-06-01"}),
        )
        .expect("a later rate"),
    )
    .await?;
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
    xlarge_platform::entitlement::grant(&db, "acme", "employees", None, None).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let read = xlarge_module_manufacturing::published::person_hour_cost;
    assert_eq!(read(&ctx, &card.id, "2026-03-01").await?, Some(15_050));
    assert_eq!(read(&ctx, &card.id, "2026-06-01").await?, Some(18_000));
    assert_eq!(read(&ctx, &card.id, "2025-12-31").await?, None);
    Ok(())
}

// ───────────────────────── the shop floor (spec 116) ─────────────────────────
//
// Runs one at a time a centre, their counts on their order, the state log
// append-only, OEE read to four places and the Pareto of down time and scrap.
// Eight starts at once over two servers are `just rehearse runs`.

use xlarge_module_manufacturing::floor;
use xlarge_module_manufacturing::model::{Starting, StateChange, Stopping};

struct Shop {
    db: Db,
    handle: Handle,
    owner: Ctx,
    centre: String,
    order: String,
}

/// The world's kit, made on a press of 480 minutes a day at 4 minutes a
/// unit: an order of 100, in progress.
async fn shop() -> Result<Shop> {
    let world = ready().await?;
    xlarge_module_manufacturing::seed(&world.handle).await?;
    let centre = making::add_centre(
        &world.handle,
        serde_json::from_value(
            json!({ "code": "press", "name": "Press", "rate": "60", "minutesADay": 480 }),
        )
        .expect("a centre"),
    )
    .await?;
    let bill = making::add_bill(
        &world.handle,
        serde_json::from_value(json!({ "product": "KIT", "name": "Pressed kit", "yields": "10" }))
            .expect("a bill"),
    )
    .await?;
    let bill = making::add_part(
        &world.handle,
        serde_json::from_value(
            json!({ "id": bill.id, "version": bill.version, "product": "B", "qty": "1" }),
        )
        .expect("a part"),
    )
    .await?;
    let bill = making::add_step(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version, "name": "Press", "centre": "PRESS", "minutes": "40"
        }))
        .expect("a step"),
    )
    .await?;
    let order = making::make(
        &world.owner,
        serde_json::from_value(json!({ "bill": bill.row.id, "qty": "100" })).expect("an order"),
    )
    .await?;
    let order = making::confirm(&world.owner, at(&order)).await?;
    let order = making::step(&world.owner, at(&order), &["confirmed"], "in_progress").await?;
    Ok(Shop {
        db: world.db,
        handle: world.handle,
        owner: world.owner,
        centre: centre.id,
        order: order.id,
    })
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

#[tokio::test]
async fn a_run_is_one_at_a_time_a_centre_and_its_counts_go_to_its_order() -> Result<()> {
    let shop = shop().await?;
    let floor = floor::start(
        &shop.owner,
        Starting {
            centre: shop.centre.clone(),
            order: shop.order.clone(),
        },
    )
    .await?;
    assert!(floor.open && floor.running, "{floor:?}");
    refused_with(
        floor::start(
            &shop.owner,
            Starting {
                centre: shop.centre.clone(),
                order: shop.order.clone(),
            },
        )
        .await,
        "manufacturing.run_open",
    );
    let down = floor::set_state(
        &shop.owner,
        StateChange {
            centre: shop.centre.clone(),
            state: "down".into(),
            reason: Some("breakdown".into()),
        },
    )
    .await?;
    assert_eq!(down.state, "down");
    assert_eq!(
        down.reason_now.as_deref(),
        Some("manufacturing.reason.breakdown")
    );
    refused_with(
        floor::set_state(
            &shop.owner,
            StateChange {
                centre: shop.centre.clone(),
                state: "down".into(),
                reason: None,
            },
        )
        .await,
        "manufacturing.reason_needed",
    );
    floor::set_state(
        &shop.owner,
        StateChange {
            centre: shop.centre.clone(),
            state: "running".into(),
            reason: None,
        },
    )
    .await?;
    let stopped = floor::stop(
        &shop.owner,
        Stopping {
            centre: shop.centre.clone(),
            good: d("95"),
            scrap: Vec::new(),
            scrap_qty: Some(d("5")),
            scrap_reason: Some("damaged".into()),
        },
    )
    .await?;
    assert!(!stopped.open);
    assert_eq!(stopped.state, "idle");
    assert_eq!(stopped.runs[0].good, Some(d("95")));
    assert_eq!(stopped.runs[0].scrap[0].qty, d("5"));
    refused_with(
        floor::stop(
            &shop.owner,
            Stopping {
                centre: shop.centre.clone(),
                good: d("1"),
                scrap: Vec::new(),
                scrap_qty: None,
                scrap_reason: None,
            },
        )
        .await,
        "manufacturing.no_open_run",
    );
    // The order's scrap is its runs' when completing names none.
    let order = making::order_row(&shop.handle, &shop.order).await?;
    assert_eq!((order.runs_good, order.runs_scrap), (d("95"), d("5")));
    let scrap = making::scrap_to_complete(&order, None);
    assert_eq!(scrap, d("5"));
    assert_eq!(making::scrap_to_complete(&order, Some(d("2"))), d("2"));
    Ok(())
}

/// A centre's open run is work still on the order. Complete waits until
/// that run has stopped, and the order stays in progress meanwhile.
#[tokio::test]
async fn an_open_run_refuses_completion() -> Result<()> {
    let shop = shop().await?;
    floor::start(
        &shop.owner,
        Starting {
            centre: shop.centre.clone(),
            order: shop.order.clone(),
        },
    )
    .await?;
    let order = making::order_row(&shop.handle, &shop.order).await?;
    controls(
        ORDER,
        &screen_row(&shop.owner, ORDER, &order.id).await?,
        &[("complete", json!(false))],
    );
    let refused = making::complete(&shop.owner, completing(&order, None, "0"))
        .await
        .expect_err("a run is open");
    assert_eq!(refused.code.as_str(), "manufacturing.operation_open");
    let still = making::order_row(&shop.handle, &shop.order).await?;
    assert_eq!(still.state, "in_progress");
    assert_eq!(still.version, order.version);

    floor::stop(
        &shop.owner,
        Stopping {
            centre: shop.centre.clone(),
            good: d("10"),
            scrap: Vec::new(),
            scrap_qty: None,
            scrap_reason: None,
        },
    )
    .await?;
    controls(
        ORDER,
        &screen_row(&shop.owner, ORDER, &order.id).await?,
        &[("complete", json!(true))],
    );
    // The order takes 10 of B and the shelf holds 5.
    receive(
        &shop.handle,
        &shop.owner.principal().user,
        "B",
        None,
        None,
        "5",
        "20",
    )
    .await?;
    let order = making::order_row(&shop.handle, &shop.order).await?;
    let done = making::complete(&shop.owner, completing(&order, None, "0")).await?;
    assert_eq!(done.row.state, "done");
    Ok(())
}

#[tokio::test]
async fn the_state_log_refuses_an_update_and_a_delete() -> Result<()> {
    let shop = shop().await?;
    floor::set_state(
        &shop.owner,
        StateChange {
            centre: shop.centre.clone(),
            state: "idle".into(),
            reason: None,
        },
    )
    .await?;
    let changed = shop
        .handle
        .guarded("UPDATE mfg_state SET at = time::now();")
        .run()
        .await;
    assert!(changed.is_err(), "an update is refused");
    match shop.handle.guarded("DELETE mfg_state;").run().await {
        Err(err) => assert_eq!(err.code, "manufacturing.log_kept"),
        Ok(_) => panic!("a delete is refused"),
    }
    Ok(())
}

/// A day's states and a run written as they happened: running from 08:00 to
/// 14:40 in Istanbul (400 minutes) on Monday the 12th, with a breakdown of 30
/// minutes and a set-up of 10 on the Tuesday; 95 good and 5 damaged.
async fn a_day(shop: &Shop) -> Result<()> {
    shop.handle
        .guarded(
            "LET $centre = type::record('mfg_centre', $c);
             LET $by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE mfg_state SET centre = $centre, state = 'running', at = d'2026-10-12T05:00:00Z', by = $by;
             CREATE mfg_state SET centre = $centre, state = 'idle', at = d'2026-10-12T11:40:00Z', by = $by;
             CREATE mfg_state SET centre = $centre, state = 'down', reason = mfg_reason:breakdown, at = d'2026-10-13T05:00:00Z', by = $by;
             CREATE mfg_state SET centre = $centre, state = 'down', reason = mfg_reason:setup, at = d'2026-10-13T05:30:00Z', by = $by;
             CREATE mfg_state SET centre = $centre, state = 'idle', at = d'2026-10-13T05:40:00Z', by = $by;
             CREATE mfg_run SET of_order = type::record('mfg_order', $o), centre = $centre,
                 started_at = d'2026-10-12T05:00:00Z', stopped_at = d'2026-10-12T11:40:00Z',
                 good = 95dec, scrap = [{ reason: mfg_reason:damaged, qty: 5dec }], by = $by;
             CREATE mfg_run SET of_order = type::record('mfg_order', $o), centre = $centre,
                 started_at = d'2026-10-13T05:40:00Z', stopped_at = d'2026-10-13T06:00:00Z',
                 good = 0dec, scrap = [{ reason: mfg_reason:out_of_spec, qty: 2dec }], by = $by;",
        )
        .bind("c", &shop.centre)
        .bind("o", &shop.order)
        .run()
        .await
        .map(|_| ())
}

#[tokio::test]
async fn oee_is_availability_performance_and_quality_to_four_places() -> Result<()> {
    let shop = shop().await?;
    a_day(&shop).await?;
    let oee = floor::oee(
        &shop.owner,
        Some("2026-10-12".into()),
        Some("2026-10-12".into()),
    )
    .await?;
    let press = oee
        .rows
        .iter()
        .find(|row| row.code == "PRESS")
        .expect("the press");
    assert_eq!((press.planned, press.running), (480, 400));
    assert_eq!(press.availability, d("0.8333"));
    assert_eq!(press.performance, d("1.0000"));
    assert_eq!(press.quality, d("0.9500"));
    assert_eq!(press.oee, d("79.17"));
    refused_with(
        floor::oee(
            &shop.owner,
            Some("2026-10-12".into()),
            Some("2026-10-01".into()),
        )
        .await,
        "manufacturing.bad_period",
    );
    Ok(())
}

#[tokio::test]
async fn the_pareto_names_the_reason_that_cost_the_most_first() -> Result<()> {
    let shop = shop().await?;
    a_day(&shop).await?;
    let week = floor::pareto(
        &shop.owner,
        Some("2026-10-12".into()),
        Some("2026-10-13".into()),
    )
    .await?;
    assert_eq!(week.downtime[0].reason, "breakdown");
    assert_eq!(week.downtime[0].amount, d("30"));
    assert_eq!(week.downtime[1].reason, "setup");
    assert_eq!(week.downtime[1].share, d("100.0"));
    assert_eq!(week.scrap[0].reason, "damaged");
    assert_eq!(week.scrap[0].amount, d("5"));
    assert_eq!(week.scrap[1].reason, "out_of_spec");
    Ok(())
}

// invariant 767
#[tokio::test]
async fn equipment_kept_at_a_centre_keeps_its_link() -> Result<()> {
    let shop = shop().await?;
    let keeping = |equipment: &str| xlarge_module_manufacturing::model::Keeping {
        id: shop.centre.clone(),
        equipment: equipment.into(),
    };
    controls(
        FLOOR,
        &screen_row(&shop.owner, FLOOR, &shop.centre).await?,
        &[("keep", json!(false))],
    );
    // A workspace that keeps no equipment names none.
    refused_with(
        floor::keep_equipment(&shop.owner, keeping("PR-1"), true).await,
        "manufacturing.no_equipment",
    );
    for module in ["manufacturing", "equipment", "employees", "departments"] {
        xlarge_platform::entitlement::grant(&shop.db, "acme", module, None, None).await?;
    }
    xlarge_module_departments::migrate(&shop.handle).await?;
    xlarge_module_employees::migrate(&shop.handle).await?;
    xlarge_module_equipment::migrate(&shop.handle).await?;
    let press = xlarge_module_equipment::actions::create(
        &shop.handle,
        serde_json::from_value(json!({ "code": "PR-1", "name": "Hydraulic press" }))
            .expect("equipment"),
    )
    .await?;
    let grant =
        identity::sign_in(&shop.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&shop.db, &Store::in_memory(), "acme", &grant.token).await?;
    controls(
        FLOOR,
        &screen_row(&owner, FLOOR, &shop.centre).await?,
        &[("keep", json!(true))],
    );
    floor::wire_equipment();
    let mut others = Vec::new();
    for n in 2..=6 {
        others.push(
            xlarge_module_equipment::actions::create(
                &shop.handle,
                serde_json::from_value(
                    json!({"code":format!("PR-{n}"),"name":format!("Hydraulic {n}")}),
                )
                .expect("valid input"),
            )
            .await?
            .id,
        );
    }
    shop.handle
        .guarded("UPDATE type::record('equipment', $id) SET archived = true, version += 1;")
        .bind("id", press.id.clone())
        .run()
        .await?;
    others.sort();
    assert!(
        picked_ids(&owner, FLOOR, "keep_code", &shop.centre, "hydra")
            .await?
            .contains(&press.id)
    );
    let floor = floor::keep_equipment(&owner, keeping("pr-1"), true).await?;
    assert_eq!(floor.equipment.len(), 1);
    assert_eq!(
        picked_ids(&owner, FLOOR, "keep_code", &shop.centre, "hydra").await?,
        others
    );
    assert_eq!(floor.equipment[0].id, press.id);
    let archived = xlarge_platform::i18n::say_from(
        xlarge_module_equipment::dictionary,
        owner.language(),
        "equipment.archived.true",
        &[],
    );
    assert_eq!(
        floor.equipment[0].name,
        format!("Hydraulic press ({archived})")
    );
    refused_with(
        floor::keep_equipment(&owner, keeping("PR-1"), true).await,
        "manufacturing.kept_already",
    );
    // The centre changed otherwise keeps the link.
    let centre = making::centre(&shop.handle, &shop.centre).await?;
    making::update_centre(
        &shop.handle,
        serde_json::from_value(
            json!({ "id": centre.id, "version": centre.version, "name": "Press 1" }),
        )
        .expect("a change"),
    )
    .await?;
    let floor = floor::floor(&owner, &shop.centre).await?;
    assert_eq!(floor.equipment.len(), 1);
    let floor = floor::keep_equipment(&owner, keeping("PR-1"), false).await?;
    assert!(floor.equipment.is_empty());
    Ok(())
}

// ───────────────────────────── planning (spec 117) ─────────────────────────────

/// The world, with purchase kept and granted, and a session that knows it.
async fn planning() -> Result<(World, Ctx)> {
    let world = ready().await?;
    xlarge_module_purchase::migrate(&world.handle).await?;
    for module in ["purchase", "manufacturing", "stock"] {
        xlarge_platform::entitlement::grant(&world.db, "acme", module, None, None).await?;
    }
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((world, owner))
}

async fn reorder_at(handle: &Handle, sku: &str, point: &str) -> Result<()> {
    let found = xlarge_module_products::published::by_sku(handle, sku)
        .await?
        .expect("a product");
    xlarge_module_stock::levels::set_item(
        handle,
        serde_json::from_value(json!({ "id": found.id, "reorderPoint": point }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await
    .map(|_| ())
}

// invariant 288
// invariant 314
// invariant 310
#[tokio::test]
async fn a_bought_product_below_its_point_is_suggested_to_its_multiple_less_what_is_on_order()
-> Result<()> {
    use xlarge_module_manufacturing::model::PlanChange;
    use xlarge_module_manufacturing::planning;
    let (world, owner) = planning().await?;
    product(&world.handle, "GLOVE", "PCS", false).await?;
    receive(
        &world.handle,
        &owner.principal().user,
        "GLOVE",
        None,
        None,
        "3",
        "30",
    )
    .await?;
    reorder_at(&world.handle, "GLOVE", "10").await?;
    planning::set_plan(
        &owner,
        PlanChange {
            id: "GLOVE".into(),
            version: None,
            safety: Some(d("5")),
            multiple: Some(d("6")),
            source: Some("buy".into()),
        },
    )
    .await?;
    let glove = |all: Vec<xlarge_module_manufacturing::model::Suggestion>| {
        all.into_iter().find(|one| one.plan.sku == "GLOVE")
    };
    let first = glove(planning::suggestions(&owner).await?).expect("suggested");
    assert_eq!((first.need, first.suggested), (d("12"), d("12")));
    // Six already asked for: six more.
    xlarge_module_purchase::published::raise_request(&owner, "GLOVE", d("6"), None, None).await?;
    let second = glove(planning::suggestions(&owner).await?).expect("suggested");
    assert_eq!((second.on_order, second.suggested), (d("6"), d("6")));
    // Turned into a request, it is on order and no longer suggested.
    let converted = planning::convert(&owner, "GLOVE").await?;
    assert_eq!(
        (converted.kind.as_str(), converted.qty),
        ("request", d("6"))
    );
    assert!(glove(planning::suggestions(&owner).await?).is_none());
    // At 12 on hand, above its point, nothing.
    product(&world.handle, "MASK", "PCS", false).await?;
    receive(
        &world.handle,
        &owner.principal().user,
        "MASK",
        None,
        None,
        "12",
        "12",
    )
    .await?;
    reorder_at(&world.handle, "MASK", "10").await?;
    assert!(
        planning::suggestions(&owner)
            .await?
            .iter()
            .all(|one| one.plan.sku != "MASK")
    );
    // Another workspace plans nothing of this one's.
    let other = workspace(&world.db, "globex", "TRY").await?;
    let _ = other;
    let stranger = person(&world.db, "globex", "sam@example.com", Role::Owner).await?;
    assert!(planning::suggestions(&stranger).await?.is_empty());
    assert!(planning::plans(&stranger).await?.is_empty());
    // A need of nothing is left out: point 3, on hand 3 is not below it.
    reorder_at(&world.handle, "MASK", "12").await?;
    assert!(
        planning::suggestions(&owner)
            .await?
            .iter()
            .all(|one| one.plan.sku != "MASK")
    );
    Ok(())
}

// invariant 298
#[tokio::test]
async fn a_made_product_s_suggestion_becomes_a_draft_order_by_its_bill() -> Result<()> {
    use xlarge_module_manufacturing::planning;
    let (world, owner) = planning().await?;
    reorder_at(&world.handle, "KIT", "10").await?;
    let kit = planning::suggestions(&owner)
        .await?
        .into_iter()
        .find(|one| one.plan.sku == "KIT")
        .expect("suggested");
    assert_eq!(kit.plan.source, "make");
    assert_eq!(kit.suggested, d("10"));
    let converted = planning::convert(&owner, &kit.plan.id).await?;
    assert_eq!(converted.kind, "order");
    let order = making::orders(
        &world.handle,
        Page::default(),
        xlarge_module_manufacturing::model::OrderFilter {
            state: Some("draft".into()),
        },
    )
    .await?;
    assert!(
        order
            .rows
            .iter()
            .any(|row| row.code == converted.code && row.qty == d("10"))
    );
    assert!(
        planning::suggestions(&owner)
            .await?
            .iter()
            .all(|one| one.plan.sku != "KIT")
    );
    match planning::convert(&owner, "KIT").await {
        Err(err) => assert_eq!(err.code, "manufacturing.nothing_suggested"),
        Ok(found) => panic!("converted twice: {found:?}"),
    }
    Ok(())
}

/// A min/max rule tops planning's proposal up so the shelves reach the maximum.
#[tokio::test]
async fn a_min_max_rule_tops_the_proposal_up_to_the_maximum() -> Result<()> {
    use xlarge_module_manufacturing::model::PlanChange;
    use xlarge_module_manufacturing::planning;
    use xlarge_module_stock::reorder::{self, NewRule};
    let (world, owner) = planning().await?;
    product(&world.handle, "GLOVE", "PCS", false).await?;
    receive(
        &world.handle,
        &owner.principal().user,
        "GLOVE",
        None,
        None,
        "3",
        "30",
    )
    .await?;
    reorder_at(&world.handle, "GLOVE", "10").await?;
    planning::set_plan(
        &owner,
        PlanChange {
            id: "GLOVE".into(),
            version: None,
            safety: Some(d("0")),
            multiple: Some(d("1")),
            source: Some("buy".into()),
        },
    )
    .await?;
    reorder::set_rule(
        &world.handle,
        NewRule {
            sku: "GLOVE".into(),
            min_qty: d("5"),
            max_qty: d("20"),
        },
    )
    .await?;
    let glove = planning::suggestions(&owner)
        .await?
        .into_iter()
        .find(|one| one.plan.sku == "GLOVE")
        .expect("suggested");
    // Need is 10 - 3 = 7. The maximum still wants 17, and that wins.
    assert_eq!(glove.need, d("7"));
    assert_eq!(glove.suggested, d("17"));
    Ok(())
}

/// A batch record against an order (spec 144): a draft procedure opens
/// nothing, a released one is copied once, the server judges the limits with
/// the ends inside, the recorder does not verify, a verified step is kept,
/// an open required step refuses the finish and says how many remain, and
/// neither the record nor a cancelled order's record is thrown away.
#[tokio::test]
async fn a_batch_record_against_an_order_keeps_its_steps() -> Result<()> {
    let offered = |source: &str, control: &str, data: serde_json::Value| {
        let screen = xlarge_catalog::SurfaceDef::parse(source).expect("screen");
        let path = screen
            .components
            .iter()
            .find(|c| c.id == control)
            .expect("control")
            .properties["when"]
            .as_str()
            .expect("when");
        data.pointer(path)
            .and_then(|v| v.as_bool())
            .expect("visibility")
    };
    let release = |row: &xlarge_module_manufacturing::model::Procedure| {
        offered(
            include_str!("../surfaces/procedure.toml"),
            "release",
            json!({"procedure":row}),
        )
    };
    let finish = |row: &xlarge_module_manufacturing::model::Batch| {
        offered(
            include_str!("../surfaces/batch.toml"),
            "finish",
            json!({"batch":row}),
        )
    };

    use xlarge_module_manufacturing::batch;
    use xlarge_module_manufacturing::model::{
        NewProcedureStep, OpenBatch, RecordedStep, VerifiedStep,
    };

    let world = ready().await?;
    let order = an_order(&world, "10").await?;
    let procedure = batch::add_procedure(
        &world.handle,
        serde_json::from_value(json!({ "code": "fill-rec", "name": "Filling record" }))
            .expect("a procedure"),
    )
    .await?;
    assert_eq!(procedure.row.code, "FILL-REC");
    assert!(!release(&procedure));
    assert!(procedure.draft);
    assert_eq!(procedure.row.version, 1);

    match batch::open(
        &world.owner,
        OpenBatch {
            order: order.code.clone(),
            procedure: "FILL-REC".into(),
        },
    )
    .await
    {
        Err(err) => assert_eq!(code(&err), "manufacturing.procedure_not_released"),
        Ok(_) => panic!("a draft procedure opened a record"),
    }

    let procedure = batch::add_step(
        &world.handle,
        NewProcedureStep {
            id: procedure.row.id.clone(),
            version: procedure.row.version,
            instruction: "Weigh the batch".into(),
            required: true,
            min_value: Some(d("6.5")),
            max_value: Some(d("7.5")),
        },
    )
    .await?;
    let procedure = batch::add_step(
        &world.handle,
        NewProcedureStep {
            id: procedure.row.id.clone(),
            version: procedure.row.version,
            instruction: "Seal the batch".into(),
            required: true,
            min_value: None,
            max_value: None,
        },
    )
    .await?;
    assert_eq!(procedure.steps.len(), 2);
    assert!(release(&procedure));
    assert_eq!(procedure.steps[0].number, 1);
    assert_eq!(procedure.steps[0].min_value, Some(d("6.5")));
    let procedure = batch::release(
        &world.handle,
        At {
            id: procedure.row.id.clone(),
            version: procedure.row.version,
        },
    )
    .await?;
    assert_eq!(procedure.row.state, "released");
    assert!(!release(&procedure));
    assert!(!procedure.draft);
    let released = procedure.row.version;
    match batch::add_step(
        &world.handle,
        NewProcedureStep {
            id: procedure.row.id.clone(),
            version: procedure.row.version,
            instruction: "Too late".into(),
            required: false,
            min_value: None,
            max_value: None,
        },
    )
    .await
    {
        Err(err) => assert_eq!(code(&err), "manufacturing.procedure_released"),
        Ok(_) => panic!("a released procedure took a step"),
    }

    let record = batch::open(
        &world.owner,
        OpenBatch {
            order: order.code.clone(),
            procedure: "fill-rec".into(),
        },
    )
    .await?;
    assert_eq!(record.row.order, order.id);
    assert_eq!(record.row.order_code, order.code);
    assert_eq!(record.row.procedure_code, "FILL-REC");
    assert_eq!(record.row.procedure_version, released);
    assert!(record.open);
    assert_eq!(record.steps[0].instruction, "Weigh the batch");
    assert_eq!(record.steps[1].instruction, "Seal the batch");
    assert!(record.steps[0].value.is_none());
    match batch::open(
        &world.owner,
        OpenBatch {
            order: order.code.clone(),
            procedure: "FILL-REC".into(),
        },
    )
    .await
    {
        Err(err) => assert_eq!(code(&err), "manufacturing.batch_open"),
        Ok(_) => panic!("a second open record"),
    }

    controls(
        BATCH,
        &screen_row(&world.owner, BATCH, &record.row.id).await?,
        &[("record", json!([1, 2])), ("verify", json!([]))],
    );
    let mut record = batch::record(
        &world.owner,
        RecordedStep {
            id: record.row.id.clone(),
            version: record.row.version,
            number: 1,
            value: d("6.5"),
        },
    )
    .await?;
    assert_eq!(record.steps[0].out_of_spec, Some(false));
    record = batch::record(
        &world.owner,
        RecordedStep {
            id: record.row.id.clone(),
            version: record.row.version,
            number: 1,
            value: d("7.5"),
        },
    )
    .await?;
    assert_eq!(record.steps[0].out_of_spec, Some(false));
    record = batch::record(
        &world.owner,
        RecordedStep {
            id: record.row.id.clone(),
            version: record.row.version,
            number: 1,
            value: d("6.0"),
        },
    )
    .await?;
    assert_eq!(record.steps[0].out_of_spec, Some(true));
    assert_eq!(
        record.steps[0].recorded_by.as_deref(),
        Some(world.owner.principal().user.as_str())
    );
    match batch::verify(
        &world.owner,
        VerifiedStep {
            id: record.row.id.clone(),
            version: record.row.version,
            number: 1,
        },
    )
    .await
    {
        Err(err) => assert_eq!(code(&err), "manufacturing.own_step"),
        Ok(_) => panic!("the recorder verified the step"),
    }
    let checker = person(&world.db, "acme", "checker@example.com", Role::Manager).await?;
    controls(
        BATCH,
        &screen_row(&world.owner, BATCH, &record.row.id).await?,
        &[("verify", json!([]))],
    );
    controls(
        BATCH,
        &screen_row(&checker, BATCH, &record.row.id).await?,
        &[("verify", json!([1]))],
    );
    record = batch::verify(
        &checker,
        VerifiedStep {
            id: record.row.id.clone(),
            version: record.row.version,
            number: 1,
        },
    )
    .await?;
    controls(
        BATCH,
        &screen_row(&checker, BATCH, &record.row.id).await?,
        &[("record", json!([2])), ("verify", json!([]))],
    );
    assert!(record.steps[0].verified);
    assert!(!finish(&record));
    match batch::record(
        &world.owner,
        RecordedStep {
            id: record.row.id.clone(),
            version: record.row.version,
            number: 1,
            value: d("7.0"),
        },
    )
    .await
    {
        Err(err) => assert_eq!(code(&err), "manufacturing.step_kept"),
        Ok(_) => panic!("a verified step was rewritten"),
    }
    match batch::finish(
        &world.owner,
        At {
            id: record.row.id.clone(),
            version: record.row.version,
        },
    )
    .await
    {
        Err(err) => {
            assert_eq!(code(&err), "manufacturing.steps_open");
            assert_eq!(err.params.get("left").map(String::as_str), Some("1"));
        }
        Ok(_) => panic!("finished with a required step open"),
    }
    record = batch::record(
        &world.owner,
        RecordedStep {
            id: record.row.id.clone(),
            version: record.row.version,
            number: 2,
            value: d("1"),
        },
    )
    .await?;
    assert_eq!(record.steps[1].out_of_spec, Some(false));
    assert!(finish(&record));
    record = batch::finish(
        &world.owner,
        At {
            id: record.row.id.clone(),
            version: record.row.version,
        },
    )
    .await?;
    assert_eq!(record.row.state, "done");
    assert!(!record.open);
    assert!(!finish(&record));
    match world
        .handle
        .guarded("DELETE type::record('mfg_batch', $id);")
        .bind("id", &record.row.id)
        .run()
        .await
    {
        Err(err) => assert_eq!(code(&err), "manufacturing.batch_kept"),
        Ok(_) => panic!("a batch record was deleted"),
    }

    let cancelled = an_order(&world, "5").await?;
    let cancelled = making::step(&world.owner, at(&cancelled), &["draft"], "cancelled").await?;
    match batch::open(
        &world.owner,
        OpenBatch {
            order: cancelled.code,
            procedure: "FILL-REC".into(),
        },
    )
    .await
    {
        Err(err) => assert_eq!(code(&err), "manufacturing.order_cancelled"),
        Ok(_) => panic!("a cancelled order took a record"),
    }

    let other = workspace(&world.db, "globex", "TRY").await?;
    assert!(batch::procedures(&other).await?.is_empty());
    assert!(batch::batches(&other).await?.is_empty());
    Ok(())
}

/// `runs_stopped` ranges `mfg_run_stopped`. A run stopped on the day's first
/// second and one 500µs later both count; one an hour earlier does not
/// (ADR 0043).
#[tokio::test]
async fn a_run_stopped_on_a_whole_second_counts_in_oee() -> Result<()> {
    use chrono::{DateTime, Duration, Utc};
    let shop = shop().await?;
    let day = shop.owner.today();
    let start = day.starts_at();
    assert_eq!(start.timestamp_subsec_nanos(), 0);
    let stamp = |at: DateTime<Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    let by = shop.owner.actor().to_string();
    for (id, at, good) in [
        ("before", start - Duration::hours(1), "7"),
        ("whole", start, "2"),
        ("after", start + Duration::microseconds(500), "3"),
    ] {
        shop.handle
            .conn()
            .query(
                "CREATE type::record('mfg_run', $id) SET
                     of_order = type::record('mfg_order', $order),
                     centre = type::record('mfg_centre', $centre),
                     started_at = <datetime> $started, stopped_at = <datetime> $stopped,
                     good = <decimal> $good, by = type::record('app_user', $by)",
            )
            .bind(("id", id))
            .bind(("order", shop.order.clone()))
            .bind(("centre", shop.centre.clone()))
            .bind(("started", stamp(at - Duration::hours(1))))
            .bind(("stopped", stamp(at)))
            .bind(("good", good))
            .bind(("by", by.clone()))
            .await?
            .check()?;
    }
    let oee = floor::oee(
        &shop.owner,
        Some(day.date.format("%Y-%m-%d").to_string()),
        Some(day.date.format("%Y-%m-%d").to_string()),
    )
    .await?;
    let press = oee
        .rows
        .iter()
        .find(|row| row.code == "PRESS")
        .expect("the press");
    assert_eq!(press.good, d("5"));
    Ok(())
}

async fn books_due(handle: &Handle) -> Result<usize> {
    let mut response = handle
        .conn()
        .query("SELECT id FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows.len())
}

async fn due_for(handle: &Handle, document: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE payload FROM _outbox
             WHERE name = 'books.entry_due' AND payload.document = $document",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A finished order comes apart into the components it used, in their
/// batches. The moves carry no value. The operations' books entry is
/// reversed once, for the same amount the build posted.
#[tokio::test]
async fn a_done_order_comes_apart_and_reverses_the_build_s_books_entry_once() -> Result<()> {
    let world = ready().await?;
    let draft = an_order(&world, "10").await?;
    let refused = making::unbuild(&world.owner, at(&draft))
        .await
        .expect_err("a draft");
    assert_eq!(code(&refused), "manufacturing.not_done");

    let order = started(&world, "10").await?;
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    assert!(done.done);
    let conversion = done.row.conversion.expect("the operations");
    assert!(conversion > Decimal::ZERO);
    let built = due_for(&world.handle, &format!("mfg_order:{}", done.row.id)).await?;
    assert_eq!(built.len(), 1);
    let built = xlarge_platform::books::read(&built[0])?;
    assert_eq!(
        built.kind,
        xlarge_platform::books::kind::PRODUCTION_CONVERSION
    );
    assert_eq!(built.amount, conversion);
    let (_, books_made) = worth_and_153(&world).await?;
    let books_before = books_due(&world.handle).await?;
    controls(
        ORDER,
        &screen_row(&world.owner, ORDER, &done.row.id).await?,
        &[("unbuild", json!(true))],
    );
    let apart = making::unbuild(&world.owner, at(&done.row)).await?;
    controls(
        ORDER,
        &screen_row(&world.owner, ORDER, &done.row.id).await?,
        &[("unbuild", json!(false))],
    );
    assert_eq!(apart.code, format!("SOK-{}", done.row.code));
    assert_eq!(apart.qty, d("10"));
    assert_eq!(apart.lot.as_deref(), done.row.lot.as_deref());
    assert!(
        apart.returned.iter().any(|line| {
            line.sku == "A" && line.lot.as_deref() == Some("B-LATE") && line.qty == d("2")
        }),
        "{:?}",
        apart.returned
    );
    assert!(
        apart
            .returned
            .iter()
            .any(|line| line.sku == "B" && line.lot.is_none() && line.qty == d("1")),
        "{:?}",
        apart.returned
    );
    assert_eq!(on_the_shelf(&world.handle, "KIT").await?, d("0"));
    assert_eq!(on_the_shelf(&world.handle, "A").await?, d("20"));
    assert_eq!(on_the_shelf(&world.handle, "B").await?, d("5"));
    let late = xlarge_module_stock::published::batches_on(
        &world.handle,
        "A",
        "STOCK",
        &world.owner.today().to_string(),
    )
    .await?;
    assert!(
        late.iter()
            .any(|batch| batch.code == "B-LATE" && batch.qty == d("10")),
        "{late:?}"
    );
    assert!(
        xlarge_module_stock::published::batches_on(
            &world.handle,
            "KIT",
            "STOCK",
            &world.owner.today().to_string()
        )
        .await?
        .is_empty()
    );
    let kept = making::order_row(&world.handle, &order.id).await?;
    assert_eq!(kept.state, "done");
    assert_eq!(kept.version, done.row.version);
    assert_eq!(kept.materials, done.row.materials);
    assert_eq!(kept.conversion, done.row.conversion);
    assert_eq!(books_due(&world.handle).await?, books_before + 1);
    let reversed = due_for(&world.handle, &format!("mfg_unbuild:{}", apart.id)).await?;
    assert_eq!(reversed.len(), 1, "once");
    let reversed = xlarge_platform::books::read(&reversed[0])?;
    assert_eq!(
        reversed.kind,
        xlarge_platform::books::kind::PRODUCTION_CONVERSION_BACK
    );
    assert_eq!(reversed.amount, conversion);
    assert_eq!(reversed.reference, apart.code);
    let (_, books_apart) = worth_and_153(&world).await?;
    assert_eq!(books_apart, books_made - conversion);

    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT IF value = NONE THEN 'none' ELSE 'set' END AS valued
             FROM stock_move WHERE reference = $reference",
        )
        .bind(("reference", apart.code.clone()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert!(lines.len() >= 6, "{lines:?}");
    assert!(
        lines.iter().all(|line| line["valued"] == "none"),
        "{lines:?}"
    );

    let (tree, _) = making::made_from(
        &world.handle,
        &xlarge_module_stock::published::LotRef {
            sku: "KIT".into(),
            code: done.row.lot.clone().expect("the batch"),
        },
    )
    .await?;
    assert!(
        tree.iter()
            .any(|line| line.sku == "A" && line.lot == "B-LATE"),
        "{tree:?}"
    );

    let refused = making::unbuild(
        &world.owner,
        At {
            id: order.id.clone(),
            version: kept.version,
        },
    )
    .await
    .expect_err("twice");
    assert_eq!(code(&refused), "manufacturing.already_unbuilt");
    assert_eq!(books_due(&world.handle).await?, books_before + 1);
    let (_, books_still) = worth_and_153(&world).await?;
    assert_eq!(books_still, books_apart);

    let again = started(&world, "10").await?;
    let again = making::complete(&world.owner, completing(&again, Some("A=B-SOON"), "0")).await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.owner.principal().user,
        "issue",
        xlarge_module_stock::model::Moving {
            sku: "KIT".into(),
            lot: again.row.lot.clone(),
            from: "STOCK".into(),
            to: "CUSTOMER".into(),
            qty: d("1"),
            unit: None,
            value: None,
            reference: Some("out".into()),
        },
        "2026-10-13",
    )
    .await?;
    let refused = making::unbuild(&world.owner, at(&again.row))
        .await
        .expect_err("short");
    assert_eq!(code(&refused), "manufacturing.unbuild_short");
    Ok(())
}

/// A draft splits into two drafts whose quantities add up, and two drafts of
/// the same bill on the same shelf merge back. A confirmed order is refused.
/// What the shelf holds is read against the bill, scrap included, and no
/// cost is chosen here.
#[tokio::test]
async fn a_draft_splits_into_two_and_two_drafts_of_one_bill_merge() -> Result<()> {
    let world = ready().await?;
    let draft = an_order(&world, "20").await?;
    assert_eq!(draft.state, "draft");
    assert_eq!(draft.shelf, "STOCK");

    let refused = making::split(
        &world.owner,
        SplitAt {
            id: draft.id.clone(),
            version: draft.version,
            qty: Decimal::ZERO,
        },
    )
    .await
    .expect_err("nought");
    assert_eq!(code(&refused), "manufacturing.bad_split");
    let refused = making::split(
        &world.owner,
        SplitAt {
            id: draft.id.clone(),
            version: draft.version,
            qty: draft.qty,
        },
    )
    .await
    .expect_err("the whole");
    assert_eq!(code(&refused), "manufacturing.bad_split");

    let running = started(&world, "10").await?;
    let refused = making::split(
        &world.owner,
        SplitAt {
            id: running.id.clone(),
            version: running.version,
            qty: d("4"),
        },
    )
    .await
    .expect_err("started");
    assert_eq!(code(&refused), "manufacturing.not_now");

    let split = making::split(
        &world.owner,
        SplitAt {
            id: draft.id.clone(),
            version: draft.version,
            qty: d("8"),
        },
    )
    .await?;
    assert_eq!(split.qty, d("8"));
    assert_eq!(split.opened_qty, d("12"));
    assert_eq!(split.qty + split.opened_qty, d("20"));
    let kept = making::order_row(&world.handle, &split.id).await?;
    let opened = making::order_row(&world.handle, &split.opened).await?;
    assert_eq!(kept.state, "draft");
    assert_eq!(opened.state, "draft");
    assert_eq!(kept.bill, opened.bill);
    assert_eq!(kept.shelf, opened.shelf);
    assert_eq!(kept.shelf, "STOCK");

    let refused = making::merge(
        &world.owner,
        MergeWith {
            id: kept.id.clone(),
            version: kept.version,
            other: kept.id.clone(),
        },
    )
    .await
    .expect_err("itself");
    assert_eq!(code(&refused), "manufacturing.cannot_merge");

    product(&world.handle, "C", "PCS", false).await?;
    let other_bill = making::add_bill(
        &world.handle,
        serde_json::from_value(json!({ "product": "C", "name": "Other", "yields": "1" }))
            .expect("a bill"),
    )
    .await?;
    let other = making::make(
        &world.owner,
        serde_json::from_value(json!({ "bill": other_bill.id, "qty": "1" })).expect("an order"),
    )
    .await?;
    let refused = making::merge(
        &world.owner,
        MergeWith {
            id: kept.id.clone(),
            version: kept.version,
            other: other.id,
        },
    )
    .await
    .expect_err("another bill");
    assert_eq!(code(&refused), "manufacturing.cannot_merge");

    xlarge_module_stock::actions::add_location(
        &world.handle,
        serde_json::from_value(json!({ "code": "DOCK", "name": "Dock", "kind": "internal" }))
            .expect("a place"),
    )
    .await?;
    let elsewhere = making::make(
        &world.owner,
        serde_json::from_value(json!({ "bill": world.bill.id, "qty": "3", "shelf": "DOCK" }))
            .expect("an order"),
    )
    .await?;
    assert_eq!(elsewhere.shelf, "DOCK");
    let refused = making::merge(
        &world.owner,
        MergeWith {
            id: kept.id.clone(),
            version: kept.version,
            other: elsewhere.id,
        },
    )
    .await
    .expect_err("another shelf");
    assert_eq!(code(&refused), "manufacturing.cannot_merge");

    let confirmed = an_order(&world, "10").await?;
    let confirmed = making::confirm(&world.owner, at(&confirmed)).await?;
    let refused = making::merge(
        &world.owner,
        MergeWith {
            id: kept.id.clone(),
            version: kept.version,
            other: confirmed.id.clone(),
        },
    )
    .await
    .expect_err("confirmed");
    assert_eq!(code(&refused), "manufacturing.cannot_merge");
    let refused = making::split(
        &world.owner,
        SplitAt {
            id: confirmed.id,
            version: confirmed.version,
            qty: d("4"),
        },
    )
    .await
    .expect_err("confirmed");
    assert_eq!(code(&refused), "manufacturing.not_now");

    let merged = making::merge(
        &world.owner,
        MergeWith {
            id: kept.id.clone(),
            version: kept.version,
            other: opened.id.clone(),
        },
    )
    .await?;
    assert_eq!(merged.qty, d("20"));
    assert_eq!(merged.state, "draft");
    assert_eq!(merged.bill, kept.bill);
    let gone = making::order_row(&world.handle, &opened.id).await?;
    assert_eq!(gone.state, "cancelled");
    assert_eq!(gone.qty, d("12"));

    let wide = an_order(&world, "100").await?;
    let found = making::availability(&world.owner, &wide.id).await?;
    let line = |sku: &str| {
        found
            .items
            .iter()
            .find(|row| row.sku == sku)
            .unwrap_or_else(|| panic!("{sku} is on the bill"))
    };
    assert_eq!(line("A").required, d("20"));
    assert_eq!(line("A").on_hand, d("20"));
    assert!(!line("A").short);
    assert_eq!(line("B").required, d("10"));
    assert_eq!(line("B").on_hand, d("5"));
    assert!(line("B").short);
    let wide = making::confirm(&world.owner, at(&wide)).await?;
    let copied = making::availability(&world.owner, &wide.id).await?;
    let line = |sku: &str| {
        copied
            .items
            .iter()
            .find(|row| row.sku == sku)
            .unwrap_or_else(|| panic!("{sku} was copied"))
    };
    assert_eq!(line("A").required, d("20"));
    assert_eq!(line("B").required, d("10"));
    assert!(line("B").short);
    Ok(())
}

/// One minute at 100 per hour adds 1.666... to the half hour at 120.
async fn production_currency_places(
    currency: &str,
    conversion: &str,
    offcut: &str,
    kit: &str,
) -> Result<()> {
    let world = ready_in(currency).await?;
    product(&world.handle, "OFFCUT", "KG", false).await?;
    making::add_centre(
        &world.handle,
        serde_json::from_value(json!({ "code": "check", "name": "Checking", "rate": "100" }))
            .expect("a centre"),
    )
    .await?;
    let bill = making::add_byproduct(
        &world.handle,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version,
            "product": "OFFCUT", "qty": "1", "share": "33.33"
        }))
        .expect("a line"),
    )
    .await?;
    making::add_step(
        &world.handle,
        serde_json::from_value(json!({
            "id": bill.row.id, "version": bill.row.version,
            "name": "Check", "centre": "CHECK", "minutes": "1"
        }))
        .expect("a step"),
    )
    .await?;
    let (before, books_before) = worth_and_153(&world).await?;
    let order = started(&world, "10").await?;
    let shown = making::order(&world.owner, &order.id).await?;
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    assert_eq!(shown.operations_cost, d(conversion), "{currency}");
    assert_eq!(done.row.materials, Some(d("24")), "{currency}");
    let places = d(conversion).scale();
    assert_eq!(done.row.places, Some(places));
    let list = making::orders(&world.handle, Page::default(), Default::default()).await?;
    for row in [&done.row, &list.rows[0]] {
        assert_eq!(row.materials.expect("materials").scale(), places);
        assert_eq!(row.conversion.expect("conversion").scale(), places);
    }
    assert_eq!(done.row.conversion, Some(d(conversion)), "{currency}");
    assert_eq!(done.operations_cost, d(conversion), "{currency}");
    let due = due_for(&world.handle, &format!("mfg_order:{}", order.id)).await?;
    assert_eq!(due.len(), 1, "{currency}: {due:?}");
    let posted = xlarge_platform::books::read(&due[0])?.amount;
    assert_eq!(posted, d(conversion), "{currency}");
    let made = xlarge_module_stock::actions::cost(&world.handle, "KIT").await?;
    let side = xlarge_module_stock::actions::cost(&world.handle, "OFFCUT").await?;
    assert_eq!(made.on_hand_value, d(kit), "{currency}");
    assert_eq!(side.on_hand_value, d(offcut), "{currency}");
    assert_eq!(made.on_hand_value + side.on_hand_value, d("24") + posted);
    let (after, books_after) = worth_and_153(&world).await?;
    assert_eq!(
        after + side.on_hand_value - before,
        books_after - books_before
    );
    Ok(())
}

#[tokio::test]
async fn production_currency_places_jpy() -> Result<()> {
    production_currency_places("JPY", "62", "28", "58").await
}

#[tokio::test]
async fn production_currency_places_kwd() -> Result<()> {
    production_currency_places("KWD", "61.667", "28.552", "57.115").await
}

#[tokio::test]
async fn production_currency_places_try() -> Result<()> {
    production_currency_places("TRY", "61.67", "28.55", "57.12").await
}

#[tokio::test]
async fn legacy_currency_places_survive_upgrade_and_unbuild() -> Result<()> {
    let world = ready().await?;
    let order = started(&world, "10").await?;
    let running = making::on_step(&world.owner, on_step(&order, 1, None), "started").await?;
    let finished = making::on_step(
        &world.owner,
        on_step(&running.row, 1, Some("30.125")),
        "done",
    )
    .await?;
    let done = making::complete(
        &world.owner,
        completing(&finished.row, Some("A=B-LATE"), "0"),
    )
    .await?;
    let built = due_for(&world.handle, &format!("mfg_order:{}", done.row.id)).await?;
    let posted = xlarge_platform::books::read(&built[0])?.amount;
    assert_eq!(posted, d("60.25"));

    // Recreate the version 11 shape of a completed order, without its scale.
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT mfg_order_done_is_final ON TABLE mfg_order;
             UPDATE mfg_order SET places = NONE, version += 1;
             REMOVE FIELD IF EXISTS places ON mfg_order;
             UPDATE _schema_version:manufacturing SET version = 11, fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    world
        .db
        .platform()
        .await?
        .conn()
        .query("UPDATE tenant:acme SET base_currency = 'JPY', version += 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(xlarge_module_manufacturing::migrate(&world.handle).await?);
    assert!(!xlarge_module_manufacturing::migrate(&world.handle).await?);
    let kept = making::order(&world.owner, &done.row.id).await?;
    assert_eq!(kept.row.places, None);
    assert_eq!(kept.operations_cost, posted);
    assert_eq!(kept.row.materials, done.row.materials);
    let apart = making::unbuild(&world.owner, at(&kept.row)).await?;
    let reversed = due_for(&world.handle, &format!("mfg_unbuild:{}", apart.id)).await?;
    assert_eq!(reversed.len(), 1);
    assert_eq!(xlarge_platform::books::read(&reversed[0])?.amount, posted);
    Ok(())
}

/// One kg of PART per kit. FILL costs two currency units per minute.
async fn make_kit(
    world: &mut World,
    minutes: Decimal,
    shares: &[(&str, Decimal)],
) -> Result<OrderRow> {
    use xlarge_module_manufacturing::model::{NewBill, NewByproduct, NewPart, NewStep};
    let handle = &world.handle;
    let bill = making::add_bill(
        handle,
        NewBill {
            product: "KIT".into(),
            name: "Single kit".into(),
            yields: None,
            kind: None,
        },
    )
    .await?;
    let mut bill = making::add_part(
        handle,
        NewPart {
            id: bill.id,
            version: bill.version,
            product: "PART".into(),
            qty: Decimal::ONE,
            scrap_pct: Decimal::ZERO,
        },
    )
    .await?;
    for &(sku, share) in shares {
        bill = making::add_byproduct(
            handle,
            NewByproduct {
                id: bill.row.id,
                version: bill.row.version,
                product: sku.into(),
                qty: Decimal::ONE,
                share,
            },
        )
        .await?;
    }
    world.bill = making::add_step(
        handle,
        NewStep {
            id: bill.row.id,
            version: bill.row.version,
            name: "Fill".into(),
            centre: "FILL".into(),
            minutes,
            instruction: None,
            depends_on: None,
            alternative: None,
        },
    )
    .await?
    .row;
    let order = started(world, "1").await?;
    Ok(
        making::complete(&world.owner, completing(&order, None, "0"))
            .await?
            .row,
    )
}

async fn value(world: &World, sku: &str) -> Result<Decimal> {
    Ok(xlarge_module_stock::actions::cost(&world.handle, sku)
        .await?
        .on_hand_value)
}

#[tokio::test]
async fn fractional_jpy_materials_survive_completion_and_readback() -> Result<()> {
    let mut world = ready_in("JPY").await?;
    product(&world.handle, "PART", "KG", false).await?;
    product(&world.handle, "OFFCUT", "KG", false).await?;
    receive(
        &world.handle,
        &world.owner.principal().user,
        "PART",
        None,
        None,
        "4",
        "10",
    )
    .await?;
    let (_, before) = worth_and_153(&world).await?;
    let done = make_kit(&mut world, d("30"), &[("OFFCUT", d("33.33"))]).await?;
    let (_, after) = worth_and_153(&world).await?;
    let part = value(&world, "PART").await?;
    let side = value(&world, "OFFCUT").await?;
    let goods = value(&world, "KIT").await?;
    let shown = making::order(&world.owner, &done.id).await?;
    let list = making::orders(&world.handle, Page::default(), Default::default()).await?;
    assert_eq!(
        (
            part,
            side,
            goods,
            shown.row.materials,
            list.rows[0].materials
        ),
        (d("7.5"), d("20"), d("42.5"), Some(d("2.5")), Some(d("2.5")))
    );
    assert_eq!(after - before, d("60"));
    assert_eq!(part + side + goods - d("10"), after - before);
    Ok(())
}

#[test]
fn production_conserves_value_across_currency_precisions() {
    // Fixed seed for reproducible costs, operation times and two valid shares.
    let mut seed = 318_u64;
    let mut sample = |limit: i64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        i64::from((seed >> 32) as u32) % limit
    };
    let mut step: xlarge_module_manufacturing::model::CopiedStep = serde_json::from_value(json!({
        "name": "Fill", "centre": "FILL", "centreName": "Filling", "rate": "120", "minutes": "0"
    }))
    .expect("an operation");
    for (currency, places) in [("TRY", 2), ("JPY", 0), ("KWD", 3)] {
        for case in 0..1024 {
            let scale = case % 7;
            let materials = Decimal::new(1 + sample(100 * 10_i64.pow(scale)), scale);
            step.minutes = Decimal::new(sample(600_001), 4);
            let conversion = making::operations_cost(std::slice::from_ref(&step), places);
            let posted = (step.minutes * d("2")).round_dp_with_strategy(
                places,
                rust_decimal::RoundingStrategy::MidpointAwayFromZero,
            );
            let first = sample(10_001);
            let mut shares = [line("0"), line("0")];
            shares[0].share = Decimal::new(first, 2);
            shares[1].share = Decimal::new(sample(10_001 - first), 2);
            let total = materials + conversion;
            let (values, goods) = making::cost_shares(total, &shares, places);
            assert!(values.iter().all(|value| value.scale() == places));
            let outputs = goods + values.iter().sum::<Decimal>();
            assert_eq!(outputs, total, "{currency} case {case}");
            assert_eq!(outputs - materials, posted, "{currency} case {case}");
        }
    }
}

#[test]
fn order_page_formats_costs_as_money_without_changing_materials() {
    use xlarge_catalog::{ServerMessage, SurfaceDef};
    let page = SurfaceDef::parse(include_str!("../surfaces/order.toml")).expect("order screen");
    let materials = "16.666666666666666666666666667";
    let messages = page.to_messages(json!({"order": {"materials": materials}}));
    let ServerMessage::UpdateComponents { components, .. } = &messages[1] else {
        panic!("missing order components");
    };
    let card = components
        .iter()
        .find(|c| c.id == "card")
        .expect("order details");
    let rows = card.properties["rows"].as_array().expect("detail rows");
    for field in ["materials", "operationsCost"] {
        let row = rows.iter().find(|row| row["field"] == field).expect(field);
        assert_eq!(row["format"], "money", "{field}");
    }
    let ServerMessage::UpdateDataModel { value, .. } = &messages[2] else {
        panic!("missing order data");
    };
    assert_eq!(value["order"]["materials"], materials);
}

#[tokio::test]
async fn making_needs_a_shelf_for_the_bill() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = before_shelves(&db, "acme", "TRY").await?;
    let owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    product(&handle, "KIT", "PCS", true).await?;
    let bill = making::add_bill(
        &handle,
        serde_json::from_value(json!({"product":"KIT","name":"Kit"})).expect("valid input"),
    )
    .await?;
    controls(
        BILL,
        &screen_row(&owner, BILL, &bill.id).await?,
        &[("make", json!(false))],
    );
    xlarge_module_stock::actions::seed(&handle).await?;
    controls(
        BILL,
        &screen_row(&owner, BILL, &bill.id).await?,
        &[("make", json!(true))],
    );
    Ok(())
}

pub(super) async fn screen_row(ctx: &Ctx, source: &str, id: &str) -> Result<serde_json::Value> {
    let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
    let query = screen.query.expect("screen query");
    let action = xlarge_module_manufacturing::actions::definitions()
        .into_iter()
        .find(|a| a.name == query.action)
        .expect("registered action");
    Ok(json!({(query.key()):(action.handler)(ctx.clone(),json!({"id":id})).await?}))
}
pub(super) fn controls(
    source: &str,
    row: &serde_json::Value,
    expected: &[(&str, serde_json::Value)],
) {
    let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
    for (id, value) in expected {
        let c = screen
            .components
            .iter()
            .find(|c| c.id == *id)
            .expect("matching component");
        let path = c.properties.get("when").and_then(|v| v.as_str()).expect(id);
        if !value.is_array() {
            assert_eq!(row.pointer(path), Some(value), "{id}");
        } else {
            let field = screen
                .components
                .iter()
                .find(|f| {
                    f.parent.as_deref() == Some(id) && f.properties.contains_key("options_at")
                })
                .expect("matching component");
            assert_eq!(field.properties["options_at"].as_str(), Some(path));
            let messages = screen.to_messages(row.clone());
            let xlarge_catalog::ServerMessage::UpdateComponents { components, .. } = &messages[1]
            else {
                panic!("components")
            };
            let submit = c.properties["submit"].as_str().expect("text value");
            let forms: Vec<_> = components
                .iter()
                .filter(|part| {
                    part.properties.get("submit").and_then(|s| s.as_str()) == Some(submit)
                })
                .collect();
            assert_eq!(forms.len(), 1, "one dialog per action");
            assert_eq!(forms[0].properties["dialog"], true);
            let choices = row
                .pointer(path)
                .and_then(serde_json::Value::as_array)
                .expect("step choices");
            let numbers: Vec<_> = choices
                .iter()
                .map(|option| {
                    let number = &option[field.properties["value"].as_str().expect("option key")];
                    let step = &row[path.split('/').nth(1).expect("screen data key")]["steps"]
                        [number.as_u64().expect("step number") as usize - 1];
                    let name = step["name"]
                        .as_str()
                        .or_else(|| step["instruction"].as_str())
                        .expect("step name");
                    assert_eq!(
                        option[field.properties["show"].as_str().expect("option key")],
                        format!("#{number} {name}")
                    );
                    number
                })
                .collect();
            assert_eq!(json!(numbers), *value);
        }
    }
}
pub(super) const ORDER: &str = include_str!("../surfaces/order.toml");
const BILL: &str = include_str!("../surfaces/bill.toml");
const BATCH: &str = include_str!("../surfaces/batch.toml");
const FLOOR: &str = include_str!("../surfaces/floor.toml");

#[tokio::test]
async fn bill_and_order_controls_follow_the_current_bill() -> Result<()> {
    let w = ready().await?;
    let bill = making::add_bill(
        &w.handle,
        serde_json::from_value(json!({"product":"KIT","name":"Second"})).expect("valid input"),
    )
    .await?;
    let order = making::make(
        &w.owner,
        serde_json::from_value(json!({"bill":bill.id,"qty":"1"})).expect("valid input"),
    )
    .await?;
    controls(
        BILL,
        &screen_row(&w.owner, BILL, &bill.id).await?,
        &[("make", json!(true))],
    );
    controls(
        ORDER,
        &screen_row(&w.owner, ORDER, &order.id).await?,
        &[("confirm", json!(false))],
    );
    let bill = making::add_part(
        &w.handle,
        serde_json::from_value(
            json!({"id":bill.id,"version":bill.version,"product":"B","qty":"1"}),
        )
        .expect("valid input"),
    )
    .await?;
    controls(
        ORDER,
        &screen_row(&w.owner, ORDER, &order.id).await?,
        &[("confirm", json!(true))],
    );
    making::update_bill(
        &w.handle,
        serde_json::from_value(
            json!({"id":bill.row.id,"version":bill.row.version,"active":false,"kind":"phantom"}),
        )
        .expect("valid input"),
    )
    .await?;
    controls(
        BILL,
        &screen_row(&w.owner, BILL, &bill.row.id).await?,
        &[("make", json!(false))],
    );
    controls(
        ORDER,
        &screen_row(&w.owner, ORDER, &order.id).await?,
        &[("confirm", json!(false))],
    );
    Ok(())
}

#[tokio::test]
async fn operation_choices_are_numbered_and_follow_the_order() -> Result<()> {
    let w = ready().await?;
    two_steps(&w).await?;
    let row = an_order(&w, "10").await?;
    let check = |data: &serde_json::Value, start, done, skip, complete| {
        controls(
            ORDER,
            data,
            &[
                ("start_step", start),
                ("done_step", done),
                ("skip_step", skip),
                ("complete", json!(complete)),
            ],
        )
    };
    check(
        &screen_row(&w.owner, ORDER, &row.id).await?,
        json!([]),
        json!([]),
        json!([]),
        false,
    );
    let row = making::confirm(&w.owner, at(&row)).await?;
    check(
        &screen_row(&w.owner, ORDER, &row.id).await?,
        json!([1, 2]),
        json!([]),
        json!([]),
        false,
    );
    let row = making::on_step(&w.owner, on_step(&row, 1, None), "started")
        .await?
        .row;
    check(
        &screen_row(&w.owner, ORDER, &row.id).await?,
        json!([2]),
        json!([1]),
        json!([2]),
        false,
    );
    let row = making::on_step(&w.owner, on_step(&row, 1, Some("12")), "done")
        .await?
        .row;
    check(
        &screen_row(&w.owner, ORDER, &row.id).await?,
        json!([2]),
        json!([]),
        json!([2]),
        true,
    );
    let row = making::on_step(&w.owner, on_step(&row, 2, None), "skipped")
        .await?
        .row;
    check(
        &screen_row(&w.owner, ORDER, &row.id).await?,
        json!([]),
        json!([]),
        json!([]),
        true,
    );
    Ok(())
}

async fn picked_ids(
    ctx: &Ctx,
    source: &str,
    field: &str,
    id: &str,
    query: &str,
) -> Result<Vec<String>> {
    let screen = xlarge_catalog::SurfaceDef::parse(source).expect("screen query");
    let picker = screen
        .pickers()
        .into_iter()
        .find(|p| p.id == field)
        .expect("record picker");
    let read = screen
        .reads
        .iter()
        .find(|r| r.key() == picker.key)
        .expect("scoped read");
    let action = xlarge_module_manufacturing::actions::definitions()
        .into_iter()
        .chain(xlarge_module_equipment::actions::definitions())
        .find(|a| a.name == read.action)
        .expect("registered action");
    let mut ask = json!({(read.about.as_ref().expect("scope field")):id,"limit":4,"query":query});
    if let Some(with) = &read.with {
        ask.as_object_mut()
            .expect("input")
            .extend(json!(with).as_object().expect("scope").clone());
    }
    let mut ids = Vec::new();
    for _ in 0..2 {
        let page = (action.handler)(ctx.clone(), ask.clone()).await?;
        for row in page["rows"].as_array().expect("array of choices") {
            ids.push(row["id"].as_str().expect("text value").to_string());
        }
        ask["cursor"] = page["nextCursor"].clone();
        if ask["cursor"].is_null() {
            break;
        }
    }
    assert!(ask["cursor"].is_null());
    ids.sort();
    Ok(ids)
}

#[tokio::test]
async fn merge_and_floor_offer_only_matching_orders_on_both_pages() -> Result<()> {
    let w = ready().await?;
    let draft = an_order(&w, "1").await?;
    controls(
        ORDER,
        &screen_row(&w.owner, ORDER, &draft.id).await?,
        &[("merge", json!(false))],
    );
    let centre = making::centres(&w.handle, Page::default())
        .await?
        .rows
        .remove(0);
    let other = making::add_centre(
        &w.handle,
        serde_json::from_value(json!({"code":"pack","name":"Packing","rate":"50"}))
            .expect("valid input"),
    )
    .await?;
    let mut drafts = Vec::new();
    let mut running = Vec::new();
    for _ in 0..5 {
        drafts.push(an_order(&w, "1").await?.id);
        running.push(started(&w, "1").await?.id);
    }
    drafts.sort();
    running.sort();
    controls(
        ORDER,
        &screen_row(&w.owner, ORDER, &draft.id).await?,
        &[("merge", json!(true))],
    );
    controls(
        ORDER,
        &screen_row(&w.owner, ORDER, &running[0]).await?,
        &[("merge", json!(false))],
    );
    controls(
        FLOOR,
        &screen_row(&w.owner, FLOOR, &centre.id).await?,
        &[("start", json!(true))],
    );
    controls(
        FLOOR,
        &screen_row(&w.owner, FLOOR, &other.id).await?,
        &[("start", json!(false))],
    );
    assert_eq!(
        picked_ids(&w.owner, ORDER, "merge_other", &draft.id, "urt").await?,
        drafts
    );
    assert_eq!(
        picked_ids(&w.owner, FLOOR, "start_order", &centre.id, "urt").await?,
        running
    );
    assert!(
        picked_ids(&w.owner, FLOOR, "start_order", &other.id, "urt")
            .await?
            .is_empty()
    );
    assert!(
        picked_ids(&w.owner, ORDER, "merge_other", &running[0], "urt")
            .await?
            .is_empty()
    );
    Ok(())
}

#[test]
fn step_choices_accept_digits_from_a_select() {
    use xlarge_module_manufacturing::model::{RecordedStep, VerifiedStep};
    for number in [json!(2), json!("2")] {
        let mut input = json!({"id":"batch","version":1,"number":number});
        assert_eq!(
            serde_json::from_value::<VerifiedStep>(input.clone())
                .expect("step choice")
                .number,
            2
        );
        input["value"] = json!("25");
        assert_eq!(
            serde_json::from_value::<RecordedStep>(input)
                .expect("step choice")
                .number,
            2
        );
    }
    for bad in ["", "2.5", "#2"] {
        assert!(
            serde_json::from_value::<VerifiedStep>(json!({"id":"batch","version":1,"number":bad}))
                .is_err()
        );
    }
}

#[tokio::test]
async fn late_documents_date_manufacturing_orders() -> Result<()> {
    let world = ready().await?;
    let input =
        serde_json::from_value(json!({"bill":world.bill.id,"qty":"20","plannedOn":"2025-12-31"}))
            .expect("order");
    assert_eq!(
        making::make(&world.owner, input).await?.code,
        "URT-2025-0001"
    );
    Ok(())
}

#[tokio::test]
async fn a_refused_output_leaves_every_part_for_retry() -> Result<()> {
    let world = ready().await?;
    let h = &world.handle;
    let order = started(&world, "20").await?;
    // A busy shelf refuses both the finished goods and any attempted returns.
    h.conn()
        .query(
            r#"DEFINE EVENT OVERWRITE refuse_arrival ON TABLE stock_move
        WHEN $event = 'CREATE' AND $after.location.kind = 'internal' AND $after.qty > 0dec
        THEN { THROW '{"code":"db.busy"}' }"#,
        )
        .await?
        .check()?;
    let finish = || making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0"));
    assert_eq!(finish().await.unwrap_err().code, "db.busy");
    assert_eq!(making::order_row(h, &order.id).await?.state, "in_progress");
    assert_eq!(on_the_shelf(h, "A").await?, d("20"));
    assert_eq!(on_the_shelf(h, "B").await?, d("5"));
    assert_eq!(on_the_shelf(h, "KIT").await?, Decimal::ZERO);
    h.conn()
        .query("REMOVE EVENT refuse_arrival ON TABLE stock_move")
        .await?
        .check()?;
    assert_eq!(finish().await?.row.state, "done");
    assert_eq!(finish().await.unwrap_err().code, "manufacturing.stale");
    assert_eq!(on_the_shelf(h, "A").await?, d("16"));
    assert_eq!(on_the_shelf(h, "B").await?, d("3"));
    assert_eq!(on_the_shelf(h, "KIT").await?, d("20"));
    Ok(())
}

#[tokio::test]
async fn a_refused_unbuild_keeps_the_finished_goods() -> Result<()> {
    let world = ready().await?;
    let h = &world.handle;
    let order = started(&world, "10").await?;
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    h.conn()
        .query(
            r#"DEFINE EVENT OVERWRITE refuse_arrival ON TABLE stock_move
        WHEN $event = 'CREATE' AND $after.location.kind = 'internal' AND $after.qty > 0dec
        THEN { THROW '{"code":"db.busy"}' }"#,
        )
        .await?
        .check()?;
    let unbuild = || making::unbuild(&world.owner, at(&done.row));
    assert_eq!(unbuild().await.unwrap_err().code, "db.busy");
    assert_eq!(on_the_shelf(h, "KIT").await?, d("10"));
    h.conn()
        .query("REMOVE EVENT refuse_arrival ON TABLE stock_move")
        .await?
        .check()?;
    unbuild().await?;
    assert_eq!(on_the_shelf(h, "KIT").await?, Decimal::ZERO);
    assert_eq!(on_the_shelf(h, "A").await?, d("20"));
    assert_eq!(on_the_shelf(h, "B").await?, d("5"));
    Ok(())
}

#[tokio::test]
async fn refusing_done_discards_the_batch_costs_and_moves() -> Result<()> {
    // invariant 279
    assert!(
        xlarge_module_manufacturing::manifest()?
            .invariants
            .held
            .contains(&279)
    );
    let world = ready().await?;
    let h = &world.handle;
    let order = started(&world, "10").await?;
    let finish = || making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0"));
    h.conn()
        .query(
            r#"DEFINE EVENT OVERWRITE refuse_done ON TABLE mfg_order
        WHEN $after.state = 'done' THEN { THROW '{"code":"db.busy"}' }"#,
        )
        .await?
        .check()?;
    assert_eq!(finish().await.unwrap_err().code, "db.busy");
    let batches: Vec<String> = h
        .conn()
        .query("SELECT VALUE code FROM stock_lot WHERE code=$code")
        .bind(("code", order.code.clone()))
        .await?
        .take(0)?;
    assert!(batches.is_empty());
    assert_eq!(on_the_shelf(h, "A").await?, d("20"));
    assert_eq!(on_the_shelf(h, "B").await?, d("5"));
    assert_eq!(on_the_shelf(h, "KIT").await?, Decimal::ZERO);
    let document = format!("mfg_order:{}", order.id);
    assert!(due_for(h, &document).await?.is_empty());
    h.conn()
        .query("REMOVE EVENT refuse_done ON TABLE mfg_order")
        .await?
        .check()?;
    assert_eq!(finish().await?.row.state, "done");
    assert_eq!(due_for(h, &document).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn upgrading_preserves_an_order_in_progress_and_its_version() -> Result<()> {
    let world = ready().await?;
    let h = &world.handle;
    let order = started(&world, "10").await?;
    h.conn()
        .query("UPDATE _schema_version:manufacturing SET version = 12")
        .await?
        .check()?;
    assert!(xlarge_module_manufacturing::migrate(h).await?);
    assert!(!xlarge_module_manufacturing::migrate(h).await?);
    let kept = making::order_row(h, &order.id).await?;
    assert_eq!(kept.state, "in_progress");
    assert_eq!(kept.version, order.version);
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    assert_eq!(done.row.state, "done");
    Ok(())
}

#[tokio::test]
async fn repeated_byproducts_share_a_batch_and_keep_both_shares() -> Result<()> {
    let world = ready().await?;
    let h = &world.handle;
    product(h, "OFFCUT", "KG", true).await?;
    let mut version = world.bill.version;
    for (qty, share) in [("1", "25"), ("2", "10")] {
        version = making::add_byproduct(
            h,
            serde_json::from_value(json!({
                "id": world.bill.id, "version": version, "product": "OFFCUT",
                "qty": qty, "share": share
            }))
            .expect("a by-product"),
        )
        .await?
        .row
        .version;
    }
    let order = started(&world, "10").await?;
    let done = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0")).await?;
    assert_eq!(done.row.lot.as_deref(), Some(order.code.as_str()));
    // The finished goods have the same batch code but their own batch.
    for (sku, qty, value) in [("OFFCUT", "3", "29.40"), ("KIT", "10", "54.60")] {
        let batches =
            xlarge_module_stock::published::batches_on(h, sku, "STOCK", "2026-10-13").await?;
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].code, order.code);
        assert_eq!(batches[0].qty, d(qty));
        let cost = xlarge_module_stock::actions::cost(h, sku).await?;
        assert_eq!((cost.on_hand_qty, cost.on_hand_value), (d(qty), d(value)));
    }
    let mut shares: Vec<Decimal> = h
        .conn()
        .query(
            "SELECT VALUE value FROM stock_move
                WHERE product.sku='OFFCUT' AND location.code='STOCK' AND company=company:the",
        )
        .await?
        .take(0)?;
    shares.sort();
    assert_eq!(shares, [d("8.40"), d("21")]);
    Ok(())
}

#[tokio::test]
async fn finishing_explains_why_the_orders_shelf_is_reserved() -> Result<()> {
    use xlarge_module_stock::{actions, model::NewLocation, putaway, transfers};
    let world = ready().await?;
    let h = &world.handle;
    let order = started(&world, "10").await?;
    actions::add_location(
        h,
        NewLocation {
            code: "BIN".into(),
            name: "Bin".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: Some("STOCK".into()),
        },
    )
    .await?;
    actions::move_stock(
        h,
        &world.owner.principal().user,
        "transfer",
        xlarge_module_stock::model::Moving {
            sku: "B".into(),
            from: "STOCK".into(),
            to: "BIN".into(),
            lot: None,
            qty: Decimal::ONE,
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-13",
    )
    .await?;
    transfers::ensure_transit_place(h).await?;
    let transfer = transfers::new_transfer(
        &world.owner,
        transfers::NewTransfer {
            from: "BIN".into(),
            to: "STOCK".into(),
            note: None,
        },
    )
    .await?;
    transfers::add_line(
        &world.owner,
        transfers::NewTransferLine {
            id: transfer.id.clone(),
            sku: "B".into(),
            lot: None,
            qty: Decimal::ONE,
        },
    )
    .await?;
    transfers::send(&world.owner, &transfer.id).await?;
    let cat = putaway::add_storage_category(
        h,
        putaway::NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(h, "STOCK", &cat.id).await?;
    for (rule, expected) in [
        ("empty", "stock.incoming_needs_empty"),
        ("same", "stock.incoming_needs_same"),
    ] {
        putaway::set_allow_new(h, &cat.id, rule).await?;
        let failure = making::complete(&world.owner, completing(&order, Some("A=B-LATE"), "0"))
            .await
            .unwrap_err();
        assert_eq!(failure.code, expected);
        assert_eq!(failure.params["place"], "STOCK");
        assert_eq!(failure.params["sku"], "KIT");
        assert_eq!(failure.params["next"], "stock.shelf_fixed");
        assert_eq!(
            making::order_row(h, &order.id).await?.version,
            order.version
        );
    }
    Ok(())
}

#[tokio::test]
async fn one_write_two_orders_join_the_same_new_batch() -> Result<()> {
    let world = ready().await?;
    let first = started(&world, "10").await?;
    let second = started(&world, "10").await?;
    let finish = |order: &OrderRow| {
        let mut input = completing(order, Some("A=B-LATE"), "0");
        input.lot = Some("SHARED".into());
        making::complete(&world.owner, input)
    };
    let (a, b) = tokio::join!(finish(&first), finish(&second));
    assert_eq!(a?.row.state, "done");
    assert_eq!(b?.row.state, "done");
    let h = &world.handle;
    let batches =
        xlarge_module_stock::published::batches_on(h, "KIT", "STOCK", "2026-10-13").await?;
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].qty, d("20"));
    let cost = xlarge_module_stock::actions::cost(h, "KIT").await?;
    assert_eq!(cost.on_hand_value, d("168"));
    for order in [first, second] {
        assert_eq!(
            due_for(h, &format!("mfg_order:{}", order.id)).await?.len(),
            1
        );
    }
    Ok(())
}

async fn strict(world: &World, rule: &str) -> Result<()> {
    use xlarge_module_stock::putaway;
    let h = &world.handle;
    let cat = putaway::add_storage_category(
        h,
        putaway::NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(h, "STOCK", &cat.id).await?;
    putaway::set_allow_new(h, &cat.id, rule).await?;
    Ok(())
}

async fn finish(world: &World, order: &OrderRow) -> Result<OrderRow> {
    Ok(
        making::complete(&world.owner, completing(order, Some("A=B-LATE"), "0"))
            .await?
            .row,
    )
}

#[tokio::test]
async fn one_write_checks_both_outputs_together() -> Result<()> {
    let world = stocked("TRY", true).await?;
    let h = &world.handle;
    product(h, "OFFCUT", "KG", true).await?;
    making::add_byproduct(
        h,
        serde_json::from_value(json!({
            "id": world.bill.id, "version": world.bill.version, "product": "OFFCUT",
            "qty": "1", "share": "25"
        }))
        .expect("a by-product"),
    )
    .await?;
    let order = started(&world, "10").await?;
    strict(&world, "empty").await?;
    let done = finish(&world, &order).await?;
    assert_eq!(on_the_shelf(h, "KIT").await?, d("10"));
    assert_eq!(on_the_shelf(h, "OFFCUT").await?, Decimal::ONE);
    let err = making::unbuild(&world.owner, at(&done)).await.unwrap_err();
    assert_eq!(err.code, "stock.shelf_not_empty");
    assert_eq!(err.params["place"], "STOCK");
    assert_eq!(on_the_shelf(h, "KIT").await?, d("10"));
    Ok(())
}

#[tokio::test]
async fn one_write_replaces_parts_and_unbuild_replaces_goods() -> Result<()> {
    let world = stocked("TRY", true).await?;
    let order = started(&world, "10").await?;
    strict(&world, "empty").await?;
    let done = finish(&world, &order).await?;
    making::unbuild(&world.owner, at(&done)).await?;
    for (sku, qty) in [("KIT", "0"), ("A", "2"), ("B", "1")] {
        assert_eq!(on_the_shelf(&world.handle, sku).await?, d(qty));
    }
    Ok(())
}

#[tokio::test]
async fn one_write_unbuild_needs_all_the_goods() -> Result<()> {
    let world = stocked("TRY", true).await?;
    let done = finish(&world, &started(&world, "10").await?).await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.owner.principal().user,
        "issue",
        xlarge_module_stock::model::Moving {
            sku: "KIT".into(),
            lot: done.lot.clone(),
            from: "STOCK".into(),
            to: "CUSTOMER".into(),
            qty: d("5"),
            unit: None,
            value: None,
            reference: Some("out".into()),
        },
        "2026-10-13",
    )
    .await?;
    strict(&world, "empty").await?;
    let err = making::unbuild(&world.owner, at(&done)).await.unwrap_err();
    assert_eq!(err.code, "manufacturing.unbuild_short");
    assert_eq!(on_the_shelf(&world.handle, "KIT").await?, d("5"));
    Ok(())
}

#[tokio::test]
async fn one_write_counts_only_what_stays() -> Result<()> {
    for (rule, stays, expected) in [
        ("empty", "B", Some("stock.shelf_not_empty")),
        ("same", "B", Some("stock.shelf_same_product")),
        ("same", "KIT", None),
    ] {
        let world = stocked("TRY", true).await?;
        let h = &world.handle;
        receive(
            h,
            &world.owner.principal().user,
            stays,
            (stays == "KIT").then_some("OLD"),
            None,
            "1",
            "4",
        )
        .await?;
        let order = started(&world, "10").await?;
        strict(&world, rule).await?;
        let result = finish(&world, &order).await;
        if let Some(code) = expected {
            assert_eq!(result.unwrap_err().code, code);
            assert_eq!(on_the_shelf(h, "A").await?, d("2"));
            assert_eq!(on_the_shelf(h, "B").await?, d("2"));
            assert_eq!(
                making::order_row(h, &order.id).await?.version,
                order.version
            );
        } else {
            result?;
            assert_eq!(on_the_shelf(h, "KIT").await?, d("11"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn one_write_only_one_order_can_replace_the_same_parts() -> Result<()> {
    let world = stocked("TRY", true).await?;
    let a = started(&world, "10").await?;
    let b = started(&world, "10").await?;
    strict(&world, "empty").await?;
    let (a, b) = tokio::join!(finish(&world, &a), finish(&world, &b));
    assert_ne!(a.is_ok(), b.is_ok(), "{a:?} {b:?}");
    assert_eq!(on_the_shelf(&world.handle, "KIT").await?, d("10"));
    Ok(())
}

#[tokio::test]
async fn one_write_reports_the_batch_day_and_current_restrictions() -> Result<()> {
    use xlarge_module_stock::{actions, model::NewLotEvent};
    let world = ready().await?;
    let h = &world.handle;
    let join = async |day: &str| {
        let order = started(&world, "10").await?;
        let mut input = completing(&order, Some("A=B-LATE"), "0");
        input.lot = Some("SHARED".into());
        input.expires_on = Some(day.into());
        making::complete(&world.owner, input)
            .await
            .map(|done| json!(done))
    };
    assert!(join("2027-01-01").await?["said"].is_null());
    let answer = join("2027-02-01").await?;
    let day_notice = answer["said"]["params"]["expiry"].clone();
    let lot: Vec<String> = h
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM stock_lot WHERE product.sku='KIT' AND code='SHARED'",
        )
        .await?
        .take(0)?;
    for (what, field) in [
        ("quarantined", "held"),
        ("recalled", "recalled"),
        ("released", ""),
    ] {
        actions::record_lot_event(
            h,
            &world.owner.principal().user,
            NewLotEvent {
                lot: lot[0].clone(),
                what: what.into(),
                note: None,
            },
        )
        .await?;
        let answer = join("2027-01-01").await?;
        if field.is_empty() {
            assert!(answer["said"].is_null());
        } else {
            assert_eq!(answer["said"]["params"][field], "KIT / SHARED");
        }
    }
    let batches =
        xlarge_module_stock::published::batches_on(h, "KIT", "STOCK", "2026-10-13").await?;
    assert_eq!(batches[0].expires_on.as_deref(), Some("2027-01-01"));
    assert_eq!(batches[0].qty, d("50"));
    assert_eq!(day_notice, "2027-01-01");
    Ok(())
}

/// Ten B were sold late off five, and the six that covered them were cheaper:
/// the one left is worth its own 2. A supplier who takes another back for more
/// than it cost leaves the last one at eight less than nothing. Goods made
/// from it carry that on, so stock is worth what it was.
#[tokio::test]
async fn goods_made_from_a_part_worth_less_than_nothing_carry_its_worth() -> Result<()> {
    use xlarge_module_stock::published::{Selling, recorded_sale};
    let world = ready().await?;
    let day = world.owner.today().date;
    let by = world.owner.principal().user.clone();
    let sold = Selling {
        sku: "B".into(),
        lot: None,
        shelf: "STOCK".into(),
        qty: d("10"),
        reference: "LATE".into(),
    };
    recorded_sale(
        &world.handle,
        &by,
        "late",
        vec![sold],
        chrono::Utc::now(),
        day,
        day,
    )
    .await?
    .append_to(world.handle.guarded("LET $other_work = true;"))
    .run()
    .await?;
    receive(&world.handle, &by, "B", None, None, "6", "12").await?;
    let left = xlarge_module_stock::actions::cost(&world.handle, "B").await?;
    assert_eq!((left.on_hand_qty, left.on_hand_value), (d("1"), d("2")));
    receive(&world.handle, &by, "B", None, None, "1", "2").await?;
    let credited = xlarge_module_stock::model::Moving {
        sku: "B".into(),
        lot: None,
        from: "STOCK".into(),
        to: "SUPPLIER".into(),
        qty: d("1"),
        unit: None,
        value: Some(d("-12")),
        reference: None,
    };
    let (handle, on) = (&world.handle, day.to_string());
    xlarge_module_stock::actions::move_stock(handle, &by, "transfer", credited, &on).await?;
    product(&world.handle, "SET", "PCS", false).await?;
    let bill = serde_json::from_value(json!({ "product": "SET", "name": "Set", "yields": "1" }));
    let bill = making::add_bill(&world.handle, bill.expect("a bill")).await?;
    let part = json!({ "id": bill.id, "version": bill.version, "product": "B", "qty": "1" });
    let part = serde_json::from_value(part).expect("a part");
    making::add_part(&world.handle, part).await?;
    let asked = serde_json::from_value(json!({ "bill": bill.id, "qty": "1" })).expect("an order");
    let order = making::make(&world.owner, asked).await?;
    let order = making::confirm(&world.owner, at(&order)).await?;
    let order = making::step(&world.owner, at(&order), &["confirmed"], "in_progress").await?;
    let done = making::complete(&world.owner, completing(&order, None, "0")).await?;
    assert_eq!(done.row.materials, Some(d("-8.00")));
    for (sku, qty, worth) in [("B", "0", "0"), ("SET", "1", "-8")] {
        let now = xlarge_module_stock::actions::cost(&world.handle, sku).await?;
        assert_eq!(
            (now.on_hand_qty, now.on_hand_value),
            (d(qty), d(worth)),
            "{sku}"
        );
    }
    Ok(())
}

/// A set sold late before any was made. The one made then settles that sale:
/// what it cost is cost of sales, and no value stays on a set that is gone.
#[tokio::test]
async fn goods_made_after_they_were_sold_settle_the_sale() -> Result<()> {
    use xlarge_module_stock::published::{Selling, recorded_sale};
    let world = ready().await?;
    let day = world.owner.today().date;
    let by = world.owner.principal().user.clone();
    product(&world.handle, "SET", "PCS", false).await?;
    let sold = Selling {
        sku: "SET".into(),
        lot: None,
        shelf: "STOCK".into(),
        qty: d("1"),
        reference: "LATE".into(),
    };
    let now = chrono::Utc::now();
    recorded_sale(&world.handle, &by, "late", vec![sold], now, day, day)
        .await?
        .append_to(world.handle.guarded("LET $other_work = true;"))
        .run()
        .await?;
    let bill = serde_json::from_value(json!({ "product": "SET", "name": "Set", "yields": "1" }));
    let bill = making::add_bill(&world.handle, bill.expect("a bill")).await?;
    let part = json!({ "id": bill.id, "version": bill.version, "product": "B", "qty": "1" });
    let part = serde_json::from_value(part).expect("a part");
    making::add_part(&world.handle, part).await?;
    let asked = serde_json::from_value(json!({ "bill": bill.id, "qty": "1" })).expect("an order");
    let order = making::make(&world.owner, asked).await?;
    let order = making::confirm(&world.owner, at(&order)).await?;
    let order = making::step(&world.owner, at(&order), &["confirmed"], "in_progress").await?;
    let done = making::complete(&world.owner, completing(&order, None, "0")).await?;
    let cost = done.row.materials.expect("what B cost");
    assert!(cost > Decimal::ZERO);
    let now = xlarge_module_stock::actions::cost(&world.handle, "SET").await?;
    assert_eq!((now.on_hand_qty, now.on_hand_value), (d("0"), d("0")));
    let told: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'
             AND string::ends_with(payload.document, ':settled')",
        )
        .await?
        .take(0)?;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["kind"], "delivery.cost");
    assert_eq!(told[0]["day"], day.to_string());
    assert_eq!(d(told[0]["amount"].as_str().expect("an amount")), cost);
    Ok(())
}
