//! Every rule the products module promises, with a test that tries to break it.
//!
//! Contract rule 2: a test that only walks the happy path proves nothing about
//! a rule. Each of these does the forbidden thing and expects to be refused, by
//! name.

use serde_json::json;
use xlarge_module_products::actions;
use xlarge_module_products::model::{Change, Converting, NewRecord};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

/// A tenant with this module's schema and the one it depends on. Products
/// points at a unit, and `ASSERT record::exists` means there has to be one.
async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    // The platform's own tables and functions first, the way a real workspace
    // is brought up (`bring_up_to_date` in main.rs). `fn::fold_key` is defined
    // there, and `product.sku_key` is computed with it: a harness that skips
    // this is testing a workspace nobody can create.
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    Ok(handle)
}

/// One named workspace of a database that may hold several.
async fn workspace(db: &Db, name: &str) -> Result<Handle> {
    let handle = db.tenant(&TenantId::parse(name)?).await?;
    // The platform first, as `ready` above and as a real workspace.
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    Ok(handle)
}

fn product(sku: &str, name: &str) -> NewRecord {
    NewRecord {
        sku: sku.into(),
        name: name.into(),
        barcode: None,
        customs_code: None,
        unit: "KG".into(),
        kind: None,
    }
}

fn change(value: serde_json::Value) -> Change {
    serde_json::from_value(value).expect("a change")
}

#[tokio::test]
async fn a_product_round_trips_and_keeps_the_sku_as_it_was_typed() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product(" ab-1 ", "Caustic soda")).await?;
    assert_eq!(
        made.sku, "ab-1",
        "a SKU is trimmed and otherwise left alone: it is somebody's own scheme \
         and their labels already say it"
    );
    assert_eq!(made.unit, "KG", "a caller reads a unit, not an id");
    assert!(!made.archived);
    assert_eq!(made.version, 1);

    let listed = actions::list(&handle, Page::default(), false).await?;
    assert_eq!(listed.rows.len(), 1);
    Ok(())
}

// invariant 202
#[tokio::test]
async fn two_products_cannot_share_a_sku_even_in_a_different_case() -> Result<()> {
    let handle = ready().await?;
    actions::create(&handle, product("AB-1", "Caustic soda")).await?;

    for taken in ["AB-1", "ab-1", "Ab-1", " ab-1 "] {
        let err = actions::create(&handle, product(taken, "Something else"))
            .await
            .expect_err("a SKU already in use must be refused, whatever case it arrives in");
        assert_eq!(
            err.code, "products.sku_taken",
            "{taken} was accepted beside AB-1"
        );
        assert_eq!(err.field.as_deref(), Some("sku"), "{taken}");
    }

    // And a SKU that really is different is not refused, so this is a rule and
    // not a wall.
    actions::create(&handle, product("AB-2", "Something else")).await?;
    Ok(())
}

// invariant 203
#[tokio::test]
async fn a_customs_code_that_is_not_twelve_digits_is_refused() -> Result<()> {
    let handle = ready().await?;
    let with_code = |code: &str| NewRecord {
        customs_code: Some(code.to_string()),
        ..product("X", "X")
    };

    for wrong in [
        "1234",
        "12345678901",
        "1234567890123",
        "abcdefghijkl",
        "1234-5678-90",
    ] {
        let err = actions::create(&handle, with_code(wrong))
            .await
            .expect_err("a customs code must be twelve digits");
        assert_eq!(err.code, "db.invalid_value", "{wrong} was accepted");
        assert_eq!(
            err.field.as_deref(),
            Some("customsCode"),
            "a refusal names the field the way the wire spells it, so a screen can mark it"
        );
    }

    let ok = actions::create(&handle, with_code("123456789012")).await?;
    assert_eq!(ok.customs_code.as_deref(), Some("123456789012"));

    // And none at all is allowed: a product that is never imported has no code.
    let none = actions::create(&handle, product("Y", "Y")).await?;
    assert_eq!(none.customs_code, None);
    Ok(())
}

// invariant 196
#[tokio::test]
async fn a_product_is_archived_rather_than_deleted() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("AB-1", "Caustic soda")).await?;
    actions::create(&handle, product("AB-2", "Soda ash")).await?;

    let away = actions::archive(&handle, &made.id, made.version).await?;
    assert!(away.archived);
    assert_eq!(
        away.version,
        made.version + 1,
        "an archive is a write like any other"
    );

    // The row is still there, with everything it had: every stock move and
    // every invoice line already names it.
    let everything = actions::list(&handle, Page::default(), true).await?;
    assert_eq!(everything.rows.len(), 2);
    let kept = everything
        .rows
        .iter()
        .find(|row| row.sku == "AB-1")
        .expect("an archived product is still there");
    assert_eq!(kept.name, "Caustic soda");

    // And out of the ordinary list.
    let open = actions::list(&handle, Page::default(), false).await?;
    assert_eq!(open.rows.len(), 1);
    assert_eq!(open.rows[0].sku, "AB-2");

    // There is no delete to reach for in the first place: not a delete that
    // refuses, an absence.
    let published: Vec<&str> = actions::definitions().iter().map(|def| def.name).collect();
    for forbidden in ["products.delete", "products.remove", "products.destroy"] {
        assert!(!published.contains(&forbidden), "{forbidden} is published");
    }

    let back = actions::restore(&handle, &made.id, away.version).await?;
    assert!(!back.archived, "an archive nobody can undo is a delete");
    Ok(())
}

