//! The walks of the schemas and the seeds: applied again, waiting for their module, following what it depends on.
#![cfg(test)]

use super::*;

/// Applying every schema file again, over a workspace in use, changes
/// nothing a person or a rule relies on.
///
/// The fact both schema fixes rest on. A schema change used to reach a
/// workspace only when somebody raised its module's number, and nobody ever
/// had: `products` changed three times and `stock` several, all at version
/// 1, so every workspace older than the change ran the old rules. The fix
/// re-applies a file whenever its text changes — and a restored takeout
/// re-applies all of them — which is only safe if a file applied twice
/// leaves the rows, the counters and the other modules' additions exactly
/// where they were. Measured here rather than assumed from `OVERWRITE`.
#[tokio::test]
async fn applying_every_schema_again_keeps_rows_extensions_and_counters() -> Result<()> {
    let db = Db::in_memory().await?;
    let (tenant, _) = provision(&db, acme()).await?;
    let handle = db.tenant(&tenant.id()?).await?;
    let keeper = identity::create_user(
        &handle,
        identity::NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: identity::Role::Operator,
            password: None,
        },
    )
    .await?;

    // A workspace in use: partners numbered by a sequence, a product kept in
    // batches (a field stock adds to products' table), a batch, stock.
    let partner = |name: &str| xlarge_module_partners::model::NewPartner {
        code: None,
        name: name.into(),
        kind: xlarge_module_partners::model::Kind::Customer,
        tax_number: None,
        email: None,
        phone: None,
        address: None,
        city: None,
        ..xlarge_module_partners::model::NewPartner::default()
    };
    let first = xlarge_module_partners::actions::create(&handle, partner("First")).await?;
    let second = xlarge_module_partners::actions::create(&handle, partner("Second")).await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID-1".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    xlarge_module_stock::actions::seed_locations(&handle).await?;
    handle
        .conn()
        .query("UPDATE product SET stock_lot_tracked = true, version += 1")
        .await?
        .check()?;
    let moving = |from: &str, to: &str, qty: &str| xlarge_module_stock::model::Moving {
        sku: "ACID-1".into(),
        lot: Some("L-1".into()),
        from: from.into(),
        to: to.into(),
        qty: qty.parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    };
    xlarge_module_stock::actions::find_or_create_lot(
        &handle,
        xlarge_module_stock::model::NewLot {
            sku: "ACID-1".into(),
            code: "L-1".into(),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &handle,
        &keeper.id,
        "receipt",
        moving("SUPPLIER", "STOCK", "10"),
        "2026-09-18",
    )
    .await?;

    // Everything applied again, as a changed file or a restore would.
    handle
        .conn()
        .query(format!("DELETE {}", xlarge_platform::schema::VERSION_TABLE))
        .await?
        .check()?;
    let applied = bring_up_to_date(&handle).await?;
    assert!(
        applied > modules::manifests()?.len(),
        "only {applied} files were applied again; this measured nothing"
    );

    // The rows are there.
    let count = |table: &'static str| {
        let handle = handle.clone();
        async move {
            let rows: Vec<serde_json::Value> = handle
                .conn()
                .query(format!("SELECT count() AS n FROM {table} GROUP ALL"))
                .await?
                .take(0)?;
            Result::Ok(rows.first().and_then(|r| r["n"].as_u64()).unwrap_or(0))
        }
    };
    // The two this test wrote, plus the partner that is company:the (spec
    // 189). Bringing the books up to date does not write a second one.
    assert_eq!(count("partner").await?, 3);
    // The product this test wrote, plus the subcontracting fee service the
    // module sows (spec 178, C27). A service is not a second copy of ACID-1.
    assert_eq!(count("product").await?, 2);
    assert_eq!(count("stock_move").await?, 2);

    // Another module's field on the owner's table survived the owner's
    // `DEFINE TABLE OVERWRITE`, value and all.
    let tracked: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE stock_lot_tracked FROM product WHERE sku = 'ACID-1'")
        .await?
        .take(0)?;
    assert_eq!(
        tracked,
        vec![serde_json::json!(true)],
        "stock's extension lost its value"
    );

    // The sequence carries on rather than starting again: a repeated code
    // would be two partners one number.
    let third = xlarge_module_partners::actions::create(&handle, partner("Third")).await?;
    assert!(
        ![first.code.as_str(), second.code.as_str()].contains(&third.code.as_str()),
        "the partner number started again: {} after {} and {}",
        third.code,
        first.code,
        second.code
    );

    // The rules still refuse: the ledger's own guard, and the event stock
    // put on products' table.
    let short = xlarge_module_stock::actions::move_stock(
        &handle,
        &keeper.id,
        "issue",
        moving("STOCK", "PRODUCTION", "11"),
        "2026-09-18",
    )
    .await
    .expect_err("the guard stopped refusing after the schema was applied again");
    assert_eq!(short.code, "stock.lot_would_go_negative");
    let frozen = handle
        .conn()
        .query(
            "UPDATE product SET unit = (SELECT VALUE id FROM uom WHERE code = 'G')[0], \
             version += 1",
        )
        .await?
        .check();
    let frozen = xlarge_platform::AppError::from(
        frozen.expect_err("the unit freeze stock added to products' table was lost"),
    );
    assert_eq!(
        frozen.code, "stock.unit_is_frozen_once_it_has_moved",
        "refused, but not by the freeze: {frozen:?}"
    );
    Ok(())
}

