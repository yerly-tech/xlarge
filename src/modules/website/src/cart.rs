//! The shop cart and checkout (spec 179, gap B16).
//!
//! A visitor has one cart, named by the cookie. A signed-in customer has one,
//! and signing in joins editable carts. The delivery fee is one
//! band from the method (gap B17). The two consent boxes link to published
//! pages. The shop terms are the merchant's own words when they have written
//! them; this module invents none. The order is written once,
//! when the payment is done or a bank transfer is chosen.
//!
//! A cart left for the workspace's wait (gap B18), by someone who gave an
//! e-mail and asked for offers, gets one reminder. A second pass sends nothing.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_payment::published::Payer;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;

use crate::coupon::{self, Quoted};

mod carts;
mod checkout;
mod pricing;
mod settings;
mod variants;

pub use carts::{
    add, add_variant, for_customer, for_visitor, merge, open, open_with_order, set_address,
    set_code, set_contact, set_method, set_pay_code, visitor_from,
};
pub use checkout::{
    finish_paid, has_code, noted, order_lines, pay, set_extras, set_provider, settle,
};
pub use pricing::{html, preview};
pub use settings::{published_terms, remind, save_settings, save_terms, shop_setup};
pub(crate) use variants::fill_default_variants;

/// Where the goods go.
pub struct Address<'a> {
    pub name: &'a str,
    pub line: &'a str,
    pub city: &'a str,
    pub country: &'a str,
    pub zip: &'a str,
}

/// What paying asks. The payer is sent to iyzico and not stored.
pub struct PayAsk {
    pub provider: String,
    pub distance: bool,
    pub preliminary: bool,
    /// The shop-terms box. Ignored when the merchant has saved no terms.
    pub terms: bool,
    pub payer: Option<Payer>,
    pub callback: Option<String>,
}

/// The attempt the customer was sent to, and the order when one exists.
#[derive(Debug, Clone)]
pub struct Paid {
    pub payment: String,
    pub link: String,
    pub state: String,
    pub provider: String,
    pub order: Option<String>,
    pub page: Option<String>,
}

/// One order. A cart has at most one.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub struct Order {
    pub id: String,
    pub payment: String,
    pub provider: String,
    pub goods_kurus: i64,
    pub delivery_kurus: i64,
    pub discount_kurus: i64,
    pub total_kurus: i64,
    pub currency: String,
    pub coupon: Option<String>,
    /// When the visitor accepted the shop's terms. None when none were required.
    #[serde(default)]
    pub terms_accepted_at: Option<DateTime<Utc>>,
}

/// The cart as the page draws it.
#[derive(Debug, Clone)]
pub struct CartView {
    pub id: String,
    pub lines: Vec<PricedLine>,
    pub goods_kurus: i64,
    pub delivery_kurus: Option<i64>,
    pub discount_kurus: i64,
    pub total_kurus: i64,
    pub currency: String,
    /// How many places the currency has.
    pub places: u32,
    pub coupon: Option<String>,
    pub coupon_notice: Option<String>,
    pub can_redeem: bool,
    pub can_pay: bool,
    pub distance_href: Option<String>,
    pub preliminary_href: Option<String>,
    /// `/shop/terms` when the merchant has written terms.
    pub terms_href: Option<String>,
    pub methods: Vec<(String, String)>,
    pub order: Option<String>,
    /// The checkout step this page draws. None is the one-page cart.
    pub step: Option<String>,
    /// Extra lines the address step asks for.
    pub extras: Vec<String>,
}

/// One priced line. The price is the listing's own plus the variant's
/// extra (spec 187), in whole minor units of the workspace's currency. A product with only its default variant adds nothing.
#[derive(Debug, Clone)]
pub struct PricedLine {
    pub listing: String,
    pub name: String,
    pub qty: i64,
    pub unit_kurus: i64,
    pub line_kurus: i64,
    /// The product the listing sells.
    pub product: String,
    /// The variant this line is. A line that stored none reads as the default.
    pub variant: String,
    /// The combination with no values: the product itself.
    pub is_default: bool,
}