// invariant 195
#[tokio::test]
async fn a_scanned_code_finds_a_product_by_barcode_or_sku_without_case() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(
        &handle,
        NewRecord {
            barcode: Some("8690000000017".into()),
            ..product("AB-1", "Caustic soda")
        },
    )
    .await?;

    // Whichever of the two a warehouse printed on the label, and in whatever
    // case it arrives.
    for code in ["8690000000017", "AB-1", "ab-1", " Ab-1 "] {
        let found = actions::scan(&handle, code).await?;
        assert_eq!(found.id, made.id, "{code} found the wrong product");
    }

    let err = actions::scan(&handle, "nothing-like-it")
        .await
        .expect_err("a code nothing answers to must say so");
    assert_eq!(err.code, "products.nothing_scanned");
    assert_eq!(err.field.as_deref(), Some("code"));

    // An archived product still answers: a box on a shelf does not stop
    // existing because somebody retired the product.
    let away = actions::archive(&handle, &made.id, made.version).await?;
    assert_eq!(actions::scan(&handle, "8690000000017").await?.id, away.id);
    Ok(())
}

#[tokio::test]
async fn two_products_cannot_share_a_barcode_and_an_absent_one_is_not_a_clash() -> Result<()> {
    // The conditional kind of uniqueness (ADR 0014, idiom 10): a unique index
    // skips NONE, so many products with no barcode are fine and two with the
    // same one are not.
    let handle = ready().await?;
    actions::create(
        &handle,
        NewRecord {
            barcode: Some("8690000000017".into()),
            ..product("AB-1", "One")
        },
    )
    .await?;

    let err = actions::create(
        &handle,
        NewRecord {
            barcode: Some("8690000000017".into()),
            ..product("AB-2", "Two")
        },
    )
    .await
    .expect_err("two products answering one barcode is a warehouse picking the wrong thing");
    assert_eq!(err.code, "products.barcode_taken");
    assert_eq!(err.field.as_deref(), Some("barcode"));

    // Three with none at all, which must not collide with each other.
    for sku in ["C-1", "C-2", "C-3"] {
        actions::create(&handle, product(sku, "No barcode")).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_product_must_be_counted_in_a_unit_that_exists() -> Result<()> {
    // `TYPE record<uom>` only checks the table name; `ASSERT record::exists` is
    // what checks the row is there (ADR 0014, idiom 11).
    let handle = ready().await?;
    let err = actions::create(
        &handle,
        NewRecord {
            unit: "NOSUCH".into(),
            ..product("AB-1", "One")
        },
    )
    .await
    .expect_err("a product counted in a unit nobody defined must be refused");
    assert_eq!(err.code, "products.no_such_unit");
    assert_eq!(err.field.as_deref(), Some("unit"));

    // And the same answer when an existing product is moved to one. The unit
    // is asked of uom before the write now (contract rule 10) rather than read
    // from its table inside it, and a person must not be able to tell.
    let made = actions::create(&handle, product("AB-2", "Two")).await?;
    let err = actions::update(
        &handle,
        &made.id,
        Change {
            version: made.version,
            name: None,
            barcode: None,
            customs_code: None,
            unit: Some("NOSUCH".into()),
            kind: None,
            conversion: None,
            category: None,
            weight: None,
            volume: None,
            income_account: None,
            expense_account: None,
            tax: None,
            invoice_policy: None,
            website_description: None,
            website_images: None,
            alternatives: None,
            accessories: None,
        },
    )
    .await
    .expect_err("a product moved to a unit nobody defined must be refused");
    assert_eq!(err.code, "products.no_such_unit");
    assert_eq!(err.field.as_deref(), Some("unit"));
    assert_eq!(
        actions::get(&handle, &made.id).await?.unit,
        "KG",
        "the unit moved anyway"
    );
    Ok(())
}

#[tokio::test]
async fn an_update_that_omits_a_field_says_so_rather_than_clearing_it() -> Result<()> {
    // Contract rule 17. The previous system wrote every column from the
    // payload, so an update that did not repeat the barcode erased it.
    let handle = ready().await?;
    let made = actions::create(
        &handle,
        NewRecord {
            barcode: Some("8690000000017".into()),
            customs_code: Some("123456789012".into()),
            ..product("AB-1", "Caustic soda")
        },
    )
    .await?;

    let kept = actions::update(
        &handle,
        &made.id,
        change(json!({ "version": made.version, "name": "Caustic soda, flake" })),
    )
    .await?;
    assert_eq!(kept.name, "Caustic soda, flake");
    assert_eq!(
        kept.barcode.as_deref(),
        Some("8690000000017"),
        "a field nobody mentioned must survive the update"
    );
    assert_eq!(kept.customs_code.as_deref(), Some("123456789012"));

    let cleared = actions::update(
        &handle,
        &made.id,
        change(json!({ "version": kept.version, "barcode": serde_json::Value::Null })),
    )
    .await?;
    assert_eq!(
        cleared.barcode, None,
        "an explicit null must clear the field, because the caller said so"
    );
    assert_eq!(
        cleared.customs_code.as_deref(),
        Some("123456789012"),
        "and must clear only the field it named"
    );
    Ok(())
}

#[tokio::test]
async fn a_sku_cannot_be_changed_once_it_has_been_issued() -> Result<()> {
    // READONLY in the schema, so a second write path arriving later is refused
    // too. An invoice printed last year names this SKU.
    let handle = ready().await?;
    let made = actions::create(&handle, product("AB-1", "Caustic soda")).await?;
    let refused = handle
        .conn()
        .query("UPDATE type::record('product', $id) SET sku = 'AB-9', version = version + 1")
        .bind(("id", made.id.clone()))
        .await
        .map_err(AppError::from)?
        .check();
    assert!(
        refused.is_err(),
        "a SKU must not move once it has been issued"
    );
    Ok(())
}

#[tokio::test]
async fn an_update_that_carries_a_version_somebody_else_moved_is_refused() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("AB-1", "Caustic soda")).await?;
    actions::update(
        &handle,
        &made.id,
        change(json!({ "version": made.version, "name": "First" })),
    )
    .await?;

    let err = actions::update(
        &handle,
        &made.id,
        change(json!({ "version": made.version, "name": "Second" })),
    )
    .await
    .expect_err("a stale write must be refused");
    assert_eq!(err.code, "products.stale");
    assert_eq!(err.field.as_deref(), Some("version"));
    Ok(())
}

