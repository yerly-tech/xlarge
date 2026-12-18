//! Creating and changing shop categories and listings, and the checks their
//! fields pass.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::base;
use crate::model::{
    CategoryChange, ListingChange, NewCategory, NewListing, ShopCategory, ShopListing,
};

use super::{CATEGORY_FIELDS, LIST_FIELDS};

pub async fn create_category(handle: &Handle, input: NewCategory) -> Result<ShopCategory> {
    let name = required(&input.name, "name")?;
    let slug = shop_slug(&input.slug)?;
    let parent = match input.parent {
        Some(id) => Some(live_category(handle, &id).await?),
        None => None,
    };
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('shop_category', $id) SET
                 name = $name,
                 slug = $slug,
                 parent = IF $parent = NONE THEN NONE ELSE type::record('shop_category', $parent) END",
        )
        .bind(("id", id.clone()))
        .bind(("name", name))
        .bind(("slug", slug))
        .bind(("parent", parent))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    category(handle, &id).await
}

pub async fn category(handle: &Handle, id: &str) -> Result<ShopCategory> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CATEGORY_FIELDS} FROM type::record('shop_category', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<ShopCategory> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("website.not_found"))
}

pub async fn update_category(
    handle: &Handle,
    id: &str,
    change: CategoryChange,
) -> Result<ShopCategory> {
    let name = change
        .name
        .as_deref()
        .map(|name| required(name, "name"))
        .transpose()?;
    let slug = change.slug.as_deref().map(shop_slug).transpose()?;
    let parent = match change.parent.clone() {
        Some(Some(raw)) => {
            let parent = live_category(handle, &raw).await?;
            refuse_cycle(handle, id, &parent).await?;
            Some(Some(parent))
        }
        Some(None) => Some(None),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('shop_category', $id)
             SET name = IF $set_name THEN $name ELSE name END,
                 slug = IF $set_slug THEN $slug ELSE slug END,
                 parent = IF $set_parent = false THEN parent ELSE IF $parent = NONE THEN NONE ELSE type::record('shop_category', $parent) END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN {CATEGORY_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_name", name.is_some()))
        .bind(("name", name.unwrap_or_default()))
        .bind(("set_slug", slug.is_some()))
        .bind(("slug", slug.unwrap_or_default()))
        .bind(("set_parent", parent.is_some()))
        .bind(("parent", parent.unwrap_or_default()))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .await
        .map_err(translate)?;
    let rows: Vec<ShopCategory> = response.take(0).map_err(translate)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

pub async fn create_listing(handle: &Handle, input: NewListing) -> Result<ShopListing> {
    let product = xlarge_module_products::published::by_sku(handle, &input.sku)
        .await?
        .ok_or_else(|| AppError::new("website.no_such_product").on_field("sku"))?;
    let slug = shop_slug(&input.slug)?;
    let images = images_of(&input.images)?;
    let description = optional_text(input.description);
    let seo_title = optional_text(input.seo_title);
    let seo_description = optional_text(input.seo_description);
    let canonical = match optional_text(input.canonical) {
        Some(value) => Some(web_address(&value, "canonical")?),
        None => None,
    };
    let category = match input.category {
        Some(id) => Some(live_category(handle, &id).await?),
        None => None,
    };
    let price_kurus = whole_price(input.price_kurus)?;
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('shop_listing', $id) SET
                 product = type::record('product', $product),
                 slug = $slug,
                 description = $description,
                 images = $images,
                 category = IF $category = NONE THEN NONE ELSE type::record('shop_category', $category) END,
                 seo_title = $seo_title,
                 seo_description = $seo_description,
                 canonical = $canonical,
                 price_kurus = $price",
        )
        .bind(("id", id.clone()))
        .bind(("product", product.id))
        .bind(("slug", slug))
        .bind(("description", description))
        .bind(("images", images))
        .bind(("category", category))
        .bind(("seo_title", seo_title))
        .bind(("seo_description", seo_description))
        .bind(("canonical", canonical))
        .bind(("price", price_kurus))
        .await
        .map_err(translate)?
        .check()
        .map_err(translate)?;
    listing(handle, &id).await
}

pub async fn listing(handle: &Handle, id: &str) -> Result<ShopListing> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LIST_FIELDS} FROM type::record('shop_listing', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<ShopListing> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("website.not_found"))
}

