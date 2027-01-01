//! Stocktakes and transfers between shelves (spec 017), with a test for each
//! thing that must not happen: a count against the books of the wrong moment,
//! a difference posted without a second person, a closed count changed, goods
//! reaching in transit without a transfer, a transfer sent twice or sending
//! more than its shelf has.

use rust_decimal::Decimal;
use xlarge_platform::approval::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

use xlarge_module_stock::model::{Moving, NewLocation};
use xlarge_module_stock::{actions, counts, transfers};

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

/// A workspace with two people, acid and a base on its shelves, a shelf inside
/// the warehouse, a second store room, and a manager who decides differences.
async fn ready() -> Result<(Db, Handle, Ctx, Ctx)> {
    at_clock(xlarge_platform::clock::Clock::System).await
}

async fn december() -> Result<(Db, Handle, Ctx, Ctx)> {
    at_clock(
        xlarge_platform::clock::Clock::fixed("2026-12-30T09:00:00Z").expect("fixed test clock"),
    )
    .await
}

async fn at_clock(clock: xlarge_platform::clock::Clock) -> Result<(Db, Handle, Ctx, Ctx)> {
    let db = Db::in_memory().await?.with_clock(clock);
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
    xlarge_platform::entitlement::grant(&db, "acme", "stock", Some("the fixture".into()), None)
        .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    actions::seed_locations(&handle).await?;
    transfers::ensure_transit_place(&handle).await?;
    for (code, parent) in [("STOCK-A", Some("STOCK")), ("LAB", None)] {
        actions::add_location(
            &handle,
            NewLocation {
                code: code.into(),
                name: code.into(),
                kind: "internal".into(),
                issues_to_work: false,
                parent: parent.map(str::to_string),
            },
        )
        .await?;
    }
    for (email, role) in [
        ("keeper@example.com", Role::Operator),
        ("manager@example.com", Role::Manager),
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
    for (sku, name) in [("ACID", "Sulphuric acid"), ("BASE", "Sodium hydroxide")] {
        xlarge_module_products::actions::create(
            &handle,
            xlarge_module_products::model::NewRecord {
                sku: sku.into(),
                name: name.into(),
                barcode: None,
                customs_code: None,
                unit: "KG".into(),
                kind: None,
            },
        )
        .await?;
    }
    handle
        .conn()
        .query("CREATE approval_policy SET subject = 'stock.adjustment', steps = ['manager']")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let keeper = acting_as(&db, &handle, "keeper@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    for (sku, to, qty) in [
        ("ACID", "STOCK", "10"),
        ("ACID", "STOCK-A", "4"),
        ("BASE", "STOCK", "10"),
    ] {
        moving(&keeper, "receipt", sku, "SUPPLIER", to, qty).await?;
    }
    Ok((db, handle, keeper, manager))
}

async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn moving(ctx: &Ctx, reason: &str, sku: &str, from: &str, to: &str, qty: &str) -> Result<()> {
    actions::move_stock(
        ctx.handle(),
        &ctx.principal().user,
        reason,
        Moving {
            sku: sku.into(),
            lot: None,
            from: from.into(),
            to: to.into(),
            qty: d(qty),
            unit: None,
            value: None,
            reference: None,
        },
        &ctx.today().to_string(),
    )
    .await
    .map(|_| ())
}

async fn on_hand(handle: &Handle, sku: &str, place: &str) -> Result<Decimal> {
    let rows: Vec<Decimal> = handle
        .conn()
        .query(
            "SELECT VALUE qty FROM stock_on_hand
             WHERE product.sku = $sku AND location.code = $place",
        )
        .bind(("sku", sku.to_string()))
        .bind(("place", place.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(rows.into_iter().sum())
}

fn counting(id: &str, sku: &str, place: &str, counted: &str) -> counts::Counting {
    counts::Counting {
        id: id.into(),
        sku: sku.into(),
        variant: None,
        lot: None,
        place: place.into(),
        counted: d(counted),
    }
}

/// The open steps of the requests a count raised, oldest first, with what
/// each asks for.
async fn asked(handle: &Handle) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, input.sku AS sku, input.qty AS qty,
                    input.from AS from_id, input.to AS to_id, input.reference AS reference
             FROM approval_request ORDER BY created_at;
             SELECT record::id(id) AS id, code FROM stock_location;",
        )
        .await
        .map_err(AppError::from)?;
    let mut requests: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let places: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
    let code = |id: &serde_json::Value| {
        places
            .iter()
            .find(|place| &place["id"] == id)
            .map(|place| place["code"].clone())
            .unwrap_or_default()
    };
    for request in &mut requests {
        request["from"] = code(&request["from_id"]);
        request["to"] = code(&request["to_id"]);
    }
    Ok(requests)
}

fn code_of(err: AppError) -> String {
    err.code.to_string()
}

/// A stocktake lists what the books hold on its shelf and every place inside
/// it, and only a shelf is counted.
// invariant 213
// invariant 254
#[tokio::test]
async fn opening_a_count_lists_what_the_books_hold_on_the_shelf_and_inside_it() -> Result<()> {
    let (_db, _handle, keeper, _) = ready().await?;
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    assert!(count.code.starts_with("SAY-"), "{}", count.code);
    assert!(count.open);
    let lines: Vec<(String, String, Decimal)> = count
        .lines
        .iter()
        .map(|line| (line.place.clone(), line.sku.clone(), line.expected))
        .collect();
    assert_eq!(
        lines,
        vec![
            ("STOCK".into(), "ACID".into(), d("10")),
            ("STOCK".into(), "BASE".into(), d("10")),
            ("STOCK-A".into(), "ACID".into(), d("4")),
        ]
    );
    assert!(count.lines.iter().all(|line| line.counted.is_none()));

    let refused = counts::open_count(
        &keeper,
        counts::Opening {
            place: "SUPPLIER".into(),
        },
    )
    .await
    .expect_err("a supplier's place is no shelf");
    assert_eq!(code_of(refused), "stock.count_on_a_shelf");
    Ok(())
}

/// A line the books do not have is added, expecting what they hold, which is
/// nothing; and a place outside the count is refused.
// invariant 212
#[tokio::test]
async fn a_line_the_books_do_not_have_is_added_expecting_what_they_hold() -> Result<()> {
    let (_db, _handle, keeper, _) = ready().await?;
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    let added = counts::count_line(&keeper, counting(&count.id, "BASE", "STOCK-A", "3")).await?;
    assert_eq!(
        (added.sku.as_str(), added.place.as_str()),
        ("BASE", "STOCK-A")
    );
    assert_eq!(added.position, 4);
    assert_eq!(added.expected, Decimal::ZERO);
    assert_eq!(added.counted, Some(d("3")));
    assert_eq!(added.difference, Some(d("3")));

    let refused = counts::count_line(&keeper, counting(&count.id, "ACID", "LAB", "1"))
        .await
        .expect_err("LAB is not inside STOCK");
    assert_eq!(code_of(refused), "stock.place_outside_the_count");
    Ok(())
}

/// The company's case: a line counted at ten, a receipt at half
/// past and an issue after it, the close at eleven. The difference is the
/// count against the books when the line was counted, and the receipt and the
/// issue are neither a false surplus nor a false shortfall. One request per
/// differing line, in its direction; none for a line that agrees or was never
/// counted; and only the manager's yes posts it.
// invariant 224
// invariant 257
// invariant 258
#[tokio::test]
async fn the_difference_is_against_the_books_when_the_line_was_counted() -> Result<()> {
    let (_db, handle, keeper, manager) = ready().await?;
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    // Two more acid than the books, three less base; the acid inside is
    // never counted.
    counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "12")).await?;
    counts::count_line(&keeper, counting(&count.id, "BASE", "STOCK", "7")).await?;
    // After the count: five acid arrive and three leave.
    moving(&keeper, "receipt", "ACID", "SUPPLIER", "STOCK", "5").await?;
    moving(&keeper, "issue", "ACID", "STOCK", "PRODUCTION", "3").await?;

    let closed = counts::close_count(&keeper, &count.id).await?;
    assert_eq!(closed.state, "closed");
    let acid = &closed.lines[0];
    assert_eq!((acid.book, acid.difference), (Some(d("10")), Some(d("2"))));
    assert!(acid.request.is_some());
    assert!(
        closed.lines[2].request.is_none(),
        "an uncounted line asked for something"
    );

    let requests = asked(&handle).await?;
    assert_eq!(requests.len(), 2, "{requests:?}");
    let by_sku = |sku: &str| {
        requests
            .iter()
            .find(|r| r["sku"] == sku)
            .cloned()
            .expect(sku)
    };
    let acid = by_sku("ACID");
    assert_eq!(
        (acid["from"].as_str(), acid["to"].as_str()),
        (Some("COUNT"), Some("STOCK"))
    );
    assert_eq!(acid["qty"], "2");
    assert_eq!(acid["reference"].as_str(), Some(closed.code.as_str()));
    let base = by_sku("BASE");
    assert_eq!(
        (base["from"].as_str(), base["to"].as_str()),
        (Some("STOCK"), Some("COUNT"))
    );
    assert_eq!(base["qty"], "3");

    // Nothing has moved yet.
    assert_eq!(on_hand(&handle, "ACID", "STOCK").await?, d("12"));
    let step: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM approval_step
             WHERE request = type::record('approval_request', $r) AND decision = NONE",
        )
        .bind(("r", acid["id"].as_str().unwrap_or_default().to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let outcome = approval::decide(
        &manager,
        &xlarge_module_stock::approvals::definitions(),
        &step[0],
        "approved",
    )
    .await?;
    assert_eq!(outcome, Outcome::Approved);
    // Ten, and five in, three out, and the two the count found.
    assert_eq!(on_hand(&handle, "ACID", "STOCK").await?, d("14"));
    assert_eq!(
        on_hand(&handle, "BASE", "STOCK").await?,
        d("10"),
        "the base's is not decided yet"
    );
    // The acid was received at no value, so the approved difference cost
    // nothing and the books are not told (spec 143).
    let told: Vec<String> = handle
        .conn()
        .query("SELECT VALUE payload.kind FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(
        told.is_empty(),
        "a line that cost nothing was posted: {told:?}"
    );
    Ok(())
}

/// A valued surplus and shortage tell the books, scrap from a shelf does too,
/// and a transfer or a valueless scrap does not (spec 143).
#[tokio::test]
async fn a_valued_stocktake_and_scrap_tell_the_books() -> Result<()> {
    let (_db, handle, keeper, manager) = ready().await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "SALT".into(),
            name: "Salt".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "PEPPER".into(),
            name: "Pepper".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    actions::move_stock(
        keeper.handle(),
        &keeper.principal().user,
        "receipt",
        Moving {
            sku: "SALT".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("10"),
            unit: None,
            value: Some(d("50")),
            reference: Some("hand".into()),
        },
        &keeper.today().to_string(),
    )
    .await?;
    actions::move_stock(
        keeper.handle(),
        &keeper.principal().user,
        "receipt",
        Moving {
            sku: "PEPPER".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("10"),
            unit: None,
            value: Some(d("40")),
            reference: None,
        },
        &keeper.today().to_string(),
    )
    .await?;
    // Ten kilograms at fifty: five a kilogram. Two thrown away cost ten.
    moving(&keeper, "scrap", "SALT", "STOCK", "SCRAP", "2").await?;
    // A transfer between shelves posts nothing, and neither does scrap of
    // the acid, which was received at no value.
    moving(&keeper, "transfer", "SALT", "STOCK", "LAB", "1").await?;
    moving(&keeper, "scrap", "ACID", "STOCK", "SCRAP", "1").await?;

    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    // Seven left on the shelf (ten, less two scrapped, less one transferred).
    // Nine counted is a surplus of two, at five each.
    counts::count_line(&keeper, counting(&count.id, "SALT", "STOCK", "9")).await?;
    // Ten pepper at forty, four a kilogram. Eight counted is a shortage of two.
    counts::count_line(&keeper, counting(&count.id, "PEPPER", "STOCK", "8")).await?;
    // The base is ten and unvalued. Eight counted is a shortage that cost nothing.
    counts::count_line(&keeper, counting(&count.id, "BASE", "STOCK", "8")).await?;
    counts::close_count(&keeper, &count.id).await?;
    for request in asked(&handle).await? {
        if request["sku"] != "SALT" && request["sku"] != "PEPPER" && request["sku"] != "BASE" {
            continue;
        }
        let step: Vec<String> = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM approval_step
                 WHERE request = type::record('approval_request', $r) AND decision = NONE",
            )
            .bind(("r", request["id"].as_str().unwrap_or_default().to_string()))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        approval::decide(
            &manager,
            &xlarge_module_stock::approvals::definitions(),
            &step[0],
            "approved",
        )
        .await?;
    }

    let told: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let kind = |name: &str| {
        told.iter()
            .filter(|payload| payload["kind"] == name)
            .cloned()
            .collect::<Vec<_>>()
    };
    let scrap = kind("stock.scrap");
    assert_eq!(scrap.len(), 1, "{told:?}");
    assert_eq!(scrap[0]["amount"], "10");
    assert!(
        scrap[0]["document"]
            .as_str()
            .unwrap_or("")
            .starts_with("stock_move:"),
        "{scrap:?}"
    );
    let surplus = kind("stocktake.surplus");
    assert_eq!(surplus.len(), 1, "{told:?}");
    assert_eq!(surplus[0]["amount"], "10");
    let short = kind("stocktake.shortage");
    assert_eq!(short.len(), 1, "{told:?}");
    assert_eq!(short[0]["amount"], "8");
    assert!(
        told.iter().all(|payload| {
            matches!(
                payload["kind"].as_str(),
                Some("stock.scrap") | Some("stocktake.surplus") | Some("stocktake.shortage")
            )
        }),
        "a transfer, a receipt or a valueless line was posted: {told:?}"
    );
    Ok(())
}

