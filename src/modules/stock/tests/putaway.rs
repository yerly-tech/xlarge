//! Putaway (spec 181, slice 4). A received product goes to the shelf its rule
//! names, a full shelf is skipped for the next one, and a category rule covers
//! a product that has no rule of its own.

use rust_decimal::Decimal;
use xlarge_module_products::model::{Change, NewCategory, NewRecord};
use xlarge_module_stock::model::NewLocation;
use xlarge_module_stock::putaway::{self, NewPutaway, NewStorageCategory};
use xlarge_module_stock::routes;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    _db: Db,
    handle: Handle,
    keeper: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn world() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-02T09:00:00Z").expect("an instant"));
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    let keeper = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for module in ["sales", "stock"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let grant = identity::sign_in(&handle, "keeper@example.com", "a long enough password").await?;
    let _ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    for (sku, name) in [("ACID", "Sulphuric acid"), ("BASE", "Caustic soda")] {
        xlarge_module_products::actions::create(
            &handle,
            NewRecord {
                sku: sku.into(),
                name: name.into(),
                barcode: None,
                customs_code: None,
                unit: "KG".into(),
                kind: Some("stocked".into()),
            },
        )
        .await?;
    }
    Ok(World {
        _db: db,
        handle,
        keeper: keeper.id,
    })
}

async fn on_hand(world: &World, sku: &str, place: &str) -> Result<Decimal> {
    let id = xlarge_module_products::published::by_sku(&world.handle, sku)
        .await?
        .expect("the product")
        .id;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE qty FROM stock_on_hand
             WHERE product = type::record('product', $product) AND location.code = $place",
        )
        .bind(("product", id))
        .bind(("place", place.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<Decimal> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(rows.into_iter().sum())
}

async fn shelf(world: &World, code: &str) -> Result<()> {
    xlarge_module_stock::actions::add_location(
        &world.handle,
        NewLocation {
            code: code.into(),
            name: code.into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: Some("STOCK".into()),
        },
    )
    .await?;
    Ok(())
}

async fn category_of(world: &World, name: &str, max: &str) -> Result<String> {
    let row = putaway::add_storage_category(
        &world.handle,
        NewStorageCategory {
            name: name.into(),
            max_qty: Some(d(max)),
        },
    )
    .await?;
    Ok(row.id)
}

#[tokio::test]
async fn a_receipt_lands_on_the_rack_and_a_full_rack_is_skipped() -> Result<()> {
    let world = world().await?;
    shelf(&world, "SMALL").await?;
    shelf(&world, "BIG").await?;
    let small = category_of(&world, "Small bins", "4").await?;
    let big = category_of(&world, "Floor", "100").await?;
    putaway::set_storage(&world.handle, "SMALL", &small).await?;
    putaway::set_storage(&world.handle, "BIG", &big).await?;
    putaway::add_putaway_rule(
        &world.handle,
        NewPutaway {
            product: Some("ACID".into()),
            category: None,
            location: "SMALL".into(),
            sequence: Some(1),
        },
    )
    .await?;
    putaway::add_putaway_rule(
        &world.handle,
        NewPutaway {
            product: Some("ACID".into()),
            category: None,
            location: "BIG".into(),
            sequence: Some(2),
        },
    )
    .await?;
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("10"), "2026-10-02").await?;
    assert_eq!(on_hand(&world, "ACID", "BIG").await?, d("10"));
    assert_eq!(on_hand(&world, "ACID", "SMALL").await?, Decimal::ZERO);
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, Decimal::ZERO);
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("3"), "2026-10-02").await?;
    assert_eq!(on_hand(&world, "ACID", "SMALL").await?, d("3"));
    assert_eq!(on_hand(&world, "ACID", "BIG").await?, d("10"));
    Ok(())
}

