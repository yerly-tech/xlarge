//! Paying a cart and writing its order: the provider, the attempts, the
//! order and its lines.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_payment::published::{self as pay, NoticeIn};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::delivery;
use crate::tender::places_of;

use super::carts::{EDIT, IF_OPEN, load};
use super::pricing::{bill_of, enough, fee_of, frozen_bill, goods_of, priced, quoted_lines};
use super::settings::{legal_hrefs, shop_setup};
use super::variants::resolve_variant;
use super::{CartRow, Order, OrderLine, OrderWrite, Paid, PayAsk, PricedLine, stamp, write_order};

/// Whether writing this cart's order will spend a loyalty code.
pub async fn has_code(handle: &Handle, cart: &str) -> Result<bool> {
    Ok(load(handle, cart).await?.coupon.is_some())
}

/// The provider chosen on the payment step. The review step is what pays.
pub async fn set_provider(
    handle: &Handle,
    cart_id: &str,
    provider: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    if !matches!(provider, "demo" | "transfer" | "iyzico") {
        return Err(AppError::new("website.cart.provider").on_field("provider"));
    }
    let cart = load(handle, cart_id).await?;
    if cart.order_id.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    handle
        .guarded(format!("{EDIT}, chosen_provider = $provider {IF_OPEN}"))
        .bind("cart", &cart.id)
        .bind("at", stamp(at))
        .bind("provider", provider)
        .run()
        .await?;
    Ok(())
}

/// Phone, company and note typed on the address step. A blank clears that line.
pub async fn set_extras(
    handle: &Handle,
    cart_id: &str,
    phone: &str,
    company: &str,
    note: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    let cart = load(handle, cart_id).await?;
    if cart.order_id.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    let phone = optional_piece(phone, 40)?;
    let company = optional_piece(company, 200)?;
    let note = optional_piece(note, 500)?;
    handle
        .guarded(format!(
            "{EDIT}, extra_phone = $phone, extra_company = $company, extra_note = $note {IF_OPEN}"
        ))
        .bind("cart", &cart.id)
        .bind("at", stamp(at))
        .bind("phone", phone)
        .bind("company", company)
        .bind("note", note)
        .run()
        .await?;
    Ok(())
}

fn optional_piece(raw: &str, most: usize) -> Result<Option<String>> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > most {
        return Err(AppError::new("website.too_long").on_field("extra"));
    }
    Ok(Some(text.to_string()))
}

/// Open the pay link. Demo is collected here. A transfer writes the order
/// while the payment stays pending. iyzico stays pending until [`noted`].
pub async fn pay(ctx: &Ctx, cart_id: &str, ask: PayAsk) -> Result<Paid> {
    let mut cart = load(ctx.handle(), cart_id).await?;
    if !ctx.workspace_has("payment")
        && (cart.payment.is_none() || !ctx.workspace_keeps_records("payment").await?)
    {
        return Err(AppError::new("website.cart.no_payment"));
    }
    if cart.order_id.is_some() {
        return paid_existing(ctx, &cart).await;
    }
    let mut opened = match attempt(ctx, &mut cart, &ask).await {
        Err(err)
            if cart.coupon.is_some()
                && matches!(
                    err.code.as_str(),
                    "website.stale" | "website.cart.closed" | "payment.cannot_move"
                ) =>
        {
            // A concurrent clear can also have released a failed attempt.
            // Reprice once, only if the clear was the sole edit.
            let mut fresh = load(ctx.handle(), cart_id).await?;
            if fresh.version != cart.version + 1
                || fresh.coupon.is_some()
                || fresh.payment.is_some()
                || fresh.order_id.is_some()
            {
                return Err(err);
            }
            attempt(ctx, &mut fresh, &ask).await?
        }
        result => result?,
    };
    let mut page = None;
    if opened.provider == "iyzico" && opened.state == "pending" && opened.provider_ref.is_some() {
        let release = unquote(ctx, &cart.id, &opened.id, None);
        match pay::resume_cart(ctx, &opened.id, &cart.id, release).await {
            Ok(Some(saved)) => page = Some(saved.url),
            Ok(None) => {
                cart = load(ctx.handle(), cart_id).await?;
                opened = attempt(ctx, &mut cart, &ask).await?;
            }
            Err(err) if err.code.starts_with("iyzico.") || err.code == "payment.keys_missing" => {
                return Err(AppError::new("website.cart.payment_unavailable"));
            }
            Err(err) => return Err(err),
        }
    }
    if opened.provider == "demo" && opened.state == "pending" {
        pay::collect(ctx, &opened.id).await?;
    } else if page.is_none()
        && opened.provider == "iyzico"
        && opened.state == "pending"
        && let (Some(payer), Some(callback)) = (ask.payer, ask.callback.as_deref())
        && !callback.trim().is_empty()
    {
        let started = pay::checkout(ctx, &opened.id, payer, callback).await?;
        page = Some(started.url);
    }
    let opened = pay::opened(ctx, &opened.id).await?;
    let order = if opened.can_order() {
        Some(place(ctx, &cart.id).await?.id)
    } else {
        None
    };
    Ok(Paid {
        payment: opened.id,
        link: opened.link,
        state: opened.state,
        provider: opened.provider,
        order,
        page,
    })
}

