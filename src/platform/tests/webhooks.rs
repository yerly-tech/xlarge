//! Webhooks (spec 023): an event reaches the address its owner gave, signed
//! over its moment and its body; a failing address is tried again on the
//! ladder and the fifth failure is a dead letter, sent again only by hand; a
//! day of nothing but dead letters pauses the address and tells the owner; an
//! address inside is never registered.

use std::net::IpAddr;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::egress::{Answer, Egress, Outgoing};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{event, webhooks};

const START: &str = "2026-10-03T09:00:00Z";

async fn ready() -> Result<Db> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok(db)
}

/// The workspace as it is `seconds` after the start.
async fn at(db: &Db, seconds: i64) -> Result<Ctx> {
    let start: chrono::DateTime<chrono::Utc> = START.parse().expect("an instant");
    let moment = (start + chrono::Duration::seconds(seconds)).to_rfc3339();
    let clocked = db
        .clone()
        .with_clock(Clock::fixed(&moment).expect("an instant"));
    Ctx::system(&clocked, &Store::in_memory(), "acme").await
}

/// What the stand-in network was asked to deliver.
type Sent = Arc<Mutex<Vec<Outgoing>>>;

/// A network on which every name is `address`, and every call is kept and
/// answered with the status in `status`.
fn network(address: &str, status: Arc<AtomicU16>) -> (Egress, Sent) {
    let address: IpAddr = address.parse().expect("an address");
    let sent: Sent = Arc::new(Mutex::new(Vec::new()));
    let kept = sent.clone();
    let egress = Egress::stand_in(
        Arc::new(move |_| Box::pin(async move { Ok(vec![address]) })),
        Arc::new(move |outgoing| {
            let status = status.load(Ordering::SeqCst);
            kept.lock().expect("the list").push(outgoing);
            Box::pin(async move {
                Ok(Answer {
                    status,
                    body: Vec::new(),
                })
            })
        }),
    );
    (egress, sent)
}

fn header<'a>(outgoing: &'a Outgoing, name: &str) -> &'a str {
    outgoing
        .headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .unwrap_or_default()
}

#[tokio::test]
async fn an_address_inside_is_never_registered() -> Result<()> {
    let db = ready().await?;
    let ctx = at(&db, 0).await?;
    let (inside, _) = network("127.0.0.1", Arc::new(AtomicU16::new(200)));
    let (public, _) = network("93.184.216.34", Arc::new(AtomicU16::new(200)));
    for (egress, url, code) in [
        // A name that resolves to this machine.
        (
            &inside,
            "https://hooks.example.com/xl",
            "egress.address_refused",
        ),
        (
            &public,
            "https://169.254.169.254/latest",
            "egress.address_refused",
        ),
        (
            &public,
            "https://[::ffff:192.168.1.1]/xl",
            "egress.address_refused",
        ),
        (&public, "http://hooks.example.com/xl", "egress.https_only"),
    ] {
        let err = webhooks::add(
            &ctx,
            egress,
            webhooks::NewEndpoint {
                url: url.into(),
                events: "invoice.issued".into(),
            },
        )
        .await
        .expect_err(url);
        assert_eq!(err.code, code, "{url}");
    }
    let err = webhooks::add(
        &ctx,
        &public,
        webhooks::NewEndpoint {
            url: "https://hooks.example.com/xl".into(),
            events: " , ".into(),
        },
    )
    .await
    .expect_err("no events");
    assert_eq!(err.code, "webhooks.events_named");
    Ok(())
}

