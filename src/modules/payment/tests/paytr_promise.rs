//! What PayTR took is on the invoice once; and while it is not, the seller
//! reads it in the settings and the machine tries again (spec 185). The notice
//! and the job come as the machine, as the server brings them.

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use xlarge_module_invoice::{collections, invoices, model::Voiding};
use xlarge_module_payment::engine::{self, Said, Standing, Stop};
use xlarge_module_payment::paytr_fake as fake;
use xlarge_platform::context::Ctx;
use xlarge_platform::egress::stand_in_for_this_task;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;

use crate::paytr_road::{AMOUNT, Overlap, Road};

/// Who recorded a payment no person did, as a screen looks the words up.
const MACHINE: &str = "identity.the_machine";

async fn machine(road: &Road) -> Result<Ctx> {
    Ctx::system(&road.ready.db, &Store::in_memory(), "acme").await
}

async fn job(road: &Road, ctx: &Ctx) -> Result<engine::AskedAbout> {
    stand_in_for_this_task(road.paytr.egress(), engine::paytr_ask(ctx)).await
}

/// A payment as an older build left it, stopped between its two writes: done,
/// with neither the invoice's payment nor why there is none.
async fn left_half_way(road: &Road, order: &str) -> Result<()> {
    road.rows(
        "REMOVE EVENT IF EXISTS payment_transaction_paytr_is_placed ON TABLE payment_transaction",
    )
    .await?;
    road.rows(&format!(
        "UPDATE payment_transaction SET state = 'done', done_on = '{}', provider_ref = '{order}',
             test = true, version = version + 1",
        road.ctx().today()
    ))
    .await?;
    road.rows(
        "UPDATE payment_try SET state = 'paid', holds = NONE, page = NONE, next_ask_at = NONE",
    )
    .await?;
    Ok(())
}

/// Every write of this kind is refused by the database, until [`mended`].
async fn broken(road: &Road, table: &str, when: &str) -> Result<()> {
    road.rows(&format!(
        "DEFINE EVENT OVERWRITE broken_{table} ON TABLE {table} WHEN {when} THEN {{ THROW 'broken' }}"
    ))
    .await?;
    Ok(())
}

async fn mended(road: &Road, table: &str) -> Result<()> {
    road.rows(&format!("REMOVE EVENT broken_{table} ON TABLE {table}"))
        .await?;
    Ok(())
}

async fn transaction(road: &Road) -> Result<Value> {
    Ok(road
        .rows("SELECT state, invoice_payment, unrecorded FROM payment_transaction")
        .await?
        .remove(0))
}

/// The machine has no account, and what it wrote is still read: the invoice,
/// the payer's page, the pay link, the ledger's intake and a void.
#[tokio::test]
async fn a_payment_the_machine_recorded_is_read_everywhere() -> Result<()> {
    let road = Road::open(false).await?;
    let ctx = machine(&road).await?;
    let order = road.start().await?;
    let told = engine::paytr_told(&ctx, &fake::paid(&order, AMOUNT)).await?;
    assert_eq!(told.said, Said::Paid);

    assert_eq!(road.payments().await?, 1, "the invoice and the ledger");
    assert_eq!(road.standing().await?, Standing::Paid);
    let shown = engine::for_document(
        road.ctx(),
        &json!({ "documentKind": "invoice", "documentId": road.invoice }),
    )
    .await?;
    assert_eq!(shown[0].state, "done");

    let invoice = invoices::get(&road.ready.handle, &road.invoice).await?;
    let paid = &invoice.payments[0];
    assert_eq!(paid.recorded_by, MACHINE);
    assert_eq!(paid.voided_by, None);
    // Voided by the machine: the same name, not nobody's.
    let voided = collections::void_payment(
        &ctx,
        Voiding {
            id: paid.id.clone(),
            version: paid.version,
            void_reason: Some("a test".into()),
        },
    )
    .await?;
    assert_eq!(voided.voided_by.as_deref(), Some(MACHINE));
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

/// The server stops after the fee, on the job's road: the notice never came
/// and PayTR says paid. The invoice's payment is there all the same.
#[tokio::test]
async fn a_stop_after_paytr_was_believed_leaves_no_payment_behind() -> Result<()> {
    for stop in [Stop::AfterFee, Stop::AfterPayment] {
        let road = Road::open(false).await?;
        let began = Utc::now();
        road.at(began);
        let order = road.start().await?;
        road.at(began + Duration::minutes(6));
        road.paytr.knows(
            &order,
            r#"{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1"}"#,
        );
        engine::stop_once_for_test(&road.payment, stop);
        let ctx = machine(&road).await?;
        job(&road, &ctx).await?;
        assert_eq!(road.payments().await?, 1, "{stop:?}");
        job(&road, &ctx).await?;
        assert_eq!(road.payments().await?, 1, "{stop:?}");
        assert!(road.unplaced().await?.is_empty(), "{stop:?}");
    }
    Ok(())
}

/// A payment left half way before is in the list, and the job finishes it:
/// two passes and PayTR's notice at one moment write one invoice payment.
#[tokio::test]
async fn a_payment_left_half_way_is_listed_and_finished_once() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    left_half_way(&road, &order).await?;
    assert_eq!(road.unplaced().await?, ["payment.unrecorded.not_yet"]);
    assert_eq!(
        engine::open_paytr_link(road.ctx(), &road.invoice)
            .await
            .unwrap_err()
            .code,
        "payment.invoice_waiting"
    );

    let ctx = machine(&road).await?;
    let body = fake::paid(&order, AMOUNT);
    {
        let _overlap = Overlap::on();
        let (one, two, three) = tokio::join!(
            job(&road, &ctx),
            job(&road, &ctx),
            engine::paytr_told(&ctx, &body)
        );
        one?;
        two?;
        three?;
    }
    assert_eq!(road.payments().await?, 1);
    assert!(road.unplaced().await?.is_empty());
    let kept = transaction(&road).await?;
    assert!(kept["invoice_payment"].is_string(), "{kept}");
    assert_eq!(kept["unrecorded"], Value::Null);
    Ok(())
}

/// The same, whose invoice was paid another way meanwhile: the job says why.
#[tokio::test]
async fn a_payment_left_half_way_that_no_longer_fits_is_marked() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    left_half_way(&road, &order).await?;
    pay_in_cash(&road, 1).await?;
    let ctx = machine(&road).await?;
    job(&road, &ctx).await?;
    assert_eq!(
        road.unplaced().await?,
        ["payment.unrecorded.more_than_open"]
    );
    // What was in its way is gone: the next pass records it.
    road.void_what_is_paid().await?;
    job(&road, &ctx).await?;
    assert!(road.unplaced().await?.is_empty());
    assert_eq!(road.payments().await?, 2, "the voided cash and PayTR's");
    Ok(())
}

