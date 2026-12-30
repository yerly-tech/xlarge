//! The payer's road with PayTR (spec 185): opened, refused, paid, given back,
//! in whatever order PayTR's notice, the payer and the seller come. PayTR is
//! `paytr_fake`, in this process.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use xlarge_module_invoice::{collections, invoices, model::Voiding};
use xlarge_module_payment::engine::{self, Buyer, Said, Standing};
use xlarge_module_payment::paytr_fake::{self as fake, Fake};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::egress::stand_in_for_this_task;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::tenant;

use crate::books;
use crate::secrets::{Ready, ready};

/// One invoice of 1200 lira, and the pay link PayTR takes it by.
pub(crate) struct Road {
    pub(crate) ready: Ready,
    pub(crate) paytr: Fake,
    pub(crate) invoice: String,
    pub(crate) payment: String,
    pub(crate) link: String,
}

pub(crate) const AMOUNT: i64 = 120_000;
const RETURN: &str = "https://acme.example.test/pay/back";

pub(crate) fn payer() -> Buyer {
    Buyer {
        name: "Ayse Payer".into(),
        email: "payer@example.test".into(),
        address: "Payer Street 7".into(),
        phone: "05550001122".into(),
        ip: "203.0.113.77".into(),
    }
}

impl Road {
    pub(crate) async fn open(live: bool) -> Result<Self> {
        let ready = ready().await?;
        let invoice = books::one_invoice(&ready.db, "acme", &ready.owner, &ready.handle).await?;
        ready
            .call(
                "payment.save",
                json!({ "kind": "paytr", "enabled": true, "live": live, "version": 0,
                        "storeNumber": fake::STORE, "apiKey": fake::KEY,
                        "merchantSalt": fake::SALT }),
            )
            .await?;
        let opened = engine::open_paytr_link(&ready.owner, &invoice.id).await?;
        assert_eq!(opened.amount_kurus, AMOUNT);
        let link = engine::opened(&ready.owner, &opened.id).await?.link;
        Ok(Self {
            ready,
            paytr: Fake::new(),
            invoice: invoice.id,
            payment: opened.id,
            link,
        })
    }

    pub(crate) fn ctx(&self) -> &Ctx {
        &self.ready.owner
    }

    /// The payer opens PayTR's page. The order PayTR was given.
    pub(crate) async fn start(&self) -> Result<String> {
        stand_in_for_this_task(
            self.paytr.egress(),
            engine::pay_start(self.ctx(), &self.link, &payer(), "Invoice", RETURN, "en"),
        )
        .await?;
        Ok(self.paytr.opened().last().cloned().unwrap_or_default())
    }

    pub(crate) async fn told(&self, body: &[u8]) -> Result<Said> {
        Ok(engine::paytr_told(self.ctx(), body).await?.said)
    }

    pub(crate) async fn ask(&self) -> Result<engine::AskedAbout> {
        stand_in_for_this_task(self.paytr.egress(), engine::paytr_ask(self.ctx())).await
    }

    pub(crate) async fn standing(&self) -> Result<Standing> {
        Ok(engine::pay_page(self.ctx(), &self.link).await?.standing)
    }

    /// The payments the invoice has. The ledger writes one entry for each, and
    /// is handed the same number.
    pub(crate) async fn payments(&self) -> Result<usize> {
        let kept = invoices::get(&self.ready.handle, &self.invoice)
            .await?
            .payments
            .len();
        let entries = xlarge_module_invoice::published::to_post(&self.ready.owner, "UTC")
            .await?
            .into_iter()
            .filter(|entry| entry.document.starts_with("payment:"))
            .count();
        assert_eq!(kept, entries);
        Ok(kept)
    }

    pub(crate) async fn rows(&self, sql: &str) -> Result<Vec<Value>> {
        let mut response = self
            .ready
            .handle
            .conn()
            .query(sql)
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    }

    /// Why each order's money is on no payment, for those where it is not.
    pub(crate) async fn unplaced(&self) -> Result<Vec<String>> {
        Ok(engine::look_at(self.ctx())
            .await?
            .into_iter()
            .map(|row| row.why)
            .collect())
    }

    /// The store is switched to live or back while the link is out.
    pub(crate) async fn switch(&self, live: bool) -> Result<()> {
        self.ready
            .call(
                "payment.save",
                json!({ "kind": "paytr", "enabled": true, "live": live, "version": 1 }),
            )
            .await?;
        Ok(())
    }