#[tokio::test]
async fn an_event_reaches_its_address_once_signed_over_its_moment_and_body() -> Result<()> {
    let db = ready().await?;
    let ctx = at(&db, 0).await?;
    let (egress, sent) = network("93.184.216.34", Arc::new(AtomicU16::new(204)));
    let made = webhooks::add(
        &ctx,
        &egress,
        webhooks::NewEndpoint {
            url: "https://hooks.example.com/xl".into(),
            events: "invoice.issued".into(),
        },
    )
    .await?;
    assert!(made.secret.starts_with("whsec_"), "{}", made.secret);
    let wanted = event::publish(
        ctx.handle(),
        "invoice.issued",
        serde_json::json!({ "number": "EAR2026000000001" }),
    )
    .await?;
    event::publish(ctx.handle(), "sales.quote_accepted", serde_json::json!({})).await?;

    let first = webhooks::dispatch(&ctx, &egress).await?;
    assert_eq!((first.queued, first.delivered), (1, 1), "{first:?}");
    let calls = sent.lock().expect("the list").clone();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    // Called at the address that was checked, under its name.
    assert_eq!(call.address.to_string(), "93.184.216.34:443");
    assert_eq!(call.host, "hooks.example.com");
    assert_eq!(header(call, "x-xl-event-id"), wanted);
    assert_eq!(header(call, "x-xl-event"), "invoice.issued");
    let moment = ctx.now().timestamp();
    assert_eq!(
        header(call, "x-xl-signature"),
        webhooks::signature(&made.secret, moment, &call.body),
        "the signature is over the moment and the body"
    );
    assert!(header(call, "x-xl-signature").starts_with(&format!("t={moment},v1=")));
    let body: serde_json::Value = serde_json::from_slice(&call.body).expect("JSON");
    assert_eq!(body["id"], wanted.as_str());
    assert_eq!(body["data"]["number"], "EAR2026000000001");

    // Sent once: the next pass finds nothing new.
    let second = webhooks::dispatch(&at(&db, 3600).await?, &egress).await?;
    assert_eq!((second.queued, second.delivered), (0, 0), "{second:?}");
    assert_eq!(sent.lock().expect("the list").len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_failing_address_climbs_the_ladder_and_the_fifth_failure_is_a_dead_letter() -> Result<()>
{
    let db = ready().await?;
    let status = Arc::new(AtomicU16::new(500));
    let (egress, sent) = network("93.184.216.34", status.clone());
    let ctx = at(&db, 0).await?;
    let made = webhooks::add(
        &ctx,
        &egress,
        webhooks::NewEndpoint {
            url: "https://hooks.example.com/xl".into(),
            events: "invoice.issued".into(),
        },
    )
    .await?;
    event::publish(ctx.handle(), "invoice.issued", serde_json::json!({})).await?;

    // A minute, ten, an hour, six hours; each try only once it is due.
    let mut clock = 0;
    for (attempt, wait) in [(1, 60), (2, 600), (3, 3600), (4, 21600)] {
        let pass = webhooks::dispatch(&at(&db, clock).await?, &egress).await?;
        assert_eq!(pass.failed, 1, "try {attempt}: {pass:?}");
        let early = webhooks::dispatch(&at(&db, clock + wait - 1).await?, &egress).await?;
        assert_eq!(early.failed + early.dead, 0, "try {attempt} came early");
        clock += wait;
    }
    let fifth = webhooks::dispatch(&at(&db, clock).await?, &egress).await?;
    assert_eq!(fifth.dead, 1, "{fifth:?}");
    assert_eq!(sent.lock().expect("the list").len(), 5);
    let found = webhooks::endpoint_with_deliveries(ctx.handle(), &made.endpoint.id).await?;
    let letter = &found.deliveries[0];
    assert_eq!((letter.state.as_str(), letter.attempts), ("dead", 5));
    assert_eq!(letter.last_status, Some(500));
    assert!(letter.dead);

    // Nothing more is tried on its own.
    let later = webhooks::dispatch(&at(&db, clock + 3600).await?, &egress).await?;
    assert_eq!(later.failed + later.dead + later.delivered, 0, "{later:?}");

    // Only a dead letter is sent again by hand; then it goes.
    status.store(200, Ordering::SeqCst);
    let resent = webhooks::resend(&at(&db, clock + 60).await?, &letter.id).await?;
    assert_eq!((resent.state.as_str(), resent.attempts), ("pending", 0));
    let err = webhooks::resend(&at(&db, clock + 60).await?, &letter.id)
        .await
        .expect_err("not a dead letter now");
    assert_eq!(err.code, "webhooks.not_dead");
    let pass = webhooks::dispatch(&at(&db, clock + 60).await?, &egress).await?;
    assert_eq!(pass.delivered, 1, "{pass:?}");
    let delivered = webhooks::one_delivery(ctx.handle(), &letter.id).await?;
    assert_eq!(delivered.state, "delivered");
    Ok(())
}

#[tokio::test]
async fn a_day_of_nothing_but_dead_letters_pauses_the_address_and_tells_the_owner() -> Result<()> {
    let db = ready().await?;
    let (egress, _) = network("93.184.216.34", Arc::new(AtomicU16::new(503)));
    let ctx = at(&db, 0).await?;
    let made = webhooks::add(
        &ctx,
        &egress,
        webhooks::NewEndpoint {
            url: "https://hooks.example.com/xl".into(),
            events: "invoice.issued".into(),
        },
    )
    .await?;
    event::publish(ctx.handle(), "invoice.issued", serde_json::json!({})).await?;
    let mut clock = 0;
    for wait in [60, 600, 3600, 21600, 0] {
        webhooks::dispatch(&at(&db, clock).await?, &egress).await?;
        clock += wait;
    }
    // Dead, but not yet for a day.
    let soon = webhooks::dispatch(&at(&db, clock + 3600).await?, &egress).await?;
    assert_eq!(soon.paused, 0);
    let day = webhooks::dispatch(&at(&db, clock + 86_401).await?, &egress).await?;
    assert_eq!(day.paused, 1, "{day:?}");
    let found = webhooks::endpoint(ctx.handle(), &made.endpoint.id).await?;
    assert!(found.paused);
    assert_eq!(found.paused_reason.as_deref(), Some("dead_letters"));
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE params.url FROM notification WHERE code = 'webhooks.alert.paused' AND role = 'owner'")
        .await?;
    let told: Vec<String> = response.take(0)?;
    assert_eq!(told, vec!["https://hooks.example.com/xl".to_string()]);
    // A paused address is sent nothing.
    event::publish(ctx.handle(), "invoice.issued", serde_json::json!({})).await?;
    let after = webhooks::dispatch(&at(&db, clock + 90_000).await?, &egress).await?;
    assert_eq!(
        after.queued + after.failed + after.delivered,
        0,
        "{after:?}"
    );
    Ok(())
}

/// Two people changing one endpoint at the version they both read: one change
/// is kept and the other is told it moved, not that it was saved (spec 072).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_changes_at_one_version_keep_one_and_refuse_the_other() -> Result<()> {
    let db = ready().await?;
    let ctx = at(&db, 0).await?;
    let (egress, _) = network("93.184.216.34", Arc::new(AtomicU16::new(204)));
    for round in 0..10 {
        let made = webhooks::add(
            &ctx,
            &egress,
            webhooks::NewEndpoint {
                url: format!("https://hooks.example.com/xl/{round}"),
                events: "invoice.issued".into(),
            },
        )
        .await?;
        let mut tasks = Vec::new();
        for paused in [true, false] {
            let ctx = ctx.clone();
            let change = webhooks::EndpointChange {
                id: made.endpoint.id.clone(),
                version: made.endpoint.version,
                events: Some("sales.quote_accepted".into()),
                paused: Some(paused),
            };
            tasks.push(tokio::spawn(async move {
                webhooks::update(&ctx, change).await.map(|_| ())
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(
                task.await
                    .expect("a writer panicked")
                    .map_err(|err| err.code),
            );
        }
        outcomes.sort();
        assert_eq!(
            outcomes,
            vec![Ok(()), Err("webhooks.stale".to_string())],
            "round {round}"
        );
    }
    Ok(())
}

/// Two passes that both see one pending delivery post it once. The first post
/// is held so the second pass has time to claim the same row.
#[tokio::test]
async fn two_passes_post_one_delivery_once() -> Result<()> {
    let db = ready().await?;
    let ctx = at(&db, 0).await?;
    let address: std::net::IpAddr = "93.184.216.34".parse().expect("an address");
    let posts = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Mutex::new(()));
    let hold = gate.lock().await;
    let counted = posts.clone();
    let waiting = gate.clone();
    let egress = Egress::stand_in(
        Arc::new(move |_| Box::pin(async move { Ok(vec![address]) })),
        Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            let waiting = waiting.clone();
            Box::pin(async move {
                let _held = waiting.lock().await;
                Ok(Answer {
                    status: 204,
                    body: Vec::new(),
                })
            })
        }),
    );
    let made = webhooks::add(
        &ctx,
        &egress,
        webhooks::NewEndpoint {
            url: "https://hooks.example.com/xl".into(),
            events: "invoice.issued".into(),
        },
    )
    .await?;
    ctx.handle()
        .conn()
        .query(
            "CREATE webhook_delivery SET
                 endpoint = type::record('webhook_endpoint', $id),
                 event = 'evt-once', event_name = 'invoice.issued', payload = {},
                 event_at = <datetime> $now, next_at = <datetime> $now",
        )
        .bind(("id", made.endpoint.id.clone()))
        .bind(("now", ctx.now()))
        .await?
        .check()?;

    let first_ctx = ctx.clone();
    let first_egress = egress.clone();
    let first = tokio::spawn(async move { webhooks::dispatch(&first_ctx, &first_egress).await });
    let started = std::time::Instant::now();
    while posts.load(Ordering::SeqCst) == 0 {
        assert!(
            started.elapsed() < xlarge_platform::db::TEST_BUDGET,
            "the first post did not start"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let second_ctx = ctx.clone();
    let second_egress = egress.clone();
    let second = tokio::spawn(async move { webhooks::dispatch(&second_ctx, &second_egress).await });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let seen = posts.load(Ordering::SeqCst);
    drop(hold);
    first.await.expect("the first pass panicked")?;
    second.await.expect("the second pass panicked")?;
    assert_eq!(seen, 1, "two passes posted the same delivery");
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn only_an_ordinary_erasure_goes_to_the_endpoint() -> Result<()> {
    let db = ready().await?;
    let ctx = at(&db, 0).await?;
    let (egress, sent) = network("93.184.216.34", Arc::new(AtomicU16::new(204)));
    webhooks::add(
        &ctx,
        &egress,
        webhooks::NewEndpoint {
            url: "https://hooks.example.com/xl".into(),
            events: "erasure.done".into(),
        },
    )
    .await?;
    event::publish(
        ctx.handle(),
        "erasure.done",
        serde_json::json!({"entry":"one"}),
    )
    .await?;
    event::publish(
        ctx.handle(),
        "erasure.done",
        serde_json::json!({"entry":"two","restored":true}),
    )
    .await?;
    let first = webhooks::dispatch(&ctx, &egress).await?;
    assert_eq!((first.queued, first.delivered), (1, 1));
    assert_eq!(webhooks::dispatch(&ctx, &egress).await?.queued, 0);
    let calls = sent.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&calls[0].body).expect("JSON");
    assert_eq!(body["data"]["entry"], "one");
    Ok(())
}