#[tokio::test]
async fn the_version_cannot_be_left_behind() -> Result<()> {
    // The database, not the code, refuses a write that does not move the
    // version — so a future action of this module that forgets is refused too.
    let handle = ready().await?;
    let made = actions::create(&handle, product("AB-1", "Caustic soda")).await?;
    let refused = handle
        .conn()
        .query("UPDATE type::record('product', $id) SET name = 'Quietly'")
        .bind(("id", made.id.clone()))
        .await
        .map_err(AppError::from)?
        .check();
    assert!(
        refused.is_err(),
        "a write that skips the version must be refused"
    );
    Ok(())
}

// invariant 199 201
#[tokio::test]
async fn a_sku_is_unique_inside_one_workspace_and_free_in_the_next() -> Result<()> {
    // A tenant is a database (ADR 0007), so the previous system's `(org_id, sku)`
    // key is one plain unique index here — and the same SKU in two workspaces is
    // two different products, which is what the legacy rule says.
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;

    actions::create(&acme, product("AB-1", "Theirs")).await?;
    actions::create(&beta, product("AB-1", "Ours")).await?;

    assert_eq!(
        actions::list(&acme, Page::default(), false)
            .await?
            .rows
            .len(),
        1
    );
    let theirs = actions::list(&beta, Page::default(), false).await?;
    assert_eq!(theirs.rows.len(), 1);
    assert_eq!(
        theirs.rows[0].name, "Ours",
        "one workspace saw another's product"
    );
    Ok(())
}

// invariant 200
#[tokio::test]
async fn a_product_cannot_be_fetched_from_another_workspace_by_its_id() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    let theirs = actions::create(&acme, product("AB-1", "Theirs")).await?;

    let err = actions::get(&beta, &theirs.id)
        .await
        .expect_err("knowing an id is not access");
    assert_eq!(err.code, "products.not_found");

    let err = actions::scan(&beta, "AB-1")
        .await
        .expect_err("nor is knowing a SKU");
    assert_eq!(err.code, "products.nothing_scanned");
    Ok(())
}

#[tokio::test]
async fn a_list_of_products_pages_by_sku_without_repeating_or_losing_a_row() -> Result<()> {
    let handle = ready().await?;
    for n in 0..25 {
        // Deliberately not in id order: a cursor that quietly followed the id
        // would still pass if they matched.
        actions::create(
            &handle,
            product(&format!("SKU-{:03}", (25 - n) * 7 % 25), "A"),
        )
        .await?;
    }

    let mut seen: Vec<String> = Vec::new();
    let mut cursor = None;
    for _ in 0..50 {
        let page = Page {
            cursor: cursor.clone(),
            limit: Some(4),
            query: None,
        };
        let listing = actions::list(&handle, page, false).await?;
        seen.extend(listing.rows.iter().map(|row| row.sku.clone()));
        match listing.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    let unique: std::collections::BTreeSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), seen.len(), "a row came back more than once");
    assert_eq!(seen.len(), 25, "{} of 25 rows were seen", seen.len());
    let mut sorted = seen.clone();
    sorted.sort();
    assert_eq!(seen, sorted, "the rows did not come back in SKU order");
    Ok(())
}

#[tokio::test]
async fn every_screen_this_module_ships_is_drawable() -> Result<()> {
    for (name, text) in xlarge_module_products::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        assert_eq!(def.surface, name);
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    Ok(())
}

