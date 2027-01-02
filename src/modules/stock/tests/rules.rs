//! What a warehouse must never be able to do.
//!
//! Every rule here is in the schema, inside the writing transaction, and every
//! test writes **straight to the database** rather than through an action. That
//! is the point: the previous system kept these in handlers, so a second caller
//! — an import, a fixed-up row, a later module — went round them. A rule that
//! holds only on one path is not a rule.

use xlarge_platform::db::{Committed, Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};

/// The refusal a guarded write came back with. `Committed` is not printable, so
/// this stands in for `expect_err`.
fn refusal(result: Result<Committed>, why: &str) -> AppError {
    match result {
        Ok(_) => panic!("{why}"),
        Err(err) => err,
    }
}

/// A workspace with the platform's tables, products, and this module's.
pub(super) async fn ready() -> Result<(Db, Handle, String)> {
    let db = Db::in_memory().await?;
    let (handle, user) = workspace(&db, "acme").await?;
    Ok((db, handle, user))
}

/// One named workspace, built the same way every time.
///
/// Its own function because a rule about two workspaces needs a second one that
/// is identical in every respect except its name — a fixture that built the
/// other one differently would be proving something about the difference.
async fn workspace(db: &Db, name: &str) -> Result<(Handle, String)> {
    let (handle, user) = migrated(db, name).await?;

    // Two places and a product, which is the smallest thing a move needs.
    handle
        .conn()
        .query(
            "CREATE stock_location:stock SET code = 'STOCK', name = 'Warehouse',
                 kind = 'internal';
             CREATE stock_location:line SET code = 'LINE', name = 'Production line',
                 kind = 'production', issues_to_work = true;
             CREATE stock_location:scrap SET code = 'SCRAP', name = 'Scrap',
                 kind = 'scrap';
             CREATE stock_location:supplier SET code = 'SUPPLIER', name = 'Suppliers',
                 kind = 'supplier';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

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
    Ok((handle, user))
}

/// A workspace with the tables and a person, and nothing in them.
///
/// What a rule about seeding needs: a fixture that had already made the places
/// would be measuring the fixture.
async fn migrated(db: &Db, name: &str) -> Result<(Handle, String)> {
    let handle = db.tenant(&TenantId::parse(name)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    // What this module adds to another module's table, in the second pass the
    // contract describes.
    xlarge_module_stock::extend(&handle).await?;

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
    Ok((handle, user.id))
}

/// The id of the one product this fixture makes.
pub(super) async fn product(handle: &Handle) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT record::id(id) AS id FROM product ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows[0]["id"].as_str().expect("a product").to_string())
}

/// One signed line, written straight to the ledger.
pub(super) async fn move_stock(
    handle: &Handle,
    by: &str,
    product: &str,
    location: &str,
    qty: &str,
    reason: &str,
) -> Result<Committed> {
    handle
        .guarded(
            "CREATE stock_move SET
                 product = type::record('product', $product),
                 location = type::record('stock_location', $location),
                 qty = type::decimal($qty),
                 reason = $reason,
                 by = type::record('app_user', $by)",
        )
        .bind("product", product)
        .bind("location", location)
        .bind("qty", qty)
        .bind("reason", reason)
        .bind("by", by)
        .run()
        .await
}

async fn on_hand(handle: &Handle, product: &str, location: &str) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT math::sum(qty) AS q FROM stock_move
             WHERE product = type::record('product', $p)
                   AND location = type::record('stock_location', $l)
             GROUP ALL",
        )
        .bind(("p", product.to_string()))
        .bind(("l", location.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row["q"].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            rows.first()
                .map(|r| r["q"].to_string())
                .unwrap_or("0".into())
        }))
}

/// A move that would take a place below zero is refused, and nothing is
/// written — not the move, not a half-written line, not a total.
// invariant 214, 256
#[tokio::test]
async fn a_move_that_would_take_a_location_below_zero_is_refused_by_throw() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;

    move_stock(&handle, &who, &acid, "stock", "10", "receipt").await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "10");

    let refused = refusal(
        move_stock(&handle, &who, &acid, "stock", "-11", "issue").await,
        "eleven cannot leave a place that has ten",
    );
    assert_eq!(refused.code, "stock.would_go_negative");
    assert_eq!(refused.field.as_deref(), Some("qty"));
    // And it says what a person needs to act: where, how much is there, and how
    // much was asked for. "There is not that much here" is a sentence somebody
    // has to go and investigate; this one they can read.
    assert_eq!(
        refused.params.get("place").map(String::as_str),
        Some("STOCK")
    );
    assert_eq!(
        refused.params.get("available").map(String::as_str),
        Some("10")
    );
    assert_eq!(refused.params.get("asked").map(String::as_str), Some("11"));
    assert!(!refused.params.contains_key("lot"), "{refused:?}");

    // Nothing was written on the way to finding that out.
    assert_eq!(
        on_hand(&handle, &acid, "stock").await?,
        "10",
        "the refused move changed the quantity"
    );
    let lines: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT qty FROM stock_move")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        lines.len(),
        1,
        "the refused move left a line behind: {lines:?}"
    );
    Ok(())
}

/// A place or a batch whose code carries a quote still gets the refusal it
/// earned, and not a 500.
///
/// The guard builds its refusal's parameters as JSON text, and a code is a
/// person's own word: `12"` is an ordinary supplier batch number and a
/// backslash is a keystroke. Interpolated raw, the code closed the string early
/// and the whole refusal stopped being JSON — so the platform could not read
/// the code out of it and answered `db.unexpected`, 500, for every move at that
/// place or of that batch, for ever. The commonest refusal in a warehouse
/// became the one nobody could act on.
// invariant 214, 256
#[tokio::test]
async fn a_code_with_a_quote_in_it_still_answers_with_the_refusal_it_earned() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;

    // A place added through the ordinary door: nothing constrains the charset,
    // and a person naming an annexe `A"B` is not doing anything wrong.
    actions::add_location(
        &handle,
        NewLocation {
            code: "A\"B".into(),
            name: "Annexe".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: None,
        },
    )
    .await?;
    let refused = actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "A\"B", "SCRAP", "5"),
        TODAY,
    )
    .await
    .expect_err("five cannot leave a place that holds nothing");
    assert_eq!(refused.code, "stock.would_go_negative", "{refused:?}");
    assert_eq!(refused.field.as_deref(), Some("qty"));
    assert_eq!(refused.status, 400);
    assert_eq!(
        refused.params.get("place").map(String::as_str),
        Some("A\"B"),
        "the place's own code did not survive the refusal: {refused:?}"
    );

    // Nothing has moved yet — every write above was refused — so the product
    // can still be put into batches.
    lot_tracked(&handle, &acid).await?;
    for (code, expires) in [("12\"", None), ("L\\X", Some("2020-01-01"))] {
        actions::find_or_create_lot(
            &handle,
            NewLot {
                sku: "ACID-1".into(),
                code: code.into(),
                produced_on: None,
                expires_on: expires.map(str::to_string),
            },
        )
        .await?;
    }
    let carrying = |lot: &str, from: &str, to: &str, qty: &str| Moving {
        lot: Some(lot.into()),
        ..moving("ACID-1", from, to, qty)
    };
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        carrying("12\"", "SUPPLIER", "STOCK", "10"),
        TODAY,
    )
    .await?;

    // The batch's code rides the same refusal, and a backslash breaks a JSON
    // string as surely as a quote does.
    let refused = actions::move_stock(
        &handle,
        &who,
        "issue",
        carrying("12\"", "STOCK", "SCRAP", "11"),
        TODAY,
    )
    .await
    .expect_err("eleven cannot leave a batch that has ten");
    assert_eq!(refused.code, "stock.lot_would_go_negative", "{refused:?}");
    assert_eq!(refused.params.get("lot").map(String::as_str), Some("12\""));
    // An issue that outlasted a crowd on this shelf (spec 141) is told the same
    // shortage when the shelf is short, and stays busy when it is not.
    let told = actions::after_the_crowd(&handle, &carrying("12\"", "STOCK", "SCRAP", "11"))
        .await?
        .expect("eleven is short of ten");
    assert_eq!(
        (
            told.code.as_str(),
            told.field.as_deref(),
            told.params.get("lot").map(String::as_str),
            told.params.get("place").map(String::as_str),
            told.params.get("available").map(String::as_str),
        ),
        (
            "stock.lot_would_go_negative",
            Some("qty"),
            Some("12\""),
            Some("STOCK"),
            Some("10")
        )
    );
    assert!(
        actions::after_the_crowd(&handle, &carrying("12\"", "STOCK", "SCRAP", "5"))
            .await?
            .is_none(),
        "five is on the shelf: busy, not short"
    );
    assert_eq!(
        refused.params.get("place").map(String::as_str),
        Some("STOCK")
    );

    actions::move_stock(
        &handle,
        &who,
        "receipt",
        carrying("L\\X", "SUPPLIER", "STOCK", "10"),
        TODAY,
    )
    .await?;
    let refused = actions::move_stock(
        &handle,
        &who,
        "issue",
        carrying("L\\X", "STOCK", "LINE", "1"),
        TODAY,
    )
    .await
    .expect_err("a batch past its day, issued to work");
    assert_eq!(refused.code, "stock.lot_expired", "{refused:?}");
    assert_eq!(refused.params.get("lot").map(String::as_str), Some("L\\X"));
    assert_eq!(
        refused.params.get("expiredOn").map(String::as_str),
        Some("2020-01-01")
    );
    Ok(())
}

/// A move equal to what is there is allowed, and leaves zero.
// invariant 256
#[tokio::test]
async fn a_move_equal_to_what_is_there_is_allowed_and_leaves_zero() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;

    move_stock(&handle, &who, &acid, "stock", "10", "receipt").await?;
    move_stock(&handle, &who, &acid, "stock", "-10", "issue").await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "0");
    Ok(())
}

/// A move out of a supplier place is not checked for availability.
///
/// A receipt is a move out of `supplier` and into the warehouse, and the
/// supplier has no shelf here: a negative balance there is not a shortage, it
/// is a count of everything that has ever come from them.
// invariant 255
#[tokio::test]
async fn a_move_from_a_supplier_location_is_not_checked_for_availability() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;

    // Straight below zero, first move ever, and allowed.
    move_stock(&handle, &who, &acid, "supplier", "-10", "receipt").await?;
    assert_eq!(on_hand(&handle, &acid, "supplier").await?, "-10");

    // And the internal side of the same receipt behaves as it always does.
    move_stock(&handle, &who, &acid, "stock", "10", "receipt").await?;
    let refused = refusal(
        move_stock(&handle, &who, &acid, "stock", "-11", "issue").await,
        "the warehouse is still a warehouse",
    );
    assert_eq!(refused.code, "stock.would_go_negative");
    Ok(())
}

/// A recorded move cannot be updated or deleted, by anybody, through any door.
// invariant 239
#[tokio::test]
async fn a_recorded_move_cannot_be_updated_or_deleted() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    move_stock(&handle, &who, &acid, "stock", "10", "receipt").await?;

    for (what, statement) in [
        ("an update", "UPDATE stock_move SET qty = 999dec"),
        ("a delete", "DELETE stock_move"),
        (
            "an update by id",
            "UPDATE (SELECT VALUE id FROM stock_move)[0] SET qty = 1dec",
        ),
    ] {
        let refused = refusal(
            handle.guarded(statement).run().await,
            &format!("{what} on the ledger must be refused"),
        );
        assert_eq!(refused.code, "stock.move_immutable", "{what}");
    }

    assert_eq!(
        on_hand(&handle, &acid, "stock").await?,
        "10",
        "the ledger moved"
    );
    Ok(())
}

/// A lot, written straight to the table.
async fn a_lot(
    handle: &Handle,
    product: &str,
    code: &str,
    expires: Option<&str>,
) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "CREATE stock_lot SET
                 product = type::record('product', $product),
                 code = $code,
                 -- Brackets: `??` binds looser than `=`, so without them this
                 -- takes the NONE branch whenever there *is* a date.
                 expires_on = $expires ?? NONE
             RETURN record::id(id) AS id",
        )
        .bind(("product", product.to_string()))
        .bind(("code", code.to_string()))
        .bind(("expires", expires.map(str::to_string)))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows[0]["id"].as_str().expect("a lot").to_string())
}

/// One signed line naming a lot.
async fn move_lot(
    handle: &Handle,
    by: &str,
    product: &str,
    lot: &str,
    location: &str,
    qty: &str,
    reason: &str,
) -> Result<Committed> {
    handle
        .guarded(
            "CREATE stock_move SET
                 product = type::record('product', $product),
                 lot = type::record('stock_lot', $lot),
                 location = type::record('stock_location', $location),
                 qty = type::decimal($qty),
                 reason = $reason,
                 by = type::record('app_user', $by),
                 moved_on = $on_day",
        )
        .bind("on_day", TODAY)
        .bind("product", product)
        .bind("lot", lot)
        .bind("location", location)
        .bind("qty", qty)
        .bind("reason", reason)
        .bind("by", by)
        .run()
        .await
}

