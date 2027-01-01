//! A payment belongs to the company of what it pays (spec 189). Two companies,
//! one person in each, one in both and the server: every door of the module,
//! asked about the other company's payment by its id, its document, its link
//! and PayTR's order number.

use serde_json::{Value, json};
use xlarge_module_payment::engine;
use xlarge_module_payment::paytr_fake as fake;
use xlarge_platform::approval;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use crate::books;
use crate::iban_wall::{MAIN, SOUTH, account, issue};
use crate::secrets::{Ready, ready};

const PASSWORD: &str = "a long enough password";

/// What one company has: an invoice paid by transfer, another by PayTR, and
/// that one's order, which PayTR took money of twice.
struct Held {
    invoice: String,
    transfer: String,
    by_card: String,
    paytr: String,
    link: String,
    order: &'static str,
}

impl Held {
    /// Every word that would say this company's payments were shown.
    fn words(&self) -> [&str; 4] {
        [&self.transfer, &self.paytr, &self.link, self.order]
    }
}

struct World {
    ready: Ready,
    registry: Registry,
    /// In `the`, the workspace's first company, and in no other.
    first: Ctx,
    /// In `south` and in no other.
    south: Ctx,
    /// In both, working in `the`.
    both: Ctx,
    server: Ctx,
    of_first: Held,
    of_south: Held,
}

async fn member(ready: &Ready, role: Role, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}-{}@acme.test", companies.join("-"), role.as_str());
    let user = identity::create_user(
        &ready.handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(&ready.handle, company, &user.id).await?;
    }
    let grant = identity::sign_in(&ready.handle, &email, PASSWORD).await?;
    // Works in the first one named, not the first by its id.
    ready
        .handle
        .conn()
        .query(
            "UPDATE session SET current_company = type::record('company', $company)
             WHERE user = type::record('app_user', $user)",
        )
        .bind(("company", companies[0].to_string()))
        .bind(("user", user.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ctx::open(&ready.db, &Store::in_memory(), "acme", &grant.token).await
}

async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    let mut response = handle.conn().query(sql).await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn held(
    registry: &Registry,
    who: &Ctx,
    server: &Handle,
    order: &'static str,
) -> Result<Held> {
    let invoice = issue(who, server).await?;
    let by_card = issue(who, server).await?;
    let open = async |provider: &str, invoice: &str| {
        registry
            .call(
                who,
                "payment.open_link",
                json!({ "provider": provider, "documentKind": "invoice", "documentId": invoice }),
            )
            .await
            .map(|opened| opened["id"].as_str().expect("an id").to_string())
    };
    let transfer = open("transfer", &invoice).await?;
    let paytr = open("paytr", &by_card).await?;
    rows(
        server,
        &format!(
            "CREATE type::record('payment_try', '{order}') SET state = 'paid', test = true,
                 payment = type::record('payment_transaction', '{paytr}'),
                 unplaced = 'payment.paytr_paid_twice'"
        ),
    )
    .await?;
    let link = engine::opened(who, &paytr).await?.link;
    Ok(Held {
        invoice,
        transfer,
        by_card,
        paytr,
        link,
        order,
    })
}

async fn world() -> Result<World> {
    let ready = ready().await?;
    xlarge_module_bank::migrate(&ready.handle).await?;
    // The books both companies issue from.
    books::one_invoice(&ready.db, "acme", &ready.owner, &ready.handle).await?;
    rows(
        &ready.handle,
        "CREATE type::record('company', 'south') SET name = 'South'",
    )
    .await?;
    account(&ready.handle, "the", MAIN).await?;
    account(&ready.handle, "south", SOUTH).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_payment::actions::definitions())?;
    registry.about(xlarge_module_payment::actions::SUBJECTS)?;
    registry.say_write_companies(&xlarge_module_payment::actions::COMPANIES)?;
    let first = member(&ready, Role::Owner, &["the"]).await?;
    let south = member(&ready, Role::Owner, &["south"]).await?;
    let both = member(&ready, Role::Owner, &["the", "south"]).await?;
    let server = Ctx::system(&ready.db, &Store::in_memory(), "acme").await?;
    let transfer = |iban: &str, version: i64| {
        json!({ "kind": "transfer", "enabled": true, "currency": "TRY",
                "iban": iban, "version": version })
    };
    registry
        .call(&first, "payment.save", transfer(MAIN, 0))
        .await?;
    registry
        .call(&south, "payment.save", transfer(SOUTH, 1))
        .await?;
    registry
        .call(
            &first,
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "version": 0, "storeNumber": fake::STORE,
                    "apiKey": fake::KEY, "merchantSalt": fake::SALT }),
        )
        .await?;
    let of_first = held(&registry, &first, &ready.handle, "ORDERFIRST").await?;
    let of_south = held(&registry, &south, &ready.handle, "ORDERSOUTH").await?;
    Ok(World {
        ready,
        registry,
        first,
        south,
        both,
        server,
        of_first,
        of_south,
    })
}

