//! Numbers people read out loud.
//!
//! An invoice number, a sample code, a job reference. They have to be unique,
//! they usually have to have no gaps, and the shape of them is a decision a
//! customer makes rather than a programmer. The previous system counted the
//! rows in a table to find the next one, which is right exactly until two
//! people click at the same moment.
//!
//! Here the number is taken in one transaction. Two callers arriving together get
//! two numbers, in some order, and neither gets the other's.
//!
//! A write that must leave no hole takes its number in its own transaction:
//! `taking` is the SurrealQL that does it, `period_now` says which period, and
//! `hold` keeps this process's writers to one at a time while it runs. A number
//! taken by `next` and then refused by the write it was for is gone.
//!
//! It is text the caller puts in its body rather than a database function
//! because the platform's functions write nothing: an alert rule a manager
//! writes may call any of them, and one that took a number every five minutes
//! would leave a hole every five minutes.

use chrono::{DateTime, Datelike, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reset {
    /// The count goes on for ever.
    Never,
    /// It starts again on the first of January.
    Yearly,
    /// It starts again on the first of the month.
    Monthly,
}

impl Reset {
    pub fn as_str(self) -> &'static str {
        match self {
            Reset::Never => "never",
            Reset::Yearly => "yearly",
            Reset::Monthly => "monthly",
        }
    }

    /// The period a moment belongs to, as the product writes it. An empty
    /// string for a count that never restarts, so the comparison is the same
    /// one in every case.
    pub fn period_of(self, at: DateTime<Utc>, timezone: &str) -> String {
        let local = in_timezone(at, timezone);
        match self {
            Reset::Never => String::new(),
            Reset::Yearly => format!("{:04}", local.0),
            Reset::Monthly => format!("{:04}-{:02}", local.0, local.1),
        }
    }
}

impl std::str::FromStr for Reset {
    type Err = AppError;

    fn from_str(raw: &str) -> Result<Self> {
        match raw {
            "never" => Ok(Reset::Never),
            "yearly" => Ok(Reset::Yearly),
            "monthly" => Ok(Reset::Monthly),
            other => Err(AppError::new("series.unknown_reset")
                .with("reset", other)
                .on_field("reset")),
        }
    }
}

/// A year and a month in the tenant's own time.
///
/// The turn of the year happens where the tenant is, not where the server is:
/// an invoice raised at nine in the evening on the thirty-first of December in
/// Istanbul belongs to that year, whatever a machine in another country thinks.
/// A name nobody recognises falls back to UTC and says so in the log, rather
/// than quietly counting a tenant's year in the wrong place.
fn in_timezone(at: DateTime<Utc>, timezone: &str) -> (i32, u32) {
    let zone: chrono_tz::Tz = match timezone.parse() {
        Ok(zone) => zone,
        Err(_) => {
            tracing::warn!(timezone, "no such timezone; counting this period in UTC");
            chrono_tz::UTC
        }
    };
    let local = at.with_timezone(&zone);
    (local.year(), local.month())
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Series {
    pub key: String,
    pub prefix: String,
    pub padding: i64,
    pub reset: String,
    pub show_period: bool,
    pub period: String,
    pub next: i64,
}

impl Series {
    pub fn reset(&self) -> Result<Reset> {
        self.reset.parse()
    }

    /// How a number of this series looks, given its count and its period.
    pub fn format(&self, number: i64, period: &str) -> String {
        let digits = if self.padding <= 0 {
            number.to_string()
        } else {
            format!("{:0width$}", number, width = self.padding as usize)
        };
        if self.show_period && !period.is_empty() {
            format!("{}{}-{}", self.prefix, period, digits)
        } else {
            format!("{}{}", self.prefix, digits)
        }
    }
}

/// What a caller declares when a module wants a series of its own.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSeries {
    pub key: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default = "default_padding")]
    pub padding: i64,
    #[serde(default = "default_reset")]
    pub reset: Reset,
    #[serde(default)]
    pub show_period: bool,
}

fn default_padding() -> i64 {
    6
}

fn default_reset() -> Reset {
    Reset::Never
}

const FIELDS: &str = "key, prefix, padding, reset, show_period, period, next";

