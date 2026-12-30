//! The iyzico port and its fake (spec 171): IYZWSv2, initialize and
//! retrieve, the webhook V3 header, sandbox and live hosts. Amounts are
//! whole minor units.

use xlarge_platform::error::Result;
use xlarge_platform::iyzico::{self, LIVE_HOST, SANDBOX_HOST, fake::Fake, webhook_ok};

#[test]
fn the_amount_string_is_exact_for_the_listed_lira() {
    assert_eq!(iyzico::amount_string(1).expect("0.01"), "0.01");
    assert_eq!(iyzico::amount_string(34_900).expect("349"), "349.00");
    assert_eq!(iyzico::amount_string(249_000).expect("2490"), "2490.00");
    assert_eq!(iyzico::amount_string(2_999_000).expect("29990"), "29990.00");
    assert_eq!(iyzico::amount_kurus("0.01").expect("back"), 1);
    assert_eq!(iyzico::amount_kurus("349.00").expect("back"), 34_900);
    assert_eq!(iyzico::amount_kurus("349.0").expect("one place"), 34_900);
    assert_eq!(iyzico::amount_kurus("2490.00").expect("back"), 249_000);
    assert_eq!(iyzico::amount_kurus("29990.00").expect("back"), 2_999_000);
    assert!(iyzico::amount_string(-1).is_err());
    assert!(iyzico::amount_kurus("349").is_err());
    assert!(iyzico::amount_kurus("3.4e2").is_err());
}

#[test]
fn iyzws_v2_signs_the_random_key_the_path_and_the_body() {
    let keys = iyzico::Keys::new("api-key", "secret").expect("keys");
    let body = br#"{"conversationId":"ord-1"}"#;
    let header = iyzico::authorization(&keys, "rnd-1", iyzico::INIT_PATH, body);
    assert!(header.starts_with("IYZWSv2 "));
    assert!(iyzico::authorization_ok(
        &keys,
        &header,
        iyzico::INIT_PATH,
        body
    ));
    assert!(!iyzico::authorization_ok(
        &keys,
        &header,
        iyzico::RETRIEVE_PATH,
        body
    ));
    assert!(!iyzico::authorization_ok(
        &keys,
        &header,
        iyzico::INIT_PATH,
        b"{}"
    ));
    let other = iyzico::Keys::new("api-key", "other").expect("other");
    assert!(!iyzico::authorization_ok(
        &other,
        &header,
        iyzico::INIT_PATH,
        body
    ));
}

#[test]
fn a_webhook_with_a_wrong_or_missing_header_is_refused() {
    let secret = b"webhook-secret";
    let header = iyzico::webhook_signature(
        secret,
        "CHECKOUT_FORM_AUTH",
        "pay-1",
        "tok-1",
        "ord-1",
        "SUCCESS",
    );
    assert!(webhook_ok(
        secret,
        Some(&header),
        "CHECKOUT_FORM_AUTH",
        "pay-1",
        "tok-1",
        "ord-1",
        "SUCCESS"
    ));
    assert!(
        !webhook_ok(
            secret,
            None,
            "CHECKOUT_FORM_AUTH",
            "pay-1",
            "tok-1",
            "ord-1",
            "SUCCESS"
        ),
        "missing"
    );
    assert!(
        !webhook_ok(
            secret,
            Some(""),
            "CHECKOUT_FORM_AUTH",
            "pay-1",
            "tok-1",
            "ord-1",
            "SUCCESS"
        ),
        "empty"
    );
    assert!(
        !webhook_ok(
            secret,
            Some("deadbeef"),
            "CHECKOUT_FORM_AUTH",
            "pay-1",
            "tok-1",
            "ord-1",
            "SUCCESS"
        ),
        "wrong"
    );
    assert!(!webhook_ok(
        secret,
        Some(&header),
        "CHECKOUT_FORM_AUTH",
        "pay-1",
        "tok-1",
        "ord-1",
        "FAILURE"
    ));
}

#[test]
fn sandbox_and_live_hosts_are_the_iyzico_ones() {
    assert_eq!(iyzico::host_of(false), SANDBOX_HOST);
    assert_eq!(iyzico::host_of(true), LIVE_HOST);
    assert_eq!(iyzico::base(false), "https://sandbox-api.iyzipay.com");
    assert_eq!(iyzico::base(true), "https://api.iyzipay.com");
    assert!(!iyzico::live_from(None));
    assert!(!iyzico::live_from(Some("off")));
    assert!(iyzico::live_from(Some("on")));
}

#[test]
fn keys_do_not_show_in_debug() {
    let keys = iyzico::Keys::new("visible-key", "visible-secret").expect("keys");
    let shown = format!("{keys:?}");
    assert_eq!(shown, "Keys");
    assert!(!shown.contains("visible-key"));
    assert!(!shown.contains("visible-secret"));
}