async fn pay_in_cash(road: &Road, amount: i64) -> Result<()> {
    xlarge_module_invoice::published::record_payment(
        road.ctx(),
        xlarge_module_invoice::published::NewPayment {
            id: road.invoice.clone(),
            paid_on: road.ctx().today().to_string(),
            amount: amount.into(),
            method: "cash".into(),
            reference: None,
        },
    )
    .await
    .map(|_| ())
}

/// The database takes neither the invoice's payment nor the mark: PayTR is
/// not told it was kept, says it again, and it is kept once.
#[tokio::test]
async fn a_notice_that_is_neither_recorded_nor_marked_is_not_taken() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    let ctx = machine(&road).await?;
    let body = fake::paid(&order, AMOUNT);
    broken(&road, "invoice_payment", "$event = 'CREATE'").await?;
    broken(
        &road,
        "payment_transaction",
        "$event = 'UPDATE' AND $after.unrecorded != NONE",
    )
    .await?;
    assert!(engine::paytr_told(&ctx, &body).await.is_err());
    assert_eq!(transaction(&road).await?["state"], "pending");

    mended(&road, "payment_transaction").await?;
    mended(&road, "invoice_payment").await?;
    assert_eq!(engine::paytr_told(&ctx, &body).await?.said, Said::Paid);
    assert_eq!(road.payments().await?, 1);

    // The same of a payment an older build left half way.
    let road = Road::open(false).await?;
    let order = road.start().await?;
    left_half_way(&road, &order).await?;
    let ctx = machine(&road).await?;
    let body = fake::paid(&order, AMOUNT);
    broken(&road, "invoice_payment", "$event = 'CREATE'").await?;
    broken(
        &road,
        "payment_transaction",
        "$event = 'UPDATE' AND $after.unrecorded != NONE",
    )
    .await?;
    assert!(engine::paytr_told(&ctx, &body).await.is_err());
    assert_eq!(road.unplaced().await?, ["payment.unrecorded.not_yet"]);
    mended(&road, "payment_transaction").await?;
    mended(&road, "invoice_payment").await?;
    job(&road, &ctx).await?;
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

/// The invoice's payment is refused for a while: the seller reads it, and the
/// job records it once it can be.
#[tokio::test]
async fn a_marked_payment_is_tried_again_by_the_job() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    let ctx = machine(&road).await?;
    broken(&road, "invoice_payment", "$event = 'CREATE'").await?;
    let told = engine::paytr_told(&ctx, &fake::paid(&order, AMOUNT)).await?;
    assert_eq!(told.said, Said::Paid);
    assert_eq!(road.unplaced().await?, ["payment.note.unrecorded"]);
    job(&road, &ctx).await?;
    assert_eq!(road.unplaced().await?, ["payment.note.unrecorded"]);
    mended(&road, "invoice_payment").await?;
    job(&road, &ctx).await?;
    assert_eq!(road.payments().await?, 1);
    assert!(road.unplaced().await?.is_empty());
    Ok(())
}

/// Credits that could not be given when their money came are listed, and given
/// once by the next passes.
#[tokio::test]
async fn credits_paid_for_and_not_given_are_given_once() -> Result<()> {
    xlarge_platform::mail::serve_workspaces_under("example.test");
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let bought = xlarge_module_payment::credits::buy(
        road.ctx(),
        serde_json::from_value(json!({ "credits": 100, "provider": "paytr" })).expect("a package"),
    )
    .await?;
    let link = engine::opened(road.ctx(), &bought.transaction).await?.link;
    assert!(
        bought
            .instructions
            .unwrap()
            .ends_with(&format!("//acme.example.test/pay/{link}"))
    );
    let amount = road
        .rows("SELECT amount_kurus FROM payment_transaction WHERE document_kind = 'credit'")
        .await?[0]["amount_kurus"]
        .as_i64()
        .expect("an amount");
    let buyer = crate::paytr_road::payer();
    stand_in_for_this_task(
        road.paytr.egress(),
        engine::pay_start(
            road.ctx(),
            &link,
            &buyer,
            "Credits",
            "https://acme.example.test/pay/back",
            "en",
        ),
    )
    .await?;
    let order = road.paytr.opened().last().cloned().expect("an order");
    let whole = amount / 100;
    road.paytr.knows(
        &order,
        &format!(r#"{{"status":"success","payment_amount":"{whole}","payment_total":"{whole}","currency":"TL","test_mode":"1"}}"#),
    );
    broken(&road, "credit_entry", "$event = 'CREATE'").await?;
    road.at(began + Duration::minutes(6));
    let ctx = machine(&road).await?;
    job(&road, &ctx).await?;
    assert_eq!(road.unplaced().await?, ["payment.credits_not_given"]);
    mended(&road, "credit_entry").await?;
    {
        let _overlap = Overlap::on();
        let (one, two) = tokio::join!(job(&road, &ctx), job(&road, &ctx));
        one?;
        two?;
    }
    let left = xlarge_module_partners::credits::wallet(&road.ready.handle)
        .await?
        .left;
    assert_eq!(left, 100);
    assert!(road.unplaced().await?.is_empty());
    Ok(())
}

async fn settings(road: &Road) -> Result<Value> {
    road.ready.call("payment.settings", json!({})).await
}

/// A person gave the money back at PayTR and says so: who and when are kept,
/// the line leaves the list, and neither the job nor PayTR brings it back.
#[tokio::test]
async fn a_person_marks_an_unplaced_payment_as_dealt_with() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    // Still open: PayTR may yet say how it ended.
    let why = road
        .ready
        .call("payment.dealt_with", json!({ "order": order }))
        .await
        .expect_err("still open");
    assert_eq!(why.code, "payment.nothing_to_deal_with");

    pay_in_cash(&road, 1).await?;
    road.told(&fake::paid(&order, AMOUNT)).await?;
    let second = "01SECONDORDER";
    road.rows(&format!(
        "CREATE payment_try:{second} SET payment = type::record('payment_transaction', '{}'),
             state = 'paid', test = true, unplaced = 'payment.paytr_paid_twice'",
        road.payment
    ))
    .await?;
    assert_eq!(road.unplaced().await?.len(), 2);
    let choices = road.ready.call("payment.to_deal_with", json!({})).await?;
    assert_eq!(
        choices["rows"].as_array().map(Vec::len),
        Some(2),
        "{choices}"
    );
    for one in [order.as_str(), second] {
        road.ready
            .call("payment.dealt_with", json!({ "order": one }))
            .await?;
    }
    assert!(road.unplaced().await?.is_empty());
    road.rows("UPDATE app_user SET name='Reviewer', version+=1")
        .await?;
    let shown = settings(&road).await?;
    let dealt = shown["dealtWith"].as_array().expect("a list");
    assert_eq!(dealt.len(), 2, "{shown}");
    for one in dealt {
        assert_eq!(one["dealtBy"], "Reviewer", "{one}");
        assert!(one["dealtAt"].is_string(), "{one}");
    }
    assert!(
        road.ready
            .call("payment.dealt_with", json!({ "order": second }))
            .await
            .is_err(),
        "once"
    );

    // The invoice is owed again, and the money given back is not put on it.
    road.void_what_is_paid().await?;
    let ctx = machine(&road).await?;
    job(&road, &ctx).await?;
    engine::paytr_told(&ctx, &fake::paid(&order, AMOUNT)).await?;
    assert_eq!(road.payments().await?, 1, "the cash alone");
    // The machine is nobody who gave money back.
    let handler = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|action| action.name == "payment.dealt_with")
        .expect("the action")
        .handler;
    let why = handler(ctx, json!({ "order": order }))
        .await
        .expect_err("a person's");
    assert_eq!(why.code, "payment.needs_a_person");
    Ok(())
}

