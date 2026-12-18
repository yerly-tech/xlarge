//! The public shop: its catalogue and search, a product's showroom and
//! variants, the prices shown, base units and optional picks.

use rust_decimal::Decimal;
use xlarge_module_products::published::{self as products, ShopAxis, ShopVariant};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::base;
use crate::draw;
use crate::model::{
    BaseUnit, OptionalPick, ShopListing, ShownPrice, VariantAxis, VariantLink, VariantOffer,
};

use super::LIST_FIELDS;
use super::manage::listing;

/// Published listings, narrowed by attribute values, and the filters the list
/// can offer (spec 191).
///
/// An empty `values` is the whole catalogue. A product stays when one live
/// variant carries every named value. A product with only its default variant
/// stays until a value is named, and it adds no filter of its own. A value
/// that is not an id is ignored. The filters are built from the whole
/// catalogue, so a chosen value can be taken off again.
pub async fn search(
    handle: &Handle,
    values: &[String],
) -> Result<(Vec<ShopListing>, Vec<crate::model::ShopFilter>)> {
    let listed = catalogue(handle).await?;
    let ids: Vec<String> = listed.iter().map(|item| item.product.clone()).collect();
    let chosen = tidy_filter(values);
    let axes = products::filter_axes(handle, &ids).await?;
    let shown = if chosen.is_empty() {
        listed
    } else {
        let keep = products::carrying(handle, &ids, &chosen).await?;
        listed
            .into_iter()
            .filter(|item| keep.iter().any(|id| id == &item.product))
            .collect()
    };
    let filters = axes
        .into_iter()
        .map(|axis| crate::model::ShopFilter {
            name: axis.name,
            values: axis
                .values
                .into_iter()
                .map(|value| {
                    let selected = chosen.iter().any(|id| id == &value.id);
                    crate::model::ShopFilterValue {
                        href: filter_href(&chosen, &value.id, selected),
                        label: value.label,
                        selected,
                    }
                })
                .collect(),
        })
        .filter(|axis| !axis.values.is_empty())
        .collect();
    Ok((shown, filters))
}

fn tidy_filter(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty()
            || !value
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || letter == '_' || letter == '-')
        {
            continue;
        }
        if !out.iter().any(|have| have == value) {
            out.push(value.to_string());
        }
    }
    out
}

fn filter_href(chosen: &[String], id: &str, selected: bool) -> String {
    let mut next: Vec<&str> = chosen
        .iter()
        .map(String::as_str)
        .filter(|have| *have != id)
        .collect();
    if !selected {
        next.push(id);
    }
    next.sort_unstable();
    if next.is_empty() {
        return "/shop".to_string();
    }
    let query = next
        .iter()
        .map(|one| format!("a={one}"))
        .collect::<Vec<_>>()
        .join("&");
    format!("/shop?{query}")
}

/// Published listings, in address order. A draft and an archived row are absent.
pub async fn catalogue(handle: &Handle) -> Result<Vec<ShopListing>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LIST_FIELDS} FROM shop_listing
             WHERE published = true AND archived = false
             ORDER BY slug"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One published listing by its address. A draft is absent.
