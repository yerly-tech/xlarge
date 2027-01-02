//! The walks of restoring a takeout: what comes back, and what a takeout cannot bring with it.
#![cfg(test)]

use super::*;

#[tokio::test]
async fn a_move_keeps_campaigns_switched_on_beyond_the_kind() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision_as(&db, acme(), Some("cafe"), None).await?;
    assert!(!entitlement::live(&db, "acme").await?.contains("campaigns"));
    let ctx = Ctx::system(&db, &store, "acme").await?;
    modules::registry()?
        .call(
            &ctx,
            "workspace.switch_on",
            serde_json::json!({"id": "campaigns"}),
        )
        .await?;
    assert!(entitlement::live(&db, "acme").await?.contains("campaigns"));
    let takeout = tenant::export(&db, &store, "acme").await?;

    let new_db = Db::in_memory().await?;
    let (_, not_granted) = restore(
        &new_db,
        &Store::in_memory(),
        "acme",
        "Acme",
        &takeout,
        "move",
    )
    .await?;
    let granted = entitlement::live(&new_db, "acme").await?;
    assert!(granted.contains("campaigns"));
    assert!(granted.contains("pos"));
    assert!(!granted.contains("manufacturing"));
    assert!(not_granted.is_empty(), "{not_granted:?}");
    Ok(())
}

#[tokio::test]
async fn a_restored_workspace_can_use_what_the_original_could() -> Result<()> {
    // The README's rehearsal ends with signing in to the restored workspace
    // and opening a screen. Every module screen was refused there, because
    // what a workspace may use is not in its takeout.
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    let registry = modules::registry()?;
    let ctx = Ctx::system(&db, &store, "acme").await?;
    registry
        .call(
            &ctx,
            "partners.create",
            serde_json::json!({ "name": "Kept" }),
        )
        .await?;

    let takeout = tenant::export(&db, &store, "acme").await?;
    let (restored, not_granted) = restore(
        &db,
        &store,
        "acme_restored",
        "Acme",
        &takeout,
        "acme.xlarge",
    )
    .await?;
    assert!(
        not_granted.is_empty(),
        "this build carries community modules only"
    );

    let ctx = Ctx::system(&db, &store, &restored.key).await?;
    let listed = registry
        .call(&ctx, "partners.list", serde_json::json!({}))
        .await?;
    assert_eq!(listed["rows"][0]["name"], "Kept");

    // And the chain says it was restored, and from what.
    let head = audit::head(ctx.handle()).await?.expect("an entry");
    assert_eq!(head.action, "tenant.import");
    assert!(audit::verify(ctx.handle()).await?.is_whole());
    Ok(())
}

/// A restored workspace runs this build's rules, not the ones its takeout
/// carried.
///
/// A takeout is the workspace's data **and** its definitions: every table,
/// field, event and function it had, written out as `DEFINE` statements
/// and replayed on restore. And it carries `_schema_version`, the record
/// that says which files this workspace has already taken — so the step
/// after the replay, which brings a workspace up to date, found it up to
/// date and applied nothing. Whatever rules the file said, the workspace
/// kept: an older build's, or one somebody edited. Found by the design
/// review of contract rule 10, 2026-09-18.
///
/// Here the never-negative guard is edited to `WHEN false` in the file,
/// which is one line in a text editor.
#[tokio::test]
async fn a_restored_takeout_runs_this_builds_rules_not_the_ones_it_carried() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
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
    let moving = |from: &str, to: &str, qty: &str| xlarge_module_stock::model::Moving {
        sku: "ACID-1".into(),
        lot: None,
        from: from.into(),
        to: to.into(),
        qty: qty.parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    };
    xlarge_module_stock::actions::move_stock(
        &handle,
        &keeper.id,
        "receipt",
        moving("SUPPLIER", "STOCK", "5"),
        "2026-09-18",
    )
    .await?;

    // One line edited in the file: the guard never fires.
    let takeout = tenant::export(&db, &store, "acme").await?;
    let guard = takeout
        .find("DEFINE EVENT stock_move_guard")
        .expect("the takeout carries the guard");
    let when = guard + takeout[guard..].find(" WHEN ").expect("a WHEN") + " WHEN ".len();
    let then = when + takeout[when..].find(" THEN ").expect("a THEN");
    let tampered = format!("{}false{}", &takeout[..when], &takeout[then..]);
    assert_ne!(
        tampered, takeout,
        "the edit did not land; this would measure nothing"
    );

    let (restored, _) = restore(
        &db,
        &store,
        "acme_restored",
        "Acme",
        &tampered,
        "acme.xlarge",
    )
    .await?;
    let restored = db.tenant(&restored.id()?).await?;
    let refused = xlarge_module_stock::actions::move_stock(
        &restored,
        &keeper.id,
        "issue",
        moving("STOCK", "PRODUCTION", "6"),
        "2026-09-18",
    )
    .await
    .expect_err("six left a shelf that held five: the restored workspace ran the file's rule");
    assert_eq!(refused.code, "stock.would_go_negative");
    Ok(())
}

