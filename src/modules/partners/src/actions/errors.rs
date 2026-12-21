//! Partner refusals translated into the module's own language.

use xlarge_platform::db::Handle;
use xlarge_platform::error::AppError;

use super::records::get;

/// The unique index the schema defines. Named here so that renaming it in
/// `schema.surql` without renaming it here is a failing test, not a surprise
/// in production.
const CODE_INDEX: &str = "partner_code_unique";

/// An update that changed nothing: say whether the record is missing or the
/// caller's copy is stale.
pub(super) async fn why_no_row(handle: &Handle, id: &str) -> AppError {
    match get(handle, id).await {
        Ok(_) => AppError::conflict("partners.stale").on_field("version"),
        Err(err) => err,
    }
}

/// Turn a database refusal into this module's language. The platform already
/// recognises the shape; only the module knows what its own index means.
pub(super) fn translate(err: surrealdb::Error) -> AppError {
    let mapped = AppError::from(err);
    if mapped.code == "db.duplicate" {
        return match mapped.params.get("index").map(String::as_str) {
            Some(CODE_INDEX) => AppError::conflict("partners.code_taken").on_field("code"),
            Some("partner_gln") => AppError::conflict("partners.gln_taken").on_field("gln"),
            Some(index)
                if index == "partner_tax_number" || index.ends_with(".partner_tax_number") =>
            {
                AppError::conflict("partners.tax_number_taken").on_field("taxNumber")
            }
            _ => mapped,
        };
    }
    mapped
}
