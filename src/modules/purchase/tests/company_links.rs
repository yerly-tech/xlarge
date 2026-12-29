//! What was sent to a supplier is its order's or its request's company's to
//! read (spec 189).

use serde_json::{Value, json};
use xlarge_module_purchase::actions;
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

const SENT: &str = "SELECT VALUE string::concat(kind, ' ', record::id(company))
                    FROM purchase_sent ORDER BY kind";

struct Two {
    world: World,
    registry: Registry,
    first: Ctx,
    south: Ctx,
    both: Ctx,
}

async fn two() -> Result<Two> {
    let world = ready().await?;
    done(&world.handle, "CREATE company:south SET name = 'South'").await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "purchase", None, None).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.about(actions::SUBJECTS)?;
    registry.say_write_companies(&actions::COMPANIES)?;
    let first = member(&world.db, &world.handle, &["the"]).await?;
    let south = member(&world.db, &world.handle, &["south"]).await?;
    let both = member(&world.db, &world.handle, &["the", "south"]).await?;
    let mail = format!(
        "UPDATE type::record('partner', '{}') SET email = 'buy@example.com',
             version = version + 1",
        world.supplier
    );
    done(&world.handle, &mail).await?;
    Ok(Two {
        world,
        registry,
        first,
        south,
        both,
    })
}

impl Two {
    /// An order its approver said yes to, written by `who`.
    async fn order(&self, who: &Ctx) -> Result<String> {
        let input = json!({ "partner": self.world.supplier });
        let order = self
            .registry
            .call(who, "purchase.create_order", input)
            .await?;
        let id = order["id"].as_str().expect("an id").to_string();
        let approved = format!(
            "OPTION IMPORT; UPDATE type::record('purchase_order', '{id}') SET state = 'approved'"
        );
        done(&self.world.handle, &approved).await?;
        Ok(id)
    }

    /// A request for quotation, open.
    async fn rfq(&self, who: &Ctx) -> Result<String> {
        let input = json!({ "product": "ACID", "qty": "2" });
        let rfq = self.registry.call(who, "purchase.add_rfq", input).await?;
        let at = json!({ "id": rfq["id"], "version": rfq["version"] });
        self.registry.call(who, "purchase.open_rfq", at).await?;
        Ok(rfq["id"].as_str().expect("an id").to_string())
    }
}

#[tokio::test]
async fn what_was_sent_is_its_document_s_company_s() -> Result<()> {
    let two = two().await?;
    let order = two.order(&two.south).await?;
    let rfq = two.rfq(&two.south).await?;
    let to = |id: &str| json!({ "id": id, "partner": two.world.supplier });
    let mut wrong = Vec::new();
    for (action, id) in [("purchase.send_order", &order), ("purchase.send_rfq", &rfq)] {
        let theirs = said(&two.registry, &two.first, action, &to(id), id).await;
        let nobodys = said(&two.registry, &two.first, action, &to("nobody"), "nobody").await;
        if theirs != nobodys {
            wrong.push(format!("{action}: {theirs}, and not {nobodys}"));
        }
        // Somebody of both sends it, working in the first company.
        let sent = two.registry.call(&two.both, action, to(id)).await?;
        let again = two.registry.call(&two.south, action, to(id)).await?;
        if sent["id"] != again["id"] {
            wrong.push(format!("{action}: sent twice, {sent} and {again}"));
        }
    }
    for (who, name, seen) in [
        (&two.first, "the first", vec![]),
        (&two.south, "south", vec!["order south", "rfq south"]),
        (&two.both, "both", vec!["order south", "rfq south"]),
    ] {
        let read = rows(&who.handle().company_read(), SENT).await?;
        if read != seen {
            wrong.push(format!("{name}'s session reads {read:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A workspace of the version before: what was sent has no company. The
/// upgrade gives each its document's, once.
#[tokio::test]
async fn what_was_sent_before_is_given_its_document_s_company() -> Result<()> {
    let two = two().await?;
    let handle = &two.world.handle;
    let order = two.order(&two.south).await?;
    let rfq = two.rfq(&two.south).await?;
    let own = two.order(&two.first).await?;
    let mut old = String::from(
        "REMOVE FIELD company ON purchase_sent;
         DEFINE TABLE OVERWRITE purchase_sent SCHEMAFULL PERMISSIONS FOR select FULL;",
    );
    for (kind, document) in [
        ("order", order.as_str()),
        ("rfq", &rfq),
        ("order", &own),
        ("rfq", "gone"),
    ] {
        old.push_str(&format!(
            "CREATE purchase_sent SET kind = '{kind}', document = '{document}', mail = 'one',
                 partner = type::record('partner', '{}'), address = 'buy@example.com';",
            two.world.supplier
        ));
    }
    old.push_str("UPDATE _schema_version:purchase SET version = 30, fingerprint = NONE;");
    done(handle, &old).await?;
    xlarge_module_purchase::migrate(handle).await?;
    let mut given: Vec<String> = rows(handle, SENT)
        .await?
        .iter()
        .map(|row| row.as_str().expect("words").to_string())
        .collect();
    given.sort();
    assert_eq!(given, ["order south", "order the", "rfq south", "rfq the"]);
    // The mark is still what a second ask gets back.
    let again = two
        .registry
        .call(&two.south, "purchase.send_order", json!({ "id": order }))
        .await?;
    assert_eq!(again["mail"], "one");
    Ok(())
}