/// One line of a written order, with the variant filled in when the row
/// stored none (spec 187).
#[derive(Debug, Clone)]
pub struct OrderLine {
    pub listing: String,
    pub name: String,
    pub qty: i64,
    pub unit_kurus: i64,
    pub line_kurus: i64,
    pub variant: String,
}

/// The pages and the reminder wait. `version` 0 creates the row.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShopSetup {
    #[serde(default)]
    pub distance_slug: Option<String>,
    #[serde(default)]
    pub preliminary_slug: Option<String>,
    #[serde(default)]
    pub remind_hours: Option<i64>,
    /// Absent keeps the saved terms. Null or a blank clears them.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub terms: Option<Option<String>>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct SettingsRow {
    distance_slug: Option<String>,
    preliminary_slug: Option<String>,
    remind_hours: i64,
    #[serde(default)]
    terms: Option<String>,
    version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct CartRow {
    id: String,
    version: i64,
    email: Option<String>,
    address_name: Option<String>,
    address_line: Option<String>,
    address_city: Option<String>,
    address_country: Option<String>,
    address_zip: Option<String>,
    method: Option<String>,
    payment: Option<String>,
    order_id: Option<String>,
    coupon: Option<String>,
    #[serde(default)]
    terms_accepted_at: Option<DateTime<Utc>>,
    /// The quote stored with the payment. None until an attempt is opened.
    #[serde(default)]
    quoted_goods_kurus: Option<i64>,
    #[serde(default)]
    quoted_delivery_kurus: Option<i64>,
    #[serde(default)]
    quoted_discount_kurus: Option<i64>,
    #[serde(default)]
    quoted_total_kurus: Option<i64>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct LeftCart {
    id: String,
    email: Option<String>,
    touched_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct RawLine {
    listing: String,
    product: String,
    name: Option<String>,
    qty: i64,
    price_kurus: Option<i64>,
    published: bool,
    archived: bool,
    variant: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct QuotedLine {
    listing: String,
    product: String,
    name: Option<String>,
    qty: i64,
    quoted_unit_kurus: Option<i64>,
    quoted_line_kurus: Option<i64>,
    variant: Option<String>,
}

/// What the terms screen reads. Version 0 means the row does not exist yet.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShopSetupView {
    pub id: String,
    pub version: i64,
    pub terms: String,
    pub distance_slug: String,
    pub preliminary_slug: String,
    pub remind_hours: i64,
}

/// The words the terms screen saves. A blank clears them.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TermsSave {
    #[serde(default)]
    pub terms: String,
}

struct Bill {
    discount: i64,
    total: i64,
    quote: Option<Quoted>,
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339()
}

/// The claim of a code. The host's static statement that spends it follows
/// (spec 178, ADR 0050), then the order. An order with no code carries
/// neither: it names no table of loyalty's, so it is written while loyalty is
/// read-only.
const CODE_CLAIM: &str = "\
LET $once = IF $single THEN $code_text ELSE $id END;
CREATE shop_coupon_lock SET
    once_key = $once, code = $code_text, order_id = $id,
    amount_kurus = $amount_int;
";

const ORDER: &str = "
CREATE type::record('shop_order', $id) SET
    cart = $cart, payment = $payment, provider = $provider,
    goods_kurus = $goods, delivery_kurus = $delivery,
    discount_kurus = $amount_int, total_kurus = $total,
    currency = $currency, method = $method, method_name = $method_name, discount_unspent = $unspent ?? NONE,
    address_name = $name, address_line = $address_line, address_city = $city,
    address_country = $country, address_zip = $zip,
    email = IF $email = '' THEN NONE ELSE $email END,
    coupon = IF $code_text = '' THEN NONE ELSE $code_text END,
    terms_accepted_at = IF $accepted = '' THEN NONE ELSE <datetime> $accepted END;
FOR $line IN $lines {
    CREATE shop_order_line SET
        order = type::record('shop_order', $id),
        listing = $line.listing, name = $line.name, qty = $line.qty,
        unit_kurus = $line.unit_kurus, line_kurus = $line.line_kurus,
        variant = IF $line.variant = '' THEN NONE
            ELSE type::record('product_variant', $line.variant) END;
};";

/// The order, its lines and the code's spend, as one transaction.
struct OrderWrite<'a> {
    id: &'a str,
    cart: &'a CartRow,
    payment: &'a str,
    provider: &'a str,
    goods: i64,
    delivery: i64,
    bill: &'a Bill,
    currency: &'a str,
    places: u32,
    method: &'a str,
    method_name: &'a str,
    lines: &'a [PricedLine],
    accepted: Option<DateTime<Utc>>,
    paid: bool,
}

