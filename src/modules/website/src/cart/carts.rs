//! Opening, merging and changing one cart: its lines, address, method,
//! coupon and contact.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_products::published::VariantRef;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::coupon;
use crate::delivery;

use super::pricing::{ensure_priced, goods_of, priced};
use super::variants::resolve_variant;
use super::{Address, CartRow, stamp};

const MOST_QTY: i64 = 999;
const CART_COOKIE: &str = "xl_cart=";

/// The visitor id from a `Cookie` header, when it is one this cart issued.
pub fn visitor_from(cookie: &str) -> Option<String> {
    for part in cookie.split(';') {
        let part = part.trim();
        let Some(value) = part.strip_prefix(CART_COOKIE) else {
            continue;
        };
        let value = value.trim();
        if visitor_ok(value) {
            return Some(value.to_string());
        }
    }
    None
}

/// The cart for this visitor, or the customer's cart when they are signed in.
pub async fn open(
    handle: &Handle,
    visitor: &str,
    customer: Option<&str>,
    at: DateTime<Utc>,
) -> Result<String> {
    Ok(open_with_order(handle, visitor, customer, at).await?.0)
}

/// Keep the receipt for this visit separate from the cart that can take new items.
pub async fn open_with_order(
    handle: &Handle,
    visitor: &str,
    customer: Option<&str>,
    at: DateTime<Utc>,
) -> Result<(String, Option<String>)> {
    let visitor = visitor_id(visitor)?;
    let (from, receipt) = find(handle, true, &visitor).await?;
    let Some(customer) = customer.map(str::trim).filter(|s| !s.is_empty()) else {
        let id = match from {
            Some(id) => id,
            None => create_cart(handle, Some(visitor), None, at).await?,
        };
        return Ok((id, receipt));
    };
    let customer = person(customer)?;
    let (into, order) = find(handle, false, &customer).await?;
    let cart = join_carts(handle, visitor, customer, from, into, at).await?;
    Ok((cart, order.or(receipt)))
}

/// One cart for this cookie. A second ask returns the same cart.
pub async fn for_visitor(handle: &Handle, visitor: &str, at: DateTime<Utc>) -> Result<String> {
    open(handle, visitor, None, at).await
}

/// One cart for this customer. A second ask returns the same cart.
pub async fn for_customer(handle: &Handle, customer: &str, at: DateTime<Utc>) -> Result<String> {
    let customer = person(customer)?;
    if let (Some(id), _) = find(handle, false, &customer).await? {
        return Ok(id);
    }
    create_cart(handle, None, Some(customer), at).await
}

/// Only open carts can be joined. While the customer's payment is pending
/// the visitor keeps their cart until the next visit after the order.
pub async fn merge(
    handle: &Handle,
    visitor: &str,
    customer: &str,
    at: DateTime<Utc>,
) -> Result<String> {
    open(handle, visitor, Some(&person(customer)?), at).await
}

async fn join_carts(
    handle: &Handle,
    visitor: String,
    customer: String,
    from: Option<String>,
    into: Option<String>,
    at: DateTime<Utc>,
) -> Result<String> {
    match (from, into) {
        (None, None) => create_cart(handle, None, Some(customer), at).await,
        (None, Some(into)) => Ok(into),
        (Some(from), into) => {
            let source = load(handle, &from).await?;
            if source.payment.is_some() || source.order_id.is_some() {
                return Ok(into.unwrap_or(from));
            }
            let Some(into) = into else {
                handle.guarded(r#"LET $changed = (UPDATE type::record('shop_cart', $cart)
                    SET customer = $customer, visitor = NONE, touched_at = <datetime> $at, version += 1
                    WHERE visitor = $visitor AND payment = NONE AND order_id = NONE RETURN VALUE id);
                    IF array::len($changed) = 0 { THROW '{"code":"website.cart.closed"}' }"#)
                    .bind("cart", &from)
                    .bind("visitor", visitor)
                    .bind("at", stamp(at))
                    .bind("customer", customer)
                    .run().await?;
                return Ok(from);
            };
            let target = load(handle, &into).await?;
            if target.order_id.is_some() {
                // An earlier order may still hold the customer's lookup key.
                return Ok(from);
            }
            if target.payment.is_none() && from != into {
                pour(handle, &source, &into, at).await?;
            }
            Ok(into)
        }
    }
}

/// Add a published priced listing. The same listing sums, up to 999.
///
/// This is the product's default variant. A named size goes through
/// [`add_variant`]: two sizes of one listing are two lines (spec 187).
pub async fn add(
    handle: &Handle,
    cart_id: &str,
    listing: &str,
    qty: i64,
    at: DateTime<Utc>,
) -> Result<()> {
    add_variant(handle, cart_id, listing, None, qty, at).await
}