#[tokio::test]
async fn what_a_module_adds_to_another_module_s_tables_is_applied_in_its_own_pass() -> Result<()> {
    // Two passes, not one: an addition has to land after the owner's
    // `DEFINE TABLE OVERWRITE`, and in a single pass a module earlier in
    // the list would be adding to a table that does not exist yet. This is
    // the test that says the second pass ran at all — every module has an
    // `extends.surql` and every one of them gets a version row of its own,
    // separate from its schema's, so an addition can move without the
    // module's own schema moving.
    let db = Db::in_memory().await?;
    let (record, _) = provision_as(&db, acme(), Some("cafe"), None).await?;
    let handle = db.tenant(&record.id()?).await?;

    let applied: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT module FROM _schema_version ORDER BY module")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let modules: Vec<&str> = applied
        .iter()
        .filter_map(|row| row["module"].as_str())
        .collect();

    // Spec 154: only the modules this workspace was given. Acme is a café,
    // so its kind's modules and what they need; manufacturing stays off
    // until it is turned on.
    let granted: std::collections::BTreeSet<String> =
        xlarge_platform::entitlement::list(&db, "acme")
            .await?
            .into_iter()
            .filter(|row| row.is_live())
            .map(|row| row.module)
            .collect();
    assert!(
        granted.contains("partners") && !granted.contains("manufacturing"),
        "acme makes nothing, so this would not measure tables waiting"
    );
    for manifest in modules::manifests()? {
        if !granted.contains(&manifest.key) {
            assert!(
                !modules.contains(&manifest.key.as_str()),
                "{} was never given to this workspace and still had its schema applied",
                manifest.key
            );
            continue;
        }
        assert!(
            modules.contains(&manifest.key.as_str()),
            "{} never had its own schema applied",
            manifest.key
        );
        assert!(
            modules.contains(&format!("{}__extends", manifest.key).as_str()),
            "{} never had its extends.surql applied; the second pass did not run",
            manifest.key
        );
    }
    Ok(())
}

