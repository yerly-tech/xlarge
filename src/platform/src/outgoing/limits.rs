use super::*;

/// A limit set by whoever runs the server, if any.
fn limit(variable: &str) -> Option<i64> {
    std::env::var(variable)
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|cap| *cap >= 0)
}

/// The limits this pass works to.
#[derive(Debug, Clone, Copy, Default)]
pub struct Limits {
    pub per_hour: Option<i64>,
    pub per_month: Option<i64>,
    pub per_day: Option<i64>,
}

impl Limits {
    pub fn from_environment() -> Self {
        Self {
            per_hour: limit(PER_HOUR),
            per_month: limit(PER_MONTH),
            per_day: limit(PER_DAY),
        }
    }
}

pub(super) fn hour_key(now: DateTime<Utc>) -> String {
    format!("h{}", now.format("%Y%m%d%H"))
}

pub(super) fn month_key(now: DateTime<Utc>) -> String {
    format!("m{}", now.format("%Y%m"))
}

pub(super) fn day_key(now: DateTime<Utc>) -> String {
    format!("d{}", now.format("%Y%m%d"))
}

pub(super) fn next_hour(now: DateTime<Utc>) -> DateTime<Utc> {
    let start = now
        .with_minute(0)
        .and_then(|at| at.with_second(0))
        .and_then(|at| at.with_nanosecond(0))
        .unwrap_or(now);
    start + Duration::hours(1)
}

pub(super) fn next_day(now: DateTime<Utc>) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .single()
        .unwrap_or(now)
        + Duration::days(1)
}

pub(super) fn next_month(now: DateTime<Utc>) -> DateTime<Utc> {
    let (year, month) = if now.month() == 12 {
        (now.year() + 1, 1)
    } else {
        (now.year(), now.month() + 1)
    };
    Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0)
        .single()
        .unwrap_or(now + Duration::days(31))
}

/// The two counts, each a table of its own, named here and never passed in.
#[derive(Debug, Clone, Copy)]
pub(super) enum Count {
    /// A workspace's hour and month.
    Workspace,
    /// The server's day, in the platform's database.
    Server,
}

impl Count {
    fn table(self) -> &'static str {
        match self {
            Count::Workspace => "mail_count",
            Count::Server => "mail_day",
        }
    }

    /// The row is born at nought, and one statement adds one only below the
    /// cap: two workers racing for the last one write the same row, so one of
    /// them finds it full.
    fn take(self) -> &'static str {
        match self {
            Count::Workspace => {
                "INSERT IGNORE INTO mail_count { id: type::record('mail_count', $key), sent: 0 };
                 UPDATE type::record('mail_count', $key) SET sent += 1 WHERE sent < $cap
                     RETURN VALUE sent;"
            }
            Count::Server => {
                "INSERT IGNORE INTO mail_day { id: type::record('mail_day', $key), sent: 0 };
                 UPDATE type::record('mail_day', $key) SET sent += 1 WHERE sent < $cap
                     RETURN VALUE sent;"
            }
        }
    }
}

/// Take one from a count, if there is room under `cap`.
pub(super) async fn take_one(handle: &Handle, count: Count, key: &str, cap: i64) -> Result<bool> {
    let statement: &'static str = count.take();
    let mut response = handle
        .guarded(statement)
        .bind("key", key)
        .bind("cap", cap)
        .run()
        .await?;
    let taken: Vec<i64> = response.take(1)?;
    Ok(!taken.is_empty())
}

/// Give one back: a try that never reached the mail server spent nothing.
pub(super) async fn give_back(handle: &Handle, count: Count, key: &str) -> Result<()> {
    handle
        .guarded("UPDATE type::record($table, $key) SET sent -= 1 WHERE sent > 0;")
        .bind("table", count.table())
        .bind("key", key)
        .run()
        .await?;
    Ok(())
}

/// How many went in the count named, nought when none did.
async fn counted(handle: &Handle, count: Count, key: &str) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE sent FROM type::record($table, $key)")
        .bind(("table", count.table()))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    let sent: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(sent.first().copied().unwrap_or(0))
}

/// Where a workspace stands against its limits, for the Sent mail screen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Standing {
    pub this_hour: i64,
    pub per_hour: Option<i64>,
    pub this_month: i64,
    pub per_month: Option<i64>,
}

pub async fn standing(handle: &Handle, limits: Limits, now: DateTime<Utc>) -> Result<Standing> {
    Ok(Standing {
        this_hour: counted(handle, Count::Workspace, &hour_key(now)).await?,
        per_hour: limits.per_hour,
        this_month: counted(handle, Count::Workspace, &month_key(now)).await?,
        per_month: limits.per_month,
    })
}