async fn lot_tracked(handle: &Handle, product: &str) -> Result<()> {
    handle
        .conn()
        .query("UPDATE type::record('product', $p) SET stock_lot_tracked = true, version += 1")
        .bind(("p", product.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// A move cannot carry another product's lot.
// invariant 271
#[tokio::test]
async fn a_move_cannot_carry_another_products_lot() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    let other = xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BASE-1".into(),
            name: "Caustic soda".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let theirs = a_lot(&handle, &other.id, "L-1", None).await?;

    let refused = refusal(
        move_lot(&handle, &who, &acid, &theirs, "stock", "10", "receipt").await,
        "a lot of another product must not be movable as this one",
    );
    assert_eq!(refused.code, "stock.lot_of_another_product");
    assert_eq!(refused.field.as_deref(), Some("lot"));
    Ok(())
}

/// An outbound move on a tracked product is checked against its own lot, not
/// the product total.
///
/// This is the previous system's live defect: it treated a missing lot as *all
/// lots*, so an issue with no lot named was checked against the sum of every
/// lot and passed while the lot it meant was empty. Two halves — a move on a
/// tracked product must name a lot, and the balance is the lot's.
// invariant 1128
#[tokio::test]
async fn an_outbound_move_on_a_tracked_product_is_checked_against_its_own_lot() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;

    let full = a_lot(&handle, &acid, "FULL", None).await?;
    let empty = a_lot(&handle, &acid, "EMPTY", None).await?;
    move_lot(&handle, &who, &acid, &full, "stock", "100", "receipt").await?;

    // A hundred are in the warehouse, and none of them are this lot.
    let refused = refusal(
        move_lot(&handle, &who, &acid, &empty, "stock", "-1", "issue").await,
        "an empty lot is empty however much of the product is there",
    );
    // Its own code, because the sentence names the batch: a refusal that said
    // only "there is not that much here" would send somebody to look at the
    // product's total, which is exactly the mistake the previous system made
    // for them.
    assert_eq!(refused.code, "stock.lot_would_go_negative");
    assert_eq!(refused.params.get("lot").map(String::as_str), Some("EMPTY"));
    assert_eq!(
        refused.params.get("available").map(String::as_str),
        Some("0")
    );
    assert_eq!(refused.params.get("asked").map(String::as_str), Some("1"));
    assert_eq!(
        refused.params.get("place").map(String::as_str),
        Some("STOCK")
    );

    // And a move with no lot at all is refused before it can be checked against
    // the product's total, which is the door the previous system left open.
    let no_lot = refusal(
        move_stock(&handle, &who, &acid, "stock", "-1", "issue").await,
        "a tracked product moves by its lot",
    );
    assert_eq!(no_lot.code, "stock.lot_required");
    assert_eq!(no_lot.field.as_deref(), Some("lot"));
    Ok(())
}

/// A lot code is unique per product, without case — and free in the next
/// product.
// invariant 274
#[tokio::test]
async fn a_lot_code_is_unique_per_product_without_case() -> Result<()> {
    let (_db, handle, _who) = ready().await?;
    let acid = product(&handle).await?;
    a_lot(&handle, &acid, "L-2026-01", None).await?;

    for taken in ["L-2026-01", "l-2026-01", "L-2026-01  "] {
        let err = a_lot(&handle, &acid, taken, None)
            .await
            .expect_err("{taken} is the same lot code");
        assert_eq!(err.code, "db.duplicate", "{taken}");
    }

    // Two suppliers may use one batch number for two different things, and
    // refusing the second would be refusing the truth.
    let other = xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BASE-1".into(),
            name: "Caustic soda".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    a_lot(&handle, &other.id, "L-2026-01", None).await?;
    Ok(())
}

/// A lot's expiry cannot be before its production date.
// invariant 1126
#[tokio::test]
async fn a_lots_expiry_cannot_be_before_its_production_date() -> Result<()> {
    let (_db, handle, _who) = ready().await?;
    let acid = product(&handle).await?;

    let refused = handle
        .conn()
        .query(
            "CREATE stock_lot SET product = type::record('product', $p), code = 'BACKWARDS',
                 produced_on = '2026-06-01', expires_on = '2026-01-01'",
        )
        .bind(("p", acid.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a shelf life cannot end before it starts");
    assert_eq!(refused.code, "stock.expiry_before_production");
    assert_eq!(refused.field.as_deref(), Some("expiresOn"));

    // The right way round is fine, and so is a lot with neither date.
    handle
        .conn()
        .query(
            "CREATE stock_lot SET product = type::record('product', $p), code = 'FORWARD',
                 produced_on = '2026-01-01', expires_on = '2026-06-01'",
        )
        .bind(("p", acid))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// An expired lot is not issued to work, and scrapping it is the one exemption.
// invariant 1127
#[tokio::test]
async fn an_outbound_move_of_an_expired_lot_is_refused_and_scrapping_it_is_not() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    let stale = a_lot(&handle, &acid, "STALE", Some("2020-01-01")).await?;
    let fresh = a_lot(&handle, &acid, "FRESH", Some("2099-01-01")).await?;

    move_lot(&handle, &who, &acid, &stale, "stock", "10", "receipt").await?;
    move_lot(&handle, &who, &acid, &fresh, "stock", "10", "receipt").await?;

    // The production line issues to work, so an expired drum does not go there.
    let refused = refusal(
        move_lot(&handle, &who, &acid, &stale, "line", "5", "issue").await,
        "an expired lot must not be issued to work",
    );
    assert_eq!(refused.code, "stock.lot_expired");
    assert_eq!(refused.field.as_deref(), Some("lot"));

    // A fresh one goes.
    move_lot(&handle, &who, &acid, &fresh, "line", "5", "issue").await?;

    // And the expired one can still be thrown away: the exemption is the
    // destination's property, not the caller's.
    move_lot(&handle, &who, &acid, &stale, "scrap", "10", "scrap").await?;
    Ok(())
}

/// A batch past its day does not leave for a customer either, and the places
/// that say so are the ones a new workspace is given — not places this test
/// made, which would prove the test's places. Decided 2026-09-19; before it, a
/// customer place did not issue to work and an expired batch could be sold.
// invariant 1127
#[tokio::test]
async fn an_expired_lot_is_not_sent_to_a_customer_from_the_places_a_workspace_starts_with()
-> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, who) = migrated(&db, "acme").await?;
    assert!(
        xlarge_module_stock::seed(&handle).await?.is_some(),
        "the first seed runs"
    );
    // The six it is sown with, and the place in transit (spec 017).
    assert_eq!(
        places(&handle).await?.len(),
        7,
        "the module's seed brings the places"
    );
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
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;
    for (code, expires) in [("OLD", "2026-09-17"), ("NEW", "2099-01-01")] {
        actions::find_or_create_lot(
            &handle,
            NewLot {
                sku: "ACID-1".into(),
                code: code.into(),
                produced_on: None,
                expires_on: Some(expires.into()),
            },
        )
        .await?;
    }
    let carrying = |lot: &str, from: &str, to: &str| Moving {
        sku: "ACID-1".into(),
        lot: Some(lot.into()),
        from: from.into(),
        to: to.into(),
        qty: "1".parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    };
    for lot in ["OLD", "NEW"] {
        actions::move_stock(
            &handle,
            &who,
            "receipt",
            carrying(lot, "SUPPLIER", "STOCK"),
            "2026-09-01",
        )
        .await?;
    }

    let refused = actions::move_stock(
        &handle,
        &who,
        "issue",
        carrying("OLD", "STOCK", "CUSTOMER"),
        TODAY,
    )
    .await
    .expect_err("a batch past its day, sold");
    assert_eq!(refused.code, "stock.lot_expired");
    assert_eq!(refused.field.as_deref(), Some("lot"));
    let sold: Vec<i64> = handle
        .conn()
        .query("SELECT VALUE count() FROM stock_move WHERE location.code = 'CUSTOMER' GROUP ALL")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(
        sold.iter().all(|n| *n == 0),
        "the refused sale wrote a line: {sold:?}"
    );

    // A second customer place, added by the same person through the ordinary
    // door, is a customer place too.
    //
    // The exemption is a property of where the goods are going, so it cannot be
    // a flag whoever adds the place leaves out: `issuesToWork` is absent from
    // this request exactly as it is absent from a form that does not know the
    // flag exists. A customer is a customer, and the expired batch does not go
    // there either.
    let asked: NewLocation = serde_json::from_value(serde_json::json!({
        "code": "CUST2",
        "name": "A second customer",
        "kind": "customer",
    }))
    .expect("what a caller sends");
    let second = actions::add_location(&handle, asked).await?;
    assert!(
        second.issues_to_work,
        "a customer place was added that does not issue to work: {second:?}"
    );
    let refused = actions::move_stock(
        &handle,
        &who,
        "issue",
        carrying("OLD", "STOCK", "CUST2"),
        TODAY,
    )
    .await
    .expect_err("a batch past its day, sold to a customer place somebody added");
    assert_eq!(refused.code, "stock.lot_expired", "{refused:?}");

    // Nor written straight to the table: the rule is the place's, so a row that
    // says a customer does not issue to work is refused where it is written.
    let direct = handle
        .conn()
        .query(
            "CREATE stock_location SET code = 'CUST3', name = 'A third customer',
                 kind = 'customer', issues_to_work = false",
        )
        .await
        .map_err(AppError::from)?
        .check();
    let direct = AppError::from(
        direct.expect_err("a customer place that does not issue to work was written"),
    );
    assert_eq!(direct.code, "stock.place_issues_to_work", "{direct:?}");

    // A batch in date goes, and the expired one can still be thrown away.
    actions::move_stock(
        &handle,
        &who,
        "issue",
        carrying("NEW", "STOCK", "CUSTOMER"),
        TODAY,
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "scrap",
        carrying("OLD", "STOCK", "SCRAP"),
        TODAY,
    )
    .await?;
    Ok(())
}

/// A customer or production place an older build wrote without the flag, and
/// without a warehouse, is brought to the floor by the upgrade. The event that
/// refuses such a row is defined again before the recompute, so the warehouse
/// pass that rewrites the row would otherwise be refused and stop the upgrade,
/// and the place would keep taking expired batches until somebody fixed it.
// invariant 1127
#[tokio::test]
async fn an_old_customer_or_production_place_is_brought_to_the_floor_on_upgrade() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, who) = migrated(&db, "acme").await?;
    assert!(
        xlarge_module_stock::seed(&handle).await?.is_some(),
        "the first seed runs"
    );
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
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;
    actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "ACID-1".into(),
            code: "OLD".into(),
            produced_on: None,
            expires_on: Some("2026-09-17".into()),
        },
    )
    .await?;
    let carrying = |from: &str, to: &str| Moving {
        sku: "ACID-1".into(),
        lot: Some("OLD".into()),
        from: from.into(),
        to: to.into(),
        qty: "1".parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    };
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        carrying("SUPPLIER", "STOCK"),
        "2026-09-01",
    )
    .await?;

    // What a build before the floor could leave behind.
    handle
        .conn()
        .query(
            "REMOVE EVENT stock_location_of_these_kinds_issues_to_work ON TABLE stock_location;
             CREATE stock_location SET code = 'CUST2', name = 'A second customer',
                 kind = 'customer', issues_to_work = false;
             CREATE stock_location SET code = 'LINE2', name = 'A second line',
                 kind = 'production', issues_to_work = false;
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    xlarge_module_stock::migrate(&handle).await?;

    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Place {
        code: String,
        issues_to_work: bool,
        warehouse: Option<String>,
        version: i64,
    }
    let read = || async {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(
                "SELECT code, issues_to_work, version,
                     IF warehouse != NONE THEN <string> warehouse END AS warehouse
                 FROM stock_location WHERE code IN ['CUST2', 'LINE2'] ORDER BY code",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        let rows: Vec<Place> =
            serde_json::from_value(serde_json::Value::Array(rows)).expect("the places as read");
        Result::<Vec<Place>>::Ok(rows)
    };
    let upgraded = read().await?;
    assert_eq!(upgraded.len(), 2, "{upgraded:?}");
    for place in &upgraded {
        assert!(place.issues_to_work, "not brought to the floor: {place:?}");
        assert!(place.warehouse.is_some(), "no warehouse: {place:?}");
    }

    let refused = actions::move_stock(&handle, &who, "issue", carrying("STOCK", "CUST2"), TODAY)
        .await
        .expect_err("a batch past its day, sold to an old customer place");
    assert_eq!(refused.code, "stock.lot_expired", "{refused:?}");

    // A second run finds nothing below the floor and writes nothing.
    handle
        .conn()
        .query("UPDATE _schema_version:stock SET fingerprint = NONE;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&handle).await?;
    assert_eq!(read().await?, upgraded, "the second run wrote a place");
    Ok(())
}

/// The floor's own `UPDATE … SET issues_to_work` takes the flag out of the
/// filling of missing fields for the whole table, so the upgrade fills it
/// itself on the other kinds: an internal or supplier place an older build
/// wrote without it reads as not issuing to work, and one written as issuing
/// to work keeps it.
// invariant 1127
#[tokio::test]
async fn an_old_place_of_another_kind_without_the_flag_is_given_false_on_upgrade() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, _who) = migrated(&db, "acme").await?;
    assert!(
        xlarge_module_stock::seed(&handle).await?.is_some(),
        "the first seed runs"
    );

    // What a build before the flag could leave behind: rows with no flag at
    // all, on places that already have their warehouse and usage, and one
    // internal place that was set to issue to work.
    handle
        .conn()
        .query(
            "CREATE stock_location SET code = 'LINE3', name = 'A line shelf',
                 kind = 'internal', usage = 'internal', warehouse = stock_warehouse:ana,
                 issues_to_work = true;
             REMOVE FIELD issues_to_work ON TABLE stock_location;
             CREATE stock_location SET code = 'DOCK2', name = 'A second dock',
                 kind = 'internal', usage = 'internal', warehouse = stock_warehouse:ana;
             CREATE stock_location SET code = 'VEND2', name = 'A second supplier',
                 kind = 'supplier', usage = 'supplier', warehouse = stock_warehouse:ana;
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    xlarge_module_stock::migrate(&handle).await?;

    let read = || async {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(
                "SELECT code, issues_to_work, version FROM stock_location
                 WHERE code IN ['DOCK2', 'LINE3', 'VEND2'] ORDER BY code",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Result::<Vec<serde_json::Value>>::Ok(rows)
    };
    let upgraded = read().await?;
    let flags: Vec<(String, serde_json::Value)> = upgraded
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap_or_default().to_string(),
                row["issues_to_work"].clone(),
            )
        })
        .collect();
    assert_eq!(
        flags,
        [
            ("DOCK2".to_string(), serde_json::json!(false)),
            ("LINE3".to_string(), serde_json::json!(true)),
            ("VEND2".to_string(), serde_json::json!(false)),
        ],
        "{upgraded:?}"
    );

    // A second run finds nothing missing and writes nothing.
    handle
        .conn()
        .query("UPDATE _schema_version:stock SET fingerprint = NONE;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&handle).await?;
    assert_eq!(read().await?, upgraded, "the second run wrote a place");
    Ok(())
}

/// A customer place an older build wrote before the flag existed, with no
/// `issues_to_work` value on its row, is brought to the floor by the upgrade
/// and comes up issuing to work.
#[tokio::test]
async fn an_old_customer_place_with_no_flag_is_brought_to_the_floor_on_upgrade() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, _who) = migrated(&db, "acme").await?;
    assert!(
        xlarge_module_stock::seed(&handle).await?.is_some(),
        "the first seed runs"
    );

    // A build from before the flag had neither the field nor the event that
    // refuses a customer place without it.
    handle
        .conn()
        .query(
            "REMOVE EVENT stock_location_of_these_kinds_issues_to_work ON TABLE stock_location;
             REMOVE FIELD issues_to_work ON TABLE stock_location;
             CREATE stock_location SET code = 'CUST2', name = 'A customer from before the flag',
                 kind = 'customer';
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    xlarge_module_stock::migrate(&handle).await?;

    let flags: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE issues_to_work FROM stock_location WHERE code = 'CUST2'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        flags,
        [serde_json::json!(true)],
        "the old customer place did not come up issuing to work"
    );
    Ok(())
}

/// A customer place an older build wrote with the flag false, already on its
/// warehouse and usage, is brought to the floor by the upgrade even though the
/// warehouse pass does not rewrite the row.
#[tokio::test]
async fn an_old_customer_place_with_a_warehouse_is_brought_to_the_floor_on_upgrade() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, _who) = migrated(&db, "acme").await?;
    assert!(
        xlarge_module_stock::seed(&handle).await?.is_some(),
        "the first seed runs"
    );

    handle
        .conn()
        .query(
            "REMOVE EVENT stock_location_of_these_kinds_issues_to_work ON TABLE stock_location;
             CREATE stock_location SET code = 'CUST2', name = 'A second customer',
                 kind = 'customer', issues_to_work = false,
                 usage = 'customer', warehouse = stock_warehouse:ana;
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    xlarge_module_stock::migrate(&handle).await?;

    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Place {
        issues_to_work: bool,
        usage: Option<String>,
        warehouse: Option<String>,
        version: i64,
    }
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT issues_to_work, usage, version,
                 IF warehouse != NONE THEN record::id(warehouse) END AS warehouse
             FROM stock_location WHERE code = 'CUST2'",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let rows: Vec<Place> =
        serde_json::from_value(serde_json::Value::Array(rows)).expect("the place as read");
    assert_eq!(
        rows,
        [Place {
            issues_to_work: true,
            usage: Some("customer".into()),
            warehouse: Some("ana".into()),
            version: 2,
        }],
        "the old customer place was not brought to the floor by itself"
    );
    Ok(())
}

// ───────────────────── counted in another unit (ADR 0020) ─────────────────────

/// ACID-1 is kept in KG. With a litre weighing `formula` of it, when given.
async fn acid_by_the_litre(handle: &Handle, formula: &str) -> Result<()> {
    let acid = xlarge_module_products::published::by_sku(handle, "ACID-1")
        .await?
        .expect("the fixture's product");
    let now = xlarge_module_products::actions::get(handle, &acid.id).await?;
    xlarge_module_products::actions::update(
        handle,
        &acid.id,
        serde_json::from_value(serde_json::json!({
            "version": now.version,
            "conversion": { "unit": "L", "formula": formula }
        }))
        .expect("a change"),
    )
    .await?;
    Ok(())
}

fn counted(qty: &str, unit: &str, from: &str, to: &str, value: Option<&str>) -> Moving {
    Moving {
        unit: Some(unit.into()),
        value: value.map(|v| v.parse().expect("a value")),
        ..moving("ACID-1", from, to, qty)
    }
}