/// Add one variant of a published priced listing. `None` is the default.
///
/// A line is unique on the cart, the listing and the variant. A line that
/// still stores no variant is the default, so adding the default again sums
/// onto it and writes the id. A variant of another product is refused.
pub async fn add_variant(
    handle: &Handle,
    cart_id: &str,
    listing: &str,
    variant: Option<&str>,
    qty: i64,
    at: DateTime<Utc>,
) -> Result<()> {
    if !(1..=MOST_QTY).contains(&qty) {
        return Err(AppError::new("website.too_long").on_field("qty"));
    }
    let cart = load(handle, cart_id).await?;
    if cart.order_id.is_some() || cart.payment.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    let listing = listing.trim();
    if listing.is_empty() {
        return Err(AppError::new("website.blank").on_field("listing"));
    }
    ensure_priced(handle, listing).await?;
    let chosen = resolve_variant(handle, listing, variant).await?;
    handle
        .guarded(format!("{EDIT} {IF_OPEN}"))
        .bind("cart", &cart.id)
        .bind("at", stamp(at))
        .and(PUT_LINES)
        .bind("lines", [line(listing, &chosen, qty)])
        .run()
        .await?;
    Ok(())
}

/// The address the goods go to.
pub async fn set_address(
    handle: &Handle,
    cart_id: &str,
    address: Address<'_>,
    at: DateTime<Utc>,
) -> Result<()> {
    let cart = load(handle, cart_id).await?;
    if cart.order_id.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    let name = piece(address.name, "addressName", 200)?;
    let line = piece(address.line, "addressLine", 200)?;
    let city = piece(address.city, "city", 200)?;
    let country = piece(address.country, "country", 80)?;
    let zip = piece(address.zip, "zip", 20)?;
    handle
        .guarded(format!(
            "{EDIT}, address_name = $name, address_line = $line, address_city = $city,\
            address_country = $country, address_zip = $zip {IF_OPEN}"
        ))
        .bind("cart", &cart.id)
        .bind("at", stamp(at))
        .bind("name", name)
        .bind("line", line)
        .bind("city", city)
        .bind("country", country)
        .bind("zip", zip)
        .run()
        .await?;
    Ok(())
}

/// A published delivery method.
pub async fn set_method(
    handle: &Handle,
    cart_id: &str,
    method: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    let cart = load(handle, cart_id).await?;
    if cart.order_id.is_some() || cart.payment.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    let method = method.trim();
    let stored = delivery::get(handle, method).await?;
    if !stored.published || stored.archived {
        return Err(AppError::new("website.cart.method").on_field("method"));
    }
    handle
        .guarded(format!(
            "{EDIT}, method = type::record('delivery_method', $method) {IF_OPEN}"
        ))
        .bind("cart", &cart.id)
        .bind("at", stamp(at))
        .bind("method", stored.id)
        .run()
        .await?;
    Ok(())
}

/// A failed card attempt can be retried without a code that the shop
/// stopped accepting. An outstanding attempt may still be paid.
pub(super) async fn can_drop_code(ctx: &Ctx, cart: &CartRow) -> Result<bool> {
    let Some(payment) = &cart.payment else {
        return Ok(false);
    };
    Ok(cart.coupon.is_some()
        && ctx.workspace_has("payment")
        && !ctx.is_read_only("payment")
        && xlarge_module_payment::published::opened(ctx, payment)
            .await?
            .state
            == "failed")
}

/// Pay posts the code box even on a retry. Only the separate remove
/// button clears a saved code.
pub async fn set_pay_code(
    ctx: &Ctx,
    cart_id: &str,
    code: &str,
    places: u32,
    at: DateTime<Utc>,
) -> Result<()> {
    let code = code.trim();
    if code.is_empty() || load(ctx.handle(), cart_id).await?.coupon.as_deref() == Some(code) {
        return Ok(());
    }
    set_code(ctx, cart_id, code, places, at).await
}