/// Declare a series. Safe to run twice: a series that is already here keeps its
/// count and its shape, because changing either one behind a customer's back
/// would change numbers that are already printed on paper.
pub async fn ensure(handle: &Handle, input: NewSeries) -> Result<Series> {
    if let Some(existing) = crate::db::again_on_conflict(|| get(handle, &input.key)).await? {
        return Ok(existing);
    }
    let key = input.key.clone();
    match create(handle, input).await {
        Ok(made) => Ok(made),
        // Two callers declaring one series at the same moment — the first two
        // hundred partners of a workspace, made at once — both found none, and
        // the database let one of them make it. The other is answered with the
        // one that was made: what it asked for is there.
        Err(refused) => crate::db::again_on_conflict(|| get(handle, &key))
            .await?
            .ok_or(refused),
    }
}

async fn create(handle: &Handle, input: NewSeries) -> Result<Series> {
    // Guarded for its retry, like taking a number: two callers declaring one
    // series at the same moment write the same row, and the loser is told
    // `db.conflict`. Run again, the declaration finds the row the winner made.
    let mut committed = handle
        .guarded(format!(
            "IF !record::exists(type::record('number_series', $key)) {{
                 CREATE type::record('number_series', $key) SET
                     key = $key, prefix = $prefix, padding = $padding,
                     reset = $reset, show_period = $show_period,
                     period = '', next = 0;
             }};
             RETURN (SELECT {FIELDS} FROM type::record('number_series', $key))[0];"
        ))
        .bind("key", input.key.clone())
        .bind("prefix", input.prefix)
        .bind("padding", input.padding)
        .bind("reset", input.reset.as_str().to_string())
        .bind("show_period", input.show_period)
        .run()
        .await?;
    let row: Option<Series> = committed.answer()?;
    row.ok_or_else(|| AppError::internal("series.not_created"))
}

/// Move a count forward to at least this number, never back. For a module
/// that counted some other way before its series existed: the series starts
/// where the numbers already printed end, instead of handing them out again.
pub async fn advance_to(handle: &Handle, key: &str, at_least: i64) -> Result<()> {
    // Guarded for its retry, like taking a number: every caller that finds a
    // new series at zero moves it, and they arrive together.
    handle
        .guarded(
            "UPDATE type::record('number_series', $key)
                 SET next = IF next < $at_least THEN $at_least ELSE next END",
        )
        .bind("key", key)
        .bind("at_least", at_least)
        .run()
        .await?;
    Ok(())
}

// The ordinary row keeps the latest count and the owner's formatting. Keep
// each earlier count under an array id so a module key can never address it.
// An @ in its unique key separates it from every valid public series key.
// Even an earlier period touches the ordinary row so writers on different
// servers conflict there before they can branch a journal seal chain.
const PERIOD_COUNTER: &str = "
    LET $series_row = (SELECT * FROM type::record('number_series', $series_key))[0];
    IF $series_row = NONE { THROW '{\"code\":\"series.unknown\"}' };
    LET $series_period = IF $series_follows_clock = true AND $series_period < $series_row.period
        THEN $series_row.period ELSE $series_period END;
    IF $series_period > $series_row.period AND $series_row.period != '' {
        UPSERT type::record('number_series', [$series_key, $series_row.period])
            SET key = $series_key + '@' + $series_row.period,
                period = $series_row.period, next = $series_row.next;
    };
    IF $series_period < $series_row.period {
        UPDATE $series_row.id SET next = next;
    };
    LET $series_id = IF $series_period < $series_row.period THEN
        type::record('number_series', [$series_key, $series_period])
        ELSE $series_row.id END;
    LET $counter_key = IF $series_period < $series_row.period THEN
        $series_key + '@' + $series_period ELSE $series_key END;";

/// Raise the floor of one period without spending a number in another.
/// A migration that copied already-numbered rows uses this before the next take.
pub async fn advance_to_in_period(
    handle: &Handle,
    key: &str,
    period: &str,
    at_least: i64,
) -> Result<()> {
    handle
        .guarded(format!(
            "{PERIOD_COUNTER}
             UPSERT $series_id SET key = $counter_key,
                 next = IF period = $series_period AND next > $at_least THEN next ELSE $at_least END,
                 period = $series_period;"
        ))
        .bind("series_key", key)
        .bind("series_period", period)
        .bind("at_least", at_least)
        .run()
        .await?;
    Ok(())
}

