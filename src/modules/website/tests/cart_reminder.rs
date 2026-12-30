//! One reminder for a cart left long enough (gap B18). Someone who gave an
//! e-mail and asked for offers gets one mail after the workspace's wait
//! (four hours unless that setting is changed), and a second pass sends
//! nothing. A cart with no e-mail, no agreement, or an order already written
//! gets nothing.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeZone, Utc};
use xlarge_module_website::cart::{self, ShopSetup};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::mail::{Answer, Letter};
use xlarge_platform::outgoing::{self, Limits, Post};
use xlarge_platform::tenant::{self, NewTenant};

fn at(hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 13, hour, 0, 0).unwrap()
}

async fn ready() -> Result<(Db, Handle)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-13T17:00:00Z").expect("an instant"));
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
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;
    xlarge_module_website::seed(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "website", None, None).await?;
    Ok((db, handle))
}

async fn leave(
    handle: &Handle,
    visitor: &str,
    email: Option<&str>,
    marketing: bool,
    hour: u32,
) -> Result<String> {
    let id = cart::for_visitor(handle, visitor, at(hour)).await?;
    if let Some(email) = email {
        cart::set_contact(handle, &id, email, marketing, at(hour)).await?;
    }
    Ok(id)
}

async fn mark_ordered(handle: &Handle, id: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 order_id = 'placed', version = version + 1",
        )
        .bind(("id", id.to_string()))
        .await?
        .check()?;
    Ok(())
}

async fn flag(handle: &Handle, id: &str) -> Result<(String, bool)> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE <string> touched_at FROM type::record('shop_cart', $id)")
        .bind(("id", id.to_string()))
        .await?;
    let touched: Vec<String> = response.take(0)?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE reminded FROM type::record('shop_cart', $id)")
        .bind(("id", id.to_string()))
        .await?;
    let reminded: Vec<bool> = response.take(0)?;
    Ok((
        touched.into_iter().next().unwrap_or_default(),
        reminded.into_iter().next().unwrap_or(false),
    ))
}

async fn take_mail(ctx: &Ctx, seen: &Arc<Mutex<Vec<Letter>>>) -> Result<()> {
    ctx.handle()
        .conn()
        .query("UPDATE mail SET next_at = time::now() - 1s, version += 1 WHERE state = 'waiting'")
        .await?
        .check()?;
    let kept = seen.clone();
    let post = Post::stand_in(move |letter| {
        kept.lock().expect("letters").push(letter.clone());
        Answer::Taken
    });
    outgoing::drain(ctx, &post, Limits::default()).await?;
    Ok(())
}

#[tokio::test]
async fn a_cart_left_for_four_hours_is_reminded_once() -> Result<()> {
    let (db, handle) = ready().await?;
    let early = leave(
        &handle,
        "visitorleft00001a",
        Some("ada@example.com"),
        true,
        12,
    )
    .await?;
    let exact = leave(
        &handle,
        "visitorleft00001b",
        Some("bea@example.com"),
        true,
        13,
    )
    .await?;
    let recent = leave(
        &handle,
        "visitorleft00001c",
        Some("cy@example.com"),
        true,
        14,
    )
    .await?;
    let silent = leave(&handle, "visitorleft00001d", None, false, 12).await?;
    let quiet = leave(
        &handle,
        "visitorleft00001e",
        Some("dee@example.com"),
        false,
        12,
    )
    .await?;
    let ordered = leave(
        &handle,
        "visitorleft00001f",
        Some("eva@example.com"),
        true,
        12,
    )
    .await?;
    mark_ordered(&handle, &ordered).await?;
    let paying = leave(
        &handle,
        "visitorleft00001g",
        Some("paying@example.com"),
        true,
        12,
    )
    .await?;
    handle
        .conn()
        .query("UPDATE type::record('shop_cart', $id) SET payment = 'pending', version += 1")
        .bind(("id", paying.clone()))
        .await?
        .check()?;
    let (early_touch, _) = flag(&handle, &early).await?;

    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(cart::remind(&ctx).await?, 2);
    take_mail(&ctx, &seen).await?;
    let letters = seen.lock().expect("letters").clone();
    assert_eq!(letters.len(), 2, "{letters:?}");
    let mut tos: Vec<&str> = letters.iter().map(|letter| letter.to.as_str()).collect();
    tos.sort_unstable();
    assert_eq!(tos, ["ada@example.com", "bea@example.com"]);
    assert!(
        letters
            .iter()
            .all(|letter| letter.subject == "Your cart is still waiting"),
        "{letters:?}"
    );
    // turkish-on-purpose: a reminder must not include Turkish contract wording.
    assert!(
        letters.iter().all(
            |letter| letter.body == "The goods you chose are still in your cart."
                && !letter.body.contains("işbu")
        ),
        "{letters:?}"
    );

    let (touch, reminded) = flag(&handle, &early).await?;
    assert_eq!(touch, early_touch);
    assert!(reminded);
    assert!(flag(&handle, &exact).await?.1);
    assert!(!flag(&handle, &recent).await?.1);
    assert!(!flag(&handle, &silent).await?.1);
    assert!(!flag(&handle, &quiet).await?.1);
    assert!(!flag(&handle, &ordered).await?.1);
    assert!(!flag(&handle, &paying).await?.1);

    assert_eq!(cart::remind(&ctx).await?, 0);
    take_mail(&ctx, &seen).await?;
    assert_eq!(seen.lock().expect("letters").len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_longer_wait_holds_the_five_hour_cart() -> Result<()> {
    let (db, handle) = ready().await?;
    cart::save_settings(
        &handle,
        ShopSetup {
            distance_slug: None,
            preliminary_slug: None,
            remind_hours: Some(8),
            terms: None,
            version: 0,
        },
    )
    .await?;
    let soon = leave(
        &handle,
        "visitorleft00002a",
        Some("ada@example.com"),
        true,
        12,
    )
    .await?;
    let waited = leave(
        &handle,
        "visitorleft00002b",
        Some("bea@example.com"),
        true,
        9,
    )
    .await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(cart::remind(&ctx).await?, 1);
    take_mail(&ctx, &seen).await?;
    let letters = seen.lock().expect("letters").clone();
    assert_eq!(letters.len(), 1, "{letters:?}");
    assert_eq!(letters[0].to, "bea@example.com");
    assert!(!flag(&handle, &soon).await?.1);
    assert!(flag(&handle, &waited).await?.1);
    assert_eq!(cart::remind(&ctx).await?, 0);
    Ok(())
}
