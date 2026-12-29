//! A demo sandbox's sample data, by the kind of business it was made as
//! (spec 132): each set a list of the product's own actions, called as the
//! visitor through the registry, so a sample row is a row the product would
//! have written for them. The words are in Turkish, English and German, and a
//! value written `{ tr = "...", en = "...", de = "..." }` is the visitor's
//! language's. A kind
//! without a set of its own gets the general one. A kind a vertical brings
//! puts its own day in first (`OwnKind::a_day`); the laboratory's set left with
//! it (spec 207 step 2.5).
//!
//! `history.toml` follows every kind's own set: two months of sales, invoices,
//! payments, stock and (where the kind has them) appointments, so the demo's
//! ready questions have rows. A step names a record (`{ record = "...",
//! table = "..." }`), a seeded product (`{ sample_sku = 1 }`) or a customer
//! (`{ sample_customer = 1 }`); a date is relative to the day the demo was made
//! (`{ days_ago = 10 }`, `{ last_week_day = 3 }`, `{ last_month_day = 5 }`,
//! `{ days_ahead = 1, local_time = "10:00" }`). A step may keep its answer in
//! `save`, and the `[[age]]` entries then move the dates of the rows it wrote.

use std::collections::BTreeMap;

use chrono::{Datelike, Duration, NaiveDate};
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

mod general;

/// The sets, by name.
const SETS: &[(&str, &str)] = &[
    ("general", include_str!("../samples/general.toml")),
    ("cafe", include_str!("../samples/cafe.toml")),
    ("restaurant", include_str!("../samples/restaurant.toml")),
    ("retail", include_str!("../samples/retail.toml")),
    (
        "manufacturing",
        include_str!("../samples/manufacturing.toml"),
    ),
    ("services", include_str!("../samples/services.toml")),
    ("workshop", include_str!("../samples/workshop.toml")),
];

/// The trade every kind gets after its own sample data.
const HISTORY: &str = include_str!("../samples/history.toml");

/// The set a kind of business is given.
pub fn set_of(kind: &str) -> &'static str {
    match kind {
        "cafe" => "cafe",
        "restaurant" => "restaurant",
        "retail" => "retail",
        "manufacturing" => "manufacturing",
        "services" | "consulting" | "software" | "construction" => "services",
        "workshop" | "field_service" => "workshop",
        _ => "general",
    }
}

#[derive(Debug, Deserialize)]
struct Set {
    step: Vec<Step>,
}

#[derive(Debug, Deserialize)]
struct Step {
    action: String,
    context: toml::Table,
    /// The name the answer is kept under, for a later step or an `[[age]]`.
    #[serde(default)]
    save: Option<String>,
    /// A change to the row this step wrote, applied before the next step: an
    /// invoice's due day, set while it is still a draft.
    #[serde(default)]
    edit: Option<Age>,
}

#[derive(Debug, Deserialize)]
struct History {
    #[serde(default)]
    step: Vec<Step>,
    #[serde(default)]
    age: Vec<Age>,
}

/// Move the dates of the rows a `save` wrote: `last_month_day`, `days_ago`
/// and the like are relative to the day the demo was made.
#[derive(Debug, Deserialize)]
struct Age {
    table: String,
    /// A module the kind may not have; its ages are left out with its steps.
    #[serde(default)]
    module: Option<String>,
    /// One id, or a `save` with `all = true` (the two lines of a stock move).
    ids: toml::Value,
    set: toml::Table,
}

fn parsed(name: &str) -> Result<Set> {
    let text = SETS
        .iter()
        .find(|(one, _)| *one == name)
        .map(|(_, text)| *text)
        .ok_or_else(|| AppError::internal("demo.no_such_samples"))?;
    toml::from_str(text).map_err(|_| AppError::internal("demo.samples_unreadable"))
}

fn parsed_history() -> Result<History> {
    toml::from_str(HISTORY).map_err(|_| AppError::internal("demo.samples_unreadable"))
}

/// A value in the visitor's language. A table of the product's languages
/// (`en`, `tr`, and `de` when it is written) is the one they are reading.
/// A language the table has not got is English: never the whole table, and
/// never Turkish for a reader who did not ask for it.
fn in_language(value: &toml::Value, language: &str) -> Value {
    match value {
        toml::Value::Table(table) if language_table(table) => {
            let chosen = if table.contains_key(language) {
                language
            } else {
                "en"
            };
            in_language(&table[chosen], language)
        }
        toml::Value::Table(table) => Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.clone(), in_language(value, language)))
                .collect(),
        ),
        toml::Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| in_language(item, language))
                .collect(),
        ),
        toml::Value::String(text) => Value::String(text.clone()),
        toml::Value::Integer(number) => json!(number),
        toml::Value::Float(number) => json!(number),
        toml::Value::Boolean(flag) => Value::Bool(*flag),
        toml::Value::Datetime(moment) => Value::String(moment.to_string()),
    }
}