/// The loyalty code on this cart. An empty code clears it. A refusal says
/// why and leaves the cart as it was. The code is spent when the order is
/// written, not here. `places` are the workspace's currency's.
pub async fn set_code(
    ctx: &Ctx,
    cart_id: &str,
    code: &str,
    places: u32,
    at: DateTime<Utc>,
) -> Result<()> {
    let handle = ctx.handle();
    let cart = load(handle, cart_id).await?;
    let code = code.trim();
    if cart.order_id.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    if let Some(payment) = &cart.payment {
        if !code.is_empty() || !can_drop_code(ctx, &cart).await? {
            return Err(AppError::new("website.cart.closed"));
        }
        return super::checkout::release_attempt(ctx, &cart.id, payment, Some(at)).await;
    }
    if code.is_empty() {
        return write_code(handle, &cart.id, "", at).await;
    }
    if code.len() > 60 {
        return Err(AppError::new("website.coupon.unknown").on_field("code"));
    }
    let lines = priced(handle, &cart.id, places).await?;
    if lines.is_empty() {
        return Err(AppError::new("website.cart.empty"));
    }
    let goods = goods_of(&lines)?;
    let quoted = coupon::quote(ctx, code, goods, places).await?;
    if quoted.amount_kurus.min(goods) <= 0 {
        return Err(AppError::new("website.coupon.nothing").on_field("code"));
    }
    write_code(handle, &cart.id, &quoted.code, at).await
}

async fn write_code(handle: &Handle, cart_id: &str, code: &str, at: DateTime<Utc>) -> Result<()> {
    handle
        .guarded(format!(
            "{EDIT}, coupon = IF $code = '' THEN NONE ELSE $code END {IF_OPEN}"
        ))
        .bind("cart", cart_id)
        .bind("at", stamp(at))
        .bind("code", code)
        .run()
        .await?;
    Ok(())
}

/// An e-mail, and whether this person asked for offers.
pub async fn set_contact(
    handle: &Handle,
    cart_id: &str,
    email: &str,
    marketing: bool,
    at: DateTime<Utc>,
) -> Result<()> {
    let cart = load(handle, cart_id).await?;
    if cart.order_id.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    let email = email_of(email)?;
    handle
        .guarded(format!(
            "{EDIT}, email = $email, marketing = $marketing {IF_OPEN}"
        ))
        .bind("cart", &cart.id)
        .bind("at", stamp(at))
        .bind("email", email)
        .bind("marketing", marketing)
        .run()
        .await?;
    Ok(())
}

pub(super) async fn load(handle: &Handle, id: &str) -> Result<CartRow> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, email, address_name, address_line, address_city,
                    address_country, address_zip,
                    IF method = NONE THEN NONE ELSE record::id(method) END AS method,
                    version, payment, order_id, coupon, terms_accepted_at,
                    quoted_goods_kurus, quoted_delivery_kurus,
                    quoted_discount_kurus, quoted_total_kurus
             FROM ONLY type::record('shop_cart', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<CartRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("website.not_found"))
}

/// All edits and Pay write the same cart row. A collision retries the
/// condition along with the lines, including both sides of a merge.
pub(super) const EDIT: &str = "
    LET $target = type::record('shop_cart', $cart);
    LET $changed = (UPDATE $target SET touched_at = <datetime> $at, version += 1";

pub(super) const IF_OPEN: &str = r#"
    WHERE payment = NONE AND order_id = NONE RETURN VALUE id);
    IF array::len($changed) = 0 { THROW '{"code":"website.cart.closed"}' }"#;

fn line(listing: &str, chosen: &VariantRef, qty: i64) -> serde_json::Value {
    serde_json::json!({"listing": listing, "variant": chosen.id, "is_default": chosen.is_default, "qty": qty})
}

const PUT_LINES: &str = r#"
FOR $line IN $lines {
    LET $listing = type::record('shop_listing', $line.listing);
    LET $variant = type::record('product_variant', $line.variant);
    LET $old = (SELECT id, qty FROM shop_cart_line WHERE cart = $target
        AND listing = $listing AND (variant = $variant OR ($line.is_default AND variant = NONE))
        ORDER BY id LIMIT 1)[0];
    IF $old != NONE {
        IF $old.qty + $line.qty > 999 { THROW '{"code":"website.too_long","field":"qty"}' };
        UPDATE type::record('shop_cart_line', record::id($old.id)) SET qty += $line.qty, variant = $variant;
    } ELSE {
        CREATE shop_cart_line SET cart = $target, listing = $listing, variant = $variant, qty = $line.qty;
    };
}"#;

