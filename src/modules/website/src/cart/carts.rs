//! Opening, merging and changing one cart: its lines, address, method,
//! coupon and contact.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_products::published::VariantRef;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::coupon;
use crate::delivery;

use super::pricing::{ensure_priced, goods_of, priced};
use super::variants::resolve_variant;
use super::{Address, CartRow, LineQty, stamp};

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
    match customer.map(str::trim).filter(|text| !text.is_empty()) {
        Some(customer) => merge(handle, visitor, customer, at).await,
        None => for_visitor(handle, visitor, at).await,
    }
}

/// One cart for this cookie. A second ask returns the same cart.
pub async fn for_visitor(handle: &Handle, visitor: &str, at: DateTime<Utc>) -> Result<String> {
    let visitor = visitor_id(visitor)?;
    if let Some(id) = find(handle, true, &visitor).await? {
        return Ok(id);
    }
    create_cart(handle, Some(visitor), None, at).await
}

/// One cart for this customer. A second ask returns the same cart.
pub async fn for_customer(handle: &Handle, customer: &str, at: DateTime<Utc>) -> Result<String> {
    let customer = person(customer)?;
    if let Some(id) = find(handle, false, &customer).await? {
        return Ok(id);
    }
    create_cart(handle, None, Some(customer), at).await
}

/// Pour the visitor's lines into the customer's cart. One cart remains.
pub async fn merge(
    handle: &Handle,
    visitor: &str,
    customer: &str,
    at: DateTime<Utc>,
) -> Result<String> {
    let visitor = visitor_id(visitor)?;
    let customer = person(customer)?;
    let from = find(handle, true, &visitor).await?;
    let into = find(handle, false, &customer).await?;
    match (from, into) {
        (None, None) => create_cart(handle, None, Some(customer), at).await,
        (None, Some(into)) => Ok(into),
        (Some(from), None) => {
            adopt(handle, &from, &customer, at).await?;
            Ok(from)
        }
        (Some(from), Some(into)) if from == into => Ok(into),
        (Some(from), Some(into)) => {
            pour(handle, &from, &into, at).await?;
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
    put_line(handle, &cart.id, listing, &chosen, qty).await?;
    touch(handle, &cart.id, at).await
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
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 address_name = $name, address_line = $line, address_city = $city,
                 address_country = $country, address_zip = $zip,
                 touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart.id))
        .bind(("name", name))
        .bind(("line", line))
        .bind(("city", city))
        .bind(("country", country))
        .bind(("zip", zip))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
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
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 method = type::record('delivery_method', $method),
                 touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart.id))
        .bind(("method", stored.id))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// The loyalty code on this cart. An empty code clears it. A refusal says
/// why and leaves the cart as it was. The code is spent when the order is
/// written, not here. `places` are the workspace's currency's.
pub async fn set_code(
    handle: &Handle,
    cart_id: &str,
    code: &str,
    places: u32,
    at: DateTime<Utc>,
) -> Result<()> {
    let cart = load(handle, cart_id).await?;
    if cart.order_id.is_some() || cart.payment.is_some() {
        return Err(AppError::new("website.cart.closed"));
    }
    let code = code.trim();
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
    let quoted = coupon::quote(handle, code, goods, places).await?;
    if quoted.amount_kurus.min(goods) <= 0 {
        return Err(AppError::new("website.coupon.nothing").on_field("code"));
    }
    write_code(handle, &cart.id, &quoted.code, at).await
}

async fn write_code(handle: &Handle, cart_id: &str, code: &str, at: DateTime<Utc>) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 coupon = IF $code = '' THEN NONE ELSE $code END,
                 touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart_id.to_string()))
        .bind(("code", code.to_string()))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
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
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 email = $email, marketing = $marketing,
                 touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart.id))
        .bind(("email", email))
        .bind(("marketing", marketing))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}
pub(super) async fn load(handle: &Handle, id: &str) -> Result<CartRow> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, email, address_name, address_line, address_city,
                    address_country, address_zip,
                    IF method = NONE THEN NONE ELSE record::id(method) END AS method,
                    payment, order_id, coupon, terms_accepted_at,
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

