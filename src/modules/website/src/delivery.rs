//! Delivery methods for the shop (spec 179, gap B17).
//!
//! A method has fee rules: a flat fee, bands by weight in grams, or bands by
//! amount in whole minor units of the workspace's currency. The product page shows the published ones. Nothing here
//! places an order, takes a payment, or calls a carrier.

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{DeliveryBand, DeliveryChange, DeliveryMethod, NewDelivery};

const MOST_BANDS: usize = 20;
const MOST_TEXT: usize = 200;

const METHOD_FIELDS: &str = "record::id(id) AS id, name, region, published, archived, version";

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct MethodRow {
    id: String,
    name: String,
    region: Option<String>,
    published: bool,
    archived: bool,
    version: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct BandRow {
    kind: String,
    from_value: i64,
    fee_kurus: i64,
}

/// Add a method. It stays unpublished until an update says so.
pub async fn create(handle: &Handle, input: NewDelivery) -> Result<DeliveryMethod> {
    let name = named(&input.name)?;
    let region = region_of(input.region)?;
    check_bands(&input.bands)?;
    let id = ids::new_id();
    handle
        .conn()
        .query("CREATE type::record('delivery_method', $id) SET name = $name, region = $region")
        .bind(("id", id.clone()))
        .bind(("name", name))
        .bind(("region", region))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    write_bands(handle, &id, &input.bands).await?;
    get(handle, &id).await
}

/// The method and its rules, in the order they were written.
pub async fn get(handle: &Handle, id: &str) -> Result<DeliveryMethod> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {METHOD_FIELDS} FROM type::record('delivery_method', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<MethodRow> = response.take(0).map_err(AppError::from)?;
    let Some(row) = row else {
        return Err(AppError::not_found("website.not_found"));
    };
    let bands = bands_of(handle, id).await?;
    Ok(method_of(row, bands))
}

/// Change a method at the version the caller read. Mentioned rules replace
/// the ones stored. A stale version writes nothing.
pub async fn update(handle: &Handle, id: &str, change: DeliveryChange) -> Result<DeliveryMethod> {
    if let Some(bands) = &change.bands {
        check_bands(bands)?;
    }
    let name = change.name.as_deref().map(named).transpose()?;
    let region = match change.region.clone() {
        Some(value) => Some(region_of(value)?),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('delivery_method', $id)
             SET name = IF $set_name THEN $name ELSE name END,
                 region = IF $set_region = false THEN region ELSE $region END,
                 published = IF $set_published THEN $published ELSE published END,
                 archived = IF $set_archived THEN $archived ELSE archived END,
                 version = version + 1
             WHERE version = $version
             RETURN {METHOD_FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", change.version))
        .bind(("set_name", name.is_some()))
        .bind(("name", name.unwrap_or_default()))
        .bind(("set_region", region.is_some()))
        .bind(("region", region.unwrap_or_default()))
        .bind(("set_published", change.published.is_some()))
        .bind(("published", change.published.unwrap_or(false)))
        .bind(("set_archived", change.archived.is_some()))
        .bind(("archived", change.archived.unwrap_or(false)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<MethodRow> = response.take(0).map_err(AppError::from)?;
    if rows.is_empty() {
        return Err(AppError::new("website.stale")
            .with("id", id)
            .on_field("version"));
    }
    if let Some(bands) = change.bands {
        write_bands(handle, id, &bands).await?;
    }
    get(handle, id).await
}

/// Published methods, for the product page. A draft or an archived one is absent.
pub async fn public_rules(handle: &Handle) -> Result<Vec<DeliveryMethod>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM delivery_method
             WHERE published = true AND archived = false
             ORDER BY name",
        )
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut methods = Vec::with_capacity(ids.len());
    for id in ids {
        methods.push(get(handle, &id).await?);
    }
    Ok(methods)
}

fn method_of(row: MethodRow, bands: Vec<DeliveryBand>) -> DeliveryMethod {
    DeliveryMethod {
        id: row.id,
        name: row.name,
        region: row.region,
        published: row.published,
        archived: row.archived,
        version: row.version,
        bands,
    }
}

async fn bands_of(handle: &Handle, id: &str) -> Result<Vec<DeliveryBand>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT kind, from_value, fee_kurus FROM delivery_band
             WHERE method = type::record('delivery_method', $id)
             ORDER BY position",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<BandRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| DeliveryBand {
            kind: row.kind,
            from_value: row.from_value,
            fee_kurus: row.fee_kurus,
        })
        .collect())
}