/// A restored workspace carries no rule this build does not define.
///
/// The other half of the test above. Taking this build's files again puts
/// back every rule the build has; it does nothing about a rule the build
/// does not have — an event an older release had and has since removed, or
/// one somebody added to the file — because `OVERWRITE` replaces what it
/// names and leaves everything else. Such a rule would go on running on
/// every write, in a workspace whose code says it is not there.
#[tokio::test]
async fn a_restored_takeout_keeps_no_rule_this_build_does_not_define() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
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

    // Three definitions the build has never had, appended to the file.
    let tampered = a_takeout_with(
        &db,
        &store,
        "DEFINE EVENT stock_left_behind ON TABLE stock_move WHEN true \
             THEN { THROW 'a rule from somewhere else' };\n\
         DEFINE FUNCTION fn::left_behind() { RETURN 1; };\n\
         DEFINE PARAM $left_behind VALUE 1;",
    )
    .await?;
    let (restored, _) = restore(
        &db,
        &store,
        "acme_restored",
        "Acme",
        &tampered,
        "acme.xlarge",
    )
    .await?;
    let restored = db.tenant(&restored.id()?).await?;

    // The event is gone, so a move is refused by nothing it did not earn.
    xlarge_module_stock::actions::move_stock(
        &restored,
        &keeper.id,
        "receipt",
        xlarge_module_stock::model::Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: "1".parse().expect("a number"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-09-18",
    )
    .await?;
    let asked = restored
        .conn()
        .query("RETURN fn::left_behind()")
        .await?
        .check();
    assert!(
        asked.is_err(),
        "a function the build does not define survived the restore"
    );
    let param: Vec<serde_json::Value> = restored
        .conn()
        .query("RETURN $left_behind")
        .await?
        .take(0)?;
    assert!(
        param.iter().all(serde_json::Value::is_null),
        "a parameter the build does not define survived the restore: {param:?}"
    );

    // And the build's own are all still there — the part that would go
    // wrong quietly. A name read back in a different shape from the one
    // the files write would look foreign, and the never-negative guard
    // would be removed by the very step meant to protect it.
    restored
        .conn()
        .query("RETURN fn::fold_key('X')")
        .await?
        .check()?;
    let short = xlarge_module_stock::actions::move_stock(
        &restored,
        &keeper.id,
        "issue",
        xlarge_module_stock::model::Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "STOCK".into(),
            to: "PRODUCTION".into(),
            qty: "2".parse().expect("a number"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-09-18",
    )
    .await
    .expect_err("the guard was removed with the rules that were not the build's");
    assert_eq!(short.code, "stock.would_go_negative");

    // Measured on every definition at once: a workspace this build made
    // carries nothing this build does not define, and the restored one
    // carries nothing more after the removal.
    assert_eq!(
        // The widest sweep, fields and indexes included: on a workspace
        // this build made, it has to find nothing.
        remove_what_this_build_does_not_define(&handle, Moment::Restore).await?,
        0,
        "a definition of this build's own was taken for a stranger's"
    );
    assert_eq!(
        remove_what_this_build_does_not_define(&restored, Moment::Restore).await?,
        0
    );
    Ok(())
}

/// A month that waited and was settled leaves its readers' notices after a
/// start and after a restore: the rule that does it is the platform's own and
/// in no schema file, and both remove what they take for a stranger's.
#[tokio::test]
async fn a_settled_wait_leaves_the_notice_after_a_start_and_after_a_restore() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    let handle = db.tenant_as_server(&TenantId::parse("acme")?).await?;
    identity::create_user(
        &handle,
        identity::NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: identity::Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let waiting = async |handle: &xlarge_platform::db::Handle| -> Result<Vec<String>> {
        Ok(handle
            .conn()
            .query(
                "SELECT VALUE params.items FROM notification
                 WHERE code = 'accounting.alert.waits' AND read_at = NONE",
            )
            .await?
            .take(0)?)
    };
    handle
        .conn()
        .query(
            "FOR $code IN ['Desk', 'Van'] {
                CREATE type::record('posting_wait', $code) SET reference = $code,
                    day = '2026-12-31', amount = 10dec, company = company:the,
                    document = string::concat('fixed_asset:', $code, ':2026-12');
            }",
        )
        .await?
        .check()?;
    xlarge_platform::books::WAITS
        .tell_roles(
            &handle,
            "the",
            &[identity::Role::Owner],
            &[
                ("fixed_asset:Desk:2026-12", "Desk (2026-12)".into()),
                ("fixed_asset:Van:2026-12", "Van (2026-12)".into()),
            ],
        )
        .await?;
    assert_eq!(waiting(&handle).await?, ["Desk (2026-12), Van (2026-12)"]);

    bring_up_to_date(&handle).await?;
    handle
        .conn()
        .query("DELETE posting_wait:Desk")
        .await?
        .check()?;
    assert_eq!(waiting(&handle).await?, ["Van (2026-12)"], "after a start");

    let takeout = tenant::export(&db, &store, "acme").await?;
    let (back, _) = restore(&db, &store, "back", "Back", &takeout, "acme.xlarge").await?;
    let back = db.tenant_as_server(&back.id()?).await?;
    assert_eq!(waiting(&back).await?, ["Van (2026-12)"]);
    back.conn()
        .query("DELETE posting_wait:Van")
        .await?
        .check()?;
    assert!(waiting(&back).await?.is_empty(), "after a restore");
    Ok(())
}

