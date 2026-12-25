use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Settings, SettingsChange};

use super::STALE;

// ───────────────────────────── settings ─────────────────────────────

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let mut found = handle
        .conn()
        .query(
            "SELECT portal_on, cancel_hours, version FROM type::record('appointment_settings', 'the')",
        )
        .await
        .map_err(AppError::from)?;
    let row: Option<Settings> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or(Settings {
        portal_on: false,
        cancel_hours: 24,
        version: 0,
    }))
}

/// Booking in the portal turned on or off, and the hours before a customer
/// may still cancel: the owner's alone.
pub async fn set_settings(ctx: &Ctx, change: SettingsChange) -> Result<Settings> {
    if ctx.role() != xlarge_platform::identity::Role::Owner {
        return Err(AppError::forbidden("appointment.owner_sets_this"));
    }
    if change
        .cancel_hours
        .is_some_and(|hours| !(0..=720).contains(&hours))
    {
        return Err(AppError::new("appointment.bad_hours").on_field("cancelHours"));
    }
    let guarded = if change.version == 0 {
        ctx.handle().guarded(format!(
            "IF record::exists(type::record('appointment_settings', 'the')) {{ THROW '{STALE}' }};
             CREATE type::record('appointment_settings', 'the') SET
                 portal_on = $on ?? false, cancel_hours = $hours ?? 24;"
        ))
    } else {
        ctx.handle().guarded(format!(
            "LET $done = (UPDATE type::record('appointment_settings', 'the')
                 SET portal_on = $on ?? portal_on, cancel_hours = $hours ?? cancel_hours,
                     version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
    };
    guarded
        .bind("on", change.portal_on)
        .bind("hours", change.cancel_hours)
        .bind("version", change.version)
        .run()
        .await?;
    settings(ctx.handle()).await
}