    /// Every payment the invoice still counts.
    pub(crate) async fn void_what_is_paid(&self) -> Result<()> {
        for paid in invoices::get(&self.ready.handle, &self.invoice)
            .await?
            .payments
            .into_iter()
            .filter(|paid| paid.live)
        {
            collections::void_payment(
                self.ctx(),
                Voiding {
                    id: paid.id,
                    version: paid.version,
                    void_reason: Some("a test".into()),
                },
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) fn at(&self, at: DateTime<Utc>) {
        self.ready
            .db
            .set_clock(Clock::fixed(&at.to_rfc3339()).expect("an instant"));
    }
}

pub(crate) struct Overlap;

impl Overlap {
    pub(crate) fn on() -> Self {
        engine::overlap_for_test(true);
        Self
    }
}

impl Drop for Overlap {
    fn drop(&mut self) {
        engine::overlap_for_test(false);
    }
}

/// PayTR's page says success to the payer before its notice arrives. Until it
/// does the payer is told that we wait, never that it is paid.
#[tokio::test]
async fn the_payer_waits_until_the_notice_and_then_reads_paid() -> Result<()> {
    let road = Road::open(false).await?;
    let before = engine::pay_page(road.ctx(), &road.link).await?;
    assert_eq!(before.standing, Standing::Ready);
    assert!(before.test && before.page.is_none());
    assert!(
        !before.label.is_empty(),
        "the payer reads the invoice's number"
    );

    let order = road.start().await?;
    // The payer is back, or has not left: the books say the same.
    let waiting = engine::pay_page(road.ctx(), &road.link).await?;
    assert_eq!(waiting.standing, Standing::Waiting);
    assert_eq!(
        waiting.page.as_deref(),
        Some(format!("https://www.paytr.com/odeme/guvenli/page{order}").as_str())
    );
    assert_eq!(road.payments().await?, 0);

    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Paid);
    let paid = engine::pay_page(road.ctx(), &road.link).await?;
    assert_eq!(paid.standing, Standing::Paid);
    assert!(paid.test && paid.page.is_none());
    assert_eq!(road.payments().await?, 1);
    // The order is what a refund at PayTR names.
    let kept = engine::opened(road.ctx(), &road.payment).await?;
    assert_eq!(kept.provider_ref.as_deref(), Some(order.as_str()));
    // A test's money says so on the invoice too.
    let invoice = invoices::get(&road.ready.handle, &road.invoice).await?;
    assert_eq!(
        invoice.payments[0].reference.as_deref(),
        Some(format!("TEST {}", road.payment).as_str())
    );
    Ok(())
}

/// The notice before the payer is back: the page they come back to, and a
/// second press of the button, find it paid and ask PayTR for nothing.
#[tokio::test]
async fn a_notice_before_the_payer_is_back_leaves_nothing_to_pay() -> Result<()> {
    let road = Road::open(true).await?;
    let order = road.start().await?;
    let live = fake::notice(
        &order,
        "success",
        AMOUNT,
        "&payment_amount=120000&currency=TL",
    );
    assert_eq!(road.told(&live).await?, Said::Paid);
    assert_eq!(road.standing().await?, Standing::Paid);
    road.start().await?;
    assert_eq!(road.paytr.opened(), [order]);
    assert!(!engine::pay_page(road.ctx(), &road.link).await?.test);
    Ok(())
}

#[tokio::test]
async fn one_notice_delivered_twice_at_once_records_one_payment() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    let body = fake::paid(&order, AMOUNT);
    let said = {
        let _overlap = Overlap::on();
        let (left, right) = tokio::join!(road.told(&body), road.told(&body));
        [left?, right?]
    };
    assert_eq!(
        said.iter().filter(|said| **said == Said::Paid).count(),
        1,
        "{said:?}"
    );
    assert_eq!(road.payments().await?, 1);
    assert!(road.unplaced().await?.is_empty());
    Ok(())
}

/// PayTR refused, and then took it: under the same number, and under a new
/// one. A refusal that comes after the money moves nothing.
#[tokio::test]
async fn a_success_after_a_refusal_pays_and_the_reverse_moves_nothing() -> Result<()> {
    let road = Road::open(false).await?;
    let first = road.start().await?;
    let refused = fake::refused(&first, AMOUNT);
    assert_eq!(road.told(&refused).await?, Said::Refused);
    assert_eq!(road.standing().await?, Standing::Refused);
    assert_eq!(road.told(&refused).await?, Said::Before);
    assert_eq!(road.payments().await?, 0);

    // Another try has another number: PayTR takes one once.
    let second = road.start().await?;
    assert_ne!(first, second);
    assert_eq!(road.standing().await?, Standing::Waiting);
    // The first one's refusal again does not close the second.
    assert_eq!(road.told(&refused).await?, Said::Before);
    assert_eq!(road.standing().await?, Standing::Waiting);
    assert_eq!(road.told(&fake::paid(&second, AMOUNT)).await?, Said::Paid);
    let late = fake::refused(&second, AMOUNT);
    assert_eq!(road.told(&late).await?, Said::Before);
    assert_eq!(road.standing().await?, Standing::Paid);
    assert_eq!(road.payments().await?, 1);

    let road = Road::open(false).await?;
    let order = road.start().await?;
    road.told(&fake::refused(&order, AMOUNT)).await?;
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Paid);
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

/// A refusal and a success of one number at the same moment: the money wins,
/// whichever lands first.
#[tokio::test]
async fn a_refusal_and_a_success_at_once_end_paid() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    {
        let _overlap = Overlap::on();
        let (no, yes) = (fake::refused(&order, AMOUNT), fake::paid(&order, AMOUNT));
        let (left, right) = tokio::join!(road.told(&no), road.told(&yes));
        left?;
        assert_eq!(right?, Said::Paid);
    }
    assert_eq!(road.standing().await?, Standing::Paid);
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

