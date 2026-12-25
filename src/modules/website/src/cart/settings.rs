//! The checkout settings and the reminder for a cart left behind.

use chrono::{DateTime, Utc};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::outgoing::{self, Outgoing};

use super::{LeftCart, SettingsRow, ShopSetup, ShopSetupView, stamp};

/// One reminder for each cart left long enough by someone who asked for offers.
/// Answers how many went. A cart already reminded, or one that became an
/// order, is left alone. The wait is the workspace's setting, or four hours.
pub async fn remind(ctx: &Ctx) -> Result<usize> {
    let hours = settings(ctx.handle())
        .await?
        .map(|row| row.remind_hours)
        .unwrap_or(4);
    let wait = chrono::TimeDelta::hours(hours);
    let now = ctx.now();
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, email, touched_at FROM shop_cart
             WHERE marketing = true AND reminded = false
               AND order_id = NONE AND email != NONE
             ORDER BY id LIMIT 500",
        )
        .await
        .map_err(AppError::from)?;
    let left: Vec<LeftCart> = response.take(0).map_err(AppError::from)?;
    let mut sent = 0usize;
    for cart in left {
        let Some(email) = cart.email.filter(|text| !text.is_empty()) else {
            continue;
        };
        let Some(due) = cart.touched_at.checked_add_signed(wait) else {
            continue;
        };
        if due > now {
            continue;
        }
        if !claim_reminder(ctx, &cart.id).await? {
            continue;
        }
        if let Err(err) = outgoing::queue(
            ctx,
            Outgoing {
                kind: "website.cart_left".into(),
                about: format!("shop_cart:{}", cart.id),
                address: email,
                subject: reminder_text(ctx, "website.mail.cart_left.subject"),
                body: reminder_text(ctx, "website.mail.cart_left.body"),
                files: Vec::new(),
                draft: false,
                for_whom: None,
            },
        )
        .await
        {
            release_reminder(ctx, &cart.id).await?;
            return Err(err);
        }
        sent += 1;
    }
    Ok(sent)
}

/// Write that the reminder went, once. Two runners on the same cart find one.
/// The touch time stays, and a later edit does not clear the flag.
async fn claim_reminder(ctx: &Ctx, id: &str) -> Result<bool> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 reminded = true, version = version + 1
             WHERE reminded = false AND order_id = NONE
             RETURN record::id(id) AS id",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// A mail that could not be queued leaves the cart waiting, not silent.
