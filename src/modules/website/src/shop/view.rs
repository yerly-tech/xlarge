//! The catalogue's view and sort: the query choices, the links that keep them
//! and the order of the rows.

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::model::{CategoryNode, ShopFilter, ShopListing, ShownPrice};

use super::categories::category_tree;

/// `view` is `list` or `grid`. `sort` is `name`, `price_asc`, `price_desc`
/// or `newest`. Anything else is the default: a list, by name.
pub fn catalogue_choice(query: &str) -> (&'static str, &'static str) {
    let mut view = "list";
    let mut sort = "name";
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if key == "view" && value == "grid" {
            view = "grid";
        }
        if key == "sort" {
            sort = match value {
                "price_asc" => "price_asc",
                "price_desc" => "price_desc",
                "newest" => "newest",
                "name" => "name",
                _ => sort,
            };
        }
    }
    (view, sort)
}

/// The address of a catalogue page. The default view and the default sort
/// are left off, so a bare `/shop` stays bare.
pub fn catalogue_href(path: &str, attributes: &[String], view: &str, sort: &str) -> String {
    let mut parts: Vec<String> = attributes
        .iter()
        .filter(|value| !value.is_empty())
        .map(|value| format!("a={value}"))
        .collect();
    parts.sort();
    if view == "grid" {
        parts.push("view=grid".to_string());
    }
    if matches!(sort, "price_asc" | "price_desc" | "newest") {
        parts.push(format!("sort={sort}"));
    }
    if parts.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", parts.join("&"))
    }
}

/// Keep the attribute choices on `href` and stamp the view and the sort.
pub fn with_choice(href: &str, view: &str, sort: &str) -> String {
    let (path, query) = href.split_once('?').unwrap_or((href, ""));
    let mut attributes = Vec::new();
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key == "a" && !value.is_empty() {
            attributes.push(value.to_string());
        }
    }
    catalogue_href(path, &attributes, view, sort)
}

/// Filter links that keep the visitor's view and sort.
pub fn stamp_filters(filters: &[ShopFilter], view: &str, sort: &str) -> Vec<ShopFilter> {
    filters
        .iter()
        .map(|axis| ShopFilter {
            name: axis.name.clone(),
            values: axis
                .values
                .iter()
                .map(|value| crate::model::ShopFilterValue {
                    label: value.label.clone(),
                    href: with_choice(&value.href, view, sort),
                    selected: value.selected,
                })
                .collect(),
        })
        .collect()
}

/// The category tree, with the view and the sort on each link when they are
/// not the default. The plain tree's addresses stay `/shop/category/{slug}`.
pub async fn category_links(handle: &Handle, view: &str, sort: &str) -> Result<Vec<CategoryNode>> {
    let mut tree = category_tree(handle).await?;
    stamp_tree(&mut tree, view, sort);
    Ok(tree)
}

fn stamp_tree(nodes: &mut [CategoryNode], view: &str, sort: &str) {
    for node in nodes {
        node.href = with_choice(&node.href, view, sort);
        stamp_tree(&mut node.children, view, sort);
    }
}

/// Sort listings. A missing price sorts last. Newest is the listing id,
/// which is a ULID, so a later id is a later row.
pub fn order_catalogue(
    items: Vec<ShopListing>,
    prices: Vec<Option<ShownPrice>>,
    sort: &str,
) -> (Vec<ShopListing>, Vec<Option<ShownPrice>>) {
    let mut rows: Vec<(ShopListing, Option<ShownPrice>)> = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let price = prices.get(index).cloned().flatten();
            (item, price)
        })
        .collect();
    rows.sort_by(|left, right| match sort {
        "price_asc" => price_order(&left.1, &right.1, false).then_with(|| name_order(left, right)),
        "price_desc" => price_order(&left.1, &right.1, true).then_with(|| name_order(left, right)),
        "newest" => right.0.id.cmp(&left.0.id),
        _ => name_order(left, right),
    });
    let mut items = Vec::new();
    let mut prices_out = Vec::new();
    for (item, price) in rows {
        items.push(item);
        prices_out.push(price);
    }
    (items, prices_out)
}

fn name_order(
    left: &(ShopListing, Option<ShownPrice>),
    right: &(ShopListing, Option<ShownPrice>),
) -> std::cmp::Ordering {
    left.0
        .name
        .cmp(&right.0.name)
        .then_with(|| left.0.slug.cmp(&right.0.slug))
}

fn price_order(
    left: &Option<ShownPrice>,
    right: &Option<ShownPrice>,
    desc: bool,
) -> std::cmp::Ordering {
    match (left, right) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(left), Some(right)) => {
            if desc {
                right.kurus.cmp(&left.kurus)
            } else {
                left.kurus.cmp(&right.kurus)
            }
        }
    }
}