/// Older workspaces kept only the newest count. On first use of a missing
/// earlier period, recover the floor from the module's own numbered rows.
/// Each query returns just the printed numbers sharing this series. The
/// caller holds the series turn through recovery and the document write.
pub async fn resume(
    handle: &Handle,
    key: &str,
    period: &str,
    printed: impl IntoFuture<Output = surrealdb::Result<surrealdb::IndexedResults>>,
) -> Result<()> {
    let series = get(handle, key)
        .await?
        .ok_or_else(|| AppError::not_found("series.unknown").with("series", key))?;
    if series.period.as_str() <= period {
        return Ok(());
    }
    if saved_count(handle, key, period).await?.is_some() {
        return Ok(());
    }
    let mut rows = printed.await?;
    let mut highest = 0;
    for index in 0..rows.num_statements() {
        let numbers: Vec<String> = rows.take(index)?;
        for number in numbers {
            // A normal code ends in YYYY-N. A fiscal number has three
            // letters, four year digits and the sequence without separators.
            let digits = if series.show_period {
                number
                    .rsplit_once('-')
                    .and_then(|(head, tail)| head.ends_with(period).then_some(tail))
            } else {
                number.get(3..).and_then(|rest| rest.strip_prefix(period))
            };
            if let Some(count) = digits.and_then(|digits| digits.parse::<i64>().ok()) {
                highest = highest.max(count);
            }
        }
    }
    advance_to_in_period(handle, key, period, highest).await
}

/// One series, or nothing.
pub async fn get(handle: &Handle, key: &str) -> Result<Option<Series>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('number_series', $key)"
        ))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Every series in this tenant.
pub async fn list(handle: &Handle) -> Result<Vec<Series>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM number_series WHERE key = record::id(id) ORDER BY key ASC"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Take the next number.
///
/// One transaction, so the count moves once per caller however many callers there
/// are. The period is decided by the caller's clock and the tenant's timezone,
/// and the statement compares it with the period the row was last used in: the
/// restart at the turn of a year happens inside the same write that takes the
/// number, never in a separate read that another request could slip between.
pub async fn next(handle: &Handle, key: &str, timezone: &str) -> Result<String> {
    next_at(handle, key, timezone, handle.now()).await
}

/// Take the next number as a caller whose clock reads `now`.
///
/// A clock-only caller arriving late follows the active period. Documents
/// with a date use `taking` directly and keep the period they name.
pub async fn next_at(
    handle: &Handle,
    key: &str,
    timezone: &str,
    now: DateTime<Utc>,
) -> Result<String> {
    let period = period_at_moment(handle, key, timezone, now).await?;

    // One caller at a time in this process, on the turn the audit chain takes.
    // The in-memory engine the tests and the throwaway server run on loses an
    // update now and then when writers meet on one row: a hundred callers on
    // eight threads, twenty told they had a number, two of them the same one,
    // and the count one short — measured on SurrealDB 3.2.4, with and without
    // BEGIN. A server on disk (SurrealKV, 3.2.3) refused the loser instead, in
    // five rounds of a hundred, which is what the retry below is for.
    let _turn = handle.turn().lock().await;
    // A guarded transaction, for the retry it carries: another server, or the
    // command line, still meets this one on the row, and the database answers
    // the loser `db.conflict` — which reached people as a refused save. A
    // conflicted update committed nothing, so running it again cannot take two
    // numbers.
    // The same text a caller puts in its own transaction, so a number taken
    // here and one taken there are written by the same hand.
    let mut committed = handle
        .guarded(format!("{}\nRETURN $code;", taking(key, &period, "code")?))
        .bind("series_follows_clock", true)
        .run()
        .await?;
    let code: Option<String> = committed.answer()?;
    code.ok_or_else(|| AppError::not_found("series.unknown").with("series", key))
}

/// SurrealQL that takes the next number of a series **inside the caller's own
/// transaction** and leaves it, as it is printed, in `$<into>`. Put at the top
/// of a guarded body: a write refused below takes its number back with it, so
/// a refused booking leaves no hole for somebody to explain to an auditor.
/// Measured on SurrealDB 3.2.3: a CREATE refused by an ASSERT after the take
/// left the series where it was.
///
/// The key and the period are written into the text, so both are held to the
/// characters a key and a period are made of; the key is the caller's own
/// constant and the period comes from the document or `period_now`.
/// Only `next_at` binds `$series_follows_clock` to follow a later clock
/// reading that committed first.
pub fn taking(key: &str, period: &str, into: &str) -> Result<String> {
    let plain = |text: &str, extra: &[char]| {
        text.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || extra.contains(&c))
    };
    if key.is_empty() || !plain(key, &['.', '-']) || !plain(period, &['-']) || !plain(into, &[]) {
        return Err(AppError::internal("series.bad_key").with("series", key));
    }
    Ok(format!(
        "LET $series_key = '{key}';
         LET $series_period = '{period}';
         {PERIOD_COUNTER}
         LET $series_count = <string> (UPSERT $series_id SET key = $counter_key,
             next = IF period = $series_period THEN (next ?? 0) + 1 ELSE 1 END,
             period = $series_period RETURN VALUE next)[0];
         LET $series_digits = IF $series_row.padding > string::len($series_count)
             THEN string::repeat('0', $series_row.padding - string::len($series_count))
                  + $series_count
             ELSE $series_count END;
         LET ${into} = IF $series_row.show_period AND $series_period != ''
             THEN $series_row.prefix + $series_period + '-' + $series_digits
             ELSE $series_row.prefix + $series_digits END;"
    ))
}