#[tokio::test]
async fn a_shelf_refuses_a_new_product_until_its_rule_allows_a_mix() -> Result<()> {
    let world = world().await?;
    shelf(&world, "BIN").await?;
    let category = putaway::add_storage_category(
        &world.handle,
        NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    assert_eq!(category.allow_new, "mixed");
    putaway::set_storage(&world.handle, "BIN", &category.id).await?;
    putaway::set_allow_new(&world.handle, &category.id, "empty").await?;
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("2"), "2026-10-02").await?;
    routes::receive_in(&world.handle, &world.keeper, "BASE", d("1"), "2026-10-02").await?;
    move_to(&world, "ACID", "1").await?;
    let refused = move_to(&world, "ACID", "1").await;
    match refused {
        Err(err) => assert_eq!(err.code, "stock.shelf_not_empty"),
        Ok(answer) => panic!("expected an empty shelf, got {answer:?}"),
    }
    putaway::set_allow_new(&world.handle, &category.id, "same").await?;
    move_to(&world, "ACID", "1").await?;
    let refused = move_to(&world, "BASE", "1").await;
    match refused {
        Err(err) => assert_eq!(err.code, "stock.shelf_same_product"),
        Ok(answer) => panic!("expected the same product, got {answer:?}"),
    }
    putaway::set_allow_new(&world.handle, &category.id, "mixed").await?;
    move_to(&world, "BASE", "1").await?;
    assert_eq!(on_hand(&world, "ACID", "BIN").await?, d("2"));
    assert_eq!(on_hand(&world, "BASE", "BIN").await?, d("1"));
    Ok(())
}

async fn move_to(
    world: &World,
    sku: &str,
    qty: &str,
) -> Result<Vec<xlarge_module_stock::model::Move>> {
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "transfer",
        xlarge_module_stock::model::Moving {
            sku: sku.into(),
            lot: None,
            from: "STOCK".into(),
            to: "BIN".into(),
            qty: d(qty),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-02",
    )
    .await
}

