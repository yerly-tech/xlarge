//! A lot traced with no evidence wired (spec 108, spec 207 step 3.3), as the
//! community server runs it: the pack still holds its purchase, its making
//! and its deliveries, through stock, purchase, manufacturing and sales, and
//! a recall opens with no result and no certificate to freeze. A vertical's
//! own evidence is that vertical's test; a stand-in is `tests/evidence.rs`.

mod world;

use std::io::{Cursor, Read};

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_manufacturing::model::NewBill;
use xlarge_module_stock::published::{Receiving, Selling};
use xlarge_platform::clock::Clock;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{files, jobs, shared};

use world::{World, call, signed_in, world};

/// Ten in on a purchase receipt, four into a manufacturing order, three out
/// on a sales order.
async fn moved(world: &World, sku: &str, [purchase, making, delivery]: [&str; 3]) -> Result<()> {
    let day = "2026-10-22";
    let actor = world.manager.principal().user.clone();
    xlarge_module_stock::published::receive(
        &world.handle,
        &actor,
        Receiving {
            sku: sku.into(),
            lot: Some(world.lot_code.clone()),
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: Decimal::from(10),
            unit: None,
            value: Decimal::from(100),
            reference: purchase.into(),
            rate: None,
            variant: None,
        },
        day,
    )
    .await?;
    xlarge_module_stock::published::consume(
        &world.handle,
        &actor,
        Selling {
            sku: sku.into(),
            lot: Some(world.lot_code.clone()),
            shelf: "STOCK".into(),
            qty: Decimal::from(4),
            reference: making.into(),
        },
        day,
    )
    .await?;
    xlarge_module_stock::published::sell(
        &world.handle,
        &actor,
        Selling {
            sku: sku.into(),
            lot: Some(world.lot_code.clone()),
            shelf: "STOCK".into(),
            qty: Decimal::from(3),
            reference: delivery.into(),
        },
        day,
    )
    .await?;
    Ok(())
}

fn story_of(bytes: &[u8]) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).expect("a zip");
    let mut text = String::new();
    archive
        .by_name("pack.txt")
        .expect("pack.txt")
        .read_to_string(&mut text)
        .expect("the story");
    let mut pdf = Vec::new();
    archive
        .by_name("pack.pdf")
        .expect("pack.pdf")
        .read_to_end(&mut pdf)
        .expect("the page");
    assert!(pdf.starts_with(b"%PDF"), "the zip holds the page");
    text
}