/// A completed cart keeps its lookup until the next visit. This includes
/// carts placed before the shop began handing back a fresh cart.
async fn find(
    handle: &Handle,
    visitor: bool,
    value: &str,
) -> Result<(Option<String>, Option<String>)> {
    let mut response = if visitor {
        handle
            .conn()
            .query("SELECT record::id(id) AS id, order_id, payment FROM shop_cart WHERE visitor = $value LIMIT 1")
            .bind(("value", value.to_string()))
            .await?
            .check()?
    } else {
        handle
            .conn()
            .query("SELECT record::id(id) AS id, order_id, payment FROM shop_cart WHERE customer = $value LIMIT 1")
            .bind(("value", value.to_string()))
            .await?
            .check()?
    };
    #[derive(Deserialize, SurrealValue)]
    struct Found {
        id: String,
        order_id: Option<String>,
        payment: Option<String>,
    }
    let found: Vec<Found> = response.take(0)?;
    let Some(row) = found.into_iter().next() else {
        return Ok((None, None));
    };
    let order = match row.order_id {
        Some(id) => id,
        // An earlier checkout could stop between writing and linking the order.
        None if row.payment.is_some() => {
            let Some(order) = super::checkout::order_for_cart(handle, &row.id).await? else {
                return Ok((Some(row.id), None));
            };
            order.id
        }
        None => return Ok((Some(row.id), None)),
    };
    handle
        .guarded(
            "UPDATE type::record('shop_cart', $id)
             SET visitor = NONE, customer = NONE, order_id = $order, version += 1
             WHERE (order_id = $order OR order_id = NONE)
               AND (($visitor AND visitor = $value) OR (!$visitor AND customer = $value))",
        )
        .bind("id", row.id)
        .bind("value", value)
        .bind("order", &order)
        .bind("visitor", visitor)
        .run()
        .await?;
    Ok((None, Some(order)))
}

async fn create_cart(
    handle: &Handle,
    visitor: Option<String>,
    customer: Option<String>,
    at: DateTime<Utc>,
) -> Result<String> {
    let id = ids::new_id();
    let created = handle
        .conn()
        .query(
            "CREATE type::record('shop_cart', $id) SET
                 visitor = IF $visitor = '' THEN NONE ELSE $visitor END,
                 customer = IF $customer = '' THEN NONE ELSE $customer END,
                 touched_at = <datetime> $at",
        )
        .bind(("id", id.clone()))
        .bind(("visitor", visitor.clone().unwrap_or_default()))
        .bind(("customer", customer.clone().unwrap_or_default()))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map_err(AppError::from));
    if let Err(err) = created {
        if err.code == "db.duplicate" {
            if let Some(visitor) = visitor
                && let (Some(existing), _) = find(handle, true, &visitor).await?
            {
                return Ok(existing);
            }
            if let Some(customer) = customer
                && let (Some(existing), _) = find(handle, false, &customer).await?
            {
                return Ok(existing);
            }
        }
        return Err(err);
    }
    Ok(id)
}

async fn pour(handle: &Handle, from: &CartRow, into: &str, at: DateTime<Utc>) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(listing) AS listing, qty,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant
             FROM shop_cart_line
             WHERE cart = type::record('shop_cart', $cart)",
        )
        .bind(("cart", from.id.clone()))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Moved {
        listing: String,
        qty: i64,
        variant: Option<String>,
    }
    let moved: Vec<Moved> = response.take(0).map_err(AppError::from)?;
    let mut lines = Vec::with_capacity(moved.len());
    for item in moved {
        let chosen = resolve_variant(handle, &item.listing, item.variant.as_deref()).await?;
        lines.push(line(&item.listing, &chosen, item.qty));
    }
    handle
        .guarded(format!("{EDIT} {IF_OPEN}"))
        .bind("cart", into)
        .bind("at", stamp(at))
        .and(
            r#"LET $source = type::record('shop_cart', $from);
            LET $gone = (DELETE $source WHERE version = $version AND visitor != NONE
                AND payment = NONE AND order_id = NONE RETURN BEFORE);
            IF array::len($gone) = 0 { THROW '{"code":"website.cart.closed"}' };
            DELETE shop_cart_line WHERE cart = $source"#,
        )
        .and(PUT_LINES)
        .bind("from", &from.id)
        .bind("version", from.version)
        .bind("lines", lines)
        .run()
        .await?;
    Ok(())
}

fn visitor_id(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if visitor_ok(&text) {
        Ok(text)
    } else {
        Err(AppError::new("website.blank").on_field("visitor"))
    }
}

fn visitor_ok(value: &str) -> bool {
    let bytes = value.as_bytes();
    (16..=40).contains(&bytes.len()) && bytes.iter().all(|byte| byte.is_ascii_alphanumeric())
}

fn person(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field("customer"));
    }
    if text.chars().count() > 200 {
        return Err(AppError::new("website.too_long").on_field("customer"));
    }
    Ok(text)
}

fn piece(raw: &str, field: &'static str, most: usize) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.cart.address").on_field(field));
    }
    if text.chars().count() > most {
        return Err(AppError::new("website.too_long").on_field(field));
    }
    Ok(text)
}

fn email_of(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    let Some(at) = text.find('@') else {
        return Err(AppError::new("website.cart.email").on_field("email"));
    };
    if at == 0 || at + 1 >= text.len() || text.len() > 254 || text.contains(char::is_whitespace) {
        return Err(AppError::new("website.cart.email").on_field("email"));
    }
    Ok(text)
}
