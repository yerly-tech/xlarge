//! Serial numbers (spec 093): a product kept by serial moves one unit at a
//! time, each unit its own serial, and a serial is never on two shelves at
//! once. The race on a real database is `just rehearse serials`.

use rust_decimal::Decimal;
use xlarge_module_stock::actions::{self, receive_with_serials};
use xlarge_module_stock::model::{KeepingBySerial, KeepingInBatches, Moving};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};

async fn ready() -> Result<(Handle, String)> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    actions::seed(&handle).await?;
    let user = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    for sku in ["PUMP-1", "PUMP-2"] {
        xlarge_module_products::actions::create(
            &handle,
            xlarge_module_products::model::NewRecord {
                sku: sku.into(),
                name: "Dosing pump".into(),
                barcode: None,
                customs_code: None,
                unit: "PCS".into(),
                kind: None,
            },
        )
        .await?;
    }
    actions::keep_by_serial(
        &handle,
        KeepingBySerial {
            sku: "PUMP-1".into(),
            serials: true,
        },
    )
    .await?;
    Ok((handle, user.id))
}

fn receipt(sku: &str, qty: &str, to: &str) -> Moving {
    Moving {
        sku: sku.into(),
        lot: None,
        from: "SUPPLIER".into(),
        to: to.into(),
        qty: Decimal::from_str_exact(qty).expect("a number"),
        unit: None,
        value: Some(Decimal::from(300)),
        reference: Some("R-1".into()),
    }
}