/// An event a takeout puts on the version table cannot run during the
/// restore, and a `VALUE` it puts there cannot freeze the workspace.
///
/// Found by the attack of 2026-09-18: the restore deleted the version
/// table's rows and then brought the workspace up to date, which writes
/// that table on every file — so an event the takeout defined on it ran
/// on every write before the clean-up, and a `VALUE 2147483647` on
/// `version` made every later schema look current for ever.
#[tokio::test]
async fn a_takeout_cannot_run_or_freeze_anything_through_the_version_table() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    let keeper = a_stocked_workspace(&db).await?;
    let tampered = a_takeout_with(
        &db,
        &store,
        "DEFINE EVENT OVERWRITE tamper ON TABLE _schema_version WHEN true \
             THEN { THROW 'a rule from the takeout ran during the restore' };\n\
         DEFINE FIELD OVERWRITE version ON _schema_version TYPE int VALUE 2147483647;",
    )
    .await?;
    let (restored, _) = restore(
        &db,
        &store,
        "acme_restored",
        "Acme",
        &tampered,
        "acme.xlarge",
    )
    .await?;
    let restored = db.tenant(&restored.id()?).await?;

    // Both lie in wait for the next write to the version table, so write
    // to it: the next release's schema arriving. With the takeout's event
    // still there this throws; with its `VALUE` still there the row says
    // 2147483647, and every schema after it looks current for ever.
    assert!(
        xlarge_platform::schema::apply(
            &restored,
            "next_release",
            1,
            "DEFINE TABLE OVERWRITE next_release_table SCHEMALESS;",
        )
        .await?,
        "the next release's schema did not apply"
    );
    let about: Option<serde_json::Value> = restored
        .conn()
        .query(format!(
            "INFO FOR TABLE {}",
            xlarge_platform::schema::VERSION_TABLE
        ))
        .await?
        .take(0)?;
    assert!(
        about.unwrap_or_default()["events"].get("tamper").is_none(),
        "the takeout's event on the version table survived"
    );

    let versions: Vec<i64> = restored
        .conn()
        .query(format!(
            "SELECT VALUE version FROM {}",
            xlarge_platform::schema::VERSION_TABLE
        ))
        .await?
        .take(0)?;
    assert!(
        versions.iter().all(|v| *v < 1000),
        "a takeout set the schema version: {versions:?}"
    );
    // And the build's guard is the build's.
    xlarge_module_stock::actions::move_stock(
        &restored,
        &keeper,
        "receipt",
        one("SUPPLIER", "STOCK", "1"),
        "2026-09-18",
    )
    .await?;
    let short = xlarge_module_stock::actions::move_stock(
        &restored,
        &keeper,
        "issue",
        one("STOCK", "PRODUCTION", "2"),
        "2026-09-18",
    )
    .await
    .expect_err("the guard did not survive the restore");
    assert_eq!(short.code, "stock.would_go_negative");
    Ok(())
}