/// A closed stocktake does not change, is not closed twice, and a cancelled
/// one raised nothing.
#[tokio::test]
async fn a_closed_count_does_not_change() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "11")).await?;
    counts::close_count(&keeper, &count.id).await?;
    let refused = counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "9"))
        .await
        .expect_err("a closed count was counted again");
    assert_eq!(code_of(refused), "stock.count_is_closed");
    let refused = counts::close_count(&keeper, &count.id)
        .await
        .expect_err("closed twice");
    assert_eq!(code_of(refused), "stock.count_is_closed");

    let other = counts::open_count(
        &keeper,
        counts::Opening {
            place: "LAB".into(),
        },
    )
    .await?;
    counts::cancel_count(&keeper, &other.id).await?;
    assert_eq!(
        asked(&handle).await?.len(),
        1,
        "a cancelled count asked for something"
    );
    Ok(())
}

/// Two people press close at the same moment: one closes the stocktake, the
/// other is told it is closed, and the one line that differs asked once. The
/// manager approves everything that waits, and the shelf holds what was
/// counted, not twice the difference.
// invariant 258
#[tokio::test]
async fn a_count_closed_twice_at_once_asks_for_each_difference_once() -> Result<()> {
    let (_db, handle, keeper, manager) = ready().await?;
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "12")).await?;

    let (one, two) = tokio::join!(
        counts::close_count(&keeper, &count.id),
        counts::close_count(&keeper, &count.id)
    );
    let refused: Vec<String> = [one, two]
        .into_iter()
        .filter_map(Result::err)
        .map(code_of)
        .collect();
    assert_eq!(refused, vec!["stock.count_is_closed".to_string()]);
    let requests = asked(&handle).await?;
    assert_eq!(requests.len(), 1, "{requests:?}");
    let closed = counts::count(&handle, &count.id).await?;
    assert_eq!(closed.state, "closed");
    assert_eq!(
        closed.lines[0].request.as_deref(),
        requests[0]["id"].as_str()
    );

    assert_eq!(approve_everything(&handle, &manager).await?, 1);
    assert_eq!(on_hand(&handle, "ACID", "STOCK").await?, d("12"));
    Ok(())
}

/// Close and cancel at the same moment: one of them happens. A cancelled
/// stocktake asked for nothing, and a closed one asked for its difference.
/// Both orders, so each gets to start first.
#[tokio::test]
async fn a_count_closed_and_cancelled_at_once_never_asks_when_cancelled() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    let mut waiting = 0;
    for close_first in [true, false, true, false] {
        let count = counts::open_count(
            &keeper,
            counts::Opening {
                place: "STOCK".into(),
            },
        )
        .await?;
        counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "12")).await?;
        counts::count_line(&keeper, counting(&count.id, "BASE", "STOCK", "7")).await?;
        let (closed, cancelled) = if close_first {
            tokio::join!(
                counts::close_count(&keeper, &count.id),
                counts::cancel_count(&keeper, &count.id)
            )
        } else {
            let (cancelled, closed) = tokio::join!(
                counts::cancel_count(&keeper, &count.id),
                counts::close_count(&keeper, &count.id)
            );
            (closed, cancelled)
        };
        let refused: Vec<String> = [closed, cancelled]
            .into_iter()
            .filter_map(Result::err)
            .map(code_of)
            .collect();
        assert_eq!(refused, vec!["stock.count_is_closed".to_string()]);

        let now = counts::count(&handle, &count.id).await?;
        let raised = asked(&handle).await?.len() - waiting;
        waiting += raised;
        match now.state.as_str() {
            "cancelled" => {
                assert_eq!(raised, 0, "a cancelled stocktake asked for something");
                assert!(now.lines.iter().all(|line| line.request.is_none()));
            }
            state => {
                assert_eq!(state, "closed");
                assert_eq!(raised, 2);
            }
        }
    }
    Ok(())
}

/// A line counted again while the stocktake closes: what is asked for is what
/// the line says, never the count it replaced.
#[tokio::test]
async fn a_line_counted_again_during_the_close_asks_for_what_it_says() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    for close_first in [true, false, true, false] {
        let count = counts::open_count(
            &keeper,
            counts::Opening {
                place: "STOCK".into(),
            },
        )
        .await?;
        counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "12")).await?;
        let again = counting(&count.id, "ACID", "STOCK", "15");
        let (closed, counted) = if close_first {
            tokio::join!(
                counts::close_count(&keeper, &count.id),
                counts::count_line(&keeper, again)
            )
        } else {
            let (counted, closed) = tokio::join!(
                counts::count_line(&keeper, again),
                counts::close_count(&keeper, &count.id)
            );
            (closed, counted)
        };
        if let Err(refused) = counted {
            assert_eq!(code_of(refused), "stock.count_is_closed");
        }
        match closed {
            // Somebody changed the sheet while it was being closed: nothing
            // was asked for, and it is closed as it now reads.
            Err(refused) => {
                assert_eq!(code_of(refused), "stock.stale");
                counts::close_count(&keeper, &count.id).await?;
            }
            Ok(closed) => assert_eq!(closed.state, "closed"),
        }
        let now = counts::count(&handle, &count.id).await?;
        let mine: Vec<serde_json::Value> = asked(&handle)
            .await?
            .into_iter()
            .filter(|request| request["reference"].as_str() == Some(now.code.as_str()))
            .collect();
        assert_eq!(mine.len(), 1, "{mine:?}");
        assert_eq!(
            now.lines[0].difference,
            mine[0]["qty"].as_str().map(d),
            "{mine:?}"
        );
    }
    Ok(())
}

