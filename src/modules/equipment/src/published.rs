//! What another module may ask of this one, without reading its table.
//!
//! Contract rule 10: calibration names an instrument by the code painted on
//! it, and this is where that code is turned into the instrument — here, the
//! one register of instruments (`equipment_is_the_only_register_of_an_instrument`).
//! Absent is `None`, never a refusal: the caller names its own.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The host supplies the ids already kept at a work centre. The register
/// never needs to read a manufacturing table.
pub type KeptAt = for<'a> fn(
    &'a xlarge_platform::context::Ctx,
    &'a str,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Option<Vec<String>>>> + Send + 'a>,
>;

pub(crate) static KEPT_AT: std::sync::OnceLock<KeptAt> = std::sync::OnceLock::new();

pub fn wire_kept_at(read: KeptAt) {
    let _ = KEPT_AT.set(read);
}

/// Work centres can keep archived instruments. Mark them wherever the
/// centre shows a name and leave the code used to select them intact.
pub fn centre_label(ctx: &xlarge_platform::context::Ctx, name: String, archived: bool) -> String {
    if !archived {
        return name;
    }
    let label = xlarge_platform::i18n::say_from(
        crate::dictionary,
        ctx.language(),
        "equipment.archived.true",
        &[],
    );
    format!("{name} ({label})")
}

/// An instrument, as much of it as another module needs to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct EquipmentRef {
    pub id: String,
    pub company: String,
    pub code: String,
    pub name: String,
    pub archived: bool,
    /// The asset this one is part of, by id.
    pub parent: Option<String>,
}

const REF_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, code, name, archived, \
     IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent";

/// The instrument a code names, whatever case it was typed in, archived ones
/// too.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<EquipmentRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM equipment WHERE code_key = fn::fold_key($code) {} ORDER BY id LIMIT 1",
            READ_AND
        ))
        .bind(("code", code.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<EquipmentRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The instruments the codes name, in one read, whatever case they were typed
/// in. A code that names nothing is absent, as `by_code` returns none for it.
pub async fn by_codes(handle: &Handle, codes: &[String]) -> Result<Vec<EquipmentRef>> {
    if codes.is_empty() {
        return Ok(Vec::new());
    }
    let (open, companies) = company::bound(handle);
    // The keys are worked out once. Inside the WHERE they were worked out
    // again for every instrument on file, which took hours for ten thousand.
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $keys = $codes.map(|$code| fn::fold_key($code));
             SELECT {REF_FIELDS} FROM equipment WHERE code_key IN $keys {}",
            READ_AND
        ))
        .bind(("codes", codes.to_vec()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(1).map_err(AppError::from)
}

/// The instrument an id names.
pub async fn by_id(handle: &Handle, id: &str) -> Result<Option<EquipmentRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM type::record('equipment', $id) WHERE {}",
            READ_IN
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<EquipmentRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// A live booking, as much of it as another module needs to judge it: which
/// instrument, for what, and from when until when (spec 034).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct BookedSlot {
    pub id: String,
    /// The instrument's id and its code.
    pub equipment_id: String,
    pub code: String,
    pub purpose: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub ends_at: chrono::DateTime<chrono::Utc>,
}

/// The live bookings that have not ended by `from` and begin before `until`,
/// the soonest first, two hundred at most: calibration warns of a due day
/// that falls inside one.
pub async fn coming_bookings(
    handle: &Handle,
    from: chrono::DateTime<chrono::Utc>,
    until: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<BookedSlot>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(equipment) AS equipment_id,
                    equipment.code AS code, purpose, starts_at, ends_at
             FROM equipment_booking
             WHERE state = 'booked' AND ends_at > type::datetime($from)
                   AND starts_ns < time::nano(type::datetime($until)) {}
             ORDER BY starts_at LIMIT 200",
            READ_AND
        ))
        .bind(("from", from.to_rfc3339()))
        .bind(("until", until.to_rfc3339()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
