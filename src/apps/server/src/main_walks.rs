//! The walks of the command line, the boot and the admin commands (they lived in
//! `main.rs` until spec 087): provisioning, restoring, migrating, takeouts.
#![cfg(test)]

use super::*;

mod old_rows;
mod operator;
mod provisioning;
mod restoring;
mod schemas;
mod surrealdb_3_3_5;
mod takeout_files;

// ─────────────────────── from the previous phase ───────────────────────

/// The workspace schema as it stood when phase 1 closed and phase 2 was
/// approved (commit 41bb60b), kept as a file.
const PHASE_1_TENANT: &str = include_str!("../tests/fixtures/phase-1/tenant.surql");

/// The partners schema without the key a whole name is found by: that key is
/// made by a function the platform's schema has since identity version 111, and
/// a real upgrade brings the platform's schema before any module's. The rest of
/// it is today's.
fn partners_before_the_name_key() -> String {
    let from = xlarge_module_partners::SCHEMA
        .find("DEFINE FIELD OVERWRITE name_key ON partner TYPE")
        .expect("the key");
    let index = "DEFINE INDEX OVERWRITE partner_name_key ON partner FIELDS name_key;";
    let to = xlarge_module_partners::SCHEMA
        .find(index)
        .expect("its index")
        + index.len();
    format!(
        "{}{}",
        &xlarge_module_partners::SCHEMA[..from],
        &xlarge_module_partners::SCHEMA[to..]
    )
}

/// A workspace as a phase-1 server left it: the platform at identity
/// version 3, partners granted and at its first version, an owner who
/// signs in, partners made through the door, and the chain their making
/// wrote. Built with the phase-1 schema and today's code for the rows,
/// which is what an upgrade meets: old tables, rows written by the old
/// build's rules.
async fn a_phase_1_workspace() -> Result<(Db, xlarge_platform::db::Handle)> {
    let db = Db::in_memory().await?;
    let record = tenant::create(&db, acme()).await?;
    let handle = db.tenant(&record.id()?).await?;
    xlarge_platform::schema::apply(&handle, "identity", 3, PHASE_1_TENANT).await?;
    let partners = partners_before_the_name_key();
    xlarge_platform::schema::apply(&handle, "partners", 1, &partners).await?;
    xlarge_platform::entitlement::grant(
        &db,
        "acme",
        "partners",
        Some("community edition".into()),
        None,
    )
    .await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    // Written as the machine: today's sign-in reads today's tables — who
    // keeps an authenticator app (spec 035) — which a phase-1 workspace
    // has not got until it is upgraded.
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let registry = modules::registry()?;
    for name in ["Acme Kimya", "Globex Lab", "Initech"] {
        registry
            .call(&ctx, "partners.create", serde_json::json!({ "name": name }))
            .await?;
    }
    Ok((db, handle))
}

/// What a phase-1 workspace has, to compare after.
async fn partners_of(handle: &xlarge_platform::db::Handle) -> Result<Vec<serde_json::Value>> {
    handle
        .conn()
        .query("SELECT code, name, kind, version, created_at FROM partner ORDER BY code")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// How many of each thing a seed sows are there. The places are the six a
/// workspace is sown with; the place in transit is apart, given on every
/// start to a workspace that lacks it (spec 017).
async fn seeded(handle: &xlarge_platform::db::Handle) -> Result<serde_json::Value> {
    let counts: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "RETURN {
                units: count(SELECT id FROM uom),
                places: count(SELECT id FROM stock_location WHERE kind != 'transit'),
                transit: count(SELECT id FROM stock_location WHERE kind = 'transit'),
                policies: count(SELECT id FROM approval_policy WHERE subject = 'stock.adjustment'),
                expired_alert: count(SELECT id FROM alert_rule WHERE key = 'stock.lot_expired'),
                overdue_alert: count(SELECT id FROM alert_rule WHERE key = 'calibration.overdue'),
                sown: count(SELECT id FROM _seeded)
            }",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(counts.into_iter().next().unwrap_or_default())
}

/// The upgrade itself, the way it happens: a server of this build boots on
/// the workspace and brings it up to date, and the workspace is given the
/// community modules this build carries.
async fn upgraded(db: &Db, handle: &xlarge_platform::db::Handle) -> Result<()> {
    bring_up_to_date(handle).await?;
    grant_community(db, handle, "acme", None).await?;
    Ok(())
}