fn searching(text: &str) -> Page {
    Page {
        cursor: None,
        limit: None,
        query: Some(text.to_string()),
    }
}

// invariant 14
#[tokio::test]
async fn a_search_matches_a_name_or_a_sku_without_case() -> Result<()> {
    let handle = ready().await?;
    actions::create(&handle, product("MFG-x12b", "Caustic soda")).await?;
    actions::create(&handle, product("OTHER-1", "Soda ash")).await?;

    // By a piece of the name, in the other case.
    let hits = actions::list(&handle, searching("CAUSTIC"), false).await?;
    assert_eq!(hits.rows.len(), 1);
    assert_eq!(hits.rows[0].sku, "MFG-x12b");

    // And by the start of the SKU, likewise — and the SKU came back as it was
    // typed, which is the other half of what makes this rule worth having.
    for typed in ["mfg-x12b", "MFG-X12B", "mfg-x12"] {
        let hits = actions::list(&handle, searching(typed), false).await?;
        assert_eq!(hits.rows.len(), 1, "{typed} found {} rows", hits.rows.len());
        assert_eq!(hits.rows[0].sku, "MFG-x12b");
    }
    // A fragment from the middle of a word is not a word and not a prefix:
    // search is by word and prefix (spec 165). `x12` still finds
    // it because the hyphen and the letters make `x12b` and `12b` words of
    // their own, which are prefix matches; `2b` starts inside one of them.
    assert!(
        actions::list(&handle, searching("2b"), false)
            .await?
            .rows
            .is_empty(),
        "a fragment from the middle of a SKU found it"
    );

    // A word nothing answers to finds nothing, rather than everything.
    assert!(
        actions::list(&handle, searching("nothing-like-it"), false)
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

// invariant 13
#[tokio::test]
async fn an_archived_product_is_not_found_by_a_search() -> Result<()> {
    // A search is not a way back in. The word still matches the name, and the
    // row must still not come back.
    let handle = ready().await?;
    let made = actions::create(&handle, product("AB-1", "Caustic soda")).await?;
    actions::create(&handle, product("AB-2", "Caustic potash")).await?;
    assert_eq!(
        actions::list(&handle, searching("caustic"), false)
            .await?
            .rows
            .len(),
        2
    );

    actions::archive(&handle, &made.id, made.version).await?;

    let hits = actions::list(&handle, searching("caustic"), false).await?;
    assert_eq!(
        hits.rows.len(),
        1,
        "an archived product came back through the search box"
    );
    assert_eq!(hits.rows[0].sku, "AB-2");

    // Nor by its whole name, nor by its SKU.
    for word in ["Caustic soda", "AB-1", "ab-1"] {
        let hits = actions::list(&handle, searching(word), false).await?;
        assert!(
            hits.rows.iter().all(|row| row.sku != "AB-1"),
            "{word} found the archived product"
        );
    }

    // And a caller that asks for archived rows still gets it: it is put away,
    // not gone.
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/list.toml"))
        .expect("valid screen");
    let filter = screen
        .components
        .iter()
        .find(|c| c.properties.get("filters").and_then(|v| v.as_str()) == Some("table"))
        .expect("delivery value");
    let toggle = screen
        .components
        .iter()
        .find(|c| c.parent.as_ref() == Some(&filter.id))
        .expect("archive toggle");
    assert_eq!(toggle.properties["input"].as_str(), Some("flag"));
    let key = toggle.properties["field"].as_str().expect("input name");
    let filter: xlarge_module_products::model::Filter =
        serde_json::from_value(serde_json::json!({(key):true})).expect("list filter");
    assert!(filter.include_archived);
    let all = actions::list(&handle, searching("caustic"), filter.include_archived).await?;
    assert_eq!(all.rows.len(), 2);
    Ok(())
}

// invariant 43
#[tokio::test]
async fn a_search_in_one_workspace_never_finds_another_workspaces_product() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    actions::create(&acme, product("AB-1", "Caustic soda")).await?;

    assert_eq!(
        actions::list(&acme, searching("caustic"), false)
            .await?
            .rows
            .len(),
        1
    );
    assert!(
        actions::list(&beta, searching("caustic"), false)
            .await?
            .rows
            .is_empty(),
        "one workspace's search answered with another workspace's product"
    );
    Ok(())
}

// invariant 51 197
#[tokio::test]
async fn a_product_count_is_one_workspaces_count() -> Result<()> {
    // What a dashboard draws. The figure is one workspace's and nobody else's,
    // and it is counted rather than kept.
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    actions::create(&acme, product("AB-1", "One")).await?;
    actions::create(&acme, product("AB-2", "Two")).await?;

    assert_eq!(
        actions::list(&acme, Page::default(), false)
            .await?
            .rows
            .len(),
        2
    );
    assert_eq!(
        actions::list(&beta, Page::default(), false)
            .await?
            .rows
            .len(),
        0,
        "a workspace with no products of its own counted somebody else's"
    );
    Ok(())
}

// invariant 198
#[tokio::test]
async fn a_barcode_from_another_workspace_scans_to_nothing() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    actions::create(
        &acme,
        NewRecord {
            barcode: Some("8690000000017".into()),
            ..product("AB-1", "Theirs")
        },
    )
    .await?;

    let err = actions::scan(&beta, "8690000000017")
        .await
        .expect_err("a barcode belonging to one workspace is invisible to another");
    assert_eq!(err.code, "products.nothing_scanned");

    // And the same barcode is free in the second workspace, because it is a
    // different database and a different product.
    actions::create(
        &beta,
        NewRecord {
            barcode: Some("8690000000017".into()),
            ..product("AB-1", "Ours")
        },
    )
    .await?;
    assert_eq!(actions::scan(&beta, "8690000000017").await?.name, "Ours");
    Ok(())
}

