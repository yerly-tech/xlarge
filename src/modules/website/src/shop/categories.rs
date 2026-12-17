//! The shop's category tree, category pages and crumbs, its public paths and
//! its theme.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{CategoryNode, Crumb, ShopCategory, ShopListing};

use super::CATEGORY_FIELDS;
use super::storefront::catalogue;

/// Live categories, in address order. An archived row is absent.
pub async fn live_categories(handle: &Handle) -> Result<Vec<ShopCategory>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CATEGORY_FIELDS} FROM shop_category
             WHERE archived = false
             ORDER BY slug"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The public tree. A category whose parent is missing or archived is a root.
pub fn arrange(rows: &[ShopCategory]) -> Vec<CategoryNode> {
    fn place(rows: &[ShopCategory], parent: Option<&str>) -> Vec<CategoryNode> {
        let mut out = Vec::new();
        for row in rows {
            if parent_of(rows, row) != parent {
                continue;
            }
            out.push(CategoryNode {
                name: row.name.clone(),
                href: format!("/shop/category/{}", row.slug),
                children: place(rows, Some(row.id.as_str())),
            });
        }
        out
    }
    place(rows, None)
}

fn parent_of<'a>(rows: &'a [ShopCategory], row: &'a ShopCategory) -> Option<&'a str> {
    row.parent
        .as_deref()
        .filter(|id| rows.iter().any(|have| have.id == *id))
}

/// The category tree the shop list draws.
pub async fn category_tree(handle: &Handle) -> Result<Vec<CategoryNode>> {
    Ok(arrange(&live_categories(handle).await?))
}

/// One published category, the products in it and under it, and the crumbs.
pub struct CategoryBrowse {
    pub name: String,
    pub crumbs: Vec<Crumb>,
    pub items: Vec<ShopListing>,
}

/// The category page. None when the address is not a live category.
pub async fn browse_category(handle: &Handle, slug: &str) -> Result<Option<CategoryBrowse>> {
    let rows = live_categories(handle).await?;
    let Some(found) = rows.iter().find(|row| row.slug == slug) else {
        return Ok(None);
    };
    let ids = family(&rows, &found.id);
    let items = catalogue(handle)
        .await?
        .into_iter()
        .filter(|item| {
            item.category
                .as_ref()
                .is_some_and(|id| ids.iter().any(|have| have == id))
        })
        .collect();
    Ok(Some(CategoryBrowse {
        name: found.name.clone(),
        crumbs: crumbs_of(&rows, &found.id, false),
        items,
    }))
}

/// Shop crumbs for a product: ancestors and its category, each a link.
/// Empty when the listing has no live category.
pub async fn product_crumbs(handle: &Handle, category: Option<&str>) -> Result<Vec<Crumb>> {
    let Some(id) = category else {
        return Ok(Vec::new());
    };
    let rows = live_categories(handle).await?;
    if !rows.iter().any(|row| row.id == id) {
        return Ok(Vec::new());
    }
    Ok(crumbs_of(&rows, id, true))
}

fn family(rows: &[ShopCategory], id: &str) -> Vec<String> {
    let mut out = vec![id.to_string()];
    let mut index = 0;
    while index < out.len() {
        let current = out[index].clone();
        for row in rows {
            if row.parent.as_deref() == Some(current.as_str())
                && !out.iter().any(|have| have == &row.id)
            {
                out.push(row.id.clone());
            }
        }
        index += 1;
        if index > 64 {
            break;
        }
    }
    out
}

fn crumbs_of(rows: &[ShopCategory], id: &str, link_self: bool) -> Vec<Crumb> {
    let mut chain: Vec<&ShopCategory> = Vec::new();
    let mut cursor = Some(id.to_string());
    let mut guard = 0;
    while let Some(current) = cursor {
        let Some(row) = rows.iter().find(|row| row.id == current) else {
            break;
        };
        chain.push(row);
        cursor = row.parent.clone();
        guard += 1;
        if guard > 32 {
            break;
        }
    }
    chain.reverse();
    let last = chain.len();
    chain
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            let here = index + 1 == last;
            Crumb {
                name: row.name.clone(),
                href: if here && !link_self {
                    None
                } else {
                    Some(format!("/shop/category/{}", row.slug))
                },
            }
        })
        .collect()
}

/// `/shop`, each live category, then each published listing.
pub async fn public_paths(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE slug FROM shop_listing
             WHERE published = true AND archived = false
             ORDER BY slug",
        )
        .await
        .map_err(AppError::from)?;
    let slugs: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut paths = vec!["/shop".to_string()];
    for row in live_categories(handle).await? {
        paths.push(format!("/shop/category/{}", row.slug));
    }
    for slug in slugs {
        paths.push(format!("/shop/{slug}"));
    }
    Ok(paths)
}

/// The site's theme, or the default when nobody has saved one.
pub async fn theme(handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE theme FROM type::record('site', 'site') WHERE archived = false")
        .await
        .map_err(AppError::from)?;
    let themes: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(themes
        .into_iter()
        .next()
        .unwrap_or_else(|| "default".into()))
}
