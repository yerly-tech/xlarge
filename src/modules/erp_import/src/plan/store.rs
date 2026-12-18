use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The hash a second load compares. The lines are the values, never stored
/// beside the link as themselves.
pub(crate) fn fingerprint(pairs: &[(&str, &str)]) -> String {
    let mut text = String::new();
    for (key, value) in pairs {
        text.push_str(key);
        text.push('=');
        text.push_str(value);
        text.push('\n');
    }
    xlarge_platform::identity::digest_of(&text)
}

/// The record a previous commit stored for this External ID.
pub(crate) async fn linked(
    handle: &Handle,
    kind: &str,
    external_id: &str,
) -> Result<Option<String>> {
    let found: Option<String> = handle
        .conn()
        .query(
            "SELECT VALUE record_id FROM ONLY erp_import_link
             WHERE kind = $kind AND external_id = $external_id",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found)
}

pub(crate) async fn remembered(
    handle: &Handle,
    kind: &str,
    external_id: &str,
) -> Result<Option<String>> {
    let found: Option<String> = handle
        .conn()
        .query(
            "SELECT VALUE fingerprint FROM ONLY erp_import_link
             WHERE kind = $kind AND external_id = $external_id",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found)
}

pub(super) async fn is_email(handle: &Handle, email: &str) -> Result<bool> {
    // The partner table's own check (`string::is_email`), so a dry run refuses
    // the address the write would refuse and no second rule grows beside it.
    let mut response = handle
        .conn()
        .query("RETURN string::is_email($email)")
        .bind(("email", email.to_string()))
        .await
        .map_err(AppError::from)?;
    let ok: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(ok.unwrap_or(false))
}

pub(super) async fn fold_key(handle: &Handle, text: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("RETURN fn::fold_key($text)")
        .bind(("text", text.to_string()))
        .await
        .map_err(AppError::from)?;
    let folded: Option<String> = response.take(0).map_err(AppError::from)?;
    folded.ok_or_else(|| AppError::internal("action.bad_output"))
}