#[tokio::test]
async fn a_folded_key_survives_an_update_that_does_not_mention_the_field_it_folds() -> Result<()> {
    // `sku_key` is `VALUE string::lowercase(sku)` with no type, recomputed on
    // every write. If `sku` failed to resolve during an update that does not
    // mention it, every row's key would collapse to the same value and the
    // second such update would answer `db.duplicate` out of nowhere — or worse,
    // the index would stop telling two SKUs apart. `uom.base_key` relies on the
    // same behaviour, so it almost certainly holds; "almost certainly" is what
    // contract rule 2 exists to remove.
    let handle = ready().await?;
    let one = actions::create(
        &handle,
        NewRecord {
            barcode: Some("8690000000017".into()),
            ..product("AB-1", "One")
        },
    )
    .await?;
    let two = actions::create(
        &handle,
        NewRecord {
            barcode: Some("8690000000024".into()),
            ..product("AB-2", "Two")
        },
    )
    .await?;

    actions::update(
        &handle,
        &one.id,
        change(json!({ "version": one.version, "name": "First" })),
    )
    .await?;
    actions::update(
        &handle,
        &two.id,
        change(json!({ "version": two.version, "name": "Second" })),
    )
    .await?;

    for (code, expected) in [
        ("ab-1", "First"),
        ("AB-2", "Second"),
        ("8690000000017", "First"),
        ("8690000000024", "Second"),
    ] {
        let found = actions::scan(&handle, code).await?;
        assert_eq!(
            found.name, expected,
            "{code} found the wrong product after an update"
        );
    }
    Ok(())
}

/// The same SKU in a different case is the same SKU — in Turkish too.
///
/// `string::lowercase` follows the rules of English, where there is one I.
/// Turkish has two, and lowercasing the dotted capital gives a plain `i`
/// followed by a **combining dot above**: a second character nobody typed. So
/// the two spellings of a capitalised Turkish code came out as two keys and
/// both rows were written — invariant 202 broken in the product's own language,
/// on the spelling every Turkish keyboard produces in capitals, with the column
/// that exists to hold that rule doing the breaking.
#[tokio::test]
async fn a_turkish_sku_in_capitals_is_the_same_sku_in_small_letters() -> Result<()> {
    let handle = ready().await?;
    // turkish-on-purpose: the two spellings of the Turkish I are the rule being
    // measured here; written in English they would measure nothing.
    let pairs = [("İSTANBUL-1", "istanbul-1"), ("KIRMIZI-2", "kırmızı-2")];
    for (capitals, small) in pairs {
        actions::create(&handle, product(capitals, "A product")).await?;
        let second = actions::create(&handle, product(small, "The same product"))
            .await
            .expect_err("a second spelling of one SKU must be refused");
        assert_eq!(
            second.code, "products.sku_taken",
            "{capitals} and {small} are one SKU, so the second is a duplicate"
        );
    }
    Ok(())
}

/// A code is written one way, not two ways that print the same.
///
/// Unicode spells an accented letter as one character or as a letter and a
/// combining mark; the bytes differ, so the unique index accepted both. Two
/// products whose SKU is identical on every label and every invoice, one of
/// which a scan finds and the other of which it does not — and invisible in a
/// dump, because both print the same.
#[tokio::test]
async fn a_sku_spelt_with_a_combining_mark_is_refused_rather_than_stored_twice() -> Result<()> {
    let handle = ready().await?;
    let composed = "CAF\u{e9}-1"; // é as one character
    let decomposed = "CAFE\u{301}-1"; // e and a combining acute
    assert_ne!(
        composed, decomposed,
        "the two spellings are different bytes"
    );

    actions::create(&handle, product(composed, "Coffee")).await?;
    let refused = actions::create(&handle, product(decomposed, "Coffee again"))
        .await
        .expect_err("a decomposed spelling must be refused");
    assert_eq!(refused.code, "products.code_not_normalised");
    assert_eq!(refused.field.as_deref(), Some("sku"));
    Ok(())
}

