//! An order to a subcontractor is read in the company of the shelf its
//! components leave, and what came back with it (spec 189). The
//! subcontractor's own link shows every order sent to them.

use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_module_subcontracting::actions;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use crate::rules::{Shop, shop};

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
    shop: Shop,
    registry: Registry,
    first: Ctx,
    south: Ctx,
    both: Ctx,
    server: Ctx,
    /// South's own bill for the kit.
    bill: String,
}

async fn two() -> Result<Two> {
    let shop = shop().await?;
    done(&shop.handle, "CREATE company:south SET name = 'South'").await?;
    xlarge_platform::entitlement::grant(&shop.db, "acme", "subcontracting", None, None).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.about(actions::SUBJECTS)?;
    registry.say_write_companies(&actions::COMPANIES)?;
    let first = member(&shop.db, &shop.handle, &["the"]).await?;
    let south = member(&shop.db, &shop.handle, &["south"]).await?;
    let both = member(&shop.db, &shop.handle, &["the", "south"]).await?;
    let server = Ctx::system(&shop.db, &Store::in_memory(), "acme").await?;
    a_depot(&south, "A").await?;
    let bill = xlarge_module_manufacturing::making::add_bill(
        south.handle(),
        serde_json::from_value(json!({ "product": "KIT", "name": "South's kit" })).expect("a bill"),
    )
    .await?;
    let part = json!({ "id": bill.id, "version": bill.version, "product": "A", "qty": "2" });
    let bill = xlarge_module_manufacturing::making::add_part(
        south.handle(),
        serde_json::from_value(part).expect("a part"),
    )
    .await?;
    let painter = json!({ "partner": shop.painter });
    registry
        .call(&south, "subcontracting.register", painter)
        .await?;
    Ok(Two {
        shop,
        registry,
        first,
        south,
        both,
        server,
        bill: bill.row.id,
    })
}

impl Two {
    async fn asks(&self, who: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(who, action, input).await
    }

    async fn order(&self, who: &Ctx, bill: &str, shelf: Option<&str>) -> Result<Value> {
        let order = json!({ "subcontractor": self.shop.painter, "bill": bill, "qty": "1",
                            "fee": "5", "shelf": shelf });
        let order = self.asks(who, "subcontracting.create", order).await?;
        Ok(json!({ "id": order["id"], "version": order["version"] }))
    }

    async fn at(&self, id: &Value) -> Result<Value> {
        let order = self
            .asks(&self.server, "subcontracting.get", json!({ "id": id }))
            .await?;
        Ok(json!({ "id": id, "version": order["version"] }))
    }
}

