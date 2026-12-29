//! A dealer's order belongs to its sales order's company (spec 189): the
//! business's people read their own companies', the dealer's link every one.

use xlarge_module_dealers::model::{Caller, Held, NewOrder, Opening, OrderLine};
use xlarge_module_dealers::{cards, orders};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;

use crate::rules::{World, a_dealer, d, linked, ready};

/// Somebody of these companies and of no other, working in the first one named.
async fn member(db: &Db, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@acme.test", companies.join("-"));
    let user = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(handle, company, &user.id).await?;
    }
    let grant = identity::sign_in(handle, &email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn done(handle: &Handle, sql: &str) -> Result<()> {
    handle
        .conn()
        .query(sql)
        .await
        .and_then(|response| response.check())
        .map(|_| ())
        .map_err(AppError::from)
}

struct Two {
    world: World,
    dealer: String,
    caller: Caller,
    /// The machine acting for the dealer's link.
    door: Ctx,
}

/// A dealer with a limit of 1,000.00 and a product at 100.00 and its VAT, and
/// two sales orders of theirs, one of each company.
async fn two() -> Result<Two> {
    let world = ready().await?;
    let dealer = a_dealer(&world, Some("1000.00")).await?;
    let paper = Opening {
        product: "PAPER".into(),
        price: d("100.00"),
        vat: "KDV20".into(),
        version: 0,
    };
    cards::open(&world.owner, paper).await?;
    let (_, caller, door) = linked(&world, &dealer).await?;
    done(
        &world.handle,
        &format!(
            "CREATE company:south SET name = 'South';
             FOR $one IN ['the', 'south'] {{
                 CREATE type::record('sales_order', $one) SET
                     code = 'SIP-' + $one, company = type::record('company', $one),
                     partner = type::record('partner', '{}'), currency = 'TRY',
                     state = 'confirmed', created_by = type::record('app_user', '{}');
             }};",
            world.partner,
            world.owner.principal().user,
        ),
    )
    .await?;
    Ok(Two {
        world,
        dealer,
        caller,
        door,
    })
}

impl Two {
    /// An order of so many through the door, made into this sales order.
    async fn placed(&self, qty: &str, sales: &str) -> Result<Held> {
        let order = NewOrder {
            lines: vec![OrderLine {
                sku: "PAPER".into(),
                qty: d(qty),
            }],
            note: None,
            reference: None,
        };
        let held = orders::place(&self.door, &self.caller, order).await?;
        orders::made(&self.door, &self.caller, &held.id, sales).await
    }

    async fn companies(&self) -> Result<Vec<String>> {
        let mut response = self
            .world
            .handle
            .conn()
            .query("SELECT VALUE record::id(company) FROM dealer_order ORDER BY id")
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    }
}

#[tokio::test]
async fn a_dealer_s_order_is_read_in_its_sales_order_s_company() -> Result<()> {
    let two = two().await?;
    let ours = two.placed("1", "the").await?;
    let theirs = two.placed("2", "south").await?;
    assert_eq!(two.companies().await?, ["the", "south"]);
    let (db, handle) = (&two.world.db, &two.world.handle);
    for (companies, reads, owes) in [
        (&["the"][..], vec![&ours.id], "120"),
        (&["south"][..], vec![&theirs.id], "240"),
        (&["the", "south"][..], vec![&theirs.id, &ours.id], "360"),
    ] {
        let who = member(db, handle, companies).await?;
        let listed = orders::of_dealer(who.handle(), &two.dealer, Page::default()).await?;
        let listed: Vec<&String> = listed.rows.iter().map(|row| &row.id).collect();
        assert_eq!(listed, reads, "{companies:?}");
        let (owed, _) = orders::owed(&who, &two.dealer).await?;
        assert_eq!(owed, d(owes), "{companies:?}");
    }
    // The link has no company: it finds every order made through it, and the
    // limit counts them all.
    let found = orders::of_link(handle, &two.caller.link, Page::default()).await?;
    assert_eq!(found.rows.len(), 2);
    for id in [&ours.id, &theirs.id] {
        let one = orders::one(handle, &two.caller.link, id).await?;
        assert!(one.is_some(), "{id}");
    }
    let past = two.placed("6", "the").await.expect_err("past the limit");
    assert_eq!(past.code, "dealers.over_credit");
    Ok(())
}

/// A workspace of schema version 3: its orders have no company.
#[tokio::test]
async fn a_dealer_s_order_from_before_is_given_its_sales_order_s_company() -> Result<()> {
    let two = two().await?;
    two.placed("1", "south").await?;
    two.placed("1", "the").await?;
    let handle = &two.world.handle;
    done(
        handle,
        "REMOVE FIELD company ON dealer_order;
         DEFINE TABLE OVERWRITE dealer_order SCHEMALESS PERMISSIONS FOR select FULL;
         UPDATE dealer_order SET company = NONE;
         DEFINE TABLE OVERWRITE dealer_order SCHEMAFULL PERMISSIONS FOR select FULL;
         UPDATE _schema_version:dealers SET version = 3, fingerprint = NONE, backfill = NONE;",
    )
    .await?;
    xlarge_module_dealers::migrate(handle).await?;
    assert_eq!(two.companies().await?, ["south", "the"]);
    // A second start leaves what was given.
    done(
        handle,
        "UPDATE dealer_order SET company = company:the;
         UPDATE _schema_version:dealers SET fingerprint = NONE;",
    )
    .await?;
    xlarge_module_dealers::migrate(handle).await?;
    assert_eq!(two.companies().await?, ["the", "the"]);
    Ok(())
}

/// An upgrade from schema version 3 that is stopped after the tables changed
/// gives every order its company when it starts again.
#[tokio::test]
async fn a_dealer_s_orders_survive_an_upgrade_that_was_stopped() -> Result<()> {
    let two = two().await?;
    two.placed("1", "south").await?;
    two.placed("1", "the").await?;
    let handle = &two.world.handle;
    done(
        handle,
        "REMOVE FIELD company ON dealer_order;
         DEFINE TABLE OVERWRITE dealer_order SCHEMALESS PERMISSIONS FOR select FULL;
         UPDATE dealer_order SET company = NONE;
         DEFINE TABLE OVERWRITE dealer_order SCHEMAFULL PERMISSIONS FOR select FULL;
         UPDATE _schema_version:dealers SET version = 3, fingerprint = NONE, backfill = NONE;
         DEFINE EVENT stopped ON TABLE dealer_order WHEN $event = 'UPDATE'
             THEN { THROW 'stopped' };",
    )
    .await?;
    let stopped = xlarge_module_dealers::migrate(handle).await;
    assert!(stopped.is_err(), "it was stopped");
    done(handle, "REMOVE EVENT stopped ON TABLE dealer_order").await?;
    for _ in 0..2 {
        xlarge_module_dealers::migrate(handle).await?;
        assert_eq!(two.companies().await?, ["south", "the"]);
    }
    let found = orders::of_link(handle, &two.caller.link, Page::default()).await?;
    assert_eq!(found.rows.len(), 2);
    Ok(())
}
