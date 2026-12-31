//! What a caller may do with calibration: ask the gate, put an instrument
//! under control, record a reading, correct one, and retire a programme.

use chrono::NaiveDate;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

const PROGRAMME_FIELDS: &str = "record::id(id) AS id, equipment.code AS equipment, \
     equipment.name AS equipment_name, interval_days, state, note, \
     IF current = NONE THEN NONE ELSE record::id(current) END AS record, \
     current.outcome AS outcome, current.calibrated_on AS calibrated_on, \
     current.due_on AS due_on, '' AS status, created_at, version";

const READING_FIELDS: &str = "record::id(id) AS id, record::id(calibration) AS calibration, \
     calibrated_on, due_on, outcome, certificate_no, note, recorded_on, revision, \
     IF revises = NONE THEN NONE ELSE record::id(revises) END AS revises, reason, created_at";

/// A programme belongs to the company of its instrument (specs 189 and 199).
/// The core's own predicate, read through the link. A caller binds `$xl_open`
/// and `$xl_companies`, and reads on the editor connection: a company session
/// does not see another company's instrument, so there its company is empty and
/// would be taken for the workspace's first one.
pub(crate) const THROUGH_INSTRUMENT: &str = "($xl_open = true OR record::id(equipment.company ?? type::record('company', 'the')) IN $xl_companies)";

/// What a person types into a list of instruments: the code or the name.
pub(crate) const MATCHES_INSTRUMENT: &str = "(fn::fold_key(equipment.code) CONTAINS fn::fold_key($query) \
      OR fn::fold_key(equipment.name) CONTAINS fn::fold_key($query))";

/// The company rule for a reading, which belongs to its programme.
pub(crate) const THROUGH_PROGRAMME: &str = "($xl_open = true OR record::id(calibration.equipment.company ?? type::record('company', 'the')) IN $xl_companies)";

// ─────────────────────────────── days ────────────────────────────────

fn day(text: &str, field: &'static str) -> Result<String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("calibration.not_a_day").on_field(field))
}

/// The calibration day plus the programme's interval (docs/invariants.md 792).
fn due_after(calibrated_on: &str, interval_days: i64) -> Result<String> {
    let start = NaiveDate::parse_from_str(calibrated_on, "%Y-%m-%d")
        .map_err(|_| AppError::new("calibration.not_a_day").on_field("calibratedOn"))?;
    start
        .checked_add_signed(chrono::TimeDelta::days(interval_days))
        .map(|day| day.format("%Y-%m-%d").to_string())
        .ok_or_else(|| AppError::new("calibration.interval_not_positive").on_field("intervalDays"))
}

fn positive(days: i64) -> Result<i64> {
    if days > 0 {
        Ok(days)
    } else {
        Err(AppError::new("calibration.interval_not_positive").on_field("intervalDays"))
    }
}

async fn touched(committed: xlarge_platform::db::Guarded<'_>) -> Result<bool> {
    let mut committed = committed.run().await?;
    let ids: Vec<String> = committed.answer()?;
    Ok(!ids.is_empty())
}

/// The instrument a code names, through equipment's published door.
async fn instrument(
    handle: &Handle,
    code: &str,
) -> Result<xlarge_module_equipment::published::EquipmentRef> {
    xlarge_module_equipment::published::by_code(handle, code)
        .await?
        .ok_or_else(|| {
            AppError::new("calibration.no_such_equipment")
                .with("code", code)
                .on_field("equipment")
        })
}

mod doors;
mod gate;
mod overview;
mod programmes;
mod readings;
mod seed;

pub use doors::{SUBJECTS, definitions};
pub use gate::{lock_status, status_word, usable};
pub use overview::{DUE_SOON_DAYS, figures, overview};
pub use programmes::{due, enrol, get, list, retire, update};
pub use readings::{reading, readings, record, reissue};
pub use seed::{seed, seed_due_soon, upgrade_overdue};

use xlarge_platform::registry::WriteCompany;

/// A programme and its readings follow the instrument, which these two name by
/// its code.
const WRITE_COMPANIES: &[WriteCompany] = &[
    by_instrument("calibration.enrol"),
    by_instrument("calibration.record"),
];

const fn by_instrument(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["equipment"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let code: String = xlarge_platform::wire::read(input["equipment"].clone())?;
                Ok(Some(instrument(ctx.handle(), &code).await?.company))
            })
        },
    }
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            ("calibration.reissue", "record", "calibration_record"),
            ("calibration.update", "id", "calibration"),
        ],
        current: &[],
    };
