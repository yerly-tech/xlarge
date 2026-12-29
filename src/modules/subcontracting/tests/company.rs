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
    // Sent: the painter's place stands in the first company's stock, so the
    // order is moved here as sending would leave it.
    done(
        &two.shop.handle,
        &format!(
            "UPDATE type::record('subcontract_order', '{0}')
                 SET state = 'sending', version = version + 1;
             UPDATE type::record('subcontract_order', '{0}')
                 SET state = 'sent', sent_on = '2026-10-14', version = version + 1;",
            theirs["id"].as_str().expect("an id")
        ),
    )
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
