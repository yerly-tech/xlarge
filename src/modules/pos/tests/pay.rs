//! A pay link at the till (spec 178). The payment module's Demo is scripted.
//! Nothing here opens a socket. The double below is kept in step with
//! `src/apps/server/src/pos_pay_port.rs`: both open the provider the workspace
//! has on. Demo only while a trial is open.

use std::future::Future;
use std::pin::Pin;

use surrealdb::types::SurrealValue;
use xlarge_module_payment::engine::{self, Step};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::published::{self, Opened};
use xlarge_module_payment::settings;
use xlarge_module_pos::model::PayAsk;
use xlarge_module_pos::pay::{self, OnlinePay, PayAnswer};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Guarded;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity;
use xlarge_platform::plan::{self, Draft};

use crate::rules::{World, a_sale_of, code, d, on_the_shelf, ready};

fn trial() -> Draft {
    Draft {
        plan: "standart".into(),
        paid_until: None,
        kept_app: None,
        grandfathered: false,
        trial_started: Some("2026-01-01".into()),
        trial_ends: Some("2099-01-01".into()),
        language: Some("en".into()),
        readonly_until: None,
        warned_23: false,
        warned_28: false,
    }
}

fn answer(opened: Opened) -> PayAnswer {
    PayAnswer {
        payment: opened.id,
        link: opened.link,
        state: opened.state,
        amount_kurus: opened.amount_kurus,
    }
}

struct DemoLink;

impl OnlinePay for DemoLink {
    fn available<'a>(
        &'a self,
        ctx: &'a Ctx,
        currency: &'a str,
        amount: i64,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async move {
            Ok(!published::methods(ctx, "", currency, amount, false)
                .await?
                .is_empty())
        })
    }

    fn require_payment<'a>(&self, write: Guarded<'a>, payment: &str) -> Guarded<'a> {
        published::require_payment(write, payment, false)
    }

    fn open<'a>(
        &'a self,
        ctx: &'a Ctx,
        company: &'a str,
        sale: &'a str,
        amount_kurus: i64,
        currency: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>> {
        Box::pin(async move {
            let seen = published::till_page(
                ctx,
                company,
                pay::PAYMENT_KIND,
                &pay::document_ref(sale),
                amount_kurus,
                currency,
            )
            .await
            .map_err(|why| {
                if why.code == "payment.no_method" {
                    AppError::new("pos.pay_off")
                } else {
                    why
                }
            })?;
            Ok(answer(seen))
        })
    }

    fn read<'a>(
        &'a self,
        ctx: &'a Ctx,
        payment: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>> {
        Box::pin(async move { Ok(answer(published::opened(ctx, payment).await?)) })
    }

    fn pull<'a>(
        &'a self,
        ctx: &'a Ctx,
        payment: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PayAnswer>> + Send + 'a>> {
        Box::pin(async move {
            let current = published::opened(ctx, payment).await?;
            if current.provider == "demo" && current.state == "pending" {
                published::collect(ctx, payment).await?;
            }
            Ok(answer(published::opened(ctx, payment).await?))
        })
    }
}

static DEMO: DemoLink = DemoLink;

struct ClearScript;

impl Drop for ClearScript {
    fn drop(&mut self) {
        engine::clear_script();
    }
}

/// One scripted Demo test at a time: the answer queue is one for the whole
/// process, so a test clearing it would take another's answer. The gate is
/// held outside the runtime, never across an `.await`.
fn one_script_at_a_time(test: impl Future<Output = Result<()>>) -> Result<()> {
    static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _hold = GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(test);
    engine::clear_script();
    ran
}

#[derive(Debug, SurrealValue)]
struct Attempt {
    payment: String,
    state: String,
    amount_kurus: i64,
    link: String,
    document_kind: String,
    document_id: String,
}

async fn attempt(handle: &Handle, sale: &str) -> Result<Attempt> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS payment, state, amount_kurus, link,
                    document_kind, document_id
             FROM payment_transaction WHERE document_id = $document",
        )
        .bind(("document", pay::document_ref(sale)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Attempt> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::new("pos.pay_none"))
}