pub async fn offering(handle: &Handle, slug: &str) -> Result<Option<ShopListing>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LIST_FIELDS} FROM shop_listing
             WHERE slug_key = fn::fold_key($slug) AND published = true AND archived = false
             LIMIT 1"
        ))
        .bind(("slug", slug.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ShopListing> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The product's website description, gallery and neighbours, for its page.
///
/// A neighbour links to its published listing when it has one. An empty
/// gallery is an empty list. A missing product is an empty showroom: the
/// page already decided the listing is there.
pub async fn public_showroom(handle: &Handle, product: &str) -> Result<crate::model::ShopShowroom> {
    let Some(shown) = xlarge_module_products::published::showroom(handle, product).await? else {
        return Ok(crate::model::ShopShowroom::default());
    };
    Ok(crate::model::ShopShowroom {
        description: shown.description,
        images: shown.images,
        alternatives: shop_links(handle, shown.alternatives).await?,
        accessories: shop_links(handle, shown.accessories).await?,
    })
}

async fn shop_links(
    handle: &Handle,
    products: Vec<xlarge_module_products::published::ProductRef>,
) -> Result<Vec<crate::model::ShopRelated>> {
    let mut out = Vec::new();
    for product in products {
        out.push(crate::model::ShopRelated {
            name: product.name,
            href: published_path(handle, &product.id).await?,
        });
    }
    Ok(out)
}

async fn published_path(handle: &Handle, product: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE slug FROM shop_listing
             WHERE product = type::record('product', $product)
               AND published = true AND archived = false
             LIMIT 1",
        )
        .bind(("product", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|slug| format!("/shop/{slug}")))
}

/// The attribute picker for one listing (spec 187).
///
/// None when the product does not vary: the page stays as it is today. The
/// first real variant is chosen until the visitor picks a value. A value
/// replaces the choice on its own attribute. Price is the listing's kurus
/// plus the variant's extra. Stock, when the workspace has it, is that
/// variant's on hand. A combination with no variant is not for sale, and the
/// shop does not create one.
pub async fn variant_offer(
    handle: &Handle,
    item: &ShopListing,
    chosen: &[String],
    stock: bool,
) -> Result<Option<VariantOffer>> {
    let Some((axes, variants)) = products::for_shop(handle, &item.product).await? else {
        return Ok(None);
    };
    let selected = selection(&axes, &variants, chosen);
    let found = variants
        .iter()
        .find(|variant| !variant.is_default && same_values(&variant.values, &selected));
    let (price, variant_id) = match found {
        Some(variant) => priced(item.price_kurus, variant.price_extra)
            .map(|text| (Some(text), Some(variant.id.clone())))
            .unwrap_or((None, None)),
        None => (None, None),
    };
    let on_hand = match (stock, found) {
        (true, Some(variant)) => {
            let qty = xlarge_module_stock::published::on_hand_of(
                handle,
                &item.product,
                &variant.id,
                variant.is_default,
            )
            .await?;
            Some(shelf(qty))
        }
        _ => None,
    };
    let links = axes
        .iter()
        .enumerate()
        .map(|(index, axis)| VariantAxis {
            name: axis.name.clone(),
            values: axis
                .values
                .iter()
                .map(|value| {
                    let mut next = selected.clone();
                    next[index] = value.id.clone();
                    VariantLink {
                        label: value.label.clone(),
                        href: choice_href(&item.slug, &next),
                        selected: value.id == selected[index],
                    }
                })
                .collect(),
        })
        .collect();
    Ok(Some(VariantOffer {
        price,
        on_hand,
        variant: variant_id,
        axes: links,
    }))
}

fn selection(axes: &[ShopAxis], variants: &[ShopVariant], chosen: &[String]) -> Vec<String> {
    let mut selected: Vec<String> = axes.iter().map(|axis| axis.values[0].id.clone()).collect();
    if let Some(first) = variants.iter().find(|variant| !variant.is_default) {
        for (index, axis) in axes.iter().enumerate() {
            if let Some(id) = first
                .values
                .iter()
                .find(|id| axis.values.iter().any(|value| value.id == **id))
            {
                selected[index] = id.clone();
            }
        }
    }
    for asked in chosen {
        let asked = asked.trim();
        if asked.is_empty() {
            continue;
        }
        if let Some(index) = axes
            .iter()
            .position(|axis| axis.values.iter().any(|value| value.id == asked))
        {
            selected[index] = asked.to_string();
        }
    }
    selected
}

fn same_values(left: &[String], right: &[String]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut left: Vec<&str> = left.iter().map(String::as_str).collect();
    let mut right: Vec<&str> = right.iter().map(String::as_str).collect();
    left.sort_unstable();
    right.sort_unstable();
    left == right
}

fn priced(base: Option<i64>, extra: i64) -> Option<String> {
    let base = base.filter(|price| *price > 0)?;
    let unit = base.checked_add(extra)?;
    (unit > 0).then(|| draw::lira(unit))
}

fn shelf(qty: Decimal) -> String {
    qty.normalize().to_string()
}

fn choice_href(slug: &str, values: &[String]) -> String {
    let query = values
        .iter()
        .map(|id| format!("a={id}"))
        .collect::<Vec<_>>()
        .join("&");
    format!("/shop/{slug}?{query}")
}

/// The listing price, or a variant's lowest price marked `from`.
///
/// No price when the listing has none or it is nought. A product that does
/// not vary shows its listing price. A product that varies shows the lowest
/// positive (listing + extra) of its live non-default variants, with `from`.
/// When none of those is a price, the listing price stands without `from`.
pub async fn shown_price(handle: &Handle, item: &ShopListing) -> Result<Option<ShownPrice>> {
    let Some(base) = item.price_kurus.filter(|price| *price > 0) else {
        return Ok(None);
    };
    let Some((_, variants)) = products::for_shop(handle, &item.product).await? else {
        return Ok(Some(ShownPrice {
            kurus: base,
            from: false,
            compare: item.compare_kurus,
        }));
    };
    let mut lowest: Option<i64> = None;
    for variant in variants {
        if variant.is_default {
            continue;
        }
        let Some(unit) = base.checked_add(variant.price_extra) else {
            continue;
        };
        if unit <= 0 {
            continue;
        }
        lowest = Some(lowest.map_or(unit, |have| have.min(unit)));
    }
    match lowest {
        Some(kurus) => Ok(Some(ShownPrice {
            kurus,
            from: true,
            compare: item.compare_kurus,
        })),
        None => Ok(Some(ShownPrice {
            kurus: base,
            from: false,
            compare: item.compare_kurus,
        })),
    }
}

/// One price per listing, in the same order. A gap is a listing with no price.
pub async fn shown_prices(
    handle: &Handle,
    items: &[ShopListing],
) -> Result<Vec<Option<ShownPrice>>> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(shown_price(handle, item).await?);
    }
    Ok(out)
}