async fn write_order(ctx: &Ctx, order: OrderWrite<'_>) -> Result<()> {
    let OrderWrite {
        id,
        cart,
        payment,
        provider,
        goods,
        delivery,
        bill,
        currency,
        places,
        method,
        method_name,
        lines,
        accepted,
        paid,
    } = order;
    let quote = bill.quote.clone();
    let mut unspent = None;
    let write = if quote.is_some() {
        let spend = coupon::spend_extra();
        ctx.handle().guarded(format!("{CODE_CLAIM}{spend}{ORDER}"))
    } else if paid && cart.coupon.is_some() {
        // The frozen discount belongs to the order even without a redemption.
        unspent = Some(xlarge_platform::i18n::say_from(
            crate::dictionary,
            ctx.language(),
            "website.discount_unspent",
            &[],
        ));
        ctx.handle()
            .guarded(ORDER)
            .and(xlarge_platform::event::statement())
            .bind("event_name", "website.discount_unspent")
            .bind(
                "event_payload",
                serde_json::json!({
                    "order": id, "discountKurus": bill.discount, "currency": currency
                }),
            )
            .bind("script_depth", xlarge_platform::event::script_depth())
    } else {
        ctx.handle().guarded(ORDER)
    };
    let quoted = quote.unwrap_or(Quoted {
        code: String::new(),
        amount_kurus: 0,
        single: false,
        code_id: String::new(),
        card_id: String::new(),
        card_version: -1,
        program_id: String::new(),
    });
    let rows: Vec<serde_json::Value> = lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "listing": line.listing,
                "name": line.name,
                "qty": line.qty,
                "unit_kurus": line.unit_kurus,
                "line_kurus": line.line_kurus,
                "variant": line.variant,
            })
        })
        .collect();
    xlarge_module_payment::published::require_payment(write, payment, !paid)
        .bind("id", id.to_string())
        .bind("cart", cart.id.clone())
        .bind("payment", payment.to_string())
        .bind("provider", provider.to_string())
        .bind("goods", goods)
        .bind("delivery", delivery)
        .bind("amount_int", bill.discount)
        .bind("total", bill.total)
        .bind("currency", currency.to_string())
        .bind("method", method.to_string())
        .bind("method_name", method_name)
        .bind("unspent", unspent)
        .bind("name", cart.address_name.clone().unwrap_or_default())
        .bind(
            "address_line",
            cart.address_line.clone().unwrap_or_default(),
        )
        .bind("city", cart.address_city.clone().unwrap_or_default())
        .bind("country", cart.address_country.clone().unwrap_or_default())
        .bind("zip", cart.address_zip.clone().unwrap_or_default())
        .bind("email", cart.email.clone().unwrap_or_default())
        .bind("accepted", accepted.map(stamp).unwrap_or_default())
        .bind("paid", paid)
        .bind("code_text", cart.coupon.as_deref().unwrap_or_default())
        .bind("single", quoted.single)
        .bind("code_id", quoted.code_id)
        .bind("card_id", quoted.card_id)
        .bind("card_version", quoted.card_version)
        .bind("program", quoted.program_id)
        .bind("amount", crate::tender::major(bill.discount, places))
        .bind("lines", rows)
        .run()
        .await
        .map(|_| ())
}