// Spec 003: two tonnes ordered are two thousand kilograms on hand — and two
// litres of a product whose litre weighs 1.84 are 3.68 kilograms, which is the
// derived conversion the formula engine exists for.
// invariant 219
#[tokio::test]
async fn two_tonnes_ordered_are_two_thousand_kilograms_on_hand() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("2", "TON", "SUPPLIER", "STOCK", Some("6000")),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "2000");
    // Rule 219's own example: 2 TON worth 6000 is 3 a kilogram.
    let cost = actions::cost(&handle, "ACID-1").await?;
    assert_eq!(
        cost.average.map(|a| a.normalize().to_string()),
        Some("3".into())
    );

    acid_by_the_litre(&handle, "1.84").await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("2", "L", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "2003.68");
    Ok(())
}

/// A conversion that never ends is cut once, to six places half to even, so
/// what really arrived can leave: a third of a kilogram a litre, three litres
/// in, one kilogram out, and nothing left over.
#[tokio::test]
async fn a_conversion_that_never_ends_is_cut_once_and_what_arrived_can_leave() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    acid_by_the_litre(&handle, "1 / 3").await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("3", "L", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "1");
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "1"),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "0");

    // A seventh: 7 L in is 1.000000 KG after the cut, not 1.0000000000000000000000000003.
    acid_by_the_litre(&handle, "1 / 7").await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("7", "L", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "1"),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "0");
    assert_eq!(actions::CONVERTED_PLACES, 6);

    // The rule is half to even, at six places: a converted 0.0000025 is
    // 0.000002. Half up would book 0.000003, five places would refuse it as
    // nothing, and seven would keep 0.0000025.
    acid_by_the_litre(&handle, "0.0000025").await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("1", "L", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "0.000002");

    // Naming the product's own unit is not a conversion, and is not cut: the
    // same move books the same with the unit or without it.
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("1.2345675", "KG", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "1.2345695");
    Ok(())
}

/// A unit the product cannot be counted in is refused and nothing moves; and
/// a formula written into the row some other way that turns a receipt into a
/// withdrawal is refused too, because the converted quantity is checked.
#[tokio::test]
async fn a_move_in_a_unit_the_product_cannot_be_counted_in_is_refused_and_nothing_moves()
-> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    let refused = actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("1", "H", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await
    .expect_err("an hour of acid");
    assert_eq!(refused.code, "products.no_conversion");
    assert_eq!(refused.field.as_deref(), Some("unit"));

    // Past Rust's check, straight into the row: the database refuses a
    // letter, not a sign, so `-1` is stored — and every use reads it again.
    handle
        .conn()
        .query(
            "UPDATE product SET conversion_unit = (SELECT VALUE id FROM uom WHERE code = 'L')[0],
                 conversion_formula = '0 - 1', version += 1",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let refused = actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("1", "L", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await
    .expect_err("a receipt that would take stock out");
    assert_eq!(refused.code, "products.conversion_not_positive");
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "0");

    // And a quantity the six places cut to nothing is no move: a tenth of a
    // litre of something a litre of which is a milligram.
    handle
        .conn()
        .query("UPDATE product SET conversion_formula = '0.000001', version += 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let refused = actions::move_stock(
        &handle,
        &who,
        "receipt",
        counted("0.1", "L", "SUPPLIER", "STOCK", None),
        TODAY,
    )
    .await
    .expect_err("a receipt of nothing");
    assert_eq!(refused.code, "stock.quantity_must_be_positive");
    assert_eq!(refused.field.as_deref(), Some("qty"));
    let lines: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT id FROM stock_move")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(lines.is_empty(), "a refused move left a line: {lines:?}");
    Ok(())
}

use xlarge_module_stock::actions;
use xlarge_module_stock::model::{KeepingInBatches, Moving, NewLocation, NewLot, NewLotEvent};
use xlarge_platform::page::Page;

/// The workspace's day the tests move stock on. Lots in these tests expire in
/// 2020 or 2099, so any day between says the same.
const TODAY: &str = "2026-09-18";

fn moving(sku: &str, from: &str, to: &str, qty: &str) -> Moving {
    Moving {
        sku: sku.into(),
        lot: None,
        from: from.into(),
        to: to.into(),
        qty: qty.parse().expect("a decimal"),
        unit: None,
        value: None,
        reference: None,
    }
}

/// The goods move and the reply is lost. The move is found again by its own
/// lines and answered as made: whoever moves several goods, and takes them back
/// when one is refused, does not leave this one moved.
#[tokio::test]
async fn a_move_whose_reply_was_lost_is_answered_and_made_once() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    let lines = xlarge_platform::db::reply_lost(
        |body| body.contains("CREATE type::record('stock_move', $out_id)"),
        actions::move_stock(
            &handle,
            &who,
            "receipt",
            moving("ACID-1", "SUPPLIER", "STOCK", "10"),
            TODAY,
        ),
    )
    .await?;
    assert_eq!(lines.len(), 2);
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "10");
    assert_eq!(on_hand(&handle, &acid, "supplier").await?, "-10");
    Ok(())
}

/// A transfer is two lines in one transaction, and a refusal on the second
/// takes the first with it.
///
/// The previous system wrote one row per move and left the other side implicit,
/// so a half-written transfer was a state it could really reach.
// invariant 243
#[tokio::test]
async fn a_refused_move_leaves_the_quantity_exactly_as_it_was() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;

    // Ten arrive from the supplier: out of `supplier`, into `stock`.
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("ACID-1", "SUPPLIER", "STOCK", "10"),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "10");
    assert_eq!(on_hand(&handle, &acid, "supplier").await?, "-10");

    // Eleven cannot leave. The line *into* the production line would be fine on
    // its own; it is the line out of the warehouse that is refused, and both
    // go together.
    let refused = actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "11"),
        TODAY,
    )
    .await
    .expect_err("eleven cannot leave a warehouse holding ten");
    assert_eq!(refused.code, "stock.would_go_negative");

    assert_eq!(on_hand(&handle, &acid, "stock").await?, "10");
    assert_eq!(
        on_hand(&handle, &acid, "line").await?,
        "0",
        "the half of the transfer that would have succeeded was written"
    );

    let lines: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT qty FROM stock_move")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(lines.len(), 2, "the refused transfer left lines: {lines:?}");
    Ok(())
}

/// The same batch delivered twice is the same batch.
// invariant 267
#[tokio::test]
async fn finding_or_creating_a_lot_by_code_twice_returns_the_same_lot() -> Result<()> {
    let (_db, handle, _who) = ready().await?;

    let first = actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "ACID-1".into(),
            code: "L-2026-01".into(),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    // The second delivery note, in a different hand, in capitals.
    let second = actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "acid-1".into(),
            code: "  l-2026-01  ".into(),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    assert_eq!(first.id, second.id, "two rows for one batch");

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code FROM stock_lot")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(rows.len(), 1);
    Ok(())
}

/// Average cost is computed from the ledger at read time.
///
/// Nothing is stored, and the arithmetic is the previous system's own: total
/// value received over total quantity received. What it could not do, and this
/// can, is **come back** — a wrong price is undone by a reversing move carrying
/// a negative value, and the average moves back by itself (ADR 0019).
// invariant 218, 219, 222
#[tokio::test]
async fn average_cost_is_computed_from_the_ledger_at_read_time() -> Result<()> {
    let (_db, handle, who) = ready().await?;

    // A product nothing priced has ever arrived for has no average. That is a
    // different answer from zero, and a screen showing zero would be claiming
    // the stock is free.
    let nothing = actions::cost(&handle, "ACID-1").await?;
    assert!(nothing.average.is_none(), "{nothing:?}");

    let receive = async |qty: &str, value: &str| -> Result<()> {
        actions::move_stock(
            &handle,
            &who,
            "receipt",
            Moving {
                value: Some(value.parse().expect("a decimal")),
                ..moving("ACID-1", "SUPPLIER", "STOCK", qty)
            },
            TODAY,
        )
        .await?;
        Ok(())
    };

    // A hundred at ten, then a hundred at twenty: fifteen.
    receive("100", "1000").await?;
    assert_eq!(
        actions::cost(&handle, "ACID-1")
            .await?
            .average
            .unwrap()
            .to_string(),
        "10"
    );
    receive("100", "2000").await?;
    let after = actions::cost(&handle, "ACID-1").await?;
    assert_eq!(after.average.unwrap().to_string(), "15");
    assert_eq!(after.received_qty.to_string(), "200");
    assert_eq!(after.received_value.to_string(), "3000");

    // Issuing does not move it: the average is over what was bought, not over
    // what is left, which is the previous system's own definition.
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "50"),
        TODAY,
    )
    .await?;
    assert_eq!(
        actions::cost(&handle, "ACID-1")
            .await?
            .average
            .unwrap()
            .to_string(),
        "15",
        "an issue moved the average"
    );

    // And the thing the stored column could never do: the second receipt was
    // entered at the wrong price, so it is undone by a reversing move — and the
    // average comes back to ten by itself.
    let refused = actions::move_stock(
        &handle,
        &who,
        "return",
        Moving {
            value: Some("-2000".parse().expect("a decimal")),
            ..moving("ACID-1", "SUPPLIER", "STOCK", "-100")
        },
        TODAY,
    )
    .await
    .expect_err("a move of a negative quantity is not how a correction is written");
    assert_eq!(refused.code, "stock.quantity_must_be_positive");
    assert_eq!(refused.field.as_deref(), Some("qty"));

    // A correction is an opposite move: out of stock, back to the supplier,
    // carrying the value back with it. The whole of the second receipt, so the
    // ledger is left holding the first one alone.
    actions::move_stock(
        &handle,
        &who,
        "return",
        Moving {
            value: Some("-2000".parse().expect("a decimal")),
            ..moving("ACID-1", "STOCK", "SUPPLIER", "100")
        },
        TODAY,
    )
    .await?;
    let corrected = actions::cost(&handle, "ACID-1").await?;
    assert_eq!(
        corrected.received_value.to_string(),
        "1000",
        "the value did not come back: {corrected:?}"
    );
    // The money is only half of it. A reversal takes its quantity back out of
    // what was received as well, or the average is divided by goods that were
    // sent back — which is worse than the stored column, because every later
    // correction makes it worse again. The value rides the line at the internal
    // end of the move, where the quantity carries the same sign as the money.
    assert_eq!(
        corrected.received_qty.to_string(),
        "100",
        "the returned goods are still counted as received: {corrected:?}"
    );
    assert_eq!(
        corrected.average.map(|a| a.normalize().to_string()),
        Some("10".into()),
        "the average did not come back by itself: {corrected:?}"
    );

    // And nothing was paid to move stock from one of our own places to
    // another, so a transfer cannot carry money into the average.
    actions::add_location(
        &handle,
        NewLocation {
            code: "STOCK2".into(),
            name: "Second warehouse".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: None,
        },
    )
    .await?;
    let refused = actions::move_stock(
        &handle,
        &who,
        "transfer",
        Moving {
            value: Some("999999".parse().expect("a decimal")),
            ..moving("ACID-1", "STOCK", "STOCK2", "1")
        },
        TODAY,
    )
    .await
    .expect_err("a transfer between two of our own places carried money nobody paid");
    assert_eq!(refused.code, "stock.value_needs_an_outside", "{refused:?}");
    assert_eq!(refused.field.as_deref(), Some("value"));
    assert_eq!(
        actions::cost(&handle, "ACID-1")
            .await?
            .average
            .map(|a| a.normalize().to_string()),
        Some("10".into()),
        "the refused transfer moved the average"
    );

    // Nor is a value a thing that sits at the other end of a move: what was
    // paid is a fact about stock on a shelf, and the rule is the place's.
    let direct = refusal(
        handle
            .guarded(
                "CREATE stock_move SET
                     product = (SELECT VALUE id FROM product ORDER BY id LIMIT 1)[0],
                     location = stock_location:supplier,
                     qty = 1dec, value = 5dec, reason = 'receipt',
                     by = type::record('app_user', $by)",
            )
            .bind("by", who.clone())
            .run()
            .await,
        "a value was written on the line away from the shelf",
    );
    assert_eq!(direct.code, "stock.value_belongs_on_a_shelf", "{direct:?}");
    Ok(())
}

/// What is on hand is counted from the ledger, and is never a figure anybody
/// set.
///
/// The one row the guard keeps is not an exception to that: it is written by
/// the guard from the ledger and by nothing else, it is the key two writers
/// collide on, and a caller cannot create it with a quantity, edit its
/// quantity, upsert a quantity, or remove it. A write
/// may change the quantity only to the sum the ledger already answers — which
/// is what the guard's own upsert writes — and the migration's `qty = qty`
/// changes no quantity; SurrealDB names no writer to the event, so the figure
/// is what is checked. The test asks the question both ways — the ledger's own
/// sum and the row the guard keeps must agree, for the product and for each lot.
// invariant 229, 232, 233, 235, 265, 266
#[tokio::test]
async fn on_hand_is_derived_from_the_ledger_and_never_stored_by_a_caller() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;
    let one = a_lot(&handle, &acid, "L-1", None).await?;
    let two = a_lot(&handle, &acid, "L-2", None).await?;

    move_lot(&handle, &who, &acid, &one, "stock", "30", "receipt").await?;
    move_lot(&handle, &who, &acid, &two, "stock", "12", "receipt").await?;
    move_lot(&handle, &who, &acid, &one, "stock", "-5", "issue").await?;

    // The ledger's own answer, per lot.
    let kept: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT record::id(lot) AS lot, <string>qty AS qty FROM stock_on_hand
             WHERE location = stock_location:stock ORDER BY lot",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let by_lot: std::collections::BTreeMap<&str, &str> = kept
        .iter()
        .map(|row| {
            (
                row["lot"].as_str().unwrap_or(""),
                row["qty"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(by_lot.get(one.as_str()), Some(&"25"), "{kept:?}");
    assert_eq!(by_lot.get(two.as_str()), Some(&"12"), "{kept:?}");

    // And the product's total is the sum of its lots, counted from the ledger
    // rather than read off anything.
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "37");

    // Nothing may set it by hand: the row is the guard's.
    let refused = refusal(
        handle.guarded("DELETE stock_on_hand").run().await,
        "what is on hand is not a row a caller removes",
    );
    assert_eq!(refused.code, "stock.on_hand_is_derived");
    // The upgrade's fold variable lets through only a row under an id its
    // keys do not name; every row here is the one its keys name.
    let refused = refusal(
        handle
            .guarded("LET $fold_on_hand = true; DELETE stock_on_hand")
            .run()
            .await,
        "the fold's variable does not delete the row its keys name",
    );
    assert_eq!(refused.code, "stock.on_hand_is_derived");

    // Nothing may set it by hand: the row is the guard's. A caller may not
    // create one, edit its quantity, or upsert its way in.
    let refused = refusal(
        handle
            .guarded(
                "CREATE stock_on_hand:by_hand SET
                     product = type::record('product', $product), variant = NONE,
                     lot = type::record('stock_lot', $lot),
                     location = stock_location:stock, owner = NONE,
                     qty = 999dec",
            )
            .bind("product", acid.clone())
            .bind("lot", one.clone())
            .run()
            .await,
        "what is on hand is not a row a caller creates",
    );
    assert_eq!(refused.code, "stock.on_hand_is_derived");

    let refused = refusal(
        handle
            .guarded(
                "UPDATE stock_on_hand SET qty = 999dec
                 WHERE lot = type::record('stock_lot', $lot)
                       AND location = stock_location:stock",
            )
            .bind("lot", one.clone())
            .run()
            .await,
        "what is on hand is not a quantity a caller edits",
    );
    assert_eq!(refused.code, "stock.on_hand_is_derived");

    let refused = refusal(
        handle
            .guarded(
                "UPSERT stock_on_hand:by_hand SET
                     product = type::record('product', $product), variant = NONE,
                     lot = type::record('stock_lot', $lot),
                     location = stock_location:stock, owner = NONE,
                     qty = 999dec",
            )
            .bind("product", acid.clone())
            .bind("lot", one.clone())
            .run()
            .await,
        "what is on hand is not a quantity a caller upserts",
    );
    assert_eq!(refused.code, "stock.on_hand_is_derived");

    // None of the three wrote anything: the ledger still answers and the
    // guard's row still agrees with it.
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "37");
    let kept: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT VALUE <string>qty FROM stock_on_hand
             WHERE lot = type::record('stock_lot', $lot)
                   AND location = stock_location:stock",
        )
        .bind(("lot", one.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].as_str(), Some("25"), "{kept:?}");
    Ok(())
}

