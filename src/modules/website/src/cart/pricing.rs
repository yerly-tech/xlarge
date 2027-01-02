//! Pricing a cart and drawing its page: lines, fee, discount and total.

use std::collections::HashMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_products::published::{self as products};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::coupon;
use crate::delivery;
use crate::draw::{self, CheckoutLine, CheckoutPage};
use crate::tender::{Tender, surcharge};

use super::carts::load;
use super::settings::{legal_hrefs, published_terms};
use super::variants::resolve_variant;
use super::{Bill, CartView, PricedLine, QuotedLine, RawLine};

/// Lines, the fee and the two links, for the page. An empty cart is zero.
pub async fn preview(ctx: &Ctx, cart_id: &str, currency: &str) -> Result<CartView> {
    let handle = ctx.handle();
    let cart = load(handle, cart_id).await?;
    let frozen_currency = if let Some(payment) = &cart.payment
        && cart.quoted_total_kurus.is_some()
        && ctx.workspace_keeps_records("payment").await?
    {
        Some(
            xlarge_module_payment::published::opened(ctx, payment)
                .await?
                .currency,
        )
    } else {
        None
    };
    let Tender {
        code: currency,
        places,
    } = Tender::named(handle, frozen_currency.as_deref().unwrap_or(currency)).await?;
    let quoted =
        if cart.quoted_total_kurus.is_some() && !super::carts::can_drop_code(ctx, &cart).await? {
            quoted_lines(handle, &cart.id).await?
        } else {
            None
        };
    let (lines, goods_kurus, delivery_kurus, discount_kurus, coupon, coupon_notice, total_kurus) =
        if let (Some(lines), Some(total), Some(goods)) =
            (quoted, cart.quoted_total_kurus, cart.quoted_goods_kurus)
        {
            (
                lines,
                goods,
                cart.quoted_delivery_kurus,
                cart.quoted_discount_kurus.unwrap_or(0),
                cart.coupon.clone(),
                None,
                total,
            )
        } else {
            let lines = priced(handle, &cart.id, places).await?;
            let goods_kurus = goods_of(&lines)?;
            let delivery_kurus = match &cart.method {
                Some(method) => Some(fee_of(handle, method, &lines, goods_kurus).await?),
                None => None,
            };
            let (discount_kurus, coupon, coupon_notice) =
                shown_coupon(ctx, cart.coupon.as_deref(), goods_kurus, places).await;
            let total_kurus = goods_kurus
                .checked_sub(discount_kurus)
                .and_then(|net| net.checked_add(delivery_kurus.unwrap_or(0)))
                .ok_or_else(|| AppError::new("website.cart.too_much"))?;
            (
                lines,
                goods_kurus,
                delivery_kurus,
                discount_kurus,
                coupon,
                coupon_notice,
                total_kurus,
            )
        };
    let (distance_href, preliminary_href) = legal_hrefs(handle).await?;
    let terms_href = published_terms(handle)
        .await?
        .map(|_| "/shop/terms".to_string());
    let methods = delivery::public_rules(handle)
        .await?
        .into_iter()
        .map(|method| (method.id, method.name))
        .collect();
    Ok(CartView {
        id: cart.id,
        lines,
        goods_kurus,
        delivery_kurus,
        discount_kurus,
        total_kurus,
        currency,
        places,
        coupon,
        coupon_notice,
        can_redeem: ctx.workspace_has("loyalty") && coupon::is_wired(),
        can_pay: ctx.workspace_has("payment"),
        distance_href,
        preliminary_href,
        terms_href,
        methods,
        order: cart.order_id,
        step: None,
        extras: Vec::new(),
    })
}