/// A link made before links were drawn at random still opens its payment.
#[tokio::test]
async fn a_link_made_before_still_opens_its_payment() -> Result<()> {
    let mut road = Road::open(false).await?;
    road.link = xlarge_platform::ids::new_id();
    road.rows(&format!(
        "UPDATE payment_transaction SET link = '{}', version = version + 1",
        road.link
    ))
    .await?;
    assert_eq!(road.standing().await?, Standing::Ready);
    let order = road.start().await?;
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Paid);
    assert_eq!(road.standing().await?, Standing::Paid);
    Ok(())
}

/// Two payers of one link, or one who presses twice: one order, one page.
#[tokio::test]
async fn two_payers_at_once_open_one_order() -> Result<()> {
    let road = Road::open(false).await?;
    {
        let _overlap = Overlap::on();
        let (left, right) = tokio::join!(road.start(), road.start());
        left?;
        right?;
    }
    assert_eq!(road.paytr.opened().len(), 1);
    road.start().await?;
    assert_eq!(road.paytr.opened().len(), 1);
    // And one payment for one invoice: a second link is the first.
    let again = engine::open_paytr_link(road.ctx(), &road.invoice).await?;
    assert_eq!(again.id, road.payment);
    Ok(())
}

/// Two orders both paid: the first is the payment, and the second's money is
/// shown to a person. The invoice is paid once.
#[tokio::test]
async fn money_for_a_payment_already_paid_waits_for_a_person() -> Result<()> {
    let road = Road::open(false).await?;
    let first = road.start().await?;
    road.told(&fake::refused(&first, AMOUNT)).await?;
    let second = road.start().await?;
    {
        let _overlap = Overlap::on();
        let (a, b) = (fake::paid(&first, AMOUNT), fake::paid(&second, AMOUNT));
        let (left, right) = tokio::join!(road.told(&a), road.told(&b));
        let mut said = [left?.as_str(), right?.as_str()];
        said.sort_unstable();
        assert_eq!(said, ["paid", "unplaced"]);
    }
    assert_eq!(road.payments().await?, 1);
    assert_eq!(road.unplaced().await?, ["payment.paytr_paid_twice"]);
    // Repeated, it is not a third.
    assert_eq!(road.told(&fake::paid(&second, AMOUNT)).await?, Said::Before);
    assert_eq!(road.unplaced().await?.len(), 1);
    let shown = engine::for_document(
        road.ctx(),
        &json!({ "documentKind": "invoice", "documentId": road.invoice }),
    )
    .await?;
    assert_eq!(shown[0].note.as_deref(), Some("payment.paytr_paid_twice"));
    assert_eq!(shown[0].mode, Some("payment.mode.test"));
    Ok(())
}

/// Closed, given back and somebody else's: none of them is paid again.
#[tokio::test]
async fn a_notice_for_a_payment_that_is_over_does_not_reopen_it() -> Result<()> {
    // Given back: a repeated notice, and another order's money.
    let road = Road::open(false).await?;
    let first = road.start().await?;
    road.told(&fake::refused(&first, AMOUNT)).await?;
    let second = road.start().await?;
    road.told(&fake::paid(&second, AMOUNT)).await?;
    road.rows(
        "UPDATE payment_transaction SET state = 'refunded',
             refunded_kurus = amount_kurus, version = version + 1",
    )
    .await?;
    assert_eq!(road.told(&fake::paid(&second, AMOUNT)).await?, Said::Before);
    assert_eq!(
        road.told(&fake::paid(&first, AMOUNT)).await?,
        Said::Unplaced
    );
    assert_eq!(road.standing().await?, Standing::GivenBack);

    // Closed.
    let road = Road::open(false).await?;
    let order = road.start().await?;
    road.rows("UPDATE payment_transaction SET state = 'failed', version = version + 1")
        .await?;
    assert_eq!(
        road.told(&fake::paid(&order, AMOUNT)).await?,
        Said::Unplaced
    );
    assert_eq!(road.unplaced().await?, ["payment.paytr_closed"]);
    assert_eq!(road.standing().await?, Standing::Closed);
    assert_eq!(road.payments().await?, 0);

    // Another shop's order in the same store, and another provider's payment.
    let foreign = fake::paid("01FOREIGNORDER", AMOUNT);
    let why = road.told(&foreign).await.expect_err("not ours");
    assert_eq!(why.status, 404);
    road.ready
        .call(
            "payment.save",
            json!({ "kind": "demo", "enabled": true, "version": 0 }),
        )
        .await?;
    let demo = engine::begin(road.ctx(), "demo", "cart", "cart-1", AMOUNT, "TRY").await?;
    let why = road
        .told(&fake::paid(&demo.id, AMOUNT))
        .await
        .expect_err("not PayTR's");
    assert_eq!(why.field.as_deref(), Some("provider"));
    Ok(())
}