/// One product, variant, lot, place and owner has one row of what is on hand,
/// and the keys of that row never move.
///
/// The guard writes the row at the id its own keys name, so a second row for
/// the same keys can only be one under an id of its own, and a row whose keys
/// are edited is the balance of another shelf wearing the quantity of this
/// one. Neither changes a quantity the ledger does not already answer, so the
/// figure the event checks let both through.
// invariant 229, 232, 233
#[tokio::test]
async fn one_place_and_lot_has_one_row_and_its_keys_never_move() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    let other = xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BASE-1".into(),
            name: "Caustic soda".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    lot_tracked(&handle, &acid).await?;
    let one = a_lot(&handle, &acid, "L-1", None).await?;
    move_lot(&handle, &who, &acid, &one, "stock", "30", "receipt").await?;
    move_lot(&handle, &who, &acid, &one, "stock", "-5", "issue").await?;

    // A second row for the same keys, under an id of its own, carrying the very
    // figure the ledger answers.
    let refused = refusal(
        handle
            .guarded(
                "CREATE stock_on_hand:second SET
                     product = type::record('product', $product), variant = NONE,
                     lot = type::record('stock_lot', $lot),
                     location = stock_location:stock, owner = NONE,
                     qty = 25dec",
            )
            .bind("product", acid.clone())
            .bind("lot", one.clone())
            .run()
            .await,
        "what is on hand is not a second row for the same place and lot",
    );
    assert_eq!(refused.code, "stock.on_hand_is_derived");

    // And the keys of the row are not edited: another product, the same
    // quantity.
    let refused = refusal(
        handle
            .guarded(
                "UPDATE stock_on_hand SET product = type::record('product', $other)
                 WHERE lot = type::record('stock_lot', $lot)
                       AND location = stock_location:stock",
            )
            .bind("other", other.id.clone())
            .bind("lot", one.clone())
            .run()
            .await,
        "what is on hand is not a row whose keys move",
    );
    assert_eq!(refused.code, "stock.on_hand_is_derived");

    // Neither wrote anything: one row, the ledger own figure, for the product
    // it was written for.
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "25");
    let kept: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT record::id(product) AS product, <string>qty AS qty FROM stock_on_hand
             WHERE lot = type::record('stock_lot', $lot)
                   AND location = stock_location:stock",
        )
        .bind(("lot", one.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0]["product"].as_str(), Some(acid.as_str()), "{kept:?}");
    assert_eq!(kept[0]["qty"].as_str(), Some("25"), "{kept:?}");
    Ok(())
}

/// A transfer between two internal places moves stock and creates none.
///
/// Internal stock is one pool: what leaves one shelf arrives on another, and
/// the total the workspace holds is the same before and after. A rule worth
/// having because the ledger is signed and two lines are easy to write with the
/// same sign.
// invariant 211, 216
#[tokio::test]
async fn a_transfer_between_two_internal_places_changes_no_total() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:back SET code = 'BACK', name = 'Back room',
                 kind = 'internal'",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("ACID-1", "SUPPLIER", "STOCK", "40"),
        TODAY,
    )
    .await?;
    let inside = async || -> Result<String> {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(
                "SELECT <string>math::sum(qty) AS q FROM stock_move
                 WHERE location.kind = 'internal' GROUP ALL",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok(rows[0]["q"].as_str().unwrap_or_default().to_string())
    };
    assert_eq!(inside().await?, "40");

    actions::move_stock(
        &handle,
        &who,
        "transfer",
        moving("ACID-1", "STOCK", "BACK", "15"),
        TODAY,
    )
    .await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "25");
    assert_eq!(on_hand(&handle, &acid, "back").await?, "15");
    assert_eq!(
        inside().await?,
        "40",
        "a transfer between two internal places changed what the workspace holds"
    );
    Ok(())
}

/// A move must name a product that is there.
// invariant 244
#[tokio::test]
async fn a_move_cannot_name_a_product_that_is_not_there() -> Result<()> {
    let (_db, handle, who) = ready().await?;

    let refused = refusal(
        move_stock(&handle, &who, "nosuchproduct", "stock", "10", "receipt").await,
        "a move must name a product that exists",
    );
    // The schema's own `record::exists` assertion, so a second door cannot go
    // round it.
    assert_eq!(refused.code, "db.invalid_value");
    assert_eq!(refused.field.as_deref(), Some("product"));

    // And through the action, where the refusal can say which box.
    let by_sku = actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("NO-SUCH-SKU", "SUPPLIER", "STOCK", "1"),
        TODAY,
    )
    .await
    .expect_err("no product by that code");
    assert_eq!(by_sku.code, "stock.no_such_product");
    assert_eq!(by_sku.field.as_deref(), Some("sku"));
    Ok(())
}

/// What is on hand lists only the places stock sits, never the other side of a
/// move.
///
/// A supplier place carries the negative of everything that has ever come from
/// it. That is a true number and it is not a stock level: a screen showing it
/// beside the warehouse's would be inviting somebody to add them up.
// invariant 234
#[tokio::test]
async fn what_is_on_hand_lists_only_the_places_stock_sits() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("ACID-1", "SUPPLIER", "STOCK", "10"),
        TODAY,
    )
    .await?;

    let rows = actions::on_hand(&handle, Page::default(), None).await?.rows;
    let places: Vec<&str> = rows.iter().map(|row| row.location.as_str()).collect();
    assert_eq!(
        places,
        vec!["STOCK"],
        "the supplier's side of the receipt is on the stock list: {rows:?}"
    );
    assert_eq!(rows[0].qty.to_string(), "10");
    Ok(())
}

/// What is on hand, and what happened to a batch, come a page at a time.
///
/// Both read their whole table and answered all of it: a warehouse with ten
/// thousand lines, or a batch with years of history, in one answer. Walked here
/// two rows at a time, every row once and none twice — and the lines' order is
/// their product, lot and place, which a quantity moving mid-walk cannot change.
#[tokio::test]
async fn what_is_on_hand_and_a_lots_history_come_a_page_at_a_time() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;
    for code in ["L-1", "L-2", "L-3"] {
        a_lot(&handle, &acid, code, None).await?;
        actions::move_stock(
            &handle,
            &who,
            "receipt",
            Moving {
                lot: Some(code.into()),
                ..moving("ACID-1", "SUPPLIER", "STOCK", "5")
            },
            TODAY,
        )
        .await?;
    }
    let two = |cursor: Option<String>| Page {
        cursor,
        limit: Some(2),
        query: None,
    };

    let first = actions::on_hand(&handle, two(None), None).await?;
    assert_eq!(first.rows.len(), 2);
    let cursor = first.next_cursor.clone().expect("a third line to come");
    // A line on the first page moves before the second page is asked for.
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            lot: Some(first.rows[0].lot_code.clone().expect("a lot")),
            ..moving("ACID-1", "SUPPLIER", "STOCK", "1")
        },
        TODAY,
    )
    .await?;
    let second = actions::on_hand(&handle, two(Some(cursor)), None).await?;
    assert!(second.next_cursor.is_none(), "three lines, two pages");
    let mut seen: Vec<String> = first
        .rows
        .iter()
        .chain(&second.rows)
        .filter_map(|row| row.lot_code.clone())
        .collect();
    seen.sort();
    assert_eq!(seen, ["L-1", "L-2", "L-3"], "every line once");

    // One product's, by SKU; and a SKU nobody has is said so.
    let acids = actions::on_hand(&handle, Page::default(), Some("ACID-1")).await?;
    assert_eq!(acids.rows.len(), 3);
    let nobody = actions::on_hand(&handle, Page::default(), Some("NO-SUCH-SKU"))
        .await
        .expect_err("no product by that code");
    assert_eq!(nobody.code, "stock.no_such_product");

    // A batch's history, oldest first, two at a time.
    //
    // The three writes can share one `time::now()` when the machine is busy,
    // and the list orders by `(at, id)`, not by the order the test asked.
    // Expecting the words in the order they were typed then fails, and a
    // sleep between the writes would only be hoping the clock moved. The
    // recorded rows are the order the list has to reproduce.
    let lot = a_lot(&handle, &acid, "L-9", None).await?;
    let mut recorded = Vec::new();
    for what in ["quarantined", "released", "note"] {
        recorded.push(
            actions::record_lot_event(
                &handle,
                &who,
                NewLotEvent {
                    lot: lot.clone(),
                    what: what.into(),
                    note: Some("why".into()),
                },
            )
            .await?,
        );
    }
    recorded.sort_by(|left, right| left.at.cmp(&right.at).then(left.id.cmp(&right.id)));
    let first = actions::lot_events(&handle, &lot, two(None)).await?;
    let second = actions::lot_events(&handle, &lot, two(first.next_cursor.clone())).await?;
    let seen: Vec<(&str, &str)> = first
        .rows
        .iter()
        .chain(&second.rows)
        .map(|event| (event.id.as_str(), event.what.as_str()))
        .collect();
    let expected: Vec<(&str, &str)> = recorded
        .iter()
        .map(|event| (event.id.as_str(), event.what.as_str()))
        .collect();
    assert_eq!(first.rows.len(), 2, "a page of two");
    assert_eq!(
        seen, expected,
        "oldest first, every row once, a tie broken by id"
    );
    assert!(second.next_cursor.is_none(), "three events, two pages");
    Ok(())
}

/// A workspace whose lines were written before the list paged by `key` is
/// given one for every line when it takes this build, and its list answers.
/// Without the file's `-- recompute`, the old lines have no key, and the list
/// that reads one refuses every page.
#[tokio::test]
async fn lines_written_before_the_list_paged_are_given_their_key() -> Result<()> {
    use xlarge_platform::schema;
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;

    // Yesterday's file: today's, without the key and with nothing to recompute.
    let today = xlarge_module_stock::SCHEMA;
    let start = today
        .find("-- The row's product, lot and place as one text")
        .expect("the key's definition");
    let tail = "DEFINE INDEX OVERWRITE stock_on_hand_key ON stock_on_hand FIELDS key;";
    let end = today.find(tail).expect("the key's index") + tail.len();
    let yesterday = format!("{}{}", &today[..start], &today[end..]);
    let yesterday = yesterday
        .split(schema::RECOMPUTE_MARKER)
        .next()
        .expect("the definitions");
    assert!(!yesterday.contains("key ON stock_on_hand"));
    schema::apply(&handle, "stock", 2, yesterday).await?;
    xlarge_module_stock::extend(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:stock SET code = 'STOCK', name = 'Warehouse', kind = 'internal';
             CREATE stock_location:supplier SET code = 'SUPPLIER', name = 'Suppliers',
                 kind = 'supplier';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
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
    let who = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?
    .id;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("ACID-1", "SUPPLIER", "STOCK", "10"),
        TODAY,
    )
    .await?;

    // Today's build takes the workspace up to its own file.
    xlarge_module_stock::migrate(&handle).await?;
    let listed = actions::on_hand(&handle, Page::default(), None).await?;
    assert_eq!(listed.rows.len(), 1, "{:?}", listed.rows);
    assert!(listed.rows[0].key.contains('/'), "{:?}", listed.rows[0]);
    Ok(())
}