/// The period of the workspace clock for a document issued now.
pub async fn period_now(handle: &Handle, key: &str, timezone: &str) -> Result<String> {
    period_at_moment(handle, key, timezone, handle.now()).await
}

async fn period_at_moment(
    handle: &Handle,
    key: &str,
    timezone: &str,
    now: DateTime<Utc>,
) -> Result<String> {
    let series = get(handle, key)
        .await?
        .ok_or_else(|| AppError::not_found("series.unknown").with("series", key))?;
    Ok(series.reset()?.period_of(now, timezone))
}

/// This process's writers one at a time, for as long as a write that takes a
/// number with `taking` runs. The in-memory engine loses an update
/// now and then when writers meet on one row (see `next_at`); another server
/// is still answered with a conflict, and the guarded body is run again.
pub async fn hold(handle: &Handle) -> tokio::sync::MutexGuard<'_, ()> {
    handle.turn().lock().await
}

async fn saved_count(handle: &Handle, key: &str, period: &str) -> Result<Option<i64>> {
    let mut saved = handle
        .conn()
        .query("SELECT VALUE next FROM type::record('number_series', [$key, $period])")
        .bind(("key", key.to_owned()))
        .bind(("period", period.to_owned()))
        .await?;
    Ok(saved.take(0)?)
}

impl Series {
    async fn upcoming(&self, handle: &Handle, period: &str) -> Result<(i64, String)> {
        let last = match period.cmp(&self.period) {
            std::cmp::Ordering::Greater => 0,
            std::cmp::Ordering::Equal => self.next,
            std::cmp::Ordering::Less => saved_count(handle, &self.key, period)
                .await?
                .unwrap_or_default(),
        };
        Ok((last + 1, self.format(last + 1, period)))
    }
}

/// What the next number would look like, without taking it.
///
/// A person filling in a form wants to see the number they are about to get.
/// Showing it must not consume it, or every abandoned form would leave a hole
/// in a sequence somebody has to explain to an auditor.
pub async fn preview(handle: &Handle, key: &str, timezone: &str) -> Result<String> {
    let series = get(handle, key)
        .await?
        .ok_or_else(|| AppError::not_found("series.unknown").with("series", key))?;
    let period = series.reset()?.period_of(handle.now(), timezone);
    Ok(series.upcoming(handle, &period).await?.1)
}

/// A series as the owner's screen shows it (spec 133): its shape, whether a
/// law sets it, and the number the next document will take.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    /// The series' key, which is its id on the screen.
    pub id: String,
    /// The module it numbers for, and its words: `<module>.module_name` and
    /// `<module>.series.<the rest of the key>`.
    pub module: String,
    pub module_name: String,
    pub name: String,
    pub prefix: String,
    pub padding: i64,
    pub reset: String,
    pub show_period: bool,
    /// Its prefix and padding are a law's (an e-invoice's sixteen
    /// characters): they stay; only the count may be raised.
    pub fixed: bool,
    /// The count the next number takes, in the period a number taken now
    /// falls in.
    pub next_count: i64,
    /// The next number as it will be printed.
    pub next_number: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Kept {
    key: String,
    prefix: String,
    padding: i64,
    reset: String,
    show_period: bool,
    period: String,
    next: i64,
    version: Option<i64>,
    fixed: Option<bool>,
}

const KEPT: &str = "key, prefix, padding, reset, show_period, period, next, version, fixed";