#[tokio::test]
async fn the_fake_initializes_and_retrieves_a_month() -> Result<()> {
    let fake = Fake::new("api-key", "secret")?;
    let egress = fake.egress();
    let keys = fake.keys();
    let started =
        iyzico::initialize(&egress, &keys, false, &Fake::checkout("ord-month", 34_900)).await?;
    assert!(!started.token.is_empty());
    assert!(started.payment_page_url.contains(&started.token));
    let found = iyzico::retrieve(&egress, &keys, false, &started.token, "ord-month").await?;
    assert_eq!(found.conversation_id, "ord-month");
    assert_eq!(found.payment_status, "SUCCESS");
    assert_eq!(found.paid_kurus, 34_900);

    let live = iyzico::initialize(&egress, &keys, true, &Fake::checkout("ord-live", 1)).await?;
    let live_found = iyzico::retrieve(&egress, &keys, true, &live.token, "ord-live").await?;
    assert_eq!(live_found.paid_kurus, 1);

    let header = fake.webhook_header("CHECKOUT_FORM_AUTH", "pay-1", "ord-month", "SUCCESS");
    assert!(webhook_ok(
        keys.secret(),
        Some(&header),
        "CHECKOUT_FORM_AUTH",
        "pay-1",
        &started.token,
        "ord-month",
        "SUCCESS"
    ));
    Ok(())
}

#[tokio::test]
async fn the_fake_refuses_a_wrong_signature() -> Result<()> {
    let fake = Fake::new("api-key", "secret")?;
    let other = iyzico::Keys::new("api-key", "other")?;
    let err = iyzico::initialize(
        &fake.egress(),
        &other,
        false,
        &Fake::checkout("ord-bad", 100),
    )
    .await
    .expect_err("wrong secret");
    assert_eq!(err.code, "iyzico.refused");
    Ok(())
}

#[tokio::test]
async fn an_incomplete_initialization_is_not_a_definite_refusal() -> Result<()> {
    use std::sync::Arc;
    use xlarge_platform::egress::{Answer, Egress};

    let keys = Fake::new("api-key", "secret")?.keys();
    for body in ["", "{}", r#"{"status":"success","token":"first"}"#] {
        let egress = Egress::stand_in(
            Arc::new(|_| Box::pin(async { Ok(vec![[93, 184, 216, 34].into()]) })),
            Arc::new(move |_| {
                Box::pin(async move {
                    Ok(Answer {
                        status: 200,
                        body: body.as_bytes().to_vec(),
                    })
                })
            }),
        );
        let err = iyzico::initialize(&egress, &keys, false, &Fake::checkout("cart", 100))
            .await
            .expect_err("unknown page");
        assert_eq!(err.code, "iyzico.unreachable");
    }
    Ok(())
}

/// iyzico words a page nobody has paid on as a failure, with the code as text
/// or as a number.
#[tokio::test]
async fn a_page_nobody_paid_on_is_told_from_one_that_is_gone() -> Result<()> {
    use std::sync::Arc;
    use xlarge_platform::egress::{Answer, Egress};

    let keys = Fake::new("api-key", "secret")?.keys();
    for (body, expected) in [
        (
            r#"{"status":"failure","errorCode":"5122"}"#,
            Some("PENDING"),
        ),
        (r#"{"status":"failure","errorCode":5122}"#, Some("PENDING")),
        (
            r#"{"status":"failure","errorCode":"5124"}"#,
            Some("EXPIRED"),
        ),
        (
            r#"{"status":"failure","errorCode":"10051"}"#,
            Some("PENDING"),
        ),
        (r#"{"status":"failure","errorCode":"1000"}"#, None),
        (r#"{"status":"failure"}"#, None),
    ] {
        let egress = Egress::stand_in(
            Arc::new(|_| Box::pin(async { Ok(vec![[93, 184, 216, 34].into()]) })),
            Arc::new(move |_| {
                Box::pin(async move {
                    Ok(Answer {
                        status: 200,
                        body: body.as_bytes().to_vec(),
                    })
                })
            }),
        );
        let said = iyzico::retrieve(&egress, &keys, false, "token", "cart").await;
        match expected {
            Some(status) => {
                let said = said?;
                assert_eq!(said.payment_status, status);
                assert_eq!(
                    (said.paid_kurus, said.conversation_id.as_str()),
                    (0, "cart")
                );
            }
            None => assert_eq!(said.expect_err("refused").code, "iyzico.refused"),
        }
    }
    Ok(())
}

/// The answer iyzico documents for a paid form has its amount as a number.
#[tokio::test]
async fn a_paid_amount_is_read_as_a_number_or_as_text() -> Result<()> {
    use std::sync::Arc;
    use xlarge_platform::egress::{Answer, Egress};

    let keys = Fake::new("api-key", "secret")?.keys();
    for (paid, kurus) in [
        ("6", Some(600)),
        ("65.5", Some(6_550)),
        ("29990.01", Some(2_999_001)),
        ("349.00", Some(34_900)),
        ("\"349.00\"", Some(34_900)),
        ("0.2094", None),
        ("-6", None),
        ("1e30", None),
        ("null", None),
    ] {
        let egress = Egress::stand_in(
            Arc::new(|_| Box::pin(async { Ok(vec![[93, 184, 216, 34].into()]) })),
            Arc::new(move |_| {
                Box::pin(async move {
                    Ok(Answer {
                        status: 200,
                        body: format!(
                            r#"{{"status":"success","conversationId":"cart","price":6,
                                "paidPrice":{paid},"paymentId":"24478123","token":"token",
                                "paymentStatus":"SUCCESS"}}"#
                        )
                        .into_bytes(),
                    })
                })
            }),
        );
        let said = iyzico::retrieve(&egress, &keys, false, "token", "cart").await;
        match kurus {
            Some(kurus) => assert_eq!(said?.paid_kurus, kurus, "{paid}"),
            None => assert!(said.is_err(), "{paid}"),
        }
    }
    Ok(())
}
