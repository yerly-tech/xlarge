//! Removal strategies (spec 181, slice 5).
//!
//! When a reservation picks lots, it orders the shelves by a strategy. FIFO
//! takes the lot that was opened first. FEFO takes the one that expires first.
//! Closest takes the shelf whose path comes first. A category's strategy wins
//! over the shelf's. With none set, the list stays the order it already had:
//! the soonest expiry first, a lot that never expires last, then the shelf.

use std::cmp::Ordering;

use serde::Deserialize;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::WAREHOUSE_AND;

/// A removal day is inclusive. An expired lot has its own refusal when issued.
pub(crate) fn past_removal(
    expires_on: Option<&str>,
    removal_days: Option<i64>,
    today: &str,
) -> Option<String> {
    let days = u64::try_from(removal_days?).ok()?;
    let expiry = chrono::NaiveDate::parse_from_str(expires_on?, "%Y-%m-%d").ok()?;
    let day = expiry
        .checked_sub_days(chrono::Days::new(days))?
        .to_string();
    (today >= day.as_str()).then_some(day)
}

/// Whether goods may still be shipped on `today`: no batch, or one neither
/// expired nor past its removal day. Nothing else is free to promise.
pub(crate) fn may_ship(expires_on: Option<&str>, removal_days: Option<i64>, today: &str) -> bool {
    expires_on.is_none_or(|on| on >= today)
        && past_removal(expires_on, removal_days, today).is_none()
}

pub(crate) fn removed(lot: &str, day: String) -> AppError {
    AppError::new("stock.batch_past_removal")
        .with("lot", lot)
        .with("removalOn", day)
}

/// How a pick list orders the lots of one product.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The order the pick list had before strategies: soonest expiry, then shelf.
    Keep,
    Fifo,
    Fefo,
    Closest,
}

/// What the sort needs of one shelf line. The pick list carries the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// When the lot was opened, as text. None when the line has no lot.
    pub arrived: Option<String>,
    pub lot_id: Option<String>,
    pub expires_on: Option<String>,
    pub place: String,
    /// The shelf's path, nearest ancestor first, the way the place screens write it.
    pub path: String,
}

/// The strategy every line agrees on. A mix, or none, keeps today's order.
pub fn agreed<'a>(removals: impl Iterator<Item = Option<&'a str>>) -> Way {
    let mut way = None;
    for removal in removals {
        let this = way_of(removal);
        match way {
            None => way = Some(this),
            Some(already) if already == this => {}
            Some(_) => return Way::Keep,
        }
    }
    way.unwrap_or(Way::Keep)
}

fn way_of(removal: Option<&str>) -> Way {
    match removal {
        Some("fifo") => Way::Fifo,
        Some("fefo") => Way::Fefo,
        Some("closest") => Way::Closest,
        _ => Way::Keep,
    }
}

/// `a` before `b` under `way`. Equal keys stay in the order they were read.
pub fn before(way: Way, a: &Key, b: &Key) -> Ordering {
    match way {
        Way::Fifo => fifo(a).cmp(&fifo(b)),
        Way::Closest => closest(a).cmp(&closest(b)),
        Way::Keep | Way::Fefo => fefo(a).cmp(&fefo(b)),
    }
}

/// Opened first. A line with no lot has not arrived, so it waits.
/// The same instant is broken by the lot's id, which is creation order.
fn fifo(row: &Key) -> (bool, String, String, String) {
    (
        row.arrived.is_none(),
        row.arrived.clone().unwrap_or_default(),
        row.lot_id.clone().unwrap_or_default(),
        row.place.clone(),
    )
}

fn fefo(row: &Key) -> (bool, String, String, String) {
    (
        row.expires_on.is_none(),
        row.expires_on.clone().unwrap_or_default(),
        row.place.clone(),
        row.lot_id.clone().unwrap_or_default(),
    )
}

fn closest(row: &Key) -> (String, String, bool, String) {
    (
        row.path.clone(),
        row.place.clone(),
        row.expires_on.is_none(),
        row.expires_on.clone().unwrap_or_default(),
    )
}

