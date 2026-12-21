//! What another module may ask of this one, without reading its table
//! (contract rule 10): a vehicle names the asset it is, by its code.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// An asset, as much of it as another module shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct AssetRef {
    pub id: String,
    pub code: String,
    pub name: String,
    pub state: String,
}

const REF_FIELDS: &str = "record::id(id) AS id, code, name, state";

/// The asset a code names, however it is written.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<AssetRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM fixed_asset WHERE code_key = fn::fold_key($code){READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("code", code.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<AssetRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The asset with this id.
pub async fn by_id(handle: &Handle, id: &str) -> Result<Option<AssetRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM type::record('fixed_asset', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<AssetRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}