/// A field or an index a takeout adds to one of this build's tables does
/// not survive the restore.
#[tokio::test]
async fn a_takeout_s_own_fields_and_indexes_do_not_survive_the_restore() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    let keeper = a_stocked_workspace(&db).await?;
    let tampered = a_takeout_with(
        &db,
        &store,
        "DEFINE FIELD OVERWRITE smuggled ON stock_move VALUE 1;\n\
         DEFINE INDEX OVERWRITE one_per_reason ON TABLE stock_move FIELDS reason UNIQUE;",
    )
    .await?;
    let (restored, _) = restore(
        &db,
        &store,
        "acme_restored",
        "Acme",
        &tampered,
        "acme.xlarge",
    )
    .await?;
    let restored = db.tenant(&restored.id()?).await?;
    // Two receipts: the smuggled unique index would refuse the second.
    for _ in 0..2 {
        xlarge_module_stock::actions::move_stock(
            &restored,
            &keeper,
            "receipt",
            one("SUPPLIER", "STOCK", "1"),
            "2026-09-18",
        )
        .await?;
    }
    let about: Option<serde_json::Value> = restored
        .conn()
        .query("INFO FOR TABLE stock_move")
        .await?
        .take(0)?;
    let about = about.unwrap_or_default();
    assert!(about["fields"].get("smuggled").is_none(), "{about}");
    assert!(about["indexes"].get("one_per_reason").is_none(), "{about}");
    Ok(())
}

/// A takeout carrying a database user is refused before anything is
/// made: this product makes no user in a workspace's database.
#[tokio::test]
async fn a_takeout_carrying_a_database_user_is_refused() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_stocked_workspace(&db).await?;
    let tampered = a_takeout_with(
        &db,
        &store,
        "DEFINE USER OVERWRITE smuggled ON DATABASE PASSWORD 'known' ROLES OWNER;",
    )
    .await?;
    let refused = restore(
        &db,
        &store,
        "acme_restored",
        "Acme",
        &tampered,
        "acme.xlarge",
    )
    .await
    .expect_err("a database user came in with a takeout");
    assert_eq!(refused.code, "tenant.export_not_safe");
    Ok(())
}

/// A restore that stops half way leaves a workspace nobody can use.
#[tokio::test]
async fn a_restore_that_stops_half_way_leaves_nothing_anybody_can_sign_in_to() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    a_stocked_workspace(&db).await?;
    // A name this build could not have written, which the clean-up
    // refuses to splice — after the workspace exists. A table, because a
    // takeout's events are never replayed (`surql::without_events`).
    let tampered = a_takeout_with(
        &db,
        &store,
        "DEFINE TABLE OVERWRITE `not-a-plain-name` SCHEMALESS;",
    )
    .await?;
    let refused = restore(
        &db,
        &store,
        "acme_restored",
        "Acme",
        &tampered,
        "acme.xlarge",
    )
    .await
    .expect_err("the restore went through a name it cannot read");
    assert_eq!(refused.code, "tenant.export_not_safe");
    let left = tenant::get(&db, "acme_restored").await?;
    assert_ne!(
        left.state()?,
        tenant::State::Active,
        "a half-restored workspace was left open"
    );
    Ok(())
}

/// A restored workspace's numbers go on where they left off (phase 2's
/// audit): its partners' codes are counted by a series, which is a row of
/// the workspace and comes back with the rest, so the first customer after
/// a restore is not refused for a code the restore already holds.
#[tokio::test]
async fn a_restored_workspace_goes_on_numbering_where_it_left_off() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    for name in ["First", "Second", "Third"] {
        xlarge_module_partners::actions::create(
            &handle,
            serde_json::from_value(serde_json::json!({ "name": name })).expect("a partner"),
        )
        .await?;
    }
    let takeout = tenant::export(&db, &store, "acme").await?;
    let (restored, _) = restore(&db, &store, "acme_back", "Acme", &takeout, "acme.xlarge").await?;
    let back = db.tenant(&restored.id()?).await?;
    let next = xlarge_module_partners::actions::create(
        &back,
        serde_json::from_value(serde_json::json!({ "name": "Fourth" })).expect("a partner"),
    )
    .await?;
    assert_eq!(next.code, "C-000004");
    Ok(())
}