impl Kept {
    async fn shown(self, handle: &Handle, now: DateTime<Utc>, timezone: &str) -> Result<Shown> {
        let reset: Reset = self.reset.parse()?;
        let period = reset.period_of(now, timezone);
        let series = Series {
            key: self.key.clone(),
            prefix: self.prefix.clone(),
            padding: self.padding,
            reset: self.reset.clone(),
            show_period: self.show_period,
            period: self.period.clone(),
            next: self.next,
        };
        let (next_count, next_number) = series.upcoming(handle, &period).await?;
        let module = crate::entitlement::module_of(&self.key).to_string();
        let rest = self
            .key
            .split_once('.')
            .map_or(self.key.as_str(), |(_, rest)| rest);
        Ok(Shown {
            module_name: format!("{module}.module_name"),
            name: format!("{module}.series.{rest}"),
            module,
            id: self.key,
            prefix: self.prefix,
            padding: self.padding,
            reset: self.reset,
            show_period: self.show_period,
            fixed: self.fixed.unwrap_or(false),
            next_count,
            next_number,
            version: self.version.unwrap_or(1),
        })
    }
}

/// Every series of the modules this workspace has, as the owner's screen
/// shows them, by key. A switched-off module's series is kept, and not shown.
pub async fn shown(
    handle: &Handle,
    timezone: &str,
    has: impl Fn(&str) -> bool,
) -> Result<Vec<Shown>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {KEPT} FROM number_series WHERE key = record::id(id) ORDER BY key ASC"
        ))
        .await
        .map_err(AppError::from)?;
    let kept: Vec<Kept> = response.take(0).map_err(AppError::from)?;
    let now = handle.now();
    let mut result = Vec::new();
    for row in kept
        .into_iter()
        .filter(|row| has(crate::entitlement::module_of(&row.key)))
    {
        result.push(row.shown(handle, now, timezone).await?);
    }
    Ok(result)
}

/// One series as the owner's screen shows it, or nothing.
pub async fn shown_one(handle: &Handle, key: &str, timezone: &str) -> Result<Option<Shown>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {KEPT} FROM type::record('number_series', $key)"
        ))
        .bind(("key", key.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let kept: Option<Kept> = response.take(0).map_err(AppError::from)?;
    match kept {
        Some(row) => Ok(Some(row.shown(handle, handle.now(), timezone).await?)),
        None => Ok(None),
    }
}

/// What the owner changes of a series (spec 133).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Changing {
    /// The series' key.
    pub id: String,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default, deserialize_with = "crate::wire::optional_whole")]
    pub padding: Option<i64>,
    /// The count the next number is to take: the one it takes now or more,
    /// never less.
    #[serde(default, deserialize_with = "crate::wire::optional_whole")]
    pub next_count: Option<i64>,
    #[serde(deserialize_with = "crate::wire::whole")]
    pub version: i64,
}

const STALE: &str = "{\"code\":\"series.stale\",\"field\":\"version\"}";
const NEVER_BACK: &str = "{\"code\":\"series.never_back\",\"field\":\"nextCount\"}";