async fn release_reminder(ctx: &Ctx, id: &str) -> Result<()> {
    ctx.handle()
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 reminded = false, version = version + 1
             WHERE reminded = true AND order_id = NONE",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

fn reminder_text(ctx: &Ctx, code: &str) -> String {
    xlarge_platform::i18n::say_from(crate::dictionary, ctx.language(), code, &[])
}

/// The legal-page addresses and how long a cart waits before a reminder.
pub async fn save_settings(handle: &Handle, setup: ShopSetup) -> Result<i64> {
    let distance = slug_of(setup.distance_slug)?;
    let preliminary = slug_of(setup.preliminary_slug)?;
    let (set_terms, terms) = match &setup.terms {
        None => (false, String::new()),
        Some(value) => (true, tidy_terms(value.as_deref().unwrap_or(""))?),
    };
    let hours = setup.remind_hours.unwrap_or(4);
    if !(1..=168).contains(&hours) {
        return Err(AppError::new("website.too_long").on_field("remindHours"));
    }
    let current = settings(handle).await?;
    if current.is_none() {
        if setup.version != 0 {
            return Err(AppError::new("website.stale").on_field("version"));
        }
        handle
            .conn()
            .query(
                "CREATE type::record('shop_settings', 'shop') SET
                     distance_slug = IF $distance = '' THEN NONE ELSE $distance END,
                     preliminary_slug = IF $preliminary = '' THEN NONE ELSE $preliminary END,
                     remind_hours = $hours,
                     terms = IF $set_terms = false OR $terms = '' THEN NONE ELSE $terms END",
            )
            .bind(("distance", distance.unwrap_or_default()))
            .bind(("preliminary", preliminary.unwrap_or_default()))
            .bind(("hours", hours))
            .bind(("set_terms", set_terms))
            .bind(("terms", terms.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        return Ok(1);
    }
    let Some(current) = current else {
        return Err(AppError::new("website.stale").on_field("version"));
    };
    if current.version != setup.version {
        return Err(AppError::new("website.stale").on_field("version"));
    }
    handle
        .conn()
        .query(
            "LET $row = (UPDATE type::record('shop_settings', 'shop') SET
                 distance_slug = IF $distance = '' THEN NONE ELSE $distance END,
                 preliminary_slug = IF $preliminary = '' THEN NONE ELSE $preliminary END,
                 remind_hours = $hours,
                 terms = IF $set_terms THEN (IF $terms = '' THEN NONE ELSE $terms END) ELSE terms END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($row) = 0 { THROW '{\"code\":\"website.stale\",\"field\":\"version\"}' };",
        )
        .bind(("distance", distance.unwrap_or_default()))
        .bind(("preliminary", preliminary.unwrap_or_default()))
        .bind(("hours", hours))
        .bind(("set_terms", set_terms))
        .bind(("terms", terms))
        .bind(("version", setup.version))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(setup.version + 1)
}
pub(super) async fn legal_hrefs(handle: &Handle) -> Result<(Option<String>, Option<String>)> {
    let Some(row) = settings(handle).await? else {
        return Ok((None, None));
    };
    let distance = published_href(handle, row.distance_slug).await?;
    let preliminary = published_href(handle, row.preliminary_slug).await?;
    Ok((distance, preliminary))
}

async fn published_href(handle: &Handle, slug: Option<String>) -> Result<Option<String>> {
    let Some(slug) = slug.filter(|text| slug_ok(text)) else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM page
             WHERE slug = $slug AND published = true AND archived = false ORDER BY id LIMIT 1",
        )
        .bind(("slug", slug.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    if found.is_empty() {
        Ok(None)
    } else {
        Ok(Some(format!("/{slug}")))
    }
}

/// The merchant's terms, or none when they have not written any.
pub async fn published_terms(handle: &Handle) -> Result<Option<String>> {
    let Some(row) = settings(handle).await? else {
        return Ok(None);
    };
    Ok(row.terms.filter(|text| !text.trim().is_empty()))
}
pub async fn shop_setup(handle: &Handle) -> Result<ShopSetupView> {
    match settings(handle).await? {
        None => Ok(ShopSetupView {
            id: "shop".into(),
            version: 0,
            terms: String::new(),
            distance_slug: String::new(),
            preliminary_slug: String::new(),
            remind_hours: 4,
        }),
        Some(row) => Ok(ShopSetupView {
            id: "shop".into(),
            version: row.version,
            terms: row.terms.unwrap_or_default(),
            distance_slug: row.distance_slug.unwrap_or_default(),
            preliminary_slug: row.preliminary_slug.unwrap_or_default(),
            remind_hours: row.remind_hours,
        }),
    }
}

/// Save only the terms. An empty text on a missing row writes nothing, so a
/// clear does not create the checkout row.
pub async fn save_terms(handle: &Handle, terms: &str) -> Result<i64> {
    let text = tidy_terms(terms)?;
    match settings(handle).await? {
        None => {
            if text.is_empty() {
                return Ok(0);
            }
            handle
                .conn()
                .query(
                    "CREATE type::record('shop_settings', 'shop') SET
                         remind_hours = 4,
                         terms = $terms",
                )
                .bind(("terms", text))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
            Ok(1)
        }
        Some(current) => {
            handle
                .conn()
                .query(
                    "LET $row = (UPDATE type::record('shop_settings', 'shop') SET
                         terms = IF $terms = '' THEN NONE ELSE $terms END,
                         version = version + 1
                     WHERE version = $version RETURN VALUE id);
                     IF array::len($row) = 0 { THROW '{\"code\":\"website.stale\",\"field\":\"version\"}' };",
                )
                .bind(("terms", text))
                .bind(("version", current.version))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
            Ok(current.version + 1)
        }
    }
}

fn tidy_terms(raw: &str) -> Result<String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(String::new());
    }
    if text.chars().count() > 20_000 || text.len() > 20_000 {
        return Err(AppError::new("website.terms.long").on_field("terms"));
    }
    Ok(text.to_string())
}

pub(super) async fn stamp_terms(
    handle: &Handle,
    cart_id: &str,
    at: Option<DateTime<Utc>>,
) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 terms_accepted_at = IF $accepted = '' THEN NONE ELSE <datetime> $accepted END,
                 version = version + 1",
        )
        .bind(("id", cart_id.to_string()))
        .bind(("accepted", at.map(stamp).unwrap_or_default()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn settings(handle: &Handle) -> Result<Option<SettingsRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT distance_slug, preliminary_slug, remind_hours, terms, version
             FROM ONLY type::record('shop_settings', 'shop')",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
fn slug_of(raw: Option<String>) -> Result<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Ok(None);
    }
    if slug_ok(&text) {
        Ok(Some(text))
    } else {
        Err(AppError::new("website.cart.legal").on_field("slug"))
    }
}

fn slug_ok(value: &str) -> bool {
    let mut parts = value.split('-');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !part_ok(first) {
        return false;
    }
    parts.all(part_ok)
}

fn part_ok(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}
