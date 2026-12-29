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

use super::carts::load;
use super::pricing::{bill_of, enough, fee_of, frozen_bill, goods_of, priced, quoted_lines};
use super::settings::{legal_hrefs, published_terms, stamp_terms};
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
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET chosen_provider = $provider, \
             touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart.id))
        .bind(("provider", provider.to_string()))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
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
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET extra_phone = $phone, \
             extra_company = $company, extra_note = $note, \
             touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart.id))
        .bind(("phone", phone))
        .bind(("company", company))
        .bind(("note", note))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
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
    if !ctx.workspace_has("payment") {
        return Err(AppError::new("website.cart.no_payment"));
    }
    let cart = load(ctx.handle(), cart_id).await?;
    if cart.order_id.is_some() {
        return paid_existing(ctx, &cart).await;
    }
    // Paid while the order could not be written: nothing is asked for again.
    if let Some(payment) = &cart.payment {
        let opened = pay::opened(ctx, payment).await?;
        if opened.can_finish {
            place(ctx, &cart.id).await?;
            return paid_existing(ctx, &load(ctx.handle(), &cart.id).await?).await;
        }
        // The shop gave the money back, or decided on it by hand: what comes
        // next is between the two of them.
        if !matches!(opened.state.as_str(), "pending" | "failed") {
            return Err(AppError::new("website.cart.payment_unavailable"));
        }
    }
    pay::ask_before_the_money(ctx, "cart")?;
    ctx.ask_before_the_money("payment.begin", &["website"])?;
    if !ask.distance || !ask.preliminary {
        return Err(AppError::new("website.cart.consent"));
    }
    let (distance_href, preliminary_href) = legal_hrefs(ctx.handle()).await?;
    if distance_href.is_none() || preliminary_href.is_none() {
        return Err(AppError::new("website.cart.legal"));
    }
    let terms = published_terms(ctx.handle()).await?;
    if terms.is_some() && !ask.terms {
        return Err(AppError::new("website.cart.terms"));
    }
    address_ready(&cart)?;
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
    let bill = bill_of(
        ctx.handle(),
        cart.coupon.as_deref(),
        goods,
        delivery,
        places,
    )
    .await?;
    // Loyalty writes only where a code is spent. A shop whose loyalty is
    // read-only takes no codes, and says so before the payment.
    if bill.quote.is_some() && ctx.is_read_only("loyalty") {
        return Err(AppError::new("website.coupon.unavailable").on_field("code"));
    }
    let accepted = if terms.is_some() {
        Some(ctx.now())
    } else {
        None
    };
    stamp_terms(ctx.handle(), &cart.id, accepted).await?;
    tick(ctx.handle(), &cart.id).await?;
    let quote = CartQuote {
        lines: &lines,
        goods,
        delivery,
        discount: bill.discount,
        total: bill.total,
    };
    let opened = ensure_attempt(ctx, &cart, &ask.provider, &quote, &currency).await?;
    let mut page = None;
    if opened.provider == "demo" && opened.state == "pending" {
        pay::collect(ctx, &opened.id).await?;
    } else if opened.provider == "iyzico"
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
    let opened = pay::opened(ctx, &payment).await?;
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

async fn ensure_attempt(
    ctx: &Ctx,
    cart: &CartRow,
    provider: &str,
    quote: &CartQuote<'_>,
    currency: &str,
) -> Result<pay::Opened> {
    if let Some(payment) = &cart.payment {
        let opened = pay::opened(ctx, payment).await?;
        if opened.state == "failed" {
            pay::release_failed(ctx, payment).await?;
            clear_payment(ctx.handle(), &cart.id).await?;
        } else {
            return Ok(opened);
        }
    }
    let attempt = pay::begin(ctx, provider, "cart", &cart.id, quote.total, currency).await?;
    remember_quote(ctx.handle(), &cart.id, &attempt.id, quote).await?;
    pay::opened(ctx, &attempt.id).await
}