/// Collect a pending demo, then write the order when the payment is done.
/// A second call returns the same order.
pub async fn settle(ctx: &Ctx, cart_id: &str) -> Result<Order> {
    let cart = load(ctx.handle(), cart_id).await?;
    if cart.order_id.is_some() {
        return place(ctx, &cart.id).await;
    }
    let payment = cart
        .payment
        .clone()
        .ok_or_else(|| AppError::new("website.cart.not_paid"))?;
    if !ctx.workspace_keeps_records("payment").await? {
        return Err(AppError::new("website.cart.no_payment"));
    }
    let opened = pay::opened(ctx, &payment).await?;
    if !ctx.workspace_has("payment") && !opened.can_finish {
        return Err(AppError::new("website.cart.no_payment"));
    }
    if opened.provider == "demo" && opened.state == "pending" {
        pay::collect(ctx, &opened.id).await?;
    }
    place(ctx, &cart.id).await
}

/// Write the orders of the carts whose payment is done and that have none: the
/// card page was paid and nobody came back to the cart, or what the order
/// writes in was read-only. Each is written once, by whoever gets there first.
/// One that cannot be written yet stays, and the next pass takes it up again;
/// the others are written, and the first refusal is the answer, which the
/// job's own row then shows.
pub async fn finish_paid(ctx: &Ctx) -> Result<i64> {
    if !ctx.workspace_keeps_records("payment").await? {
        return Ok(0);
    }
    #[derive(Deserialize, SurrealValue)]
    struct Unfinished {
        id: String,
        payment: String,
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, payment FROM shop_cart
             WHERE payment != NONE AND order_id = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let unfinished: Vec<Unfinished> = response.take(0).map_err(AppError::from)?;
    if unfinished.is_empty() {
        return Ok(0);
    }
    let asked = unfinished.iter().map(|cart| cart.payment.clone()).collect();
    let paid = pay::paid_of(ctx.handle(), asked).await?;
    let mut placed = 0;
    let mut refused = None;
    for cart in unfinished
        .iter()
        .filter(|cart| paid.contains(&cart.payment))
    {
        match place(ctx, &cart.id).await {
            Ok(_) => placed += 1,
            Err(err) => refused = refused.or(Some(err)),
        }
    }
    refused.map_or(Ok(placed), Err)
}

/// A signed iyzico notice. A done cart payment writes one order.
pub async fn noted(ctx: &Ctx, notice: NoticeIn) -> Result<Option<String>> {
    let attempt = pay::webhook(ctx, notice).await?;
    let opened = pay::opened(ctx, &attempt.id).await?;
    if opened.document_kind != "cart" || !opened.can_finish {
        return Ok(None);
    }
    let order = place(ctx, &opened.document_id).await?;
    Ok(Some(order.id))
}

async fn paid_existing(ctx: &Ctx, cart: &CartRow) -> Result<Paid> {
    let payment = cart.payment.clone().unwrap_or_default();
    let opened = if payment.is_empty() {
        None
    } else {
        Some(pay::opened(ctx, &payment).await?)
    };
    Ok(Paid {
        payment,
        link: opened
            .as_ref()
            .map(|row| row.link.clone())
            .unwrap_or_default(),
        state: opened
            .as_ref()
            .map(|row| row.state.clone())
            .unwrap_or_else(|| "done".to_string()),
        provider: opened
            .as_ref()
            .map(|row| row.provider.clone())
            .unwrap_or_default(),
        order: cart.order_id.clone(),
        page: None,
    })
}

async fn attempt(ctx: &Ctx, cart: &mut CartRow, ask: &PayAsk) -> Result<pay::Opened> {
    let mut pending = None;
    // Paid while the order could not be written: nothing is asked for again.
    if let Some(payment) = &cart.payment {
        let opened = pay::opened(ctx, payment).await?;
        if opened.can_finish {
            return Ok(opened);
        }
        // The shop gave the money back, or decided on it by hand: what comes
        // next is between the two of them.
        if !matches!(opened.state.as_str(), "pending" | "failed") {
            return Err(AppError::new("website.cart.payment_unavailable"));
        }
        if opened.state == "pending" {
            pending = Some(opened);
        }
    }
    if !ctx.workspace_has("payment") {
        return Err(AppError::new("website.cart.no_payment"));
    }
    pay::ask_before_the_money(ctx, "cart")?;
    ctx.ask_before_the_money("payment.begin", &["website"])?;
    if cart.coupon.is_some() && (ctx.is_read_only("loyalty") || !ctx.workspace_has("loyalty")) {
        return Err(AppError::new("website.coupon.unavailable").on_field("code"));
    }
    if let Some(opened) = pending {
        return Ok(opened);
    }
    if let Some(payment) = &cart.payment {
        release_attempt(ctx, &cart.id, payment, None).await?;
        *cart = load(ctx.handle(), &cart.id).await?;
    }
    open_attempt(ctx, cart, ask).await
}

async fn open_attempt(ctx: &Ctx, cart: &CartRow, ask: &PayAsk) -> Result<pay::Opened> {
    if ask.provider.trim().eq_ignore_ascii_case("iyzico")
        && (ask.callback.is_some() || ask.payer.is_some())
        && (!ask.payer.as_ref().is_some_and(pay::payer_complete)
            || ask
                .callback
                .as_deref()
                .is_none_or(|url| url.trim().is_empty()))
    {
        return Err(AppError::new("payment.buyer_incomplete"));
    }
    if !ask.distance || !ask.preliminary {
        return Err(AppError::new("website.cart.consent"));
    }
    let (distance_href, preliminary_href) = legal_hrefs(ctx.handle()).await?;
    if distance_href.is_none() || preliminary_href.is_none() {
        return Err(AppError::new("website.cart.legal"));
    }
    let setup = shop_setup(ctx.handle()).await?;
    let terms = (!setup.terms.is_empty()).then_some(setup.version);
    if terms.is_some() && !ask.terms {
        return Err(AppError::new("website.cart.terms"));
    }
    address_ready(cart)?;
    let method = cart
        .method
        .clone()
        .ok_or_else(|| AppError::new("website.cart.method").on_field("method"))?;
    let currency = currency_of(ctx).await?;
    let places = places_of(ctx.handle(), &currency).await?;
    let lines = priced(ctx.handle(), &cart.id, places).await?;
    if lines.is_empty() {
        return Err(AppError::new("website.cart.empty"));
    }
    enough(ctx, &lines).await?;
    let goods = goods_of(&lines)?;
    let delivery = fee_of(ctx.handle(), &method, &lines, goods).await?;
    let bill = bill_of(ctx, cart.coupon.as_deref(), goods, delivery, places).await?;
    // Both cart and order keep the payment key. Its prefix identifies
    // the exact shop settings revision accepted with this quote.
    let key = match terms {
        Some(version) => format!("terms-{version}-{}", ids::new_id()),
        None => ids::new_id(),
    };
    let quote = CartQuote {
        lines: &lines,
        goods,
        delivery,
        discount: bill.discount,
        total: bill.total,
    };
    let write = remember_quote(ctx, cart, &key, &quote, terms, setup.version);
    let result = pay::begin_cart(
        ctx,
        &ask.provider,
        &cart.id,
        bill.total,
        &currency,
        &key,
        write,
    )
    .await;
    let attempt = match result {
        Ok(attempt) => attempt,
        Err(err) if err.code == "website.stale" => {
            // Another press may already have committed this cart's quote.
            let fresh = load(ctx.handle(), &cart.id).await?;
            let payment = fresh.payment.ok_or(err)?;
            return pay::opened(ctx, &payment).await;
        }
        Err(err) => return Err(err),
    };
    if attempt.id != key
        && load(ctx.handle(), &cart.id).await?.payment.as_deref() != Some(&attempt.id)
    {
        // A previous version could stop between beginning payment and
        // attaching the quote. Check the document again with the attachment.
        let write = remember_quote(ctx, cart, &attempt.id, &quote, terms, setup.version);
        pay::adopt_cart(ctx, write, &attempt.id, &cart.id, bill.total, &currency).await?;
    }
    pay::opened(ctx, &attempt.id).await
}

async fn place(ctx: &Ctx, cart_id: &str) -> Result<Order> {
    let cart = load(ctx.handle(), cart_id).await?;
    if let Some(order_id) = &cart.order_id {
        return order(ctx.handle(), order_id).await;
    }
    if let Some(existing) = order_for_cart(ctx.handle(), cart_id).await? {
        remember_order(ctx.handle(), cart_id, &existing.id, &existing.payment).await?;
        return Ok(existing);
    }
    let payment = cart
        .payment
        .clone()
        .ok_or_else(|| AppError::new("website.cart.not_paid"))?;
    let opened = pay::opened(ctx, &payment).await?;
    if !opened.can_order() {
        return Err(AppError::new("website.cart.not_paid"));
    }
    let method = cart
        .method
        .clone()
        .ok_or_else(|| AppError::new("website.cart.method").on_field("method"))?;
    let currency = &opened.currency;
    let places = places_of(ctx.handle(), currency).await?;
    let quoted = if cart.quoted_total_kurus.is_some() {
        quoted_lines(ctx.handle(), &cart.id).await?
    } else {
        None
    };
    let frozen = quoted.is_some();
    let lines = if let Some(lines) = quoted {
        lines
    } else {
        priced(ctx.handle(), &cart.id, places).await?
    };
    if !opened.can_finish {
        enough(ctx, &lines).await?;
    }
    let (goods, delivery, mut bill) = if frozen {
        let goods = cart
            .quoted_goods_kurus
            .ok_or_else(|| AppError::internal("website.not_created"))?;
        let delivery = cart
            .quoted_delivery_kurus
            .ok_or_else(|| AppError::internal("website.not_created"))?;
        let total = cart
            .quoted_total_kurus
            .ok_or_else(|| AppError::internal("website.not_created"))?;
        let bill = frozen_bill(
            ctx,
            cart.coupon.as_deref(),
            cart.quoted_discount_kurus.unwrap_or(0),
            total,
            opened.can_finish,
        )
        .await?;
        (goods, delivery, bill)
    } else {
        let goods = goods_of(&lines)?;
        let delivery = fee_of(ctx.handle(), &method, &lines, goods).await?;
        let bill = bill_of(ctx, cart.coupon.as_deref(), goods, delivery, places).await?;
        (goods, delivery, bill)
    };
    if bill.total != opened.amount_kurus {
        return Err(AppError::new("website.cart.too_much"));
    }
    address_ready(&cart)?;
    let accepted = cart.terms_accepted_at;
    let method_row = delivery::get(ctx.handle(), &method).await?;
    let id = ids::new_id();
    let paid = frozen && opened.can_finish;
    loop {
        let created = write_order(
            ctx,
            OrderWrite {
                id: &id,
                cart: &cart,
                payment: &payment,
                provider: &opened.provider,
                goods,
                delivery,
                bill: &bill,
                currency,
                places,
                method: &method_row.id,
                method_name: &method_row.name,
                lines: &lines,
                accepted,
                paid,
            },
        )
        .await;
        let Err(err) = created else { break };
        // A concurrent pass may already have spent the code for this cart.
        if let Some(existing) = order_for_cart(ctx.handle(), cart_id).await? {
            remember_order(ctx.handle(), cart_id, &existing.id, &existing.payment).await?;
            return Ok(existing);
        }
        if bill.quote.is_some() {
            let claimed = err.code == "db.duplicate"
                && err
                    .params
                    .get("index")
                    .is_some_and(|index| index == "shop_coupon_lock_once");
            if paid
                && (claimed
                    || matches!(
                        err.code.as_str(),
                        "website.coupon.used" | "website.coupon.stale" | "website.coupon.refused"
                    ))
            {
                // The claim and spend rolled back together. Retry once with
                // the promised price and an order event instead of a claim.
                bill.quote = None;
                continue;
            }
            if claimed {
                return Err(AppError::new("website.coupon.used").on_field("code"));
            }
        }
        return Err(err);
    }
    remember_order(ctx.handle(), &cart.id, &id, &payment).await?;
    order(ctx.handle(), &id).await
}

async fn currency_of(ctx: &Ctx) -> Result<String> {
    let tenant = xlarge_platform::tenant::get_by_handle(ctx).await?;
    let currency = tenant.base_currency.trim().to_ascii_uppercase();
    if currency.len() != 3 {
        return Err(AppError::new("payment.currency").on_field("currency"));
    }
    Ok(currency)
}

fn address_ready(cart: &CartRow) -> Result<()> {
    for (value, field) in [
        (cart.address_name.as_deref(), "addressName"),
        (cart.address_line.as_deref(), "addressLine"),
        (cart.address_city.as_deref(), "city"),
        (cart.address_country.as_deref(), "country"),
        (cart.address_zip.as_deref(), "zip"),
    ] {
        if value
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .is_none()
        {
            return Err(AppError::new("website.cart.address").on_field(field));
        }
    }
    Ok(())
}

/// The figures stored with the payment. Place writes these, not a later price.
struct CartQuote<'a> {
    lines: &'a [PricedLine],
    goods: i64,
    delivery: i64,
    discount: i64,
    total: i64,
}