/// An invoice kept from before this build asked a created invoice to be whole
/// comes back from its takeout as it was: the rows are loaded with `OPTION
/// IMPORT`, which runs no event. The restored workspace asks it of the next.
#[tokio::test]
async fn a_restore_keeps_an_issued_invoice_from_before_it_had_to_be_whole() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let invoice = |id: &str| {
        format!(
            "CREATE invoice:{id} SET partner = partner:a, currency = 'TRY', base_currency = 'TRY',
                 written_on = '2026-09-30', due_on = '2026-10-30', customer_name = 'Deniz Su',
                 state = 'issued', created_by = app_user:clerk;"
        )
    };
    handle
        .conn()
        .query(format!(
            "OPTION IMPORT;
             CREATE app_user:clerk SET email = 'clerk@example.com', name = 'Clerk', role = 'operator';
             CREATE partner:a SET code = 'C1', name = 'Deniz Su', kind = 'customer';
             {}",
            invoice("old")
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let takeout = tenant::export(&db, &store, "acme").await?;
    let (restored, _) = restore(&db, &store, "acme_back", "Acme", &takeout, "acme.xlarge").await?;
    let back = db.tenant(&restored.id()?).await?;
    let states: Vec<String> = back
        .conn()
        .query("SELECT VALUE state FROM invoice:old WHERE number = NONE")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(states, ["issued"], "the old row is as it was");

    let refused = back
        .conn()
        .query(invoice("new"))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a new one has no number");
    assert!(
        format!("{refused:?}").contains("invoice.not_numbered"),
        "{refused:?}"
    );
    Ok(())
}

/// A restore gives back what was asked for, and does not lay fresh
/// defaults over it.
///
/// `grant_community` promises this in a comment — `_seeded` is a table in
/// the workspace's own database, so a takeout carries the workspace's own
/// answer about what it has already been given. The promise held and
/// nothing looked at it: the restore test above has no module schema and no
/// seed in its fixture, so it could not have noticed. A person who deleted
/// a default unit on purpose and then restored their own backup would have
/// got it back, and the only sign would be a unit nobody asked for.
#[tokio::test]
async fn a_restore_does_not_lay_fresh_defaults_over_what_was_asked_back() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;

    let units = async |handle: &xlarge_platform::db::Handle| -> Result<Vec<String>> {
        let mut response = handle
            .conn()
            .query("SELECT code FROM uom ORDER BY code")
            .await
            .map_err(AppError::from)?;
        let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
        Ok(rows
            .iter()
            .filter_map(|row| row["code"].as_str().map(str::to_string))
            .collect())
    };
    assert_eq!(units(&handle).await?.len(), 9, "the nine defaults are sown");

    // Somebody decides this workspace does not use hours. On purpose.
    handle
        .conn()
        .query("DELETE uom WHERE code = 'H'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert_eq!(units(&handle).await?.len(), 8);

    let takeout = tenant::export(&db, &store, "acme").await?;
    let (restored, _) = restore(&db, &store, "acme_back", "Acme", &takeout, "acme.xlarge").await?;
    let back = db.tenant(&restored.id()?).await?;

    let there = units(&back).await?;
    assert_eq!(
        there.len(),
        8,
        "the restore sowed the defaults again on top of the rows somebody asked back: {there:?}"
    );
    assert!(
        !there.iter().any(|code| code == "H"),
        "a unit deleted on purpose came back: {there:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_move_keeps_pos_off_even_after_startup() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision_as(&db, acme(), Some("cafe"), None).await?;
    assert!(entitlement::live(&db, "acme").await?.contains("pos"));
    let ctx = Ctx::system(&db, &store, "acme").await?;
    modules::registry()?
        .call(
            &ctx,
            "workspace.switch_off",
            serde_json::json!({"id": "pos"}),
        )
        .await?;
    let live = entitlement::live(&db, "acme").await?;
    assert!(!live.contains("pos"));
    let takeout = tenant::export(&db, &store, "acme").await?;

    let dest = Db::in_memory().await?;
    let files = Store::in_memory();
    restore(&dest, &files, "acme", "Acme", &takeout, "move").await?;
    assert_eq!(entitlement::live(&dest, "acme").await?, live);
    assert!(
        entitlement::list(&dest, "acme")
            .await?
            .iter()
            .any(|row| row.module == "pos" && !row.enabled)
    );
    // Run the schema and module pass that runs on restart.
    schema_command(&dest, Some("acme".into()), false).await?;
    assert_eq!(entitlement::live(&dest, "acme").await?, live);
    Ok(())
}

#[tokio::test]
async fn only_a_missing_module_list_restores_the_preset() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision_as(&db, acme(), Some("cafe"), None).await?;
    for key in entitlement::live(&db, "acme").await? {
        entitlement::revoke(&db, "acme", &key).await?;
    }
    let empty = tenant::export(&db, &store, "acme").await?;
    restore(&db, &store, "empty", "Empty", &empty, "move").await?;
    schema_command(&db, Some("empty".into()), false).await?;
    assert!(entitlement::live(&db, "empty").await?.is_empty());

    let (first, rest) = empty.split_once('\n').unwrap();
    let mut header: serde_json::Value = serde_json::from_str(first).unwrap();
    header.as_object_mut().unwrap().remove("switchedOn");
    header.as_object_mut().unwrap().remove("switchedOff");
    let older = format!("{header}\n{rest}");
    restore(&db, &store, "older", "Older", &older, "move").await?;
    assert!(entitlement::live(&db, "older").await?.contains("pos"));
    Ok(())
}

async fn cafe_before_module(module: &str) -> Result<String> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision_as(&db, acme(), Some("cafe"), None).await?;
    assert!(entitlement::live(&db, "acme").await?.contains(module));
    db.platform()
        .await?
        .conn()
        .query("DELETE entitlement WHERE tenant = 'acme' AND module = $module")
        .bind(("module", module.to_string()))
        .await?
        .check()?;
    tenant::export(&db, &store, "acme").await
}