fn known(removal: Option<String>) -> Result<Option<String>> {
    match removal
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        None => Ok(None),
        Some(kind @ ("fifo" | "fefo" | "closest")) => Ok(Some(kind.to_string())),
        Some(_) => Err(AppError::new("stock.removal").on_field("removal")),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnLocation {
    pub location: String,
    #[serde(default)]
    pub removal: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnCategory {
    pub category: String,
    #[serde(default)]
    pub removal: Option<String>,
}

/// The shelf's strategy. None keeps the pick list's own order.
pub async fn set_on_location(
    handle: &Handle,
    place: &str,
    removal: Option<String>,
) -> Result<Option<String>> {
    let removal = known(removal)?;
    let place = place.trim();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE stock_location SET removal = $removal, version = version + 1
             WHERE code_key = fn::fold_key($code){WAREHOUSE_AND}
             RETURN VALUE code"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("removal", removal.clone()))
        .bind(("code", place.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    if rows.is_empty() {
        return Err(AppError::not_found("stock.no_such_location").on_field("location"));
    }
    Ok(removal)
}

/// The category's strategy, which wins over every shelf the product sits on.
pub async fn set_on_category(
    handle: &Handle,
    category: &str,
    removal: Option<String>,
) -> Result<Option<String>> {
    let removal = known(removal)?;
    let category = category.trim().trim_start_matches("product_category:");
    if !xlarge_module_products::published::category_exists(handle, category).await? {
        return Err(AppError::not_found("products.no_such_category")
            .with("category", category)
            .on_field("category"));
    }
    handle
        .conn()
        .query(
            "UPDATE type::record('product_category', $id)
                 SET stock_removal = $removal, version += 1",
        )
        .bind(("id", category.to_string()))
        .bind(("removal", removal.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(removal)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.set_removal",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set how a shelf gives out its lots: fifo, fefo or closest",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OnLocation = read(input)?;
                    let removal =
                        set_on_location(ctx.handle(), &input.location, input.removal).await?;
                    out(&serde_json::json!({
                        "location": input.location,
                        "removal": removal,
                    }))
                })
            },
        },
        ActionDef {
            name: "stock.set_category_removal",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set how a category's products give out their lots",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OnCategory = read(input)?;
                    let removal =
                        set_on_category(ctx.handle(), &input.category, input.removal).await?;
                    out(&serde_json::json!({
                        "category": input.category,
                        "removal": removal,
                    }))
                })
            },
        },
    ]
}

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(
        arrived: Option<&str>,
        lot: &str,
        expires: Option<&str>,
        place: &str,
        path: &str,
    ) -> Key {
        Key {
            arrived: arrived.map(str::to_string),
            lot_id: Some(lot.into()),
            expires_on: expires.map(str::to_string),
            place: place.into(),
            path: path.into(),
        }
    }

    fn order(way: Way, rows: &mut [Key]) {
        rows.sort_by(|a, b| before(way, a, b));
    }

    #[test]
    fn fefo_takes_the_lot_that_expires_first() {
        let mut rows = vec![
            key(
                Some("2026-01-01"),
                "old",
                Some("2026-12-31"),
                "STOCK",
                "STOCK",
            ),
            key(
                Some("2026-06-01"),
                "new",
                Some("2026-11-01"),
                "STOCK",
                "STOCK",
            ),
        ];
        order(Way::Fefo, &mut rows);
        assert_eq!(rows[0].lot_id.as_deref(), Some("new"));
    }

    #[test]
    fn fifo_takes_the_lot_that_was_opened_first_even_when_it_expires_later() {
        let mut rows = vec![
            key(
                Some("2026-06-01"),
                "new",
                Some("2026-11-01"),
                "STOCK",
                "STOCK",
            ),
            key(
                Some("2026-01-01"),
                "old",
                Some("2026-12-31"),
                "STOCK",
                "STOCK",
            ),
        ];
        order(Way::Fifo, &mut rows);
        assert_eq!(rows[0].lot_id.as_deref(), Some("old"));
    }

    #[test]
    fn closest_takes_the_nearer_path_even_when_that_lot_expires_later() {
        let mut rows = vec![
            key(
                Some("2026-01-01"),
                "far",
                Some("2026-11-01"),
                "Z",
                "STOCK / Z",
            ),
            key(
                Some("2026-06-01"),
                "near",
                Some("2026-12-31"),
                "A",
                "STOCK / A",
            ),
        ];
        order(Way::Closest, &mut rows);
        assert_eq!(rows[0].place, "A");
    }

    #[test]
    fn no_strategy_keeps_the_soonest_expiry_first() {
        let mut rows = vec![
            key(
                Some("2026-01-01"),
                "old",
                Some("2026-12-31"),
                "STOCK",
                "STOCK",
            ),
            key(
                Some("2026-06-01"),
                "new",
                Some("2026-11-01"),
                "STOCK",
                "STOCK",
            ),
        ];
        order(Way::Keep, &mut rows);
        assert_eq!(rows[0].lot_id.as_deref(), Some("new"));
    }

    #[test]
    fn a_mix_of_strategies_keeps_todays_order() {
        assert_eq!(agreed([Some("fifo"), Some("fefo")].into_iter()), Way::Keep);
        assert_eq!(agreed([Some("fefo"), Some("fefo")].into_iter()), Way::Fefo);
        assert_eq!(agreed([None, None].into_iter()), Way::Keep);
    }
}