/// The invoice was paid another way while the link was out: its payer is not
/// sent to PayTR to pay it again.
#[tokio::test]
async fn an_invoice_paid_another_way_is_not_paid_again() -> Result<()> {
    let road = Road::open(false).await?;
    let invoice = invoices::get(&road.ready.handle, &road.invoice).await?;
    xlarge_module_invoice::published::record_payment(
        road.ctx(),
        xlarge_module_invoice::published::NewPayment {
            id: road.invoice.clone(),
            paid_on: road.ctx().today().to_string(),
            amount: invoice.open,
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    assert_eq!(road.standing().await?, Standing::Closed);
    let why = road.start().await.expect_err("nothing is owed");
    assert_eq!(why.code, "payment.nothing_due");
    assert!(road.paytr.sent().is_empty());
    Ok(())
}

/// PayTR would not open its page, or did not answer: the payer may try again
/// at once, and what the payer has to put right is refused before PayTR hears.
#[tokio::test]
async fn a_page_that_did_not_open_leaves_the_payment_free() -> Result<()> {
    let road = Road::open(false).await?;
    road.paytr.refuses(true);
    let why = road.start().await.expect_err("refused");
    assert_eq!(why.code, "payment.provider_refused");
    assert_eq!(road.standing().await?, Standing::Ready);
    road.paytr.refuses(false);
    road.paytr.is_down(true);
    assert!(road.start().await.is_err());
    assert_eq!(road.standing().await?, Standing::Ready);
    road.paytr.is_down(false);

    let sent = road.paytr.sent().len();
    let nobody = Buyer {
        phone: "  ".into(),
        ..payer()
    };
    let why = stand_in_for_this_task(
        road.paytr.egress(),
        engine::pay_start(road.ctx(), &road.link, &nobody, "Invoice", RETURN, "tr"),
    )
    .await
    .expect_err("no telephone");
    assert_eq!(why.field.as_deref(), Some("phone"));
    assert_eq!(road.paytr.sent().len(), sent);

    road.start().await?;
    assert_eq!(road.standing().await?, Standing::Waiting);
    let body = road.paytr.sent().last().cloned().expect("a call").1;
    assert!(body.contains("&test_mode=1&lang=en"), "{body}");
    Ok(())
}

fn known(amount: &str, total: &str, rest: &str) -> String {
    format!(
        r#"{{"status":"success","payment_amount":"{amount}","payment_total":"{total}",
            "payment_date":"2026-12-25","currency":"TL","kart_marka":"made up",
            "masked_pan":"97920358****9104","test_mode":"1"{rest}}}"#
    )
}

/// The notice never comes: PayTR is asked, and what it knows is taken as a
/// notice is. A notice that comes after all is the second.
#[tokio::test]
async fn a_payment_whose_notice_never_comes_is_asked_about() -> Result<()> {
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let order = road.start().await?;
    // The payer is still typing: PayTR knows nothing, and the order stays.
    road.at(began + Duration::minutes(6));
    let came_to = road.ask().await?;
    assert_eq!((came_to.asked, came_to.waiting), (1, 1));
    assert_eq!(road.standing().await?, Standing::Waiting);

    road.paytr.knows(&order, &known("1200", "1200,00", ""));
    let came_to = road.ask().await?;
    assert_eq!((came_to.asked, came_to.paid), (1, 1));
    assert_eq!(road.standing().await?, Standing::Paid);
    assert_eq!(road.payments().await?, 1);
    let asked = road.paytr.sent().last().cloned().expect("a call");
    assert_eq!(asked.0, "https://www.paytr.com/odeme/durum-sorgu");
    assert!(asked.1.starts_with(&format!(
        "merchant_id={}&merchant_oid={order}&paytr_token=",
        fake::STORE
    )));
    assert!(!asked.1.contains(fake::SALT));

    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Before);
    assert_eq!(road.payments().await?, 1);
    // Nothing is open any more, so PayTR is not asked.
    let calls = road.paytr.sent().len();
    assert_eq!(road.ask().await?.asked, 0);
    assert_eq!(road.paytr.sent().len(), calls);
    Ok(())
}

/// PayTR signs no test mark, so it has to be the order's own: what the store
/// was when the page was opened, whichever way it is switched since.
#[tokio::test]
async fn a_notice_of_the_other_kind_of_money_is_refused() -> Result<()> {
    const REAL: &str = "&payment_amount=120000&currency=TL";
    for live in [false, true] {
        let road = Road::open(live).await?;
        let order = road.start().await?;
        let test = fake::paid(&order, AMOUNT);
        let real = fake::notice(&order, "success", AMOUNT, REAL);
        let marked = fake::notice(&order, "success", AMOUNT, &format!("{REAL}&test_mode=yes"));
        let no_test = fake::notice(&order, "failed", AMOUNT, "&failed_reason_code=6");
        let (own, other, other_no) = if live {
            (&real, &test, fake::refused(&order, AMOUNT))
        } else {
            (&test, &real, no_test)
        };
        for store in [live, !live] {
            if store != live {
                road.switch(store).await?;
            }
            for wrong in [other, &other_no] {
                let why = road.told(wrong).await.expect_err("the other money");
                assert_eq!(why.code, "payment.not_settled", "live {live} now {store}");
            }
            let why = road.told(&marked).await.expect_err("no mark of PayTR's");
            assert_eq!(why.code, "payment.provider_bad_answer");
            assert_eq!(road.standing().await?, Standing::Waiting);
            assert_eq!(road.payments().await?, 0);
        }
        assert_eq!(road.told(own).await?, Said::Paid, "live {live}");
        assert_eq!(
            engine::pay_page(road.ctx(), &road.link).await?.test,
            !live,
            "it stays what it was opened as"
        );
        // Paid already, and the other mark is still not believed.
        assert!(road.told(other).await.is_err());
        assert_eq!(road.payments().await?, 1);
    }
    Ok(())
}