// Vary the start of the first BASE count across the close transaction.
// invariant 257
// invariant 258
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_first_count_and_close_request_the_difference_or_refuse_the_count() -> Result<()>
{
    let (_db, handle, keeper, _) = ready().await?;
    for delay in (0..=5000).step_by(100) {
        let count = counts::open_count(
            &keeper,
            counts::Opening {
                place: "STOCK".into(),
            },
        )
        .await?;
        counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "12")).await?;
        let (closed, counted) = tokio::join!(counts::close_count(&keeper, &count.id), async {
            tokio::time::sleep(std::time::Duration::from_micros(delay)).await;
            counts::count_line(&keeper, counting(&count.id, "BASE", "STOCK", "7")).await
        });
        if let Err(err) = closed {
            assert_eq!(code_of(err), "stock.stale");
            counts::close_count(&keeper, &count.id).await?;
        }
        let now = counts::count(&handle, &count.id).await?;
        assert_eq!(now.state, "closed");
        let base = now
            .lines
            .iter()
            .find(|line| line.sku == "BASE" && line.place == "STOCK")
            .unwrap();
        match counted {
            Ok(_) => {
                assert_eq!(base.counted, Some(d("7")));
                assert_eq!(base.book, Some(d("10")));
                assert!(
                    base.request.is_some(),
                    "closed with an unrequested BASE difference at {delay}us"
                );
            }
            Err(err) => {
                assert_eq!(code_of(err), "stock.count_is_closed");
                assert_eq!(base.counted, None);
                assert_eq!(base.request, None);
            }
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_counts_of_different_lines_both_land() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    for _ in 0..24 {
        let count = counts::open_count(
            &keeper,
            counts::Opening {
                place: "STOCK".into(),
            },
        )
        .await?;
        let (acid, base) = tokio::join!(
            counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "12")),
            counts::count_line(&keeper, counting(&count.id, "BASE", "STOCK", "7"))
        );
        acid?;
        base?;
        let now = counts::count(&handle, &count.id).await?;
        assert!(now.open);
        for (sku, qty) in [("ACID", "12"), ("BASE", "7")] {
            let line = now
                .lines
                .iter()
                .find(|line| line.sku == sku && line.place == "STOCK")
                .unwrap();
            assert_eq!(line.counted, Some(d(qty)));
            assert_eq!(line.book, Some(d("10")));
        }
    }
    Ok(())
}

fn line(id: &str, sku: &str, qty: &str) -> transfers::NewTransferLine {
    transfers::NewTransferLine {
        id: id.into(),
        sku: sku.into(),
        lot: None,
        qty: d(qty),
    }
}

/// Draft, sent, received: sent, the goods leave the shelf and lie in transit,
/// on no shelf and free for nothing; received, they reach the other one. A
/// transfer is not sent twice, and a sent one is not cancelled.
// invariant 246
#[tokio::test]
async fn a_transfer_goes_from_draft_to_sent_to_received() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    let transfer = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    assert!(transfer.code.starts_with("TRF-"), "{}", transfer.code);
    let screen =
        xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/transfer_document.toml"))
            .expect("transfer");
    let when = screen
        .components
        .iter()
        .find(|c| c.id == "send")
        .expect("send")
        .properties["when"]
        .as_str()
        .expect("when");
    let sendable = |row: &transfers::Transfer| {
        serde_json::json!({"transfer":row})
            .pointer(when)
            .and_then(|v| v.as_bool())
            .expect("send flag")
    };
    assert!(!sendable(&transfer));
    let refused = transfers::send(&keeper, &transfer.id)
        .await
        .expect_err("an empty transfer was sent");
    assert_eq!(code_of(refused), "stock.nothing_to_send");
    transfers::add_line(&keeper, line(&transfer.id, "ACID", "4")).await?;
    assert!(sendable(&transfers::transfer(&handle, &transfer.id).await?));

    let sent = transfers::send(&keeper, &transfer.id).await?;
    assert!(!sendable(&sent));
    assert_eq!(sent.state, "sent");
    assert_eq!(on_hand(&handle, "ACID", "STOCK").await?, d("6"));
    assert_eq!(on_hand(&handle, "ACID", "TRANSIT").await?, d("4"));
    assert_eq!(on_hand(&handle, "ACID", "LAB").await?, Decimal::ZERO);
    let level = xlarge_module_stock::levels::levels(&handle, None)
        .await?
        .into_iter()
        .find(|level| level.sku == "ACID")
        .expect("acid's level");
    assert_eq!(
        (level.on_hand, level.in_transit, level.free),
        (d("10"), d("4"), d("10"))
    );

    for refused in [
        transfers::send(&keeper, &transfer.id)
            .await
            .expect_err("sent twice"),
        transfers::cancel(&keeper, &transfer.id)
            .await
            .expect_err("a sent transfer was cancelled"),
    ] {
        assert_eq!(code_of(refused), "stock.transfer_cannot");
    }
    let refused = transfers::add_line(&keeper, line(&transfer.id, "BASE", "1"))
        .await
        .expect_err("a line was added to a sent transfer");
    assert_eq!(code_of(refused), "stock.transfer_not_a_draft");

    let received = transfers::receive(&keeper, &transfer.id).await?;
    assert_eq!(received.state, "received");
    assert_eq!(on_hand(&handle, "ACID", "TRANSIT").await?, Decimal::ZERO);
    assert_eq!(on_hand(&handle, "ACID", "LAB").await?, d("4"));
    Ok(())
}

/// Two people press send at the same moment, then receive at the same moment:
/// the goods leave the shelf once and arrive once, and the one who came second
/// is told the transfer has moved on.
// invariant 246
#[tokio::test]
async fn a_transfer_pressed_twice_at_once_moves_its_goods_once() -> Result<()> {
    let (_db, handle, keeper, manager) = ready().await?;
    let transfer = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    transfers::add_line(&keeper, line(&transfer.id, "ACID", "4")).await?;

    let (one, two) = tokio::join!(
        transfers::send(&keeper, &transfer.id),
        transfers::send(&manager, &transfer.id)
    );
    let refused: Vec<String> = [one, two]
        .into_iter()
        .filter_map(Result::err)
        .map(code_of)
        .collect();
    assert_eq!(refused, vec!["stock.transfer_cannot".to_string()]);
    assert_eq!(on_hand(&handle, "ACID", "STOCK").await?, d("6"));
    assert_eq!(on_hand(&handle, "ACID", "TRANSIT").await?, d("4"));

    let (one, two) = tokio::join!(
        transfers::receive(&keeper, &transfer.id),
        transfers::receive(&manager, &transfer.id)
    );
    let refused: Vec<String> = [one, two]
        .into_iter()
        .filter_map(Result::err)
        .map(code_of)
        .collect();
    assert_eq!(refused, vec!["stock.transfer_cannot".to_string()]);
    assert_eq!(on_hand(&handle, "ACID", "TRANSIT").await?, Decimal::ZERO);
    assert_eq!(on_hand(&handle, "ACID", "LAB").await?, d("4"));
    assert_eq!(
        transfers::transfer(&handle, &transfer.id).await?.state,
        "received"
    );
    Ok(())
}

/// Goods in transit are worth what they left as, not the average of the shelf
/// they arrive on (spec 079): while they wait, another receipt moves that
/// average, and the arrival is not revalued by it.
#[tokio::test]
async fn goods_in_transit_keep_the_cost_they_left_at() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "MOVED".into(),
            name: "Moved goods".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let priced = async |qty: &str, value: &str| -> Result<()> {
        actions::move_stock(
            &handle,
            &keeper.principal().user,
            "receipt",
            Moving {
                sku: "MOVED".into(),
                lot: None,
                from: "SUPPLIER".into(),
                to: "STOCK".into(),
                qty: d(qty),
                unit: None,
                value: Some(d(value)),
                reference: None,
            },
            &keeper.today().to_string(),
        )
        .await?;
        Ok(())
    };
    // Ten at 100.00: the shelf is worth 1000.00.
    priced("10", "1000").await?;
    let transfer = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    transfers::add_line(&keeper, line(&transfer.id, "MOVED", "5")).await?;
    transfers::send(&keeper, &transfer.id).await?;
    // Five left at 100.00 each: five worth 500.00 remain.
    let sent = actions::cost(&handle, "MOVED").await?;
    assert_eq!(sent.on_hand_qty, d("5"), "{sent:?}");
    assert_eq!(sent.on_hand_value, d("500"), "{sent:?}");
    // While they are away, ten more arrive for 2000.00: 15 kg worth 2500.00,
    // an average of 166.6667.
    priced("10", "2000").await?;
    // They come back with their own 500.00, not at the 166.6667 of the shelf
    // they land on: 20 kg are 5 × 100 + 10 × 200 + 5 × 100 = 3000.00, 150.00
    // each.
    transfers::receive(&keeper, &transfer.id).await?;
    let arrived = actions::cost(&handle, "MOVED").await?;
    assert_eq!(arrived.on_hand_qty, d("20"), "{arrived:?}");
    assert_eq!(arrived.on_hand_value, d("3000"), "{arrived:?}");
    assert_eq!(arrived.moving, Some(d("150")), "{arrived:?}");
    Ok(())
}

/// The module's actions behind the registry's door, as a client reaches them.
fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    Ok(registry)
}