/// `{ en, tr }` or `{ en, tr, de }`: the paired words of one sample value.
fn language_table(table: &toml::Table) -> bool {
    !table.is_empty()
        && table.contains_key("en")
        && table.contains_key("tr")
        && table
            .keys()
            .all(|key| matches!(key.as_str(), "en" | "tr" | "de"))
}

/// Sow a kind's set into a sandbox, as its visitor: a step of a module the
/// workspace has not got is left out. Answers how many were written.
pub async fn sow(owner: &Ctx, kind: &str, language: &str) -> Result<usize> {
    let registry = crate::modules::registry()?;
    let (written, _) = sow_set(owner, &registry, kind, language).await?;
    Ok(written)
}

/// The same for a workspace made to be shown: a general business also gets
/// its working day.
pub async fn sow_for_show(owner: &Ctx, kind: &str, language: &str) -> Result<usize> {
    let registry = crate::modules::registry()?;
    // On the heap: a day is long, and a server thread's stack is not.
    let (mut written, saved) = Box::pin(sow_set(owner, &registry, kind, language)).await?;
    if kind == crate::demo::FRONT_DOOR {
        let today = owner.today().date;
        written += Box::pin(general::sow(owner, &registry, language, today, &saved)).await?;
    }
    Ok(written)
}

async fn sow_set(
    owner: &Ctx,
    registry: &xlarge_platform::registry::Registry,
    kind: &str,
    language: &str,
) -> Result<(usize, BTreeMap<String, Value>)> {
    let set = parsed(set_of(kind))?;
    let mut history = parsed_history()?;
    // The sample orders look up delivery and cost in stock tables that a
    // consulting workspace does not have. Its invoices stand on their own.
    if kind == "consulting" && !owner.workspace_has("stock") {
        history
            .step
            .retain(|step| !step.action.starts_with("sales."));
    }
    let today = owner.today().date;
    let mut saved: BTreeMap<String, Value> = BTreeMap::new();
    let mut written = 0;
    // Both individual steps and the history can edit stored orders directly.
    xlarge_platform::schema::importing(owner.handle(), async {
        for step in set.step.iter().chain(history.step.iter()) {
            if write_step(registry, owner, step, language, today, &mut saved).await? {
                written += 1;
            }
        }
        for age in &history.age {
            written += apply_age(owner, age, today, &saved).await?;
        }
        Ok(())
    })
    .await?;
    Ok((written, saved))
}

async fn write_step(
    registry: &xlarge_platform::registry::Registry,
    owner: &Ctx,
    step: &Step,
    language: &str,
    today: NaiveDate,
    saved: &mut BTreeMap<String, Value>,
) -> Result<bool> {
    let module = xlarge_platform::entitlement::module_of(&step.action);
    if !owner.workspace_has(module) {
        return Ok(false);
    }
    let input = in_language(&toml::Value::Table(step.context.clone()), language);
    let input = resolve(owner, saved, input, today).await?;
    let answer = registry.call(owner, &step.action, input).await?;
    if let Some(name) = &step.save {
        saved.insert(name.clone(), answer.clone());
    }
    if let Some(edit) = &step.edit {
        apply_age(owner, edit, today, saved).await?;
        let edited = step.save.as_deref().or_else(|| match &edit.ids {
            toml::Value::Table(table) => table.get("saved").and_then(toml::Value::as_str),
            _ => None,
        });
        if matches!(edit.table.as_str(), "sales_order" | "invoice")
            && let Some(name) = edited
            && let Some(map) = saved.get_mut(name).and_then(Value::as_object_mut)
            && let Some(version) = map.get("version").and_then(Value::as_i64)
        {
            map.insert("version".into(), json!(version + 1));
        }
    }
    Ok(true)
}

async fn apply_age(
    owner: &Ctx,
    age: &Age,
    today: NaiveDate,
    saved: &BTreeMap<String, Value>,
) -> Result<usize> {
    if age
        .module
        .as_deref()
        .is_some_and(|module| !owner.workspace_has(module))
    {
        return Ok(0);
    }
    let ids = resolve_ids(owner, saved, &age.ids, today).await?;
    if ids.is_empty() {
        return Ok(0);
    }
    let values = in_language(&toml::Value::Table(age.set.clone()), "en");
    let values = resolve(owner, saved, values, today).await?;
    let Some(values) = values.as_object() else {
        return Err(AppError::internal("demo.samples_unreadable"));
    };
    let fields = values
        .keys()
        .filter(|field| plain(field))
        .cloned()
        .collect::<Vec<_>>();
    if fields.is_empty() {
        return Ok(0);
    }
    // A row a module keeps a version on moves it by one on every change; the
    // age is a change like any other, and its own event says so.
    let versioned = matches!(age.table.as_str(), "sales_order" | "invoice");
    let mut written = 0;
    for id in ids {
        let mut assignments = fields
            .iter()
            .enumerate()
            .map(|(at, field)| format!("{field} = $v{at}"))
            .collect::<Vec<_>>();
        if versioned {
            assignments.push("version = version + 1".into());
        }
        let assignments = assignments.join(", ");
        let mut query = owner
            .handle()
            .guarded(format!(
                "UPDATE type::record($table, $id) SET {assignments};"
            ))
            .bind("table", &age.table)
            .bind("id", id);
        for (at, field) in fields.iter().enumerate() {
            query = query.bind(format!("v{at}"), &values[field]);
        }
        query.run().await?;
        written += 1;
    }
    Ok(written)
}

