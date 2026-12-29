//! What was posted or printed belongs to the company of what it is about (spec
//! 189): the order printed, the record a letter is of, or the file it posts.

use std::sync::LazyLock;

use xlarge_module_documents::post::{self, Dispatch, Posting, Printing};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};

use crate::post::{PRINT_WIRED, WIRED};
use crate::rules::{World, ready};

/// Somebody of these companies and of no other, working in the first one named.
async fn member(db: &Db, store: &Store, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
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
    let who = Ctx::open(db, store, "acme", &grant.token).await?;
    let session = who.principal().session.clone().expect("a session");
    identity::set_current_company(handle, &session, &user.id, companies[0]).await?;
    Ctx::open(db, store, "acme", &grant.token).await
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
    first: Ctx,
    south: Ctx,
    both: Ctx,
}

/// Two companies, and a confirmed sales order of each.
async fn two() -> Result<Two> {
    LazyLock::force(&WIRED);
    LazyLock::force(&PRINT_WIRED);
    let world = ready().await?;
    xlarge_module_sales::migrate(&world.handle).await?;
    done(
        &world.handle,
        &format!(
            "CREATE company:south SET name = 'South';
             DEFINE TABLE IF NOT EXISTS product SCHEMALESS;
             CREATE product:visit SET sku = 'VISIT';
             FOR $one IN ['the', 'south'] {{
                 LET $order = type::record('sales_order', $one);
                 CREATE $order SET code = 'SIP-' + $one, company = type::record('company', $one),
                     partner = type::record('partner', '{}'), currency = 'TRY',
                     state = 'confirmed', created_by = type::record('app_user', '{}');
                 CREATE sales_order_line SET sales_order = $order, position = 1,
                     product = product:visit, description = 'Visit', qty = 2dec,
                     unit_price = 10dec, vat_code = 'KDV', vat_rate = 20dec;
             }};",
            world.partner,
            world.owner.principal().user,
        ),
    )
    .await?;
    let (db, store, handle) = (&world.db, &world.store, &world.handle);
    let first = member(db, store, handle, &["the"]).await?;
    let south = member(db, store, handle, &["south"]).await?;
    let both = member(db, store, handle, &["the", "south"]).await?;
    Ok(Two {
        world,
        first,
        south,
        both,
    })
}

impl Two {
    /// A letter of a file of the company worked in, about this or about nothing.
    async fn posted(&self, who: &Ctx, subject: Option<&str>) -> Result<Dispatch> {
        let file = files::attach(
            who.handle(),
            &self.world.store,
            &TenantId::parse("acme")?,
            &who.principal().user,
            NewAttachment {
                name: "letter.pdf",
                content_type: "application/pdf",
                bytes: b"%PDF-1.7 invoice".to_vec(),
                about: None,
                retention: Retention::Ordinary,
            },
        )
        .await?;
        let posting = Posting {
            file: file.id,
            invoice: None,
            name: "Acme".into(),
            line1: "Long Street 1".into(),
            line2: None,
            city: "Ankara".into(),
            postcode: None,
            country: "TR".into(),
            phone: None,
            service: "standard".into(),
            subject: subject.map(str::to_string),
        };
        post::post_letter(who, posting).await
    }

    async fn printed(&self, who: &Ctx, order: &str) -> Result<Dispatch> {
        let order = order.to_string();
        post::print_order(who, Printing { order }).await
    }

    /// Each dispatch as `kind company`, in the order they were sent.
    async fn companies(&self) -> Result<Vec<String>> {
        let mut response = self
            .world
            .handle
            .conn()
            .query(
                "SELECT VALUE string::concat(kind, ' ', record::id(company))
                 FROM dispatch ORDER BY id",
            )
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    }
}