/// The payment and the quote, as one script. Place reads this quote, so the
/// order is the amount that was sent.
fn remember_quote<'a>(
    ctx: &'a Ctx,
    cart: &CartRow,
    payment: &str,
    quote: &CartQuote<'_>,
    terms: Option<i64>,
    settings_version: i64,
) -> xlarge_platform::db::Guarded<'a> {
    let rows: Vec<serde_json::Value> = quote
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "listing": line.listing,
                "variant": line.variant,
                "is_default": line.is_default,
                "unit_kurus": line.unit_kurus,
                "line_kurus": line.line_kurus,
            })
        })
        .collect();
    ctx.handle()
        .guarded(
            r#"
        LET $target = type::record('shop_cart', $cart);
        LET $settings = (SELECT VALUE version FROM ONLY shop_settings:shop);
        IF $settings != $settings_version { THROW '{"code":"website.cart.terms"}' };
        LET $held = (UPDATE $target SET
            payment = $payment, distance_ok = true, preliminary_ok = true,
            terms_accepted_at = IF $accepted = '' THEN NONE ELSE <datetime> $accepted END,
            quoted_goods_kurus = $goods, quoted_delivery_kurus = $delivery,
            quoted_discount_kurus = $discount, quoted_total_kurus = $total,
            version += 1
            WHERE version = $version AND payment = NONE AND order_id = NONE RETURN VALUE id);
        IF array::len($held) = 0 { THROW '{"code":"website.stale","field":"version"}' };
        FOR $line IN $lines {
            LET $quoted = (UPDATE shop_cart_line SET
                quoted_unit_kurus = $line.unit_kurus, quoted_line_kurus = $line.line_kurus
                WHERE cart = $target AND listing = type::record('shop_listing', $line.listing)
                  AND (variant = type::record('product_variant', $line.variant)
                       OR (variant = NONE AND $line.is_default))
                RETURN VALUE id);
            IF array::len($quoted) != 1 { THROW '{"code":"website.stale","field":"version"}' };
        }"#,
        )
        .bind("lines", rows)
        .bind("cart", &cart.id)
        .bind("version", cart.version)
        .bind("settings_version", settings_version)
        .bind(
            "accepted",
            terms.map(|_| stamp(ctx.now())).unwrap_or_default(),
        )
        .bind("payment", payment)
        .bind("goods", quote.goods)
        .bind("delivery", quote.delivery)
        .bind("discount", quote.discount)
        .bind("total", quote.total)
}