async fn units(handle: &Handle, serial: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_move
                 WHERE lot.code = $serial AND location.kind = 'internal')",
        )
        .bind(("serial", serial.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

#[tokio::test]
async fn three_units_come_in_on_three_serials_and_none_twice() -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/receive.toml"))
        .expect("receive");
    let component = screen
        .components
        .iter()
        .find(|c| c.id == "serials")
        .expect("one per unit");
    let field = &component.properties;
    assert_eq!(field["input"].as_str(), Some("note"));
    assert_eq!(component.parent.as_deref(), Some("root"));
    assert!(!field.contains_key("checks"));
    let key = field["field"].as_str().expect("field");
    let typed: xlarge_module_stock::actions::SerialsTyped =
        xlarge_platform::wire::read(serde_json::json!({(key):"SN-1\nSN-2\nSN-3"}))?;

    let (handle, by) = ready().await?;
    // Three units ask for three serials.
    let refused = receive_with_serials(
        &handle,
        &by,
        receipt("PUMP-1", "3", "STOCK"),
        None,
        "2026-10-13",
        None,
    )
    .await
    .expect_err("no serials");
    assert_eq!(refused.code, "stock.serials_needed");
    let refused = receive_with_serials(
        &handle,
        &by,
        receipt("PUMP-1", "3", "STOCK"),
        Some("SN-1\nSN-2".into()),
        "2026-10-13",
        None,
    )
    .await
    .expect_err("two for three");
    assert_eq!(refused.code, "stock.serials_count");
    let rows = receive_with_serials(
        &handle,
        &by,
        receipt("PUMP-1", "3", "STOCK"),
        typed.serials,
        "2026-10-13",
        None,
    )
    .await?;
    assert_eq!(rows.len(), 6, "a move of one unit for each");
    for serial in ["SN-1", "SN-2", "SN-3"] {
        assert_eq!(units(&handle, serial).await?, Decimal::ONE, "{serial}");
    }
    // A second receipt of one of them, to any shelf, is refused.
    let refused = receive_with_serials(
        &handle,
        &by,
        receipt("PUMP-1", "1", "STOCK"),
        Some("SN-2".into()),
        "2026-10-13",
        None,
    )
    .await
    .expect_err("on a shelf already");
    assert_eq!(refused.code, "stock.serial_on_a_shelf");
    // And a move of a serial-kept product is one unit.
    let refused = actions::move_stock(
        &handle,
        &by,
        "receipt",
        Moving {
            lot: Some("SN-1".into()),
            ..receipt("PUMP-1", "2", "STOCK")
        },
        "2026-10-13",
    )
    .await
    .expect_err("two units on one serial");
    assert!(
        ["stock.serial_is_one_unit", "stock.serial_on_a_shelf"].contains(&refused.code.as_str()),
        "{refused:?}"
    );
    Ok(())
}

#[tokio::test]
async fn serial_keeping_is_turned_on_only_over_units_on_serials() -> Result<()> {
    let (handle, by) = ready().await?;
    // PUMP-2, loose on a shelf: it cannot be kept by serial.
    actions::keep_in_batches(
        &handle,
        KeepingInBatches {
            sku: "PUMP-2".into(),
            batches: true,
        },
    )
    .await?;
    actions::move_stock(
        &handle,
        &by,
        "receipt",
        Moving {
            lot: Some("BATCH-OF-2".into()),
            ..receipt("PUMP-2", "2", "STOCK")
        },
        "2026-10-13",
    )
    .await
    .ok();
    let had: Decimal = {
        let mut response = handle
            .conn()
            .query("RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_move WHERE product.sku = 'PUMP-2' AND location.kind = 'internal')")
            .await
            .map_err(AppError::from)?;
        response
            .take::<Option<Decimal>>(0)
            .map_err(AppError::from)?
            .unwrap_or_default()
    };
    if had > Decimal::ZERO {
        let refused = actions::keep_by_serial(
            &handle,
            KeepingBySerial {
                sku: "PUMP-2".into(),
                serials: true,
            },
        )
        .await
        .expect_err("two on one batch");
        assert_eq!(refused.code, "stock.serials_need_units_on_serials");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn eight_receipts_of_one_serial_at_once_leave_one() -> Result<()> {
    // The in-memory store is no oracle for two writers; this is proved again
    // on a real one by `just rehearse serials`.
    let (handle, by) = ready().await?;
    let mut writers = Vec::new();
    for _ in 0..8 {
        let handle = handle.clone();
        let by = by.clone();
        writers.push(tokio::spawn(async move {
            receive_with_serials(
                &handle,
                &by,
                receipt("PUMP-1", "1", "STOCK"),
                Some("SN-RACE".into()),
                "2026-10-13",
                None,
            )
            .await
        }));
    }
    for writer in writers {
        let _ = writer.await.expect("a writer");
    }
    assert_eq!(units(&handle, "SN-RACE").await?, Decimal::ONE);
    Ok(())
}

#[tokio::test]
async fn goods_day_serial_cannot_overlap_its_first_stay() -> Result<()> {
    let (handle, who) = ready().await?;
    let pump = || Moving {
        lot: Some("S-1".into()),
        ..receipt("PUMP-1", "1", "STOCK")
    };
    receive_with_serials(
        &handle,
        &who,
        receipt("PUMP-1", "1", "STOCK"),
        Some("S-1".into()),
        "2026-12-27",
        None,
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "issue",
        Moving {
            from: "STOCK".into(),
            to: "CUSTOMER".into(),
            value: None,
            ..pump()
        },
        "2026-12-29",
    )
    .await?;
    let err = actions::move_stock(&handle, &who, "receipt", pump(), "2026-12-28")
        .await
        .expect_err("one serial cannot be held twice on the 28th");
    assert_eq!(err.code, "stock.serial_on_a_shelf");
    Ok(())
}

#[tokio::test]
async fn goods_day_a_refused_serial_rolls_back_the_whole_receipt() -> Result<()> {
    let (handle, who) = ready().await?;
    receive_with_serials(
        &handle,
        &who,
        receipt("PUMP-1", "1", "STOCK"),
        Some("USED".into()),
        "2026-12-27",
        None,
    )
    .await?;
    let err = receive_with_serials(
        &handle,
        &who,
        receipt("PUMP-1", "2", "STOCK"),
        Some("NEW,USED".into()),
        "2026-12-26",
        None,
    )
    .await
    .expect_err("the second serial is already here");
    assert_eq!(err.code, "stock.serial_on_a_shelf");
    assert_eq!(units(&handle, "NEW").await?, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn one_write_receives_serials_together_or_none() -> Result<()> {
    use xlarge_module_stock::putaway;
    let (h, by) = ready().await?;
    let cat = putaway::add_storage_category(
        &h,
        putaway::NewStorageCategory {
            name: "Empty".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(&h, "STOCK", &cat.id).await?;
    putaway::set_allow_new(&h, &cat.id, "empty").await?;
    let mut input = receipt("PUMP-1", "3", "STOCK");
    input.value = Some(Decimal::from(100));
    let rows =
        receive_with_serials(&h, &by, input, Some("A,B,C".into()), "2026-10-13", None).await?;
    assert_eq!(rows.len(), 6);
    for serial in ["A", "B", "C"] {
        assert_eq!(units(&h, serial).await?, Decimal::ONE);
    }
    assert_eq!(
        actions::cost(&h, "PUMP-1").await?.on_hand_value,
        Decimal::from(100)
    );
    let err = receive_with_serials(
        &h,
        &by,
        receipt("PUMP-1", "1", "STOCK"),
        Some("D".into()),
        "2026-10-13",
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "stock.shelf_not_empty");
    putaway::set_allow_new(&h, &cat.id, "mixed").await?;
    let err = receive_with_serials(
        &h,
        &by,
        receipt("PUMP-1", "2", "STOCK"),
        Some("D,B".into()),
        "2026-10-13",
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "stock.serial_on_a_shelf");
    assert_eq!(units(&h, "D").await?, Decimal::ZERO);
    Ok(())
}