/// A workspace exactly as the phase-2 build left it: the takeout the last
/// commit of phase 2 (4fd2077) wrote of a workspace it provisioned and
/// used through its own actions — two customers, two products, stock
/// received, a department, a person, an instrument, an owner with a
/// password. Made by that build rather than rebuilt from today's code,
/// because what an upgrade meets is what an old server really wrote.
const PHASE_2_TAKEOUT: &str = include_str!("../tests/fixtures/phase-2/workspace.json");

/// Spec 004: a workspace upgraded from the phase-2 build keeps its rows
/// and its seeds — in place, where a server of this build starts on the
/// old database, and by a restore of the old build's takeout.
#[tokio::test]
async fn a_workspace_from_the_phase_2_build_keeps_its_rows_and_its_seeds() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();

    // In place: the old database as the old server wrote it, and then
    // this build's server starting on it.
    let old = tenant::import(&db, &store, "acme", "Acme Kimya", PHASE_2_TAKEOUT).await?;
    let handle = db.tenant_as_server(&old.id()?).await?;
    let seeds_before = seeded(&handle).await?;
    upgraded(&db, &handle).await?;
    // A restore of the same takeout, the other way an old workspace arrives.
    let (restored, _) = restore(
        &db,
        &store,
        "acme_back",
        "Acme Kimya",
        PHASE_2_TAKEOUT,
        "acme.xlarge",
    )
    .await?;
    let back = db.tenant_as_server(&restored.id()?).await?;

    for (way, handle) in [("in place", &handle), ("restored", &back)] {
        // Every row it had. The third product is the subcontracting fee
        // service, sown when the workspace comes up to this build (spec 178,
        // C27). It is not stock, so the moves stay the two it had.
        let partners = partners_of(handle).await?;
        let codes: Vec<&str> = partners.iter().filter_map(|p| p["code"].as_str()).collect();
        // `co-the` is the partner that is company:the, written when the books
        // come up to date (spec 189). The two customers are the ones it had.
        assert_eq!(codes, ["C-000001", "C-000002", "co-the"], "{way}");
        let counted: Option<serde_json::Value> = handle
            .conn()
            .query(
                "RETURN {
                    products: count(SELECT id FROM product),
                    departments: count(SELECT id FROM departments),
                    employees: count(SELECT id FROM employees),
                    equipment: count(SELECT id FROM equipment),
                    moves: count(SELECT id FROM stock_move)
                }",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        assert_eq!(
            counted.expect("counts"),
            serde_json::json!({ "products": 3, "departments": 1, "employees": 1,
                                "equipment": 1, "moves": 2 }),
            "{way}"
        );
        // Its seeds, once: nothing sown a second time on top of them.
        let seeds = seeded(handle).await?;
        for what in ["units", "places", "policies", "expired_alert"] {
            assert_eq!(seeds[what], seeds_before[what], "{way}: {what} sown again");
        }
        let positions: Option<i64> = handle
            .conn()
            .query("RETURN count(SELECT id FROM positions)")
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        assert_eq!(
            positions,
            Some(13),
            "{way}: the default positions sown again"
        );
        // What it holds, through a list that did not page when it was
        // written: every line given its key on the way up.
        let stock = xlarge_module_stock::actions::on_hand(
            handle,
            xlarge_platform::page::Page::default(),
            Some("P2-ACID"),
        )
        .await?;
        assert_eq!(stock.rows.len(), 1, "{way}: {:?}", stock.rows);
        assert_eq!(stock.rows[0].qty.to_string(), "10", "{way}");
        // Audit AU-2: the next receipt adds to that row. The phase-2 build
        // kept it under `[product, lot, place]`; left there, the receipt's
        // guard wrote a second row under the id the keys name, 15 beside 10.
        let owner: Option<String> = handle
            .conn()
            .query("RETURN (SELECT VALUE record::id(id) FROM app_user WHERE email = 'owner@example.com')[0]")
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        xlarge_module_stock::actions::move_stock(
            handle,
            &owner.expect("the owner"),
            "receipt",
            xlarge_module_stock::model::Moving {
                sku: "P2-ACID".into(),
                lot: None,
                from: "SUPPLIER".into(),
                to: "STOCK".into(),
                qty: "5".parse().expect("a number"),
                unit: None,
                value: None,
                reference: None,
            },
            "2026-12-16",
        )
        .await?;
        let stock = xlarge_module_stock::actions::on_hand(
            handle,
            xlarge_platform::page::Page::default(),
            Some("P2-ACID"),
        )
        .await?;
        assert_eq!(stock.rows.len(), 1, "{way}: {:?}", stock.rows);
        assert_eq!(stock.rows[0].qty.to_string(), "15", "{way}");
        assert_eq!(
            xlarge_module_stock::published::qty_of(handle, "P2-ACID", "STOCK", None)
                .await?
                .to_string(),
            "15",
            "{way}"
        );
        let strays: Option<i64> = handle
            .conn()
            .query(
                "RETURN count(SELECT id FROM stock_on_hand
                    WHERE id != type::record('stock_on_hand',
                        IF owner = NONE THEN [product, variant, lot, location]
                        ELSE [product, variant, lot, location, owner] END))",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        assert_eq!(
            strays,
            Some(0),
            "{way}: rows under an id their keys do not name"
        );
        // The next customer is numbered after the last one it had.
        let next = xlarge_module_partners::actions::create(
            handle,
            serde_json::from_value(serde_json::json!({ "name": "After the upgrade" }))
                .expect("a partner"),
        )
        .await?;
        assert_eq!(next.code, "C-000003", "{way}");
        // Its owner signs in, and its chain is whole.
        identity::sign_in(handle, "owner@example.com", "a long enough password").await?;
        assert!(
            matches!(audit::verify(handle).await?, audit::Verdict::Whole { entries } if entries >= 8),
            "{way}: the chain is not whole"
        );
    }
    Ok(())
}