/// A code that is one product's barcode and another's SKU finds the barcode,
/// and the other product can still be found by its own.
///
/// It used to be one statement — `barcode_key = $code OR sku_key = $code
/// LIMIT 1` — which says nothing about which row comes back. The database
/// picked one and the other product could never be scanned at all. A scanner
/// reads barcodes, so a barcode match is the answer; a SKU match is the answer
/// only when no barcode has that code. Written down rather than left to
/// whichever row the database reached first.
#[tokio::test]
async fn a_code_that_is_a_barcode_and_a_sku_finds_the_barcode_and_the_other_is_still_reachable()
-> Result<()> {
    let handle = ready().await?;

    // One product's barcode is another product's SKU. It happens: a
    // manufacturer's article number printed as a barcode by one supplier and
    // used as a SKU by another.
    //
    // **The SKU one is created first, deliberately.** With a single
    // `barcode_key = $code OR sku_key = $code LIMIT 1` the database tends to
    // answer with whichever row it reached first, so creating the barcode one
    // first would let the old shape pass by accident of insertion order — a
    // test that measures the fixture rather than the code.
    actions::create(
        &handle,
        NewRecord {
            sku: "8690000000011".into(),
            name: "The valve".into(),
            barcode: Some("8690000000022".into()),
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    actions::create(
        &handle,
        NewRecord {
            sku: "PUMP-1".into(),
            name: "The pump".into(),
            barcode: Some("8690000000011".into()),
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;

    let scanned = actions::scan(&handle, "8690000000011").await?;
    assert_eq!(
        scanned.sku, "PUMP-1",
        "a scanner reads barcodes, so the barcode match is the answer"
    );

    // And the valve is not lost: its own barcode still finds it.
    let by_its_own = actions::scan(&handle, "8690000000022").await?;
    assert_eq!(by_its_own.sku, "8690000000011");
    Ok(())
}

/// A Turkish code is found by the same fold that stored it.
///
/// The fold lives in the database — `fn::fold_key`, which `sku_key` and
/// `barcode_key` are computed with — because a second one written in Rust is a
/// second answer. It was: the schema folded the Turkish dotted I and the scan
/// that looked the row up called `to_lowercase`, which follows the rules of
/// English. A product stored under one key was searched for under another and
/// simply was not there.
#[tokio::test]
async fn a_turkish_code_is_found_by_the_same_fold_that_stored_it() -> Result<()> {
    let handle = ready().await?;
    // turkish-on-purpose: stored in small letters and looked up in capitals, so
    // that the *asking* side is the one that needs the fold. Looking up a
    // lowercase ASCII code would pass with either fold and measure nothing.
    let typed = "izmir-1";
    let asked_as = "İZMİR-1";

    actions::create(&handle, product(typed, "A product")).await?;

    let found = actions::scan(&handle, asked_as).await?;
    assert_eq!(
        found.sku, typed,
        "the same code, whichever case it arrived in — `to_lowercase` in Rust turns the \
         dotted capital into a plain i and a combining dot, which is not what the index holds"
    );

    // And the search box asks the same question the index answers.
    let listing = actions::list(
        &handle,
        Page {
            query: Some(asked_as.into()),
            ..Page::default()
        },
        false,
    )
    .await?;
    assert_eq!(listing.rows.len(), 1, "the search found it too");
    Ok(())
}

// ───────────────────── converting into another kind (ADR 0020) ─────────────────────

/// A syrup kept in kilograms, which a litre of weighs `formula`.
async fn syrup(handle: &Handle, formula: &str) -> Result<xlarge_module_products::model::Record> {
    let made = actions::create(handle, product("SYRUP", "Syrup")).await?;
    actions::update(
        handle,
        &made.id,
        change(
            json!({ "version": made.version, "conversion": { "unit": "L", "formula": formula } }),
        ),
    )
    .await
}

fn asked(qty: &str, unit: &str) -> Converting {
    Converting {
        sku: "SYRUP".into(),
        qty: qty.parse().expect("a decimal"),
        unit: unit.into(),
    }
}

// Spec 003: a derived conversion matches the expected decimal exactly.
#[tokio::test]
async fn a_derived_conversion_matches_the_expected_decimal_exactly() -> Result<()> {
    let handle = ready().await?;
    let kept = syrup(&handle, "1.1").await?;
    assert_eq!(
        kept.conversion
            .as_ref()
            .map(|c| (c.unit.as_str(), c.formula.as_str())),
        Some(("L", "1.1"))
    );
    for (qty, unit, expected) in [
        // A float says 3.3000000000000003.
        ("3", "L", "3.3"),
        // Derived: 500 ML is 0.5 L through uom, then 1.1 each.
        ("500", "ML", "0.55"),
        // Its own kind is uom's, even with a conversion set.
        ("2", "TON", "2000"),
        ("2", "KG", "2"),
    ] {
        let answer = actions::convert(&handle, asked(qty, unit)).await?;
        assert_eq!(
            answer.qty,
            expected
                .parse::<rust_decimal::Decimal>()
                .expect("a decimal"),
            "{qty} {unit}"
        );
        assert_eq!(answer.unit, "KG");
    }
    let eighth = actions::create(&handle, product("EIGHTH", "Eighth")).await?;
    actions::update(
        &handle,
        &eighth.id,
        change(json!({ "version": 1, "conversion": { "unit": "L", "formula": "1 / 8" } })),
    )
    .await?;
    let answer = actions::convert(
        &handle,
        Converting {
            sku: "EIGHTH".into(),
            qty: "3".parse().expect("3"),
            unit: "L".into(),
        },
    )
    .await?;
    assert_eq!(answer.qty.to_string(), "0.375");
    // Asking changed nothing.
    assert_eq!(actions::get(&handle, &kept.id).await?.version, kept.version);
    Ok(())
}

// Spec 003: a division by zero is a named code and nothing is stored.
#[tokio::test]
async fn a_division_by_zero_produces_a_named_code_and_stores_nothing() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("ACID", "Acid")).await?;
    let err = actions::update(
        &handle,
        &made.id,
        change(json!({ "version": 1, "conversion": { "unit": "L", "formula": "1.84 / (2 - 2)" } })),
    )
    .await
    .expect_err("a divisor of zero");
    assert_eq!(err.code, "formula.division_by_zero");
    assert_eq!(err.field.as_deref(), Some("conversion"));
    let after = actions::get(&handle, &made.id).await?;
    assert_eq!((after.version, after.conversion), (1, None));
    Ok(())
}

#[tokio::test]
async fn a_conversion_that_is_not_a_positive_number_or_needs_a_value_is_refused() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("ACID", "Acid")).await?;
    for (formula, code) in [
        ("0", "products.conversion_not_positive"),
        ("1 - 1", "products.conversion_not_positive"),
        ("-0.789", "products.conversion_not_positive"),
        ("density * 0.98", "formula.missing_variable"),
        ("1,84", "formula.syntax"),
        // A tab reads as a space to the engine and is not one of the schema's
        // characters: said here, at where it stands, on the conversion.
        ("1.84\t* 1", "formula.syntax"),
    ] {
        let err = actions::update(
            &handle,
            &made.id,
            change(json!({ "version": 1, "conversion": { "unit": "L", "formula": formula } })),
        )
        .await
        .expect_err(formula);
        assert_eq!(err.code, code, "{formula}");
        assert_eq!(err.field.as_deref(), Some("conversion"), "{formula}");
    }
    assert_eq!(actions::get(&handle, &made.id).await?.version, 1);
    Ok(())
}

