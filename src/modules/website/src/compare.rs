//! The shop's comparison page (spec 187, B20).
//!
//! A visitor keeps up to four variants in a cookie, and the page shows them
//! side by side. The price is the listing's own plus the variant's
//! extra. A product with only its default variant is that default. Nothing
//! here is stored in a table: the cookie is the list.

use xlarge_module_products::published::{self as products, ShopAxis};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{CompareColumn, ComparePage};
use crate::shop;
use crate::tender::Tender;

const MOST: usize = 4;
const COOKIE: &str = "xl_compare=";

/// One saved choice. The variant is always a real id: an empty ask is the
/// product's default, stored as that id so two asks of it are one column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub listing: String,
    pub variant: String,
}

/// The choices named by a `Cookie` header. A piece that is not one of ours
/// is left out, and a fifth is left out.
pub fn slots_of(cookie: &str) -> Vec<Slot> {
    let Some(raw) = cookie
        .split(';')
        .map(str::trim)
        .find_map(|part| part.strip_prefix(COOKIE))
    else {
        return Vec::new();
    };
    let mut slots = Vec::new();
    for piece in raw.split(',') {
        let Some((listing, variant)) = piece.split_once('|') else {
            continue;
        };
        if !id_ok(listing) || !id_ok(variant) {
            continue;
        }
        let slot = Slot {
            listing: listing.to_string(),
            variant: variant.to_string(),
        };
        if slots.contains(&slot) || slots.len() == MOST {
            continue;
        }
        slots.push(slot);
    }
    slots
}

/// The cookie value for these choices, with no name and no attributes.
pub fn encode(slots: &[Slot]) -> String {
    slots
        .iter()
        .map(|slot| format!("{}|{}", slot.listing, slot.variant))
        .collect::<Vec<_>>()
        .join(",")
}

/// Add one variant. The same choice again changes nothing. A fifth is
/// `website.compare.full` and the four stay as they were.
pub async fn add(
    handle: &Handle,
    slots: &[Slot],
    listing: &str,
    variant: Option<&str>,
) -> Result<Vec<Slot>> {
    let item = shown(handle, listing).await?;
    let found = match variant.map(str::trim).filter(|id| !id.is_empty()) {
        None => products::default_variant(handle, &item.product)
            .await?
            .ok_or_else(|| AppError::not_found("website.not_found"))?,
        Some(id) => {
            if !id_ok(id) {
                return Err(AppError::new("website.cart.no_variant").on_field("variant"));
            }
            products::variant_named(handle, id)
                .await?
                .filter(|row| row.product == item.product && !row.archived)
                .ok_or_else(|| AppError::new("website.cart.no_variant").on_field("variant"))?
        }
    };
    let slot = Slot {
        listing: item.id,
        variant: found.id,
    };
    if slots.contains(&slot) {
        return Ok(slots.to_vec());
    }
    if slots.len() >= MOST {
        return Err(AppError::new("website.compare.full").on_field("listing"));
    }
    let mut next = slots.to_vec();
    next.push(slot);
    Ok(next)
}

/// Take one choice off. A variant that is not named takes every column of
/// that listing off.
pub fn remove(slots: &[Slot], listing: &str, variant: Option<&str>) -> Vec<Slot> {
    let listing = listing.trim();
    match variant.map(str::trim).filter(|id| !id.is_empty()) {
        Some(variant) => slots
            .iter()
            .filter(|slot| slot.listing != listing || slot.variant != variant)
            .cloned()
            .collect(),
        None => slots
            .iter()
            .filter(|slot| slot.listing != listing)
            .cloned()
            .collect(),
    }
}

/// The page for these choices. A listing that is no longer published is
/// skipped, so an old cookie still opens. `today` is the workspace's day when
/// it counts stock: each column then says what an order could hold.
pub async fn show(
    handle: &Handle,
    slots: &[Slot],
    today: Option<&str>,
    tender: &Tender,
) -> Result<ComparePage> {
    let mut raw: Vec<Raw> = Vec::new();
    for slot in slots {
        if let Some(column) = column(handle, slot, tender).await? {
            raw.push(column);
        }
    }
    let there = match today {
        Some(today) => {
            let products: Vec<String> = raw.iter().map(|column| column.product.clone()).collect();
            Some(shop::for_sale(handle, &products, today).await?)
        }
        None => None,
    };
    let mut rows = Vec::new();
    for column in &raw {
        for fact in &column.facts {
            if !rows.contains(&fact.name) {
                rows.push(fact.name.clone());
            }
        }
    }
    let columns = raw
        .into_iter()
        .map(|column| CompareColumn {
            on_hand: there.as_ref().map(|there| {
                there
                    .of_size(&column.product, &column.variant, column.is_default)
                    .normalize()
                    .to_string()
            }),
            listing: column.listing,
            variant: column.variant,
            name: column.name,
            href: column.href,
            price: column.price,
            cells: rows
                .iter()
                .map(|row| {
                    column
                        .facts
                        .iter()
                        .find(|fact| fact.name == *row)
                        .map(|fact| fact.label.clone())
                })
                .collect(),
        })
        .collect();
    Ok(ComparePage { columns, rows })
}