/// The same of what PayTR's status page answers, and a person is told.
#[tokio::test]
async fn an_answer_of_the_other_kind_of_money_is_left_to_a_person() -> Result<()> {
    for live in [false, true] {
        let road = Road::open(live).await?;
        let began = Utc::now();
        road.at(began);
        let order = road.start().await?;
        road.switch(!live).await?;
        road.at(began + Duration::minutes(40));
        let test = known("1200", "1200", "");
        let real = test.replace(r#""test_mode":"1""#, r#""test_mode":"0""#);
        let (own, other) = if live { (real, test) } else { (test, real) };
        road.paytr.knows(&order, &other);
        let machine = Ctx::system(&road.ready.db, &Store::in_memory(), "acme").await?;
        let came_to =
            stand_in_for_this_task(road.paytr.egress(), engine::paytr_ask(&machine)).await?;
        assert_eq!((came_to.asked, came_to.waiting), (1, 1), "live {live}");
        assert_eq!(road.unplaced().await?, ["payment.not_settled"]);
        assert_eq!(road.payments().await?, 0);
        road.paytr.knows(&order, &own);
        assert_eq!(road.ask().await?.paid, 1, "live {live}");
        assert_eq!(road.payments().await?, 1);
        assert!(road.unplaced().await?.is_empty());
    }
    Ok(())
}

/// PayTR took the money and the invoice did not take the payment: a person
/// reads it in the list with the reason, until it is recorded.
#[tokio::test]
async fn money_the_invoice_did_not_take_is_listed_until_it_is_recorded() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    // Part of it is paid in cash while the payer is at PayTR.
    xlarge_module_invoice::published::record_payment(
        road.ctx(),
        xlarge_module_invoice::published::NewPayment {
            id: road.invoice.clone(),
            paid_on: road.ctx().today().to_string(),
            amount: 1.into(),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    assert!(road.unplaced().await?.is_empty());
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Paid);
    let shown = road.ready.call("payment.settings", json!({})).await?;
    assert_eq!(shown["anyToLookAt"], true, "{shown}");
    let listed = shown["lookAt"].as_array().expect("a list");
    assert_eq!(listed.len(), 1, "{shown}");
    assert_eq!(listed[0]["order"], order.as_str());
    assert_eq!(listed[0]["why"], "payment.unrecorded.more_than_open");
    assert_eq!(listed[0]["currency"], "TRY");
    assert_eq!(listed[0]["test"], true);
    // PayTR says it again: still not taken, and still one line.
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Before);
    assert_eq!(
        road.unplaced().await?,
        ["payment.unrecorded.more_than_open"]
    );

    let input = json!({"invoice":road.invoice});
    assert!(!engine::offers(road.ctx(), &input).await?.paytr);
    assert_eq!(
        engine::open_paytr_link(road.ctx(), &road.invoice)
            .await
            .unwrap_err()
            .code,
        "payment.invoice_waiting"
    );
    road.void_what_is_paid().await?;
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Before);
    assert!(road.unplaced().await?.is_empty());
    let invoice = invoices::get(&road.ready.handle, &road.invoice).await?;
    assert_eq!(invoice.open, 0.into());
    Ok(())
}

/// The way back from a test that closed an invoice, as the help says it: the
/// payment is voided on the invoice, which is owed again. Neither PayTR's
/// notice, said again, nor the link pays it a second time.
#[tokio::test]
async fn a_test_s_payment_is_voided_on_the_invoice() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    road.told(&fake::paid(&order, AMOUNT)).await?;
    let paid = invoices::get(&road.ready.handle, &road.invoice).await?;
    assert_eq!(paid.open, 0.into());
    road.void_what_is_paid().await?;
    let owed = invoices::get(&road.ready.handle, &road.invoice).await?;
    assert_eq!(owed.open, 1200.into());
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Before);
    let owed = invoices::get(&road.ready.handle, &road.invoice).await?;
    assert_eq!(owed.open, 1200.into());
    // A new link collects the balance. The old link stays paid.
    let again = engine::open_paytr_link(road.ctx(), &road.invoice).await?;
    assert_ne!(again.id, road.payment);
    assert_eq!(again.state, "pending");
    assert_eq!(road.standing().await?, Standing::Paid);
    Ok(())
}