async fn line_of(
    handle: &Handle,
    cart_id: &str,
    listing: &str,
    chosen: &VariantRef,
) -> Result<Option<LineQty>> {
    let mut response = if chosen.is_default {
        handle
            .conn()
            .query(
                "SELECT record::id(id) AS id, qty FROM shop_cart_line
                 WHERE cart = type::record('shop_cart', $cart)
                   AND listing = type::record('shop_listing', $listing)
                   AND (
                       variant = NONE
                       OR variant = type::record('product_variant', $variant)
                   )
                 ORDER BY id LIMIT 1",
            )
            .bind(("cart", cart_id.to_string()))
            .bind(("listing", listing.to_string()))
            .bind(("variant", chosen.id.clone()))
            .await
            .map_err(AppError::from)?
    } else {
        handle
            .conn()
            .query(
                "SELECT record::id(id) AS id, qty FROM shop_cart_line
                 WHERE cart = type::record('shop_cart', $cart)
                   AND listing = type::record('shop_listing', $listing)
                   AND variant = type::record('product_variant', $variant)
                 LIMIT 1",
            )
            .bind(("cart", cart_id.to_string()))
            .bind(("listing", listing.to_string()))
            .bind(("variant", chosen.id.clone()))
            .await
            .map_err(AppError::from)?
    };
    let found: Vec<LineQty> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}
async fn put_line(
    handle: &Handle,
    cart_id: &str,
    listing: &str,
    chosen: &VariantRef,
    qty: i64,
) -> Result<()> {
    if let Some(line) = line_of(handle, cart_id, listing, chosen).await? {
        let next = line.qty.saturating_add(qty);
        if next > MOST_QTY {
            return Err(AppError::new("website.too_long").on_field("qty"));
        }
        handle
            .conn()
            .query(
                "UPDATE type::record('shop_cart_line', $id) SET
                     qty = $qty,
                     variant = type::record('product_variant', $variant)",
            )
            .bind(("id", line.id))
            .bind(("qty", next))
            .bind(("variant", chosen.id.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    } else {
        handle
            .conn()
            .query(
                "CREATE shop_cart_line SET
                     cart = type::record('shop_cart', $cart),
                     listing = type::record('shop_listing', $listing),
                     variant = type::record('product_variant', $variant),
                     qty = $qty",
            )
            .bind(("cart", cart_id.to_string()))
            .bind(("listing", listing.to_string()))
            .bind(("variant", chosen.id.clone()))
            .bind(("qty", qty))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}
async fn find(handle: &Handle, visitor: bool, value: &str) -> Result<Option<String>> {
    if visitor {
        let mut response = handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM shop_cart WHERE visitor = $value LIMIT 1")
            .bind(("value", value.to_string()))
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = response.take(0).map_err(AppError::from)?;
        return Ok(found.into_iter().next());
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM shop_cart WHERE customer = $value LIMIT 1")
        .bind(("value", value.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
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
                && let Some(existing) = find(handle, true, &visitor).await?
            {
                return Ok(existing);
            }
            if let Some(customer) = customer
                && let Some(existing) = find(handle, false, &customer).await?
            {
                return Ok(existing);
            }
        }
        return Err(err);
    }
    Ok(id)
}

async fn adopt(handle: &Handle, cart_id: &str, customer: &str, at: DateTime<Utc>) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 customer = $customer, visitor = NONE,
                 touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart_id.to_string()))
        .bind(("customer", customer.to_string()))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn pour(handle: &Handle, from: &str, into: &str, at: DateTime<Utc>) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(listing) AS listing, qty,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant
             FROM shop_cart_line
             WHERE cart = type::record('shop_cart', $cart)",
        )
        .bind(("cart", from.to_string()))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Moved {
        listing: String,
        qty: i64,
        variant: Option<String>,
    }
    let moved: Vec<Moved> = response.take(0).map_err(AppError::from)?;
    for line in moved {
        let chosen = resolve_variant(handle, &line.listing, line.variant.as_deref()).await?;
        put_line(handle, into, &line.listing, &chosen, line.qty).await?;
    }
    handle
        .conn()
        .query("DELETE shop_cart_line WHERE cart = type::record('shop_cart', $id)")
        .bind(("id", from.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query("DELETE type::record('shop_cart', $id)")
        .bind(("id", from.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    touch(handle, into, at).await
}

async fn touch(handle: &Handle, cart_id: &str, at: DateTime<Utc>) -> Result<()> {
    handle
        .conn()
        .query(
            "UPDATE type::record('shop_cart', $id) SET
                 touched_at = <datetime> $at, version = version + 1",
        )
        .bind(("id", cart_id.to_string()))
        .bind(("at", stamp(at)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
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