// Spec 003: the upgrade harness runs the phase-1 schema, then this phase's,
// on a database with data in it.
#[tokio::test]
async fn a_workspace_from_the_previous_phase_takes_this_phase_s_modules_and_keeps_its_rows()
-> Result<()> {
    let (db, handle) = a_phase_1_workspace().await?;
    let before = partners_of(&handle).await?;
    assert_eq!(before.len(), 3, "the phase-1 workspace has its partners");
    let chain_before = match audit::verify(&handle).await? {
        audit::Verdict::Whole { entries } => entries,
        other => panic!("the phase-1 chain was not whole: {other:?}"),
    };

    upgraded(&db, &handle).await?;

    // Every row it had, as it had it. The one added is the partner that is
    // company:the (spec 189), not a customer the workspace already numbered.
    let after = partners_of(&handle).await?;
    let added: Vec<&serde_json::Value> = after
        .iter()
        .filter(|row| !before.iter().any(|old| old["code"] == row["code"]))
        .collect();
    assert_eq!(added.len(), 1, "the company gained its partner");
    assert_eq!(added[0]["code"], "co-the");
    for old in &before {
        // Given the key of its name, a row moves its version by one, as every
        // write of it does (`schema::defaults`). Nothing else of it changes.
        let mut old = old.clone();
        old["version"] = serde_json::json!(old["version"].as_i64().expect("a version") + 1);
        assert!(
            after.contains(&old),
            "a partner changed in the upgrade: {old}"
        );
    }
    // Each has the key its whole name is found by, which it was written without.
    let keyless: Vec<String> = handle
        .conn()
        .query("SELECT VALUE code FROM partner WHERE name_key IN ['', NONE]")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(keyless.is_empty(), "no key after the upgrade: {keyless:?}");
    // The chain still verifies, and holds at least what it held.
    match audit::verify(&handle).await? {
        audit::Verdict::Whole { entries } => assert!(entries >= chain_before),
        other => panic!("the chain broke in the upgrade: {other:?}"),
    }
    // The owner still signs in, with the password they had.
    identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    // Every table this build defines is there, and every module is at the
    // version this build carries.
    let answer: Option<serde_json::Value> = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let info = answer.unwrap_or_default();
    let tables = info["tables"].as_object().cloned().unwrap_or_default();
    for table in [
        "uom",
        "product",
        "stock_move",
        "stock_location",
        "departments",
        "employees",
        "positions",
        "equipment",
        "maintenance_request",
        "calibration",
        "approval_request",
        "import_job",
        "import_row",
    ] {
        assert!(
            tables.contains_key(table),
            "{table} is not there after the upgrade"
        );
    }
    // And the partners made before it can be used by what came after it:
    // a new product, a stock place, a move — the phase-2 world on a
    // phase-1 workspace.
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let registry = modules::registry()?;
    registry
        .call(
            &ctx,
            "products.create",
            serde_json::json!({ "sku": "ACID-1", "name": "Acid", "unit": "KG" }),
        )
        .await?;
    registry
        .call(
            &ctx,
            "stock.receive",
            serde_json::json!({ "sku": "ACID-1", "from": "SUPPLIER", "to": "STOCK", "qty": "5" }),
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn the_seeds_are_there_afterwards_and_are_there_once() -> Result<()> {
    let (db, handle) = a_phase_1_workspace().await?;
    upgraded(&db, &handle).await?;
    let once = seeded(&handle).await?;
    assert_eq!(once["units"], 9, "{once}");
    assert_eq!(once["places"], 6, "{once}");
    assert_eq!(once["transit"], 1, "{once}");
    assert_eq!(once["policies"], 1, "{once}");
    assert_eq!(once["expired_alert"], 1, "{once}");
    assert_eq!(once["overdue_alert"], 1, "{once}");

    // A second boot, and a second grant, sow nothing.
    upgraded(&db, &handle).await?;
    assert_eq!(
        seeded(&handle).await?,
        once,
        "an upgrade run twice sowed twice"
    );

    // And a default somebody deleted on purpose stays deleted: a seed is
    // not a migration, and an upgrade that put it back would be arguing
    // with them. This is what the record of a sown seed is for; the rows
    // a seed writes are idempotent by themselves, so nothing else here
    // would notice that record missing.
    handle
        .conn()
        .query("DELETE uom WHERE code = 'H'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    upgraded(&db, &handle).await?;
    let hours: Vec<String> = handle
        .conn()
        .query("SELECT VALUE code FROM uom WHERE code = 'H'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(
        hours.is_empty(),
        "the upgrade put back a unit somebody deleted"
    );
    Ok(())
}

/// How many tables a workspace's database has. A database that is not
/// there answers with nothing.
pub(crate) async fn tables_in(db: &Db, key: &str) -> usize {
    let looked = db
        .tenant_as_server(&TenantId::parse(key).expect("a key"))
        .await
        .expect("a handle")
        .conn()
        .query("INFO FOR DB")
        .await
        .and_then(|mut answer| {
            let info: Option<serde_json::Value> = answer.take(0)?;
            Ok(info)
        });
    looked.ok().flatten().map_or(0, |info| {
        info["tables"]
            .as_object()
            .map(serde_json::Map::len)
            .unwrap_or_default()
    })
}

fn acme() -> NewTenant {
    NewTenant {
        key: "acme".into(),
        name: "Acme Kimya".into(),
        timezone: None,
        base_currency: None,
        state: None,
    }
}

/// A takeout with the given lines added to its database export. Its first
/// line is JSON carrying the database's own export under `rows`; the files
/// follow it, a line each (spec 012).
async fn a_takeout_with(db: &Db, store: &Store, extra: &str) -> Result<String> {
    let text = tenant::export(db, store, "acme").await?;
    let (first, files) = text.split_once('\n').expect("a first line");
    let mut takeout: serde_json::Value = serde_json::from_str(first).expect("JSON");
    let rows = takeout["rows"].as_str().expect("rows").to_string();
    takeout["rows"] = serde_json::Value::String(format!("{rows}\n{extra}\n"));
    Ok(format!("{takeout}\n{files}"))
}

/// A workspace with a product and the six places, and a keeper.
async fn a_stocked_workspace(db: &Db) -> Result<String> {
    provision(db, acme()).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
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
    Ok(keeper.id)
}

fn one(from: &str, to: &str, qty: &str) -> xlarge_module_stock::model::Moving {
    xlarge_module_stock::model::Moving {
        sku: "ACID-1".into(),
        lot: None,
        from: from.into(),
        to: to.into(),
        qty: qty.parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    }
}