/// The running rows of one product: what is held and what it is worth.
async fn running_cost(handle: &Handle, sku: &str) -> Result<Vec<serde_json::Value>> {
    handle
        .conn()
        .query(
            "SELECT <string> qty AS qty, <string> value AS value, <string> unvalued AS unvalued
             FROM stock_cost WHERE product.sku = $sku",
        )
        .bind(("sku", sku.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

async fn new_product(handle: &Handle, sku: &str) -> Result<()> {
    xlarge_module_products::actions::create(
        handle,
        xlarge_module_products::model::NewRecord {
            sku: sku.into(),
            name: sku.into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await
    .map(|_| ())
}

/// The money on a move carries its quantity's sign (ADR 0019): what comes in
/// is worth something or nothing, and what goes back takes its worth with it.
/// The other sign would leave goods on the shelf at a negative average, or
/// send them away and raise the worth of what stayed.
#[tokio::test]
async fn the_money_on_a_move_carries_its_quantitys_sign() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    new_product(&handle, "SIGNED").await?;
    let registry = registry()?;
    let call = async |action: &str, from: &str, to: &str, qty: &str, value: &str| {
        registry
            .call(
                &keeper,
                action,
                serde_json::json!({
                    "sku": "SIGNED", "from": from, "to": to, "qty": qty, "value": value,
                }),
            )
            .await
    };
    call("stock.receive", "SUPPLIER", "STOCK", "20", "200").await?;
    let before = running_cost(&handle, "SIGNED").await?;
    assert_eq!(before.len(), 1, "{before:?}");

    for (action, from, to, value) in [
        ("stock.receive", "SUPPLIER", "STOCK", "-100"),
        ("stock.transfer", "STOCK", "SUPPLIER", "500"),
    ] {
        let refused = call(action, from, to, "10", value)
            .await
            .expect_err("money against its quantity");
        assert_eq!(
            refused.code, "stock.value_against_the_quantity",
            "{action}: {refused:?}"
        );
        assert_eq!(refused.field.as_deref(), Some("value"), "{action}");
        assert_eq!(
            running_cost(&handle, "SIGNED").await?,
            before,
            "{action}: a refused move changed what the stock is worth"
        );
        assert_eq!(on_hand(&handle, "SIGNED", "STOCK").await?, d("20"));
    }

    // A return takes its worth back out, and goods may arrive for nothing.
    call("stock.transfer", "STOCK", "SUPPLIER", "10", "-100").await?;
    let returned = actions::cost(&handle, "SIGNED").await?;
    assert_eq!(returned.on_hand_qty, d("10"), "{returned:?}");
    assert_eq!(returned.on_hand_value, d("100"), "{returned:?}");
    call("stock.receive", "SUPPLIER", "STOCK", "10", "0").await?;
    let free = actions::cost(&handle, "SIGNED").await?;
    assert_eq!(free.on_hand_qty, d("20"), "{free:?}");
    assert_eq!(free.on_hand_value, d("100"), "{free:?}");
    assert_eq!(free.unvalued, Decimal::ZERO, "{free:?}");
    Ok(())
}

/// A workspace whose stock already stands at a negative average still
/// receives what it has in transit: the cost the goods left at has the wrong
/// sign for goods arriving, so they come in at the average of the shelf they
/// reach, and the transfer is not stuck.
#[tokio::test]
async fn goods_that_left_at_a_negative_average_still_arrive() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    new_product(&handle, "BELOW").await?;
    let registry = registry()?;
    let call =
        async |action: &str, body: serde_json::Value| registry.call(&keeper, action, body).await;
    let moved = |from: &str, to: &str, qty: &str, value: &str| {
        serde_json::json!({
            "sku": "BELOW", "from": from, "to": to, "qty": qty, "value": value,
        })
    };
    // Ten for 100.00, and one of them returned for 550.00: nine at -50.00.
    call("stock.receive", moved("SUPPLIER", "STOCK", "10", "100")).await?;
    call("stock.transfer", moved("STOCK", "SUPPLIER", "1", "-550")).await?;
    let below = actions::cost(&handle, "BELOW").await?;
    assert_eq!(below.moving, Some(d("-50")), "{below:?}");

    let transfer = call(
        "stock.new_transfer",
        serde_json::json!({ "from": "STOCK", "to": "LAB" }),
    )
    .await?;
    let id = transfer["id"].as_str().expect("a transfer").to_string();
    call(
        "stock.transfer_line",
        serde_json::json!({ "id": id, "sku": "BELOW", "qty": "4" }),
    )
    .await?;
    call("stock.send_transfer", serde_json::json!({ "id": id })).await?;
    // Five at -50.00 stay, and five more for 1250.00 make ten at 100.00.
    call("stock.receive", moved("SUPPLIER", "STOCK", "5", "1250")).await?;
    let waiting = actions::cost(&handle, "BELOW").await?;
    assert_eq!(waiting.moving, Some(d("100")), "{waiting:?}");

    let received = call("stock.receive_transfer", serde_json::json!({ "id": id })).await?;
    assert_eq!(received["state"], "received", "{received}");
    assert_eq!(on_hand(&handle, "BELOW", "LAB").await?, d("4"));
    let arrived = actions::cost(&handle, "BELOW").await?;
    assert_eq!(arrived.on_hand_qty, d("14"), "{arrived:?}");
    assert_eq!(arrived.on_hand_value, d("1400"), "{arrived:?}");
    Ok(())
}

/// A line is never sent for more than its shelf has, and the refusal leaves
/// the transfer a draft with nothing moved.
// invariant 252
#[tokio::test]
async fn a_transfer_never_sends_more_than_its_shelf_has() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    let transfer = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    transfers::add_line(&keeper, line(&transfer.id, "ACID", "20")).await?;
    let refused = transfers::send(&keeper, &transfer.id)
        .await
        .expect_err("twenty sent from ten");
    assert_eq!(code_of(refused), "stock.would_go_negative");
    assert_eq!(
        transfers::transfer(&handle, &transfer.id).await?.state,
        "draft"
    );
    assert_eq!(on_hand(&handle, "ACID", "STOCK").await?, d("10"));
    Ok(())
}

/// Nothing but a transfer that is on its way moves stock into or out of in
/// transit, and a transfer stays between two different shelves.
#[tokio::test]
async fn only_a_transfer_moves_stock_through_transit() -> Result<()> {
    let (_db, _handle, keeper, _) = ready().await?;
    let refused = moving(&keeper, "transfer", "ACID", "STOCK", "TRANSIT", "1")
        .await
        .expect_err("an ordinary transfer reached in transit");
    assert_eq!(code_of(refused), "stock.transit_moves_only_by_a_transfer");

    let draft = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    let refused = actions::move_stock(
        keeper.handle(),
        &keeper.principal().user,
        "transit",
        Moving {
            sku: "ACID".into(),
            lot: None,
            from: "STOCK".into(),
            to: "TRANSIT".into(),
            qty: d("1"),
            unit: None,
            value: None,
            reference: Some(draft.code.clone()),
        },
        &keeper.today().to_string(),
    )
    .await
    .expect_err("a draft's number carried stock into transit");
    assert_eq!(code_of(refused), "stock.transit_needs_a_transfer");

    let refused = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "SUPPLIER".into(),
            note: None,
        },
    )
    .await
    .expect_err("a transfer to a supplier");
    assert_eq!(code_of(refused), "stock.transfer_between_shelves");
    Ok(())
}

/// What a receipt says it cost is what it costs on the shelf: purchase hands
/// the value net of VAT, and nothing is added to it here, VAT least of all
/// (spec 019). Ten kilograms received for a hundred cost ten a kilogram.
// invariant 220
#[tokio::test]
async fn a_receipt_s_value_is_its_cost_and_nothing_is_added_to_it() -> Result<()> {
    let (_db, handle, keeper, _) = ready().await?;
    xlarge_module_stock::published::receive(
        &handle,
        &keeper.principal().user,
        xlarge_module_stock::published::Receiving {
            sku: "BASE".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "LAB".into(),
            qty: d("10"),
            unit: None,
            value: d("100"),
            reference: "SAS-2026-0001".into(),
            rate: None,
            variant: None,
        },
        &keeper.today().to_string(),
    )
    .await?;
    let cost = actions::cost(&handle, "BASE").await?;
    // BASE arrived ten at nought value in the fixture and ten at a hundred
    // here: the average is over what was paid for, the hundred alone.
    assert_eq!(cost.received_value, d("100"));
    Ok(())
}

// ───────────────────────── a variant on its own line ─────────────────────────

