use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

// ─────────────────────────────── the seed ────────────────────────────

/// What a workspace starts with: the alert that a reading in force has run
/// past its due day, once per reading, for the managers. The bell announces
/// the rule; the lock is what enforces it.
pub async fn seed(handle: &Handle) -> Result<usize> {
    xlarge_platform::notify::put_rule(
        handle,
        xlarge_platform::notify::NewRule {
            key: "calibration.overdue".into(),
            name: "Calibration overdue".into(),
            query: "SELECT record::id(current) AS id, equipment.code AS equipment, \
                    current.due_on AS dueOn FROM calibration \
                    WHERE state = 'active' AND current != NONE \
                    AND current.outcome = 'pass' AND current.due_on < $today"
                .into(),
            code: "calibration.alert.overdue".into(),
            level: Some(xlarge_platform::notify::Level::Warning),
            role: Some(xlarge_platform::identity::Role::Manager),
            link: Some("screen:calibration.list".into()),
        },
    )
    .await?;
    Ok(1)
}

/// The warning a week before a reading in force runs out, so the instrument is
/// calibrated before the lock stops the bench — once per reading, for the
/// managers.
pub async fn seed_due_soon(handle: &Handle) -> Result<usize> {
    xlarge_platform::notify::ensure_rule(
        handle,
        xlarge_platform::notify::NewRule {
            key: "calibration.due_soon".into(),
            name: "Calibration due within a week".into(),
            query: "SELECT record::id(current) AS id, equipment.code AS equipment, \
                    current.due_on AS dueOn FROM calibration \
                    WHERE state = 'active' AND current != NONE \
                    AND current.outcome = 'pass' AND current.due_on >= $today \
                    AND current.due_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 7d, '%Y-%m-%d')"
                .into(),
            code: "calibration.alert.due_soon".into(),
            level: Some(xlarge_platform::notify::Level::Info),
            role: Some(xlarge_platform::identity::Role::Manager),
            link: Some("screen:calibration.due".into()),
        },
    )
    .await?;
    Ok(1)
}