/// Fifty are listed, and the screen says when there are more.
#[tokio::test]
async fn the_list_says_when_it_is_cut() -> Result<()> {
    let road = Road::open(false).await?;
    let more = |from: usize, to: usize| {
        format!(
            "FOR $n IN {from}..{to} {{ CREATE type::record('payment_try', 'ORDER' + <string>$n) SET
                 payment = type::record('payment_transaction', '{}'), state = 'paid',
                 test = true, unplaced = 'payment.paytr_paid_twice' }}",
            road.payment
        )
    };
    road.rows(&more(100, 150)).await?;
    let shown = settings(&road).await?;
    assert_eq!(shown["lookAt"].as_array().map(Vec::len), Some(50));
    assert_eq!(shown["lookAtCut"], false, "{}", shown["lookAtCut"]);
    road.rows(&more(150, 151)).await?;
    let shown = settings(&road).await?;
    assert_eq!(shown["lookAt"].as_array().map(Vec::len), Some(50));
    assert_eq!(shown["lookAtCut"], true);
    Ok(())
}

/// A signed notice that is not believed is in the list with the reason, at
/// once and whatever became of its order, and leaves it once the order is paid.
#[tokio::test]
async fn a_signed_notice_that_was_refused_is_listed() -> Result<()> {
    let asked = "&payment_amount=120000&currency=TL&test_mode=1";
    let refused = |order: &str| {
        [
            (
                fake::notice(
                    order,
                    "success",
                    AMOUNT,
                    "&payment_amount=120000&currency=TL",
                ),
                "payment.notice.no_test_mark",
            ),
            (
                fake::notice(
                    order,
                    "success",
                    AMOUNT,
                    "&payment_amount=120000&currency=TL&test_mode=0",
                ),
                "payment.notice.other_money",
            ),
            (fake::paid(order, AMOUNT + 1), "payment.notice.amount"),
            (
                fake::notice(
                    order,
                    "success",
                    AMOUNT,
                    "&payment_amount=120000&test_mode=1",
                ),
                "payment.notice.unreadable",
            ),
            (
                fake::notice(order, "success", AMOUNT, &asked.replace("=1", "=yes")),
                "payment.notice.unreadable",
            ),
        ]
    };
    for state in ["open", "refused", "lapsed", "paid"] {
        let road = Road::open(false).await?;
        let order = road.start().await?;
        match state {
            "refused" => {
                road.told(&fake::refused(&order, AMOUNT)).await?;
            }
            "lapsed" => {
                road.rows(
                    "UPDATE payment_try SET state = 'lapsed', holds = NONE, page = NONE,
                         next_ask_at = NONE",
                )
                .await?;
            }
            "paid" => {
                road.told(&fake::paid(&order, AMOUNT)).await?;
            }
            _ => {}
        }
        let paid = road.payments().await?;
        for (body, why) in &refused(&order) {
            for _ in 0..2 {
                assert!(road.told(body).await.is_err(), "{state} {why}");
                assert_eq!(road.unplaced().await?, [*why], "{state}");
            }
        }
        assert_eq!(road.payments().await?, paid, "{state}");
        if state == "paid" {
            road.ready
                .call("payment.dealt_with", json!({ "order": order }))
                .await?;
            // PayTR repeats what was refused: it is dealt with all the same.
            assert!(road.told(&refused(&order)[4].0).await.is_err());
        } else {
            assert_eq!(
                road.told(&fake::paid(&order, AMOUNT)).await?,
                Said::Paid,
                "{state}"
            );
        }
        assert!(road.unplaced().await?.is_empty(), "{state}");
    }
    // Another store's signature is not PayTR's word, and is not listed.
    let road = Road::open(false).await?;
    let order = road.start().await?;
    let forged = fake::notice_by("other", fake::SALT, &order, "success", AMOUNT, asked);
    assert!(road.told(&forged).await.is_err());
    assert!(road.unplaced().await?.is_empty());
    Ok(())
}

/// PayTR's status page says paid and names no test mark for a test's order:
/// the same reason, and not taken for real money.
#[tokio::test]
async fn an_answer_without_the_test_mark_is_listed_with_the_reason() -> Result<()> {
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let order = road.start().await?;
    road.at(began + Duration::minutes(40));
    road.paytr.knows(
        &order,
        r#"{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL"}"#,
    );
    let ctx = machine(&road).await?;
    job(&road, &ctx).await?;
    assert_eq!(road.unplaced().await?, ["payment.notice.no_test_mark"]);
    assert_eq!(road.payments().await?, 0);
    Ok(())
}

/// The step to version 14 a second time changes nothing.
#[tokio::test]
async fn the_payment_step_twice_changes_nothing() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    road.told(&fake::refused(&order, AMOUNT)).await?;
    left_half_way(&road, &order).await?;
    let all = "SELECT * FROM payment_transaction, payment_try, payment_provider ORDER BY id";
    let before = road.rows(all).await?;
    let mut seen = Vec::new();
    for _ in 0..2 {
        xlarge_platform::schema::apply(
            &road.ready.handle,
            "payment",
            99 + u32::try_from(seen.len()).expect("a few"),
            include_str!("../schema.surql"),
        )
        .await?;
        assert_eq!(road.rows(all).await?, before);
        seen.push(road.rows("INFO FOR TABLE payment_transaction").await?);
        seen.push(road.rows("INFO FOR TABLE payment_try").await?);
    }
    assert_eq!(seen[..2], seen[2..]);
    // The older row is still there to be listed.
    assert_eq!(road.unplaced().await?, ["payment.unrecorded.not_yet"]);
    Ok(())
}