/// A product, SHIRT, with a size M beside its own default. Answers M's id.
async fn a_shirt_with_a_size(handle: &Handle) -> Result<String> {
    use xlarge_module_products::model::{NewAttribute, NewVariant, ProductAttributes};
    use xlarge_module_products::variants as product_variants;
    let shirt = xlarge_module_products::actions::create(
        handle,
        xlarge_module_products::model::NewRecord {
            sku: "SHIRT".into(),
            name: "Shirt".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let size = product_variants::add_attribute(
        handle,
        NewAttribute {
            name: "Size".into(),
            values: vec!["M".into()],
            sequence: None,
        },
    )
    .await?;
    let row = xlarge_module_products::actions::get(handle, &shirt.id).await?;
    product_variants::set_on_product(
        handle,
        ProductAttributes {
            id: shirt.id.clone(),
            version: row.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let medium = product_variants::add_variant(
        handle,
        NewVariant {
            product: shirt.id.clone(),
            code: Some("SHIRT-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: None,
            cost: None,
        },
    )
    .await?;
    Ok(medium.id)
}

/// Runs one of the module's actions the way a client calls it.
async fn act(ctx: &Ctx, name: &str, body: serde_json::Value) -> Result<serde_json::Value> {
    let action = actions::definitions()
        .into_iter()
        .chain(counts::definitions())
        .find(|action| action.name == name)
        .expect("an action of the module");
    (action.handler)(ctx.clone(), body).await
}

/// Receives SHIRT onto STOCK: its own default when no variant is named.
async fn receive_shirt(ctx: &Ctx, qty: &str, variant: Option<&str>) -> Result<()> {
    let mut body = serde_json::json!({
        "sku": "SHIRT", "from": "SUPPLIER", "to": "STOCK", "qty": qty,
    });
    if let Some(variant) = variant {
        body["variant"] = serde_json::json!(variant);
    }
    act(ctx, "stock.receive", body).await.map(|_| ())
}

/// Counts SHIRT on STOCK: its own default when no variant is named.
async fn count_shirt(
    ctx: &Ctx,
    count: &str,
    variant: Option<&str>,
    counted: &str,
) -> Result<serde_json::Value> {
    let mut body = serde_json::json!({
        "id": count, "sku": "SHIRT", "place": "STOCK", "counted": counted,
    });
    if let Some(variant) = variant {
        body["variant"] = serde_json::json!(variant);
    }
    act(ctx, "stock.count_line", body).await
}

/// The stocktake's SHIRT lines, as a client reads them.
async fn shirt_lines(ctx: &Ctx, count: &str) -> Result<Vec<serde_json::Value>> {
    let read = act(ctx, "stock.count", serde_json::json!({ "id": count })).await?;
    Ok(read["lines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|line| line["sku"] == "SHIRT")
        .collect())
}

fn number(value: &serde_json::Value) -> Decimal {
    match value {
        serde_json::Value::String(text) => d(text),
        other => d(&other.to_string()),
    }
}

/// What STOCK holds of SHIRT: of one variant, or of its own default.
async fn shirt_on_stock(handle: &Handle, variant: Option<&str>) -> Result<Decimal> {
    let rows: Vec<Decimal> = handle
        .conn()
        .query(
            "LET $variant = IF ($v ?? NONE) = NONE THEN NONE
                            ELSE type::record('product_variant', $v) END;
             SELECT VALUE qty FROM stock_on_hand
             WHERE product.sku = 'SHIRT' AND location.code = 'STOCK' AND variant = $variant",
        )
        .bind(("v", variant.map(str::to_string)))
        .await
        .map_err(AppError::from)?
        .take(1)
        .map_err(AppError::from)?;
    Ok(rows.into_iter().sum())
}

/// The manager says yes to every step still waiting.
async fn approve_everything(handle: &Handle, manager: &Ctx) -> Result<usize> {
    let steps: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM approval_step WHERE decision = NONE")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    for step in &steps {
        let outcome = approval::decide(
            manager,
            &xlarge_module_stock::approvals::definitions(),
            step,
            "approved",
        )
        .await?;
        assert_eq!(outcome, Outcome::Approved);
    }
    Ok(steps.len())
}

/// Only a size is on the shelf: the stocktake's line names it, the count is
/// against its books, and the approved surplus lands on that size and not on
/// the product's own default.
#[tokio::test]
async fn a_count_of_a_size_adjusts_that_size() -> Result<()> {
    let (_db, handle, keeper, manager) = ready().await?;
    let medium = a_shirt_with_a_size(&handle).await?;
    receive_shirt(&keeper, "3", Some(&medium)).await?;
    shelf_rule(&handle, "STOCK", "empty").await?;

    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    let lines = shirt_lines(&keeper, &count.id).await?;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["variant"].as_str(), Some(medium.as_str()));
    assert_eq!(number(&lines[0]["expected"]), d("3"));

    let counted = count_shirt(&keeper, &count.id, Some(&medium), "5").await?;
    assert_eq!(counted["variant"].as_str(), Some(medium.as_str()));
    assert_eq!(number(&counted["book"]), d("3"));
    assert_eq!(number(&counted["difference"]), d("2"));
    assert_eq!(shirt_lines(&keeper, &count.id).await?.len(), 1);

    counts::close_count(&keeper, &count.id).await?;
    assert_eq!(approve_everything(&handle, &manager).await?, 1);
    assert_eq!(shirt_on_stock(&handle, Some(&medium)).await?, d("5"));
    assert_eq!(
        shirt_on_stock(&handle, None).await?,
        Decimal::ZERO,
        "the surplus landed on the default"
    );
    Ok(())
}

/// The default and a size on one shelf are two lines, each naming its
/// variant. Each counted at its own books raises nothing; a shortage of the
/// size takes from the size and leaves the default alone.
#[tokio::test]
async fn each_variant_is_counted_on_its_own_line() -> Result<()> {
    let (_db, handle, keeper, manager) = ready().await?;
    let medium = a_shirt_with_a_size(&handle).await?;
    receive_shirt(&keeper, "7", None).await?;
    receive_shirt(&keeper, "3", Some(&medium)).await?;

    let first = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    let lines = shirt_lines(&keeper, &first.id).await?;
    let mut named: Vec<(Option<String>, Decimal)> = lines
        .iter()
        .map(|line| {
            (
                line["variant"].as_str().map(str::to_string),
                number(&line["expected"]),
            )
        })
        .collect();
    named.sort();
    assert_eq!(named, vec![(None, d("7")), (Some(medium.clone()), d("3"))]);

    count_shirt(&keeper, &first.id, None, "7").await?;
    count_shirt(&keeper, &first.id, Some(&medium), "3").await?;
    let lines = shirt_lines(&keeper, &first.id).await?;
    assert_eq!(lines.len(), 2, "a count wrote a third line: {lines:?}");
    assert!(
        lines
            .iter()
            .all(|line| number(&line["difference"]).is_zero()),
        "{lines:?}"
    );
    counts::close_count(&keeper, &first.id).await?;
    assert!(
        asked(&handle).await?.is_empty(),
        "a count at its books asked"
    );

    let second = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    let short = count_shirt(&keeper, &second.id, Some(&medium), "2").await?;
    assert_eq!(number(&short["difference"]), d("-1"));
    counts::close_count(&keeper, &second.id).await?;
    assert_eq!(approve_everything(&handle, &manager).await?, 1);
    assert_eq!(shirt_on_stock(&handle, Some(&medium)).await?, d("2"));
    assert_eq!(shirt_on_stock(&handle, None).await?, d("7"));
    Ok(())
}

async fn two_pages(ctx: &Ctx, action: &str, mut input: serde_json::Value) -> Result<Vec<String>> {
    let read = actions::definitions()
        .into_iter()
        .find(|a| a.name == action)
        .expect("registered action");
    input["limit"] = serde_json::json!(4);
    let mut codes = Vec::new();
    for _ in 0..2 {
        let page = (read.handler)(ctx.clone(), input.clone()).await?;
        for item in page["rows"].as_array().expect("array of choices") {
            codes.push(item["code"].as_str().expect("text value").to_owned());
        }
        input["cursor"] = page["nextCursor"].clone();
        if input["cursor"].is_null() {
            break;
        }
    }
    assert!(input["cursor"].is_null());
    Ok(codes)
}

#[tokio::test]
async fn count_picker_includes_empty_descendants_only_under_this_shelf() -> Result<()> {
    let (_, handle, keeper, _) = ready().await?;
    for n in 0..6 {
        let parent = match n {
            0 => "LAB",
            1 => "STOCK-A",
            _ => "BIN1",
        };
        actions::add_location(
            &handle,
            NewLocation {
                code: format!("BIN{n}"),
                name: format!("Bin {n}"),
                kind: "internal".into(),
                issues_to_work: false,
                parent: Some(parent.into()),
            },
        )
        .await?;
    }
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK-A".into(),
        },
    )
    .await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/count.toml"))
        .expect("valid screen");
    let picker = screen
        .pickers()
        .into_iter()
        .find(|p| p.id == "place")
        .expect("matching component");
    let read = screen
        .reads
        .iter()
        .find(|r| r.key() == picker.key)
        .expect("shelves of count");
    let key = read.about.as_ref().expect("scope field");
    assert_eq!(
        two_pages(
            &keeper,
            &read.action,
            serde_json::json!({(key):count.id,"query":"bin"})
        )
        .await?,
        ["BIN1", "BIN2", "BIN3", "BIN4", "BIN5"]
    );
    assert_eq!(
        two_pages(&keeper, &read.action, serde_json::json!({(key):count.id})).await?,
        ["BIN1", "BIN2", "BIN3", "BIN4", "BIN5", "STOCK-A"]
    );
    assert_eq!(
        two_pages(&keeper, &read.action, serde_json::json!({"query":"bin"}))
            .await?
            .len(),
        6
    );
    Ok(())
}

#[tokio::test]
async fn route_picker_searches_warehouse_names_and_submits_codes() -> Result<()> {
    use xlarge_module_stock::warehouses;
    let (_, handle, keeper, _) = ready().await?;
    for n in 0..5 {
        warehouses::add_warehouse(
            &handle,
            serde_json::from_value(
                serde_json::json!({"code":format!("Y{n}"),"name":format!("Depot {n}")}),
            )
            .expect("valid input"),
        )
        .await?;
    }
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/routes.toml"))
        .expect("valid screen");
    let field = &screen
        .components
        .iter()
        .find(|c| c.id == "warehouse")
        .expect("matching component")
        .properties;
    assert_eq!(field["input"].as_str(), Some("record"));
    assert_eq!(field["show"].as_str(), Some("name"));
    assert_eq!(field["value"].as_str(), Some("code"));
    assert!(!field.contains_key("default"));
    let action = field["from"].as_str().expect("text value");
    assert_eq!(
        two_pages(&keeper, action, serde_json::json!({"query":"depot"})).await?,
        ["Y0", "Y1", "Y2", "Y3", "Y4"]
    );
    assert_eq!(
        two_pages(&keeper, action, serde_json::json!({"query":"y3"})).await?,
        ["Y3"]
    );
    Ok(())
}

#[tokio::test]
async fn a_transfer_checks_the_shelf_before_departure() -> Result<()> {
    use xlarge_module_stock::putaway::{self, NewStorageCategory};
    let (_db, h, keeper, _) = ready().await?;
    let cat = putaway::add_storage_category(
        &h,
        NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(&h, "LAB", &cat.id).await?;
    let transfer = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    for sku in ["ACID", "BASE"] {
        transfers::add_line(&keeper, line(&transfer.id, sku, "1")).await?;
    }
    putaway::set_allow_new(&h, &cat.id, "same").await?;
    assert_eq!(
        transfers::send(&keeper, &transfer.id)
            .await
            .unwrap_err()
            .code,
        "stock.shelf_same_product"
    );
    putaway::set_allow_new(&h, &cat.id, "empty").await?;
    moving(&keeper, "transfer", "ACID", "STOCK", "LAB", "1").await?;
    assert_eq!(
        transfers::send(&keeper, &transfer.id)
            .await
            .unwrap_err()
            .code,
        "stock.shelf_not_empty"
    );
    assert_eq!(on_hand(&h, "BASE", "TRANSIT").await?, Decimal::ZERO);
    moving(&keeper, "transfer", "ACID", "LAB", "STOCK", "1").await?;
    transfers::send(&keeper, &transfer.id).await?;
    putaway::set_allow_new(&h, &cat.id, "mixed").await?;
    moving(&keeper, "transfer", "ACID", "STOCK", "LAB", "1").await?;
    putaway::set_allow_new(&h, &cat.id, "empty").await?;
    transfers::receive(&keeper, &transfer.id).await?;
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, d("1"));
    Ok(())
}

async fn to_lab(keeper: &Ctx, sku: &str) -> Result<String> {
    let transfer = transfers::new_transfer(
        keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    transfers::add_line(keeper, line(&transfer.id, sku, "1")).await?;
    Ok(transfer.id)
}

#[tokio::test]
async fn sent_goods_count_before_the_next_departure() -> Result<()> {
    use xlarge_module_stock::putaway::{self, NewStorageCategory};
    let (_db, h, keeper, _) = ready().await?;
    let cat = putaway::add_storage_category(
        &h,
        NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(&h, "LAB", &cat.id).await?;
    let first = to_lab(&keeper, "ACID").await?;
    let second = to_lab(&keeper, "BASE").await?;
    let third = to_lab(&keeper, "ACID").await?;
    putaway::set_allow_new(&h, &cat.id, "empty").await?;
    transfers::send(&keeper, &first).await?;
    let code = "stock.shelf_in_transit";
    for rule in ["empty", "same"] {
        putaway::set_allow_new(&h, &cat.id, rule).await?;
        let error = transfers::send(&keeper, &second).await.unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.field.as_deref(), Some("to"));
        // turkish-on-purpose: Check the exact advice in all three languages.
        for (language, advice) in [
            (
                "en",
                "A transfer is on its way to this shelf. Choose another shelf.",
            ),
            ("tr", "Bu rafa ürün geliyor. Başka bir raf seçin."),
            (
                "de",
                "Eine Umlagerung zu diesem Regal ist unterwegs. Wählen Sie ein anderes Regal.",
            ),
        ] {
            assert_eq!(
                xlarge_platform::i18n::say_from(
                    xlarge_module_stock::dictionary,
                    language,
                    &error.code,
                    &[]
                ),
                advice
            );
        }
        assert!(error.params.is_empty());
        assert!(transfers::transfer(&h, &second).await?.draft);
        assert_eq!(
            moving(&keeper, "transfer", "BASE", "STOCK", "LAB", "1")
                .await
                .unwrap_err()
                .code,
            code
        );
    }
    transfers::send(&keeper, &third).await?;
    putaway::set_allow_new(&h, &cat.id, "empty").await?;
    transfers::receive(&keeper, &third).await?;
    transfers::receive(&keeper, &first).await?;
    assert_eq!(on_hand(&h, "ACID", "LAB").await?, d("2"));
    Ok(())
}

#[tokio::test]
async fn arrivals_leave_the_shelf_edit_version_alone() -> Result<()> {
    use xlarge_module_stock::putaway::{self, NewStorageCategory};
    let (_db, h, keeper, _) = ready().await?;
    let cat = putaway::add_storage_category(
        &h,
        NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(&h, "LAB", &cat.id).await?;
    putaway::set_allow_new(&h, &cat.id, "same").await?;
    let ids: Vec<String> = h
        .conn()
        .query("SELECT VALUE record::id(id) FROM stock_location WHERE code='LAB'")
        .await?
        .take(0)?;
    let before = actions::location(&h, &ids[0]).await?;
    moving(&keeper, "transfer", "ACID", "STOCK", "LAB", "1").await?;
    let edited = actions::update_location(
        &h,
        xlarge_module_stock::model::LocationChange {
            id: before.id,
            version: before.version,
            name: Some("New shelf".into()),
            parent: None,
        },
    )
    .await?;
    assert_eq!(edited.version, before.version + 1);
    Ok(())
}

#[tokio::test]
async fn two_dispatches_compete_for_one_empty_shelf() -> Result<()> {
    use xlarge_module_stock::putaway::{self, NewStorageCategory};
    let (_db, h, keeper, _) = ready().await?;
    let cat = putaway::add_storage_category(
        &h,
        NewStorageCategory {
            name: "Strict".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(&h, "LAB", &cat.id).await?;
    putaway::set_allow_new(&h, &cat.id, "empty").await?;
    let acid = to_lab(&keeper, "ACID").await?;
    let base = to_lab(&keeper, "BASE").await?;
    let (a, b) = tokio::join!(
        transfers::send(&keeper, &acid),
        transfers::send(&keeper, &base)
    );
    assert_ne!(a.is_ok(), b.is_ok(), "{a:?} {b:?}");
    assert_eq!(a.err().or(b.err()).unwrap().code, "stock.shelf_in_transit");
    Ok(())
}

#[tokio::test]
async fn rule_changes_share_the_departure_guard() -> Result<()> {
    use xlarge_module_stock::putaway::{self, NewStorageCategory};
    // The simulated retry on 31 December must follow the opening receipt.
    let (db, h, keeper, _) = december().await?;
    let cat = putaway::add_storage_category(
        &h,
        NewStorageCategory {
            name: "One kind".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(&h, "LAB", &cat.id).await?;
    let first = to_lab(&keeper, "ACID").await?;
    let second = to_lab(&keeper, "BASE").await?;
    let third = to_lab(&keeper, "ACID").await?;
    let guard = "SELECT VALUE at FROM stock_shelf_guard
        WHERE id = type::record('stock_shelf_guard',
            record::id((SELECT VALUE id FROM stock_location WHERE code='LAB')[0]))";
    let marked = || async {
        let times: Vec<chrono::DateTime<chrono::Utc>> = h.conn().query(guard).await?.take(0)?;
        Ok::<_, AppError>(times.into_iter().next())
    };
    let assigned = marked().await?;
    assert!(assigned.is_some());
    transfers::send(&keeper, &first).await?;
    let sent = marked().await?;
    assert_ne!(assigned, sent, "even a mixed shelf can become restricted");
    // Dispatch also wrote one category slot. The rule must overwrite
    // that exact slot, whichever one dispatch picked.
    let category_marks = || async {
        let marks: Vec<chrono::DateTime<chrono::Utc>> = h
            .conn()
            .query(
                "SELECT VALUE at FROM stock_shelf_guard
                WHERE record::id(id)[0] = type::record('stock_storage_category', $category)",
            )
            .bind(("category", cat.id.clone()))
            .await?
            .take(0)?;
        Ok::<_, AppError>(marks)
    };
    let sent_marks = category_marks().await?;
    assert_eq!(sent_marks.len(), 1);
    let retry = xlarge_platform::clock::Clock::fixed("2026-12-31T09:00:00Z").expect("retry time");
    xlarge_platform::db::conflict_once(
        &db,
        "SET allow_new",
        retry.clone(),
        putaway::set_allow_new(&h, &cat.id, "same"),
    )
    .await?;
    assert_eq!(h.now(), retry.now());
    let changed = category_marks().await?;
    assert_eq!(changed.len(), 128);
    assert!(
        !changed.contains(&sent_marks[0]),
        "the rule and departure touch the same guard"
    );
    let fourth = to_lab(&keeper, "ACID").await?;
    let (wrong, right, also_right) = tokio::join!(
        transfers::send(&keeper, &second),
        transfers::send(&keeper, &third),
        transfers::send(&keeper, &fourth)
    );
    assert_eq!(wrong.unwrap_err().code, "stock.shelf_in_transit");
    assert!(right?.sent);
    assert!(also_right?.sent);
    assert_eq!(on_hand(&h, "ACID", "TRANSIT").await?, d("3"));
    Ok(())
}

#[tokio::test]
async fn putaway_skips_occupied_and_awaited_shelves() -> Result<()> {
    use xlarge_module_stock::{
        putaway::{self, NewPutaway, NewStorageCategory},
        routes,
    };
    let (_db, h, keeper, _) = ready().await?;
    let cat = putaway::add_storage_category(
        &h,
        NewStorageCategory {
            name: "One kind".into(),
            max_qty: None,
        },
    )
    .await?;
    h.guarded(
        "UPDATE stock_location SET
             parent=(SELECT VALUE id FROM stock_location WHERE code='STOCK')[0],
             version+=1 WHERE code='LAB'",
    )
    .run()
    .await?;
    actions::add_location(
        &h,
        NewLocation {
            code: "FREE".into(),
            name: "Free".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: Some("STOCK".into()),
        },
    )
    .await?;
    for (sequence, location) in [(1, "LAB"), (2, "STOCK-A"), (3, "FREE")] {
        putaway::set_storage(&h, location, &cat.id).await?;
        putaway::add_putaway_rule(
            &h,
            NewPutaway {
                product: Some("BASE".into()),
                category: None,
                location: location.into(),
                sequence: Some(sequence),
            },
        )
        .await?;
    }
    let sent = to_lab(&keeper, "ACID").await?;
    transfers::send(&keeper, &sent).await?;
    let by = &keeper.principal().user;
    putaway::set_allow_new(&h, &cat.id, "same").await?;
    let picking =
        routes::open_picking(&h, "IN", "receive", "SUPPLIER", "STOCK", "BASE", d("2")).await?;
    routes::validate(&h, by, "2026-10-02", &picking.id, d("2"), None).await?;
    assert_eq!(on_hand(&h, "BASE", "FREE").await?, d("2"));
    putaway::set_allow_new(&h, &cat.id, "empty").await?;
    routes::receive_in(&h, by, "BASE", d("1"), "2026-10-02").await?;
    assert_eq!(on_hand(&h, "BASE", "STOCK").await?, d("11"));
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn a_pending_move_must_still_fit_at_approval() -> Result<()> {
    use xlarge_module_stock::putaway::{self, NewStorageCategory};
    let (_db, h, keeper, manager) = ready().await?;
    let cat = putaway::add_storage_category(
        &h,
        NewStorageCategory {
            name: "New rule".into(),
            max_qty: None,
        },
    )
    .await?;
    actions::ask_to_adjust(&keeper, arrival("BASE", "STOCK")).await?;
    putaway::set_storage(&h, "LAB", &cat.id).await?;
    moving(&keeper, "receipt", "ACID", "SUPPLIER", "LAB", "1").await?;
    for (rule, code) in [
        ("same", "stock.shelf_same_product"),
        ("empty", "stock.shelf_not_empty"),
    ] {
        putaway::set_allow_new(&h, &cat.id, rule).await?;
        assert_eq!(
            approve_everything(&h, &manager).await.unwrap_err().code,
            code
        );
        assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ZERO);
    }
    putaway::set_allow_new(&h, &cat.id, "mixed").await?;
    assert_eq!(approve_everything(&h, &manager).await?, 1);
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ONE);
    Ok(())
}

async fn shelf_rule(h: &Handle, place: &str, rule: &str) -> Result<String> {
    use xlarge_module_stock::putaway::{self, NewStorageCategory};
    let cat = putaway::add_storage_category(
        h,
        NewStorageCategory {
            name: place.into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::set_storage(h, place, &cat.id).await?;
    putaway::set_allow_new(h, &cat.id, rule).await?;
    Ok(cat.id)
}

fn arrival(sku: &str, from: &str) -> Moving {
    Moving {
        sku: sku.into(),
        from: from.into(),
        to: "LAB".into(),
        lot: None,
        qty: Decimal::ONE,
        unit: None,
        value: None,
        reference: None,
    }
}

#[tokio::test]
async fn a_pending_count_records_what_is_there_even_after_a_rule_change() -> Result<()> {
    let (_db, h, keeper, manager) = ready().await?;
    actions::ask_to_adjust(&keeper, arrival("BASE", "COUNT")).await?;
    moving(&keeper, "receipt", "ACID", "SUPPLIER", "LAB", "1").await?;
    let category = shelf_rule(&h, "LAB", "same").await?;
    // Only the count can have written these two keys.
    h.conn().query("DELETE stock_shelf_guard").await?.check()?;
    assert_eq!(approve_everything(&h, &manager).await?, 1);
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ONE);
    let mut keys: Vec<String> = h
        .conn()
        .query(
            "LET $lab = (SELECT VALUE id FROM stock_location
                WHERE code = 'LAB' AND (warehouse.company ?? company:the) = company:the)[0];
             SELECT VALUE IF record::id(id) = record::id($lab) THEN 'shelf'
                ELSE IF record::id(id)[0] = type::record('stock_storage_category', $category)
                THEN 'category' ELSE 'other' END FROM stock_shelf_guard",
        )
        .bind(("category", category))
        .await?
        .take(1)?;
    keys.sort();
    assert_eq!(keys, ["category", "shelf"]);
    // Without the counted BASE, another ACID would fit.
    assert_eq!(
        moving(&keeper, "receipt", "ACID", "SUPPLIER", "LAB", "1")
            .await
            .unwrap_err()
            .code,
        "stock.shelf_same_product"
    );
    Ok(())
}

#[tokio::test]
async fn a_surplus_on_an_empty_only_shelf_and_on_a_previously_mixed_shelf() -> Result<()> {
    let (_db, h, keeper, manager) = ready().await?;
    moving(&keeper, "receipt", "ACID", "SUPPLIER", "LAB", "10").await?;
    for (place, rule) in [("LAB", "empty"), ("STOCK", "same")] {
        shelf_rule(&h, place, rule).await?;
        let count = counts::open_count(
            &keeper,
            counts::Opening {
                place: place.into(),
            },
        )
        .await?;
        counts::count_line(&keeper, counting(&count.id, "ACID", place, "12")).await?;
        counts::close_count(&keeper, &count.id).await?;
        assert_eq!(approve_everything(&h, &manager).await?, 1);
        assert_eq!(on_hand(&h, "ACID", place).await?, d("12"));
    }
    Ok(())
}

#[tokio::test]
async fn a_second_batch_found_on_an_empty_only_shelf_is_counted() -> Result<()> {
    use xlarge_module_stock::model::{KeepingInBatches, NewLot};
    let (_db, h, keeper, manager) = ready().await?;
    new_product(&h, "SALT").await?;
    actions::keep_in_batches(
        &h,
        KeepingInBatches {
            sku: "SALT".into(),
            batches: true,
        },
    )
    .await?;
    shelf_rule(&h, "LAB", "empty").await?;
    for code in ["ONE", "TWO"] {
        actions::find_or_create_lot(
            &h,
            NewLot {
                sku: "SALT".into(),
                code: code.into(),
                produced_on: None,
                expires_on: None,
            },
        )
        .await?;
        let mut found = arrival("SALT", "COUNT");
        found.lot = Some(code.into());
        actions::ask_to_adjust(&keeper, found).await?;
        assert_eq!(approve_everything(&h, &manager).await?, 1);
    }
    assert_eq!(on_hand(&h, "SALT", "LAB").await?, d("2"));
    Ok(())
}

#[tokio::test]
async fn a_supplier_adjustment_cannot_use_the_count_exception() -> Result<()> {
    let (_db, h, keeper, manager) = ready().await?;
    actions::ask_to_adjust(&keeper, arrival("BASE", "SUPPLIER")).await?;
    moving(&keeper, "receipt", "ACID", "SUPPLIER", "LAB", "1").await?;
    shelf_rule(&h, "LAB", "same").await?;
    assert_eq!(
        approve_everything(&h, &manager).await.unwrap_err().code,
        "stock.shelf_same_product"
    );
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn a_supplier_issue_must_fit_even_after_a_count() -> Result<()> {
    let (_db, h, keeper, manager) = ready().await?;
    h.conn()
        .query("CREATE approval_policy SET subject='stock.issuing', steps=['manager']")
        .await?
        .check()?;
    shelf_rule(&h, "LAB", "same").await?;
    actions::ask_to_adjust(&keeper, arrival("ACID", "COUNT")).await?;
    assert_eq!(approve_everything(&h, &manager).await?, 1);
    actions::issue(&keeper, arrival("BASE", "SUPPLIER")).await?;
    assert_eq!(
        approve_everything(&h, &manager).await.unwrap_err().code,
        "stock.shelf_same_product"
    );
    assert_eq!(on_hand(&h, "ACID", "LAB").await?, Decimal::ONE);
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn an_issue_approval_explains_the_fixed_shelf_rule() -> Result<()> {
    let (_db, h, keeper, manager) = ready().await?;
    h.conn()
        .query("CREATE approval_policy SET subject='stock.issuing', steps=['manager']")
        .await?
        .check()?;
    actions::issue(&keeper, arrival("BASE", "STOCK")).await?;
    let transfer = to_lab(&keeper, "ACID").await?;
    transfers::send(&keeper, &transfer).await?;
    let cat = shelf_rule(&h, "LAB", "empty").await?;
    // turkish-on-purpose: Check the advice for someone who cannot choose a different shelf.
    for (rule, messages) in [
        (
            "empty",
            [
                "A transfer is on its way to this shelf. The shelf must be empty to accept goods.",
                "Bu rafa ürün geliyor. Yeni ürün koymak için rafın boş olması gerekiyor.",
                "Eine Umlagerung zu diesem Regal ist unterwegs. Das Regal muss vor der Einlagerung leer sein.",
            ],
        ),
        (
            "same",
            [
                "A different product is on its way to this shelf. The shelf can hold only one product.",
                "Bu rafa başka bir ürün geliyor. Bu rafta tek çeşit ürün tutulabilir.",
                "Ein anderes Produkt ist unterwegs zu diesem Regal. Hier darf nur eine Produktart lagern.",
            ],
        ),
    ] {
        xlarge_module_stock::putaway::set_allow_new(&h, &cat, rule).await?;
        let error = approve_everything(&h, &manager).await.unwrap_err();
        for (language, expected) in ["en", "tr", "de"].into_iter().zip(messages) {
            assert_eq!(
                xlarge_platform::i18n::say_from(
                    xlarge_module_stock::dictionary,
                    language,
                    &error.code,
                    &[]
                ),
                expected
            );
        }
        assert_eq!(on_hand(&h, "BASE", "STOCK").await?, d("10"));
        assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ZERO);
    }
    xlarge_module_stock::putaway::set_allow_new(&h, &cat, "mixed").await?;
    assert_eq!(approve_everything(&h, &manager).await?, 1);
    Ok(())
}

#[tokio::test]
async fn receiving_a_transfer_uses_one_slot_for_all_lines() -> Result<()> {
    let (_db, h, keeper, _) = ready().await?;
    shelf_rule(&h, "LAB", "mixed").await?;
    let transfer = to_lab(&keeper, "ACID").await?;
    for _ in 0..5 {
        transfers::add_line(&keeper, line(&transfer, "BASE", "1")).await?;
    }
    transfers::send(&keeper, &transfer).await?;
    h.conn().query("DELETE stock_shelf_guard").await?.check()?;
    transfers::receive(&keeper, &transfer).await?;
    let slots: Vec<i64> = h
        .conn()
        .query("SELECT VALUE record::id(id)[1] FROM stock_shelf_guard")
        .await?
        .take(0)?;
    assert_eq!(slots.len(), 2, "one shelf and its category: {slots:?}");
    assert_eq!(slots[0], slots[1]);
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, d("5"));
    Ok(())
}

#[tokio::test]
async fn upgrading_with_a_pending_count_keeps_the_guard_keys() -> Result<()> {
    let (_db, h, keeper, manager) = ready().await?;
    let transfer = to_lab(&keeper, "ACID").await?;
    transfers::send(&keeper, &transfer).await?;
    shelf_rule(&h, "LAB", "empty").await?;
    actions::ask_to_adjust(&keeper, arrival("BASE", "COUNT")).await?;
    let marks = || async {
        let times: Vec<chrono::DateTime<chrono::Utc>> = h
            .conn()
            .query("SELECT VALUE at FROM stock_shelf_guard ORDER BY id")
            .await?
            .take(0)?;
        Ok::<_, AppError>(times)
    };
    let before = marks().await?;
    h.conn()
        .query(
            "REMOVE FIELD IF EXISTS guard_slot ON stock_move;
             UPDATE _schema_version:stock SET version=61, fingerprint=NONE",
        )
        .await?
        .check()?;
    assert!(xlarge_module_stock::migrate(&h).await?);
    assert!(!xlarge_module_stock::migrate(&h).await?);
    assert_eq!(marks().await?, before);
    assert_eq!(approve_everything(&h, &manager).await?, 1);
    transfers::receive(&keeper, &transfer).await?;
    assert_eq!(on_hand(&h, "ACID", "LAB").await?, Decimal::ONE);
    assert_eq!(on_hand(&h, "BASE", "LAB").await?, Decimal::ONE);
    Ok(())
}

#[tokio::test]
async fn goods_day_receipt_obeys_the_workspace_calendar() -> Result<()> {
    let (db, handle, keeper, _) = december().await?;
    db.advance_days(3);
    let actions = registry()?;
    let input = |day| serde_json::json!({"sku":"ACID","from":"SUPPLIER","to":"STOCK","qty":"1","movedOn":day});
    let err = actions
        .call(&keeper, "stock.receive", input("2027-01-03"))
        .await
        .expect_err("tomorrow");
    assert_eq!(err.code, "stock.bad_movement_day");
    actions
        .call(&keeper, "stock.receive", input("2026-12-31"))
        .await?;
    let days: Vec<String> = handle
        .conn()
        .query("SELECT VALUE moved_on FROM stock_move WHERE moved_on = '2026-12-31'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(days.len(), 2);
    handle
        .conn()
        .query("CREATE type::record('fiscal_period', '2026-12') SET state = 'closed'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let err = actions
        .call(&keeper, "stock.receive", input("2026-12-31"))
        .await
        .expect_err("closed");
    assert_eq!(err.code, "stock.bad_movement_day");
    let err = actions
        .call(&keeper, "stock.receive", input("2026-11-30"))
        .await
        .expect_err("the balance carried through closed December cannot change");
    assert_eq!(err.code, "stock.bad_movement_day");
    Ok(())
}

#[tokio::test]
async fn goods_day_count_uses_close_unless_the_month_has_closed() -> Result<()> {
    let (db, handle, keeper, manager) = december().await?;
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    for sku in ["ACID", "BASE"] {
        counts::count_line(&keeper, counting(&count.id, sku, "STOCK", "12")).await?;
    }
    counts::close_count(&keeper, &count.id).await?;
    db.advance_days(3);
    let steps: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM approval_step WHERE decision = NONE")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(steps.len(), 2);
    for (step, day) in steps.iter().zip(["2026-12-30", "2027-01-02"]) {
        assert_eq!(
            counts::count(&handle, &count.id).await?.approval_day,
            day == "2027-01-02"
        );
        approval::decide(
            &manager,
            &xlarge_module_stock::approvals::definitions(),
            step,
            "approved",
        )
        .await?;
        let days: Vec<String> = handle
            .conn()
            .query(
                "SELECT VALUE moved_on FROM stock_move
                    WHERE reason = 'adjustment' AND moved_on = $day",
            )
            .bind(("day", day))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        assert_eq!(days.len(), 2);
        if day == "2026-12-30" {
            handle
                .conn()
                .query("CREATE type::record('fiscal_period', '2026-12') SET state = 'closed'")
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn goods_day_crossing_a_count_requires_a_decision() -> Result<()> {
    let (db, _, keeper, _) = december().await?;
    db.advance_days(1);
    let count = counts::open_count(
        &keeper,
        counts::Opening {
            place: "STOCK".into(),
        },
    )
    .await?;
    counts::count_line(&keeper, counting(&count.id, "ACID", "STOCK", "10")).await?;
    counts::close_count(&keeper, &count.id).await?;
    db.advance_days(1);
    let actions = registry()?;
    let mut input = serde_json::json!({"sku":"ACID","from":"SUPPLIER","to":"STOCK","qty":"1","movedOn":"2026-12-30"});
    let err = actions
        .call(&keeper, "stock.receive", input.clone())
        .await
        .expect_err("the count might include this receipt");
    assert_eq!(err.code, "stock.check_count");
    input["countChecked"] = true.into();
    actions.call(&keeper, "stock.receive", input).await?;
    Ok(())
}

#[tokio::test]
async fn goods_day_later_delivery_has_one_separate_correction() -> Result<()> {
    let (_, handle, keeper, _) = december().await?;
    let actions = registry()?;
    for (day, from, to, qty, value) in [
        ("2026-12-26", "SUPPLIER", "LAB", "10", Some("100")),
        ("2026-12-29", "LAB", "CUSTOMER", "4", None),
        ("2026-12-28", "SUPPLIER", "LAB", "10", Some("200")),
    ] {
        let mut input = serde_json::json!({"sku":"BASE","from":from,"to":to,"qty":qty,"value":value,"movedOn":day});
        if value.is_none() {
            let moving: Moving = serde_json::from_value(input.take()).unwrap();
            actions::move_stock(&handle, &keeper.principal().user, "issue", moving, day).await?;
        } else {
            actions.call(&keeper, "stock.receive", input).await?;
        }
    }
    let amounts:Vec<String> = handle.conn().query("SELECT VALUE payload.amount FROM _outbox WHERE name = 'books.entry_due' AND payload.kind = 'delivery.cost' AND payload.day = '2026-12-29' ORDER BY at").await.map_err(AppError::from)?.take(0).map_err(AppError::from)?;
    assert_eq!(
        amounts.iter().map(|a| d(a)).collect::<Vec<_>>(),
        [d("40"), d("20")]
    );
    let total =
        xlarge_module_stock::worth::totals(&handle, "2026-12-29".parse().expect("day"), "UTC")
            .await?;
    assert_eq!(
        serde_json::to_value(total).expect("stock totals")["corrections"].as_str(),
        Some("20")
    );
    super::rules::conserved(&handle, "2026-12-29", 300, 40, 0).await
}

#[tokio::test]
async fn goods_day_transfer_cannot_silently_accept_a_receipt_date() -> Result<()> {
    let (_, _, keeper, _) = december().await?;
    let err=registry()?.call(&keeper,"stock.transfer",serde_json::json!({"sku":"ACID","from":"STOCK","to":"LAB","qty":"1","movedOn":"2026-12-29"})).await.expect_err("a transfer has its own day");
    assert_eq!(err.code, "stock.transfer_day");
    Ok(())
}

#[tokio::test]
async fn goods_day_revalues_a_delivery_entered_before_upgrade() -> Result<()> {
    let (_, handle, keeper, _) = december().await?;
    let actions = registry()?;
    let receipt = |day, value| {
        serde_json::json!({
            "sku":"BASE","from":"SUPPLIER","to":"LAB","qty":"10","value":value,"movedOn":day
        })
    };
    actions
        .call(&keeper, "stock.receive", receipt("2026-12-26", "100"))
        .await?;
    // The old movement had no posting metadata. The original event did.
    handle
        .conn()
        .query(
            "
        CREATE stock_move:legacy SET product = (SELECT VALUE id FROM product WHERE sku = 'BASE')[0],
            location = (SELECT VALUE id FROM stock_location WHERE code = 'LAB')[0],
            company = company:the, qty = -4dec, reason = 'issue',
            moved_on = '2026-12-29', by = type::record('app_user', $who);
        CREATE _outbox:legacy SET name = 'books.entry_due',
            payload = { document: 'stock_move:legacy', kind: 'delivery.cost',
                day: '2026-12-29', company: 'the', amount: '40' },
            at = time::now(), attempts = 0, delivered = [];",
        )
        .bind(("who", keeper.principal().user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    actions
        .call(&keeper, "stock.receive", receipt("2026-12-28", "200"))
        .await?;
    let amounts: Vec<String> = handle
        .conn()
        .query(
            "
        SELECT VALUE payload.amount FROM _outbox WHERE name = 'books.entry_due'
        AND payload.kind = 'delivery.cost' AND payload.company = 'the' ORDER BY at",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        amounts.iter().map(|a| d(a)).collect::<Vec<_>>(),
        [d("40"), d("20")]
    );
    Ok(())
}

#[tokio::test]
async fn goods_day_transfer_revalues_both_shelves() -> Result<()> {
    let (db, handle, keeper, _) = december().await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "MOVED".into(),
            name: "Moved goods".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let priced = async |day: &str, value: &str| -> Result<()> {
        actions::move_stock(
            &handle,
            &keeper.principal().user,
            "receipt",
            Moving {
                sku: "MOVED".into(),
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
    priced("2026-12-26", "100").await?;
    let transfer = transfers::new_transfer(
        &keeper,
        transfers::NewTransfer {
            from: "STOCK".into(),
            to: "LAB".into(),
            note: None,
        },
    )
    .await?;
    transfers::add_line(&keeper, line(&transfer.id, "MOVED", "10")).await?;
    transfers::send(&keeper, &transfer.id).await?;
    db.advance_days(1);
    transfers::receive(&keeper, &transfer.id).await?;
    priced("2026-12-28", "200").await?;
    super::rules::conserved(&handle, "2026-12-31", 300, 0, 0).await
}