#[tokio::test]
async fn a_category_rule_sends_a_product_that_has_no_rule_of_its_own() -> Result<()> {
    let world = world().await?;
    shelf(&world, "CHEM").await?;
    let base_id = xlarge_module_products::published::by_sku(&world.handle, "BASE")
        .await?
        .expect("base")
        .id;
    let base = xlarge_module_products::actions::get(&world.handle, &base_id).await?;
    let category = xlarge_module_products::categories::add(
        &world.handle,
        NewCategory {
            name: "Chemicals".into(),
            income_account: None,
            expense_account: None,
            tax: None,
        },
    )
    .await?;
    xlarge_module_products::actions::update(
        &world.handle,
        &base.id,
        Change {
            version: base.version,
            category: Some(Some(category.id.clone())),
            ..Change::default()
        },
    )
    .await?;
    putaway::add_putaway_rule(
        &world.handle,
        NewPutaway {
            product: None,
            category: Some(category.id),
            location: "CHEM".into(),
            sequence: Some(1),
        },
    )
    .await?;
    routes::receive_in(&world.handle, &world.keeper, "BASE", d("2"), "2026-10-02").await?;
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("2"), "2026-10-02").await?;
    assert_eq!(on_hand(&world, "BASE", "CHEM").await?, d("2"));
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("2"));
    assert_eq!(on_hand(&world, "ACID", "CHEM").await?, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn a_mixed_package_cannot_fill_a_single_product_shelf() -> Result<()> {
    use xlarge_module_stock::packages::{self, NewPackage, PackLine};
    let world = world().await?;
    let h = &world.handle;
    shelf(&world, "BIN").await?;
    let category = putaway::add_storage_category(
        h,
        NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(h, "BIN", &category.id).await?;
    putaway::set_allow_new(h, &category.id, "same").await?;
    let mut lines = Vec::new();
    for sku in ["ACID", "BASE"] {
        routes::receive_in(h, &world.keeper, sku, d("1"), "2026-10-02").await?;
        lines.push(PackLine {
            sku: sku.into(),
            lot: None,
            qty: d("1"),
        });
    }
    packages::pack(
        h,
        NewPackage {
            code: "MIX".into(),
            package_type: None,
            location: "STOCK".into(),
            lines,
        },
    )
    .await?;
    let moved = packages::move_package(h, &world.keeper, "MIX", "BIN", "2026-10-02").await;
    assert_eq!(moved.unwrap_err().code, "stock.shelf_same_product");
    assert_eq!(packages::package(h, "MIX").await?.location, "STOCK");
    assert_eq!(on_hand(&world, "ACID", "BIN").await?, Decimal::ZERO);
    Ok(())
}

/// A shelf that takes goods only while empty takes all of what is put on it
/// together, and nothing after.
#[tokio::test]
async fn an_empty_shelf_takes_a_whole_package_and_then_nothing() -> Result<()> {
    use xlarge_module_stock::packages::{self, NewPackage, PackLine};
    let world = world().await?;
    let h = &world.handle;
    shelf(&world, "BIN").await?;
    let category = NewStorageCategory {
        name: "Alone".into(),
        max_qty: None,
    };
    let category = putaway::add_storage_category(h, category).await?;
    putaway::set_storage(h, "BIN", &category.id).await?;
    putaway::set_allow_new(h, &category.id, "empty").await?;
    for code in ["TWO", "LATE"] {
        let mut lines = Vec::new();
        for sku in ["ACID", "BASE"] {
            routes::receive_in(h, &world.keeper, sku, d("1"), "2026-10-02").await?;
            lines.push(PackLine {
                sku: sku.into(),
                lot: None,
                qty: d("1"),
            });
        }
        let package = NewPackage {
            code: code.into(),
            package_type: None,
            location: "STOCK".into(),
            lines,
        };
        packages::pack(h, package).await?;
    }
    packages::move_package(h, &world.keeper, "TWO", "BIN", "2026-10-02").await?;
    for sku in ["ACID", "BASE"] {
        assert_eq!(on_hand(&world, sku, "BIN").await?, d("1"), "{sku}");
    }
    let late = packages::move_package(h, &world.keeper, "LATE", "BIN", "2026-10-02").await;
    assert_eq!(late.unwrap_err().code, "stock.shelf_not_empty");
    assert_eq!(on_hand(&world, "ACID", "BIN").await?, d("1"));
    Ok(())
}

#[tokio::test]
async fn competing_arrivals_share_the_shelf() -> Result<()> {
    for rule in ["same", "empty"] {
        let world = world().await?;
        let h = &world.handle;
        shelf(&world, "BIN").await?;
        let category = category_of(&world, "Strict", "10").await?;
        putaway::set_storage(h, "BIN", &category).await?;
        putaway::set_allow_new(h, &category, rule).await?;
        for sku in ["ACID", "BASE"] {
            routes::receive_in(h, &world.keeper, sku, d("1"), "2026-10-02").await?;
        }
        let (acid, base) = tokio::join!(move_to(&world, "ACID", "1"), move_to(&world, "BASE", "1"));
        assert_ne!(acid.is_ok(), base.is_ok(), "{rule}: {acid:?}, {base:?}");
        let refused = acid.err().or(base.err()).expect("one refusal");
        assert_eq!(
            refused.code,
            if rule == "same" {
                "stock.shelf_same_product"
            } else {
                "stock.shelf_not_empty"
            }
        );
        assert_eq!(
            on_hand(&world, "ACID", "BIN").await? + on_hand(&world, "BASE", "BIN").await?,
            d("1")
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_pallet_moves_as_one_or_stays_put() -> Result<()> {
    use xlarge_module_stock::packages::{self, NewPackage, PackLine};
    let world = world().await?;
    let h = &world.handle;
    let day = "2026-10-02";
    shelf(&world, "BIN").await?;
    let category = category_of(&world, "Strict", "10").await?;
    putaway::set_storage(h, "BIN", &category).await?;
    for (code, sku) in [("PALLET", "ACID"), ("BOX", "BASE")] {
        routes::receive_in(h, &world.keeper, sku, d("1"), day).await?;
        packages::pack(
            h,
            NewPackage {
                code: code.into(),
                package_type: None,
                location: "STOCK".into(),
                lines: vec![PackLine {
                    sku: sku.into(),
                    lot: None,
                    qty: d("1"),
                }],
            },
        )
        .await?;
    }
    packages::nest(h, &world.keeper, "BOX", "PALLET", day).await?;
    putaway::set_allow_new(h, &category, "same").await?;
    let err = packages::move_package(h, &world.keeper, "PALLET", "BIN", day)
        .await
        .unwrap_err();
    assert_eq!(err.code, "stock.shelf_same_product");
    for code in ["PALLET", "BOX"] {
        assert_eq!(packages::package(h, code).await?.location, "STOCK");
    }
    assert_eq!(on_hand(&world, "ACID", "BIN").await?, Decimal::ZERO);
    putaway::set_allow_new(h, &category, "empty").await?;
    packages::move_package(h, &world.keeper, "PALLET", "BIN", day).await?;
    for code in ["PALLET", "BOX"] {
        assert_eq!(packages::package(h, code).await?.location, "BIN");
    }
    for sku in ["ACID", "BASE"] {
        assert_eq!(on_hand(&world, sku, "BIN").await?, d("1"));
    }
    Ok(())
}

#[tokio::test]
async fn putaway_counts_earlier_lines_in_the_picking() -> Result<()> {
    let world = world().await?;
    let h = &world.handle;
    shelf(&world, "BIN").await?;
    let cat = category_of(&world, "One kind", "3").await?;
    putaway::set_storage(h, "BIN", &cat).await?;
    putaway::set_allow_new(h, &cat, "same").await?;
    for sku in ["ACID", "BASE"] {
        putaway::add_putaway_rule(
            h,
            NewPutaway {
                product: Some(sku.into()),
                category: None,
                location: "BIN".into(),
                sequence: None,
            },
        )
        .await?;
    }
    let picking =
        routes::open_picking(h, "IN", "receive", "SUPPLIER", "STOCK", "BASE", d("2")).await?;
    h.guarded("FOR $p IN (SELECT VALUE id FROM product) {
        CREATE stock_picking_line SET picking=type::record('stock_picking',$id), product=$p, qty=2dec;
    }").bind("id",&picking.id).run().await?;
    routes::validate(h, &world.keeper, "2026-10-02", &picking.id, d("6"), None).await?;
    assert_eq!(
        on_hand(&world, "BASE", "BIN").await? + on_hand(&world, "ACID", "BIN").await?,
        d("2")
    );
    assert_eq!(
        on_hand(&world, "BASE", "STOCK").await? + on_hand(&world, "ACID", "STOCK").await?,
        d("4")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_mixed_receipts_spread_the_writes() -> Result<()> {
    use xlarge_module_stock::published::{Receiving, receipt_move};
    let world = world().await?;
    let h = &world.handle;
    let mut writes = Vec::new();
    for n in 0..20 {
        let sku = format!("GOOD-{n}");
        xlarge_module_products::actions::create(
            h,
            NewRecord {
                sku: sku.clone(),
                name: sku.clone(),
                barcode: None,
                customs_code: None,
                unit: "KG".into(),
                kind: Some("stocked".into()),
            },
        )
        .await?;
        let receipt = receipt_move(
            h,
            &world.keeper,
            Receiving {
                sku,
                lot: None,
                produced_on: None,
                expires_on: None,
                to: "STOCK".into(),
                qty: Decimal::ONE,
                unit: None,
                value: Decimal::ONE,
                reference: format!("R-{n}"),
                rate: None,
                variant: None,
            },
            "2026-10-02",
            "the",
        )
        .await?;
        let mut write = h.guarded(receipt.statement);
        for (key, value) in receipt.binds {
            write = write.bind(key, value);
        }
        writes.push(write);
    }
    let start = std::time::Instant::now();
    let results = futures::future::join_all(writes.into_iter().map(|write| write.run())).await;
    eprintln!("20 receipts in {:?}", start.elapsed());
    for result in results {
        result?;
    }
    for n in 0..20 {
        assert_eq!(
            on_hand(&world, &format!("GOOD-{n}"), "STOCK").await?,
            Decimal::ONE
        );
    }
    let guards: Vec<i64> = h
        .conn()
        .query("SELECT VALUE count() FROM stock_shelf_guard GROUP ALL")
        .await?
        .take(0)?;
    assert!(guards[0] > 1, "unrelated receipts all wrote one key");
    Ok(())
}

#[tokio::test]
async fn a_thousand_shelves_change_rule_during_receipts() -> Result<()> {
    let world = world().await?;
    let h = &world.handle;
    let cat = category_of(&world, "Large", "100").await?;
    putaway::set_storage(h, "STOCK", &cat).await?;
    h.guarded(
        "FOR $n IN $numbers {
        CREATE stock_location SET kind='internal', code='BIN-' + <string>$n,
            name='Bin', storage_category=type::record('stock_storage_category',$cat);
    }",
    )
    .bind("numbers", (1..1000).collect::<Vec<_>>())
    .bind("cat", &cat)
    .run()
    .await?;
    let receive = || routes::receive_in(h, &world.keeper, "ACID", Decimal::ONE, "2026-10-02");
    let (rule, first, second) = tokio::join!(
        putaway::set_allow_new(h, &cat, "same"),
        receive(),
        receive()
    );
    first?;
    second?;
    let count = |rule: &'static str| async move {
        let result: Vec<i64> = h.conn().query(
            "SELECT VALUE count() FROM stock_location WHERE storage_category.allow_new = $rule GROUP ALL"
        ).bind(("rule",rule)).await?.take(0)?;
        Ok::<_, xlarge_platform::error::AppError>(result)
    };
    if let Err(err) = rule {
        assert_eq!(err.code, "db.busy");
        assert_eq!(count("mixed").await?, [1000]);
        putaway::set_allow_new(h, &cat, "same").await?;
    }
    assert_eq!(count("same").await?, [1000]);
    // Force the busy path midway through a second rule change. Even the
    // first shelves must still see the previous rule.
    h.conn()
        .query(
            r#"DEFINE EVENT OVERWRITE busy_slot ON TABLE stock_shelf_guard
        WHEN record::id($after.id)[1] = 63 THEN { THROW '{"code":"db.busy"}' }"#,
        )
        .await?
        .check()?;
    let refused = putaway::set_allow_new(h, &cat, "mixed").await.unwrap_err();
    assert_eq!(refused.code, "db.busy");
    assert_eq!(count("same").await?, [1000]);
    h.conn()
        .query("REMOVE EVENT busy_slot ON TABLE stock_shelf_guard")
        .await?
        .check()?;
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("2"));
    assert_eq!(
        routes::receive_in(h, &world.keeper, "BASE", Decimal::ONE, "2026-10-02")
            .await
            .unwrap_err()
            .code,
        "stock.shelf_same_product"
    );
    Ok(())
}

#[tokio::test]
async fn old_shelf_guards_upgrade_once_and_cover_a_new_restriction() -> Result<()> {
    let world = world().await?;
    let h = &world.handle;
    let cat = category_of(&world, "Old", "100").await?;
    let receive = |sku| routes::receive_in(h, &world.keeper, sku, Decimal::ONE, "2026-10-02");
    receive("ACID").await?;
    h.conn()
        .query(
            "DELETE stock_shelf_guard;
         LET $s = (SELECT VALUE id FROM stock_location WHERE code='STOCK')[0];
         CREATE type::record('stock_shelf_guard',record::id($s)) SET at=time::now();
         UPDATE _schema_version:stock SET version=60, fingerprint=NONE;",
        )
        .await?
        .check()?;
    assert!(xlarge_module_stock::migrate(h).await?);
    assert!(!xlarge_module_stock::migrate(h).await?);
    let marks = || async {
        let times: Vec<chrono::DateTime<chrono::Utc>> = h
            .conn()
            .query("SELECT VALUE at FROM stock_shelf_guard")
            .await?
            .take(0)?;
        Ok::<_, xlarge_platform::error::AppError>(times)
    };
    assert_eq!(marks().await?.len(), 1);
    receive("ACID").await?;
    let mixed = marks().await?;
    assert_eq!(mixed.len(), 2);
    putaway::set_storage(h, "STOCK", &cat).await?;
    let assigned = marks().await?;
    assert!(mixed.iter().all(|m| !assigned.contains(m)));
    receive("ACID").await?;
    let arrival = marks().await?;
    let changed: Vec<_> = arrival.iter().filter(|m| !assigned.contains(m)).collect();
    assert_eq!(changed.len(), 2, "one shelf slot and one category slot");
    putaway::set_allow_new(h, &cat, "same").await?;
    let restricted = marks().await?;
    assert_eq!(
        changed.iter().filter(|m| !restricted.contains(m)).count(),
        1,
        "the rule must overwrite the mixed arrival's category slot"
    );
    assert_eq!(
        receive("BASE").await.unwrap_err().code,
        "stock.shelf_same_product"
    );
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("3"));
    Ok(())
}

#[tokio::test]
async fn one_delivery_uses_one_slot_across_shelves_and_lines() -> Result<()> {
    use xlarge_module_stock::published::{Selling, unsell_moves};
    let world = world().await?;
    let h = &world.handle;
    let cat = category_of(&world, "Mixed", "100").await?;
    h.guarded(
        "FOR $bin IN ['EAST','WEST'] {
        CREATE stock_location SET kind='internal', code=$bin,
            name=$bin, storage_category=type::record('stock_storage_category',$cat);
    }",
    )
    .bind("cat", &cat)
    .run()
    .await?;
    let lines = (0..20)
        .map(|i| Selling {
            sku: "ACID".into(),
            lot: None,
            shelf: if i % 2 == 0 { "EAST" } else { "WEST" }.into(),
            qty: Decimal::ONE,
            reference: "RETURN-1".into(),
        })
        .collect();
    let moves = unsell_moves(h, &world.keeper, lines, "2026-10-02").await?;
    moves.append_to(h.guarded("")).run().await?;
    for bin in ["EAST", "WEST"] {
        assert_eq!(on_hand(&world, "ACID", bin).await?, d("10"));
    }
    let slots: Vec<i64> = h
        .conn()
        .query("SELECT VALUE record::id(id)[1] FROM stock_shelf_guard")
        .await?
        .take(0)?;
    let stored: Vec<String> = h
        .conn()
        .query(
            "SELECT VALUE reference FROM stock_move
                WHERE guard_slot != NONE AND company = company:the",
        )
        .await?
        .take(0)?;
    assert!(
        stored.is_empty(),
        "a guard slot should never enter the ledger"
    );
    assert_eq!(slots.len(), 3, "two shelves and their category: {slots:?}");
    assert!(
        slots
            .iter()
            .all(|slot| *slot == slots[0] && (0..128).contains(slot))
    );
    Ok(())
}

#[tokio::test]
async fn two_outputs_can_name_the_finished_batch() -> Result<()> {
    use xlarge_module_stock::published::{Production, Selling, production_moves};
    let world = world().await?;
    let h = &world.handle;
    routes::receive_in(h, &world.keeper, "ACID", Decimal::ONE, "2026-10-02").await?;
    h.conn().query("DELETE stock_shelf_guard").await?.check()?;
    let line = |sku: &str, lot: Option<&str>, qty: &str| Selling {
        sku: sku.into(),
        lot: lot.map(str::to_string),
        shelf: "STOCK".into(),
        qty: d(qty),
        reference: "ORDER-1".into(),
    };
    let build = || {
        production_moves(
            h,
            &world.keeper,
            "2026-10-02",
            "the",
            vec![line("ACID", None, "1")],
            vec![
                line("BASE", Some("BATCH"), "2"),
                line("BASE", Some(" batch "), "3"),
            ],
            Production::Build {
                expires_on: Some("2027-01-31".into()),
            },
        )
    };
    // invariant 279
    // Even a refusal after both outputs must leave the component in place.
    let write = || h.guarded("LET $output_values = ['4','6']");
    let moves = build().await?;
    let result = moves
        .lay
        .append_to(moves.take.append_to(write()))
        .and(r#"THROW '{"code":"stock.stale"}'"#)
        .run()
        .await;
    assert_eq!(result.err().expect("refusal").code, "stock.stale");
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, Decimal::ONE);
    assert_eq!(on_hand(&world, "BASE", "STOCK").await?, Decimal::ZERO);
    // Both plans saw no batch. The second write must use the first
    // one's id even for a repeated output with another spelling.
    let later = build().await?;
    let moves = build().await?;
    moves
        .lay
        .append_to(moves.take.append_to(write()))
        .run()
        .await?;
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, Decimal::ZERO);
    let slots: Vec<i64> = h
        .conn()
        .query("SELECT VALUE count() FROM stock_shelf_guard GROUP ALL")
        .await?
        .take(0)?;
    assert_eq!(slots, [1], "one slot across the output loop");
    let batches =
        xlarge_module_stock::published::batches_on(h, "BASE", "STOCK", "2026-10-02").await?;
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].code, "BATCH");
    assert_eq!(batches[0].expires_on.as_deref(), Some("2027-01-31"));
    assert_eq!(batches[0].qty, d("5"));
    assert_eq!(
        xlarge_module_stock::actions::cost(h, "BASE")
            .await?
            .on_hand_value,
        d("10")
    );
    assert!(
        xlarge_module_stock::manifest()?
            .invariants
            .held
            .contains(&279)
    );
    routes::receive_in(h, &world.keeper, "ACID", Decimal::ONE, "2026-10-02").await?;
    later
        .lay
        .append_to(later.take.append_to(write()))
        .run()
        .await?;
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, Decimal::ZERO);
    let batches =
        xlarge_module_stock::published::batches_on(h, "BASE", "STOCK", "2026-10-02").await?;
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].qty, d("10"));
    assert_eq!(
        xlarge_module_stock::actions::cost(h, "BASE")
            .await?
            .on_hand_value,
        d("20")
    );
    Ok(())
}

