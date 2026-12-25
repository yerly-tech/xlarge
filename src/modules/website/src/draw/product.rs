//! One product as a visitor reads it: the page, its cartridge and compare
//! controls, the pickup points, the wish button, and the delivery bands.

use maud::{Markup, html};

use super::shared::{base_line, frame, image_src, word};
use super::shop::{breadcrumbs, ribbon_line};
use crate::tender::Tender;

/// The portal customer's control on one product. Absent for everybody else.
pub struct WishMark {
    pub session: String,
    pub saved: bool,
}

/// One product. The title is the SEO title when the listing has one.
/// `rules` are the published delivery methods. An empty list draws none.
/// Fees are whole kuruş, written as lira.
/// `collect` is the pickup points a visitor may choose for an order. None
/// draws no form and takes no payment.
/// `wish` is the signed-in portal customer's button. A stranger gets none.
/// `showroom` is the product's own words, pictures and neighbours. None, or
/// an empty gallery, draws nothing of that part.
#[allow(clippy::too_many_arguments)]
pub fn shop_one(
    theme: &str,
    language: &str,
    item: &crate::model::ShopListing,
    rules: &[crate::model::DeliveryMethod],
    collect: Option<&crate::model::CollectOffer>,
    wish: Option<&WishMark>,
    offer: Option<&crate::model::VariantOffer>,
    showroom: Option<&crate::model::ShopShowroom>,
) -> String {
    product_page(
        theme,
        language,
        item,
        rules,
        collect,
        wish,
        offer,
        showroom,
        &[],
        &[],
        None,
        &Tender::lira(),
    )
}

/// One product. `crumbs` replace the lone link back to the shop. The listing
/// price stays off this page: a variant's price is the picker's. Fees are in
/// `tender`.
#[allow(clippy::too_many_arguments)]
pub fn product_page(
    theme: &str,
    language: &str,
    item: &crate::model::ShopListing,
    rules: &[crate::model::DeliveryMethod],
    collect: Option<&crate::model::CollectOffer>,
    wish: Option<&WishMark>,
    offer: Option<&crate::model::VariantOffer>,
    showroom: Option<&crate::model::ShopShowroom>,
    crumbs: &[crate::model::Crumb],
    recent: &[crate::model::ShopRelated],
    base: Option<&crate::model::BaseUnit>,
    tender: &Tender,
) -> String {
    let title = item.seo_title.as_deref().unwrap_or(item.name.as_str());
    let description = item
        .seo_description
        .as_deref()
        .or(item.description.as_deref());
    let sku_label = word(language, "website.shop.sku");
    let back = word(language, "website.shop.title");
    let delivery = word(language, "website.delivery.title");
    frame(
        theme,
        language,
        title,
        description,
        item.canonical.as_deref(),
        html! {
            @if crumbs.is_empty() {
                p { a href="/shop" { (back) } }
            } @else {
                (breadcrumbs(language, crumbs))
            }
            h1 { (item.name) }
            (ribbon_line(language, item.ribbon.as_deref()))
            (base_line(language, base, tender))
            p { (sku_label) " " (item.sku) }
            @if let Some(category) = &item.category_name {
                p { (category) }
            }
            @if let Some(text) = &item.description {
                p { (text) }
            }
            @for src in item.images.iter().filter_map(|src| image_src(src)) {
                img src=(src) alt=(item.name);
            }
            @if let Some(show) = showroom {
                @if let Some(text) = &show.description {
                    p { (text) }
                }
                @for src in show.images.iter().filter_map(|src| image_src(src)) {
                    img src=(src) alt=(item.name);
                }
                (related_list(word(language, "website.shop.alternatives"), &show.alternatives))
                (related_list(word(language, "website.shop.accessories"), &show.accessories))
            }
            @if let Some(offer) = offer {
                (variant_picker(language, &item.id, offer))
            } @else {
                (add_form(language, &item.id))
            }
            (compare_control(language, &item.id, offer))
            @if !rules.is_empty() {
                h2 { (delivery) }
                @for method in rules {
                    h3 { (method.name) }
                    @if let Some(region) = &method.region {
                        p { (region) }
                    }
                    ul {
                        @for band in &method.bands {
                            li { (band_line(language, band, tender)) }
                        }
                    }
                }
            }
            @if let Some(offer) = collect {
                @if !offer.points.is_empty() {
                    (collect_form(language, &item.slug, offer))
                }
            }
            @if let Some(mark) = wish {
                (wish_button(language, &item.slug, mark))
            }
            (recent_list(language, recent))
        },
    )
}

fn recent_list(language: &str, rows: &[crate::model::ShopRelated]) -> Markup {
    let title = word(language, "website.shop.recent");
    html! {
        @if !rows.is_empty() {
            h2 { (title) }
            ul aria-label=(title) {
                @for row in rows {
                    li {
                        @if let Some(href) = &row.href {
                            a href=(href) { (row.name) }
                        } @else {
                            (row.name)
                        }
                    }
                }
            }
        }
    }
}

/// Alternatives or accessories. An empty list draws nothing.
fn related_list(title: String, rows: &[crate::model::ShopRelated]) -> maud::Markup {
    html! {
        @if !rows.is_empty() {
            h2 { (title) }
            ul {
                @for row in rows {
                    li {
                        @if let Some(href) = &row.href {
                            a href=(href) { (row.name) }
                        } @else {
                            (row.name)
                        }
                    }
                }
            }
        }
    }
}