async fn write_bands(handle: &Handle, id: &str, bands: &[DeliveryBand]) -> Result<()> {
    handle
        .conn()
        .query("DELETE delivery_band WHERE method = type::record('delivery_method', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    for (position, band) in bands.iter().enumerate() {
        handle
            .conn()
            .query(
                "CREATE delivery_band SET
                     method = type::record('delivery_method', $id),
                     position = $position,
                     kind = $kind,
                     from_value = $from,
                     fee_kurus = $fee",
            )
            .bind(("id", id.to_string()))
            .bind(("position", position as i64))
            .bind(("kind", band.kind.clone()))
            .bind(("from", band.from_value))
            .bind(("fee", band.fee_kurus))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}

fn named(raw: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Err(AppError::new("website.blank").on_field("name"));
    }
    if text.chars().count() > MOST_TEXT {
        return Err(AppError::new("website.too_long").on_field("name"));
    }
    Ok(text)
}

fn region_of(raw: Option<String>) -> Result<Option<String>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let text = raw.trim().to_string();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > MOST_TEXT {
        return Err(AppError::new("website.too_long").on_field("region"));
    }
    Ok(Some(text))
}

/// Kilograms to whole grams. The same rounding a carrier uses for a weight
/// band (`stock` `grams_of`): times 1000, half away from zero. An exact
/// number of grams stays exact, so 6 kg is 6000 g and not 6.
pub fn grams_of(kilograms: Decimal) -> Result<i64> {
    if kilograms.is_sign_negative() {
        return Err(AppError::new("website.cart.too_much"));
    }
    let grams = (kilograms * Decimal::from(1000))
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    grams
        .to_i64()
        .ok_or_else(|| AppError::new("website.cart.too_much"))
}

/// The fee for one cart, in whole kuruş. Amount wins when any amount band is
/// reached (a fee of zero is free), then weight, then flat. Within a kind,
/// the greatest `from_value` still at or under the measure is the fee. No
/// matching band is `website.delivery.no_fee`.
pub fn charge(bands: &[DeliveryBand], weight_grams: i64, goods_kurus: i64) -> Result<i64> {
    if let Some(fee) = band_fee(bands, "amount", goods_kurus) {
        return Ok(fee);
    }
    if let Some(fee) = band_fee(bands, "weight", weight_grams) {
        return Ok(fee);
    }
    if let Some(fee) = band_fee(bands, "flat", 0) {
        return Ok(fee);
    }
    Err(AppError::new("website.delivery.no_fee").on_field("method"))
}

fn band_fee(bands: &[DeliveryBand], kind: &str, measure: i64) -> Option<i64> {
    bands
        .iter()
        .filter(|band| band.kind == kind && band.from_value <= measure)
        .max_by_key(|band| band.from_value)
        .map(|band| band.fee_kurus)
}

fn check_bands(bands: &[DeliveryBand]) -> Result<()> {
    if bands.is_empty() || bands.len() > MOST_BANDS {
        return Err(AppError::new("website.delivery.bad_rule").on_field("bands"));
    }
    for band in bands {
        if !matches!(band.kind.as_str(), "flat" | "weight" | "amount") {
            return Err(AppError::new("website.delivery.bad_rule").on_field("kind"));
        }
        if band.fee_kurus < 0 || band.from_value < 0 {
            return Err(AppError::new("website.delivery.bad_rule").on_field("fee"));
        }
        if band.kind == "flat" && band.from_value != 0 {
            return Err(AppError::new("website.delivery.bad_rule").on_field("from"));
        }
    }
    Ok(())
}