/// One base-unit price per listing, in the same order. None when the listing
/// has no selling price or no content quantity.
pub async fn base_units(
    handle: &Handle,
    items: &[ShopListing],
    prices: &[Option<ShownPrice>],
) -> Result<Vec<Option<BaseUnit>>> {
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let kurus = prices
            .get(index)
            .and_then(|price| price.as_ref())
            .map(|price| price.kurus);
        let unit = match kurus {
            Some(kurus) => base::of_product(handle, &item.product, kurus, item.content_qty).await?,
            None => None,
        };
        out.push(unit);
    }
    Ok(out)
}

/// The kurus the product page is showing. A variant uses its own price. A
/// combination that is not for sale has none. The page does not print this
/// number; a base-unit line is the only price it may add.
pub fn page_kurus(item: &ShopListing, offer: Option<&VariantOffer>) -> Option<i64> {
    if let Some(offer) = offer {
        offer.variant.as_ref()?;
        return offer.price.as_deref().and_then(kurus_of_shown);
    }
    item.price_kurus.filter(|price| *price > 0)
}

fn kurus_of_shown(text: &str) -> Option<i64> {
    let text = text.trim().strip_suffix(" TRY")?;
    let (whole, frac) = text.split_once('.')?;
    if frac.len() != 2 {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let frac: i64 = frac.parse().ok()?;
    whole.checked_mul(100)?.checked_add(frac)
}

/// Accessories with a published listing, offered when this product is added.
/// An alternative stays on the product page. A product with none is today's
/// add-to-cart.
pub async fn optional_picks(handle: &Handle, listing_id: &str) -> Result<Vec<OptionalPick>> {
    let item = listing(handle, listing_id).await?;
    let Some(shown) = products::showroom(handle, &item.product).await? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for product in shown.accessories {
        if let Some(pick) = published_pick(handle, &product.id, &product.name).await? {
            out.push(pick);
        }
    }
    Ok(out)
}

async fn published_pick(
    handle: &Handle,
    product: &str,
    name: &str,
) -> Result<Option<OptionalPick>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM shop_listing
             WHERE product = type::record('product', $product)
               AND published = true AND archived = false
             LIMIT 1",
        )
        .bind(("product", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|id| OptionalPick {
        listing: id,
        name: name.to_string(),
    }))
}
