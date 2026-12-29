//! A repair is read in the company of the shelf its parts come from, and its
//! quote, its removed parts and its product's trip with it (spec 189).

use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_module_repair::actions;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use crate::rules::{World, ready};

const PASSWORD: &str = "a long enough password";

/// Somebody of these companies and of no other, working in the first one named.
async fn member(db: &Db, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@acme.test", companies.join("-"));
    let user = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(handle, company, &user.id).await?;
    }
    let grant = identity::sign_in(handle, &email, PASSWORD).await?;
    rows(
        handle,
        &format!(
            "UPDATE session SET current_company = type::record('company', '{}')
             WHERE user = type::record('app_user', '{}') RETURN NONE",
            companies[0], user.id
        ),
    )
    .await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    let mut response = handle.conn().query(sql).await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn done(handle: &Handle, sql: &str) -> Result<()> {
    handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

/// What an answer says, its refusal included, with what was asked about taken
/// out: two that read the same tell the asker the same.
async fn said(registry: &Registry, who: &Ctx, action: &str, input: &Value, about: &str) -> String {
    let words = match registry.call(who, action, input.clone()).await {
        Ok(answer) => answer.to_string(),
        Err(err) => format!(
            "{} {} {:?} {:?}",
            err.status, err.code, err.field, err.params
        ),
    };
    words.replace(about, "*")
}

/// South's own warehouse, with ten of a part on its shelf at 10.00 each.
async fn a_depot(south: &Ctx, sku: &str) -> Result<()> {
    xlarge_module_stock::warehouses::add_warehouse(
        south.handle(),
        serde_json::from_value(json!({ "code": "SOUTH", "name": "South depot" }))
            .expect("a warehouse"),
    )
    .await?;
    xlarge_module_stock::published::receive(
        south.handle(),
        south.actor(),
        xlarge_module_stock::published::Receiving {
            sku: sku.into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "SOUTH-STOCK".into(),
            qty: Decimal::TEN,
            unit: None,
            value: Decimal::ONE_HUNDRED,
            reference: "R-SOUTH".into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await
}

struct Two {
    world: World,
    registry: Registry,
    first: Ctx,
    south: Ctx,
    both: Ctx,
    server: Ctx,
}

async fn two() -> Result<Two> {
    let world = ready().await?;
    done(&world.handle, "CREATE company:south SET name = 'South'").await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "repair", None, None).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.about(actions::SUBJECTS)?;
    registry.say_write_companies(&actions::COMPANIES)?;
    let first = member(&world.db, &world.handle, &["the"]).await?;
    let south = member(&world.db, &world.handle, &["south"]).await?;
    let both = member(&world.db, &world.handle, &["the", "south"]).await?;
    let server = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    a_depot(&south, "SEAL").await?;
    Ok(Two {
        world,
        registry,
        first,
        south,
        both,
        server,
    })
}

impl Two {
    async fn asks(&self, who: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(who, action, input).await
    }

    /// An order for a pump of the workspace, off this shelf.
    async fn open(&self, who: &Ctx, shelf: Option<&str>) -> Result<String> {
        let order = json!({ "product": "PUMP", "lot": "SN-1", "partner": self.world.partner,
                            "description": "Leaks", "shelf": shelf });
        let order = self.asks(who, "repair.open", order).await?;
        Ok(order["id"].as_str().expect("an id").to_string())
    }

    /// The order's version, as the action asks for it.
    async fn at(&self, id: &str) -> Result<Value> {
        let order = self
            .asks(&self.server, "repair.order", json!({ "id": id }))
            .await?;
        Ok(json!({ "id": id, "version": order["version"] }))
    }
}

#[tokio::test]
async fn a_repair_is_read_in_its_shelf_s_company() -> Result<()> {
    let two = two().await?;
    let id = two.open(&two.south, None).await?;
    // Somebody of both opens one off south's shelf, working in the first.
    let other = two.open(&two.both, Some("SOUTH-STOCK")).await?;
    let own = two.open(&two.first, None).await?;
    let kept = rows(
        &two.world.handle,
        "SELECT VALUE string::concat(shelf, ' ', record::id(company)) FROM repair_order ORDER BY id",
    )
    .await?;
    let mut wrong = Vec::new();
    if kept != ["SOUTH-STOCK south", "SOUTH-STOCK south", "STOCK the"] {
        wrong.push(format!("the orders are kept as {kept:?}"));
    }
    let part = json!({ "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20",
                       "chargeable": true });
    let mut put = two.at(&id).await?;
    put.as_object_mut()
        .expect("an object")
        .extend(part.as_object().expect("a part").clone());
    two.asks(&two.south, "repair.add_part", put).await?;
    for (action, more) in [
        ("repair.order", json!({})),
        ("repair.labels", json!({})),
        ("repair.update", json!({ "priority": 2 })),
        ("repair.confirm", json!({})),
        ("repair.start", json!({})),
        ("repair.repair", json!({})),
        ("repair.cancel", json!({ "reason": "No" })),
        ("repair.add_part", part.clone()),
        (
            "repair.add_labour",
            json!({ "description": "Work", "hours": "1", "rate": "5", "vat": "KDV20" }),
        ),
        ("repair.remove_line", json!({ "position": 1 })),
        ("repair.invoice", json!({})),
        ("repair.quote", json!({})),
        ("repair.accept_quote", json!({})),
        (
            "repair.remove_part",
            json!({ "product": "SEAL", "qty": "1", "destination": "stock" }),
        ),
        ("repair.receive", json!({})),
        ("repair.return_product", json!({})),
    ] {
        let mut theirs = more.clone();
        theirs["id"] = json!(id);
        let mut nobodys = more;
        nobodys["id"] = json!("nobody");
        if !["repair.order", "repair.labels"].contains(&action) {
            theirs["version"] = two.at(&id).await?["version"].clone();
            nobodys["version"] = json!(1);
        }
        let theirs = said(&two.registry, &two.first, action, &theirs, &id).await;
        let nobodys = said(&two.registry, &two.first, action, &nobodys, "nobody").await;
        if theirs != nobodys {
            wrong.push(format!("{action}: {theirs}, and not {nobodys}"));
        }
    }
    for (who, name, count) in [
        (&two.first, "the first", 1),
        (&two.south, "south", 2),
        (&two.both, "both", 3),
        (&two.server, "the server", 3),
    ] {
        for (action, input, list) in [
            ("repair.orders", json!({}), "rows"),
            ("repair.of_lot", json!({ "id": "sn1" }), "items"),
        ] {
            let listed = two.asks(who, action, input).await?;
            let listed = listed[list].as_array().map_or(0, Vec::len);
            if listed != count {
                wrong.push(format!("{action}: {name} reads {listed} and not {count}"));
            }
        }
        let read = two.asks(who, "repair.order", json!({ "id": other })).await;
        if read.is_ok() != (count > 1) {
            wrong.push(format!("{name} asks for south's: {read:?}"));
        }
    }
    let session = "SELECT VALUE record::id(id) FROM repair_order";
    let read = rows(&two.first.handle().company_read(), session).await?;
    if read != [own.as_str()] {
        wrong.push(format!("the first company's session reads {read:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// South repairs its order: south's books are told, and what hangs from the
/// order is read by south's people.
#[tokio::test]
async fn what_a_repair_leaves_is_its_company_s() -> Result<()> {
    let two = two().await?;
    let id = two.open(&two.south, None).await?;
    for (action, more) in [
        (
            "repair.add_part",
            json!({ "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20",
                    "chargeable": true }),
        ),
        ("repair.quote", json!({})),
        ("repair.receive", json!({})),
        ("repair.confirm", json!({})),
        ("repair.start", json!({})),
        ("repair.repair", json!({})),
        (
            "repair.remove_part",
            json!({ "product": "SEAL", "qty": "1", "destination": "stock" }),
        ),
    ] {
        let mut input = more;
        let at = two.at(&id).await?;
        input["id"] = at["id"].clone();
        input["version"] = at["version"].clone();
        two.asks(&two.south, action, input).await?;
    }
    // A shelf of another company is no shelf of this order's.
    let mut away = two.at(&id).await?;
    away["product"] = json!("SEAL");
    away["qty"] = json!("1");
    away["destination"] = json!("stock");
    away["shelf"] = json!("STOCK");
    let refused = two.asks(&two.both, "repair.remove_part", away).await;
    assert_eq!(
        refused.expect_err("another's shelf").code,
        "repair.no_such_shelf"
    );
    let told = rows(
        &two.world.handle,
        "SELECT VALUE payload.company FROM _outbox WHERE name = 'books.entry_due'
             AND string::starts_with(payload.document, 'repair_order:')",
    )
    .await?;
    assert_eq!(told, ["south"]);
    for table in [
        "repair_order",
        "repair_quote",
        "repair_goods",
        "repair_removed",
    ] {
        let kept = rows(
            &two.world.handle,
            &format!("SELECT VALUE record::id(id) FROM {table}"),
        )
        .await?;
        let kept = kept[0].as_str().expect("an id");
        for (who, reads) in [(&two.first, false), (&two.south, true), (&two.both, true)] {
            let may = xlarge_platform::company::may_read_record(who.handle(), table, kept).await?;
            assert_eq!(may, reads, "{table}: {}", who.principal().user);
        }
    }
    Ok(())
}

/// Somebody of both, with the first company open, takes south's repair to its
/// invoice: the quote and the invoice are south's, and the first company's
/// people see neither.
#[tokio::test]
async fn a_repair_s_quote_and_invoice_are_its_company_s() -> Result<()> {
    let two = two().await?;
    let theirs = two.open(&two.both, Some("SOUTH-STOCK")).await?;
    let own = two.open(&two.both, None).await?;
    for id in [&theirs, &own] {
        for (action, more) in [
            (
                "repair.add_part",
                json!({ "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20",
                        "chargeable": true }),
            ),
            ("repair.quote", json!({})),
            ("repair.accept_quote", json!({})),
            ("repair.confirm", json!({})),
            ("repair.start", json!({})),
            ("repair.repair", json!({})),
            ("repair.invoice", json!({})),
        ] {
            let mut input = more;
            let at = two.at(id).await?;
            input["id"] = at["id"].clone();
            input["version"] = at["version"].clone();
            two.asks(&two.both, action, input).await?;
        }
    }
    let mut wrong = Vec::new();
    for (table, read) in [
        (
            "quote",
            "SELECT VALUE record::id(company) FROM quote ORDER BY id",
        ),
        (
            "invoice",
            "SELECT VALUE record::id(company) FROM invoice ORDER BY id",
        ),
    ] {
        let kept = rows(&two.world.handle, read).await?;
        if kept != ["south", "the"] {
            wrong.push(format!("{table}: {kept:?}"));
        }
        for (who, count) in [(&two.first, 1), (&two.south, 1), (&two.both, 2)] {
            let session = who.handle().company_read();
            let seen = rows(&session, read).await?.len();
            if seen != count {
                wrong.push(format!("{table}: {} reads {seen}", who.principal().user));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A workspace of the version before: its orders have no company, and what
/// hangs from one names it by text only.
#[tokio::test]
async fn a_repair_from_before_is_given_its_shelf_s_company() -> Result<()> {
    let two = two().await?;
    let handle = &two.world.handle;
    let id = two.open(&two.south, None).await?;
    two.asks(&two.south, "repair.receive", two.at(&id).await?)
        .await?;
    let ended = two.open(&two.south, None).await?;
    let mut cancel = two.at(&ended).await?;
    cancel["reason"] = json!("Sold");
    two.asks(&two.south, "repair.cancel", cancel).await?;
    two.open(&two.first, None).await?;
    done(
        handle,
        "REMOVE FIELD company ON repair_order;
         REMOVE FIELD repair_order ON repair_goods;
         DEFINE TABLE OVERWRITE repair_order SCHEMALESS PERMISSIONS FOR select FULL;
         DEFINE TABLE OVERWRITE repair_goods SCHEMALESS PERMISSIONS FOR select FULL;
         UPDATE repair_order SET company = NONE, version = version + 1;
         UPDATE repair_goods SET repair_order = NONE, version = version + 1;
         DEFINE TABLE OVERWRITE repair_order SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE TABLE OVERWRITE repair_goods SCHEMAFULL PERMISSIONS FOR select FULL;
         UPDATE _schema_version:repair SET version = 2, fingerprint = NONE;",
    )
    .await?;
    xlarge_module_repair::migrate(handle).await?;
    let given = rows(
        handle,
        "SELECT VALUE string::concat(state, ' ', record::id(company)) FROM repair_order ORDER BY id",
    )
    .await?;
    assert_eq!(given, ["draft south", "cancelled south", "draft the"]);
    let linked = rows(
        handle,
        "SELECT VALUE record::id(repair_order) FROM repair_goods",
    )
    .await?;
    assert_eq!(linked, [id.as_str()]);
    Ok(())
}

/// Somebody of both, with the first company open, takes in south's product,
/// repairs it, takes a part out and gives it back: every move is south's.
#[tokio::test]
async fn the_goods_of_a_repair_move_in_its_company() -> Result<()> {
    let two = two().await?;
    let id = two.open(&two.both, Some("SOUTH-STOCK")).await?;
    for (action, more) in [
        ("repair.receive", json!({})),
        (
            "repair.add_part",
            json!({ "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20",
                    "chargeable": true }),
        ),
        ("repair.confirm", json!({})),
        ("repair.start", json!({})),
        ("repair.repair", json!({})),
        (
            "repair.remove_part",
            json!({ "product": "SEAL", "qty": "1", "destination": "stock" }),
        ),
        (
            "repair.remove_part",
            json!({ "product": "SEAL", "qty": "1", "destination": "scrap" }),
        ),
        ("repair.return_product", json!({})),
    ] {
        let mut input = more;
        let at = two.at(&id).await?;
        input["id"] = at["id"].clone();
        input["version"] = at["version"].clone();
        two.asks(&two.both, action, input)
            .await
            .unwrap_or_else(|err| panic!("{action}: {err:?}"));
    }
    let order = two
        .asks(&two.server, "repair.order", json!({ "id": id }))
        .await?;
    let code = order["code"].as_str().expect("a code");
    let moved = rows(
        &two.world.handle,
        &format!(
            "SELECT VALUE string::concat(record::id(company), ' ', location.code, ' ', <string> <int> qty)
             FROM stock_move WHERE reference = '{code}' AND location.kind = 'internal' ORDER BY id"
        ),
    )
    .await?;
    let mut moved: Vec<&str> = moved.iter().filter_map(Value::as_str).collect();
    moved.sort_unstable();
    assert_eq!(
        moved,
        [
            "south SOUTH-STOCK -1",
            "south SOUTH-STOCK -1",
            "south SOUTH-STOCK -1",
            "south SOUTH-STOCK 1",
            "south SOUTH-STOCK 1",
        ]
    );
    Ok(())
}