/// A series' prefix and padding changed, and its count raised, at the version
/// the owner read. The count never goes back: a number lower than the next
/// one is refused, because the numbers below it are printed already. A series
/// whose shape a law sets keeps its prefix and padding.
///
/// One record, so its own guard is the version, read and written in one
/// transaction; a number taken meanwhile moves the count and not the
/// version, so the floor is read again inside the write, not trusted from
/// the screen.
pub async fn change(handle: &Handle, timezone: &str, changing: Changing) -> Result<Shown> {
    let key = changing.id.trim().to_string();
    let now = handle.now();
    let kept = shown_one(handle, &key, timezone)
        .await?
        .ok_or_else(|| AppError::not_found("series.unknown").with("series", &key))?;
    let prefix = match changing.prefix {
        Some(prefix) => prefix.trim().to_string(),
        None => kept.prefix.clone(),
    };
    // Letters, digits and the marks a printed number carries: nothing that
    // would read as two words, or end a quoted text.
    if prefix.chars().count() > 20
        || !prefix
            .chars()
            .all(|c| c.is_alphanumeric() || "-_/.#".contains(c))
    {
        return Err(AppError::new("series.bad_prefix").on_field("prefix"));
    }
    let padding = changing.padding.unwrap_or(kept.padding);
    if !(0..=12).contains(&padding) {
        return Err(AppError::new("series.bad_padding").on_field("padding"));
    }
    if kept.fixed && (prefix != kept.prefix || padding != kept.padding) {
        return Err(
            AppError::new("series.shape_is_the_law").on_field(if prefix != kept.prefix {
                "prefix"
            } else {
                "padding"
            }),
        );
    }
    if let Some(count) = changing.next_count
        && count < kept.next_count
    {
        return Err(AppError::new("series.never_back").on_field("nextCount"));
    }
    let period = kept.reset.parse::<Reset>()?.period_of(now, timezone);
    // The last number taken, as the count is kept: the next one less one.
    let after = changing.next_count.map_or(-1, |count| count - 1);
    let _turn = hold(handle).await;
    handle
        .guarded(format!(
            "LET $row = (SELECT next, period FROM ONLY type::record('number_series', $key));
             IF $row = NONE {{ THROW '{STALE}' }};
             LET $last = IF $period > $row.period THEN 0
                 ELSE IF $period = $row.period THEN $row.next
                 ELSE (SELECT VALUE next FROM type::record('number_series', [$key,$period]))[0] ?? 0 END;
             IF $after >= 0 AND $after < $last {{ THROW '{NEVER_BACK}' }};
             IF $after > $last {{
                 LET $series_key = $key;
                 LET $series_period = $period;
                 {PERIOD_COUNTER}
                 UPSERT $series_id SET key = $counter_key, next = $after, period = $period;
             }};
             LET $done = (UPDATE type::record('number_series', $key) SET
                 prefix = $prefix, padding = $padding,
                 version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("key", &key)
        .bind("period", period)
        .bind("after", after)
        .bind("prefix", prefix)
        .bind("padding", padding)
        .bind("version", changing.version)
        .run()
        .await?;
    shown_one(handle, &key, timezone)
        .await?
        .ok_or_else(|| AppError::not_found("series.unknown").with("series", &key))
}

/// A series a module declares whose shape a law sets: declared as `ensure`
/// does, and its prefix and padding kept from the owner's screen (spec 133).
pub async fn ensure_fixed(handle: &Handle, input: NewSeries) -> Result<Series> {
    let key = input.key.clone();
    let made = ensure(handle, input).await?;
    handle
        .guarded(
            "UPDATE type::record('number_series', $key) SET fixed = true
                 WHERE fixed != true",
        )
        .bind("key", key)
        .run()
        .await?;
    Ok(made)
}

/// A moment written as its period, for a caller that has one in hand.
pub fn period_at(reset: Reset, at: DateTime<Utc>, timezone: &str) -> String {
    reset.period_of(at, timezone)
}

/// For tests and for anybody reasoning about the turn of a year.
pub fn at(year: i32, month: u32, day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, 0, 0)
        .single()
        .unwrap_or_else(Utc::now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series() -> Series {
        Series {
            key: "invoice".into(),
            prefix: "INV-".into(),
            padding: 6,
            reset: "yearly".into(),
            show_period: true,
            period: "2026".into(),
            next: 41,
        }
    }

    #[test]
    fn a_number_is_shaped_the_way_the_customer_asked() {
        let series = series();
        assert_eq!(series.format(42, "2026"), "INV-2026-000042");

        let plain = Series {
            show_period: false,
            ..series.clone()
        };
        assert_eq!(plain.format(42, "2026"), "INV-000042");

        let unpadded = Series {
            padding: 0,
            show_period: false,
            ..series
        };
        assert_eq!(unpadded.format(42, "2026"), "INV-42");
    }

    #[test]
    fn the_year_turns_in_the_tenants_own_time() {
        // Nine in the evening in Istanbul on the last day of the year is the
        // first of January in London. The invoice belongs to the year the
        // person raising it is living in.
        let moment = at(2026, 12, 31, 21);
        assert_eq!(Reset::Yearly.period_of(moment, "Europe/Istanbul"), "2027");
        assert_eq!(Reset::Yearly.period_of(moment, "UTC"), "2026");
    }

    #[test]
    fn a_count_that_never_restarts_has_no_period_at_all() {
        let moment = at(2026, 9, 15, 12);
        assert_eq!(Reset::Never.period_of(moment, "Europe/Istanbul"), "");
        assert_eq!(
            Reset::Monthly.period_of(moment, "Europe/Istanbul"),
            "2026-09"
        );
        assert_eq!(Reset::Yearly.period_of(moment, "Europe/Istanbul"), "2026");
    }

    #[test]
    fn a_reset_policy_nobody_defined_is_refused() {
        assert_eq!("yearly".parse::<Reset>().expect("a policy"), Reset::Yearly);
        let err = "weekly".parse::<Reset>().expect_err("not a policy");
        assert_eq!(err.code, "series.unknown_reset");
    }
}