/// A quote is paid by PayTR only while its customer may say yes or has: not a
/// draft, not one said no to, and one that is gone has no page.
#[tokio::test]
async fn only_a_quote_that_was_sent_and_still_stands_is_paid() -> Result<()> {
    use xlarge_module_sales::{actions, model::At, published};

    let road = Road::open(false).await?;
    let ctx = road.ctx();
    let partner = invoices::get(&road.ready.handle, &road.invoice)
        .await?
        .row
        .partner;
    let line =
        json!({ "description": "Analysis", "qty": "1", "unitPrice": "500", "vatCode": "KDV20" });
    let draft = published::draft_quote(ctx, &partner, None).await?;
    let mut with_id = line.clone();
    with_id["id"] = json!(draft);
    actions::add_line(ctx, serde_json::from_value(with_id).expect("a line")).await?;

    let asked = json!({ "documentKind": "quote", "documentId": draft });
    let offered = || async {
        engine::offers(road.ctx(), &asked)
            .await
            .map(|offers| offers.paytr)
    };
    assert!(!offered().await?, "a draft offers no link");
    let why = engine::open_paytr_link(ctx, &draft)
        .await
        .expect_err("a draft");
    assert_eq!(why.code, "payment.quote_not_sent");

    let at = |quote: &xlarge_module_sales::model::Quote| At {
        id: quote.row.id.clone(),
        version: quote.row.version,
    };
    let quote = actions::get(&road.ready.handle, &draft).await?;
    let sent = actions::send(ctx, at(&quote)).await?;
    assert!(offered().await?, "a sent one does");
    let opened = engine::open_paytr_link(ctx, &draft).await?;
    let link = engine::opened(ctx, &opened.id).await?.link;
    let standing = || async {
        engine::pay_page(road.ctx(), &link)
            .await
            .map(|page| page.standing)
    };
    assert_eq!(standing().await?, Standing::Ready);

    actions::reject(ctx, at(&sent)).await?;
    assert_eq!(standing().await?, Standing::Closed);
    let why = stand_in_for_this_task(
        road.paytr.egress(),
        engine::pay_start(
            ctx,
            &link,
            &crate::paytr_road::payer(),
            "Quote",
            "https://acme.example.test/",
            "en",
        ),
    )
    .await
    .expect_err("said no to");
    assert_eq!(why.code, "payment.nothing_due");
    assert!(road.paytr.sent().is_empty());

    road.rows(&format!(
        "REMOVE TABLE quote_line; DELETE type::record('quote', '{draft}')"
    ))
    .await?;
    let why = engine::pay_page(ctx, &link)
        .await
        .err()
        .expect("it is gone");
    assert_eq!(
        (why.code.as_str(), why.status),
        ("payment.no_such_link", 404)
    );
    Ok(())
}

/// PayTR's status page said the money was given back there, and its notice of
/// the payment comes after that: the refund stays known, the invoice is not
/// paid by it, and neither the job nor the notice said again changes that.
#[tokio::test]
async fn a_late_notice_does_not_clear_a_refund_made_at_paytr() -> Result<()> {
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let order = road.start().await?;
    road.at(began + Duration::minutes(6));
    road.paytr.knows(
        &order,
        r#"{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1","returns":[{"return_amount":"1200"}]}"#,
    );
    let ctx = machine(&road).await?;
    job(&road, &ctx).await?;
    let body = fake::paid(&order, AMOUNT);
    for said in [Said::Unplaced, Said::Before] {
        assert_eq!(engine::paytr_told(&ctx, &body).await?.said, said);
        job(&road, &ctx).await?;
        assert_eq!(road.unplaced().await?, ["payment.paytr_given_back"]);
        assert_eq!(road.payments().await?, 0);
    }
    Ok(())
}

/// Rings when the status page was asked, and lets it answer.
#[derive(Clone, Default)]
struct Held {
    asked: std::sync::Arc<tokio::sync::Notify>,
    answer: std::sync::Arc<tokio::sync::Notify>,
}

fn held(paytr: &fake::Fake) -> Held {
    let held = Held::default();
    let of = held.clone();
    paytr.answers_after(async move {
        of.asked.notify_one();
        of.answer.notified().await;
    });
    held
}

/// PayTR's status page names a return of this much, of a test's 1200 lira.
fn returned(amount: &str) -> String {
    format!(
        r#"{{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1","returns":[{{"return_amount":"{amount}"}}]}}"#
    )
}

/// The invoice refused the money first, and then PayTR said it was given back.
/// When the invoice could take it again, the job leaves it to a person.
#[tokio::test]
async fn a_return_stops_the_job_from_recording_what_was_refused() -> Result<()> {
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let order = road.start().await?;
    road.at(began + Duration::minutes(6));
    let ctx = machine(&road).await?;
    let held = held(&road.paytr);
    road.paytr.knows(&order, &returned("45"));
    broken(&road, "invoice_payment", "$event = 'CREATE'").await?;
    let settled = async {
        held.asked.notified().await;
        let said = engine::paytr_told(&ctx, &fake::paid(&order, AMOUNT)).await;
        held.answer.notify_one();
        said
    };
    let (asked, said) = tokio::join!(job(&road, &ctx), settled);
    asked?;
    assert_eq!(said?.said, Said::Paid);
    mended(&road, "invoice_payment").await?;
    for _ in 0..2 {
        job(&road, &ctx).await?;
        assert_eq!(road.unplaced().await?, ["payment.paytr_given_back"]);
        assert_eq!(road.payments().await?, 0);
    }
    Ok(())
}

/// The invoice was paid another way, or cancelled, while PayTR's page is open:
/// nobody is sent there any more, and PayTR is still asked about the order.
#[tokio::test]
async fn an_open_page_is_not_offered_for_a_document_that_owes_nothing() -> Result<()> {
    for cancelled in [false, true] {
        let road = Road::open(false).await?;
        let began = Utc::now();
        road.at(began);
        let order = road.start().await?;
        let before = engine::pay_page(road.ctx(), &road.link).await?;
        assert!(before.page.is_some());
        if cancelled {
            let version = invoices::get(&road.ready.handle, &road.invoice)
                .await?
                .row
                .version;
            invoices::cancel(
                road.ctx(),
                xlarge_module_invoice::model::At {
                    id: road.invoice.clone(),
                    version,
                },
            )
            .await?;
        } else {
            pay_in_cash(&road, 1200).await?;
        }
        for _ in 0..2 {
            let after = engine::pay_page(road.ctx(), &road.link).await?;
            assert_eq!(after.page, None, "cancelled {cancelled}");
            assert_eq!(after.standing, Standing::Waiting);
            // The payer presses the button of a page opened before.
            assert_eq!(road.start().await?, order);
        }
        road.at(began + Duration::minutes(6));
        assert_eq!(job(&road, &machine(&road).await?).await?.asked, 1);
    }
    Ok(())
}