impl World {
    /// What an answer says, its refusal included, with what was asked about
    /// taken out: two that read the same tell the asker the same.
    async fn said(&self, who: &Ctx, action: &str, input: &Value, about: &str) -> String {
        let words = match self.registry.call(who, action, input.clone()).await {
            Ok(answer) => answer.to_string(),
            Err(err) => format!(
                "{} {} {:?} {:?}",
                err.status, err.code, err.field, err.params
            ),
        };
        words.replace(about, "*")
    }

    /// Everything the two tables hold, to see that a refused write left it.
    async fn everything(&self) -> Result<Vec<Value>> {
        rows(
            &self.ready.handle,
            "RETURN array::concat(
                 (SELECT * FROM payment_transaction ORDER BY id),
                 (SELECT * FROM payment_try ORDER BY id)).map(|$row| <string> $row)",
        )
        .await
    }
}

/// The lists, the counts beside them and the document's own link.
#[tokio::test]
async fn every_read_shows_the_payments_of_the_reader_s_companies_only() -> Result<()> {
    let world = world().await?;
    let mut wrong = Vec::new();
    for (who, own, other) in [
        (&world.first, &world.of_first, &world.of_south),
        (&world.south, &world.of_south, &world.of_first),
    ] {
        for (action, input) in [
            ("payment.settings", json!({})),
            ("payment.refundable", json!({})),
            ("payment.to_deal_with", json!({})),
            ("payment.to_deal_with", json!({ "search": other.order })),
            (
                "payment.for_document",
                json!({ "documentKind": "invoice", "documentId": other.by_card }),
            ),
            (
                "payment.for_document",
                json!({ "documentKind": "invoice", "documentId": other.invoice }),
            ),
        ] {
            let text = world.said(who, action, &input, "nothing").await;
            for word in other.words() {
                if text.contains(word) {
                    wrong.push(format!("{action} shows {word}: {text}"));
                }
            }
        }
        let settings = world
            .registry
            .call(who, "payment.settings", json!({}))
            .await?;
        assert_eq!(
            settings["lookAt"].as_array().map(Vec::len),
            Some(1),
            "{settings}"
        );
        assert_eq!(settings["lookAt"][0]["order"], own.order);
        let mine = world
            .registry
            .call(
                who,
                "payment.for_document",
                json!({ "documentKind": "invoice", "documentId": own.by_card }),
            )
            .await?;
        assert_eq!(mine[0]["link"], own.link, "{mine}");
        // The person's own session, as the assistant and a script read by.
        for table in ["payment_transaction", "card_charge"] {
            let seen = rows(
                &who.handle().company_read(),
                &format!("SELECT record::id(id) AS id FROM {table}"),
            )
            .await?;
            let text = json!(seen).to_string();
            for word in other.words() {
                if text.contains(word) {
                    wrong.push(format!("{table} shows {word}: {text}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for who in [&world.both, &world.server] {
        let settings = world
            .registry
            .call(who, "payment.settings", json!({}))
            .await?;
        assert_eq!(
            settings["lookAt"].as_array().map(Vec::len),
            Some(2),
            "{settings}"
        );
    }
    Ok(())
}

/// Each write of the module that names a payment, by every name it takes,
/// is refused as for one that is not there, and moves nothing.
#[tokio::test]
async fn another_company_s_payment_is_refused_as_one_that_is_not_there() -> Result<()> {
    let world = world().await?;
    let none = "01NOTHERE";
    let mut wrong = Vec::new();
    for (who, other) in [
        (&world.first, &world.of_south),
        (&world.south, &world.of_first),
    ] {
        let before = world.everything().await?;
        for (action, name, about, rest) in [
            ("payment.confirm", "id", other.transfer.as_str(), json!({})),
            (
                "payment.refund",
                "id",
                other.transfer.as_str(),
                json!({ "amountKurus": 100 }),
            ),
            (
                "payment.refund",
                "id",
                other.paytr.as_str(),
                json!({ "amountKurus": 100 }),
            ),
            (
                "payment.iyzico_webhook",
                "conversationId",
                other.paytr.as_str(),
                json!({ "status": "SUCCESS", "paymentId": "1", "token": "t", "signature": "s" }),
            ),
            ("payment.dealt_with", "order", other.order, json!({})),
            (
                "payment.open_link",
                "documentId",
                other.invoice.as_str(),
                json!({ "provider": "transfer", "documentKind": "invoice" }),
            ),
            (
                "payment.open_paytr_link",
                "id",
                other.by_card.as_str(),
                json!({}),
            ),
        ] {
            let mut theirs = rest.clone();
            theirs[name] = json!(about);
            let mut nobodys = rest;
            nobodys[name] = json!(none);
            let theirs = world.said(who, action, &theirs, about).await;
            let nobodys = world.said(who, action, &nobodys, none).await;
            if theirs != nobodys {
                wrong.push(format!("{action} {name}: {theirs}, and not {nobodys}"));
            }
        }
        for read in [
            engine::notice(who, &other.transfer).await.map(|_| ()),
            engine::collect(who, &other.transfer).await.map(|_| ()),
        ] {
            if read.err().map(|err| err.code) != Some("payment.cannot_move".into()) {
                wrong.push(format!(
                    "the notice or the collection of {}",
                    other.transfer
                ));
            }
        }
        assert_eq!(before, world.everything().await?);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The people of the company, somebody of both and the server do all of it;
/// the payer's page and PayTR's notice carry no person and find each payment.
#[tokio::test]
async fn its_own_people_the_payer_and_the_server_find_every_payment() -> Result<()> {
    let world = world().await?;
    for (own, seller, iban) in [
        (&world.of_first, "acme", MAIN),
        (&world.of_south, "South", SOUTH),
    ] {
        let page = engine::pay_page(&world.server, &own.link).await?;
        assert_eq!(page.seller.as_deref(), Some(seller));
        assert_eq!(
            engine::notice(&world.server, &own.transfer).await?.iban,
            iban
        );
    }
    let told = engine::paytr_told(&world.server, &fake::paid("ORDERSOUTH", 60_000)).await?;
    assert_eq!(told.attempt.id, world.of_south.paytr);
    let theirs = json!({ "id": world.of_south.transfer });
    let confirmed = world
        .registry
        .call(&world.south, "payment.confirm", theirs)
        .await?;
    assert_eq!(confirmed["state"], "done");
    // Somebody of both, working in the first company.
    let back = json!({ "id": world.of_south.transfer, "amountKurus": 100 });
    let refunded = world
        .registry
        .call(&world.both, "payment.refund", back)
        .await?;
    assert_eq!(refunded["refundedKurus"], 100);
    let order = json!({ "order": world.of_south.order });
    world
        .registry
        .call(&world.both, "payment.dealt_with", order)
        .await?;
    let shown = world
        .registry
        .call(&world.south, "payment.settings", json!({}))
        .await?;
    assert_eq!(shown["dealtWith"][0]["order"], world.of_south.order);
    let shown = world
        .registry
        .call(&world.first, "payment.settings", json!({}))
        .await?;
    assert_eq!(shown["dealtWith"], json!([]), "{shown}");
    // The invoice's own money still adds up in its company, and only there.
    let paid = xlarge_module_invoice::published::invoice_to_pay(
        world.south.handle(),
        &world.of_south.invoice,
    )
    .await?;
    assert_eq!(paid.open, rust_decimal::Decimal::ONE);
    Ok(())
}

/// A charge on a stored card names no document: it is the company's it was
/// made in, and its key answers nobody else's charge.
#[tokio::test]
async fn a_charge_is_the_company_s_it_was_made_in() -> Result<()> {
    crate::cards::wired();
    let world = world().await?;
    let card = world
        .registry
        .call(
            &world.first,
            "payment.store_card",
            json!({ "provider": "iyzico", "cardNumber": "4111111111111111", "holder": "Ada",
                    "expireMonth": "12", "expireYear": "2030", "cvc": "123" }),
        )
        .await?;
    let charge = |key: Option<&str>| {
        json!({ "card": card["id"], "amountKurus": 12345, "currency": "TRY",
                "description": "A coffee", "idempotencyKey": key })
    };
    for key in [None, Some("once")] {
        world
            .registry
            .call(&world.first, "payment.charge_card", charge(key))
            .await?;
    }
    // Somebody of both asks again with the first company's key.
    let again = world
        .registry
        .call(&world.both, "payment.charge_card", charge(Some("once")))
        .await?;
    assert_eq!(again["reference"], "pay-1");
    world
        .registry
        .call(&world.south, "payment.charge_card", charge(None))
        .await?;
    let count = async |who: &Ctx| {
        rows(&who.handle().company_read(), "SELECT id FROM card_charge")
            .await
            .map(|rows| rows.len())
    };
    assert_eq!(count(&world.first).await?, 2);
    assert_eq!(count(&world.south).await?, 1);
    let taken = world
        .registry
        .call(&world.south, "payment.charge_card", charge(Some("once")))
        .await;
    assert!(taken.is_err(), "another company's charge was answered");
    Ok(())
}

/// A cart and a course are nobody's company's until they are paid for. A second
/// company that begins to pay one is told a payment is there, and not whose.
#[tokio::test]
async fn a_cart_another_company_is_paid_for_is_refused_in_words() -> Result<()> {
    let world = world().await?;
    for kind in ["cart", "course"] {
        let begin = async |who: &Ctx| {
            engine::begin(who, "transfer", kind, "one-of-the-shop", 100, "TRY").await
        };
        let first = begin(&world.first).await?;
        let refused = begin(&world.south).await.expect_err("already begun");
        assert_eq!(
            (refused.code.as_str(), refused.status),
            ("payment.already_started", 409)
        );
        assert!(refused.params.is_empty(), "{:?}", refused.params);
        assert_eq!(begin(&world.both).await?.id, first.id);
    }
    Ok(())
}

/// A second person's yes about a payment is asked in the payment's company.
/// Somebody who is not in it is told the payment is not there, and nobody is
/// asked.
#[tokio::test]
async fn a_request_about_a_payment_waits_in_its_company() -> Result<()> {
    let world = world().await?;
    let handle = &world.ready.handle;
    member(&world.ready, Role::Manager, &["the"]).await?;
    member(&world.ready, Role::Manager, &["south"]).await?;
    let own = &world.of_south;
    for (action, input, code) in [
        (
            "payment.confirm",
            json!({ "id": own.transfer }),
            "payment.cannot_move",
        ),
        (
            "payment.refund",
            json!({ "id": own.transfer, "amountKurus": 100 }),
            "payment.cannot_move",
        ),
        (
            "payment.dealt_with",
            json!({ "order": own.order }),
            "payment.nothing_to_deal_with",
        ),
        (
            "payment.open_paytr_link",
            json!({ "id": own.by_card }),
            "sales.quote_not_found",
        ),
    ] {
        let subject = format!("action:{action}");
        approval::ensure_default_policy(handle, &subject, &["manager"]).await?;
        let refused = world
            .registry
            .call(&world.first, action, input.clone())
            .await
            .expect_err("another company's payment");
        assert_eq!(refused.code, code, "{action}");
        assert!(approval::waiting_under(handle, &subject).await?.is_empty());
        for who in [&world.south, &world.both] {
            world.registry.call(who, action, input.clone()).await?;
        }
        let asked = approval::waiting_under_with_company(handle, &subject).await?;
        let asked: Vec<&str> = asked.iter().map(|row| row.company.as_str()).collect();
        assert_eq!(asked, ["south", "south"], "{action}");
    }
    Ok(())
}

/// A workspace of the version before: its payments have no company. The
/// upgrade gives each its document's, once.
#[tokio::test]
async fn a_payment_from_before_is_given_its_document_s_company() -> Result<()> {
    let world = world().await?;
    let handle = &world.ready.handle;
    let companies = "SELECT VALUE string::concat(document_kind, ' ', record::id(company), ' ',
                         <string> version)
                     FROM payment_transaction ORDER BY document_kind, company, version";
    rows(
        handle,
        "DEFINE TABLE IF NOT EXISTS pos_sale SCHEMALESS;
         DEFINE TABLE IF NOT EXISTS pos_guest_order SCHEMALESS;
         DEFINE TABLE IF NOT EXISTS pos_till SCHEMALESS;
         CREATE pos_till:south SET company = company:south;
         CREATE pos_sale:one SET company = company:south;
         CREATE pos_guest_order:kiosk SET till = pos_till:south;
         CREATE quote:south CONTENT { company: company:south } RETURN NONE;",
    )
    .await
    .ok();
    Box::pin(before(handle)).await?;
    xlarge_module_payment::migrate(handle).await?;
    let given = rows(handle, companies).await?;
    assert_eq!(
        given,
        [
            "cart south 2",
            "cart south 2",
            "cart the 2",
            "credit the 2",
            "invoice south 2",
            "invoice south 2",
            "invoice the 2",
            "invoice the 2",
            "quote the 2",
        ]
    );
    let charged = rows(handle, "SELECT VALUE record::id(company) FROM card_charge").await?;
    assert_eq!(charged, ["the"]);
    let shown = world
        .registry
        .call(&world.first, "payment.settings", json!({}))
        .await?;
    assert_eq!(shown["lookAt"][0]["order"], world.of_first.order);
    // Nothing more to give: the same file again changes nothing.
    rows(
        handle,
        "UPDATE _schema_version:payment SET fingerprint = NONE",
    )
    .await?;
    xlarge_module_payment::migrate(handle).await?;
    assert_eq!(rows(handle, companies).await?, given);
    Ok(())
}

/// The two tables as version 14 defined them, with rows of its time.
async fn before(handle: &Handle) -> Result<()> {
    let mut paid = String::new();
    for (kind, document) in [
        ("cart", "a-shop-cart"),
        ("cart", "pos-sale:one"),
        ("cart", "pos-sale:kiosk"),
        ("credit", "credits"),
        ("quote", "gone"),
    ] {
        paid.push_str(&format!(
            "CREATE payment_transaction SET amount_kurus = 100, currency = 'TRY',
                 provider = 'demo', document_kind = '{kind}', document_id = '{document}',
                 link = 'link-{document}';"
        ));
    }
    handle
        .conn()
        .query(format!(
            "REMOVE FIELD company ON payment_transaction;
             REMOVE FIELD company ON card_charge;
             DEFINE TABLE OVERWRITE payment_transaction SCHEMALESS PERMISSIONS FOR select FULL;
             DEFINE EVENT OVERWRITE payment_transaction_version_moves ON TABLE payment_transaction
                 WHEN false THEN {{}};
             UPDATE payment_transaction SET company = NONE, version = 1;
             DEFINE TABLE OVERWRITE payment_transaction SCHEMAFULL PERMISSIONS FOR select FULL;
             {paid}
             CREATE card_charge SET card = stored_card:one, provider = 'iyzico', reference = 'r',
                 state = 'success', amount_kurus = 5, currency = 'TRY',
                 created_by = app_user:one;
             UPDATE _schema_version:payment SET version = 14, fingerprint = NONE;"
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

#[tokio::test]
async fn only_the_charges_company_can_close_its_review() -> Result<()> {
    let world = world().await?;
    world
        .ready
        .handle
        .guarded(
            "CREATE card_charge:unanswered SET company=company:south,
        card=stored_card:gone,provider='iyzico',amount_kurus=1000,currency='TRY',
        reference='old',state='review',created_by=type::record('app_user',$by)",
        )
        .bind("by", &world.south.principal().user)
        .run()
        .await?;
    let close = |who| {
        world
            .registry
            .call(who, "payment.dealt_with", json!({"order":"unanswered"}))
    };
    assert_eq!(
        close(&world.first).await.unwrap_err().code,
        "payment.nothing_to_deal_with"
    );
    close(&world.south).await?;
    assert!(
        !engine::look_at(&world.south)
            .await?
            .iter()
            .any(|p| p.order == "unanswered")
    );
    Ok(())
}
