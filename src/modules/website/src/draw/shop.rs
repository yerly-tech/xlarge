//! The shop as a visitor browses it: the product list, a category, the
//! catalogue with its arrangement, and the small marks a listing carries.

use maud::{Markup, html};

use super::shared::{base_line, frame, image_src, word};
use crate::tender::Tender;

/// The product list. A draft is not in `items`. `prices` lines up with
/// `items`: the listing price, or a variant's lowest price. `filters` are
/// attribute values the visitor can keep or drop. `tree` is the category
/// tree. An empty slice draws none of that part.
pub fn shop_list(
    theme: &str,
    language: &str,
    items: &[crate::model::ShopListing],
    filters: &[crate::model::ShopFilter],
    prices: &[Option<crate::model::ShownPrice>],
    tree: &[crate::model::CategoryNode],
) -> String {
    let title = word(language, "website.shop.title");
    let empty = word(language, "website.shop.empty");
    let tender = Tender::lira();
    let sku_label = word(language, "website.shop.sku");
    frame(
        theme,
        language,
        &title,
        None,
        None,
        html! {
            h1 { (title) }
            (category_tree(language, tree))
            @if !filters.is_empty() {
                nav {
                    @for axis in filters {
                        section {
                            h2 { (axis.name) }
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
                    }
                }
            }
            @if items.is_empty() {
                p { (empty) }
            } @else {
                ul {
                    @for (index, item) in items.iter().enumerate() {
                        li {
                            a href=(format!("/shop/{}", item.slug)) { (item.name) }
                            (price_line(language, prices.get(index).and_then(|price| price.as_ref()), &tender))
                            (ribbon_line(language, item.ribbon.as_deref()))
                            p { (sku_label) " " (item.sku) }
                            @if let Some(category) = &item.category_name {
                                p { (category) }
                            }
                            @if let Some(text) = &item.description {
                                p { (text) }
                            }
                            @if let Some(src) = item.images.iter().find_map(|src| image_src(src)) {
                                img src=(src) alt=(item.name);
                            }
                        }
                    }
                }
            }
        },
    )
}

/// One category: the crumbs, the name, and the products under it.
pub fn category_page(
    theme: &str,
    language: &str,
    name: &str,
    crumbs: &[crate::model::Crumb],
    items: &[crate::model::ShopListing],
    prices: &[Option<crate::model::ShownPrice>],
) -> String {
    let empty = word(language, "website.shop.empty");
    let tender = Tender::lira();
    frame(
        theme,
        language,
        name,
        None,
        None,
        html! {
            (breadcrumbs(language, crumbs))
            h1 { (name) }
            @if items.is_empty() {
                p { (empty) }
            } @else {
                ul {
                    @for (index, item) in items.iter().enumerate() {
                        li {
                            a href=(format!("/shop/{}", item.slug)) { (item.name) }
                            (price_line(language, prices.get(index).and_then(|price| price.as_ref()), &tender))
                            (ribbon_line(language, item.ribbon.as_deref()))
                        }
                    }
                }
            }
        },
    )
}

/// The catalogue as a grid or a list. `path` is `/shop` or a category address.
/// The default view and sort are omitted from the links.
pub struct CataloguePage<'a> {
    pub title: &'a str,
    pub crumbs: &'a [crate::model::Crumb],
    pub items: &'a [crate::model::ShopListing],
    pub filters: &'a [crate::model::ShopFilter],
    pub prices: &'a [Option<crate::model::ShownPrice>],
    pub bases: &'a [Option<crate::model::BaseUnit>],
    pub tree: &'a [crate::model::CategoryNode],
    pub view: &'a str,
    pub sort: &'a str,
    pub path: &'a str,
    pub attributes: &'a [String],
    /// The currency the prices are in.
    pub tender: &'a Tender,
    /// The shop index shows the code, the description and a picture.
    pub detail: bool,
}