#[tokio::test]
async fn a_conversion_never_stays_within_one_kind_and_names_a_unit_that_exists() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("ACID", "Acid")).await?;
    let err = actions::update(
        &handle,
        &made.id,
        change(json!({ "version": 1, "conversion": { "unit": "G", "formula": "1000" } })),
    )
    .await
    .expect_err("grams are uom's business");
    assert_eq!(err.code, "products.conversion_within_one_kind");
    assert_eq!(err.field.as_deref(), Some("conversion"));
    let err = actions::update(
        &handle,
        &made.id,
        change(json!({ "version": 1, "conversion": { "unit": "FURLONG", "formula": "2" } })),
    )
    .await
    .expect_err("no such unit");
    assert_eq!(err.code, "products.no_such_unit");
    assert_eq!(err.field.as_deref(), Some("conversion"));
    Ok(())
}

/// What the database holds without Rust: both or neither, no letters, not the
/// product's own kind — asked by writing the row directly.
#[tokio::test]
async fn the_database_keeps_a_conversion_whole_and_free_of_names() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("ACID", "Acid")).await?;
    let litre: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM uom WHERE code = 'L'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let litre = litre.into_iter().next().expect("a litre");
    for (set, code) in [
        (
            "conversion_unit = type::record('uom', $l)",
            "products.conversion_incomplete",
        ),
        (
            "conversion_formula = '1.84'",
            "products.conversion_incomplete",
        ),
        (
            "conversion_unit = type::record('uom', $l), conversion_formula = 'density * 0.98'",
            "db.invalid_value",
        ),
        (
            "conversion_unit = type::record('uom', $l), conversion_formula = '1,84'",
            "db.invalid_value",
        ),
    ] {
        let err = handle
            .conn()
            .query(format!(
                "UPDATE type::record('product', $p) SET {set}, version += 1"
            ))
            .bind(("p", made.id.clone()))
            .bind(("l", litre.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)
            .expect_err(set);
        assert_eq!(err.code, code, "{set}");
    }
    // The schema's own cap, 500 characters, asked of the database itself:
    // 501 is refused and 500 is not. And another kind than the product's own,
    // and a unit that is not there, each by a direct write.
    let gram: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM uom WHERE code = 'G'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let gram = gram.into_iter().next().expect("a gram");
    let too_long = format!("1{}", "+1".repeat(250));
    let just_right = format!("1{}", "+1".repeat(249));
    assert_eq!((too_long.len(), just_right.len()), (501, 499));
    for (unit, formula, code) in [
        (litre.clone(), too_long, Some("db.invalid_value")),
        (
            gram.clone(),
            "1000".to_string(),
            Some("products.conversion_within_one_kind"),
        ),
        (
            "no-such-unit".to_string(),
            "2".to_string(),
            Some("db.invalid_value"),
        ),
        (litre.clone(), format!("{just_right}0"), None),
    ] {
        let now = actions::get(&handle, &made.id).await?;
        let written = handle
            .conn()
            .query(
                "UPDATE type::record('product', $p)
                 SET conversion_unit = type::record('uom', $u), conversion_formula = $f,
                     version += 1",
            )
            .bind(("p", made.id.clone()))
            .bind(("u", unit.clone()))
            .bind(("f", formula.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from);
        match code {
            Some(code) => assert_eq!(written.expect_err(&formula).code, code, "{unit} {formula}"),
            None => {
                written.expect("500 characters is the cap, not over it");
                assert_eq!(
                    actions::get(&handle, &made.id).await?.version,
                    now.version + 1
                );
            }
        }
    }
    assert_eq!(
        xlarge_platform::formula::MAX_LENGTH,
        500,
        "the schema caps a formula at 500 too, and the two caps are one rule"
    );
    Ok(())
}

#[tokio::test]
async fn an_update_that_omits_the_conversion_leaves_it_and_null_clears_it() -> Result<()> {
    let handle = ready().await?;
    let kept = syrup(&handle, "1.1").await?;
    let renamed = actions::update(
        &handle,
        &kept.id,
        change(json!({ "version": kept.version, "name": "Golden syrup" })),
    )
    .await?;
    assert_eq!(
        renamed.conversion, kept.conversion,
        "rule 17: not named, not touched"
    );
    let cleared = actions::update(
        &handle,
        &kept.id,
        change(json!({ "version": renamed.version, "conversion": null })),
    )
    .await?;
    assert_eq!(cleared.conversion, None);
    Ok(())
}

/// The formula is in the product's own unit: changing that unit and keeping
/// the formula would rescale it a thousandfold, and is refused.
#[tokio::test]
async fn changing_the_own_unit_restates_the_conversion_or_is_refused() -> Result<()> {
    let handle = ready().await?;
    let kept = syrup(&handle, "1.1").await?;
    let err = actions::update(
        &handle,
        &kept.id,
        change(json!({ "version": kept.version, "unit": "G" })),
    )
    .await
    .expect_err("1.1 KG per litre read as grams");
    assert_eq!(err.code, "products.conversion_names_the_old_unit");
    // Restated in the same change, it goes.
    let moved = actions::update(
        &handle,
        &kept.id,
        change(json!({
            "version": kept.version, "unit": "G",
            "conversion": { "unit": "L", "formula": "1100" }
        })),
    )
    .await?;
    assert_eq!(moved.unit, "G");
    Ok(())
}

#[tokio::test]
async fn a_unit_nobody_can_convert_from_is_refused_by_name() -> Result<()> {
    let handle = ready().await?;
    syrup(&handle, "1.1").await?;
    let err = actions::convert(&handle, asked("1", "H"))
        .await
        .expect_err("hours of syrup");
    assert_eq!(err.code, "products.no_conversion");
    assert_eq!(err.params.get("from").map(String::as_str), Some("H"));
    assert_eq!(err.params.get("to").map(String::as_str), Some("KG"));
    let err = actions::convert(&handle, asked("1", "FURLONG"))
        .await
        .expect_err("no such unit");
    assert_eq!(err.code, "products.no_such_unit");
    Ok(())
}

#[tokio::test]
// spec 015
async fn a_product_is_stocked_unless_it_says_it_is_consumable_or_a_service() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("ACID-1", "Sulphuric acid")).await?;
    assert_eq!(made.kind, "stocked");

    let changed = actions::update(
        &handle,
        &made.id,
        Change {
            version: made.version,
            kind: Some("consumable".into()),
            ..Change::default()
        },
    )
    .await?;
    assert_eq!(changed.kind, "consumable");

    let err = actions::create(
        &handle,
        NewRecord {
            kind: Some("gift".into()),
            ..product("GIFT-1", "Gift")
        },
    )
    .await
    .expect_err("not a kind");
    assert!(
        err.code.starts_with("products.") || err.code.starts_with("db."),
        "{}",
        err.code
    );
    Ok(())
}