pub async fn update_listing(
    handle: &Handle,
    id: &str,
    change: ListingChange,
) -> Result<ShopListing> {
    let slug = change.slug.as_deref().map(shop_slug).transpose()?;
    let description = change.description.map(optional_text);
    let images = change
        .images
        .as_ref()
        .map(|rows| images_of(rows))
        .transpose()?;
    let seo_title = change.seo_title.clone().map(optional_text);
    let seo_description = change.seo_description.clone().map(optional_text);
    let canonical = match change.canonical.clone() {
        Some(value) => Some(match optional_text(value) {
            Some(text) => Some(web_address(&text, "canonical")?),
            None => None,
        }),
        None => None,
    };
    let category = match change.category.clone() {
        Some(Some(id)) => Some(Some(live_category(handle, &id).await?)),
        Some(None) => Some(None),
        None => None,
    };
    // Putting a listing on the public shop leaves the workspace.
    if change.published == Some(true) {
        xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Outgoing)?;
    }
    let price = match change.price_kurus {
        Some(value) => Some(whole_price(value)?),
        None => None,
    };
    let ribbon = match change.ribbon.clone() {
        Some(value) => Some(ribbon_of(value)?),
        None => None,
    };
    let content = match change.content_qty {
        Some(value) => Some(base::content_qty(value)?),
        None => None,
    };
    let compare = match change.compare_kurus {
        Some(value) => Some(whole_price(value)?),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('shop_listing', $id)
             SET slug = IF $set_slug THEN $slug ELSE slug END,
                 description = IF $set_description THEN $description ELSE description END,
                 images = IF $set_images THEN $images ELSE images END,
                 category = IF $set_category = false THEN category ELSE IF $category = NONE THEN NONE ELSE type::record('shop_category', $category) END,
                 published = IF $set_published THEN $published ELSE published END,
                 seo_title = IF $set_seo_title THEN $seo_title ELSE seo_title END,
                 seo_description = IF $set_seo_description THEN $seo_description ELSE seo_description END,
                 canonical = IF $set_canonical THEN $canonical ELSE canonical END,
                 price_kurus = IF $set_price THEN $price ELSE price_kurus END,
                 ribbon = IF $set_ribbon THEN $ribbon ELSE ribbon END,
                 content_qty = IF $set_content THEN $content ELSE content_qty END,
                 compare_kurus = IF $set_compare THEN $compare ELSE compare_kurus END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN {LIST_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_slug", slug.is_some()))
        .bind(("slug", slug.unwrap_or_default()))
        .bind(("set_description", description.is_some()))
        .bind(("description", description.unwrap_or_default()))
        .bind(("set_images", images.is_some()))
        .bind(("images", images.unwrap_or_default()))
        .bind(("set_category", category.is_some()))
        .bind(("category", category.unwrap_or_default()))
        .bind(("set_published", change.published.is_some()))
        .bind(("published", change.published.unwrap_or(false)))
        .bind(("set_seo_title", seo_title.is_some()))
        .bind(("seo_title", seo_title.unwrap_or_default()))
        .bind(("set_seo_description", seo_description.is_some()))
        .bind(("seo_description", seo_description.unwrap_or_default()))
        .bind(("set_canonical", canonical.is_some()))
        .bind(("canonical", canonical.unwrap_or_default()))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .bind(("set_price", price.is_some()))
        .bind(("price", price.unwrap_or(None)))
        .bind(("set_ribbon", ribbon.is_some()))
        .bind(("ribbon", ribbon.clone().unwrap_or(None)))
        .bind(("set_content", content.is_some()))
        .bind(("content", content.unwrap_or(None)))
        .bind(("set_compare", compare.is_some()))
        .bind(("compare", compare.unwrap_or(None)))
        .await
        .map_err(translate)?;
    let rows: Vec<ShopListing> = response.take(0).map_err(translate)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

async fn live_category(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM type::record('shop_category', $id)
             WHERE archived = false",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::new("website.no_such_category").on_field("category"))
}

fn required(raw: &str, field: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field(field));
    }
    Ok(text)
}