/// The page closed and PayTR knows no payment: the payer may try again, and
/// money that comes for the old number after all is still taken.
#[tokio::test]
async fn an_order_nobody_paid_is_closed_once_its_page_is() -> Result<()> {
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let order = road.start().await?;
    road.at(began + Duration::minutes(34));
    // The page is closed, and PayTR's books are given a little longer.
    assert_eq!(road.ask().await?.waiting, 1);
    let still = engine::pay_page(road.ctx(), &road.link).await?;
    assert_eq!(still.standing, Standing::Waiting);
    assert_eq!(still.page, None, "a closed page is not offered");
    assert_eq!(road.unplaced().await?, ["payment.paytr_not_said"]);
    road.at(began + Duration::minutes(36));
    assert_eq!(road.ask().await?.lapsed, 1);
    assert_eq!(road.standing().await?, Standing::Ready);
    assert!(road.unplaced().await?.is_empty());
    assert_eq!(road.told(&fake::paid(&order, AMOUNT)).await?, Said::Paid);
    assert_eq!(road.payments().await?, 1);
    Ok(())
}

/// What PayTR answers for another amount, a refund made there, or nothing
/// readable is not believed: the payment stays, for a person to see.
#[tokio::test]
async fn an_answer_that_does_not_fit_is_left_to_a_person() -> Result<()> {
    let road = Road::open(false).await?;
    let began = Utc::now();
    road.at(began);
    let order = road.start().await?;
    road.at(began + Duration::minutes(40));
    for (answer, why) in [
        (known("12", "12", ""), "payment.not_settled"),
        (known("1200", "1100", ""), "payment.not_settled"),
        (known("1.200", "1.200", ""), "payment.provider_bad_answer"),
        ("not json".into(), "payment.provider_bad_answer"),
        (
            r#"{"status":"error","err_no":"001","err_msg":"made up"}"#.into(),
            "payment.provider_refused",
        ),
        (
            known("1200", "1200", r#","returns":[{"return_amount":"1200"}]"#),
            "payment.paytr_given_back",
        ),
        // Said once, it is not forgotten for what PayTR answers after.
        ("not json".into(), "payment.paytr_given_back"),
    ] {
        road.paytr.knows(&order, &answer);
        assert_eq!(road.ask().await?.waiting, 1, "{answer}");
        assert_eq!(road.unplaced().await?, [why], "{answer}");
        assert_eq!(road.payments().await?, 0, "{answer}");
    }
    let shown = road.ready.call("payment.settings", json!({})).await?;
    assert_eq!(shown["anyToLookAt"], true, "{shown}");
    assert_eq!(shown["lookAt"][0]["order"], order.as_str(), "{shown}");
    assert_eq!(shown["lookAt"][0]["test"], true, "{shown}");
    Ok(())
}

/// The job asks when it is an order's turn, less and less often, and stops.
/// A person may still ask.
#[tokio::test]
async fn the_job_asks_less_often_and_then_leaves_it_to_a_person() -> Result<()> {
    let road = Road::open(false).await?;
    let mut now = Utc::now();
    road.at(now);
    road.start().await?;
    road.paytr.is_down(true);
    let machine = Ctx::system(&road.ready.db, &Store::in_memory(), "acme").await?;
    let pass = || stand_in_for_this_task(road.paytr.egress(), engine::paytr_ask(&machine));
    assert_eq!(pass().await?.asked, 0, "not its turn yet");
    let mut asked = 0;
    // Five days of the job, every five minutes.
    for _ in 0..(5 * 24 * 12) {
        now += Duration::minutes(5);
        road.at(now);
        asked += pass().await?.asked;
    }
    assert_eq!(asked, 11);
    assert_eq!(road.standing().await?, Standing::Waiting);
    assert_eq!(road.unplaced().await?, ["egress.unreachable"]);
    road.paytr.is_down(false);
    assert_eq!(road.ask().await?.lapsed, 1);
    Ok(())
}

/// Nothing of the store's secrets, the payer, the card or PayTR's page is in
/// the log, a row a takeout carries, or the takeout.
#[tokio::test]
async fn the_road_leaves_no_secret_and_no_payer_behind() -> Result<()> {
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);

    let road = Road::open(false).await?;
    let first = road.start().await?;
    // While the page is open, which is when its address is kept.
    let open = tenant::export(&road.ready.db, &Store::in_memory(), "acme").await?;
    let forged = fake::notice_by("other", fake::SALT, &first, "success", AMOUNT, "");
    assert!(road.told(&forged).await.is_err());
    road.told(&fake::refused(&first, AMOUNT)).await?;
    let second = road.start().await?;
    road.paytr.is_down(true);
    road.ask().await?;
    road.paytr.is_down(false);
    road.paytr.knows(&second, &known("1200", "1200", ""));
    road.ask().await?;
    assert_eq!(road.standing().await?, Standing::Paid);

    let closed = tenant::export(&road.ready.db, &Store::in_memory(), "acme").await?;
    let logs = log.text();
    assert!(
        logs.contains("PayTR could not be asked"),
        "the log was read: {} bytes",
        logs.len()
    );
    let who = payer();
    let hash = String::from_utf8(fake::refused(&first, AMOUNT))
        .expect("text")
        .rsplit("hash=")
        .next()
        .expect("a hash")
        .replace("%2B", "+")
        .replace("%2F", "/")
        .replace("%3D", "=");
    for secret in [
        &format!("\"{}\"", fake::KEY),
        fake::SALT,
        &hash,
        &format!("page{first}"),
        &format!("page{second}"),
        // Eight digits: six are the microseconds of one log line in a million.
        "97920358",
        &who.name,
        &who.email,
        &who.address,
        &who.phone,
        &who.ip,
    ] {
        for (place, text) in [("log", &logs), ("takeout", &open), ("takeout", &closed)] {
            assert!(!text.contains(secret), "{secret} is in the {place}");
        }
    }
    Ok(())
}

