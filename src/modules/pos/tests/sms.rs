//! A receipt by SMS at the till (spec 192): a completed sale's one text goes
//! through the communication module's port; a workspace without it says so.

use std::sync::LazyLock;

use xlarge_module_pos::counter;
use xlarge_module_pos::model::{NewLine, NewSale, Paying, TillChange};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::sms;
use xlarge_platform::sms::fake::{Asked, Fake};

use crate::rules::{d, ready};

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);
static FAKE: LazyLock<Fake> = LazyLock::new(Fake::new);

#[tokio::test]
async fn a_completed_sale_receipt_goes_by_sms() -> Result<()> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let _ = sms::stand_in(&*FAKE);
    let world = ready().await?;
    xlarge_platform::entitlement::grant(
        &world.db,
        "acme",
        "communication",
        Some("a test".into()),
        None,
    )
    .await?;
    xlarge_module_communication::migrate(&world.handle).await?;
    xlarge_module_partners::credits::top_up(&world.handle, 100, None, None).await?;
    let grant =
        identity::sign_in(&world.handle, "clerk@example.com", "a long enough password").await?;
    let clerk = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    xlarge_module_communication::sms::set_settings(
        &world.owner,
        xlarge_module_communication::sms::Setting {
            open: true,
            provider: "netgsm".into(),
            sender: Some("ACME".into()),
            key: Some("user\npass".into()),
            version: None,
        },
    )
    .await?;
    let sale = counter::open(
        &clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let sale = counter::add_line(
        &clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("1"),
            price: None,
        },
    )
    .await?;
    let sold = counter::complete(
        &clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("120")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    crate::rules::sale_buttons(&world.clerk, &sold.row.id, &[("sms", false)]).await?;
    crate::rules::sale_buttons(&clerk, &sold.row.id, &[("sms", true)]).await?;
    let code = sold.row.code.clone().expect("a sale code");
    FAKE.script([Ok("P-1".to_string())]);
    let sent = counter::sms_receipt(
        &clerk,
        &xlarge_module_pos::model::SmsReceipt {
            id: sold.row.id.clone(),
            phone: "0555 111 22 33".into(),
        },
    )
    .await?;
    assert_eq!(sent["id"], "P-1");
    assert_eq!(sent["to"], "+905551112233");
    match FAKE.asked().last().expect("a send") {
        Asked::Send(message) => {
            assert!(message.body.contains(&code), "{}", message.body);
            assert!(message.body.contains("120"), "{}", message.body);
        }
        other => panic!("expected one send, got {other:?}"),
    }
    // The till's own template replaces the plain line (spec 196).
    let till = counter::till(clerk.handle(), &world.till).await?;
    counter::change_till(
        clerk.handle(),
        TillChange {
            id: till.id,
            version: Some(till.version),
            name: None,
            active: None,
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: Some("Order {code} came to {amount} {currency} at {till}".into()),
        },
    )
    .await?;
    FAKE.script([Ok("P-2".to_string())]);
    let again = counter::sms_receipt(
        &clerk,
        &xlarge_module_pos::model::SmsReceipt {
            id: sold.row.id.clone(),
            phone: "0555 111 22 33".into(),
        },
    )
    .await?;
    let body = again["body"].as_str().expect("the filled template");
    assert_eq!(
        body,
        format!(
            "Order {code} came to {} {} at {}",
            sold.due.normalize(),
            sold.currency,
            sold.row.till_name
        )
    );
    Ok(())
}

#[tokio::test]
async fn a_workspace_without_communication_says_sms_is_not_set_up() -> Result<()> {
    let world = ready().await?;
    let sale = counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let refused = counter::sms_receipt(
        &world.clerk,
        &xlarge_module_pos::model::SmsReceipt {
            id: sale.row.id,
            phone: "0555 111 22 33".into(),
        },
    )
    .await;
    assert_eq!(
        refused.expect_err("no communication").code,
        "pos.sms_not_configured"
    );
    Ok(())
}