/// The checkout page. The notice is an error code, drawn as words.
pub fn html(
    theme: &str,
    language: &str,
    view: &CartView,
    notice: Option<&str>,
    page_url: Option<&str>,
) -> String {
    draw::checkout(
        theme,
        language,
        &CheckoutPage {
            lines: view
                .lines
                .iter()
                .map(|line| CheckoutLine {
                    name: line.name.clone(),
                    qty: line.qty,
                    line_kurus: line.line_kurus,
                })
                .collect(),
            goods_kurus: view.goods_kurus,
            delivery_kurus: view.delivery_kurus,
            discount_kurus: view.discount_kurus,
            total_kurus: view.total_kurus,
            tender: Tender {
                code: view.currency.clone(),
                places: view.places,
            },
            coupon: view.coupon.clone(),
            coupon_notice: view.coupon_notice.clone(),
            can_redeem: view.can_redeem,
            can_pay: view.can_pay,
            distance_href: view.distance_href.clone(),
            preliminary_href: view.preliminary_href.clone(),
            terms_href: view.terms_href.clone(),
            methods: view.methods.clone(),
            notice: notice.map(str::to_string),
            page_url: page_url.map(str::to_string),
            order: view.order.clone(),
            step: view.step.clone(),
            extras: view.extras.clone(),
        },
    )
}
/// Only the identifiers to spend are looked up after checkout. Prices and
/// discounts are the amounts the visitor already agreed to pay.
pub(super) async fn frozen_bill(
    ctx: &Ctx,
    coupon: Option<&str>,
    discount: i64,
    total: i64,
    paid: bool,
) -> Result<Bill> {
    let quote = match coupon {
        Some(code) => match coupon::frozen(ctx, code, discount).await {
            Ok(quote) => Some(quote),
            Err(err)
                if paid
                    && matches!(
                        err.code.as_str(),
                        "website.coupon.unavailable" | "website.coupon.unknown"
                    ) =>
            {
                None
            }
            Err(err) => return Err(err),
        },
        None => None,
    };
    Ok(Bill {
        discount,
        total,
        quote,
    })
}

/// Goods, delivery and the code, as the amount to pay. A refused code is the
/// error. A code that leaves nothing to pay is refused: an order's total is
/// at least one minor unit.
pub(super) async fn bill_of(
    ctx: &Ctx,
    coupon: Option<&str>,
    goods: i64,
    delivery: i64,
    places: u32,
) -> Result<Bill> {
    let Some(code) = coupon.map(str::trim).filter(|text| !text.is_empty()) else {
        let total = goods
            .checked_add(delivery)
            .ok_or_else(|| AppError::new("website.cart.too_much"))?;
        if total <= 0 {
            return Err(AppError::new("website.cart.no_price"));
        }
        return Ok(Bill {
            discount: 0,
            total,
            quote: None,
        });
    };
    let mut quoted = coupon::quote(ctx, code, goods, places).await?;
    if quoted.amount_kurus > goods {
        quoted.amount_kurus = goods;
    }
    if quoted.amount_kurus <= 0 {
        return Err(AppError::new("website.coupon.nothing").on_field("code"));
    }
    let net = goods
        .checked_sub(quoted.amount_kurus)
        .ok_or_else(|| AppError::new("website.cart.too_much"))?;
    let total = net
        .checked_add(delivery)
        .ok_or_else(|| AppError::new("website.cart.too_much"))?;
    if total <= 0 {
        return Err(AppError::new("website.coupon.covers_the_cart").on_field("code"));
    }
    Ok(Bill {
        discount: quoted.amount_kurus,
        total,
        quote: Some(quoted),
    })
}

/// The discount the page shows. A code that no longer applies leaves the
/// goods undiscounted and says why, so the cart page still opens.
async fn shown_coupon(
    ctx: &Ctx,
    coupon: Option<&str>,
    goods: i64,
    places: u32,
) -> (i64, Option<String>, Option<String>) {
    let Some(code) = coupon.map(str::trim).filter(|text| !text.is_empty()) else {
        return (0, None, None);
    };
    match coupon::quote(ctx, code, goods, places).await {
        Ok(quoted) => {
            let discount = quoted.amount_kurus.min(goods).max(0);
            (discount, Some(quoted.code), None)
        }
        Err(err) => (0, Some(code.to_string()), Some(err.code)),
    }
}
pub(super) async fn fee_of(
    handle: &Handle,
    method: &str,
    lines: &[PricedLine],
    goods_kurus: i64,
) -> Result<i64> {
    let method = delivery::get(handle, method).await?;
    if !method.published || method.archived {
        return Err(AppError::new("website.cart.method").on_field("method"));
    }
    let weight = grams_of_lines(handle, lines).await?;
    delivery::charge(&method.bands, weight, goods_kurus)
}