#[tokio::test]
async fn one_write_cannot_ignore_a_remaining_unit() -> Result<()> {
    use xlarge_module_stock::published::{Production, Selling, production_moves};
    let world = world().await?;
    let h = &world.handle;
    routes::receive_in(h, &world.keeper, "ACID", d("2"), "2026-10-02").await?;
    let category = category_of(&world, "Strict", "10").await?;
    putaway::set_storage(h, "STOCK", &category).await?;
    putaway::set_allow_new(h, &category, "empty").await?;
    let line = |sku: &str| Selling {
        sku: sku.into(),
        lot: None,
        shelf: "STOCK".into(),
        qty: Decimal::ONE,
        reference: "ORDER-2".into(),
    };
    for kind in [Production::Build { expires_on: None }, Production::Unbuild] {
        let moves = production_moves(
            h,
            &world.keeper,
            "2026-10-02",
            "the",
            vec![line("ACID")],
            vec![line("BASE")],
            kind,
        )
        .await?;
        let write = h.guarded("LET $output_values = ['1'];");
        let error = moves
            .lay
            .append_to(moves.take.append_to(write))
            .run()
            .await
            .err()
            .expect("one unit stays");
        assert_eq!(error.code, "stock.shelf_not_empty");
        assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("2"));
        assert_eq!(on_hand(&world, "BASE", "STOCK").await?, Decimal::ZERO);
    }
    Ok(())
}