#[tokio::test]
async fn an_order_is_read_in_its_shelf_s_company() -> Result<()> {
    let two = two().await?;
    let theirs = two.order(&two.south, &two.bill, None).await?;
    let id = theirs["id"].as_str().expect("an id").to_string();
    // Somebody of both sends one off south's shelf, working in the first.
    two.order(&two.both, &two.bill, Some("SOUTH-STOCK")).await?;
    let own = two.order(&two.first, &two.shop.bill, None).await?;
    let mixed = two
        .order(&two.both, &two.shop.bill, Some("SOUTH-STOCK"))
        .await
        .expect_err("a bill of one company and a shelf of another");
    assert_eq!(mixed.code, "subcontracting.bill_of_another_company");
    let mut wrong = Vec::new();
    for action in [
        "subcontracting.get",
        "subcontracting.send",
        "subcontracting.receive",
        "subcontracting.cancel",
    ] {
        let (mut asked, mut nobodys) = (theirs.clone(), json!({ "id": "nobody", "version": 1 }));
        if action == "subcontracting.get" {
            asked = json!({ "id": id });
            nobodys = json!({ "id": "nobody" });
        }
        let asked = said(&two.registry, &two.first, action, &asked, &id).await;
        let nobodys = said(&two.registry, &two.first, action, &nobodys, "nobody").await;
        if asked != nobodys {
            wrong.push(format!("{action}: {asked}, and not {nobodys}"));
        }
    }
    for (who, name, count) in [
        (&two.first, "the first", 1),
        (&two.south, "south", 2),
        (&two.both, "both", 3),
        (&two.server, "the server", 3),
    ] {
        let listed = two.asks(who, "subcontracting.list", json!({})).await?;
        let listed = listed["rows"].as_array().map_or(0, Vec::len);
        if listed != count {
            wrong.push(format!("{name} reads {listed} and not {count}"));
        }
    }
    let session = "SELECT VALUE record::id(id) FROM subcontract_order";
    let read = rows(&two.first.handle().company_read(), session).await?;
    if read != [own["id"].clone()] {
        wrong.push(format!("the first company's session reads {read:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The subcontractor's link has no person and no company: it finds what every
/// company sent them. Their answer is the order's company's, and so is the fee.
#[tokio::test]
async fn the_subcontractor_finds_every_order_sent_to_them() -> Result<()> {
    let two = two().await?;
    let theirs = two.order(&two.south, &two.bill, None).await?;
    two.asks(&two.south, "subcontracting.send", theirs.clone())
        .await?;
    two.order(&two.first, &two.shop.bill, None).await?;
    let link = json!({ "subcontractor": two.shop.painter });
    let link = two
        .asks(&two.first, "subcontracting.issue_link", link)
        .await?;
    let opened = xlarge_module_subcontracting::portal::open(
        &two.shop.handle,
        serde_json::from_value(json!({ "link": link["secretLink"] })).expect("a link"),
    )
    .await?;
    let token = opened.session["token"].as_str().expect("a token");
    let painter = Ctx::open(&two.shop.db, &Store::in_memory(), "acme", token).await?;
    let listed = two
        .asks(&painter, "subcontracting.portal_orders", json!({}))
        .await?;
    assert_eq!(listed["rows"].as_array().map(Vec::len), Some(2));
    let id = theirs["id"].clone();
    two.asks(&painter, "subcontracting.portal_order", json!({ "id": id }))
        .await?;
    let back = json!({ "id": id, "qty": "1" });
    two.asks(&painter, "subcontracting.portal_return", back)
        .await?;
    for (who, reads) in [(&two.first, false), (&two.south, true), (&two.both, true)] {
        let id = id.as_str().expect("an id");
        let may = xlarge_platform::company::may_read_record(who.handle(), "subcontract_return", id)
            .await?;
        assert_eq!(may, reads, "{}", who.principal().user);
    }
    let at = two.at(&id).await?;
    two.asks(&two.south, "subcontracting.receive", at).await?;
    let told = rows(
        &two.shop.handle,
        "SELECT VALUE payload.company FROM _outbox WHERE name = 'books.entry_due'
             AND string::starts_with(payload.document, 'subcontract_order:')",
    )
    .await?;
    assert_eq!(told, ["south"]);
    Ok(())
}

/// Everything of a product that is anywhere inside, as `place qty`.
async fn standing(two: &Two, sku: &str) -> Result<Vec<Value>> {
    rows(
        &two.shop.handle,
        &format!(
            "SELECT VALUE string::concat(string::split(location.code, 'SUB-')[0],
                 IF location.holder != NONE THEN 'SUB ' ELSE ' ' END, <string> <int> qty)
             FROM (SELECT * FROM stock_on_hand WHERE product.sku = '{sku}'
                 AND location.kind = 'internal' AND qty != 0dec ORDER BY id)"
        ),
    )
    .await
    .map(|mut found| {
        found.sort_by_key(ToString::to_string);
        found
    })
}

/// Each company sends to its own place for the subcontractor, and what it
/// sends stays its stock and its worth until it comes back.
#[tokio::test]
async fn any_company_sends_to_its_own_place_and_receives() -> Result<()> {
    let two = two().await?;
    let first = two.order(&two.first, &two.shop.bill, None).await?;
    let first = two.asks(&two.first, "subcontracting.send", first).await?;
    let ours = first["place"].as_str().expect("a place").to_string();
    assert!(ours.starts_with("SUB-"), "{ours}");

    let draft = two.order(&two.south, &two.bill, None).await?;
    let read = json!({ "id": draft["id"] });
    let read = two.asks(&two.south, "subcontracting.get", read).await?;
    assert_eq!(read["place"], Value::Null, "nothing is sent yet");
    let sent = two.asks(&two.south, "subcontracting.send", draft).await?;
    assert_eq!(sent["place"], json!(format!("SOUTH-{ours}")));
    // Somebody of both sends south's, with the first company open.
    let other = two.order(&two.both, &two.bill, Some("SOUTH-STOCK")).await?;
    let other = two.asks(&two.both, "subcontracting.send", other).await?;
    assert_eq!(other["place"], sent["place"], "one place a company");
    assert_eq!(
        standing(&two, "A").await?,
        ["SOUTH-STOCK 6", "SOUTH-SUB 4", "STOCK 18", "SUB 2"]
    );
    for (who, place) in [(&two.first, &first["place"]), (&two.south, &sent["place"])] {
        let listed = two
            .asks(who, "subcontracting.subcontractors", json!({}))
            .await?;
        assert_eq!(&listed["rows"][0]["place"], place);
        let seen = xlarge_module_stock::actions::shelves(who.handle(), Default::default()).await?;
        let held: Vec<&str> = seen
            .rows
            .iter()
            .map(|shelf| shelf.code.as_str())
            .filter(|code| code.contains("SUB-"))
            .collect();
        assert_eq!(held, [place.as_str().expect("a place")]);
    }

    for (who, order) in [
        (&two.south, &sent),
        (&two.both, &other),
        (&two.first, &first),
    ] {
        let at = json!({ "id": order["id"], "version": order["version"] });
        let back = two.asks(who, "subcontracting.receive", at).await?;
        assert_eq!(back["worth"], json!("25"), "two at 10 and a fee of 5");
    }
    assert_eq!(standing(&two, "A").await?, ["SOUTH-STOCK 6", "STOCK 18"]);
    assert_eq!(standing(&two, "KIT").await?, ["SOUTH-STOCK 2", "STOCK 1"]);
    let worth = rows(
        &two.shop.handle,
        "SELECT VALUE string::concat(record::id(company), ' ', product.sku, ' ', <string> <int> value)
         FROM stock_cost ORDER BY company, product.sku",
    )
    .await?;
    let mut worth: Vec<String> = worth
        .iter()
        .filter_map(|line| line.as_str().map(str::to_string))
        .collect();
    worth.sort();
    assert_eq!(
        worth,
        ["south A 60", "south KIT 50", "the A 180", "the KIT 25"]
    );
    let told = rows(
        &two.shop.handle,
        "SELECT VALUE string::concat(payload.company, ' ', <string> <int> <decimal> payload.amount)
         FROM _outbox WHERE name = 'books.entry_due'
             AND string::starts_with(payload.document, 'subcontract_order:')",
    )
    .await?;
    assert_eq!(told, ["south 5", "south 5", "the 5"]);
    Ok(())
}

/// The fee is ordered by the order's company: sent by its own people, by
/// somebody of both with the first company open, or by the server.
#[tokio::test]
async fn the_fee_is_ordered_by_the_order_s_company() -> Result<()> {
    let two = two().await?;
    let mut wrong = Vec::new();
    for (who, bill, shelf, company) in [
        (&two.south, &two.bill, "SOUTH-STOCK", "south"),
        (&two.both, &two.bill, "SOUTH-STOCK", "south"),
        (&two.server, &two.bill, "SOUTH-STOCK", "south"),
        (&two.both, &two.shop.bill, "STOCK", "the"),
    ] {
        let order = two.order(&two.both, bill, Some(shelf)).await?;
        let sent = two.asks(who, "subcontracting.send", order).await?;
        let fee = sent["purchaseOrder"].as_str().expect("a purchase order");
        let kept = rows(
            &two.shop.handle,
            &format!(
                "SELECT VALUE record::id(company) FROM type::record('purchase_order', '{fee}')"
            ),
        )
        .await?;
        if kept != [company] {
            wrong.push(format!("{} from {shelf}: {kept:?}", who.principal().user));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A send short of a part asks for it in the order's company, whoever sends:
/// the request names the order, the partner and the place.
#[tokio::test]
async fn a_short_send_asks_in_the_order_s_company() -> Result<()> {
    let two = two().await?;
    let mut wrong = Vec::new();
    for (who, name) in [(&two.south, "south"), (&two.both, "both")] {
        let order = json!({ "subcontractor": two.shop.painter, "bill": two.bill, "qty": "50",
                            "fee": "5", "shelf": "SOUTH-STOCK" });
        let order = two.asks(&two.both, "subcontracting.create", order).await?;
        let at = json!({ "id": order["id"], "version": order["version"] });
        let short = two.asks(who, "subcontracting.send", at).await;
        assert_eq!(
            short.expect_err("a short shelf").code,
            "subcontracting.resupply_raised",
            "sent by {name}"
        );
        let code = order["code"].as_str().expect("a number");
        let asked = rows(
            &two.shop.handle,
            &format!(
                "SELECT VALUE record::id(company) FROM material_request
                 WHERE string::starts_with(note, '{code} ')"
            ),
        )
        .await?;
        if asked != ["south"] {
            wrong.push(format!("sent by {name}: {asked:?}"));
        }
    }
    for (who, reads) in [(&two.first, 0), (&two.south, 2), (&two.both, 2)] {
        let listed = xlarge_module_purchase::requests::list(
            who.handle(),
            Default::default(),
            Default::default(),
        )
        .await?;
        if listed.rows.len() != reads {
            wrong.push(format!("{} reads {:?}", who.principal().user, listed.rows));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// Two orders of a company sent at once make one place for it.
#[tokio::test]
async fn two_first_sends_at_once_make_one_place() -> Result<()> {
    let two = two().await?;
    let one = two.order(&two.south, &two.bill, None).await?;
    let another = two.order(&two.south, &two.bill, None).await?;
    let (one, another) = tokio::join!(
        two.asks(&two.south, "subcontracting.send", one),
        two.asks(&two.south, "subcontracting.send", another),
    );
    assert_eq!(one?["place"], another?["place"]);
    let made = rows(
        &two.shop.handle,
        "SELECT VALUE code FROM stock_location WHERE holder != NONE AND warehouse.code = 'SOUTH'",
    )
    .await?;
    assert_eq!(made.len(), 1, "{made:?}");
    Ok(())
}

/// An order sent in the version before kept no place: it comes back from the
/// one the subcontractor was registered with.
#[tokio::test]
async fn an_order_sent_before_comes_back_from_where_it_stands() -> Result<()> {
    let two = two().await?;
    let handle = &two.shop.handle;
    let order = two.order(&two.first, &two.shop.bill, None).await?;
    let sent = two.asks(&two.first, "subcontracting.send", order).await?;
    done(
        handle,
        "UPDATE subcontract_order SET place = NONE, version = version + 1;
         REMOVE FIELD place ON subcontract_order;
         UPDATE _schema_version:subcontracting SET version = 5, fingerprint = NONE;",
    )
    .await?;
    xlarge_module_subcontracting::migrate(handle).await?;
    let at = two.at(&sent["id"]).await?;
    let back = two.asks(&two.first, "subcontracting.receive", at).await?;
    assert_eq!(back["place"], sent["place"]);
    assert_eq!(standing(&two, "A").await?, ["SOUTH-STOCK 10", "STOCK 18"]);
    Ok(())
}

/// A workspace of the version before: its orders have no company. A cancelled
/// one is given its shelf's too.
#[tokio::test]
async fn an_order_from_before_is_given_its_shelf_s_company() -> Result<()> {
    let two = two().await?;
    let handle = &two.shop.handle;
    two.order(&two.south, &two.bill, None).await?;
    let ended = two.order(&two.south, &two.bill, None).await?;
    two.asks(&two.south, "subcontracting.cancel", ended).await?;
    two.order(&two.first, &two.shop.bill, None).await?;
    done(
        handle,
        "REMOVE FIELD company ON subcontract_order;
         REMOVE EVENT subcontract_order_done_is_final ON TABLE subcontract_order;
         DEFINE TABLE OVERWRITE subcontract_order SCHEMALESS PERMISSIONS FOR select FULL;
         UPDATE subcontract_order SET company = NONE, version = version + 1;
         DEFINE TABLE OVERWRITE subcontract_order SCHEMAFULL PERMISSIONS FOR select FULL;
         DEFINE EVENT subcontract_order_done_is_final ON TABLE subcontract_order
             WHEN $event = 'UPDATE' AND $before.state IN ['received', 'cancelled']
             THEN { THROW '{\"code\":\"subcontracting.final\",\"field\":\"state\"}' };
         UPDATE _schema_version:subcontracting SET version = 4, fingerprint = NONE;",
    )
    .await?;
    xlarge_module_subcontracting::migrate(handle).await?;
    let given = rows(
        handle,
        "SELECT VALUE string::concat(state, ' ', record::id(company))
         FROM subcontract_order ORDER BY id",
    )
    .await?;
    assert_eq!(given, ["draft south", "cancelled south", "draft the"]);
    let kept = done(
        handle,
        "UPDATE subcontract_order SET note = 'x', version = version + 1 WHERE state = 'cancelled'",
    )
    .await
    .expect_err("a cancelled order is kept");
    assert_eq!(kept.code, "subcontracting.final");
    Ok(())
}

/// South's order whose components are short, whose fee is refused, and whose
/// goods are refused as they come back leaves south's goods where they were, and
/// the first company's.
#[tokio::test]
async fn a_step_of_south_s_that_is_refused_puts_its_goods_back() -> Result<()> {
    let two = two().await?;
    let handle = &two.shop.handle;
    let large = json!({ "subcontractor": two.shop.painter, "bill": two.bill, "qty": "6",
                        "fee": "5", "shelf": "SOUTH-STOCK" });
    let large = two.asks(&two.both, "subcontracting.create", large).await?;
    let at = json!({ "id": large["id"], "version": large["version"] });
    let short = two.asks(&two.both, "subcontracting.send", at).await;
    assert_eq!(
        short.expect_err("twelve of ten").code,
        "subcontracting.resupply_raised"
    );

    let order = two.order(&two.both, &two.bill, Some("SOUTH-STOCK")).await?;
    done(
        handle,
        "CREATE stock_storage_category:strict SET name='Strict',allow_new='empty';
         UPDATE stock_location SET version += 1, storage_category=stock_storage_category:strict
             WHERE code='SOUTH-STOCK' AND warehouse.company=company:south;
         DEFINE EVENT no_fee ON TABLE purchase_order WHEN $event = 'CREATE'
             THEN { THROW 'no fee' };",
    )
    .await?;
    let refused = two
        .asks(&two.both, "subcontracting.send", order.clone())
        .await;
    assert!(refused.is_err(), "the fee was refused");
    assert_eq!(standing(&two, "A").await?, ["SOUTH-STOCK 10", "STOCK 20"]);
    let fees = "SELECT VALUE record::id(company) FROM purchase_order";
    assert!(rows(handle, fees).await?.is_empty());
    done(handle, "REMOVE EVENT no_fee ON TABLE purchase_order;
        UPDATE stock_location SET version += 1, storage_category=NONE WHERE code='SOUTH-STOCK' AND warehouse.company=company:south").await?;

    let at = two.at(&order["id"]).await?;
    two.asks(&two.both, "subcontracting.send", at).await?;
    done(
        handle,
        "UPDATE stock_location SET version += 1, storage_category=stock_storage_category:strict
             WHERE code='SOUTH-SUB' AND warehouse.company=company:south;
         DEFINE EVENT no_goods ON TABLE stock_move
             WHEN $event = 'CREATE' AND $after.product.sku = 'KIT'
             THEN { THROW 'no goods' };",
    )
    .await?;
    let at = two.at(&order["id"]).await?;
    let at_before = at.clone();
    let refused = two.asks(&two.both, "subcontracting.receive", at).await;
    assert!(refused.is_err(), "the goods were refused");
    assert_eq!(two.at(&order["id"]).await?, at_before);
    assert_eq!(
        standing(&two, "A").await?,
        ["SOUTH-STOCK 8", "SOUTH-SUB 2", "STOCK 20"]
    );
    done(handle, "REMOVE EVENT no_goods ON TABLE stock_move").await?;

    let at = two.at(&order["id"]).await?;
    let back = two.asks(&two.both, "subcontracting.receive", at).await?;
    assert_eq!(back["worth"], json!("25"), "two at 10 and a fee of 5");
    assert_eq!(standing(&two, "A").await?, ["SOUTH-STOCK 8", "STOCK 20"]);
    assert_eq!(standing(&two, "KIT").await?, ["SOUTH-STOCK 1"]);
    assert_eq!(rows(handle, fees).await?, ["south"]);
    let code = back["code"].as_str().expect("a code");
    let moved = rows(
        handle,
        &format!(
            "RETURN array::distinct((SELECT VALUE record::id(company) FROM stock_move
                 WHERE reference = '{code}'))"
        ),
    )
    .await?;
    assert_eq!(moved, ["south"]);
    Ok(())
}