#[tokio::test]
async fn packs_keep_products_with_the_same_batch_code_apart() -> Result<()> {
    let world = world().await?;
    let paint = ["PO-22", "MO-1", "SO-5"];
    let standard = ["PO-33", "MO-2", "SO-6"];
    moved(&world, "PAINT-1", paint).await?;
    moved(&world, "STD-1", standard).await?;
    let other = xlarge_module_stock::actions::find_or_create_lot(
        &world.handle,
        serde_json::from_value(json!({ "sku": "STD-1", "code": world.lot_code })).expect("a batch"),
    )
    .await?;

    for (lot, own, foreign) in [(&world.lot, paint, standard), (&other.id, standard, paint)] {
        let asked = call(&world.manager, "recall.ask_pack", json!({ "lot": lot })).await?;
        call(&world.manager, "recall.make_packs", json!({})).await?;
        let pack = call(&world.manager, "recall.pack", json!({ "id": asked["id"] })).await?;
        let archive = pack["archive"].as_str().expect("the zip");
        let (_, zip) = files::read(world.manager.handle(), world.manager.files(), archive).await?;
        let story = story_of(&zip);
        for reference in own {
            assert!(story.contains(reference), "missing {reference} in {story}");
        }
        for reference in foreign {
            assert!(
                !story.contains(reference),
                "unexpected {reference} in {story}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn with_no_evidence_a_lots_pack_holds_its_purchase_its_making_and_its_deliveries()
-> Result<()> {
    assert!(
        xlarge_module_recall::evidence::source().is_none(),
        "this process wires no evidence"
    );
    let world = world().await?;
    moved(&world, "PAINT-1", ["PO-22", "MO-1", "SO-5"]).await?;
    let make_job = jobs::get(&world.handle, "recall.make")
        .await?
        .expect("the make job");
    assert_eq!(make_job.action, "recall.make_packs");
    assert_eq!(make_job.schedule, "every");
    assert_eq!(make_job.every_seconds, Some(60));
    let forget_job = jobs::get(&world.handle, "recall.forget")
        .await?
        .expect("the forget job");
    assert_eq!(forget_job.action, "recall.forget_packs");
    assert_eq!(forget_job.schedule, "daily");
    assert_eq!(forget_job.at_hour, Some(5));
    assert_eq!(forget_job.at_minute, Some(0));

    let missing = call(&world.manager, "recall.ask_pack", json!({ "lot": " " }))
        .await
        .expect_err("no lot was named");
    assert_eq!(missing.code, "field.required");
    let unknown = call(
        &world.manager,
        "recall.ask_pack",
        json!({ "lot": "nosuchlot" }),
    )
    .await
    .expect_err("no such lot");
    assert_eq!(unknown.code, "recall.no_such_lot");

    let asked = call(
        &world.manager,
        "recall.ask_pack",
        json!({ "lot": world.lot }),
    )
    .await?;
    assert_eq!(asked["state"], "waiting");
    assert!(asked["code"].as_str().unwrap().starts_with("PAK-"));
    assert_eq!(asked["lotCode"], world.lot_code);
    let id = asked["id"].as_str().expect("id").to_string();

    let made = call(&world.manager, "recall.make_packs", json!({})).await?;
    assert_eq!(made["made"], 1);
    let again = call(&world.manager, "recall.make_packs", json!({})).await?;
    assert_eq!(again["made"], 0, "a second pass finds nothing waiting");

    let pack = call(&world.manager, "recall.pack", json!({ "id": id })).await?;
    assert_eq!(pack["state"], "ready");
    let token = pack["token"].as_str().expect("a link").to_string();
    let until = chrono::DateTime::parse_from_rfc3339(pack["until"].as_str().expect("until"))
        .expect("a moment")
        .with_timezone(&chrono::Utc);
    let pdf_id = pack["pdf"].as_str().expect("the page").to_string();
    let archive_id = pack["archive"].as_str().expect("the zip").to_string();

    let (_kept, pdf) = files::read(world.manager.handle(), world.manager.files(), &pdf_id).await?;
    assert!(pdf.starts_with(b"%PDF"));
    let (_kept, zip) =
        files::read(world.manager.handle(), world.manager.files(), &archive_id).await?;
    let story = story_of(&zip);
    assert!(story.contains("purchase PO-22"), "{story}");
    assert!(story.contains("making MO-1"), "{story}");
    assert!(story.contains("delivery SO-5"), "{story}");
    assert!(
        !story.contains("result "),
        "no evidence, no result: {story}"
    );
    assert!(
        !story.contains("certificate "),
        "no evidence, no certificate: {story}"
    );

    let listed = call(&world.manager, "recall.packs", json!({})).await?;
    assert!(
        listed["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == id)
    );

    shared::open(
        world.manager.handle(),
        world.manager.tenant(),
        &token,
        world.manager.now(),
    )
    .await
    .expect("the link opens today");
    let past = shared::open(
        world.manager.handle(),
        world.manager.tenant(),
        &token,
        until + chrono::Duration::seconds(1),
    )
    .await
    .expect_err("the link stops after its day");
    assert_eq!(past.code, "shared.not_found");

    let early = call(&world.manager, "recall.forget_packs", json!({})).await?;
    assert_eq!(early["forgotten"], 0, "seven days have not passed");

    let later_db = world
        .db
        .clone()
        .with_clock(Clock::fixed("2030-01-01T00:00:00Z").expect("a later clock"));
    let later = signed_in(&later_db, &world.store, "manager@example.com").await?;
    let forgotten = call(&later, "recall.forget_packs", json!({})).await?;
    assert_eq!(forgotten["forgotten"], 1);
    let expired = call(&later, "recall.pack", json!({ "id": id })).await?;
    assert_eq!(expired["state"], "expired");
    let gone = files::read(later.handle(), later.files(), &pdf_id)
        .await
        .expect_err("the page was removed");
    assert_eq!(gone.code, "files.not_found");
    let revoked = shared::open(later.handle(), later.tenant(), &token, later.now())
        .await
        .expect_err("the link was taken back");
    assert_eq!(revoked.code, "shared.not_found");

    let refused = world
        .handle
        .conn()
        .query("DELETE recall_pack")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a pack is kept");
    assert_eq!(refused.code, "recall.kept", "{refused:?}");
    Ok(())
}

#[tokio::test]
async fn with_no_evidence_a_recall_opens_and_freezes_no_result_and_no_certificate() -> Result<()> {
    let world = world().await?;
    let missing = call(
        &world.manager,
        "recall.open",
        json!({ "lot": "nosuchlot", "kind": "standard" }),
    )
    .await
    .expect_err("no lot");
    assert_eq!(missing.code, "recall.no_such_lot");
    let bad = call(
        &world.manager,
        "recall.open",
        json!({ "lot": world.standard, "kind": "reagent" }),
    )
    .await
    .expect_err("not a source kind");
    assert_eq!(bad.code, "recall.bad_kind");

    let opened = call(
        &world.manager,
        "recall.open",
        json!({ "lot": world.standard, "kind": "standard" }),
    )
    .await?;
    assert_eq!(opened["sourceKind"], "standard");
    assert_eq!(opened["sourceCode"], "STD-1");
    assert!(opened["code"].as_str().unwrap().starts_with("RCL-"));
    assert!(opened["findings"].as_array().expect("findings").is_empty());
    assert!(opened["notices"].as_array().expect("notices").is_empty());
    Ok(())
}

/// More active bills than one read of all of them holds, the recalled
/// product's own sorting last by name: its pack still names that bill.
#[tokio::test]
async fn a_lots_pack_names_its_products_bill_however_many_bills_there_are() -> Result<()> {
    let world = world().await?;
    moved(&world, "PAINT-1", ["PO-22", "MO-1", "SO-5"]).await?;
    xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "BASE-1", "name": "BASE-1", "unit": "KG" }))
            .expect("a product"),
    )
    .await?;
    for n in 0..500 {
        xlarge_module_manufacturing::making::add_bill(
            &world.handle,
            NewBill {
                product: "BASE-1".into(),
                name: format!("A base {n:03}"),
                yields: None,
                kind: None,
            },
        )
        .await?;
    }
    xlarge_module_manufacturing::making::add_bill(
        &world.handle,
        NewBill {
            product: "PAINT-1".into(),
            name: "Zinc white".into(),
            yields: None,
            kind: None,
        },
    )
    .await?;

    let asked = call(
        &world.manager,
        "recall.ask_pack",
        json!({ "lot": world.lot }),
    )
    .await?;
    let id = asked["id"].as_str().expect("id").to_string();
    let made = call(&world.manager, "recall.make_packs", json!({})).await?;
    assert_eq!(made["made"], 1);
    let pack = call(&world.manager, "recall.pack", json!({ "id": id })).await?;
    let archive_id = pack["archive"].as_str().expect("the zip").to_string();
    let (_kept, zip) =
        files::read(world.manager.handle(), world.manager.files(), &archive_id).await?;
    let story = story_of(&zip);
    assert!(story.contains("making Zinc white"), "{story}");
    assert!(!story.contains("A base"), "another product's bill: {story}");
    Ok(())
}
