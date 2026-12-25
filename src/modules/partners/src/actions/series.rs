//! The series partner codes are taken from.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The series partner codes are taken from: `C-000001`, for ever.
const CODES: &str = "partners.code";

/// The next code for this tenant, from the workspace's number series rather
/// than from counting rows — counting is what gives two callers the same
/// number.
///
/// A series and not a database `SEQUENCE`, which is what this used before: a
/// sequence's position does not travel in a takeout, so a restored workspace
/// started again from `C-000001` and refused its first new customer once per
/// thousand it already had (phase 2's audit). A series is a row of the
/// workspace, and it comes back with the rest. The first time one is made for
/// a workspace that already has partners, it starts where their codes end.
pub(super) async fn next_code(handle: &Handle) -> Result<String> {
    let series = xlarge_platform::series::ensure(
        handle,
        xlarge_platform::series::NewSeries {
            key: CODES.into(),
            prefix: "C-".into(),
            padding: 6,
            reset: xlarge_platform::series::Reset::Never,
            show_period: false,
        },
    )
    .await?;
    if series.next == 0 {
        let mut response = handle
            .conn()
            .query("SELECT VALUE code FROM partner WHERE string::starts_with(code, 'C-')")
            .await
            .map_err(AppError::from)?;
        let codes: Vec<String> = response.take(0).map_err(AppError::from)?;
        let highest = codes
            .iter()
            .filter_map(|code| code.strip_prefix("C-")?.parse::<i64>().ok())
            .max()
            .unwrap_or(0);
        xlarge_platform::series::advance_to(handle, CODES, highest).await?;
    }
    // A code somebody typed — a laboratory bringing its own customer numbers —
    // can be one the sequence reaches later, and then a person who typed no
    // code at all would be refused for a clash they did not make. So a taken
    // number is passed over. Bounded, because a gap of more than this many
    // typed numbers in a row is a workspace that numbers its own.
    for _ in 0..1000 {
        let code = xlarge_platform::series::next(handle, CODES, "UTC").await?;
        let taken: Vec<i64> = handle
            .conn()
            .query("SELECT VALUE count() FROM partner WHERE code = $code GROUP ALL")
            .bind(("code", code.clone()))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        if taken.first().copied().unwrap_or_default() == 0 {
            return Ok(code);
        }
    }
    Err(AppError::conflict("partners.codes_taken").on_field("code"))
}