async fn place(ctx: &Ctx, cart_id: &str) -> Result<Order> {
    let cart = load(ctx.handle(), cart_id).await?;
    if let Some(order_id) = &cart.order_id {
        return order(ctx.handle(), order_id).await;
    }
    if let Some(existing) = order_for_cart(ctx.handle(), cart_id).await? {
        remember_order(ctx.handle(), cart_id, &existing.id).await?;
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
    let currency = currency_of(ctx).await?;
    let places = places_of(ctx.handle(), &currency).await?;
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
    enough(ctx, &lines).await?;
    let (goods, delivery, bill) = if frozen {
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
            ctx.handle(),
            cart.coupon.as_deref(),
            goods,
            cart.quoted_discount_kurus.unwrap_or(0),
            total,
            places,
        )
        .await?;
        (goods, delivery, bill)
    } else {
        let goods = goods_of(&lines)?;
        let delivery = fee_of(ctx.handle(), &method, &lines, goods).await?;
        let bill = bill_of(
            ctx.handle(),
            cart.coupon.as_deref(),
            goods,
            delivery,
            places,
        )
        .await?;
        (goods, delivery, bill)
    };
    if bill.total != opened.amount_kurus || currency != opened.currency {
        return Err(AppError::new("website.cart.too_much"));
    }
    address_ready(&cart)?;
    let required = published_terms(ctx.handle()).await?.is_some();
    if required && cart.terms_accepted_at.is_none() {
        return Err(AppError::new("website.cart.terms"));
    }
    let accepted = if required {
        cart.terms_accepted_at
    } else {
        None
    };
    let method_row = delivery::get(ctx.handle(), &method).await?;
    let id = ids::new_id();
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
            currency: &currency,
            places,
            method: &method_row.id,
            method_name: &method_row.name,
            lines: &lines,
            accepted,
        },
    )
    .await;
    if let Err(err) = created {
        if err.code == "db.duplicate" {
            if let Some(existing) = order_for_cart(ctx.handle(), cart_id).await? {
                remember_order(ctx.handle(), cart_id, &existing.id).await?;
                return Ok(existing);
            }
            if bill.quote.is_some() {
                return Err(AppError::new("website.coupon.used").on_field("code"));
            }
        }
        return Err(err);
    }
    remember_order(ctx.handle(), &cart.id, &id).await?;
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

async fn tick(handle: &Handle, cart_id: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 distance_ok = true, preliminary_ok = true, version = version + 1",
        )
        .bind(("id", cart_id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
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
async fn remember_quote(
    handle: &Handle,
    cart_id: &str,
    payment: &str,
    quote: &CartQuote<'_>,
) -> Result<()> {
    let rows: Vec<serde_json::Value> = quote
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "listing": line.listing,
                "variant": line.variant,
                "unit_kurus": line.unit_kurus,
                "line_kurus": line.line_kurus,
            })
        })
        .collect();
    handle
        .conn()
        .query(
            "FOR $line IN $lines {
                 UPDATE shop_cart_line SET
                     quoted_unit_kurus = $line.unit_kurus,
                     quoted_line_kurus = $line.line_kurus
                 WHERE cart = type::record('shop_cart', $cart)
                   AND listing = type::record('shop_listing', $line.listing)
                   AND record::id(variant) = $line.variant;
             };
             UPDATE type::record('shop_cart', $cart) SET
                 payment = $payment,
                 quoted_goods_kurus = $goods,
                 quoted_delivery_kurus = $delivery,
                 quoted_discount_kurus = $discount,
                 quoted_total_kurus = $total,
                 version = version + 1",
        )
        .bind(("lines", rows))
        .bind(("cart", cart_id.to_string()))
        .bind(("payment", payment.to_string()))
        .bind(("goods", quote.goods))
        .bind(("delivery", quote.delivery))
        .bind(("discount", quote.discount))
        .bind(("total", quote.total))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn clear_payment(handle: &Handle, cart_id: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE shop_cart_line SET
                 quoted_unit_kurus = NONE, quoted_line_kurus = NONE
             WHERE cart = type::record('shop_cart', $id);
             UPDATE type::record('shop_cart', $id) SET
                 payment = NONE,
                 quoted_goods_kurus = NONE,
                 quoted_delivery_kurus = NONE,
                 quoted_discount_kurus = NONE,
                 quoted_total_kurus = NONE,
                 version = version + 1",
        )
        .bind(("id", cart_id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn remember_order(handle: &Handle, cart_id: &str, order_id: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 order_id = $order, version = version + 1
             WHERE order_id = NONE OR order_id = $order",
        )
        .bind(("id", cart_id.to_string()))
        .bind(("order", order_id.to_string()))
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

async fn order_for_cart(handle: &Handle, cart_id: &str) -> Result<Option<Order>> {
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
        let found = resolve_variant(handle, &row.listing, row.variant.as_deref()).await?;
        lines.push(OrderLine {
            listing: row.listing,
            name: row.name,
            qty: row.qty,
            unit_kurus: row.unit_kurus,
            line_kurus: row.line_kurus,
            variant: found.id,
        });
    }
    Ok(lines)
}