/// A lot's history says who wrote each line, reads them in the order they
/// happened, and holds nobody's e-mail.
///
/// The three are one test because they are one property: the timeline is the
/// facts, and everything about the person is looked up when somebody reads it.
/// The order is proved against a list written **out of order** on purpose — a
/// timeline that happens to come back in insertion order proves nothing about
/// `ORDER BY`. And the e-mail is proved by changing it afterwards: a stored
/// copy would still say the old one.
// invariant 260, 264, 268
#[tokio::test]
async fn a_lots_history_is_authored_in_order_and_keeps_no_copy_of_a_name() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    let lot = a_lot(&handle, &acid, "L-7", None).await?;

    // Written newest-first, so insertion order is the reverse of the answer.
    for (what, at) in [
        ("recalled", "2026-03-01T00:00:00Z"),
        ("released", "2026-02-01T00:00:00Z"),
        ("quarantined", "2026-01-15T00:00:00Z"),
        ("received", "2026-01-01T00:00:00Z"),
    ] {
        handle
            .conn()
            .query(
                "CREATE stock_lot_event SET lot = type::record('stock_lot', $lot),
                     what = $what, at = type::datetime($at),
                     by = type::record('app_user', $by)",
            )
            .bind(("lot", lot.clone()))
            .bind(("what", what))
            .bind(("at", at))
            .bind(("by", who.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }

    let timeline = actions::lot_events(&handle, &lot, Page::default())
        .await?
        .rows;
    let what: Vec<&str> = timeline.iter().map(|e| e.what.as_str()).collect();
    assert_eq!(
        what,
        vec!["received", "quarantined", "released", "recalled"],
        "the timeline came back in the order it was written, not the order it happened"
    );

    // Every line names its author.
    assert!(
        timeline.iter().all(|e| e.by == "keeper@example.com"),
        "{timeline:?}"
    );

    // And the name is joined, not kept: change it and the history changes with
    // it. A stored copy would be four rows nobody could correct.
    handle
        .conn()
        .query("UPDATE app_user SET email = 'kaydeden@example.com'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let again = actions::lot_events(&handle, &lot, Page::default())
        .await?
        .rows;
    assert!(
        again.iter().all(|e| e.by == "kaydeden@example.com"),
        "an e-mail was stored on the event rather than joined: {again:?}"
    );

    // Nothing about the person is on the row itself.
    let stored: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT * FROM stock_lot_event ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let columns: Vec<&str> = stored[0]
        .as_object()
        .expect("a row")
        .keys()
        .map(String::as_str)
        .collect();
    assert!(
        !columns.iter().any(|c| c.contains("email")),
        "the event carries a copy of somebody's e-mail: {columns:?}"
    );

    // An author is not optional: the timeline is evidence or it is nothing.
    let anonymous = handle
        .conn()
        .query("CREATE stock_lot_event SET lot = type::record('stock_lot', $lot), what = 'note'")
        .bind(("lot", lot.clone()))
        .await
        .map_err(AppError::from)?
        .check();
    assert!(
        anonymous.is_err(),
        "a lifecycle event with no author was let in"
    );
    Ok(())
}

/// Two workspaces share a server and nothing else: not a balance, not a lot,
/// not a lot's history, and a move in one cannot name the other's product.
///
/// ADR 0007 makes each workspace its own DATABASE, so this is structural rather
/// than a filter somebody has to remember. The test is here anyway, because
/// "structural" is a claim about the code as it stands and stock is the first
/// module to write four tables at once. The previous system held this with a
/// row-level policy on every table and a composite foreign key carrying the
/// organisation on both sides — thirteen places to get right, per table.
// invariant 249, 251, 273
#[tokio::test]
async fn two_workspaces_cannot_see_or_reach_each_others_stock() -> Result<()> {
    let db = Db::in_memory().await?;
    let (acme, keeper) = workspace(&db, "acme").await?;
    let (rival, _) = workspace(&db, "rival").await?;

    let acid = product(&acme).await?;
    lot_tracked(&acme, &acid).await?;
    let lot = a_lot(&acme, &acid, "L-9", None).await?;
    move_lot(&acme, &keeper, &acid, &lot, "stock", "20", "receipt").await?;
    actions::record_lot_event(
        &acme,
        &keeper,
        NewLotEvent {
            lot: lot.clone(),
            what: "received".into(),
            note: None,
        },
    )
    .await?;

    // Acme can see all of it.
    assert_eq!(on_hand(&acme, &acid, "stock").await?, "20");
    assert_eq!(
        actions::on_hand(&acme, Page::default(), None)
            .await?
            .rows
            .len(),
        1
    );
    assert_eq!(
        actions::lot_events(&acme, &lot, Page::default())
            .await?
            .rows
            .len(),
        1
    );

    // The rival sees none of it — and asks with Acme's own ids, which is the
    // only way to ask a question that could have gone wrong.
    assert_eq!(
        actions::on_hand(&rival, Page::default(), None)
            .await?
            .rows
            .len(),
        0,
        "the rival sees Acme's stock"
    );
    assert_eq!(on_hand(&rival, &acid, "stock").await?, "0");
    assert_eq!(
        actions::lot_events(&rival, &lot, Page::default())
            .await?
            .rows
            .len(),
        0,
        "the rival sees Acme's lot history"
    );
    let lots: Vec<serde_json::Value> = rival
        .conn()
        .query("SELECT record::id(id) AS id FROM stock_lot")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(lots.len(), 0, "the rival sees Acme's lot: {lots:?}");

    // And a move in the rival's ledger cannot name Acme's product. There is no
    // such record here, so the ledger's own `record::exists` refuses it — the
    // check that does not depend on anybody remembering a filter.
    let rivals_keeper = identity::create_user(
        &rival,
        NewUser {
            email: "keeper@rival.example.com".into(),
            name: "Their keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    let refused = refusal(
        move_stock(&rival, &rivals_keeper.id, &acid, "stock", "5", "receipt").await,
        "a move named a product from another workspace",
    );
    assert_eq!(refused.code, "db.invalid_value");
    assert_eq!(refused.field.as_deref(), Some("product"));
    Ok(())
}

/// Seeding a workspace's default places twice leaves six, not twelve.
///
/// Idempotence is the rule, and it is held by the unique index on the folded
/// code rather than by the seed checking first — which is why the second half
/// of this test seeds from two callers at once. The previous system held it the
/// same way, with `ON CONFLICT DO NOTHING` over `(org_id, lower(code))`.
// invariant 238
#[tokio::test]
async fn seeding_the_default_places_twice_leaves_six() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, _) = migrated(&db, "acme").await?;

    assert_eq!(actions::seed_locations(&handle).await?, 6);
    let after_once = places(&handle).await?;
    assert_eq!(
        after_once,
        vec![
            "COUNT",
            "CUSTOMER",
            "PRODUCTION",
            "SCRAP",
            "STOCK",
            "SUPPLIER"
        ],
        "the seed made something other than the six a warehouse needs"
    );

    // Again, and nothing new.
    assert_eq!(actions::seed_locations(&handle).await?, 0);
    assert_eq!(places(&handle).await?, after_once);

    // And the places that issue to work are production and the customers, so
    // an expired lot can be put into neither (decided 2026-09-19).
    let issuing: Vec<String> = handle
        .conn()
        .query("SELECT VALUE code FROM stock_location WHERE issues_to_work = true ORDER BY code")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(issuing, vec!["CUSTOMER", "PRODUCTION"]);

    // The check-then-write above is a shortcut, and the rule is the unique
    // index underneath it. Measured rather than raced: `mem://` is not a
    // concurrency oracle, and two calls on one handle are not two writers — so
    // the index is asked directly, with a code that differs only in case.
    let duplicate = handle
        .conn()
        .query("CREATE stock_location SET code = 'count', name = 'Again', kind = 'inventory'")
        .await
        .map_err(AppError::from)?
        .check();
    assert!(
        duplicate.is_err(),
        "a second place took a code the workspace already uses"
    );
    assert_eq!(places(&handle).await?.len(), 6);
    Ok(())
}

/// Whether a product is kept in batches is decided before any of it moves,
/// through the one door that sets it, and the database refuses a change after.
///
/// The flag had no door: nothing but a raw query could set it, so no person
/// could keep a reagent in batches at all.
#[tokio::test]
async fn a_product_is_kept_in_batches_only_if_that_is_decided_before_it_moves() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let (was, kept) = actions::keep_in_batches(
        &handle,
        KeepingInBatches {
            sku: "acid-1".into(),
            batches: true,
        },
    )
    .await?;
    assert!(!was.batches, "a product starts not kept in batches");
    assert_eq!((kept.sku.as_str(), kept.batches), ("ACID-1", true));

    // Kept in batches now means a move must name one.
    let unnamed = actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("ACID-1", "SUPPLIER", "STOCK", "5"),
        TODAY,
    )
    .await
    .expect_err("a batch-kept product moved without a batch");
    assert_eq!(unnamed.field.as_deref(), Some("lot"), "{unnamed:?}");

    actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "ACID-1".into(),
            code: "L-1".into(),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let mut with_a_batch = moving("ACID-1", "SUPPLIER", "STOCK", "5");
    with_a_batch.lot = Some("L-1".into());
    actions::move_stock(&handle, &who, "receipt", with_a_batch, TODAY).await?;

    // Now it has moved, the answer stands — at the door and underneath it.
    let refused = actions::keep_in_batches(
        &handle,
        KeepingInBatches {
            sku: "ACID-1".into(),
            batches: false,
        },
    )
    .await
    .expect_err("batches switched off under stock kept in them");
    assert_eq!(
        refused.code,
        "stock.batches_are_decided_before_the_first_move"
    );
    assert_eq!(refused.field.as_deref(), Some("batches"));
    let raw = handle
        .conn()
        .query("UPDATE product SET stock_lot_tracked = false, version += 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)
        .expect_err("a raw query is refused the same");
    assert_eq!(raw.code, "stock.batches_are_decided_before_the_first_move");

    // Saying what is already so is not a change, and is allowed.
    actions::keep_in_batches(
        &handle,
        KeepingInBatches {
            sku: "ACID-1".into(),
            batches: true,
        },
    )
    .await?;
    Ok(())
}

/// Products written before stock was enabled have no tracking fields. Enabling
/// stock fills both fields without treating that backfill as a tracking change,
/// and the product remains editable after its first move.
#[tokio::test]
async fn a_product_written_before_stock_was_enabled_survives_the_upgrade() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;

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
    let acid = product(&handle).await?;
    let who = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:stock SET code = 'STOCK', name = 'Warehouse',
                 kind = 'internal';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    move_stock(&handle, &who.id, &acid, "stock", "5", "receipt").await?;

    xlarge_module_stock::extend(&handle).await?;

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT stock_lot_tracked AS lot, stock_serial_tracked AS serial FROM product")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(rows[0]["lot"], serde_json::Value::Bool(false));
    assert_eq!(rows[0]["serial"], serde_json::Value::Bool(false));

    handle
        .conn()
        .query("UPDATE product SET name = 'Renamed after the upgrade', version += 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// A code the workspace already has is refused on the code box, naming the
/// code. It was `db.duplicate` with no field, which a form shows nowhere — and
/// with six places seeded, STOCK is the code somebody is likeliest to retype.
#[tokio::test]
async fn a_place_whose_code_is_taken_is_refused_on_its_code() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, _) = migrated(&db, "acme").await?;
    actions::seed_locations(&handle).await?;
    let refused = actions::add_location(
        &handle,
        NewLocation {
            code: " stock ".into(),
            name: "Another warehouse".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: None,
        },
    )
    .await
    .expect_err("STOCK is taken, in any case");
    assert_eq!(refused.code, "stock.location_code_taken");
    assert_eq!(refused.field.as_deref(), Some("code"));
    assert_eq!(
        refused.params.get("code").map(String::as_str),
        Some("stock")
    );
    assert_eq!(places(&handle).await?.len(), 6);
    Ok(())
}

/// A place whose code was typed in another case is the place that is there.
///
/// What holds it is `fn::fold_key`, in both the skip and the index — measured
/// by breaking the fold, which makes this a seventh place. The skip itself is
/// only a shortcut: with it removed the write is attempted and the index
/// refuses it, and the answer is the same. That is deliberate, and it is why
/// the count is asserted rather than the path.
// invariant 238
#[tokio::test]
async fn the_seed_finds_a_place_whose_code_was_written_in_another_case() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, _) = migrated(&db, "acme").await?;
    handle
        .conn()
        .query("CREATE stock_location SET code = 'stock', name = 'Depo', kind = 'internal'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    assert_eq!(
        actions::seed_locations(&handle).await?,
        5,
        "the seed made a second warehouse because the first was in lower case"
    );
    assert_eq!(places(&handle).await?.len(), 6);
    // And the one that was there is the one that stayed.
    let kept: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT name FROM stock_location WHERE code_key = fn::fold_key('STOCK')")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["name"], "Depo");
    Ok(())
}

/// The ordinary move screens do not offer the counting place.
///
/// The guard refuses a move at an inventory place unless it is an approved
/// stocktake difference, so a picker that offers one is offering a choice that
/// is always refused — and the form test that walks every screen picked it,
/// which is how this was noticed. The stocktake form still sees every place,
/// because that is the one screen the counting place belongs on.
#[tokio::test]
async fn an_ordinary_move_is_not_offered_the_counting_place() -> Result<()> {
    let db = Db::in_memory().await?;
    let (handle, _) = migrated(&db, "acme").await?;
    actions::seed_locations(&handle).await?;

    let offered =
        |listing: xlarge_platform::page::Listing<xlarge_module_stock::model::Location>| {
            listing
                .rows
                .iter()
                .map(|place| place.code.clone())
                .collect::<Vec<_>>()
        };
    let everywhere = offered(actions::locations(&handle, Default::default()).await?);
    let for_a_move = offered(actions::move_locations(&handle, Default::default()).await?);

    assert!(
        everywhere.contains(&"COUNT".to_string()),
        "the stocktake form has to be able to name the counting place: {everywhere:?}"
    );
    assert!(
        !for_a_move.contains(&"COUNT".to_string()),
        "an issue screen offered the counting place, where every move it could make is refused: \
         {for_a_move:?}"
    );
    assert_eq!(
        for_a_move.len(),
        everywhere.len() - 1,
        "the restricted list dropped something other than the one counting place"
    );

    // And the screens ask for the right one of the two.
    let issue = include_str!("../surfaces/issue.toml");
    assert!(
        !issue.contains("from = \"stock.locations\""),
        "the issue screen's picker is back on the whole list"
    );
    let adjust = include_str!("../surfaces/adjust_form.toml");
    assert!(
        adjust.contains("from = \"stock.locations\""),
        "the stocktake form must go on seeing every place"
    );
    Ok(())
}

/// Every location code in the workspace, in order.
async fn places(handle: &Handle) -> Result<Vec<String>> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE code FROM stock_location ORDER BY code_key")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .iter()
        .map(|r| r.as_str().unwrap_or_default().to_string())
        .collect())
}