/// An order whose return an earlier build of version 14 kept as its last
/// trouble keeps it through the upgrade, run twice, and a late success does
/// not put the money on the invoice.
#[tokio::test]
async fn an_upgrade_keeps_a_return_that_was_kept_as_trouble() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    for sql in [
        "REMOVE EVENT IF EXISTS payment_try_return_stays ON TABLE payment_try",
        "REMOVE FIELD IF EXISTS returned_at ON TABLE payment_try",
        "REMOVE FIELD IF EXISTS returned_what ON TABLE payment_try",
        "UPDATE payment_try SET trouble = 'payment.paytr_given_back'",
    ] {
        road.rows(sql).await?;
    }
    let mut seen = Vec::new();
    for version in [97, 98] {
        xlarge_platform::schema::apply(
            &road.ready.handle,
            "payment",
            version,
            include_str!("../schema.surql"),
        )
        .await?;
        seen.push(road.rows("SELECT * FROM payment_try").await?);
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(engine::pay_page(road.ctx(), &road.link).await?.page, None);
    let ctx = machine(&road).await?;
    for _ in 0..2 {
        assert_eq!(road.unplaced().await?, ["payment.paytr_given_back"]);
        assert_eq!(road.payments().await?, 0);
        engine::paytr_told(&ctx, &fake::paid(&order, AMOUNT)).await?;
    }
    Ok(())
}

/// A person closed a return of 45, and PayTR says the same again: it stays
/// closed. Then PayTR names another return, and the order is listed again.
#[tokio::test]
async fn a_return_that_grows_is_listed_again() -> Result<()> {
    let road = Road::open(false).await?;
    let mut now = Utc::now();
    road.at(now);
    let order = road.start().await?;
    let answers = |returns: &str| {
        format!(
            r#"{{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1","returns":[{returns}]}}"#
        )
    };
    let first = r#"{"return_amount":"45","date":"1"}"#;
    let further = r#"{"return_amount":"1155","date":"2"}"#;
    for (returns, news) in [
        (first.to_string(), true),
        (r#"{"date":"1","return_amount":"45"}"#.to_string(), false),
        (format!("{first},{further}"), true),
        (format!("{further},{first}"), false),
    ] {
        now += Duration::minutes(1);
        road.at(now);
        road.paytr.knows(&order, &answers(&returns));
        road.ask().await?;
        let listed = road.unplaced().await?;
        assert_eq!(!listed.is_empty(), news, "{returns}: {listed:?}");
        if news {
            assert_eq!(listed, ["payment.paytr_given_back"]);
            engine::dealt_with(road.ctx(), &order).await?;
        }
    }
    assert_eq!(road.payments().await?, 0);
    Ok(())
}

/// Two orders of one payment, and PayTR gave the first one's money back. In
/// whichever order their successes come, the second one's money is on the
/// invoice and the first one is listed for its return.
#[tokio::test]
async fn a_returned_order_leaves_the_payment_to_one_that_was_kept() -> Result<()> {
    for returned_first in [true, false] {
        let road = Road::open(false).await?;
        let began = Utc::now();
        road.at(began);
        let back = road.start().await?;
        road.at(began + Duration::minutes(6));
        road.paytr.knows(&back, &returned("1200"));
        let ctx = machine(&road).await?;
        let held = held(&road.paytr);
        // Refused, tried again, and then PayTR's answer on the first arrives.
        let again = async {
            held.asked.notified().await;
            road.told(&fake::refused(&back, AMOUNT)).await?;
            let order = road.start().await;
            held.answer.notify_one();
            order
        };
        let (asked, kept) = tokio::join!(job(&road, &ctx), again);
        asked?;
        let kept = kept?;
        assert_ne!(kept, back);
        let mut orders = [&back, &kept];
        if !returned_first {
            orders.reverse();
        }
        for order in orders {
            engine::paytr_told(&ctx, &fake::paid(order, AMOUNT)).await?;
        }
        job(&road, &ctx).await?;
        assert_eq!(road.payments().await?, 1, "returned first {returned_first}");
        assert_eq!(road.unplaced().await?, ["payment.paytr_given_back"]);
        let payment = engine::opened(road.ctx(), &road.payment).await?;
        assert_eq!(payment.provider_ref.as_deref(), Some(kept.as_str()));
    }
    Ok(())
}

/// Money came and PayTR gave some of it back. Nobody is sent to pay again
/// until a person has seen to it.
#[tokio::test]
async fn a_returned_payment_is_not_offered_again_before_a_person_saw_it() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    road.paytr.knows(&order, &returned("45"));
    road.ask().await?;
    road.told(&fake::paid(&order, AMOUNT)).await?;
    assert_eq!(road.standing().await?, Standing::Closed);
    assert_eq!(road.start().await?, order, "no second order");
    engine::dealt_with(road.ctx(), &order).await?;
    assert_eq!(road.standing().await?, Standing::Ready);
    Ok(())
}