#[tokio::test]
async fn a_preset_module_newer_than_the_takeout_arrives_at_startup() -> Result<()> {
    let takeout = cafe_before_module("purchase").await?;
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    restore(&db, &store, "acme", "Acme", &takeout, "move").await?;
    assert!(!entitlement::live(&db, "acme").await?.contains("purchase"));
    schema_command(&db, Some("acme".into()), false).await?;
    assert!(entitlement::live(&db, "acme").await?.contains("purchase"));
    Ok(())
}

#[tokio::test]
async fn restored_pos_brings_its_new_dependency_before_startup() -> Result<()> {
    let takeout = cafe_before_module("sales").await?;
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    restore(&db, &store, "acme", "Acme", &takeout, "move").await?;
    let live = entitlement::live(&db, "acme").await?;
    assert!(live.contains("pos"));
    assert!(live.contains("sales"));
    Ok(())
}

#[tokio::test]
async fn restoring_over_a_deleted_key_discards_later_grants_and_plan() -> Result<()> {
    use xlarge_platform::plan;

    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision_as(&db, acme(), Some("cafe"), None).await?;
    let takeout = tenant::export(&db, &store, "acme").await?;
    let ctx = Ctx::system(&db, &store, "acme").await?;
    modules::registry()?
        .call(
            &ctx,
            "workspace.switch_on",
            serde_json::json!({"id": "campaigns"}),
        )
        .await?;
    assert!(entitlement::live(&db, "acme").await?.contains("campaigns"));
    assert!(plan::grandfather_if_unset(&db, "acme").await?);
    tenant::delete(&db, &store, "acme").await?;

    let to = Landing {
        key: "acme",
        name: "Acme",
        over_deleted: true,
    };
    let open = || Ok(std::io::Cursor::new(takeout.as_bytes()));
    restore_onto(&db, &store, to, open, "move").await?;
    assert!(!entitlement::live(&db, "acme").await?.contains("campaigns"));
    assert!(plan::of(&db.platform().await?, "acme").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_restored_rule_runs_and_identity_is_recorded_without_a_restart() -> Result<()> {
    use xlarge_platform::schema;
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    let source = tenant::create(&db, acme()).await?;
    let handle = db.tenant(&source.id()?).await?;
    identity::migrate(&handle).await?;
    entitlement::grant(&db, "acme", "partners", None, None).await?;
    modules::enable(&handle, "partners").await?;
    let email = "owner@example.com";
    let password = "a long enough password";
    identity::create_user(
        &handle,
        NewUser {
            email: email.into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(password.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, email, password).await?;
    let owner = Ctx::open(&db, &store, "acme", &grant.token).await?;
    let registry = modules::registry()?;
    registry
        .call(
            &owner,
            "automation.put",
            serde_json::json!({
                "name":"Welcome", "model":"partner", "when":"created",
                "actions":[{"kind":"mail","address":email,"subject":"Welcome","body":"Hello"}]
            }),
        )
        .await?;
    // Force a background build even if the export carries the current indexes.
    handle
        .conn()
        .query("DELETE _index_fingerprint:['automation_rule','automation_rule_model']")
        .await?
        .check()?;
    let takeout = tenant::export(&db, &store, "acme").await?;
    let (back, _) = restore(&db, &store, "back", "Back", &takeout, "acme.xlarge").await?;
    let ctx = Ctx::system(&db, &store, &back.key).await?;
    registry
        .call(
            &ctx,
            "partners.create",
            serde_json::json!({"name":"New partner"}),
        )
        .await?;
    let outcomes: Vec<String> = ctx
        .handle()
        .conn()
        .query("SELECT VALUE outcome FROM automation_run")
        .await?
        .take(0)?;
    assert_eq!(outcomes, ["done"]);
    tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, async {
        while schema::current_version(ctx.handle(), "identity").await?
            != Some(identity::SCHEMA_VERSION)
        {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        Result::Ok(())
    })
    .await
    .expect("identity recorded")
}

/// Every row of every table stock owns, in order.
async fn stock_rows(
    handle: &xlarge_platform::db::Handle,
) -> Result<std::collections::BTreeMap<String, Vec<serde_json::Value>>> {
    let info: Option<serde_json::Value> = handle.conn().query("INFO FOR DB").await?.take(0)?;
    let info = info.unwrap_or_default();
    let tables = info["tables"].as_object().cloned().unwrap_or_default();
    let mut found = std::collections::BTreeMap::new();
    for (table, _) in tables {
        if table.starts_with("stock_") {
            let rows: Vec<serde_json::Value> = handle
                .conn()
                .query("SELECT * FROM type::table($table) ORDER BY id")
                .bind(("table", table.clone()))
                .await?
                .take(0)?;
            found.insert(table, rows);
        }
    }
    Ok(found)
}

/// The place in transit: its warehouse, its usage and its version.
async fn transit_place(handle: &xlarge_platform::db::Handle) -> Result<Vec<serde_json::Value>> {
    Ok(handle
        .conn()
        .query(
            "SELECT IF warehouse != NONE THEN record::id(warehouse) END AS warehouse,
                 usage, version
             FROM stock_location WHERE code = 'TRANSIT'",
        )
        .await?
        .take(0)?)
}

/// A takeout from before the place in transit existed: the restored workspace
/// is given the place on the default warehouse from its first write, so
/// applying the schema again, as a copy of the workspace does, moves no row.
#[tokio::test]
async fn a_restored_workspace_and_its_copy_hold_the_same_place_in_transit() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    let old = db.tenant(&TenantId::parse("acme")?).await?;
    old.conn()
        .query("DELETE stock_location WHERE code = 'TRANSIT'")
        .await?
        .check()?;
    assert!(transit_place(&old).await?.is_empty());
    let takeout = tenant::export(&db, &store, "acme").await?;

    let (back, _) = restore(&db, &store, "back", "Back", &takeout, "acme.xlarge").await?;
    let back = db.tenant_as_server(&back.id()?).await?;
    bring_up_to_date(&back).await?;
    assert_eq!(
        transit_place(&back).await?,
        [serde_json::json!({ "warehouse": "ana", "usage": "transit", "version": 1 })]
    );

    let takeout = tenant::export(&db, &store, "back").await?;
    let (copy, _) = restore(&db, &store, "copy", "Copy", &takeout, "back.xlarge").await?;
    let copy = db.tenant_as_server(&copy.id()?).await?;
    let rows = stock_rows(&back).await?;
    assert_eq!(rows["stock_location"].len(), 7, "{rows:?}");
    assert_eq!(stock_rows(&copy).await?, rows);
    Ok(())
}

/// A workspace an earlier build gave the place without a warehouse is put
/// right at its next start, once: the start after it writes nothing.
#[tokio::test]
async fn a_place_in_transit_without_a_warehouse_is_put_right_once() -> Result<()> {
    let db = Db::in_memory().await?;
    provision(&db, acme()).await?;
    let handle = db.tenant_as_server(&TenantId::parse("acme")?).await?;
    // As the earlier build wrote it.
    handle
        .conn()
        .query(
            "DELETE stock_location WHERE code = 'TRANSIT';
             CREATE stock_location SET code = 'TRANSIT', name = 'In transit',
                 kind = 'transit', usage = 'transit';",
        )
        .await?
        .check()?;
    let before = transit_place(&handle).await?;
    assert_eq!(
        before[0]["warehouse"],
        serde_json::Value::Null,
        "{before:?}"
    );
    assert_eq!(before[0]["version"], 1, "{before:?}");

    bring_up_to_date(&handle).await?;
    assert_eq!(
        transit_place(&handle).await?,
        [serde_json::json!({ "warehouse": "ana", "usage": "transit", "version": 2 })]
    );
    let rows = stock_rows(&handle).await?;
    bring_up_to_date(&handle).await?;
    assert_eq!(stock_rows(&handle).await?, rows, "a second start wrote");
    Ok(())
}

#[tokio::test]
async fn a_restored_journal_does_not_inherit_the_exporters_completion() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    provision(&db, acme()).await?;
    let handle = db.tenant_as_server(&TenantId::parse("acme")?).await?;
    crate::modules::enable(&handle, "accounting").await?;
    // A pre-pair posting, even though the takeout claims to be current.
    handle
        .conn()
        .query(
            "CREATE account:legacy SET code = '100.OLD', name = 'Legacy', kind = 'asset';
             DEFINE FIELD OVERWRITE ledger ON journal_entry TYPE option<string>;
             CREATE journal_entry:legacy SET number = 'OLD', day = '2026-09-30',
                 period = '2026-09', description = 'Opening', source = 'manual',
                 created_by = 'owner', lines = [
                     { account: account:legacy, debit: 1dec, credit: 0dec },
                     { account: account:legacy, debit: 0dec, credit: 1dec }
                 ];",
        )
        .await?
        .check()?;
    let takeout = tenant::export(&db, &store, "acme").await?;
    let (restored, _) = restore(&db, &store, "acme_back", "Acme", &takeout, "acme.xlarge").await?;
    let back = db.tenant(&restored.id()?).await?;
    let mut answer = back
        .conn()
        .query(
            "SELECT VALUE ledger FROM journal_entry WHERE base = journal_entry:legacy;
             RETURN _schema_version:accounting.backfill;
             RETURN journal_entry:legacy.ledger;",
        )
        .await?
        .check()?;
    assert_eq!(answer.take::<Vec<String>>(0)?, ["TFRS_IFRS"]);
    assert_eq!(answer.take::<Option<String>>(2)?.as_deref(), Some("VUK"));
    assert_eq!(answer.take::<Option<i64>>(1)?, Some(1));
    // The original workspace still has the finished mark and the gap.
    // The single-workspace operator command explicitly checks it again.
    schema_command(&db, Some("acme".into()), false).await?;
    let repaired: Vec<String> = handle
        .conn()
        .query("SELECT VALUE ledger FROM journal_entry WHERE base = journal_entry:legacy")
        .await?
        .take(0)?;
    assert_eq!(repaired, ["TFRS_IFRS"]);
    Ok(())
}

#[tokio::test]
async fn restore_reports_the_dependency_missing_from_the_takeout() -> Result<()> {
    let takeout = cafe_before_module("sales").await?;
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    let to = Landing {
        key: "acme",
        name: "Acme",
        over_deleted: false,
    };
    let open = || Ok(std::io::Cursor::new(takeout.as_bytes()));
    let (_, report) = restore_onto(&db, &store, to, open, "move").await?;
    assert_eq!(report.required, ["sales"]);
    assert!(report.not_granted.is_empty(), "{report:?}");
    Ok(())
}