/// The cart's weight in whole grams. Each line is the product's kilograms
/// times its quantity, rounded once, the way a carrier prices a weight band.
async fn grams_of_lines(handle: &Handle, lines: &[PricedLine]) -> Result<i64> {
    let mut known: HashMap<String, Decimal> = HashMap::new();
    let mut total = 0_i64;
    for line in lines {
        let kilograms = match known.get(&line.product) {
            Some(kilograms) => *kilograms,
            None => {
                let kilograms = product_kilograms(handle, &line.product).await?;
                known.insert(line.product.clone(), kilograms);
                kilograms
            }
        };
        let line_kg = kilograms
            .checked_mul(Decimal::from(line.qty))
            .ok_or_else(|| AppError::new("website.cart.too_much"))?;
        total = total
            .checked_add(delivery::grams_of(line_kg)?)
            .ok_or_else(|| AppError::new("website.cart.too_much"))?;
    }
    Ok(total)
}

/// Kilograms from the products door. The listing's product is what a tax
/// formula already reads as `weight`.
async fn product_kilograms(handle: &Handle, product: &str) -> Result<Decimal> {
    let Some(row) = products::by_id(handle, product).await? else {
        return Err(AppError::not_found("website.not_found"));
    };
    Ok(products::formula_facts(handle, &row.sku).await?.weight)
}

pub(super) fn goods_of(lines: &[PricedLine]) -> Result<i64> {
    let mut goods = 0_i64;
    for line in lines {
        goods = goods
            .checked_add(line.line_kurus)
            .ok_or_else(|| AppError::new("website.cart.too_much"))?;
    }
    Ok(goods)
}

/// The lines at the prices stored with the payment. None when any line has
/// no quote, so an older cart is still priced live.
pub(super) async fn quoted_lines(
    handle: &Handle,
    cart_id: &str,
) -> Result<Option<Vec<PricedLine>>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(listing) AS listing, record::id(listing.product) AS product,
                    listing.product.name AS name, qty,
                    quoted_unit_kurus, quoted_line_kurus,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant
             FROM shop_cart_line WHERE cart = type::record('shop_cart', $cart)",
        )
        .bind(("cart", cart_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<QuotedLine> = response.take(0).map_err(AppError::from)?;
    if rows.is_empty()
        || rows.iter().any(|row| {
            row.quoted_unit_kurus.filter(|price| *price > 0).is_none()
                || row.quoted_line_kurus.filter(|price| *price > 0).is_none()
        })
    {
        return Ok(None);
    }
    let mut labels: HashMap<String, Vec<products::VariantChoice>> = HashMap::new();
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        let mut name = row.name.unwrap_or_default();
        if name.trim().is_empty() {
            return Err(AppError::new("website.blank").on_field("name"));
        }
        let found = products::variant_for(handle, &row.product, row.variant.as_deref())
            .await?
            .ok_or_else(|| AppError::new("website.cart.no_variant").on_field("variant"))?;
        if !labels.contains_key(&row.product) {
            labels.insert(
                row.product.clone(),
                products::variants_of(handle, &row.product).await?,
            );
        }
        let label = labels
            .get(&row.product)
            .and_then(|choices| choices.iter().find(|choice| choice.id == found.id))
            .map(|choice| choice.label.clone())
            .unwrap_or_default();
        if !found.is_default && !label.is_empty() {
            name = format!("{name} · {label}");
        }
        let (Some(unit_kurus), Some(line_kurus)) = (row.quoted_unit_kurus, row.quoted_line_kurus)
        else {
            return Ok(None);
        };
        lines.push(PricedLine {
            listing: row.listing,
            name,
            qty: row.qty,
            unit_kurus,
            line_kurus,
            product: row.product,
            variant: found.id,
            is_default: found.is_default,
        });
    }
    Ok(Some(lines))
}