/// Newer orders nobody can close do not hide an older one a person can, the
/// list goes on past fifty, and an order number is found however it is typed.
#[tokio::test]
async fn an_older_payment_can_still_be_chosen_and_searched() -> Result<()> {
    let road = Road::open(false).await?;
    let payment = format!("type::record('payment_transaction', '{}')", road.payment);
    let twice = "test = true, state = 'paid', unplaced = 'payment.paytr_paid_twice'";
    road.rows(&format!(
        "CREATE type::record('payment_try', 'Amixed') SET payment = {payment}, {twice},
             created_at = time::now() - 1d"
    ))
    .await?;
    road.rows(&format!(
        "FOR $n IN 100..151 {{ CREATE type::record('payment_try', 'ORDER' + <string>$n) SET
             payment = {payment}, holds = <string>$n, closes_at = time::now() - 1h }}"
    ))
    .await?;
    assert_eq!(settings(&road).await?["anyToDealWith"], true);
    let first = |answer: &Value| answer["rows"][0]["order"].clone();
    for context in [
        json!({}),
        json!({ "query": "Amixed" }),
        json!({ "query": "amix" }),
        json!({ "query": "AMIX" }),
    ] {
        let found = road
            .ready
            .call("payment.to_deal_with", context.clone())
            .await?;
        assert_eq!(first(&found), "Amixed", "{context}: {found}");
    }
    road.rows(&format!(
        "FOR $n IN 200..261 {{ CREATE type::record('payment_try', 'ORDER' + <string>$n) SET
             payment = {payment}, {twice},
             created_at = time::now() - <duration>(<string>$n + 'm') }}"
    ))
    .await?;
    let mut seen = std::collections::BTreeSet::new();
    let mut cursor = Value::Null;
    // 62 orders by 17 are four pages.
    for page_number in 1..=5 {
        assert!(page_number < 5, "the list does not end");
        let page = road
            .ready
            .call(
                "payment.to_deal_with",
                json!({ "limit": 17, "cursor": cursor }),
            )
            .await?;
        for row in page["rows"].as_array().expect("rows") {
            assert!(seen.insert(row["order"].to_string()), "twice: {row}");
        }
        cursor = page["nextCursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    assert_eq!(seen.len(), 62);
    Ok(())
}

/// PayTR gave back a part of the first order's money while the payer had a
/// second page open: nobody is sent to that page either until a person has
/// seen to the return, and money that comes by it is still taken.
#[tokio::test]
async fn a_second_page_is_not_offered_while_a_return_waits_for_a_person() -> Result<()> {
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let back = road.start().await?;
    road.at(began + Duration::minutes(6));
    road.paytr.knows(&back, &returned("45"));
    let ctx = machine(&road).await?;
    let held = held(&road.paytr);
    let again = async {
        held.asked.notified().await;
        road.told(&fake::refused(&back, AMOUNT)).await?;
        let order = road.start().await;
        held.answer.notify_one();
        order
    };
    let (asked, second) = tokio::join!(job(&road, &ctx), again);
    asked?;
    let second = second?;
    engine::paytr_told(&ctx, &fake::paid(&back, AMOUNT)).await?;
    for _ in 0..2 {
        let page = engine::pay_page(road.ctx(), &road.link).await?;
        assert_eq!((page.standing, page.page), (Standing::Waiting, None));
        // The button of a page opened before leads nowhere new.
        assert_eq!(road.start().await?, second);
    }
    engine::dealt_with(road.ctx(), &back).await?;
    let page = engine::pay_page(road.ctx(), &road.link).await?;
    assert!(page.page.is_some(), "a person has seen to it");
    engine::paytr_told(&ctx, &fake::paid(&second, AMOUNT)).await?;
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

/// A person closed a full return of an order that was still open: the order
/// ends and the payer may pay again. PayTR is asked about it to its last turn,
/// and a success that comes for it after all neither pays the invoice nor
/// undoes what the person closed.
#[tokio::test]
async fn a_returned_order_ends_when_a_person_deals_with_it() -> Result<()> {
    let road = Road::open(false).await?;
    let mut now = Utc::now();
    road.at(now);
    let order = road.start().await?;
    road.paytr.knows(&order, &returned("1200"));
    road.ask().await?;
    assert_eq!(road.standing().await?, Standing::Waiting);
    engine::dealt_with(road.ctx(), &order).await?;
    assert_eq!(road.standing().await?, Standing::Ready);
    let ctx = machine(&road).await?;
    let mut asked = 1;
    for _ in 0..(5 * 24) {
        now += Duration::hours(1);
        road.at(now);
        asked += job(&road, &ctx).await?.asked;
    }
    assert_eq!(asked, 11);
    assert_eq!(road.standing().await?, Standing::Ready);
    let body = fake::paid(&order, AMOUNT);
    for said in [Said::Unplaced, Said::Before] {
        assert_eq!(engine::paytr_told(&ctx, &body).await?.said, said);
        assert_eq!(road.payments().await?, 0);
        assert!(road.unplaced().await?.is_empty());
    }
    let shown = settings(&road).await?;
    assert_eq!(shown["dealtWith"][0]["order"], order.as_str(), "{shown}");
    let again = road.start().await?;
    assert_ne!(again, order);
    engine::paytr_told(&ctx, &fake::paid(&again, AMOUNT)).await?;
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

/// PayTR's status page knows a success of a test's 1200 lira, and no return.
const NO_RETURN: &str = r#"{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1"}"#;

/// An order PayTR gave 45 of 1200 back of, asked about once, and the time.
async fn returned_order() -> Result<(Road, Ctx, String, chrono::DateTime<Utc>)> {
    let road = Road::open(false).await?;
    let now = Utc::now();
    road.at(now);
    let order = road.start().await?;
    road.paytr.knows(&order, &returned("45"));
    assert_eq!(road.ask().await?.asked, 1);
    assert_eq!(road.unplaced().await?, ["payment.paytr_given_back"]);
    let ctx = machine(&road).await?;
    Ok((road, ctx, order, now))
}

/// Five days of the job, every hour. How often PayTR was asked.
async fn five_days(road: &Road, ctx: &Ctx, from: chrono::DateTime<Utc>) -> Result<usize> {
    let mut asked = 0;
    for hour in 1..=(5 * 24) {
        road.at(from + Duration::hours(hour));
        asked += job(road, ctx).await?.asked;
    }
    Ok(asked)
}

/// What is kept of the one order, but for when it is asked about.
async fn kept(road: &Road) -> Result<Vec<Value>> {
    road.rows("SELECT state, unplaced, reason, unnoted, returned_what, dealt_at FROM payment_try")
        .await
}

/// PayTR gave a part back and a person closed that, before PayTR's `notices` of
/// the order or after them. Whatever the notices say, and however often, PayTR
/// is asked about the order to its last turn and no further, and one more
/// return it names lists the order again. The invoice gets none of its money.
async fn asked_to_the_last_turn(notices: &[Said], closed_first: bool, state: &str) -> Result<()> {
    let (road, ctx, order, began) = returned_order().await?;
    if closed_first {
        engine::dealt_with(road.ctx(), &order).await?;
    }
    for said in notices {
        let body = match said {
            Said::Refused => fake::refused(&order, AMOUNT),
            _ => fake::paid(&order, AMOUNT),
        };
        assert_eq!(engine::paytr_told(&ctx, &body).await?.said, *said);
        let once = road.rows("SELECT * FROM payment_try").await?;
        let again = engine::paytr_told(&ctx, &body).await?.said;
        assert_eq!(again, Said::Before);
        assert_eq!(road.rows("SELECT * FROM payment_try").await?, once);
    }
    if !closed_first {
        engine::dealt_with(road.ctx(), &order).await?;
    }
    let closed = kept(&road).await?;
    assert_eq!(closed[0]["state"], state);

    // The same return again is no news.
    road.at(began + Duration::minutes(6));
    assert_eq!(job(&road, &ctx).await?.asked, 1, "after the notice");
    assert_eq!(kept(&road).await?, closed);
    assert!(road.unplaced().await?.is_empty());

    road.paytr.knows(&order, &returned("1200"));
    road.at(began + Duration::minutes(20));
    assert_eq!(job(&road, &ctx).await?.asked, 1);
    assert_eq!(road.unplaced().await?, ["payment.paytr_given_back"]);
    engine::dealt_with(road.ctx(), &order).await?;

    // Eleven turns in all, as for an order no notice came for.
    let rest = five_days(&road, &ctx, began + Duration::minutes(20)).await?;
    assert_eq!(rest, 11 - 3);
    assert_eq!(kept(&road).await?[0]["state"], state);
    assert!(road.unplaced().await?.is_empty());
    assert_eq!(road.payments().await?, 0);

    let second = road.start().await?;
    assert_ne!(second, order);
    engine::paytr_told(&ctx, &fake::paid(&second, AMOUNT)).await?;
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

#[tokio::test]
async fn a_success_does_not_end_the_asking_about_a_closed_return() -> Result<()> {
    asked_to_the_last_turn(&[Said::Unplaced], true, "paid").await
}

#[tokio::test]
async fn a_refusal_does_not_end_the_asking_about_a_closed_return() -> Result<()> {
    asked_to_the_last_turn(&[Said::Refused], true, "refused").await
}

#[tokio::test]
async fn a_success_after_a_refusal_does_not_end_the_asking_about_a_closed_return() -> Result<()> {
    asked_to_the_last_turn(&[Said::Refused, Said::Unplaced], true, "paid").await
}

#[tokio::test]
async fn a_success_before_a_person_closed_the_return_does_not_end_the_asking() -> Result<()> {
    asked_to_the_last_turn(&[Said::Unplaced], false, "paid").await
}

#[tokio::test]
async fn a_refusal_before_a_person_closed_the_return_does_not_end_the_asking() -> Result<()> {
    asked_to_the_last_turn(&[Said::Refused], false, "refused").await
}

/// The notice comes while PayTR is being asked about an order whose return a
/// person closed, and the answer names one more return.
#[tokio::test]
async fn a_notice_during_the_question_does_not_end_the_asking() -> Result<()> {
    let (road, ctx, order, began) = returned_order().await?;
    engine::dealt_with(road.ctx(), &order).await?;
    road.at(began + Duration::minutes(6));
    road.paytr.knows(&order, &returned("60"));
    let held = held(&road.paytr);
    let noticed = async {
        held.asked.notified().await;
        let said = engine::paytr_told(&ctx, &fake::paid(&order, AMOUNT)).await;
        held.answer.notify_one();
        said
    };
    let (asked, said) = tokio::join!(job(&road, &ctx), noticed);
    assert_eq!(asked?.asked, 1);
    assert_eq!(said?.said, Said::Unplaced);
    assert_eq!(road.unplaced().await?, ["payment.paytr_given_back"]);
    let rest = five_days(&road, &ctx, began + Duration::minutes(6)).await?;
    assert_eq!(rest, 11 - 2);
    assert_eq!(road.payments().await?, 0);
    Ok(())
}

/// PayTR's status page says the success itself, with no return in the answer,
/// of an order whose return a person closed. That is one turn as any other:
/// the asking neither ends with it nor goes on for ever.
#[tokio::test]
async fn an_answer_of_success_is_one_turn_of_a_closed_return() -> Result<()> {
    let (road, ctx, order, began) = returned_order().await?;
    engine::dealt_with(road.ctx(), &order).await?;
    road.paytr.knows(&order, NO_RETURN);
    for (minutes, asked) in [(6, 1), (7, 0), (20, 1), (21, 0)] {
        road.at(began + Duration::minutes(minutes));
        assert_eq!(job(&road, &ctx).await?.asked, asked, "{minutes}");
        assert_eq!(kept(&road).await?[0]["state"], "paid", "{minutes}");
        assert!(road.unplaced().await?.is_empty(), "{minutes}");
    }
    let rest = five_days(&road, &ctx, began + Duration::minutes(21)).await?;
    assert_eq!(rest, 11 - 3);
    assert_eq!(road.payments().await?, 0);
    Ok(())
}

/// PayTR refused by its notice, and its status page then says that it took the
/// money: the money wins, as it does when two notices say so, and an order PayTR
/// gave money back of still takes no payment and lists nothing a person closed.
#[tokio::test]
async fn a_success_the_status_page_says_after_a_refusal_wins_as_a_notice_does() -> Result<()> {
    let mut ends = Vec::new();
    for by_notice in [true, false] {
        let (road, ctx, order, began) = returned_order().await?;
        engine::dealt_with(road.ctx(), &order).await?;
        engine::paytr_told(&ctx, &fake::refused(&order, AMOUNT)).await?;
        assert_eq!(kept(&road).await?[0]["state"], "refused");
        if by_notice {
            engine::paytr_told(&ctx, &fake::paid(&order, AMOUNT)).await?;
        } else {
            road.paytr.knows(&order, NO_RETURN);
            road.at(began + Duration::minutes(6));
            assert_eq!(job(&road, &ctx).await?.asked, 1);
        }
        assert!(road.unplaced().await?.is_empty(), "by notice {by_notice}");
        assert_eq!(road.payments().await?, 0, "by notice {by_notice}");
        ends.push(
            road.rows("SELECT state, unplaced, reason, dealt_at != NONE AS dealt FROM payment_try")
                .await?,
        );
    }
    assert_eq!(ends[0], ends[1]);
    assert_eq!(ends[0][0]["state"], "paid");
    Ok(())
}

/// PayTR named no return before its notice: the notice ends the asking.
#[tokio::test]
async fn a_notice_ends_the_asking_about_an_order_with_no_return() -> Result<()> {
    for (paid, payments) in [(true, 1), (false, 0)] {
        let road = Road::open(false).await?;
        let began = Utc::now();
        road.at(began);
        let order = road.start().await?;
        let ctx = machine(&road).await?;
        let body = if paid {
            fake::paid(&order, AMOUNT)
        } else {
            fake::refused(&order, AMOUNT)
        };
        engine::paytr_told(&ctx, &body).await?;
        let turns = road
            .rows("SELECT VALUE id FROM payment_try WHERE next_ask_at != NONE")
            .await?;
        assert!(turns.is_empty(), "paid {paid}: {turns:?}");
        road.paytr.knows(&order, &returned("1200"));
        assert_eq!(five_days(&road, &ctx, began).await?, 0, "paid {paid}");
        assert_eq!(road.ask().await?.asked, 0, "paid {paid}");
        assert_eq!(road.payments().await?, payments, "paid {paid}");
    }
    Ok(())
}

#[tokio::test]
async fn a_provider_order_keeps_its_net_amount_and_closers_name() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    left_half_way(&road, &order).await?;
    road.rows(
        "UPDATE app_user SET name='Seller', version+=1;
        UPDATE payment_transaction SET state='partly_refunded', refunded_kurus=20000, version+=1;
        UPDATE payment_try SET unplaced='payment.paytr_paid_twice'",
    )
    .await?;
    let listed = engine::look_at(road.ctx()).await?;
    assert_eq!(listed[0].amount, rust_decimal::Decimal::from(1000));
    engine::dealt_with(road.ctx(), &order).await?;
    road.rows("UPDATE payment_transaction SET state='refunded', refunded_kurus=120000, version+=1")
        .await?;
    let history = engine::dealt(road.ctx()).await?;
    assert_eq!(history[0].amount, listed[0].amount);
    assert_eq!(history[0].dealt_by.as_deref(), Some("Seller"));
    Ok(())
}

#[tokio::test]
async fn confirmed_returns_count_the_total_once() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Paid);
    let mut next_check = Utc::now();
    for (returns, expected) in [
        (r#"{"return_amount":"?"}"#, 0),
        (r#"{"return_amount":"1200","status":"failed"}"#, 0),
        (r#"{"return_amount":"1200","status":"pending"}"#, 0),
        (r#"{"return_amount":"400"}"#, 40000),
        (r#"{"return_amount":"400"}"#, 40000),
        (r#"{"return_amount":"400"},{"return_amount":"800"}"#, 120000),
    ] {
        next_check += Duration::hours(1);
        road.at(next_check);
        let answer = format!(
            r#"{{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1","returns":[{returns}]}}"#
        );
        road.paytr.knows(&order, &answer);
        road.ask().await?;
        assert_eq!(
            road.rows("SELECT refunded_kurus FROM payment_transaction")
                .await?[0]["refunded_kurus"],
            expected
        );
    }
    assert_eq!(road.rows("SELECT * FROM invoice_refund").await?.len(), 2);
    let page = engine::pay_page(road.ctx(), &road.link).await?;
    assert_eq!(
        page.refund.expect("refunded invoice").message(),
        "payment.refund.money"
    );
    Ok(())
}

#[tokio::test]
async fn panel_refunds_wait_for_one_decision_without_moving_money_again() -> Result<()> {
    let road = Road::open(false).await?;
    road.ready.handle.conn().query("DEFINE FIELD OVERWRITE trainings_refund_mail ON payment_transaction COMPUTED 'holder@example.com';
       CREATE credit_purchase:pack SET credits=100,amount_kurus=120000,currency='TRY',state='paid',transaction='panel';
       CREATE payment_transaction:panel SET document_kind='credit',document_id='pack',link='panel',provider='paytr',provider_ref='PANEL',amount_kurus=120000,currency='TRY',state='done';
       CREATE payment_try:PANEL SET payment=payment_transaction:panel,state='paid',test=true").await?.check()?;
    let start = Utc::now();
    for (step, amount, choice) in [(1, 400, "keep"), (2, 1200, "take")] {
        road.at(start + Duration::hours(step));
        road.paytr.knows("PANEL",&format!(r#"{{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1","returns":[{{"return_amount":"{amount}"}}]}}"#));
        road.ask().await?;
        let shown = road
            .ready
            .call("payment.refundable", json!({"id":"panel"}))
            .await?;
        assert_eq!(shown["outcome"], "pending");
        let mails = road
            .rows("SELECT body FROM mail WHERE address='holder@example.com'")
            .await?;
        assert_eq!(mails.len(), if step == 1 { 1 } else { 3 });
        assert!(mails.iter().any(|row| row["body"]
            == if step == 1 {
                "Part of your payment was refunded."
            } else {
                "Your payment was refunded."
            }));
        let answer = json!({"id":"panel","choice":choice,"decisionOnly":true,"seenUsage":shown["usage"],"version":shown["version"]});
        let paid = road.ready.call("payment.refund", answer.clone()).await?;
        assert_eq!(paid["takenBack"], choice == "take");
        let mails = road
            .rows("SELECT body FROM mail WHERE address='holder@example.com'")
            .await?;
        assert_eq!(mails.len(), if step == 1 { 2 } else { 4 });
        assert!(mails.iter().any(|row| row["body"]
            == if step == 1 {
                "Part of your payment was refunded and you can keep your purchase."
            } else {
                "You received a refund and your purchase was withdrawn."
            }));
        assert_eq!(paid["refundedKurus"], amount * 100);
        let shown = road
            .ready
            .call("payment.refundable", json!({"id":"panel"}))
            .await?;
        assert_eq!(
            shown["outcome"],
            if choice == "take" {
                "taken"
            } else {
                "kept_status"
            }
        );
        assert!(road.ready.call("payment.refund", answer).await.is_err());
        assert_eq!(
            engine::opened(road.ctx(), "panel").await?.refunded_kurus,
            amount * 100
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_old_provider_return_needs_review_even_if_unused() -> Result<()> {
    let road = Road::open(false).await?;
    road.ready.handle.conn().query("CREATE credit_purchase:old SET credits=100, amount_kurus=120000,currency='TRY',state='paid',transaction='older';
        CREATE credit_entry SET kind='purchase',credits=100,left_after=100,reference='purchase:old';
        UPSERT credit_wallet:the SET left=100,version=(version ?? 0)+1;
        CREATE payment_transaction:older SET document_kind='credit',document_id='old',link='older',provider='paytr',provider_ref='OLDER',amount_kurus=120000,currency='TRY',state='done';
        CREATE payment_try:OLDER SET payment=payment_transaction:older,state='paid',test=true").await?.check()?;
    road.paytr.knows("OLDER",r#"{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"1","returns":[{"return_amount":"1200"}]}"#);
    road.ask().await?;
    let shown = road
        .ready
        .call("payment.refundable", json!({"id":"older"}))
        .await?;
    assert_eq!(shown["usage"], "unused");
    assert_eq!(shown["outcome"], "pending");
    assert_eq!(
        road.rows("SELECT left FROM credit_wallet").await?[0]["left"],
        100
    );
    Ok(())
}

#[tokio::test]
async fn a_closed_review_outlives_its_payment() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    let ctx = road.ctx();
    let h = ctx.handle();
    h.guarded(
        "UPDATE payment_try SET state='lapsed', holds=NONE, page=NONE,
             unplaced='payment.paytr_paid_twice', dealt_at=time::now(),
             dealt_by=type::record('app_user',$user);
         DELETE payment_transaction;
         UPDATE _schema_version:payment SET version=19, fingerprint=NONE",
    )
    .bind("user", &ctx.principal().user)
    .run()
    .await?;
    assert!(xlarge_module_payment::migrate(h).await.expect("upgrade"));
    let history = engine::dealt(ctx).await.expect("open history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].order, order);
    assert_eq!(history[0].amount, rust_decimal::Decimal::ZERO);
    assert_eq!(history[0].currency, "TRY");
    Ok(())
}

#[tokio::test]
async fn a_missing_payment_cannot_be_closed_from_an_old_list() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    let ctx = road.ctx();
    ctx.handle()
        .guarded(
            "UPDATE payment_try SET state='lapsed', holds=NONE, page=NONE,
                 unplaced='payment.paytr_paid_twice';
             DELETE payment_transaction",
        )
        .run()
        .await?;
    assert!(engine::look_at(ctx).await?.is_empty());
    assert_eq!(
        engine::dealt_with(ctx, &order).await.unwrap_err().code,
        "payment.nothing_to_deal_with"
    );
    Ok(())
}