pub(super) async fn release_attempt(
    ctx: &Ctx,
    cart_id: &str,
    payment: &str,
    clear_at: Option<DateTime<Utc>>,
) -> Result<()> {
    let write = unquote(ctx, cart_id, payment, clear_at);
    pay::release_failed_cart(ctx, write, payment, cart_id)
        .run()
        .await?;
    Ok(())
}

fn unquote<'a>(
    ctx: &'a Ctx,
    cart_id: &str,
    payment: &str,
    clear_at: Option<DateTime<Utc>>,
) -> xlarge_platform::db::Guarded<'a> {
    ctx.handle()
        .guarded(
            r#"
        LET $target = type::record('shop_cart', $cart);
        LET $changed = (UPDATE $target SET payment = NONE,
            quoted_goods_kurus = NONE, quoted_delivery_kurus = NONE,
            quoted_discount_kurus = NONE, quoted_total_kurus = NONE,
            terms_accepted_at = NONE, distance_ok = false, preliminary_ok = false,
            coupon = IF $clear THEN NONE ELSE coupon END,
            touched_at = IF $clear THEN <datetime> $at ELSE touched_at END,
            version += 1 WHERE payment = $payment AND order_id = NONE RETURN VALUE id);
        IF array::len($changed) = 0 { THROW '{"code":"website.cart.closed"}' };
        UPDATE shop_cart_line SET quoted_unit_kurus = NONE, quoted_line_kurus = NONE
            WHERE cart = $target"#,
        )
        .bind("cart", cart_id)
        .bind("payment", payment)
        .bind("clear", clear_at.is_some())
        .bind("at", clear_at.map(stamp).unwrap_or_default())
}