/// A dinar has three places and its invoice counts at two. PayTR's road gives
/// the answers the card's gives: neither opens a link in dinars, and a link
/// already out for an amount the invoice cannot record asks nobody for it.
#[tokio::test]
async fn a_three_place_invoice_is_answered_as_on_the_card_s_road() -> Result<()> {
    let ready = ready().await?;
    let invoice = books::an_invoice(
        &ready.db,
        "acme",
        &ready.owner,
        &ready.handle,
        (Some("KWD"), "10", "KDV0", Some("41.50")),
    )
    .await?;
    assert_eq!(invoice.places, 2, "what the invoice counts at");
    for save in [
        json!({ "kind": "paytr", "enabled": true, "live": false, "version": 0,
                "storeNumber": fake::STORE, "apiKey": fake::KEY, "merchantSalt": fake::SALT }),
        json!({ "kind": "iyzico", "enabled": true, "version": 0,
                "apiKey": "acme-key", "secret": "acme-secret" }),
        json!({ "kind": "demo", "enabled": true, "version": 0 }),
    ] {
        ready.call("payment.save", save).await?;
    }
    for (provider, code) in [
        ("iyzico", "payment.currency"),
        ("paytr", "payment.provider_currency"),
    ] {
        let err = engine::open_link(&ready.owner, provider, "invoice", &invoice.id)
            .await
            .expect_err("no card provider here takes dinars");
        assert_eq!(err.code, code);
    }
    let err = engine::begin(&ready.owner, "demo", "invoice", &invoice.id, 1005, "KWD")
        .await
        .expect_err("a third decimal");
    assert_eq!(err.code, "payment.amount_places");

    // A link an earlier version left out, for 1.005.
    let opened = engine::begin(&ready.owner, "demo", "invoice", &invoice.id, 1010, "KWD").await?;
    let link = engine::opened(&ready.owner, &opened.id).await?.link;
    let left_out = |provider: &'static str| {
        ready
            .handle
            .conn()
            .query("OPTION IMPORT; UPDATE payment_transaction SET provider = $provider, amount_kurus = 1005")
            .bind(("provider", provider))
    };
    left_out("iyzico").await?.check()?;
    let person = engine::Payer {
        id: "payer".into(),
        name: "Ayse".into(),
        surname: "Payer".into(),
        email: "payer@example.test".into(),
        identity_number: "11111111111".into(),
        address: "Payer Street 7".into(),
        city: "Istanbul".into(),
        country: "Turkey".into(),
        zip: "34000".into(),
        ip: "203.0.113.77".into(),
    };
    let card = engine::checkout(&ready.owner, &opened.id, person, RETURN)
        .await
        .expect_err("the card's road");
    left_out("paytr").await?.check()?;
    let paytr = Fake::new();
    let started = stand_in_for_this_task(
        paytr.egress(),
        engine::pay_start(&ready.owner, &link, &payer(), "Invoice", RETURN, "en"),
    )
    .await
    .expect_err("PayTR's road");
    assert_eq!(
        (card.code.as_str(), started.code.as_str()),
        ("payment.amount_places", "payment.amount_places")
    );
    assert!(paytr.opened().is_empty(), "PayTR was asked for nothing");
    let mut orders = ready
        .handle
        .conn()
        .query("SELECT VALUE state FROM payment_try")
        .await?;
    let orders: Vec<String> = orders.take(0)?;
    assert!(orders.is_empty(), "no order holds the payment");
    Ok(())
}

#[tokio::test]
async fn retired_invoice_transfer_after_late_card_payment_needs_review() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    road.ready
        .handle
        .guarded(
            "UPDATE payment_transaction SET state='failed', version+=1;
        CREATE payment_transaction:replacement SET provider='transfer', document_kind='invoice',
        document_id=$invoice,amount_kurus=120000,currency='TRY',link='replacement'",
        )
        .bind("invoice", &road.invoice)
        .run()
        .await?;
    road.told(&fake::paid(&order, AMOUNT)).await?;
    assert_eq!(
        engine::opened(road.ctx(), "replacement").await?.state,
        "failed"
    );
    engine::confirm(road.ctx(), "replacement").await?;
    assert!(
        road.unplaced()
            .await?
            .contains(&"payment.transfer_retired".to_string())
    );
    assert_eq!(road.payments().await?, 0);
    Ok(())
}

