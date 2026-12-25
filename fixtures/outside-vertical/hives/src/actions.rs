//! What a caller may do with a hive: list them, and weigh one.

use std::str::FromStr;

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{Hive, NewWeight, Weigh, Weight};

const FIELDS: &str = "record::id(id) AS id, name, version";

/// A hive, with the key its scale sends with, if it has one.
pub async fn create(handle: &Handle, name: &str, scale_key: Option<&str>) -> Result<Hive> {
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('hive', $id) SET name = $name, scale_key = $scale_key RETURN {FIELDS}"
        ))
        .bind(("id", ids::new_id()))
        .bind(("name", name.trim().to_string()))
        .bind(("scale_key", scale_key.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let row: Option<Hive> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("hives.not_created"))
}

/// One hive by id, or `hives.not_found`.
pub async fn get(handle: &Handle, id: &str) -> Result<Hive> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('hive', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Hive> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("hives.not_found"))
}

/// The hive whose scale sends with this key, if any.
pub async fn of_scale(handle: &Handle, key: &str) -> Result<Option<Hive>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM hive WHERE scale_key = $key ORDER BY id LIMIT 1"
        ))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Hive> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// What became of one weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    Kept,
    /// The hive already has a weight at that time.
    Duplicate,
}

/// Keep one weight for a hive. A weight that is not a decimal number of
/// kilograms and an RFC 3339 time is `hives.not_a_weight`.
pub async fn record(handle: &Handle, hive: &str, weight: &NewWeight) -> Result<Recorded> {
    let at = chrono::DateTime::parse_from_rfc3339(weight.at.trim())
        .map_err(|_| AppError::new("hives.not_a_weight").on_field("at"))?
        .with_timezone(&chrono::Utc);
    let kilograms = rust_decimal::Decimal::from_str(weight.kilograms.trim())
        .ok()
        .filter(|kilograms| kilograms.is_sign_positive())
        .ok_or_else(|| AppError::new("hives.not_a_weight").on_field("kilograms"))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE id FROM hive_weight
             WHERE hive = type::record('hive', $hive) AND at = <datetime> $at ORDER BY id LIMIT 1",
        )
        .bind(("hive", hive.to_string()))
        .bind(("at", at.to_rfc3339()))
        .await
        .map_err(AppError::from)?;
    let already: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if !already.is_empty() {
        return Ok(Recorded::Duplicate);
    }
    handle
        .conn()
        .query(
            "CREATE hive_weight SET hive = type::record('hive', $hive),
                 at = <datetime> $at, kilograms = <decimal> $kilograms",
        )
        .bind(("hive", hive.to_string()))
        .bind(("at", at.to_rfc3339()))
        .bind(("kilograms", kilograms.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(Recorded::Kept)
}

/// The hive's last weight, if it was ever weighed.
pub async fn last_weight(handle: &Handle, hive: &str) -> Result<Option<Weight>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(hive) AS hive, <string> at AS at, <string> kilograms AS kilograms
             FROM hive_weight WHERE hive = type::record('hive', $hive)
             ORDER BY at DESC LIMIT 1",
        )
        .bind(("hive", hive.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Weight> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

pub async fn list(handle: &Handle, page: Page) -> Result<Listing<Hive>> {
    let filter: &[&str] = &[];
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "hive",
            fields: FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter,
        },
        &page,
        vec![],
        |row: &Hive| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

/// The starting data: one hive, with no scale yet.
pub async fn seed(handle: &Handle) -> Result<usize> {
    create(handle, "Hive 1", None).await?;
    Ok(1)
}

pub const SUBJECTS: &[SubjectDef] = &[SubjectDef {
    action: "hives.weigh",
    kind: "hive",
    id: "hive",
}];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "hives.list",
            permission: "hives.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of hives",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let listing = list(ctx.handle(), page).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "hives.weigh",
            permission: "hives.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Keep one weight of a hive",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let weigh: Weigh =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    get(ctx.handle(), &weigh.hive).await?;
                    let recorded = record(ctx.handle(), &weigh.hive, &weigh.weight).await?;
                    Ok(serde_json::json!({
                        "hive": weigh.hive,
                        "duplicate": recorded == Recorded::Duplicate,
                    }))
                })
            },
        },
    ]
}