pub fn catalogue_page(theme: &str, language: &str, page: &CataloguePage<'_>) -> String {
    let empty = word(language, "website.shop.empty");
    let sku_label = word(language, "website.shop.sku");
    let catalogue = word(language, "website.shop.catalogue");
    let class = if page.view == "grid" {
        "cards grid"
    } else {
        "cards list"
    };
    frame(
        theme,
        language,
        page.title,
        None,
        None,
        html! {
            @if !page.crumbs.is_empty() {
                (breadcrumbs(language, page.crumbs))
            }
            h1 { (page.title) }
            (arrange_nav(language, page))
            (category_tree(language, page.tree))
            @if !page.filters.is_empty() {
                nav {
                    @for axis in page.filters {
                        section {
                            h2 { (axis.name) }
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
                    }
                }
            }
            @if page.items.is_empty() {
                p { (empty) }
            } @else {
                ul class=(class) aria-label=(catalogue) {
                    @for (index, item) in page.items.iter().enumerate() {
                        li {
                            a href=(format!("/shop/{}", item.slug)) { (item.name) }
                            (price_line(language, page.prices.get(index).and_then(|price| price.as_ref()), page.tender))
                            (base_line(language, page.bases.get(index).and_then(|unit| unit.as_ref()), page.tender))
                            (ribbon_line(language, item.ribbon.as_deref()))
                            @if page.detail {
                                p { (sku_label) " " (item.sku) }
                                @if let Some(category) = &item.category_name {
                                    p { (category) }
                                }
                                @if let Some(text) = &item.description {
                                    p { (text) }
                                }
                                @if let Some(src) = item.images.iter().find_map(|src| image_src(src)) {
                                    img src=(src) alt=(item.name);
                                }
                            }
                        }
                    }
                }
            }
        },
    )
}

fn arrange_nav(language: &str, page: &CataloguePage<'_>) -> Markup {
    let views = [
        ("list", "website.shop.view.list"),
        ("grid", "website.shop.view.grid"),
    ];
    let sorts = [
        ("name", "website.shop.sort.name"),
        ("price_asc", "website.shop.sort.price_asc"),
        ("price_desc", "website.shop.sort.price_desc"),
        ("newest", "website.shop.sort.newest"),
    ];
    html! {
        nav class="arrange" {
            @for (view, code) in views {
                a href=(crate::shop::catalogue_href(page.path, page.attributes, view, page.sort)) aria-current=[(page.view == view).then_some("true")] {
                    (word(language, code))
                }
            }
            @for (sort, code) in sorts {
                a href=(crate::shop::catalogue_href(page.path, page.attributes, page.view, sort)) aria-current=[(page.sort == sort).then_some("true")] {
                    (word(language, code))
                }
            }
        }
    }
}

fn category_tree(language: &str, nodes: &[crate::model::CategoryNode]) -> Markup {
    let title = word(language, "website.shop.categories");
    html! {
        @if !nodes.is_empty() {
            nav {
                h2 { (title) }
                (category_branch(nodes))
            }
        }
    }
}

fn category_branch(nodes: &[crate::model::CategoryNode]) -> Markup {
    html! {
        ul {
            @for node in nodes {
                li {
                    a href=(node.href) { (node.name) }
                    @if !node.children.is_empty() {
                        (category_branch(&node.children))
                    }
                }
            }
        }
    }
}

pub(super) fn breadcrumbs(language: &str, crumbs: &[crate::model::Crumb]) -> Markup {
    let shop = word(language, "website.shop.title");
    html! {
        nav {
            a href="/shop" { (shop) }
            @for crumb in crumbs {
                " / "
                @if let Some(href) = &crumb.href {
                    a href=(href) { (crumb.name) }
                } @else {
                    (crumb.name)
                }
            }
        }
    }
}

fn price_line(language: &str, price: Option<&crate::model::ShownPrice>, tender: &Tender) -> Markup {
    html! {
        @if let Some(price) = price {
            p {
                @if price.from {
                    (word(language, "website.shop.from_price")) " "
                }
                @if let Some(compare) = price.compare.filter(|compare| *compare > price.kurus) {
                    s { (tender.text(compare)) }
                    " "
                }
                (tender.text(price.kurus))
            }
        }
    }
}

pub(super) fn ribbon_line(language: &str, mark: Option<&str>) -> Markup {
    html! {
        @if let Some(mark) = mark {
            p { (ribbon_label(language, mark)) }
        }
    }
}

fn ribbon_label(language: &str, mark: &str) -> String {
    match mark {
        "new" => word(language, "website.shop.ribbon.new"),
        "sale" => word(language, "website.shop.ribbon.sale"),
        "sold_out" => word(language, "website.shop.ribbon.sold_out"),
        other => other.to_string(),
    }
}