/// A module's tables wait until the workspace turns that module on (spec 154).
/// One database per workspace stays.
#[tokio::test]
async fn a_module_s_tables_wait_until_it_is_turned_on() -> Result<()> {
    let db = Db::in_memory().await?;
    let (record, _) = provision_as(&db, acme(), Some("cafe"), None).await?;
    let handle = db.tenant_as_server(&record.id()?).await?;
    assert_eq!(handle.database(), "t_acme");

    let tables =
        async |handle: &xlarge_platform::db::Handle| -> Result<std::collections::BTreeSet<String>> {
            let info: Option<serde_json::Value> = handle
                .conn()
                .query("INFO FOR DB")
                .await
                .map_err(AppError::from)?
                .take(0)
                .map_err(AppError::from)?;
            Ok(info
                .as_ref()
                .and_then(|info| info["tables"].as_object())
                .map(|tables| tables.keys().cloned().collect())
                .unwrap_or_default())
        };

    let before = tables(&handle).await?;
    assert!(before.contains("partner"), "partners is given to a café");
    assert!(
        !before.contains("mfg_order"),
        "a café makes nothing, and manufacturing's tables were defined before it was turned on"
    );

    let manifests = modules::manifests()?;
    for key in crate::workspace::given(&manifests, &["manufacturing".into()]) {
        assert!(modules::enable(&handle, &key).await?);
    }
    let after = tables(&handle).await?;
    assert!(
        after.contains("mfg_order"),
        "turning manufacturing on did not define its tables"
    );
    assert_eq!(handle.database(), "t_acme");
    Ok(())
}