/// A scanned code finds what it names, across every product, without case —
/// and never reaches another workspace.
///
/// Three things a scanner needs and one it must never do. The batch number is
/// deliberately shared by two products, because a lot code is unique **per
/// product** and an answer that named only one of them would be wrong half the
/// time and look right every time.
// invariant 198, 269
#[tokio::test]
async fn a_scanned_code_finds_every_lot_that_bears_it_and_stops_at_the_workspace() -> Result<()> {
    let db = Db::in_memory().await?;
    let (acme, _) = workspace(&db, "acme").await?;
    let (rival, _) = workspace(&db, "rival").await?;

    // A second product, so one batch number can belong to two.
    xlarge_module_products::actions::create(
        &acme,
        xlarge_module_products::model::NewRecord {
            sku: "BASE-1".into(),
            name: "Sodium hydroxide".into(),
            barcode: Some("8690000000017".into()),
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;

    let acid = product(&acme).await?;
    let base = actions::find_or_create_lot(
        &acme,
        NewLot {
            sku: "BASE-1".into(),
            code: "B-42".into(),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    a_lot(&acme, &acid, "B-42", None).await?;

    // Typed in a different case, and both products come back.
    let hits = actions::scan(&acme, "b-42").await?;
    let named: Vec<(&str, &str)> = hits
        .iter()
        .map(|h| (h.what.as_str(), h.sku.as_str()))
        .collect();
    assert_eq!(
        named,
        vec![("lot", "ACID-1"), ("lot", "BASE-1")],
        "a batch number on two products found only some of them: {hits:?}"
    );
    assert!(hits.iter().all(|h| h.code == "B-42"), "{hits:?}");

    // A barcode and a SKU are codes a person scans too, and the answer says
    // which kind it turned out to be.
    let by_barcode = actions::scan(&acme, "8690000000017").await?;
    assert_eq!(by_barcode.len(), 1, "{by_barcode:?}");
    assert_eq!(by_barcode[0].what, "product");
    assert_eq!(by_barcode[0].sku, "BASE-1");
    assert_eq!(actions::scan(&acme, "acid-1").await?[0].what, "product");

    // Nothing at all is not an error, and a blank scan is.
    assert_eq!(actions::scan(&acme, "NOTHING-HERE").await?.len(), 0);
    let blank = actions::scan(&acme, "   ").await.expect_err("a blank scan");
    assert_eq!(blank.code, "stock.nothing_scanned");

    // The rival scans the same batch number, the same barcode and the same SKU
    // of its own accord, and its warehouse holds none of them.
    assert_eq!(actions::scan(&rival, "B-42").await?.len(), 0);
    assert_eq!(actions::scan(&rival, "8690000000017").await?.len(), 0);
    let theirs = actions::scan(&rival, "ACID-1").await?;
    assert_eq!(
        theirs.len(),
        1,
        "the rival has a product of its own by that SKU"
    );
    assert_ne!(
        theirs[0].id, base.product,
        "the rival's scan reached Acme's record"
    );
    Ok(())
}

/// A product's unit is free to change until something has moved, and frozen
/// afterwards — while everything else about it stays editable.
///
/// A quantity in the ledger is a bare number, so changing kilograms to grams
/// after the fact reinterprets every line already written, by a thousand, with
/// no wrong value anywhere to find.
// invariant 193, 194
#[tokio::test]
async fn a_products_unit_is_frozen_once_stock_has_moved_and_nothing_else_is() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;

    // Nothing has moved, so the unit is anybody's to correct.
    set_unit(&handle, &acid, "G").await?;
    assert_eq!(unit_of(&handle, &acid).await?, "G");

    move_stock(&handle, &who, &acid, "stock", "40", "receipt").await?;

    let refused = handle
        .conn()
        .query(
            "UPDATE type::record('product', $p)
                 SET unit = (SELECT VALUE id FROM uom WHERE code = 'KG')[0], version += 1",
        )
        .bind(("p", acid.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .err()
        .map(AppError::from)
        .expect("a unit cannot change once stock has moved");
    assert_eq!(refused.code, "stock.unit_is_frozen_once_it_has_moved");
    assert_eq!(refused.field.as_deref(), Some("unit"));
    assert_eq!(
        unit_of(&handle, &acid).await?,
        "G",
        "the unit changed anyway"
    );

    // And the rest of the product is still a person's to edit: the rule is
    // about arithmetic, not about the product being in use.
    handle
        .conn()
        .query(
            "UPDATE type::record('product', $p)
                 SET name = 'Sulphuric acid, technical', version += 1",
        )
        .bind(("p", acid.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    // Writing the same unit back is not a change, so it is not refused — a
    // rule that fired on every save would make the whole product read-only.
    set_unit(&handle, &acid, "G").await?;
    Ok(())
}

async fn set_unit(handle: &Handle, product: &str, code: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('product', $p)
                 SET unit = (SELECT VALUE id FROM uom WHERE code = $c)[0], version += 1",
        )
        .bind(("p", product.to_string()))
        .bind(("c", code.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn unit_of(handle: &Handle, product: &str) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE unit.code FROM type::record('product', $p)")
        .bind(("p", product.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|r| r.as_str())
        .unwrap_or_default()
        .to_string())
}

/// Nobody can ask for the availability check to be skipped.
///
/// The previous system's move writer took a `skip_availability_check`
/// parameter, so the rule held for callers who did not ask. Here there is
/// nothing to ask: the check is an event on the table, and a caller who sends
/// the old flag is answered as though they had not — the move is still refused,
/// and the flag is not a field of anything.
// invariant 214
#[tokio::test]
async fn no_caller_can_ask_for_the_check_to_be_skipped() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("ACID-1", "SUPPLIER", "STOCK", "10"),
        TODAY,
    )
    .await?;

    // The flag the previous system honoured, sent through the door that reads a
    // caller's JSON.
    let asking_to_skip = serde_json::json!({
        "sku": "ACID-1",
        "from": "STOCK",
        "to": "LINE",
        "qty": "11",
        "skipAvailabilityCheck": true,
        "force": true,
        "allowNegative": true,
    });
    let moving: Moving =
        xlarge_platform::wire::read(asking_to_skip).expect("the shape is still a move");
    let refused = actions::move_stock(&handle, &who, "issue", moving, TODAY)
        .await
        .expect_err("a caller asked for the check to be skipped and got it");
    assert_eq!(refused.code, "stock.would_go_negative");
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "10");

    // And there is no such switch anywhere in the module: a flag nobody reads
    // today is a flag somebody wires up tomorrow.
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/actions.rs"))
        .expect("this module's actions");
    for word in ["skip_availability", "allow_negative", "force_move"] {
        assert!(
            !source.contains(word),
            "the module has a {word} switch, which is the door the previous system left open"
        );
    }
    Ok(())
}

/// A caller can ask what a lot is inside their own transaction, and act on the
/// answer there.
///
/// The laboratory attaching a lot to a result has to know the lot is usable
/// **at the moment it writes**, not a moment before: between a separate read
/// and the write, a lot can be quarantined by somebody else. So the question
/// has to be answerable inside the writer's transaction, and the refusal it
/// leads to has to take the write with it.
#[tokio::test]
async fn the_lot_status_read_can_be_made_inside_the_callers_transaction() -> Result<()> {
    let (_db, handle, _who) = ready().await?;
    let acid = product(&handle).await?;
    let old = a_lot(&handle, &acid, "OLD", Some("2020-01-01")).await?;
    let good = a_lot(&handle, &acid, "GOOD", Some("2099-01-01")).await?;

    // Somebody else's transaction: it reads the lot, writes its own row, and
    // refuses if the lot is not usable. One statement list, one outcome.
    let attach = |lot: String| {
        let handle = &handle;
        async move {
            handle
                .guarded(
                    "LET $lot = (SELECT code, expires_on,
                                        IF expires_on != NONE AND expires_on < $today
                                            THEN 'expired' ELSE 'usable' END AS status
                                 FROM type::record('stock_lot', $id))[0];
                     CREATE stock_lot_event SET
                         lot = type::record('stock_lot', $id),
                         what = 'note', note = 'attached to a result',
                         by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
                     IF $lot.status != 'usable' {
                         THROW '{\"code\":\"stock.lot_expired\",\"field\":\"lot\"}'
                     };",
                )
                .bind("id", lot)
                .bind("today", TODAY)
                .run()
                .await
        }
    };

    // The usable lot: the read answered, and the write stands.
    attach(good.clone()).await?;
    assert_eq!(
        actions::lot_events(&handle, &good, Page::default())
            .await?
            .rows
            .len(),
        1
    );

    // The expired one: the same read, a different answer, and the row that was
    // already written goes with it.
    let refused = refusal(
        attach(old.clone()).await,
        "an expired lot was attached to a result",
    );
    assert_eq!(refused.code, "stock.lot_expired");
    assert_eq!(
        actions::lot_events(&handle, &old, Page::default())
            .await?
            .rows
            .len(),
        0,
        "the refusal left the attachment behind"
    );

    // And the action answers the same thing outside a transaction, so a screen
    // and a writer do not disagree.
    assert_eq!(
        actions::lot_status(&handle, &old, TODAY).await?.status,
        "expired"
    );
    assert_eq!(
        actions::lot_status(&handle, &good, TODAY).await?.status,
        "usable"
    );
    Ok(())
}

/// A batch is named by its code at every door, and a code that is not there
/// says so.
///
/// Both doors — moving stock and asking to adjust it — read the same word the
/// same way. They did not: one took an id and the other a code, so a delivery
/// note entered the ordinary way was refused with `stock.lot_of_another_product`
/// — a record id that does not exist has no product, and NONE is not the
/// product asked for. Every test that moved a lot wrote to the ledger directly
/// with an id in hand, so nothing here caught it; `scripts/rehearse/
/// never-negative.sh` did, on its first run, by entering a batch number the way
/// a warehouse does.
#[tokio::test]
async fn a_batch_is_named_by_its_code_at_every_door() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;
    actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "ACID-1".into(),
            code: "L-1".into(),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;

    let carrying = |lot: &str, qty: &str| Moving {
        sku: "ACID-1".into(),
        lot: Some(lot.to_string()),
        from: "SUPPLIER".into(),
        to: "STOCK".into(),
        qty: qty.parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    };

    // The code on the delivery note, in the case it was typed in.
    actions::move_stock(&handle, &who, "receipt", carrying("l-1", "10"), TODAY).await?;
    assert_eq!(on_hand(&handle, &acid, "stock").await?, "10");

    // A code nobody has says so, and says which box.
    let missing = actions::move_stock(&handle, &who, "receipt", carrying("L-9", "1"), TODAY)
        .await
        .expect_err("a batch nobody has");
    assert_eq!(missing.code, "stock.no_such_lot");
    assert_eq!(missing.field.as_deref(), Some("lot"));

    // And the same word at the other door.
    let by_id: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM stock_lot ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let id = by_id[0].as_str().unwrap_or_default();
    let with_an_id = actions::move_stock(&handle, &who, "receipt", carrying(id, "1"), TODAY)
        .await
        .expect_err("an id is not a batch number");
    assert_eq!(
        with_an_id.code, "stock.no_such_lot",
        "an id was accepted where a code belongs, or refused with the wrong reason"
    );
    Ok(())
}

/// A lot is usable on its last day and not the day after, judged by the day
/// the move was made on — the workspace's day, written on the move — and the
/// refusal says which batch and when (ADR 0014, idiom 19).
// invariant 1127
#[tokio::test]
async fn a_lot_is_usable_on_its_last_day_and_refused_the_day_after() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;
    actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "ACID-1".into(),
            code: "L-LAST".into(),
            produced_on: None,
            expires_on: Some("2026-9-30".into()),
        },
    )
    .await?;
    let carrying = |from: &str, to: &str, qty: &str| Moving {
        sku: "ACID-1".into(),
        lot: Some("L-LAST".into()),
        from: from.into(),
        to: to.into(),
        qty: qty.parse().expect("a number"),
        unit: None,
        value: None,
        reference: None,
    };
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        carrying("SUPPLIER", "STOCK", "10"),
        "2026-09-01",
    )
    .await?;
    // Its last day: it goes.
    actions::move_stock(
        &handle,
        &who,
        "issue",
        carrying("STOCK", "LINE", "1"),
        "2026-09-30",
    )
    .await?;
    // The day after: it does not, and the refusal names the batch and its day.
    let refused = actions::move_stock(
        &handle,
        &who,
        "issue",
        carrying("STOCK", "LINE", "1"),
        "2026-10-01",
    )
    .await
    .expect_err("a lot the day after its last");
    assert_eq!(refused.code, "stock.lot_expired");
    assert_eq!(
        refused.params.get("lot").map(String::as_str),
        Some("L-LAST")
    );
    assert_eq!(
        refused.params.get("expiredOn").map(String::as_str),
        Some("2026-09-30")
    );
    let status =
        actions::lot_status(&handle, &lot_id(&handle, "L-LAST").await?, "2026-10-01").await?;
    assert_eq!(status.status, "expired");
    Ok(())
}

/// A move the expiry rule has to judge and that carries no day is refused,
/// not let through on a guess.
#[tokio::test]
async fn a_move_of_a_dated_lot_into_work_with_no_day_is_refused() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    let fresh = a_lot(&handle, &acid, "FRESH", Some("2099-01-01")).await?;
    move_lot(&handle, &who, &acid, &fresh, "stock", "10", "receipt").await?;
    let refused = refusal(
        handle
            .guarded(
                "CREATE stock_move SET
                     product = type::record('product', $product),
                     lot = type::record('stock_lot', $lot),
                     location = stock_location:line,
                     qty = 1dec, reason = 'issue',
                     by = type::record('app_user', $by)",
            )
            .bind("product", &acid)
            .bind("lot", &fresh)
            .bind("by", &who)
            .run()
            .await,
        "a move into work with no day",
    );
    assert_eq!(refused.code, "stock.move_without_a_day");
    Ok(())
}

async fn lot_id(handle: &Handle, code: &str) -> Result<String> {
    let rows: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM stock_lot WHERE code = $code")
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows.into_iter().next().expect("the lot"))
}

#[tokio::test]
// spec 015
async fn a_service_never_touches_a_shelf() -> Result<()> {
    let (_db, handle, user) = ready().await?;
    let service = xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "VISIT-1".into(),
            name: "Sampling visit".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("service".into()),
        },
    )
    .await?;
    assert_eq!(service.kind, "service");

    let err = refusal(
        move_stock(&handle, &user, &service.id, "supplier", "1", "receipt").await,
        "a service was put on a shelf",
    );
    assert_eq!(err.code, "stock.service_has_no_stock");

    // A product that has been on a shelf does not become one.
    let acid = product(&handle).await?;
    move_stock(&handle, &user, &acid, "supplier", "-5", "receipt").await?;
    move_stock(&handle, &user, &acid, "stock", "5", "receipt").await?;
    let err = xlarge_module_stock::hooks::refuse_if_it_moved(&handle, &acid)
        .await
        .expect_err("it has moved");
    assert_eq!(err.code, "stock.product_has_stock");
    xlarge_module_stock::hooks::refuse_if_it_moved(&handle, &service.id).await?;
    Ok(())
}

#[tokio::test]
// spec 016
async fn a_shelf_sits_inside_another_and_never_inside_itself() -> Result<()> {
    use xlarge_module_stock::actions::{add_location, update_location};
    use xlarge_module_stock::model::{LocationChange, NewLocation};
    let (_db, handle, _user) = ready().await?;
    let place = |code: &str, parent: Option<&str>, kind: &str| NewLocation {
        code: code.into(),
        name: code.into(),
        kind: kind.into(),
        issues_to_work: false,
        parent: parent.map(str::to_string),
    };
    let aisle = add_location(&handle, place("A", Some("STOCK"), "internal")).await?;
    let shelf = add_location(&handle, place("A-3", Some("A"), "internal")).await?;
    assert_eq!(aisle.path, "STOCK / A");
    assert_eq!(shelf.path, "STOCK / A / A-3");
    assert_eq!(shelf.parent.as_deref(), Some("A"));

    // Only shelves nest.
    let err = add_location(&handle, place("S-1", Some("SCRAP"), "internal"))
        .await
        .expect_err("scrap is no shelf");
    assert_eq!(err.code, "stock.only_shelves_nest");

    // The aisle cannot go inside its own shelf, nor inside itself.
    for inside in ["A-3", "A"] {
        let now = xlarge_module_stock::actions::location(&handle, &aisle.id).await?;
        let err = update_location(
            &handle,
            LocationChange {
                id: aisle.id.clone(),
                version: now.version,
                name: None,
                parent: Some(Some(inside.into())),
            },
        )
        .await
        .expect_err("a circle");
        assert_eq!(err.code, "stock.place_inside_itself", "{inside}");
    }

    // Taken out again, it stands on its own.
    let now = xlarge_module_stock::actions::location(&handle, &aisle.id).await?;
    let out = update_location(
        &handle,
        LocationChange {
            id: aisle.id.clone(),
            version: now.version,
            name: Some("Aisle A".into()),
            parent: Some(None),
        },
    )
    .await?;
    assert_eq!(out.path, "A");
    assert_eq!(out.name, "Aisle A");
    let shelf = xlarge_module_stock::actions::location(&handle, &shelf.id).await?;
    assert_eq!(shelf.path, "A / A-3");
    Ok(())
}

// ───────────────────── what a thing in stock is worth ─────────────────

/// The product's running row and its lines' costs, as the database kept them.
async fn running(handle: &Handle) -> Result<(String, String, Vec<String>)> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE <string> math::fixed(value, 4) FROM stock_move_cost ORDER BY at, id")
        .await
        .map_err(AppError::from)?;
    let lines: Vec<String> = response.take(0).map_err(AppError::from)?;
    let held = xlarge_module_stock::actions::cost(handle, "ACID-1").await?;
    Ok((
        held.on_hand_qty.normalize().to_string(),
        held.on_hand_value.round_dp(4).normalize().to_string(),
        lines,
    ))
}

/// The moving weighted average (spec 079): a priced receipt averages in, an
/// issue, a scrap and a transfer go out at the average of their moment, and a
/// transfer between two shelves changes nothing.
#[tokio::test]
async fn stock_is_worth_its_moving_average() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    actions::add_location(
        &handle,
        NewLocation {
            code: "STOCK2".into(),
            name: "Second warehouse".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: None,
        },
    )
    .await?;
    let receive = async |qty: &str, value: &str| -> Result<()> {
        actions::move_stock(
            &handle,
            &who,
            "receipt",
            Moving {
                value: Some(value.parse().expect("a decimal")),
                ..moving("ACID-1", "SUPPLIER", "STOCK", qty)
            },
            TODAY,
        )
        .await?;
        Ok(())
    };
    receive("100", "1000").await?;
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "30"),
        TODAY,
    )
    .await?;
    // 70 at 10 = 700, then 50 for 1000: 1700 for 120.
    receive("50", "1000").await?;
    let cost = actions::cost(&handle, "ACID-1").await?;
    assert_eq!(
        cost.moving.map(|m| m.round_dp(4).to_string()),
        Some("14.1667".into())
    );
    assert_eq!(cost.on_hand_qty.normalize().to_string(), "120");
    assert_eq!(cost.on_hand_value.normalize().to_string(), "1700");
    // What was bought stays beside it: 2000 for 150.
    assert_eq!(
        cost.average.map(|a| a.round_dp(4).to_string()),
        Some("13.3333".into())
    );

    // A transfer: out of one shelf and into another at the same average.
    actions::move_stock(
        &handle,
        &who,
        "transfer",
        moving("ACID-1", "STOCK", "STOCK2", "20"),
        TODAY,
    )
    .await?;
    let (qty, value, _) = running(&handle).await?;
    assert_eq!((qty.as_str(), value.as_str()), ("120", "1700"));
    // A scrap goes out at the average: 10 × 1700/120.
    actions::move_stock(
        &handle,
        &who,
        "scrap",
        moving("ACID-1", "STOCK2", "SCRAP", "10"),
        TODAY,
    )
    .await?;
    let (qty, value, lines) = running(&handle).await?;
    assert_eq!(qty, "110");
    assert_eq!(value, "1558.3333");
    // Every line at a shelf has its cost: two receipts, the issue at -300, the
    // transfer's two lines cancelling (the arriving one first, spec 117), the
    // scrap.
    assert_eq!(
        lines,
        ["1000", "-300", "1000", "283.3333", "-283.3333", "-141.6667"]
    );

    // Everything out leaves nothing worth anything.
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "100"),
        TODAY,
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK2", "LINE", "10"),
        TODAY,
    )
    .await?;
    let emptied = actions::cost(&handle, "ACID-1").await?;
    assert_eq!(emptied.on_hand_qty.normalize().to_string(), "0");
    assert_eq!(emptied.on_hand_value.normalize().to_string(), "0");
    // The last average stays, for the next issue to read.
    assert!(emptied.moving.is_some(), "{emptied:?}");
    Ok(())
}