#[tokio::test]
async fn invoice_reopens_for_the_balance_and_keeps_the_old_notice() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    xlarge_module_invoice::published::record_payment(
        road.ctx(),
        xlarge_module_invoice::published::NewPayment {
            id: road.invoice.clone(),
            paid_on: road.ctx().today().to_string(),
            amount: 200.into(),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    let open = || engine::open_paytr_link(road.ctx(), &road.invoice);
    let (a, b) = tokio::join!(open(), open());
    let next = a?;
    assert_eq!(next.amount_kurus, 100_000);
    assert_eq!(next.id, b?.id);
    assert_ne!(next.id, road.payment);
    let late = fake::paid(&order, AMOUNT);
    assert!(
        xlarge_platform::db::stopped_after(|s| s.contains("LET $unplaced"), road.told(&late))
            .await
            .is_none()
    );
    assert_eq!(road.told(&late).await?, Said::Before);
    assert_eq!(road.unplaced().await?.len(), 1);
    let shown = engine::for_document(road.ctx(), &json!({"invoice":road.invoice})).await?;
    let replacement = engine::opened(road.ctx(), &next.id).await?;
    assert_eq!(replacement.state, "failed");
    assert_eq!(
        engine::pay_page(road.ctx(), &replacement.link)
            .await?
            .standing,
        Standing::Closed
    );
    assert!(shown[0].note.is_some());
    assert_eq!(
        engine::open_paytr_link(road.ctx(), &road.invoice)
            .await
            .unwrap_err()
            .code,
        "payment.invoice_waiting"
    );
    engine::dealt_with(road.ctx(), &order).await?;
    assert_eq!(
        engine::open_paytr_link(road.ctx(), &road.invoice)
            .await?
            .amount_kurus,
        100_000
    );
    Ok(())
}

#[tokio::test]
async fn a_later_attempt_keeps_the_invoice_warning() -> Result<()> {
    let road = Road::open(false).await?;
    let order = road.start().await?;
    road.told(&fake::paid(&order, AMOUNT)).await?;
    road.rows("UPDATE payment_transaction SET invoice_payment=NONE, unrecorded='invoice.no_rate_for_the_day',version+=1").await?;
    road.ready.handle.guarded("CREATE payment_transaction:another SET document_kind='invoice',document_id=$invoice,provider='paytr',link='another',currency='TRY',amount_kurus=120000").bind("invoice",&road.invoice).run().await?;
    let shown = engine::for_document(road.ctx(), &json!({"invoice":road.invoice})).await?;
    assert_eq!(shown[0].note.as_deref(), Some("payment.note.unrecorded"));
    Ok(())
}

#[tokio::test]
async fn invoice_reopens_after_failure_and_full_refund() -> Result<()> {
    let road = Road::open(false).await?;
    road.rows("UPDATE payment_transaction SET state = 'failed', version += 1")
        .await?;
    let again = engine::open_paytr_link(road.ctx(), &road.invoice).await?;
    assert_eq!(again.state, "pending");
    let link = engine::opened(road.ctx(), &again.id).await?.link;
    stand_in_for_this_task(
        road.paytr.egress(),
        engine::pay_start(road.ctx(), &link, &payer(), "Invoice", RETURN, "en"),
    )
    .await?;
    let order = road.paytr.opened().last().cloned().unwrap();
    road.told(&fake::paid(&order, AMOUNT)).await?;
    // The provider returned the whole payment.
    road.rows("UPDATE payment_transaction SET state='refunded',refunded_kurus=amount_kurus,version+=1 WHERE state='done'").await?;
    road.void_what_is_paid().await?;
    let next = engine::open_paytr_link(road.ctx(), &road.invoice).await?;
    assert_eq!(next.state, "pending");
    assert_ne!(again.id, next.id);
    assert_eq!(next.amount_kurus, AMOUNT);
    Ok(())
}

#[tokio::test]
async fn unused_link_shows_the_remaining_balance_before_start() -> Result<()> {
    let road = Road::open(false).await?;
    xlarge_module_invoice::published::record_payment(
        road.ctx(),
        xlarge_module_invoice::published::NewPayment {
            id: road.invoice.clone(),
            paid_on: road.ctx().today().to_string(),
            amount: 200.into(),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    let page = engine::pay_page(road.ctx(), &road.link).await?;
    assert_eq!(page.standing, Standing::Ready);
    assert_eq!(page.amount, 1000.into());
    let order = road.start().await?;
    assert_eq!(road.told(&fake::paid(&order, 100_000)).await?, Said::Paid);
    Ok(())
}

#[tokio::test]
async fn a_stop_while_replacing_an_invoice_link_leaves_the_balance_payable() -> Result<()> {
    let road = Road::open(false).await?;
    road.start().await?;
    xlarge_module_invoice::published::record_payment(
        road.ctx(),
        xlarge_module_invoice::published::NewPayment {
            id: road.invoice.clone(),
            paid_on: road.ctx().today().to_string(),
            amount: 200.into(),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    assert!(
        xlarge_platform::db::stopped_after(
            |body| body.contains("LET $replace"),
            engine::open_paytr_link(road.ctx(), &road.invoice)
        )
        .await
        .is_none()
    );
    let next = engine::open_paytr_link(road.ctx(), &road.invoice).await?;
    assert_eq!(next.amount_kurus, 100_000);
    assert_eq!(next.state, "pending");
    assert_eq!(road.standing().await?, Standing::Closed);
    Ok(())
}