struct Fact {
    name: String,
    label: String,
}

struct Raw {
    listing: String,
    product: String,
    variant: String,
    is_default: bool,
    name: String,
    href: String,
    price: Option<i64>,
    facts: Vec<Fact>,
}

async fn column(handle: &Handle, slot: &Slot, tender: &Tender) -> Result<Option<Raw>> {
    let item = match shop::listing(handle, &slot.listing).await {
        Ok(item) if item.published && !item.archived => item,
        Ok(_) => return Ok(None),
        Err(err) if err.code == "website.not_found" => return Ok(None),
        Err(err) => return Err(err),
    };
    let Some(found) = products::variant_named(handle, &slot.variant)
        .await?
        .filter(|row| row.product == item.product && !row.archived)
    else {
        return Ok(None);
    };
    let choices = products::variants_of(handle, &item.product).await?;
    let label = choices
        .iter()
        .find(|choice| choice.id == found.id)
        .map(|choice| choice.label.clone())
        .unwrap_or_default();
    let mut name = item.name;
    if !found.is_default && !label.is_empty() {
        name = format!("{name} · {label}");
    }
    let (href, facts) = match products::for_shop(handle, &item.product).await? {
        Some((axes, variants)) => {
            let values = variants
                .iter()
                .find(|variant| variant.id == found.id)
                .map(|variant| variant.values.clone())
                .unwrap_or_default();
            (
                href_of(&item.slug, &axes, &values, found.is_default),
                facts_of(&axes, &values),
            )
        }
        None => (format!("/shop/{}", item.slug), Vec::new()),
    };
    Ok(Some(Raw {
        listing: item.id,
        product: item.product,
        variant: found.id,
        is_default: found.is_default,
        name,
        href,
        price: tender.priced(item.price_kurus, found.price_extra),
        facts,
    }))
}

fn facts_of(axes: &[ShopAxis], values: &[String]) -> Vec<Fact> {
    axes.iter()
        .filter_map(|axis| {
            axis.values
                .iter()
                .find(|value| values.iter().any(|id| id == &value.id))
                .map(|value| Fact {
                    name: axis.name.clone(),
                    label: value.label.clone(),
                })
        })
        .collect()
}

fn href_of(slug: &str, axes: &[ShopAxis], values: &[String], is_default: bool) -> String {
    if is_default {
        return format!("/shop/{slug}");
    }
    let query = axes
        .iter()
        .filter_map(|axis| {
            axis.values
                .iter()
                .find(|value| values.iter().any(|id| id == &value.id))
                .map(|value| format!("a={}", value.id))
        })
        .collect::<Vec<_>>()
        .join("&");
    if query.is_empty() {
        format!("/shop/{slug}")
    } else {
        format!("/shop/{slug}?{query}")
    }
}

async fn shown(handle: &Handle, listing: &str) -> Result<crate::model::ShopListing> {
    let listing = listing.trim();
    if !id_ok(listing) {
        return Err(AppError::not_found("website.not_found"));
    }
    let item = shop::listing(handle, listing).await?;
    if item.published && !item.archived {
        Ok(item)
    } else {
        Err(AppError::not_found("website.not_found"))
    }
}

/// The listing's kuruş plus the extra. None when there is no price to show.
/// A listing id is a ULID. A variant id is a ULID, or the shorter id the
/// database gives a default variant written without one. Either is letters
/// and digits, and neither contains the comma or the pipe the cookie uses.
fn id_ok(value: &str) -> bool {
    let bytes = value.as_bytes();
    (16..=40).contains(&bytes.len()) && bytes.iter().all(|byte| byte.is_ascii_alphanumeric())
}