/// What stock was worth on a day: the last line of that day, at the moving
/// average, with FIFO beside it; stock nothing was paid for is said.
#[tokio::test]
async fn a_day_s_worth_is_its_last_line_with_fifo_beside_it() -> Result<()> {
    use xlarge_module_stock::worth;
    let (_db, handle, who) = ready().await?;
    let day = |text: &str| chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("a day");
    let receive = async |qty: &str, value: &str, on: &str| -> Result<()> {
        actions::move_stock(
            &handle,
            &who,
            "receipt",
            Moving {
                value: Some(value.parse().expect("a decimal")),
                ..moving("ACID-1", "SUPPLIER", "STOCK", qty)
            },
            on,
        )
        .await?;
        Ok(())
    };
    receive("10", "30", "2026-09-01").await?;
    receive("10", "20", "2026-09-10").await?;
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "5"),
        "2026-09-12",
    )
    .await?;

    // On the fifth: ten at three.
    let fifth = worth::on_day(&handle, day("2026-09-05"), "UTC").await?;
    assert_eq!(fifth.len(), 1);
    assert_eq!(fifth[0].value.normalize().to_string(), "30");
    assert_eq!(fifth[0].fifo.normalize().to_string(), "30");
    // Before anything: nothing.
    assert!(
        worth::on_day(&handle, day("2026-08-31"), "UTC")
            .await?
            .is_empty()
    );
    // On the twelfth: 15 left of 50 for 20, at 2.5 = 37.5; FIFO keeps the
    // newest: 10 at 2 and 5 at 3 = 35.
    let twelfth = worth::on_day(&handle, day("2026-09-12"), "UTC").await?;
    assert_eq!(twelfth[0].qty.normalize().to_string(), "15");
    assert_eq!(twelfth[0].value.normalize().to_string(), "37.5");
    assert_eq!(twelfth[0].fifo.normalize().to_string(), "35");
    let totals = worth::totals(&handle, day("2026-09-12"), "UTC").await?;
    assert_eq!((totals.products, totals.unvalued_products), (1, 0));
    assert_eq!(totals.value.normalize().to_string(), "37.5");

    // A count that finds goods nothing was paid for, on a product never
    // received: worth nothing, and said.
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BASE-1".into(),
            name: "Caustic soda".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    actions::add_location(
        &handle,
        NewLocation {
            code: "CUSTOMERS".into(),
            name: "Customers".into(),
            kind: "customer".into(),
            issues_to_work: false,
            parent: None,
        },
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "return",
        moving("BASE-1", "CUSTOMERS", "STOCK", "4"),
        "2026-09-12",
    )
    .await?;
    let totals = worth::totals(&handle, day("2026-09-12"), "UTC").await?;
    assert_eq!((totals.products, totals.unvalued_products), (2, 1));
    let base = worth::on_day(&handle, day("2026-09-12"), "UTC")
        .await?
        .into_iter()
        .find(|row| row.sku == "BASE-1")
        .expect("the soda");
    assert_eq!(base.unvalued.normalize().to_string(), "4");
    assert_eq!(base.value.normalize().to_string(), "0");
    assert!(base.average.is_none());
    Ok(())
}

/// Eight people issuing from one product at once: each line costed at its own
/// moment, the running row and the lines agreeing (the guard: the product's
/// running row, which every move of it writes).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn eight_issues_at_once_leave_the_running_row_and_the_lines_agreeing() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            value: Some("800".parse().expect("a decimal")),
            ..moving("ACID-1", "SUPPLIER", "STOCK", "80")
        },
        TODAY,
    )
    .await?;
    let issues = (0..8).map(|_| {
        let (handle, who) = (handle.clone(), who.clone());
        async move {
            actions::move_stock(
                &handle,
                &who,
                "issue",
                moving("ACID-1", "STOCK", "LINE", "5"),
                TODAY,
            )
            .await
        }
    });
    for issued in futures::future::join_all(issues).await {
        issued?;
    }
    let (qty, value, lines) = running(&handle).await?;
    assert_eq!((qty.as_str(), value.as_str()), ("40", "400"));
    assert_eq!(lines.len(), 9);
    assert!(lines[1..].iter().all(|line| line == "-50"), "{lines:?}");
    Ok(())
}

/// A workspace upgraded from before costs were kept: its moves are costed in
/// the order they happened, once.
#[tokio::test]
async fn an_upgrade_costs_the_moves_written_before() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    // The moves of an older build: no event to cost them.
    handle
        .conn()
        .query("REMOVE EVENT stock_move_costs ON TABLE stock_move")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            value: Some("100".parse().expect("a decimal")),
            ..moving("ACID-1", "SUPPLIER", "STOCK", "10")
        },
        TODAY,
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "4"),
        TODAY,
    )
    .await?;
    let (_, _, none) = running(&handle).await?;
    assert!(none.is_empty());

    xlarge_platform::schema::carried_before(&handle, &["stock".to_string()]).await?;
    xlarge_module_stock::migrate(&handle).await?;
    let (qty, value, lines) = running(&handle).await?;
    assert_eq!((qty.as_str(), value.as_str()), ("6", "60"));
    assert_eq!(lines, ["100", "-40"]);
    // Again: nothing more.
    xlarge_platform::schema::carried_before(&handle, &["stock".to_string()]).await?;
    xlarge_module_stock::migrate(&handle).await?;
    assert_eq!(running(&handle).await?.2.len(), 2);
    Ok(())
}

/// A GS1-128 code finds the product by its GTIN and carries the lot and the
/// expiry the code named (spec 178).
#[tokio::test]
async fn a_gs1_code_fills_the_lot_and_the_expiry() -> Result<()> {
    let db = Db::in_memory().await?;
    let (acme, _) = workspace(&db, "acme").await?;
    xlarge_module_products::actions::create(
        &acme,
        xlarge_module_products::model::NewRecord {
            sku: "BASE-1".into(),
            name: "Sodium hydroxide".into(),
            barcode: Some("8690000000017".into()),
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let hits = actions::scan(&acme, "(01)08690000000017(17)271231(10)LOT-9(21)SN1").await?;
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].what, "product");
    assert_eq!(hits[0].sku, "BASE-1");
    assert_eq!(hits[0].expires_on.as_deref(), Some("2027-12-31"));
    assert_eq!(hits[0].scanned_lot.as_deref(), Some("LOT-9"));
    assert_eq!(hits[0].scanned_serial.as_deref(), Some("SN1"));
    Ok(())
}

/// A lot's report names every move, the document, and the customer of a
/// delivery. A serial is the same kind of code (spec 178).
#[tokio::test]
async fn a_lot_traces_every_move_its_document_and_its_customer() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    lot_tracked(&handle, &acid).await?;
    actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "ACID-1".into(),
            code: "SER-1".into(),
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            lot: Some("SER-1".into()),
            reference: Some("GR-1".into()),
            value: Some("100".parse().expect("a decimal")),
            ..moving("ACID-1", "SUPPLIER", "STOCK", "10")
        },
        TODAY,
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "issue",
        Moving {
            lot: Some("SER-1".into()),
            reference: Some("IRS-1".into()),
            ..moving("ACID-1", "STOCK", "LINE", "4")
        },
        TODAY,
    )
    .await?;
    handle
        .conn()
        .query(
            "CREATE stock_delivery SET
                 code = 'IRS-1',
                 sales_order = type::record('sales_order', 'so-1'),
                 partner_name = 'Deniz Su',
                 shipped_on = '2026-09-18',
                 by = type::record('app_user', $by)",
        )
        .bind(("by", who.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let lines = xlarge_module_stock::published::trace(&handle, "ser-1").await?;
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(
        lines
            .iter()
            .all(|line| line.sku == "ACID-1" && line.code == "SER-1")
    );
    let directions: Vec<&str> = lines.iter().map(|line| line.direction.as_str()).collect();
    assert!(
        directions.contains(&"in") && directions.contains(&"out"),
        "{lines:?}"
    );
    let receipts: Vec<_> = lines
        .iter()
        .filter(|line| line.document.as_deref() == Some("GR-1"))
        .collect();
    assert_eq!(receipts.len(), 2, "{lines:?}");
    assert!(receipts.iter().all(|line| line.customer.is_none()));
    let shipped: Vec<_> = lines
        .iter()
        .filter(|line| line.document.as_deref() == Some("IRS-1"))
        .collect();
    assert_eq!(shipped.len(), 2, "{lines:?}");
    assert!(
        shipped
            .iter()
            .all(|line| line.customer.as_deref() == Some("Deniz Su"))
    );
    assert!(
        shipped
            .iter()
            .all(|line| line.order.as_deref() == Some("so-1"))
    );
    assert!(
        xlarge_module_stock::published::trace(&handle, "nobody")
            .await?
            .is_empty()
    );
    Ok(())
}

/// All there is of a product moved from one shelf to another keeps its worth
/// (spec 117): the arriving line is costed before the leaving one, so the
/// product never passes through nothing on hand mid-move.
#[tokio::test]
async fn all_of_a_product_moved_between_two_shelves_keeps_its_worth() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    actions::add_location(
        &handle,
        NewLocation {
            code: "AWAY".into(),
            name: "Away".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: None,
        },
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            value: Some("200".parse().expect("a decimal")),
            ..moving("ACID-1", "SUPPLIER", "STOCK", "20")
        },
        TODAY,
    )
    .await?;
    actions::move_stock(
        &handle,
        &who,
        "transfer",
        moving("ACID-1", "STOCK", "AWAY", "20"),
        TODAY,
    )
    .await?;
    let (qty, value, _) = running(&handle).await?;
    assert_eq!((qty.as_str(), value.as_str()), ("20", "200"));
    Ok(())
}

/// Consignment sits on its own balance and never enters what the goods are
/// worth (spec 178). Our own receipt still does.
#[tokio::test]
async fn consignment_is_kept_apart_and_out_of_the_average() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    let owner = xlarge_module_partners::actions::create(
        &handle,
        xlarge_module_partners::model::NewPartner {
            code: Some("CON-1".into()),
            name: "Consignor".into(),
            kind: xlarge_module_partners::model::Kind::Supplier,
            tax_number: None,
            email: None,
            phone: None,
            address: None,
            city: None,
            ..xlarge_module_partners::model::NewPartner::default()
        },
    )
    .await?;

    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            value: Some("100".parse().expect("a decimal")),
            ..moving("ACID-1", "SUPPLIER", "STOCK", "10")
        },
        TODAY,
    )
    .await?;
    let (qty, value, _) = running(&handle).await?;
    assert_eq!((qty.as_str(), value.as_str()), ("10", "100"));

    handle
        .guarded(
            "CREATE stock_move SET
                 product = type::record('product', $product),
                 location = stock_location:supplier,
                 qty = -5dec, reason = 'receipt',
                 owner = type::record('partner', $owner),
                 by = type::record('app_user', $by)",
        )
        .bind("product", &acid)
        .bind("owner", &owner.id)
        .bind("by", &who)
        .run()
        .await?;
    handle
        .guarded(
            "CREATE stock_move SET
                 product = type::record('product', $product),
                 location = stock_location:stock,
                 qty = 5dec, reason = 'receipt',
                 owner = type::record('partner', $owner),
                 by = type::record('app_user', $by)",
        )
        .bind("product", &acid)
        .bind("owner", &owner.id)
        .bind("by", &who)
        .run()
        .await?;

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT <string> qty AS qty,
                    IF owner = NONE THEN '' ELSE <string> record::id(owner) END AS owner
             FROM stock_on_hand
             WHERE location = stock_location:stock",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let mut held: Vec<(String, String)> = rows
        .iter()
        .map(|row| {
            (
                row["qty"].as_str().unwrap_or("").to_string(),
                row["owner"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    held.sort();
    assert_eq!(
        held,
        vec![("10".into(), String::new()), ("5".into(), owner.id.clone())],
        "our stock and the consignment share a shelf and not a balance: {rows:?}"
    );
    let (qty, value, _) = running(&handle).await?;
    assert_eq!(
        (qty.as_str(), value.as_str()),
        ("10", "100"),
        "consignment entered the average"
    );

    let priced = refusal(
        handle
            .guarded(
                "CREATE stock_move SET
                     product = type::record('product', $product),
                     location = stock_location:stock,
                     qty = 1dec, value = 50dec, reason = 'receipt',
                     owner = type::record('partner', $owner),
                     by = type::record('app_user', $by)",
            )
            .bind("product", &acid)
            .bind("owner", &owner.id)
            .bind("by", &who)
            .run()
            .await,
        "consignment was given a cost",
    );
    assert_eq!(priced.code, "stock.consignment_is_not_valued");
    assert_eq!(priced.field.as_deref(), Some("value"));

    // Their five does not cover an issue of our eleven.
    let short = actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "11"),
        TODAY,
    )
    .await
    .expect_err("their stock covered ours");
    assert_eq!(short.code, "stock.would_go_negative");

    actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "LINE", "4"),
        TODAY,
    )
    .await?;
    let (qty, value, _) = running(&handle).await?;
    assert_eq!((qty.as_str(), value.as_str()), ("6", "60"));
    assert_eq!(
        on_hand_of(&handle, &owner.id).await?,
        "5",
        "issuing ours took theirs"
    );
    Ok(())
}

/// The consignment balance on the warehouse shelf.
async fn on_hand_of(handle: &Handle, owner: &str) -> Result<String> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT <string> qty AS qty FROM stock_on_hand
             WHERE location = stock_location:stock
               AND owner = type::record('partner', $owner)",
        )
        .bind(("owner", owner.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row["qty"].as_str().map(str::to_string))
        .unwrap_or_default())
}

/// The readme names the schema this module ships, and invariant 223 stays
/// deferred because the reservation that exists is one workspace pool.
#[test]
fn the_readme_names_the_schema_version_and_223_is_not_the_workspace_pool() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = std::fs::read_to_string(root.join("README.md")).expect("the readme");
    let manifest = std::fs::read_to_string(root.join("module.toml")).expect("the manifest");
    let version = manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("schema_version = "))
        .expect("schema_version");
    assert!(
        readme.contains(&format!("| Schema version | {version} |")),
        "the readme does not name schema version {version}"
    );
    let rule = manifest
        .lines()
        .find(|line| line.trim_start().starts_with("223 = "))
        .expect("invariant 223");
    let reason = rule
        .split_once('#')
        .map(|(_, rest)| rest.trim())
        .unwrap_or("");
    assert!(
        reason.contains("company") && reason.contains("not this rule"),
        "223 must say why adding every company a person belongs to is not this rule: {rule}"
    );
}

/// A move written before moves carried `moved_on` falls on the workspace's
/// day, not the UTC day its instant happens to be in.
#[tokio::test]
async fn a_legacy_move_counts_on_the_workspace_s_day_near_midnight() -> Result<()> {
    use xlarge_module_stock::worth;
    let (_db, handle, who) = ready().await?;
    let acid = product(&handle).await?;
    // 00:30 on 1 January in Istanbul is 21:30 on 31 December in UTC. The row
    // is written without `moved_on`, as every move before the field was.
    handle
        .conn()
        .query(
            "CREATE stock_move SET
                 product = type::record('product', $product),
                 location = type::record('stock_location', 'stock'),
                 qty = 10dec, value = 100dec, reason = 'receipt',
                 by = type::record('app_user', $by),
                 at = type::datetime('2025-12-31T21:30:00Z');",
        )
        .bind(("product", acid))
        .bind(("by", who))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let before = chrono::NaiveDate::from_ymd_opt(2025, 12, 31).expect("a day");
    assert!(
        worth::on_day(&handle, before, "Europe/Istanbul")
            .await?
            .is_empty(),
        "the receipt happened on the first, not the year before"
    );
    let after = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).expect("a day");
    let first = worth::on_day(&handle, after, "Europe/Istanbul").await?;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].value.normalize().to_string(), "100");
    assert_eq!(first[0].fifo.normalize().to_string(), "100");
    Ok(())
}