/// The ids an `[[age]]` names: one from a saved answer, or every line a saved
/// stock move wrote.
fn resolve_ids<'a>(
    owner: &'a Ctx,
    saved: &'a BTreeMap<String, Value>,
    value: &'a toml::Value,
    today: NaiveDate,
) -> BoxFuture<'a, Result<Vec<String>>> {
    Box::pin(async move {
        if let toml::Value::Table(table) = value
            && let Some(name) = table.get("saved").and_then(toml::Value::as_str)
        {
            let all = table
                .get("all")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            let field = table
                .get("field")
                .and_then(toml::Value::as_str)
                .unwrap_or("id");
            if all {
                return Ok(every(saved.get(name), field));
            }
        }
        let value = in_language(value, "en");
        let value = resolve(owner, saved, value, today).await?;
        Ok(match value {
            Value::String(id) => vec![id],
            Value::Array(items) => items
                .into_iter()
                .filter_map(|item| match item {
                    Value::String(id) => Some(id),
                    Value::Object(mut map) => map
                        .remove("id")
                        .and_then(|id| id.as_str().map(str::to_string)),
                    _ => None,
                })
                .collect(),
            Value::Object(mut map) => map
                .remove("id")
                .and_then(|id| id.as_str().map(str::to_string))
                .into_iter()
                .collect(),
            _ => Vec::new(),
        })
    })
}

fn every(stored: Option<&Value>, field: &str) -> Vec<String> {
    let one = |value: &Value| -> Option<String> {
        match value {
            Value::String(id) => Some(id.clone()),
            Value::Object(map) => map.get(field).and_then(Value::as_str).map(str::to_string),
            _ => None,
        }
    };
    match stored {
        Some(Value::Array(items)) => items.iter().filter_map(one).collect(),
        Some(value) => one(value).into_iter().collect(),
        None => Vec::new(),
    }
}

/// A fixture's marker to the value the seeded workspace holds: a record's id
/// by its name, the nth customer or product, a saved answer's field, or a day
/// relative to the demo's own. Nothing else is touched.
fn resolve<'a>(
    owner: &'a Ctx,
    saved: &'a BTreeMap<String, Value>,
    value: Value,
    today: NaiveDate,
) -> BoxFuture<'a, Result<Value>> {
    Box::pin(async move {
        match value {
            Value::Object(map) => {
                if let (Some(Value::String(record)), Some(Value::String(table))) =
                    (map.get("record"), map.get("table"))
                {
                    let mut found = owner
                        .handle()
                        .conn()
                        .query(
                            "SELECT VALUE record::id(id) FROM type::table($table)
                             WHERE name = $name ORDER BY id LIMIT 1;",
                        )
                        .bind(("table", table.clone()))
                        .bind(("name", record.clone()))
                        .await
                        .map_err(AppError::from)?;
                    let ids: Vec<String> = found.take(0).unwrap_or_default();
                    let id = ids.into_iter().next().ok_or_else(|| {
                        AppError::new("demo.sample_record_missing")
                            .with("record", record.clone())
                            .with("table", table.clone())
                    })?;
                    return Ok(Value::String(id));
                }
                if let Some(name) = map.get("saved").and_then(Value::as_str) {
                    let stored = saved.get(name).cloned().unwrap_or(Value::Null);
                    if map.get("all").and_then(Value::as_bool).unwrap_or(false) {
                        let field = map.get("field").and_then(Value::as_str).unwrap_or("id");
                        return Ok(Value::Array(
                            every(Some(&stored), field)
                                .into_iter()
                                .map(Value::String)
                                .collect(),
                        ));
                    }
                    let field = map.get("field").and_then(Value::as_str).unwrap_or("id");
                    let at = map.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let item = match &stored {
                        Value::Array(items) => items.get(at).cloned().unwrap_or(Value::Null),
                        other => other.clone(),
                    };
                    let value = match item {
                        Value::Object(map) => map.get(field).cloned().unwrap_or(Value::Null),
                        other => other,
                    };
                    return Ok(value);
                }
                if let Some(nth) = map.get("sample_customer").and_then(Value::as_u64) {
                    let mut found = owner
                        .handle()
                        .conn()
                        .query(
                            "SELECT VALUE record::id(id) FROM partner
                             WHERE kind = 'customer' ORDER BY name;",
                        )
                        .await
                        .map_err(AppError::from)?;
                    let ids: Vec<String> = found.take(0).unwrap_or_default();
                    let id = ids
                        .get(nth.saturating_sub(1) as usize)
                        .cloned()
                        .ok_or_else(|| AppError::new("demo.sample_customer_missing"))?;
                    return Ok(Value::String(id));
                }
                if let Some(nth) = map.get("sample_sku").and_then(Value::as_u64) {
                    let mut found = owner
                        .handle()
                        .conn()
                        .query(
                            "SELECT VALUE sku FROM product
                             WHERE (kind ?? 'stocked') != 'service'
                             ORDER BY sku;",
                        )
                        .await
                        .map_err(AppError::from)?;
                    let skus: Vec<String> = found.take(0).unwrap_or_default();
                    let sku = skus
                        .get(nth.saturating_sub(1) as usize)
                        .cloned()
                        .ok_or_else(|| AppError::new("demo.sample_product_missing"))?;
                    return Ok(Value::String(sku));
                }
                if let Some(day) = relative_day(&map, today, owner.now(), owner.timezone()) {
                    return Ok(Value::String(day));
                }
                let mut out = Map::new();
                for (key, inner) in map {
                    out.insert(key, resolve(owner, saved, inner, today).await?);
                }
                Ok(Value::Object(out))
            }
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.push(resolve(owner, saved, item, today).await?);
                }
                Ok(Value::Array(out))
            }
            other => Ok(other),
        }
    })
}

