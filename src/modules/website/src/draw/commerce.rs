//! The commerce flow around the cart: comparing variants, the cart page and
//! its named steps, the optional offer, and the merchant terms.

use maud::{DOCTYPE, PreEscaped, html};

use super::shared::{BASE, COMPARE, FACE, frame, theme_name, theme_vars, word};
use crate::tender::Tender;

/// The comparison page. Each column is one variant. On a narrow screen the
/// table stacks (spec 187, B20).
pub fn compare(
    theme: &str,
    language: &str,
    page: &crate::model::ComparePage,
    notice: Option<&str>,
    tender: &Tender,
) -> String {
    let theme = theme_name(theme);
    let css = format!("{}{}{}{}", FACE, theme_vars(theme), BASE, COMPARE);
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    let title = word(language, "website.compare.title");
    let empty = word(language, "website.compare.empty");
    let remove = word(language, "website.compare.remove");
    let price = word(language, "website.shop.price");
    let on_hand = word(language, "website.shop.on_hand");
    let back = word(language, "website.shop.title");
    let counted = page.columns.iter().any(|column| column.on_hand.is_some());
    html! {
        (DOCTYPE)
        html lang=(language) data-theme=(theme) {
            head {
                meta charset="utf-8";
                title { (title) }
                style { (PreEscaped(css)) }
            }
            body {
                main {
                    p { a href="/shop" { (back) } }
                    h1 { (title) }
                    @if let Some(code) = notice {
                        p { (word(language, code)) }
                    }
                    @if page.columns.is_empty() {
                        p { (empty) }
                    } @else {
                        table class="compare" {
                            thead {
                                tr {
                                    th { "" }
                                    @for column in &page.columns {
                                        th {
                                            a href=(column.href) { (column.name) }
                                            form method="post" action="/shop/compare" {
                                                input type="hidden" name="listing" value=(column.listing);
                                                input type="hidden" name="variant" value=(column.variant);
                                                button type="submit" name="intent" value="remove" { (remove) }
                                            }
                                        }
                                    }
                                }
                            }
                            tbody {
                                tr {
                                    th { (price) }
                                    @for column in &page.columns {
                                        td {
                                            span class="compare-label" { (price) }
                                            @if let Some(kurus) = column.price {
                                                (tender.text(kurus))
                                            }
                                        }
                                    }
                                }
                                @if counted {
                                    tr {
                                        th { (on_hand) }
                                        @for column in &page.columns {
                                            td {
                                                span class="compare-label" { (on_hand) }
                                                @if let Some(qty) = &column.on_hand {
                                                    (qty)
                                                }
                                            }
                                        }
                                    }
                                }
                                @for (index, row) in page.rows.iter().enumerate() {
                                    tr {
                                        th { (row) }
                                        @for column in &page.columns {
                                            td {
                                                span class="compare-label" { (row) }
                                                @if let Some(value) = column.cells.get(index).and_then(Option::as_deref) {
                                                    (value)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    .into_string()
}

/// One line on the checkout page.
pub struct CheckoutLine {
    pub name: String,
    pub qty: i64,
    pub line_kurus: i64,
}

/// The checkout page. The two legal names are links. No contract text is drawn.
pub struct CheckoutPage {
    pub lines: Vec<CheckoutLine>,
    pub goods_kurus: i64,
    pub delivery_kurus: Option<i64>,
    pub discount_kurus: i64,
    pub total_kurus: i64,
    pub tender: Tender,
    pub coupon: Option<String>,
    pub coupon_notice: Option<String>,
    pub can_redeem: bool,
    pub can_pay: bool,
    pub distance_href: Option<String>,
    pub preliminary_href: Option<String>,
    /// Set when the merchant has written terms. The checkbox links here.
    pub terms_href: Option<String>,
    pub methods: Vec<(String, String)>,
    pub notice: Option<String>,
    pub page_url: Option<String>,
    /// Set once the order is written. The cart still shows its lines.
    pub order: Option<String>,
    /// `address`, `delivery`, `payment` or `review`. None is the one-page cart.
    pub step: Option<String>,
    /// Extra lines the address step asks for: `phone`, `company`, `note`.
    pub extras: Vec<String>,
}

fn coupon_notice(page: &CheckoutPage, language: &str) -> maud::Markup {
    html! {
        @if let Some(note) = &page.coupon_notice {
            @if page.notice.as_ref() != Some(note) {
                p { (word(language, note)) }
            }
            @if page.coupon.is_some() {
                form method="post" action="/shop/cart" {
                    input type="hidden" name="coupon" value="";
                    button type="submit" { (word(language, "website.editor.remove")) " " (page.coupon.as_deref().unwrap_or_default()) }
                }
            }
        }
    }
}

/// The cart page. Checkboxes post back to `/shop/cart`.
/// A named step is one page of checkout and posts to that step.
pub fn checkout(theme: &str, language: &str, page: &CheckoutPage) -> String {
    if page.can_pay && page.step.is_some() {
        return checkout_step(theme, language, page);
    }
    let theme = theme_name(theme);
    let css = format!("{}{}{}", FACE, theme_vars(theme), BASE);
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    let title = word(language, "website.cart.title");
    html! {
        (DOCTYPE)
        html lang=(language) data-theme=(theme) {
            head {
                meta charset="utf-8";
                title { (title) }
                style { (PreEscaped(css)) }
            }
            body {
                main {
                    h1 { (title) }
                    @if let Some(id) = &page.order {
                        p { (word(language, "website.cart.placed").replace("{id}", id)) }
                    }
                    @if let Some(notice) = &page.notice {
                        p { (word(language, notice)) }
                    }
                    (coupon_notice(page, language))
                    form method="post" action="/shop/cart" {
                        p {
                            input type="text" name="listing";
                            input type="text" name="qty";
                        }
                        h2 { (word(language, "website.cart.summary")) }
                        @for line in &page.lines {
                            p { (line.name) " " (line.qty) " " (page.tender.text(line.line_kurus)) }
                        }
                        p { (word(language, "website.cart.goods")) " " (page.tender.text(page.goods_kurus)) }
                        @if page.discount_kurus > 0 {
                            p { (word(language, "website.cart.discount")) " " (page.tender.text(page.discount_kurus)) }
                        }
                        @if let Some(delivery) = page.delivery_kurus {
                            p { (word(language, "website.cart.delivery")) " " (page.tender.text(delivery)) }
                        }
                        p { (word(language, "website.cart.total")) " " (page.tender.text(page.total_kurus)) }
                        @if page.can_redeem {
                            p {
                                label {
                                    (word(language, "website.cart.coupon"))
                                    " "
                                    input type="text" name="coupon" value=(page.coupon.as_deref().unwrap_or(""));
                                }
                            }
                        }
                        p {
                            label { (word(language, "website.cart.address_name")) input type="text" name="address_name"; }
                        }
                        p { input type="text" name="address_line"; }
                        p {
                            label { (word(language, "website.cart.city")) input type="text" name="city"; }
                        }
                        p {
                            label { (word(language, "website.cart.country")) input type="text" name="country"; }
                        }
                        p {
                            label { (word(language, "website.cart.zip")) input type="text" name="zip"; }
                        }
                        p {
                            label {
                                (word(language, "website.cart.method_label"))
                                select name="method" {
                                    @for (id, name) in &page.methods {
                                        option value=(id) { (name) }
                                    }
                                }
                            }
                        }
                        @if let Some(href) = &page.distance_href {
                            p {
                                label {
                                    input type="checkbox" name="distance" value="yes";
                                    " "
                                    a href=(href) { (word(language, "website.cart.distance")) }
                                }
                            }
                        }
                        @if let Some(href) = &page.preliminary_href {
                            p {
                                label {
                                    input type="checkbox" name="preliminary" value="yes";
                                    " "
                                    a href=(href) { (word(language, "website.cart.preliminary")) }
                                }
                            }
                        }
                        @if let Some(href) = &page.terms_href {
                            p {
                                label {
                                    input type="checkbox" name="terms" value="yes";
                                    " "
                                    a href=(href) { (word(language, "website.cart.terms_box")) }
                                }
                            }
                        }
                        p {
                            label {
                                (word(language, "website.cart.email_label"))
                                input type="email" name="email";
                            }
                        }
                        p {
                            label {
                                input type="checkbox" name="marketing" value="yes";
                                " "
                                (word(language, "website.cart.marketing"))
                            }
                        }
                        @if page.can_pay {
                            p {
                                select name="provider" {
                                    option value="demo" { "Demo" }
                                    option value="transfer" { "Transfer" }
                                }
                            }
                            p { button type="submit" { (word(language, "website.cart.pay")) } }
                        }
                    }
                    @if let Some(url) = &page.page_url {
                        p { a href=(url) { (word(language, "website.cart.pay")) } }
                    }
                }
            }
        }
    }
    .into_string()
}

/// One checkout step. Address, delivery, payment and review are each a page.
fn checkout_step(theme: &str, language: &str, page: &CheckoutPage) -> String {
    let theme = theme_name(theme);
    let css = format!("{}{}{}", FACE, theme_vars(theme), BASE);
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    let step = page.step.as_deref().unwrap_or("address");
    let title = word(language, &format!("website.checkout.{step}"));
    let next = word(language, "website.checkout.continue");
    html! {
        (DOCTYPE)
        html lang=(language) data-theme=(theme) {
            head {
                meta charset="utf-8";
                title { (title) }
                style { (PreEscaped(css)) }
            }
            body {
                main {
                    h1 { (title) }
                    @if let Some(notice) = &page.notice {
                        p { (word(language, notice)) }
                    }
                    (coupon_notice(page, language))
                    form method="post" action=(format!("/shop/checkout/{step}")) {
                        input type="hidden" name="step" value=(step);
                        @match step {
                            "delivery" => {
                                p {
                                    label {
                                        (word(language, "website.cart.method_label"))
                                        select name="method" {
                                            @for (id, name) in &page.methods {
                                                option value=(id) { (name) }
                                            }
                                        }
                                    }
                                }
                                p { button type="submit" { (next) } }
                            }
                            "payment" => {
                                p {
                                    select name="provider" {
                                        option value="demo" { "Demo" }
                                        option value="transfer" { "Transfer" }
                                    }
                                }
                                p { button type="submit" { (next) } }
                            }
                            "review" => {
                                h2 { (word(language, "website.cart.summary")) }
                                @for line in &page.lines {
                                    p { (line.name) " " (line.qty) " " (page.tender.text(line.line_kurus)) }
                                }
                                p { (word(language, "website.cart.total")) " " (page.tender.text(page.total_kurus)) }
                                p {
                                    label {
                                        (word(language, "website.cart.email_label"))
                                        input type="email" name="email";
                                    }
                                }
                                @if let Some(href) = &page.distance_href {
                                    p {
                                        label {
                                            input type="checkbox" name="distance" value="yes";
                                            " "
                                            a href=(href) { (word(language, "website.cart.distance")) }
                                        }
                                    }
                                }
                                @if let Some(href) = &page.preliminary_href {
                                    p {
                                        label {
                                            input type="checkbox" name="preliminary" value="yes";
                                            " "
                                            a href=(href) { (word(language, "website.cart.preliminary")) }
                                        }
                                    }
                                }
                                @if let Some(href) = &page.terms_href {
                                    p {
                                        label {
                                            input type="checkbox" name="terms" value="yes";
                                            " "
                                            a href=(href) { (word(language, "website.cart.terms_box")) }
                                        }
                                    }
                                }
                                input type="hidden" name="provider" value="transfer";
                                p { button type="submit" { (word(language, "website.cart.pay")) } }
                            }
                            _ => {
                                p {
                                    label { (word(language, "website.cart.address_name")) input type="text" name="address_name"; }
                                }
                                p { input type="text" name="address_line"; }
                                p {
                                    label { (word(language, "website.cart.city")) input type="text" name="city"; }
                                }
                                p {
                                    label { (word(language, "website.cart.country")) input type="text" name="country"; }
                                }
                                p {
                                    label { (word(language, "website.cart.zip")) input type="text" name="zip"; }
                                }
                                @if page.extras.iter().any(|key| key == "phone") {
                                    p {
                                        label { (word(language, "website.extra.phone")) input type="text" name="extra_phone"; }
                                    }
                                }
                                @if page.extras.iter().any(|key| key == "company") {
                                    p {
                                        label { (word(language, "website.extra.company")) input type="text" name="extra_company"; }
                                    }
                                }
                                @if page.extras.iter().any(|key| key == "note") {
                                    p {
                                        label { (word(language, "website.extra.note")) input type="text" name="extra_note"; }
                                    }
                                }
                                p { button type="submit" { (next) } }
                            }
                        }
                    }
                }
            }
        }
    }
    .into_string()
}

/// Accessories offered in one step after a product is added. Accept posts
/// the ticked boxes. Decline posts none of them.
pub fn optional_offer(theme: &str, language: &str, picks: &[crate::model::OptionalPick]) -> String {
    let title = word(language, "website.shop.optional.title");
    let accept = word(language, "website.shop.optional.accept");
    let decline = word(language, "website.shop.optional.decline");
    frame(
        theme,
        language,
        &title,
        None,
        None,
        html! {
            h1 { (title) }
            form method="post" action="/shop/cart" {
                ul {
                    @for pick in picks {
                        li {
                            label {
                                input type="checkbox" name=(format!("pick_{}", pick.listing)) value="yes";
                                " "
                                (pick.name)
                            }
                        }
                    }
                }
                p {
                    button type="submit" name="intent" value="accept" { (accept) }
                    " "
                    button type="submit" name="intent" value="decline" { (decline) }
                }
            }
        },
    )
}

/// The merchant's terms, exactly as they were saved. None is an empty state,
/// not a contract.
pub fn terms_page(theme: &str, language: &str, text: Option<&str>) -> String {
    let title = word(language, "website.shop.terms.title");
    frame(
        theme,
        language,
        &title,
        None,
        None,
        html! {
            h1 { (title) }
            @if let Some(text) = text {
                p { (text) }
            } @else {
                p { (word(language, "website.shop.terms.empty")) }
            }
        },
    )
}