/// Attribute by attribute. Each value is a link that reloads this page, so
/// the price and the stock follow the choice without a script (spec 187).
fn variant_picker(
    language: &str,
    listing: &str,
    offer: &crate::model::VariantOffer,
) -> maud::Markup {
    let price = word(language, "website.shop.price");
    let on_hand = word(language, "website.shop.on_hand");
    let unavailable = word(language, "website.shop.unavailable");
    html! {
        @for axis in &offer.axes {
            p { (axis.name) }
            ul {
                @for value in &axis.values {
                    li {
                        a href=(value.href) aria-current=[value.selected.then_some("true")] {
                            (value.label)
                        }
                    }
                }
            }
        }
        @if let Some(text) = &offer.price {
            p { (price) " " (text) }
        }
        @if let Some(qty) = &offer.on_hand {
            p { (on_hand) " " (qty) }
        }
        @if let Some(variant) = &offer.variant {
            (add_variant_form(language, listing, variant))
        } @else {
            p { (unavailable) }
        }
    }
}

/// Add this variant. The hidden field is the combination the page is showing.
fn add_variant_form(language: &str, listing: &str, variant: &str) -> maud::Markup {
    let qty = word(language, "website.shop.qty");
    let add = word(language, "website.shop.add");
    html! {
        form method="post" action="/shop/cart" {
            input type="hidden" name="listing" value=(listing);
            input type="hidden" name="variant" value=(variant);
            label { (qty) " " input type="text" name="qty" value="1"; }
            button type="submit" { (add) }
        }
    }
}

/// Compare this variant, and a way to the page that shows the list.
/// A combination that is not for sale has the link and no button.
fn compare_control(
    language: &str,
    listing: &str,
    offer: Option<&crate::model::VariantOffer>,
) -> maud::Markup {
    let open = word(language, "website.compare.open");
    let add = word(language, "website.compare.add");
    let variant = offer.and_then(|offer| offer.variant.as_deref());
    let can_add = offer.is_none() || variant.is_some();
    html! {
        p { a href="/shop/compare" { (open) } }
        @if can_add {
            form method="post" action="/shop/compare" {
                input type="hidden" name="listing" value=(listing);
                @if let Some(variant) = variant {
                    input type="hidden" name="variant" value=(variant);
                }
                button type="submit" { (add) }
            }
        }
    }
}

/// Add this listing to the cart. Quantity only: paying happens on the cart.
fn add_form(language: &str, listing: &str) -> maud::Markup {
    let qty = word(language, "website.shop.qty");
    let add = word(language, "website.shop.add");
    html! {
        form method="post" action="/shop/cart" {
            input type="hidden" name="listing" value=(listing);
            label { (qty) " " input type="text" name="qty" value="1"; }
            button type="submit" { (add) }
        }
    }
}

/// The pickup points on a product, and the order the choice is shown on.
fn collect_form(language: &str, slug: &str, offer: &crate::model::CollectOffer) -> maud::Markup {
    let title = word(language, "website.collect.title");
    let order_label = word(language, "website.collect.order");
    let choose = word(language, "website.collect.choose");
    let chosen = word(language, "website.collect.chosen");
    let action = format!("/shop/{slug}/collect");
    html! {
        h2 { (title) }
        @if let Some(id) = offer.chosen {
            @if let Some(point) = offer.points.iter().find(|point| point.id == id) {
                p { (chosen) " " (point.name) ", " (point.city) }
            }
        }
        form method="post" action=(action) {
            label {
                (order_label)
                input type="text" name="order" value=(offer.order) required;
            }
            ul {
                @for point in offer.points {
                    li {
                        (point.method_name) ": " (point.name) ", " (point.city) " " (point.address)
                        button type="submit" name="point" value=(point.id) { (choose) }
                    }
                }
            }
        }
    }
}

fn wish_button(language: &str, slug: &str, mark: &WishMark) -> maud::Markup {
    let save = word(language, "website.wish.save");
    let away = word(language, "website.wish.away");
    html! {
        form method="post" action="/shop/wishes" {
            input type="hidden" name="session" value=(mark.session);
            input type="hidden" name="slug" value=(slug);
            @if mark.saved {
                button type="submit" name="intent" value="away" { (away) }
            } @else {
                button type="submit" name="intent" value="keep" { (save) }
            }
        }
    }
}

/// The portal customer's own list. Each row can leave the list.
pub fn wish_list(
    theme: &str,
    language: &str,
    items: &[crate::model::SavedWish],
    session: &str,
) -> String {
    let title = word(language, "website.wish.title");
    let empty = word(language, "website.wish.empty");
    frame(
        theme,
        language,
        &title,
        None,
        None,
        html! {
            h1 { (title) }
            @if items.is_empty() {
                p { (empty) }
            } @else {
                ul {
                    @for item in items {
                        li {
                            a href=(format!("/shop/{}", item.slug)) { (item.name) }
                            @if !item.notify {
                                form method="post" action="/shop/wishes" {
                                    input type="hidden" name="session" value=(session);
                                    input type="hidden" name="slug" value=(item.slug);
                                    button type="submit" name="intent" value="tell" {
                                        (word(language, "website.wish.tell"))
                                    }
                                }
                            }
                            (wish_button(
                                language,
                                &item.slug,
                                &WishMark { session: session.to_string(), saved: true },
                            ))
                        }
                    }
                }
            }
        },
    )
}

fn band_line(language: &str, band: &crate::model::DeliveryBand, tender: &Tender) -> String {
    let fee = tender.text(band.fee_kurus);
    match band.kind.as_str() {
        "weight" => format!(
            "{} {} {}: {fee}",
            word(language, "website.delivery.starts"),
            band.from_value,
            word(language, "website.delivery.grams")
        ),
        "amount" => format!(
            "{} {}: {fee}",
            word(language, "website.delivery.starts"),
            tender.text(band.from_value)
        ),
        _ => format!("{} {fee}", word(language, "website.delivery.flat")),
    }
}