/// The lines at the prices the listings have now, at the `places` of the
/// workspace's currency.
pub(super) async fn priced(handle: &Handle, cart_id: &str, places: u32) -> Result<Vec<PricedLine>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(listing) AS listing, record::id(listing.product) AS product,
                    listing.product.name AS name, qty,
                    listing.price_kurus AS price_kurus, listing.published AS published,
                    listing.archived AS archived,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant
             FROM shop_cart_line WHERE cart = type::record('shop_cart', $cart)",
        )
        .bind(("cart", cart_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RawLine> = response.take(0).map_err(AppError::from)?;
    let mut labels: HashMap<String, Vec<products::VariantChoice>> = HashMap::new();
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        if !row.published || row.archived {
            return Err(AppError::not_found("website.not_found"));
        }
        let Some(base) = row.price_kurus.filter(|price| *price > 0) else {
            return Err(AppError::new("website.cart.no_price").on_field("price"));
        };
        let mut name = row.name.unwrap_or_default();
        if name.trim().is_empty() {
            return Err(AppError::new("website.blank").on_field("name"));
        }
        let found = resolve_variant(handle, &row.listing, row.variant.as_deref()).await?;
        if !labels.contains_key(&row.product) {
            labels.insert(
                row.product.clone(),
                products::variants_of(handle, &row.product).await?,
            );
        }
        let label = labels
            .get(&row.product)
            .and_then(|choices| choices.iter().find(|choice| choice.id == found.id))
            .map(|choice| choice.label.clone())
            .unwrap_or_default();
        if !found.is_default && !label.is_empty() {
            name = format!("{name} · {label}");
        }
        let unit = surcharge(found.price_extra, places)
            .and_then(|extra| base.checked_add(extra))
            .ok_or_else(|| AppError::new("website.cart.too_much"))?;
        if unit <= 0 {
            return Err(AppError::new("website.cart.no_price").on_field("price"));
        }
        let line_kurus = unit
            .checked_mul(row.qty)
            .ok_or_else(|| AppError::new("website.cart.too_much"))?;
        lines.push(PricedLine {
            listing: row.listing,
            name,
            qty: row.qty,
            unit_kurus: unit,
            line_kurus,
            product: row.product,
            variant: found.id,
            is_default: found.is_default,
        });
    }
    Ok(lines)
}

/// What an order could hold of a named variant, and of the default when a
/// product that varies is sold as itself: the number its page shows. A product
/// with only its default variant checks out exactly as before: the cart has
/// always sold it, stock or none (spec 187). A workspace without stock does not
/// check.
pub(super) async fn enough(ctx: &Ctx, lines: &[PricedLine]) -> Result<()> {
    if !ctx.workspace_has("stock") {
        return Ok(());
    }
    let mut varies: HashMap<String, bool> = HashMap::new();
    let mut counted = Vec::new();
    for line in lines {
        let product_varies = match varies.get(&line.product) {
            Some(flag) => *flag,
            None => {
                let choices = products::variants_of(ctx.handle(), &line.product).await?;
                let flag = choices.iter().any(|choice| !choice.is_default);
                varies.insert(line.product.clone(), flag);
                flag
            }
        };
        if product_varies {
            counted.push(line);
        }
    }
    let products: Vec<String> = counted.iter().map(|line| line.product.clone()).collect();
    let there = crate::shop::for_sale(ctx.handle(), &products, &ctx.today().to_string()).await?;
    for line in counted {
        let free = there.of_size(&line.product, &line.variant, line.is_default);
        if free < Decimal::from(line.qty) {
            return Err(AppError::new("website.cart.short").on_field("qty"));
        }
    }
    Ok(())
}

pub(super) async fn ensure_priced(handle: &Handle, listing: &str) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT price_kurus, published, archived
             FROM ONLY type::record('shop_listing', $id)",
        )
        .bind(("id", listing.to_string()))
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        price_kurus: Option<i64>,
        published: bool,
        archived: bool,
    }
    let row: Option<Row> = response.take(0).map_err(AppError::from)?;
    let Some(row) = row else {
        return Err(AppError::not_found("website.not_found"));
    };
    if !row.published || row.archived {
        return Err(AppError::not_found("website.not_found"));
    }
    if row.price_kurus.filter(|price| *price > 0).is_none() {
        return Err(AppError::new("website.cart.no_price").on_field("price"));
    }
    Ok(())
}