async fn remember_order(
    handle: &Handle,
    cart_id: &str,
    order_id: &str,
    payment: &str,
) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 order_id = $order, version = version + 1
             WHERE order_id = NONE AND payment = $payment",
        )
        .bind(("id", cart_id.to_string()))
        .bind(("order", order_id.to_string()))
        .bind(("payment", payment.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn order(handle: &Handle, id: &str) -> Result<Order> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, payment, provider, goods_kurus, delivery_kurus,
                    discount_kurus, total_kurus, currency, coupon, terms_accepted_at
             FROM ONLY type::record('shop_order', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Order> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("website.not_found"))
}

pub(super) async fn order_for_cart(handle: &Handle, cart_id: &str) -> Result<Option<Order>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, payment, provider, goods_kurus, delivery_kurus,
                    discount_kurus, total_kurus, currency, coupon, terms_accepted_at
             FROM shop_order WHERE cart = $cart LIMIT 1",
        )
        .bind(("cart", cart_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Order> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The lines of one order. A line that stored no variant reads as the
/// product's default (spec 187). The minor units are what was written.
pub async fn order_lines(handle: &Handle, order_id: &str) -> Result<Vec<OrderLine>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT listing, name, qty, unit_kurus, line_kurus,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant
             FROM shop_order_line WHERE order = type::record('shop_order', $id)",
        )
        .bind(("id", order_id.to_string()))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        listing: String,
        name: String,
        qty: i64,
        unit_kurus: i64,
        line_kurus: i64,
        variant: Option<String>,
    }
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        let variant = match row.variant {
            Some(id) => id,
            None => resolve_variant(handle, &row.listing, None).await?.id,
        };
        lines.push(OrderLine {
            listing: row.listing,
            name: row.name,
            qty: row.qty,
            unit_kurus: row.unit_kurus,
            line_kurus: row.line_kurus,
            variant,
        });
    }
    Ok(lines)
}