#[tokio::test]
async fn a_later_receipt_cannot_cover_an_earlier_issue() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        moving("ACID-1", "SUPPLIER", "STOCK", "5"),
        TODAY,
    )
    .await?;
    let err = actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "SCRAP", "2"),
        "2026-09-17",
    )
    .await
    .expect_err("nothing held on the seventeenth");
    assert_eq!(err.code, "stock.negative_on_day");
    Ok(())
}

#[tokio::test]
async fn goods_day_checks_the_days_between() -> Result<()> {
    let (_db, handle, who) = ready().await?;
    for (day, qty, from, to, reason) in [
        ("2026-09-12", "5", "SUPPLIER", "STOCK", "receipt"),
        ("2026-09-15", "5", "STOCK", "SCRAP", "issue"),
        (TODAY, "5", "SUPPLIER", "STOCK", "receipt"),
    ] {
        actions::move_stock(&handle, &who, reason, moving("ACID-1", from, to, qty), day).await?;
    }
    let err = actions::move_stock(
        &handle,
        &who,
        "issue",
        moving("ACID-1", "STOCK", "SCRAP", "1"),
        "2026-09-13",
    )
    .await
    .expect_err("a shortage from 15 to 17 September");
    assert_eq!(err.code, "stock.negative_on_day");
    assert!(format!("{err:?}").contains("ACID-1"));
    assert!(format!("{err:?}").contains("2026-09-17"));
    Ok(())
}

/// Each day includes exactly the costs written by then, including charges.
/// This fixture's scrap and delivery entries are the only goods that left.
pub(super) async fn conserved(
    handle: &Handle,
    day: &str,
    paid: i64,
    fifo_out: i64,
    used: i64,
) -> Result<()> {
    use rust_decimal::Decimal;
    let rows =
        xlarge_module_stock::worth::on_day(handle, day.parse().expect("valuation day"), "UTC")
            .await?;
    let amounts: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE IF payload.kind = 'return.cost' THEN '-' + payload.amount ELSE payload.amount END
         FROM _outbox WHERE name = 'books.entry_due'
         AND (payload.company ?? 'the') = 'the' AND payload.day <= $day
         AND payload.kind IN ['stock.scrap', 'delivery.cost', 'return.cost']",
        )
        .bind(("day", day.to_owned()))
        .await?
        .take(0)?;
    let out: Decimal = amounts
        .iter()
        .map(|s| s.parse::<Decimal>().expect("written cost"))
        .sum();
    let stock: Decimal = rows.iter().map(|r| r.value).sum();
    assert_eq!(
        Decimal::from(paid),
        stock + out + Decimal::from(used),
        "{day}"
    );
    assert_eq!(
        Decimal::from(paid),
        rows.iter().map(|r| r.fifo).sum::<Decimal>() + Decimal::from(fifo_out),
        "FIFO on {day}"
    );
    Ok(())
}

#[tokio::test]
async fn goods_day_two_people_enter_receipts_after_the_report() -> Result<()> {
    let (_, h, who) = ready().await?;
    let second = identity::create_user(
        &h,
        NewUser {
            email: "second@example.com".into(),
            name: "Second keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    priced(&h, &who, "2026-12-03", 100).await?;
    conserved(&h, "2026-12-03", 100, 0, 0).await?;
    let (first, other) = tokio::join!(
        priced(&h, &who, "2026-12-01", 200),
        priced(&h, &second.id, "2026-12-02", 300)
    );
    first?;
    other?;
    for (day, paid) in [
        ("2026-12-01", 200),
        ("2026-12-02", 500),
        ("2026-12-03", 600),
    ] {
        conserved(&h, day, paid, 0, 0).await?;
    }
    Ok(())
}

#[tokio::test]
async fn goods_day_upgrade_keeps_the_old_bill_once() -> Result<()> {
    let (_, h, who) = ready().await?;
    priced(&h, &who, "2026-12-01", 100).await?;
    bill_charge(&h, &who, "2026-12-02").await?;
    for _ in 0..2 {
        xlarge_platform::schema::carried_before(&h, &["stock".to_owned()]).await?;
        xlarge_module_stock::migrate(&h).await?;
        let days: Vec<String> = h.conn().query(
            "SELECT VALUE days FROM stock_day WHERE company = company:the AND product.sku = 'ACID-1'"
        ).await?.take(0)?;
        assert_eq!(days.len(), 1);
        conserved(&h, "2026-12-01", 100, 0, 0).await?;
        conserved(&h, "2026-12-02", 120, 0, 0).await?;
    }
    priced(&h, &who, "2026-12-01", 200).await?;
    conserved(&h, "2026-12-01", 300, 0, 0).await?;
    conserved(&h, "2026-12-02", 320, 0, 0).await
}

/// An older build wrote a full return at the receipt's 100 though a bill had
/// made the shelf worth 120, and then called the empty shelf worth nothing.
/// Its row stays as written, and the list says nothing is left.
#[tokio::test]
async fn goods_day_upgrade_leaves_an_emptied_shelf_worth_nothing() -> Result<()> {
    let (_, h, who) = ready().await?;
    priced(&h, &who, "2026-12-01", 100).await?;
    bill_charge(&h, &who, "2026-12-02").await?;
    let mut back = moving("ACID-1", "STOCK", "SUPPLIER", "10");
    back.value = Some((-100).into());
    actions::move_stock(&h, &who, "return", back, "2026-12-03").await?;
    h.conn()
        .query(
            "BEGIN;
             CREATE stock_rebuild:cost;
             LET $written = (SELECT * OMIT id FROM stock_move_cost WHERE reason = 'return')[0];
             DELETE stock_move_cost WHERE reason = 'return';
             CREATE stock_move_cost CONTENT object::extend($written, { value: -100dec });
             DELETE stock_rebuild:cost;
             DELETE stock_day;
             COMMIT;",
        )
        .await?
        .check()?;
    xlarge_platform::schema::carried_before(&h, &["stock".to_owned()]).await?;
    xlarge_module_stock::migrate(&h).await?;
    let on = async |day: &str| -> Result<Vec<(String, String)>> {
        Ok(
            xlarge_module_stock::worth::on_day(&h, day.parse().expect("a day"), "UTC")
                .await?
                .iter()
                .map(|row| {
                    (
                        row.qty.normalize().to_string(),
                        row.value.normalize().to_string(),
                    )
                })
                .collect(),
        )
    };
    assert_eq!(on("2026-12-02").await?, [("10".into(), "120".into())]);
    assert_eq!(on("2026-12-03").await?, []);
    priced(&h, &who, "2026-12-04", 200).await?;
    assert_eq!(on("2026-12-04").await?, [("10".into(), "200".into())]);
    let (_, _, written) = running(&h).await?;
    assert_eq!(written, ["100", "-100", "200"], "the rows stay as written");
    Ok(())
}

#[tokio::test]
async fn goods_day_late_receipt_preserves_issued_cost() -> Result<()> {
    let (_, h, who) = ready().await?;
    priced(&h, &who, "2026-12-01", 100).await?;
    actions::move_stock(
        &h,
        &who,
        "scrap",
        moving("ACID-1", "STOCK", "SCRAP", "4"),
        "2026-12-04",
    )
    .await?;
    priced(&h, &who, "2026-12-02", 200).await?;
    bill_charge(&h, &who, "2026-12-03").await?;
    priced(&h, &who, "2026-12-05", 100).await?;
    for (day, paid, out) in [
        ("2026-12-01", 100, 0),
        ("2026-12-02", 300, 0),
        ("2026-12-03", 320, 0),
        ("2026-12-04", 320, 40),
        ("2026-12-05", 420, 40),
    ] {
        conserved(&h, day, paid, out, 0).await?;
    }
    Ok(())
}

#[tokio::test]
async fn goods_day_late_issue_takes_current_average_and_oldest_layer() -> Result<()> {
    let (_, h, who) = ready().await?;
    priced(&h, &who, "2026-12-01", 100).await?;
    priced(&h, &who, "2026-12-03", 300).await?;
    actions::move_stock(
        &h,
        &who,
        "scrap",
        moving("ACID-1", "STOCK", "SCRAP", "4"),
        "2026-12-02",
    )
    .await?;
    for (day, paid, out) in [
        ("2026-12-01", 100, 0),
        ("2026-12-02", 100, 40),
        ("2026-12-03", 400, 40),
    ] {
        conserved(&h, day, paid, out, 0).await?;
    }
    Ok(())
}
async fn priced(handle: &Handle, who: &str, day: &str, value: i64) -> Result<()> {
    let mut receipt = moving("ACID-1", "SUPPLIER", "STOCK", "10");
    receipt.value = Some(value.into());
    actions::move_stock(handle, who, "receipt", receipt, day).await?;
    Ok(())
}
async fn bill_charge(handle: &Handle, who: &str, day: &str) -> Result<()> {
    use xlarge_module_stock::value_share::{BilledDifference, BilledReceipt, billed};
    let shares = billed(
        handle,
        who,
        &BilledDifference {
            bill: "B".into(),
            reference: "B".into(),
            company: "the".into(),
            day: day.into(),
            difference: 20.into(),
            places: 2,
            receipts: vec![BilledReceipt {
                document: "R".into(),
                product: product(handle).await?,
                variant: None,
                place: "STOCK".into(),
                qty: 10.into(),
                value: 100.into(),
            }],
        },
    )?;
    let mut write = handle.guarded(shares.statement);
    for (key, value) in shares.binds {
        write = write.bind(key, value);
    }
    write.run().await?;
    Ok(())
}

#[tokio::test]
async fn goods_day_counter_sale_and_partial_receipt() -> Result<()> {
    use xlarge_module_stock::published::{Selling, recorded_sale};
    let (_, h, who) = ready().await?;
    h.guarded("CREATE stock_location:customer SET kind='customer',issues_to_work=true,code='CUSTOMER',name='Counter';").run().await?;
    let line = || Selling {
        sku: "ACID-1".into(),
        lot: None,
        shelf: "STOCK".into(),
        qty: 2.into(),
        reference: "T1".into(),
    };
    let sold = chrono::NaiveDate::from_ymd_opt(2026, 12, 30).expect("sale day");
    let sale = async || {
        recorded_sale(
            &h,
            &who,
            "T1",
            vec![line(), line()],
            chrono::Utc::now(),
            sold,
            sold.succ_opt().expect("day after sale"),
        )
        .await
    };
    let rolled_back = sale()
        .await?
        .append_to(h.guarded("LET $other_work = true;"))
        .and("THROW '{\"code\":\"stock.no_customer_place\"}';")
        .run()
        .await;
    assert!(rolled_back.is_err());
    for _ in 0..2 {
        let sale = sale().await?;
        sale.append_to(h.guarded("LET $other_work = true;"))
            .run()
            .await?;
    }
    let mut receipt = moving("ACID-1", "SUPPLIER", "STOCK", "1");
    receipt.value = Some(10.into());
    actions::move_stock(&h, &who, "receipt", receipt, "2026-12-31").await?;
    let cost = actions::cost(&h, "ACID-1").await?;
    assert_eq!(cost.on_hand_qty, rust_decimal::Decimal::from(-3));
    // All of this receipt settles the earlier sale, which took nothing, and
    // three units are still missing at no cost. FIFO assigns it the same way.
    assert_eq!(cost.on_hand_value, rust_decimal::Decimal::ZERO);
    conserved(&h, "2026-12-30", 0, 0, 0).await?;
    let report =
        xlarge_module_stock::worth::on_day(&h, sold.succ_opt().expect("receipt"), "UTC").await?;
    assert_eq!(report[0].fifo, rust_decimal::Decimal::ZERO);
    conserved(&h, "2026-12-31", 10, 10, 0).await
}

#[tokio::test]
async fn goods_day_later_commit() -> Result<()> {
    let (_, h, who) = ready().await?;
    let id = product(&h).await?;
    // Two variants write independent balances. Hold the first transaction
    // open until the second has committed and the report has read it.
    let early = surrealdb::Surreal::clone(h.conn()).begin().await?;
    early.query("CREATE stock_move SET product = type::record('product',$product),
          variant = (SELECT VALUE id FROM product_variant WHERE product = type::record('product',$product) LIMIT 1)[0],
          location=stock_location:stock, qty=1dec, value=20dec, reason='receipt',
          by=type::record('app_user',$by), moved_on='2026-12-01';")
        .bind(("product",id)).bind(("by",who.clone())).await?.check()?;
    priced(&h, &who, "2026-12-02", 100).await?;
    conserved(&h, "2026-12-02", 100, 0, 0).await?;
    early.commit().await?;
    conserved(&h, "2026-12-01", 20, 0, 0).await?;
    conserved(&h, "2026-12-02", 120, 0, 0).await
}

#[tokio::test]
async fn goods_day_fifo_deficit() -> Result<()> {
    use xlarge_module_stock::published::{Selling, recorded_sale};
    let (_, h, who) = ready().await?;
    h.guarded("CREATE stock_location:customer SET kind='customer',issues_to_work=true,code='CUSTOMER',name='Counter';").run().await?;
    let mut receipt = moving("ACID-1", "SUPPLIER", "STOCK", "2");
    receipt.value = Some(20.into());
    actions::move_stock(&h, &who, "receipt", receipt, "2026-12-28").await?;
    let day = "2026-12-29".parse().expect("fixed day");
    recorded_sale(
        &h,
        &who,
        "T",
        vec![Selling {
            sku: "ACID-1".into(),
            lot: None,
            shelf: "STOCK".into(),
            qty: 5.into(),
            reference: "T".into(),
        }],
        chrono::Utc::now(),
        day,
        day,
    )
    .await?
    .append_to(h.guarded("LET $other_work = true;"))
    .run()
    .await?;
    priced(&h, &who, "2026-12-30", 100).await?;
    conserved(&h, "2026-12-28", 20, 0, 0).await?;
    conserved(&h, "2026-12-29", 20, 20, 0).await?;
    conserved(&h, "2026-12-30", 120, 50, 0).await
}

#[tokio::test]
async fn goods_day_empty_after_supplier_return() -> Result<()> {
    let (_, h, who) = ready().await?;
    priced(&h, &who, "2026-12-01", 100).await?;
    priced(&h, &who, "2026-12-02", 200).await?;
    actions::move_stock(
        &h,
        &who,
        "scrap",
        moving("ACID-1", "STOCK", "SCRAP", "10"),
        "2026-12-03",
    )
    .await?;
    let mut back = moving("ACID-1", "STOCK", "SUPPLIER", "10");
    back.value = Some((-200).into());
    actions::move_stock(&h, &who, "return", back, "2026-12-04").await?;
    assert_eq!(running(&h).await?.1, "0");
    let amounts:Vec<String>=h.conn().query("SELECT VALUE payload.amount FROM _outbox WHERE name='books.entry_due' AND payload.kind='return.cost'").await?.take(0)?;
    assert_eq!(amounts, ["50"]);
    priced(&h, &who, "2026-12-05", 100).await?;
    assert_eq!(running(&h).await?.1, "100");
    for (day, paid, out) in [
        ("2026-12-01", 100, 0),
        ("2026-12-02", 300, 0),
        ("2026-12-03", 300, 100),
        ("2026-12-04", 100, 100),
        ("2026-12-05", 200, 100),
    ] {
        conserved(&h, day, paid, out, 0).await?;
    }
    Ok(())
}
