//! Product tags (spec 178).
//!
//! A tag is a name. A product carries as many as it is given, and giving it a
//! set replaces the one it had. A tag is archived, never deleted; an archived
//! tag stays on the products that already carry it and cannot be added to
//! another. A combo — groups a sale chooses from — is `combos`: the sale
//! writes the chosen products as its lines, and stock follows those lines.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{NewTag, Tag, TagChange};

const FIELDS: &str = "record::id(id) AS id, name, archived, version";

fn tag_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        Err(AppError::new("products.tag_name").on_field("name"))
    } else {
        Ok(name.to_string())
    }
}

pub async fn add(handle: &Handle, input: NewTag) -> Result<Tag> {
    let name = tag_name(&input.name)?;
    let id = ids::new_id();
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('product_tag', $id) SET name = $name RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("name", name))
        .await
        .map_err(crate::categories::translate)?;
    let row: Option<Tag> = response.take(0).map_err(crate::categories::translate)?;
    row.ok_or_else(|| AppError::internal("products.tag_not_created"))
}

pub async fn get(handle: &Handle, id: &str) -> Result<Tag> {
    let id = id.trim().trim_start_matches("product_tag:");
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('product_tag', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Tag> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("products.no_such_tag").on_field("id"))
}

pub async fn all(handle: &Handle) -> Result<Vec<Tag>> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM product_tag ORDER BY name"))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn update(handle: &Handle, change: TagChange) -> Result<Tag> {
    let was = get(handle, &change.id).await?;
    let name = match change.name {
        Some(name) => Some(tag_name(&name)?),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('product_tag', $id) SET
                 name = IF $set_name THEN $name ELSE name END,
                 archived = $archived ?? archived,
                 version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", was.id.clone()))
        .bind(("version", change.version))
        .bind(("set_name", name.is_some()))
        .bind(("name", name.unwrap_or_default()))
        .bind(("archived", change.archived))
        .await
        .map_err(crate::categories::translate)?;
    let rows: Vec<Tag> = response.take(0).map_err(crate::categories::translate)?;
    rows.into_iter().next().ok_or_else(|| {
        AppError::new("products.stale")
            .with("id", was.id)
            .on_field("version")
    })
}

/// The tags `ids` name, each one live. An unknown id and an archived tag are
/// refused before any link is written. The order is kept and a repeat is dropped.
pub async fn live(handle: &Handle, ids: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for id in ids {
        let id = id.trim().trim_start_matches("product_tag:");
        if id.is_empty() || out.iter().any(|kept: &String| kept == id) {
            continue;
        }
        let tag = get(handle, id).await.map_err(|_| {
            AppError::not_found("products.no_such_tag")
                .with("id", id)
                .on_field("tags")
        })?;
        if tag.archived {
            return Err(AppError::new("products.tag_archived")
                .with("id", tag.id)
                .on_field("tags"));
        }
        out.push(tag.id);
    }
    Ok(out)
}

/// Replace the tags on a product. The product's version must be the one read.
/// An empty set clears them.
pub async fn set(handle: &Handle, product: &str, version: i64, tags: Vec<String>) -> Result<()> {
    let unique = live(handle, &tags).await?;
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('product', $id) SET version = version + 1
             WHERE version = $version RETURN record::id(id) AS id",
        )
        .bind(("id", product.to_string()))
        .bind(("version", version))
        .await
        .map_err(AppError::from)?;
    let moved: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if moved.is_empty() {
        return Err(AppError::new("products.stale").on_field("version"));
    }
    handle
        .guarded(
            "DELETE product_tag_link WHERE product = type::record('product', $id);
             -- The link key keeps the input order even when the index
             -- returns links in tag order.
             FOR $i IN array::range(0, array::len($tags)) {
                 CREATE type::record('product_tag_link', [$id, $i]) SET
                     product = type::record('product', $id),
                     tag = type::record('product_tag', $tags[$i]);
             };",
        )
        .bind("id", product.to_string())
        .bind("tags", unique)
        .run()
        .await?;
    Ok(())
}