/// Spec 191: a product invoices on the ordered quantity until it says delivered.
#[tokio::test]
async fn a_product_invoices_on_ordered_quantity_unless_it_says_delivered() -> Result<()> {
    let handle = ready().await?;
    let made = actions::create(&handle, product("ACID-9", "Acid")).await?;
    assert_eq!(made.invoice_policy, "ordered");
    let changed = actions::update(
        &handle,
        &made.id,
        Change {
            version: made.version,
            invoice_policy: Some("delivered".into()),
            ..Change::default()
        },
    )
    .await?;
    assert_eq!(changed.invoice_policy, "delivered");
    let err = actions::update(
        &handle,
        &made.id,
        Change {
            version: changed.version,
            invoice_policy: Some("weekly".into()),
            ..Change::default()
        },
    )
    .await
    .expect_err("not a policy");
    assert_eq!(err.code, "products.bad_invoice_policy");
    assert_eq!(
        actions::get(&handle, &made.id).await?.invoice_policy,
        "delivered"
    );
    Ok(())
}

/// The readme names the schema version the manifest ships.
#[test]
fn the_readme_names_the_schema_version() {
    let readme = include_str!("../README.md");
    let version = xlarge_module_products::manifest()
        .expect("manifest")
        .schema_version;
    assert!(
        readme.contains(&format!("| Schema version | {version} |")),
        "the readme does not name schema version {version}"
    );
}