#[tokio::test]
async fn goods_day_late_receipts_leave_builds_unchanged() -> Result<()> {
    use xlarge_module_stock::{
        actions,
        model::Moving,
        published::{Production, Selling, production_moves},
    };
    let world = world().await?;
    let h = &world.handle;
    let receive = async |day: &str, value: &str| -> Result<()> {
        actions::move_stock(
            h,
            &world.keeper,
            "receipt",
            Moving {
                sku: "ACID".into(),
                lot: None,
                from: "SUPPLIER".into(),
                to: "STOCK".into(),
                qty: d("10"),
                unit: None,
                value: Some(d(value)),
                reference: None,
            },
            day,
        )
        .await?;
        Ok(())
    };
    receive("2026-09-01", "100").await?;
    let line = |sku: &str| Selling {
        sku: sku.into(),
        lot: None,
        shelf: "STOCK".into(),
        qty: d("10"),
        reference: "BUILD-1".into(),
    };
    let moves = production_moves(
        h,
        &world.keeper,
        "2026-09-05",
        "the",
        vec![line("ACID")],
        vec![line("BASE")],
        Production::Build { expires_on: None },
    )
    .await?;
    moves
        .lay
        .append_to(
            moves
                .take
                .append_to(h.guarded("LET $output_values = ['100']")),
        )
        .run()
        .await?;
    let moves = production_moves(
        h,
        &world.keeper,
        "2026-09-06",
        "the",
        vec![line("BASE")],
        vec![line("ACID")],
        Production::Build { expires_on: None },
    )
    .await?;
    moves
        .lay
        .append_to(
            moves
                .take
                .append_to(h.guarded("LET $output_values = ['100']")),
        )
        .run()
        .await?;
    receive("2026-09-03", "200").await?;
    super::rules::conserved(h, "2026-09-05", 300, 0, 0).await?;
    super::rules::conserved(h, "2026-09-06", 300, 0, 0).await?;
    // A second late receipt also leaves both builds unchanged.
    receive("2026-09-04", "150").await?;
    super::rules::conserved(h, "2026-09-06", 450, 0, 0).await
}