#[tokio::test]
async fn what_was_sent_is_read_in_the_company_of_what_it_is_about() -> Result<()> {
    let two = two().await?;
    // Somebody of both, with the first company open: south's order, and a
    // letter about it.
    let print = two.printed(&two.both, "south").await?;
    let about = two.posted(&two.both, Some("sales_order:south")).await?;
    two.printed(&two.first, "the").await?;
    // About nothing but its file: the company the file was kept in.
    two.posted(&two.south, None).await?;
    // About words both companies use: a letter of each, sent for each.
    let ours = two.posted(&two.first, Some("Spring list")).await?;
    let theirs = two.posted(&two.south, Some("Spring list")).await?;
    assert_ne!(ours.id, theirs.id, "one was told the other's was sent");
    // A record its sender does not read says nothing about it.
    two.posted(&two.first, Some("sales_order:south")).await?;
    assert_eq!(
        two.companies().await?,
        [
            "print south",
            "letter south",
            "print the",
            "letter south",
            "letter the",
            "letter south",
            "letter the",
        ]
    );
    for (who, count) in [(&two.first, 3), (&two.south, 4), (&two.both, 7)] {
        let screen = post::screen(who.handle()).await?;
        assert_eq!(screen.dispatches.len(), count, "{}", who.principal().user);
    }
    // Sent once still: south is answered what was sent for its order.
    assert_eq!(two.printed(&two.south, "south").await?.id, print.id);
    let again = two.posted(&two.south, Some("sales_order:south")).await?;
    assert_eq!(again.id, about.id);
    Ok(())
}

/// A workspace of schema version 4: what was sent has no company.
#[tokio::test]
async fn what_was_sent_before_is_given_the_company_of_what_it_is_about() -> Result<()> {
    let two = two().await?;
    two.printed(&two.both, "south").await?;
    two.posted(&two.both, Some("sales_order:south")).await?;
    two.posted(&two.south, None).await?;
    // Words that name no record: the sender's only company, or the first.
    two.posted(&two.south, Some("Spring list")).await?;
    two.posted(&two.both, Some("Spring list")).await?;
    let handle = &two.world.handle;
    done(
        handle,
        "REMOVE FIELD company ON dispatch;
         DEFINE TABLE OVERWRITE dispatch SCHEMALESS PERMISSIONS FOR select FULL;
         UPDATE dispatch SET company = NONE;
         DEFINE TABLE OVERWRITE dispatch SCHEMAFULL PERMISSIONS FOR select FULL;
         UPDATE _schema_version:documents SET version = 4, fingerprint = NONE, backfill = NONE;",
    )
    .await?;
    xlarge_module_documents::migrate(handle).await?;
    let given = [
        "print south",
        "letter south",
        "letter south",
        "letter south",
        "letter the",
    ];
    assert_eq!(two.companies().await?, given);
    // A second start gives nothing again.
    let versions = "SELECT VALUE version FROM dispatch ORDER BY id";
    let read = async || -> Result<Vec<i64>> {
        let mut response = handle
            .conn()
            .query(versions)
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    };
    let before = read().await?;
    done(
        handle,
        "UPDATE _schema_version:documents SET fingerprint = NONE",
    )
    .await?;
    xlarge_module_documents::migrate(handle).await?;
    assert_eq!(read().await?, before);
    Ok(())
}

/// An upgrade from schema version 4 that is stopped after the tables changed
/// gives every dispatch its company when it starts again, and what was sent is
/// not sent a second time.
#[tokio::test]
async fn what_was_sent_survives_an_upgrade_that_was_stopped() -> Result<()> {
    let two = two().await?;
    let print = two.printed(&two.both, "south").await?;
    let letter = two.posted(&two.both, Some("sales_order:south")).await?;
    let own = two.printed(&two.first, "the").await?;
    let handle = &two.world.handle;
    done(
        handle,
        "REMOVE FIELD company ON dispatch;
         DEFINE TABLE OVERWRITE dispatch SCHEMALESS PERMISSIONS FOR select FULL;
         UPDATE dispatch SET company = NONE;
         DEFINE TABLE OVERWRITE dispatch SCHEMAFULL PERMISSIONS FOR select FULL;
         UPDATE _schema_version:documents SET version = 4, fingerprint = NONE, backfill = NONE;
         DEFINE EVENT stopped ON TABLE dispatch WHEN $event = 'UPDATE'
             THEN { THROW 'stopped' };",
    )
    .await?;
    let stopped = xlarge_module_documents::migrate(handle).await;
    assert!(stopped.is_err(), "it was stopped");
    done(handle, "REMOVE EVENT stopped ON TABLE dispatch").await?;
    for _ in 0..2 {
        xlarge_module_documents::migrate(handle).await?;
        assert_eq!(
            two.companies().await?,
            ["print south", "letter south", "print the"]
        );
    }
    assert_eq!(two.printed(&two.south, "south").await?.id, print.id);
    let again = two.posted(&two.south, Some("sales_order:south")).await?;
    assert_eq!(again.id, letter.id);
    assert_eq!(two.printed(&two.both, "the").await?.id, own.id);
    assert_eq!(two.companies().await?.len(), 3);
    Ok(())
}