async fn clerk(world: &World) -> Result<Ctx> {
    let grant =
        identity::sign_in(&world.handle, "clerk@example.com", "a long enough password").await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await
}

async fn owner(world: &World) -> Result<Ctx> {
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await
}

/// The payment is the till's company's, whichever one the clerk works in.
#[test]
fn a_pay_link_is_in_the_sale_s_company() -> Result<()> {
    one_script_at_a_time(async {
        let world = ready().await?;
        let forever = Some("for a test".into());
        xlarge_platform::entitlement::grant(&world.db, "acme", "payment", forever, None).await?;
        xlarge_module_payment::migrate(&world.handle).await?;
        plan::keep(&world.db, "acme", trial()).await?;
        let on = serde_json::json!({ "kind": "demo", "enabled": true, "version": 0 });
        let on = serde_json::from_value(on).expect("a provider");
        settings::save(&owner(&world).await?, on).await?;
        pay::wire(&DEMO);
        let draft = a_sale_of(&world, "1").await?;
        let sale = draft.row.id.clone();
        world
            .handle
            .conn()
            .query(
                "CREATE company:south SET name = 'South';
                 UPDATE type::record('pos_sale', $sale) SET
                     company = company:south, version = version + 1;",
            )
            .bind(("sale", sale.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        let user = identity::get_user(&world.handle, "clerk@example.com").await?;
        for company in ["the", "south"] {
            identity::add_company_member(&world.handle, company, &user.id).await?;
        }
        pay::open(&clerk(&world).await?, &sale).await?;
        let mut response = world
            .handle
            .conn()
            .query("SELECT VALUE record::id(company) FROM payment_transaction")
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert_eq!(companies, ["south"]);
        Ok(())
    })
}

#[test]
fn a_pay_link_closes_the_sale_only_when_paid() -> Result<()> {
    one_script_at_a_time(a_pay_link_closes_the_sale_only_when_paid_run())
}

async fn a_pay_link_closes_the_sale_only_when_paid_run() -> Result<()> {
    engine::clear_script();
    let _cleared = ClearScript;
    let world = ready().await?;
    xlarge_platform::entitlement::grant(
        &world.db,
        "acme",
        "payment",
        Some("for a test".into()),
        None,
    )
    .await?;
    xlarge_module_payment::migrate(&world.handle).await?;
    let owner = owner(&world).await?;
    let clerk = clerk(&world).await?;
    plan::keep(&world.db, "acme", trial()).await?;
    settings::save(
        &owner,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    pay::wire(&DEMO);

    let draft = a_sale_of(&world, "1").await?;
    crate::rules::sale_buttons(&world.clerk, &draft.row.id, &[("open_pay_link", false)]).await?;
    crate::rules::sale_buttons(
        &clerk,
        &draft.row.id,
        &[("open_pay_link", true), ("settle_pay", false)],
    )
    .await?;
    assert_eq!(draft.due, d("120.00"));
    let opened = pay::open(&clerk, &draft.row.id).await?;
    assert!(opened.draft);
    assert!(opened.pay_open);
    assert!(opened.pay_link.is_empty());
    assert!(opened.pay_qr.is_empty());
    let tx = attempt(&world.handle, &draft.row.id).await?;
    assert_eq!(tx.state, "pending");
    assert_eq!(tx.amount_kurus, 12_000);
    assert!(!tx.link.is_empty());
    assert_eq!(tx.document_kind, "cart");
    assert_eq!(tx.document_id, pay::document_ref(&draft.row.id));
    assert_eq!(on_the_shelf(&world.handle).await?, d("5"));

    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let cancelled = pay::settle(
        &clerk,
        PayAsk {
            id: draft.row.id.clone(),
            version: opened.row.version,
        },
    )
    .await
    .expect_err("a failed link");
    assert_eq!(code(&cancelled), "pos.pay_cancelled");
    let still = xlarge_module_pos::counter::sale(&clerk, &draft.row.id).await?;
    assert!(still.draft);
    assert!(!still.pay_open);
    crate::rules::sale_buttons(&clerk, &draft.row.id, &[("settle_pay", false)]).await?;
    assert!(still.pay_link.is_empty());
    assert_eq!(on_the_shelf(&world.handle).await?, d("5"));

    engine::clear_script();
    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    let again = pay::open(&clerk, &draft.row.id).await?;
    assert!(again.draft);
    let paid = pay::settle(
        &clerk,
        PayAsk {
            id: draft.row.id.clone(),
            version: again.row.version,
        },
    )
    .await?;
    assert_eq!(paid.row.state, "completed");
    assert!(!paid.pay_open);
    assert_eq!(paid.row.card, Some(d("120.00")));
    assert_eq!(on_the_shelf(&world.handle).await?, d("4"));
    let repeated = pay::settle(
        &clerk,
        PayAsk {
            id: paid.row.id.clone(),
            version: paid.row.version,
        },
    )
    .await?;
    assert_eq!(repeated.row.state, "completed");
    assert_eq!(on_the_shelf(&world.handle).await?, d("4"));

    let second = a_sale_of(&world, "1").await?;
    engine::clear_script();
    let waiting = pay::open(&clerk, &second.row.id).await?;
    assert!(waiting.draft);
    engine::clear_script();
    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    world
        .handle
        .guarded(
            "UPDATE pos_pay_link SET expires_at = <datetime>'2026-10-13T08:00:00Z'
             WHERE sale = type::record('pos_sale', $sale);",
        )
        .bind("sale", second.row.id.clone())
        .run()
        .await?;
    let expired = pay::settle(
        &clerk,
        PayAsk {
            id: second.row.id.clone(),
            version: waiting.row.version,
        },
    )
    .await
    .expect_err("an expired link");
    assert_eq!(code(&expired), "pos.pay_expired");
    let left = xlarge_module_pos::counter::sale(&clerk, &second.row.id).await?;
    assert!(left.draft);
    assert!(!left.pay_open);
    crate::rules::sale_buttons(&clerk, &second.row.id, &[("settle_pay", true)]).await?;
    assert_eq!(engine::scripted(), 1);
    assert_eq!(on_the_shelf(&world.handle).await?, d("4"));
    engine::clear_script();
    Ok(())
}

/// A kiosk guest pays by the same pay link the till uses. The order still
/// waits for staff. Accepting it hangs that link on the sale.
#[test]
fn a_kiosk_pay_link_waits_for_staff() -> Result<()> {
    one_script_at_a_time(a_kiosk_pay_link_waits_for_staff_run())
}

async fn a_kiosk_pay_link_waits_for_staff_run() -> Result<()> {
    use xlarge_module_pos::model::{GuestDecide, GuestLine, KioskAsk};
    use xlarge_module_pos::{published, restaurant};

    engine::clear_script();
    let _cleared = ClearScript;
    let world = ready().await?;
    xlarge_platform::entitlement::grant(
        &world.db,
        "acme",
        "payment",
        Some("for a test".into()),
        None,
    )
    .await?;
    xlarge_module_payment::migrate(&world.handle).await?;
    let owner = owner(&world).await?;
    plan::keep(&world.db, "acme", trial()).await?;
    settings::save(
        &owner,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    pay::wire(&DEMO);

    let kiosk = restaurant::open_kiosk(&world.handle, &world.till).await?;
    let ticket = published::kiosk_order(
        &owner,
        &kiosk.code,
        KioskAsk {
            lines: vec![GuestLine {
                sku: "PAPER".into(),
                qty: d("1"),
                course: None,
            }],
            note: None,
            service: "take_away".into(),
            pay: "link".into(),
        },
    )
    .await?;
    assert_eq!(ticket.order.order_number.as_deref(), Some("1"));
    assert_eq!(ticket.order.pay_how.as_deref(), Some("link"));
    assert_eq!(ticket.order.amount_kurus, Some(12_000));
    let link = ticket.order.link.clone().expect("a pay link");
    assert!(!link.is_empty());
    assert!(ticket.qr.contains("<svg"), "the guest is shown the QR");
    assert!(ticket.order.table.is_empty());
    let tx = attempt(&world.handle, &ticket.order.id).await?;
    assert_eq!(tx.state, "pending");
    assert_eq!(tx.amount_kurus, 12_000);
    assert_eq!(tx.link, link);
    assert_eq!(tx.document_id, pay::document_ref(&ticket.order.id));
    assert_eq!(on_the_shelf(&world.handle).await?, d("5"));

    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    xlarge_module_payment::published::collect(&owner, &tx.payment).await?;
    let stopped = xlarge_platform::db::stopped_after(
        |body| body.contains("state = 'accepted'"),
        restaurant::accept_guest_order(
            &owner,
            GuestDecide {
                id: ticket.order.id.clone(),
                version: ticket.order.version,
            },
        ),
    )
    .await;
    assert!(stopped.is_none());
    let mut sales = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM pos_sale WHERE kiosk_number = '1'")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = sales.take(0).map_err(AppError::from)?;
    assert_eq!(ids.len(), 1);
    let sale = xlarge_module_pos::counter::sale(&owner, &ids[0]).await?;
    assert!(sale.row.table.is_none());
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT link, amount_kurus, state, payment FROM pos_pay_link
             WHERE sale = type::record('pos_sale', $sale)",
        )
        .bind(("sale", sale.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<HeldLink> = response.take(0).map_err(AppError::from)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].link, link);
    assert_eq!(rows[0].amount_kurus, 12_000);
    assert_eq!(rows[0].state, "open");
    assert_eq!(rows[0].payment, tx.payment);
    let paid = pay::settle(
        &owner,
        PayAsk {
            id: sale.row.id,
            version: sale.row.version,
        },
    )
    .await?;
    assert_eq!(paid.row.state, "completed");
    assert_eq!(paid.row.card, Some(d("120")));
    Ok(())
}

#[derive(Debug, SurrealValue)]
struct HeldLink {
    link: String,
    amount_kurus: i64,
    state: String,
    payment: String,
}

/// A draft with an open or expired pay link is held: the guest is paying the
/// amount the link was opened for. Adding or removing a line, a discount, a
/// tip and a split bill each answer `pos.pay_open`; nothing on the sale moves.
/// Once the link is cancelled they work again.
#[test]
fn a_draft_under_an_open_pay_link_is_not_changed() -> Result<()> {
    one_script_at_a_time(a_draft_under_an_open_pay_link_is_not_changed_run())
}

async fn a_draft_under_an_open_pay_link_is_not_changed_run() -> Result<()> {
    use xlarge_module_pos::counter;
    use xlarge_module_pos::model::{
        Discounting, LineGone, NewLine, Splitting, TillChange, Tipping,
    };
    use xlarge_module_pos::restaurant;

    engine::clear_script();
    let _cleared = ClearScript;
    let world = ready().await?;
    xlarge_platform::entitlement::grant(
        &world.db,
        "acme",
        "payment",
        Some("for a test".into()),
        None,
    )
    .await?;
    xlarge_module_payment::migrate(&world.handle).await?;
    let owner = owner(&world).await?;
    let clerk = clerk(&world).await?;
    plan::keep(&world.db, "acme", trial()).await?;
    settings::save(
        &owner,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    pay::wire(&DEMO);
    // The cashier may give ten per cent at once, so the discount is written,
    // not asked of a manager.
    let till = counter::till(&world.handle, &world.till).await?;
    counter::change_till(
        &world.handle,
        TillChange {
            id: till.id.clone(),
            version: Some(till.version),
            name: None,
            active: None,
            discount_limit: Some(d("100")),
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?;

    let one = a_sale_of(&world, "1").await?;
    let draft = counter::add_line(
        &clerk,
        NewLine {
            id: one.row.id.clone(),
            version: one.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    assert_eq!(draft.row.lines.len(), 2);
    assert_eq!(draft.due, d("240.00"));
    let opened = pay::open(&clerk, &draft.row.id).await?;
    assert!(opened.pay_open);
    let id = opened.row.id.clone();
    let version = opened.row.version;

    let changes = |allowed| {
        [
            ("add_line", allowed),
            ("remove_line", allowed),
            ("split", allowed),
            ("tip", allowed),
            ("discount", allowed),
        ]
    };
    crate::rules::sale_buttons(&clerk, &id, &changes(false)).await?;
    crate::rules::sale_buttons(&clerk, &id, &[("settle_pay", true)]).await?;
    let refusals = held_changes(&clerk, &id, version).await;
    assert_eq!(
        refusals,
        vec![
            ("add_line", "pos.pay_open".to_string()),
            ("remove_line", "pos.pay_open".to_string()),
            ("discount", "pos.pay_open".to_string()),
            ("tip", "pos.pay_open".to_string()),
            ("split_bill", "pos.pay_open".to_string()),
        ]
    );
    let kept = counter::sale(&clerk, &id).await?;
    assert_eq!(kept.row.version, version);
    assert_eq!(kept.row.lines.len(), 2);
    assert_eq!(kept.due, d("240.00"));
    assert_eq!(sales_on_the_till(&world.handle).await?, 1, "no second bill");

    // An expired link is still the guest's: the provider's attempt stays
    // pending, so the draft stays held.
    world
        .handle
        .guarded(
            "UPDATE pos_pay_link SET expires_at = <datetime>'2026-10-13T08:00:00Z'
             WHERE sale = type::record('pos_sale', $sale);",
        )
        .bind("sale", id.clone())
        .run()
        .await?;
    let expired = pay::settle(
        &clerk,
        PayAsk {
            id: id.clone(),
            version,
        },
    )
    .await
    .expect_err("an expired link");
    assert_eq!(code(&expired), "pos.pay_expired");
    let refused = counter::add_line(
        &clerk,
        NewLine {
            id: id.clone(),
            version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await
    .expect_err("held by the expired link");
    assert_eq!(code(&refused), "pos.pay_open");

    crate::rules::sale_buttons(&clerk, &id, &changes(false)).await?;
    // The link is shown again, the payment fails, and the link is cancelled.
    let again = pay::open(&clerk, &id).await?;
    assert!(again.pay_open);
    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let cancelled = pay::settle(
        &clerk,
        PayAsk {
            id: id.clone(),
            version: again.row.version,
        },
    )
    .await
    .expect_err("a failed link");
    assert_eq!(code(&cancelled), "pos.pay_cancelled");
    engine::clear_script();

    let free = counter::sale(&clerk, &id).await?;
    assert!(!free.pay_open);
    crate::rules::sale_buttons(&clerk, &id, &changes(true)).await?;
    let added = counter::add_line(
        &clerk,
        NewLine {
            id: id.clone(),
            version: free.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    assert_eq!(added.row.lines.len(), 3);
    let removed = counter::remove_line(
        &clerk,
        LineGone {
            id: id.clone(),
            version: added.row.version,
            position: 3,
        },
    )
    .await?;
    assert_eq!(removed.row.lines.len(), 2);
    counter::discount(
        &clerk,
        Discounting {
            id: id.clone(),
            version: removed.row.version,
            scope: "receipt".into(),
            position: None,
            percent: Some(d("10")),
        },
    )
    .await?;
    let discounted = counter::sale(&clerk, &id).await?;
    assert_eq!(discounted.row.discount, Some(d("10")));
    let tipped = restaurant::tip(
        &clerk,
        Tipping {
            id: id.clone(),
            version: discounted.row.version,
            tip: d("5"),
        },
    )
    .await?;
    assert_eq!(tipped.row.tip, d("5"));
    let split = restaurant::split(
        &clerk,
        Splitting {
            id: id.clone(),
            version: tipped.row.version,
            positions: vec![2],
        },
    )
    .await?;
    assert_eq!(split.original.row.lines.len(), 1);
    assert_eq!(split.split.row.lines.len(), 1);
    Ok(())
}

/// Each change the till can make to a draft's money, tried at the version the
/// link was opened at. What each answered, by the action that calls it.
async fn held_changes(clerk: &Ctx, id: &str, version: i64) -> Vec<(&'static str, String)> {
    use xlarge_module_pos::counter;
    use xlarge_module_pos::model::{Discounting, LineGone, NewLine, Splitting, Tipping};
    use xlarge_module_pos::restaurant;

    let said = |answer: Result<()>| match answer {
        Ok(()) => "changed".to_string(),
        Err(err) => err.code,
    };
    let mut answers = Vec::new();
    let added = counter::add_line(
        clerk,
        NewLine {
            id: id.to_string(),
            version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await
    .map(|_| ());
    answers.push(("add_line", said(added)));
    let removed = counter::remove_line(
        clerk,
        LineGone {
            id: id.to_string(),
            version,
            position: 2,
        },
    )
    .await
    .map(|_| ());
    answers.push(("remove_line", said(removed)));
    let discounted = counter::discount(
        clerk,
        Discounting {
            id: id.to_string(),
            version,
            scope: "receipt".into(),
            position: None,
            percent: Some(d("10")),
        },
    )
    .await
    .map(|_| ());
    answers.push(("discount", said(discounted)));
    let tipped = restaurant::tip(
        clerk,
        Tipping {
            id: id.to_string(),
            version,
            tip: d("5"),
        },
    )
    .await
    .map(|_| ());
    answers.push(("tip", said(tipped)));
    let split = restaurant::split(
        clerk,
        Splitting {
            id: id.to_string(),
            version,
            positions: vec![2],
        },
    )
    .await
    .map(|_| ());
    answers.push(("split_bill", said(split)));
    answers
}

async fn sales_on_the_till(handle: &Handle) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("RETURN count(SELECT id FROM pos_sale)")
        .await
        .map_err(AppError::from)?;
    Ok(response
        .take::<Option<i64>>(0)
        .map_err(AppError::from)?
        .unwrap_or(0))
}

#[test]
fn a_till_qr_opens_the_same_payer_page_after_a_stop() -> Result<()> {
    use xlarge_module_payment::paytr_fake as fake;
    use xlarge_platform::second_step::{self, Key};
    static KEY: std::sync::LazyLock<Key> = std::sync::LazyLock::new(Key::generate);
    one_script_at_a_time(async {
        second_step::serve(second_step::Served {
            key: || Some(&*KEY),
            everybody: || false,
            issuer: || "XL".to_string(),
        });
        xlarge_platform::mail::serve_workspaces_under("example.test");
        let world = ready().await?;
        xlarge_platform::entitlement::grant(
            &world.db,
            "acme",
            "payment",
            Some("for a test".into()),
            None,
        )
        .await?;
        xlarge_module_payment::migrate(&world.handle).await?;
        plan::keep(&world.db, "acme", trial()).await?;
        let on = serde_json::json!({
            "kind": "paytr", "enabled": true, "version": 0, "storeNumber": fake::STORE,
            "apiKey": fake::KEY, "merchantSalt": fake::SALT
        });
        settings::save(&owner(&world).await?, serde_json::from_value(on).unwrap()).await?;
        pay::wire(&DEMO);
        let sale = a_sale_of(&world, "1").await?.row.id;
        let clerk = clerk(&world).await?;
        assert!(
            xlarge_platform::db::stopped_after(
                |body| body.contains("CREATE type::record('payment_transaction'"),
                pay::open(&clerk, &sale)
            )
            .await
            .is_none()
        );
        let held = attempt(&world.handle, &sale).await?;
        let shown = pay::open(&clerk, &sale).await?;
        assert!(
            shown
                .pay_link
                .ends_with(&format!("//acme.example.test/pay/{}", held.link))
        );
        assert!(!shown.pay_qr.is_empty());
        assert_eq!(
            engine::pay_page(&clerk, &held.link).await?.standing,
            engine::Standing::Ready
        );
        Ok(())
    })
}