/// `{ days_ago = 10 }`, `{ last_week_day = 3 }`, `{ last_month_day = 5 }`,
/// `{ days_ahead = 1 }`, with an optional `time` (`T09:30:00Z`, for a
/// datetime column) or `local_time` (`T09:30`, for an appointment's grid).
/// `last_week_day` is Monday=1 through Sunday=7 of last week, so last week's
/// trade stays in that week on every weekday. A `days_ahead` minute that is
/// already over, where the workspace is, is the same minute tomorrow: the
/// grid refuses a start that is not still ahead, and the demo's types are
/// open every day.
fn relative_day(
    map: &Map<String, Value>,
    today: NaiveDate,
    now: chrono::DateTime<chrono::Utc>,
    timezone: &str,
) -> Option<String> {
    let day = if let Some(days) = map.get("days_ago").and_then(Value::as_i64) {
        today - Duration::days(days)
    } else if let Some(days) = map.get("days_ahead").and_then(Value::as_i64) {
        today + Duration::days(days)
    } else if let Some(day) = map.get("last_week_day").and_then(Value::as_i64) {
        let monday = today - Duration::days(i64::from(today.weekday().num_days_from_monday()) + 7);
        monday + Duration::days(day.clamp(1, 7) - 1)
    } else if let Some(day) = map.get("last_month_day").and_then(Value::as_i64) {
        let (year, month) = if today.month() == 1 {
            (today.year() - 1, 12)
        } else {
            (today.year(), today.month() - 1)
        };
        day_of(year, month, day)?
    } else {
        let day = map.get("this_month_day").and_then(Value::as_i64)?;
        day_of(today.year(), today.month(), day)?
    };
    if let Some(time) = map.get("time").and_then(Value::as_str) {
        return Some(format!("{day}T{time}:00Z"));
    }
    if let Some(time) = map.get("local_time").and_then(Value::as_str) {
        return Some(still_ahead(map, format!("{day}T{time}"), now, timezone));
    }
    Some(day.to_string())
}

/// The same clock minute on the next day, when this one is no longer ahead.
fn still_ahead(
    map: &Map<String, Value>,
    stamp: String,
    now: chrono::DateTime<chrono::Utc>,
    timezone: &str,
) -> String {
    if map.get("days_ahead").is_none() {
        return stamp;
    }
    let Some(at) = xlarge_platform::clock::instant(&stamp, timezone) else {
        return stamp;
    };
    if at > now {
        return stamp;
    }
    let Some((date, time)) = stamp.split_once('T') else {
        return stamp;
    };
    let Some(date) = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok() else {
        return stamp;
    };
    format!("{}T{time}", date + Duration::days(1))
}

/// A day in a month, kept inside it: the 31st of February is its last day.
fn day_of(year: i32, month: u32, day: i64) -> Option<NaiveDate> {
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)?
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)?
    };
    let last = (next - Duration::days(1)).day();
    let day = u32::try_from(day.max(1)).unwrap_or(last).min(last);
    NaiveDate::from_ymd_opt(first.year(), first.month(), day)
}