/// Every seed in this build can be sown twice and leave the same rows.
///
/// `seed::once` runs the body and *then* writes the note, with no
/// transaction around the pair — it cannot have one, because the body is an
/// arbitrary closure. So a process killed between the two is asked again on
/// the next grant, on top of rows it already wrote; and two grants arriving
/// together can both pass `already` and both sow.
///
/// Both are survivable only because a seed is written to be idempotent, and
/// this is what makes that a requirement rather than an accident. The
/// `_seeded` note is deleted between the two runs, which is exactly the
/// state a half-written seed leaves behind.
#[tokio::test]
async fn a_seed_sown_twice_leaves_the_same_rows() -> Result<()> {
    let db = Db::in_memory().await?;
    let (record, _) = provision(&db, acme()).await?;
    let handle = db.tenant(&record.id()?).await?;

    let count = async |table: &str| -> Result<usize> {
        let mut response = handle
            .conn()
            .query(format!("SELECT count() AS rows FROM {table} GROUP ALL"))
            .await
            .map_err(AppError::from)?;
        let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
        Ok(rows
            .first()
            .and_then(|row| row["rows"].as_u64())
            .unwrap_or(0) as usize)
    };

    // Every module that sows anything. `uom` is the one today; the walk is
    // over the build rather than over a list, so the next one is covered by
    // existing rather than by somebody remembering.
    let sowing: Vec<String> = modules::manifests()?
        .into_iter()
        .filter(|manifest| !manifest.extends.seeds.is_empty())
        .map(|manifest| manifest.key)
        .collect();
    assert!(
        !sowing.is_empty(),
        "no module in this build sows anything, so this test proves nothing"
    );

    // Every table's row count, not the table named after the module: a
    // seed sows wherever its rows belong (employees sows positions), and a
    // guess at the table is a test that passes on the wrong one. The note
    // table itself is left out; deleting a note is the point.
    let snapshot = async || -> Result<std::collections::BTreeMap<String, usize>> {
        let mut response = handle
            .conn()
            .query("INFO FOR DB")
            .await
            .map_err(AppError::from)?;
        let info: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
        let tables: Vec<String> = info
            .as_ref()
            .and_then(|info| info["tables"].as_object())
            .map(|tables| tables.keys().cloned().collect())
            .unwrap_or_default();
        let mut counts = std::collections::BTreeMap::new();
        for table in tables {
            if table != xlarge_platform::seed::SEEDED_TABLE {
                let rows = count(&table).await?;
                counts.insert(table, rows);
            }
        }
        Ok(counts)
    };

    for key in sowing {
        // Sown once first, as a grant does: a module a new workspace is not
        // given (a vertical's own) has sown nothing yet.
        modules::enable(&handle, &key).await?;
        let after_one = snapshot().await?;
        assert!(
            after_one.values().any(|rows| *rows > 0),
            "{key}: the workspace is empty, so this proves nothing"
        );

        // The state a seed killed half way leaves: its rows, and no note.
        handle
            .conn()
            .query("DELETE _seeded WHERE module = $module")
            .bind(("module", key.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;

        modules::enable(&handle, &key).await?;
        assert_eq!(
            snapshot().await?,
            after_one,
            "{key}'s seed wrote something the second time it ran. A seed is asked again \
             after a process dies between its body and its note, and after two grants \
             arrive together, so every row it writes has to be guarded"
        );
    }
    Ok(())
}

#[tokio::test]
async fn enabling_a_module_on_a_workspace_that_predates_it_brings_its_tables_and_its_seed()
-> Result<()> {
    // A workspace made before a module existed does not have it. Granting
    // used to write one row in the platform's database and touch the
    // workspace's not at all, so the module's actions were unlocked and the
    // table behind them was empty — or, for a workspace older than the
    // module's schema, not there at all.
    let db = Db::in_memory().await?;
    let (record, _) = provision(&db, acme()).await?;
    let handle = db.tenant(&record.id()?).await?;

    // Take the workspace back to before uom existed: its table, the record
    // of its schema version, the record of what it adds to other modules'
    // tables, and the note saying its seed was sown. All four, because a
    // workspace that never had the module has none of them — and leaving
    // any of them behind makes the step it belongs to a no-op and the test
    // pass for the wrong reason. The comment said "all three" and left the
    // `uom__extends` row in place, so the extension half of `enable` was
    // never actually exercised here.
    handle
        .conn()
        .query(
            "REMOVE TABLE IF EXISTS uom;
             DELETE _schema_version WHERE module = 'uom';
             DELETE _schema_version WHERE module = 'uom__extends';
             DELETE _seeded WHERE module = 'uom'",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    assert!(
        modules::enable(&handle, "uom").await?,
        "this build carries uom"
    );

    let units: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code FROM uom ORDER BY code")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(units.len(), 9, "the nine default units are not there");
    assert!(
        units.iter().any(|row| row["code"] == "KG"),
        "the seed wrote something else"
    );
    Ok(())
}

#[tokio::test]
async fn enabling_it_again_inserts_nothing() -> Result<()> {
    // A seed is not a migration: it is written once and then belongs to the
    // workspace. Somebody who deletes a default unit deleted it on purpose,
    // and a grant that put it back would be arguing with them.
    let db = Db::in_memory().await?;
    let (record, _) = provision(&db, acme()).await?;
    let handle = db.tenant(&record.id()?).await?;

    let count = |handle: xlarge_platform::db::Handle| async move {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query("SELECT code FROM uom")
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok::<usize, AppError>(rows.len())
    };
    assert_eq!(
        count(handle.clone()).await?,
        9,
        "provisioning sows the seed"
    );

    handle
        .conn()
        .query("DELETE uom WHERE code = 'TON'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert_eq!(count(handle.clone()).await?, 8);

    modules::enable(&handle, "uom").await?;
    assert_eq!(
        count(handle.clone()).await?,
        8,
        "a second grant put back a unit somebody had removed"
    );

    assert!(
        !modules::enable(&handle, "no_such_module").await?,
        "a grant for a name this build does not carry must say so"
    );
    Ok(())
}

/// An event this build no longer defines leaves a live workspace on the
/// next boot, not only on a restore.
#[tokio::test]
async fn an_event_this_build_no_longer_defines_goes_at_the_next_boot() -> Result<()> {
    let db = Db::in_memory().await?;
    let keeper = a_stocked_workspace(&db).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    // What an older release left: named for stock, gone from its files.
    handle
        .conn()
        .query("DEFINE EVENT OVERWRITE stock_left_by_an_older_release ON TABLE stock_move WHEN true THEN { THROW 'an old rule' };")
        .await?
        .check()?;
    bring_up_to_date(&handle).await?;
    xlarge_module_stock::actions::move_stock(
        &handle,
        &keeper,
        "receipt",
        one("SUPPLIER", "STOCK", "1"),
        "2026-09-18",
    )
    .await?;

    // And one another edition added, named for a module this build does
    // not carry, is that edition's to judge.
    handle
        .conn()
        .query("DEFINE EVENT OVERWRITE fleet_watches_moves ON TABLE stock_move WHEN false THEN {};")
        .await?
        .check()?;
    bring_up_to_date(&handle).await?;
    let about: Option<serde_json::Value> = handle
        .conn()
        .query("INFO FOR TABLE stock_move")
        .await?
        .take(0)?;
    assert!(
        about.unwrap_or_default()["events"]
            .get("fleet_watches_moves")
            .is_some()
    );
    Ok(())
}

type WarningFields = Vec<(String, String)>;

/// Capture WARN events emitted while `future` runs on this test thread.
async fn warnings_during<F, T>(future: F) -> (T, Vec<WarningFields>)
where
    F: std::future::Future<Output = T>,
{
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::SubscriberExt;

    #[derive(Default)]
    struct Fields(WarningFields);

    impl tracing::field::Visit for Fields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0
                .push((field.name().to_string(), format!("{value:?}")));
        }
    }

    struct Warnings(Arc<Mutex<Vec<WarningFields>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Warnings {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if *event.metadata().level() != tracing::Level::WARN {
                return;
            }
            let mut fields = Fields::default();
            event.record(&mut fields);
            if let Ok(mut list) = self.0.lock() {
                list.push(fields.0);
            }
        }
    }

    let captured = Arc::new(Mutex::new(Vec::new()));
    let dispatch =
        tracing::Dispatch::new(tracing_subscriber::registry().with(Warnings(captured.clone())));
    let guard = tracing::dispatcher::set_default(&dispatch);
    let outcome = future.await;
    drop(guard);
    tracing::callsite::rebuild_interest_cache();
    let warnings = captured.lock().expect("captured warnings").clone();
    (outcome, warnings)
}

async fn table_events(handle: &xlarge_platform::db::Handle, table: &str) -> Result<Vec<String>> {
    let about: Option<serde_json::Value> = handle
        .conn()
        .query(format!("INFO FOR TABLE {table}"))
        .await?
        .take(0)?;
    Ok(about
        .unwrap_or_default()
        .get("events")
        .and_then(serde_json::Value::as_object)
        .map(|events| events.keys().cloned().collect())
        .unwrap_or_default())
}

/// A rollback to an older server build never removes a guard that a newer
/// module schema defined — on the module's own tables or on another module's —
/// and logs one warning naming the module and both versions.
#[tokio::test]
async fn a_newer_module_schema_keeps_its_events_at_boot_and_logs_one_warning() -> Result<()> {
    let db = Db::in_memory().await?;
    let keeper = a_stocked_workspace(&db).await?;
    let handle = db.tenant_as_server(&TenantId::parse("acme")?).await?;

    let stock_build = xlarge_module_stock::manifest()?.schema_version;
    let stock_stored = stock_build + 1;
    let partners_build = xlarge_module_partners::manifest()?.schema_version;
    let partners_stored = partners_build + 1;

    // Simulate a workspace upgraded by a newer build for `stock` and
    // `partners`, while `uom` stays at this build's version.
    handle
        .conn()
        .query(
            "UPDATE _schema_version:stock SET version = $stock_stored;
             UPDATE _schema_version:partners SET version = $partners_stored;
             DEFINE EVENT OVERWRITE stock_move_newer_guard ON TABLE stock_move
                 WHEN true THEN { THROW '{\"code\":\"stock.newer_guard\"}' };
             DEFINE EVENT OVERWRITE stock_transfer_newer_guard ON TABLE stock_transfer
                 WHEN false THEN {};
             DEFINE EVENT OVERWRITE stock_newer_product_guard ON TABLE product
                 WHEN false THEN {};
             DEFINE EVENT OVERWRITE partner_newer_guard ON TABLE partner
                 WHEN false THEN {};
             DEFINE EVENT OVERWRITE uom_old_rule ON TABLE uom
                 WHEN false THEN {};",
        )
        .bind(("stock_stored", stock_stored))
        .bind(("partners_stored", partners_stored))
        .await?
        .check()?;

    let (booted, warnings) = warnings_during(bring_up_to_date(&handle)).await;
    booted?;

    // Every event of the newer `stock` schema survives — both on its own
    // tables and on `product` (whose own module `products` is not newer).
    let move_events = table_events(&handle, "stock_move").await?;
    assert!(
        move_events.iter().any(|e| e == "stock_move_newer_guard"),
        "a newer stock event on stock_move was removed at boot: {move_events:?}"
    );
    let transfer_events = table_events(&handle, "stock_transfer").await?;
    assert!(
        transfer_events
            .iter()
            .any(|e| e == "stock_transfer_newer_guard"),
        "a newer stock event on stock_transfer was removed at boot: {transfer_events:?}"
    );
    let product_events = table_events(&handle, "product").await?;
    assert!(
        product_events
            .iter()
            .any(|e| e == "stock_newer_product_guard"),
        "a newer stock event on product was removed at boot: {product_events:?}"
    );
    // And the surviving guard still fires on writes.
    let refused = xlarge_module_stock::actions::move_stock(
        &handle,
        &keeper,
        "receipt",
        one("SUPPLIER", "STOCK", "1"),
        "2026-09-18",
    )
    .await
    .expect_err("the newer stock guard stopped refusing after boot");
    assert_eq!(refused.code, "stock.newer_guard");

    // A newer module whose table name does not carry the module key
    // (`partner` under `partners`) keeps its events too.
    let partner_events = table_events(&handle, "partner").await?;
    assert!(
        partner_events.iter().any(|e| e == "partner_newer_guard"),
        "a newer partners event on partner was removed at boot: {partner_events:?}"
    );

    // A module at this build's version still drops events this build no longer
    // defines.
    let uom_events = table_events(&handle, "uom").await?;
    assert!(
        !uom_events.iter().any(|e| e == "uom_old_rule"),
        "an obsolete event on a current-version module was not removed: {uom_events:?}"
    );

    // Exactly one warning per newer module, naming the module and both versions.
    let matching = |module: &str, stored: u32, build: u32| {
        warnings
            .iter()
            .filter(|fields| {
                let has = |needle: &str| {
                    fields
                        .iter()
                        .any(|(_, v)| v.trim_matches('"') == needle || v.contains(needle))
                };
                has(module) && has(&stored.to_string()) && has(&build.to_string())
            })
            .count()
    };
    assert_eq!(
        matching("stock", stock_stored, stock_build),
        1,
        "expected one warning naming stock and both versions ({stock_stored}, {stock_build}): {warnings:?}"
    );
    assert_eq!(
        matching("partners", partners_stored, partners_build),
        1,
        "expected one warning naming partners and both versions ({partners_stored}, {partners_build}): {warnings:?}"
    );
    Ok(())
}

/// By the same rule, a workspace whose stored platform (`identity`) schema is
/// newer than this build's keeps its platform table events, functions and
/// parameters at boot, and logs one warning naming `identity` and both
/// versions.
#[tokio::test]
async fn a_newer_platform_schema_keeps_its_tables_functions_and_params_at_boot() -> Result<()> {
    let db = Db::in_memory().await?;
    provision(&db, acme()).await?;
    let handle = db.tenant_as_server(&TenantId::parse("acme")?).await?;

    let build = identity::SCHEMA_VERSION;
    let stored = build + 1;
    handle
        .conn()
        .query(
            "UPDATE _schema_version:identity SET version = $stored;
             DEFINE EVENT OVERWRITE app_user_newer_guard ON TABLE app_user
                 WHEN false THEN {};
             DEFINE FUNCTION OVERWRITE fn::newer_platform_helper() { RETURN 1; };
             DEFINE PARAM OVERWRITE $newer_platform_param VALUE 1;
             DEFINE EVENT OVERWRITE uom_old_rule ON TABLE uom
                 WHEN false THEN {};",
        )
        .bind(("stored", stored))
        .await?
        .check()?;

    let (booted, warnings) = warnings_during(bring_up_to_date(&handle)).await;
    booted?;

    let user_events = table_events(&handle, "app_user").await?;
    assert!(
        user_events.iter().any(|e| e == "app_user_newer_guard"),
        "a newer platform event on app_user was removed at boot: {user_events:?}"
    );
    handle
        .conn()
        .query("RETURN fn::newer_platform_helper()")
        .await?
        .check()?;
    let param: Vec<serde_json::Value> = handle
        .conn()
        .query("RETURN $newer_platform_param")
        .await?
        .take(0)?;
    assert_eq!(
        param,
        vec![serde_json::json!(1)],
        "a newer platform param was removed at boot"
    );

    // Current-version modules still have obsolete events removed.
    let uom_events = table_events(&handle, "uom").await?;
    assert!(
        !uom_events.iter().any(|e| e == "uom_old_rule"),
        "an obsolete event on a current-version module was not removed: {uom_events:?}"
    );

    let count = warnings
        .iter()
        .filter(|fields| {
            let has = |needle: &str| {
                fields
                    .iter()
                    .any(|(_, v)| v.trim_matches('"') == needle || v.contains(needle))
            };
            has("identity") && has(&stored.to_string()) && has(&build.to_string())
        })
        .count();
    assert_eq!(
        count, 1,
        "expected one warning naming identity and both versions ({stored}, {build}): {warnings:?}"
    );
    Ok(())
}

/// A module is granted after what it depends on, and what something
/// granted depends on cannot be taken away from under it.
#[tokio::test]
async fn granting_and_revoking_follow_what_a_module_depends_on() -> Result<()> {
    let db = Db::in_memory().await?;
    provision(&db, acme()).await?;
    // Every community module is granted at provisioning, in the build's
    // order — which is a dependency order.
    //
    // Shown on a pair with exactly one dependent: calibration needs
    // equipment, and nothing granted needs calibration.
    let refused = nothing_granted_needs(&db, "acme", "equipment")
        .await
        .expect_err("equipment was revoked from under calibration");
    assert_eq!(refused.code, "entitlement.needed_by");
    assert_eq!(
        refused.params.get("by").map(String::as_str),
        Some("calibration")
    );

    // Calibration goes first. Then equipment may go; and then calibration
    // cannot come back until equipment does.
    nothing_granted_needs(&db, "acme", "calibration").await?;
    entitlement::revoke(&db, "acme", "calibration").await?;
    nothing_granted_needs(&db, "acme", "equipment").await?;
    entitlement::revoke(&db, "acme", "equipment").await?;
    let refused = dependencies_are_granted(&db, "acme", "calibration")
        .await
        .expect_err("calibration was granted without equipment");
    assert_eq!(refused.code, "entitlement.needs_dependency");
    assert_eq!(
        refused.params.get("needs").map(String::as_str),
        Some("equipment")
    );
    entitlement::grant(&db, "acme", "equipment", None, None).await?;
    dependencies_are_granted(&db, "acme", "calibration").await?;

    // And a module with two dependents is held by either: products is
    // still needed with stock gone, because sales and the rest need it as
    // well.
    entitlement::revoke(&db, "acme", "stock").await?;
    let refused = nothing_granted_needs(&db, "acme", "products")
        .await
        .expect_err("products was revoked from under what still needs it");
    assert_eq!(refused.code, "entitlement.needed_by");
    let by = refused.params.get("by").cloned().unwrap_or_default();
    assert_ne!(by, "stock", "a revoked module still held products");
    assert!(
        modules::manifests()?
            .iter()
            .any(|m| m.key == by && m.depends_on.iter().any(|d| d == "products")),
        "{by} does not need products"
    );
    Ok(())
}

#[tokio::test]
async fn schema_apply_waits_for_the_index_and_its_version() -> Result<()> {
    let (db, handle) = a_phase_1_workspace().await?;
    xlarge_platform::schema::one_shot(schema_command(&db, Some("acme".into()), false)).await?;
    let info: Vec<serde_json::Value> = handle
        .conn()
        .query("INFO FOR INDEX audit_subject ON audit")
        .await?
        .take(0)?;
    assert_eq!(info[0]["building"]["status"], "ready");
    assert_eq!(
        xlarge_platform::schema::current_version(&handle, "identity").await?,
        Some(identity::SCHEMA_VERSION)
    );
    Ok(())
}