fn optional_text(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let text = text.trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    })
}

fn shop_slug(raw: &str) -> Result<String> {
    let slug = raw.trim().to_ascii_lowercase();
    let ok = !slug.is_empty()
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(slug)
    } else {
        Err(AppError::new("website.bad_slug").on_field("slug"))
    }
}

/// An address the page may request: http, https, or a path on this site.
fn web_address(raw: &str, field: &str) -> Result<String> {
    let text = raw.trim().to_string();
    let ok = text.starts_with("https://")
        || text.starts_with("http://")
        || (text.starts_with('/') && !text.starts_with("//"));
    if ok {
        Ok(text)
    } else {
        let code = if field == "canonical" {
            "website.bad_canonical"
        } else {
            "website.bad_image"
        };
        Err(AppError::new(code).on_field(field))
    }
}

fn images_of(raw: &[String]) -> Result<Vec<String>> {
    let mut images = Vec::new();
    for src in raw {
        if src.trim().is_empty() {
            continue;
        }
        images.push(web_address(src, "images")?);
    }
    Ok(images)
}

fn whole_price(raw: Option<i64>) -> Result<Option<i64>> {
    if raw.is_some_and(|value| value < 0) {
        return Err(AppError::new("website.bad_price").on_field("price"));
    }
    Ok(raw)
}

/// `new`, `sale`, `sold_out`, or a word of letters, digits, spaces and hyphens.
fn ribbon_of(raw: Option<String>) -> Result<Option<String>> {
    let Some(text) = optional_text(raw) else {
        return Ok(None);
    };
    if matches!(text.as_str(), "new" | "sale" | "sold_out") {
        return Ok(Some(text));
    }
    let ok = text.chars().count() <= 40
        && text.len() <= 40
        && text
            .chars()
            .all(|letter| letter.is_alphanumeric() || letter == ' ' || letter == '-');
    if ok {
        Ok(Some(text))
    } else {
        Err(AppError::new("website.bad_ribbon").on_field("ribbon"))
    }
}

/// Walking up from `parent` must not meet `id`.
async fn refuse_cycle(handle: &Handle, id: &str, parent: &str) -> Result<()> {
    let mut cursor = Some(parent.to_string());
    let mut guard = 0;
    while let Some(current) = cursor {
        if current == id {
            return Err(AppError::new("website.category_cycle").on_field("parent"));
        }
        cursor = parent_id(handle, &current).await?;
        guard += 1;
        if guard > 32 {
            return Err(AppError::new("website.category_cycle").on_field("parent"));
        }
    }
    Ok(())
}

async fn parent_id(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE IF parent = NONE THEN NONE ELSE record::id(parent) END
             FROM type::record('shop_category', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().flatten())
}

fn stale(id: &str) -> AppError {
    AppError::new("website.stale")
        .with("id", id)
        .on_field("version")
}

fn translate(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.duplicate" {
        let index = mapped.params.get("index").map(String::as_str);
        if index == Some("shop_listing_product") {
            return AppError::conflict("website.product_listed").on_field("sku");
        }
        if index == Some("shop_listing_slug") || index == Some("shop_category_slug") {
            return AppError::conflict("website.address_taken").on_field("slug");
        }
    }
    mapped
}