/// A field or table name the build may write into a query: small letters,
/// digits and underscores, never text from outside.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::agents::drafts::{self, DEMO_KINDS};

    #[test]
    fn every_set_reads_and_every_kind_has_one() {
        for (name, _) in SETS {
            let set = parsed(name).expect("a set");
            assert!(!set.step.is_empty(), "{name}");
            for step in &set.step {
                let turkish = in_language(&toml::Value::Table(step.context.clone()), "tr");
                let english = in_language(&toml::Value::Table(step.context.clone()), "en");
                assert!(turkish.get("name").is_some_and(Value::is_string), "{name}");
                assert!(english.get("name").is_some_and(Value::is_string), "{name}");
            }
        }
        for kind in crate::workspace::kinds().expect("kinds") {
            let set = set_of(&kind.key);
            assert!(SETS.iter().any(|(name, _)| *name == set), "{}", kind.key);
        }
    }

    /// A table of language keys, at any depth: `{ tr, en }` or `{ tr, en, de }`.
    fn language_tables(value: &toml::Value, found: &mut Vec<toml::Table>) {
        match value {
            toml::Value::Table(table)
                if table.contains_key("tr")
                    && table.contains_key("en")
                    && table
                        .keys()
                        .all(|key| matches!(key.as_str(), "en" | "tr" | "de")) =>
            {
                found.push(table.clone());
            }
            toml::Value::Table(table) => {
                table.values().for_each(|item| language_tables(item, found));
            }
            toml::Value::Array(items) => {
                items.iter().for_each(|item| language_tables(item, found));
            }
            _ => {}
        }
    }

    /// A German visitor who picks the café is shown a German business
    /// (spec 145 F3 i18n finding 1). The front page sends the language they
    /// are reading, the door keeps `de`, and every paired sample value has
    /// German words — not the Turkish ones, and not the table itself.
    // turkish-on-purpose: the café names below are what a German reader must not be shown.
    #[test]
    fn a_german_visitors_demo_is_seeded_in_german() {
        let mut tables = Vec::new();
        for (name, text) in SETS {
            let value: toml::Value = toml::from_str(text).expect(name);
            language_tables(&value, &mut tables);
        }
        language_tables(&toml::from_str(HISTORY).expect("the history"), &mut tables);
        assert!(!tables.is_empty(), "the sample sets pair their words");
        for table in &tables {
            assert!(
                table.get("de").and_then(toml::Value::as_str).is_some(),
                "a paired value needs German words, or a German reader is shown Turkish: {table:?}"
            );
        }
        let cafe = parsed("cafe").expect("the café");
        let german: Vec<String> = cafe
            .step
            .iter()
            .filter_map(|step| {
                in_language(&toml::Value::Table(step.context.clone()), "de")
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        assert!(
            german.iter().any(|name| name == "Milchhof"),
            "the dairy is German, not Süt Çiftliği: {german:?}"
        );
        assert!(
            german.iter().any(|name| name == "Türkischer Kaffee"),
            "the coffee is German, not Türk kahvesi: {german:?}"
        );
        assert!(
            german.iter().any(|name| name == "Tee"),
            "the tea is German, not Çay: {german:?}"
        );
        for turkish in ["Süt Çiftliği", "Türk kahvesi", "Çay"] {
            assert!(
                !german.iter().any(|name| name == turkish),
                "a German café still has {turkish}: {german:?}"
            );
        }

        let page = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/src/frontpage.tsx"),
        )
        .expect("the front page");
        assert!(
            !page.contains(r#"language() === "en" ? "en" : "tr""#),
            "the front page sends German as Turkish"
        );
        assert!(
            page.contains("language: language()"),
            "the front page sends the language the reader chose"
        );
        let door = include_str!("demo.rs");
        assert!(
            door.contains("Some(\"de\") => \"de\""),
            "the door keeps only English, and everything else becomes Turkish"
        );
    }

    #[test]
    fn the_history_reads_and_every_relative_day_stays_in_its_month() {
        let history = parsed_history().expect("the history");
        assert!(!history.step.is_empty());
        assert!(!history.age.is_empty());
        for age in &history.age {
            assert!(plain(&age.table), "{}", age.table);
            for field in age.set.keys() {
                assert!(plain(field), "{field}");
            }
        }
        let today = NaiveDate::from_ymd_opt(2026, 3, 1).expect("a day");
        let now = chrono::DateTime::parse_from_rfc3339("2026-03-01T12:00:00Z")
            .expect("an instant")
            .with_timezone(&chrono::Utc);
        assert_eq!(
            relative_day(
                &json!({ "last_month_day": 31 })
                    .as_object()
                    .cloned()
                    .unwrap(),
                today,
                now,
                "UTC",
            )
            .as_deref(),
            Some("2026-02-28")
        );
        assert_eq!(
            relative_day(
                &json!({ "days_ahead": 1, "local_time": "10:30" })
                    .as_object()
                    .cloned()
                    .unwrap(),
                today,
                now,
                "UTC",
            )
            .as_deref(),
            Some("2026-03-02T10:30")
        );
        assert_eq!(
            relative_day(
                &json!({ "days_ahead": 0, "local_time": "10:00" })
                    .as_object()
                    .cloned()
                    .unwrap(),
                today,
                now,
                "UTC",
            )
            .as_deref(),
            Some("2026-03-02T10:00")
        );
        // Sunday 1 March 2026: last week is 16–22 February.
        assert_eq!(
            relative_day(
                &json!({ "last_week_day": 3 }).as_object().cloned().unwrap(),
                today,
                now,
                "UTC",
            )
            .as_deref(),
            Some("2026-02-18")
        );
        // Monday 26 October 2026: ten days ago is two weeks back; last
        // Wednesday is still last week.
        let monday = NaiveDate::from_ymd_opt(2026, 10, 26).expect("a Monday");
        let monday_noon = chrono::DateTime::parse_from_rfc3339("2026-10-26T12:00:00Z")
            .expect("an instant")
            .with_timezone(&chrono::Utc);
        assert_eq!(
            relative_day(
                &json!({ "last_week_day": 3 }).as_object().cloned().unwrap(),
                monday,
                monday_noon,
                "UTC",
            )
            .as_deref(),
            Some("2026-10-21")
        );
    }

    /// Every word of a seeded value, in either language, at any depth.
    fn values(value: &toml::Value, out: &mut Vec<String>) {
        match value {
            toml::Value::String(text) => out.push(text.clone()),
            toml::Value::Array(items) => items.iter().for_each(|item| values(item, out)),
            toml::Value::Table(table) => table.values().for_each(|item| values(item, out)),
            _ => {}
        }
    }

    /// The strings a kind's demo seed writes, for the records a ready question
    /// may name (spec 148, part B).
    fn seeded(kind: &str) -> Vec<String> {
        let set = parsed(set_of(kind)).expect("a sample set");
        let mut out = Vec::new();
        for step in &set.step {
            values(&toml::Value::Table(step.context.clone()), &mut out);
        }
        out
    }

    #[test]
    fn every_ready_question_names_only_records_its_kind_sows() {
        let drafts = drafts::all().expect("the ready questions");
        assert!(!drafts.is_empty());
        for draft in drafts {
            let kinds: Vec<String> = if draft.kinds.is_empty() {
                DEMO_KINDS.iter().map(|kind| (*kind).to_string()).collect()
            } else {
                draft.kinds.clone()
            };
            for kind in kinds {
                let seed = seeded(&kind);
                for record in &draft.records {
                    assert!(
                        seed.contains(&record.tr),
                        "{}: {kind} does not sow {}",
                        draft.id,
                        record.tr
                    );
                    assert!(
                        seed.contains(&record.en),
                        "{}: {kind} does not sow {}",
                        draft.id,
                        record.en
                    );
                    for (lang, words) in [("tr", &draft.tr), ("en", &draft.en), ("de", &draft.de)] {
                        let words = words.to_lowercase();
                        assert!(
                            words.contains(&record.tr.to_lowercase())
                                || words.contains(&record.en.to_lowercase()),
                            "{}: the {lang} words do not name {}",
                            draft.id,
                            record.tr
                        );
                    }
                }
            }
        }
    }
    async fn general_workspace(db: &xlarge_platform::db::Db, key: &str) -> Ctx {
        crate::provision_as(
            db,
            xlarge_platform::tenant::NewTenant {
                key: key.into(),
                name: key.into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
            Some("general"),
            None,
        )
        .await
        .expect("a general workspace");
        let handle = db
            .tenant(&xlarge_platform::db::TenantId::parse(key).expect("key"))
            .await
            .expect("handle");
        let email = "owner@example.com";
        let password = "a long enough password";
        xlarge_platform::identity::create_user(
            &handle,
            xlarge_platform::identity::NewUser {
                email: email.into(),
                name: "Owner".into(),
                role: xlarge_platform::identity::Role::Owner,
                password: Some(password.into()),
            },
        )
        .await
        .expect("owner");
        let grant = xlarge_platform::identity::sign_in(&handle, email, password)
            .await
            .expect("session");
        let files = xlarge_platform::files::Store::in_memory();
        let id = xlarge_platform::db::TenantId::parse(key).expect("key");
        crate::demo::owner_of_the_day(db, &files, &id, &grant.token, "general")
            .await
            .expect("context")
    }

    async fn rows_of(handle: &xlarge_platform::db::Handle, query: &str) -> Vec<Value> {
        let mut found = handle.conn().query(query).await.expect("query");
        found.take(0).unwrap_or_default()
    }

    async fn number(handle: &xlarge_platform::db::Handle, query: &str) -> usize {
        rows_of(handle, query)
            .await
            .first()
            .and_then(|row| row.get("count"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize
    }

    async fn company_snapshot(handle: &xlarge_platform::db::Handle) -> Vec<Vec<Value>> {
        let queries = [
            "SELECT code, name, kind, email, city FROM partner WHERE kind IN ['customer', 'supplier'] ORDER BY code;",
            "SELECT sku, name FROM product ORDER BY sku;",
            "SELECT product.sku AS sku, price, vat FROM list_price WHERE product != NONE ORDER BY sku;",
            "SELECT code, revision, state, currency, valid_until FROM quote ORDER BY code, revision;",
            "SELECT number, state, issued_on, due_on, currency, customer_name FROM invoice ORDER BY number;",
            "SELECT invoice.number AS invoice, paid_on, amount, method FROM invoice_payment ORDER BY invoice, paid_on, amount;",
            "SELECT number, day, net, vat FROM purchase_invoice ORDER BY number;",
            "SELECT invoice.number AS invoice, paid_on, amount, method FROM purchase_payment ORDER BY invoice, paid_on;",
            "SELECT product.sku AS sku, location.code AS location, qty FROM stock_on_hand ORDER BY sku, location;",
            "SELECT product.sku AS sku, location.code AS location, qty, reason, reference, moved_on FROM stock_move ORDER BY moved_on, sku, location, qty, reference;",
            "SELECT title, amount, state FROM crm_deal ORDER BY title;",
            "SELECT summary, due_on, type.code AS type_code FROM activity WHERE done = false ORDER BY due_on, summary;",
            "SELECT day, note, state FROM appointment ORDER BY day, note;",
            "SELECT subject, action, state FROM approval_request ORDER BY subject, action, state;",
            "SELECT number, day, description, source, journal FROM journal_entry ORDER BY number;",
        ];
        let mut out = Vec::new();
        for query in queries {
            out.push(rows_of(handle, query).await);
        }
        out
    }

    #[tokio::test]
    async fn the_general_working_day_has_the_numbers_and_is_repeatable() {
        let db = xlarge_platform::db::Db::in_memory()
            .await
            .expect("database");
        db.set_clock(xlarge_platform::clock::Clock::fixed("2026-12-14T09:00:00Z").expect("clock"));
        let ctx = general_workspace(&db, "general_day").await;
        let started = std::time::Instant::now();
        let written = sow_for_show(&ctx, "general", "en").await.expect("sown");
        assert!(
            rows_of(
                ctx.handle(),
                "SELECT id FROM _schema_version WHERE backfill != NONE"
            )
            .await
            .is_empty()
        );
        println!(
            "GENERAL sow written={written} elapsed={:?}",
            started.elapsed()
        );
        let handle = ctx.handle();
        let registry = crate::modules::registry().expect("registry");
        let today = ctx.today().date;

        let partners = rows_of(handle, "SELECT name, kind, email, tax_number FROM partner WHERE kind IN ['customer', 'supplier'] ORDER BY code;").await;
        assert!(
            (25..=40).contains(&partners.len()),
            "partners: {}",
            partners.len()
        );
        for partner in &partners {
            let email = partner["email"].as_str().expect("an example address");
            assert!(email.ends_with("@example.com"), "{email}");
            assert!(partner["tax_number"].is_null(), "{partner}");
            assert!(!partner["name"].as_str().unwrap_or_default().is_empty());
        }
        let customers = partners.iter().filter(|p| p["kind"] == "customer").count();
        let suppliers = partners.iter().filter(|p| p["kind"] == "supplier").count();
        assert!(customers >= 10 && suppliers >= 5);

        let products = rows_of(handle, "SELECT sku, name FROM product ORDER BY sku;").await;
        assert!(
            (30..=50).contains(&products.len()),
            "products: {}",
            products.len()
        );
        let prices = number(
            handle,
            "SELECT count() AS count FROM list_price WHERE product != NONE AND price > 0dec GROUP ALL;",
        )
        .await;
        assert_eq!(prices, products.len(), "every product has a price");

        let deals = rows_of(handle, "SELECT title, amount FROM crm_deal ORDER BY title;").await;
        assert!(deals.len() >= 2, "deals: {deals:?}");

        let moves = number(handle, "SELECT count() AS count FROM stock_move GROUP ALL;").await;
        assert!(moves >= 10, "stock moves: {moves}");
        let levels = registry
            .call(&ctx, "stock.levels", json!({}))
            .await
            .expect("levels");
        let low = levels
            .as_array()
            .expect("levels")
            .iter()
            .filter(|level| level["low"] == true)
            .count();
        assert_eq!(low, 2, "two products run low: {levels}");
        let short = rows_of(
            handle,
            "SELECT VALUE product FROM stock_on_hand WHERE location.kind = 'internal' AND qty < 5dec AND qty >= 0dec;",
        )
        .await;
        assert_eq!(short.len(), 2, "two shelves below five: {short:?}");

        let quotes = rows_of(handle, "SELECT state FROM quote ORDER BY code, revision;").await;
        assert_eq!(quotes.len(), 5, "five offers: {quotes:?}");
        let states: std::collections::BTreeSet<String> = quotes
            .iter()
            .filter_map(|row| row["state"].as_str().map(str::to_string))
            .collect();
        for state in ["draft", "sent", "accepted", "rejected", "superseded"] {
            assert!(
                states.contains(state),
                "missing quote state {state}: {states:?}"
            );
        }

        let sales = rows_of(
            handle,
            "SELECT issued_on, due_on FROM invoice WHERE state = 'issued' ORDER BY issued_on;",
        )
        .await;
        let months: std::collections::BTreeSet<String> = sales
            .iter()
            .filter_map(|row| row["issued_on"].as_str().map(|d| d[..7].to_string()))
            .collect();
        assert!(months.len() >= 3, "sales span three months: {months:?}");
        let earliest = sales
            .iter()
            .filter_map(|row| row["issued_on"].as_str())
            .min()
            .expect("an issue day");
        let oldest = (today - chrono::Duration::days(80))
            .format("%Y-%m-%d")
            .to_string();
        assert!(earliest <= oldest.as_str(), "an old sale: {earliest}");
        assert!(
            sales
                .iter()
                .any(|row| row["due_on"].as_str() == Some(today.to_string().as_str())),
            "one is due today: {sales:?}"
        );
        assert!(
            sales.iter().any(|row| row["due_on"]
                .as_str()
                .is_some_and(|due| due < today.to_string().as_str())),
            "one is late: {sales:?}"
        );
        assert!(
            number(
                handle,
                "SELECT count() AS count FROM invoice_payment GROUP ALL;"
            )
            .await
                > 0
        );

        let bills = rows_of(handle, "SELECT day FROM purchase_invoice ORDER BY day;").await;
        assert!(bills.len() >= 3, "purchase invoices: {bills:?}");
        let bill_months: std::collections::BTreeSet<String> = bills
            .iter()
            .filter_map(|row| row["day"].as_str().map(|d| d[..7].to_string()))
            .collect();
        assert!(
            bill_months.len() >= 3,
            "purchase invoices span three months: {bill_months:?}"
        );
        assert!(
            number(
                handle,
                "SELECT count() AS count FROM purchase_payment GROUP ALL;"
            )
            .await
                >= 3
        );
        assert!(
            number(
                handle,
                "SELECT count() AS count FROM journal_entry GROUP ALL;"
            )
            .await
                > 0
        );

        let metrics = registry
            .call(&ctx, "shell.metrics", json!({}))
            .await
            .expect("metrics");
        assert!(
            metrics["waitingForMe"].as_u64().unwrap_or(0) >= 2,
            "{metrics}"
        );
        assert!(metrics["myPending"].as_u64().unwrap_or(0) >= 1, "{metrics}");
        assert!(
            metrics["myActivities"].as_u64().unwrap_or(0) >= 3,
            "{metrics}"
        );
        let inbox = registry
            .call(&ctx, "approvals.inbox", json!({ "limit": 50 }))
            .await
            .expect("inbox");
        assert_eq!(inbox["rows"].as_array().map(Vec::len), Some(2), "{inbox}");
        let mine = registry
            .call(&ctx, "activities.mine", json!({}))
            .await
            .expect("mine");
        assert!(
            mine["today"].as_array().map(Vec::len).unwrap_or(0) >= 3,
            "{mine}"
        );

        let month = today.format("%Y-%m").to_string();
        let calendar = registry
            .call(&ctx, "calendar.month", json!({ "month": month }))
            .await
            .expect("calendar");
        let appointments = calendar["items"]
            .as_array()
            .expect("items")
            .iter()
            .filter(|item| item["module"] == "appointment")
            .count();
        assert!(appointments >= 4, "this week has appointments: {calendar}");
        let week_after = (today + chrono::Duration::days(4))
            .format("%Y-%m-%d")
            .to_string();
        let week_items = calendar["items"]
            .as_array()
            .expect("items")
            .iter()
            .filter(|item| {
                item["module"] == "appointment"
                    && item["day"].as_str().is_some_and(|day| {
                        day >= today.to_string().as_str() && day <= week_after.as_str()
                    })
            })
            .count();
        assert!(week_items >= 4, "appointments this week: {calendar}");

        let second = general_workspace(&db, "general_day_two").await;
        sow_for_show(&second, "general", "en")
            .await
            .expect("sown twice");
        assert_eq!(
            company_snapshot(handle).await,
            company_snapshot(second.handle()).await,
            "the same seed gives the same company"
        );
    }

    #[test]
    fn the_general_trade_words_are_in_turkish_english_and_german() {
        let value: toml::Value =
            toml::from_str(include_str!("../samples/general_trade.toml")).expect("the trade data");
        let mut tables = Vec::new();
        language_tables(&value, &mut tables);
        assert!(!tables.is_empty());
        for table in &tables {
            for language in ["tr", "en", "de"] {
                assert!(
                    table
                        .get(language)
                        .and_then(toml::Value::as_str)
                        .is_some_and(|word| !word.trim().is_empty()),
                    "{language}: {table:?}"
                );
            }
        }
        let products = value
            .get("product")
            .and_then(toml::Value::as_array)
            .expect("products");
        let first = products
            .first()
            .and_then(|row| row.get("name"))
            .expect("a product name");
        assert_eq!(in_language(first, "tr"), Value::String("Silgi".into()));
        assert_eq!(in_language(first, "en"), Value::String("Eraser".into()));
    }
}
