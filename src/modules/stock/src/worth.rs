//! What stock is worth on a day (spec 079).
//!
//! A movement keeps the cost it had at entry. Its date determines when
//! that signed amount appears in the report. The books use moving average.
//! FIFO consumes the oldest available layers in entry order (ADR 0019).

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};

pub(crate) mod checkpoint;

/// One product's stock on a day, as the value screen lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Worth {
    pub product: String,
    pub company: String,
    pub sku: String,
    pub name: String,
    /// On every shelf of this company.
    pub qty: Decimal,
    /// The moving average on that day, also of a shelf below zero that
    /// carries a value; none for stock nothing was ever paid for.
    pub average: Option<Decimal>,
    /// At the moving average: what the books say.
    pub value: Decimal,
    /// First in, first out, from the receipts' layers: a report beside it.
    pub fifo: Decimal,
    /// How much of it went onto a shelf with no price to put it in at, and
    /// is counted at nothing: said, so nobody reads the total as whole.
    pub unvalued: Decimal,
}

/// A day's totals.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub day: String,
    pub products: usize,
    pub value: Decimal,
    pub fifo: Decimal,
    /// Products some of whose stock carries no price.
    pub unvalued_products: usize,
}

/// The day a screen read for a period asks about: the period's last day, never
/// after today, which has no stock yet.
pub fn day_of(period: Option<&serde_json::Value>, today: NaiveDate) -> NaiveDate {
    period
        .and_then(|period| period.get("to"))
        .and_then(|to| to.as_str())
        .and_then(|to| NaiveDate::parse_from_str(to, "%Y-%m-%d").ok())
        .map_or(today, |to| to.min(today))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Held {
    revision: Option<String>,
    product: String,
    company: String,
    sku: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Change {
    product: String,
    company: String,
    variant: Option<String>,
    at: String,
    day: Option<String>,
    qty: Decimal,
    value: Decimal,
    unvalued: Option<Decimal>,
    /// What the goods settled of the sales before them: off the value.
    settled: Option<Decimal>,
    /// A late sale undone: how many it puts on the shelf, and at what. The
    /// rest of it was still missing. NONE on every other line.
    there: Option<Decimal>,
    there_value: Option<Decimal>,
    /// The line left nothing on the shelf, worth nothing. None of a charge.
    emptied: Option<bool>,
}

#[derive(Default, Serialize, Deserialize, PartialEq)]
struct Pool {
    layers: std::collections::VecDeque<(Decimal, Decimal)>,
    units: Decimal,
    #[serde(default)]
    shortage: Decimal,
    charges: Decimal,
    unvalued: Decimal,
    /// What the signed costs so far come to.
    #[serde(default)]
    worth: Decimal,
}

impl Pool {
    /// Apply in entry order. The date selects the bucket for the resulting
    /// cost, never the layers available when a delivery was entered. Answers
    /// what the line moved: its cost, FIFO's, and what of it has no price.
    ///
    /// An older build called an emptied shelf worth nothing without writing
    /// what that took off: a return after a dearer bill, the remainder of a
    /// division. Its rows stay as they are, and the line that emptied the
    /// shelf takes the rest here. Goods still on their way keep theirs.
    fn apply(&mut self, change: &Change) -> (Decimal, Decimal, Decimal) {
        // Of a late sale undone, what was still missing is missing no more.
        // The rest is there, at a price of its own.
        let there = change.there.unwrap_or(change.qty);
        let there_value = change.there_value.unwrap_or(change.value);
        let missing = change.qty - there;
        let (mut fifo, mut unvalued) = (Decimal::ZERO, Decimal::ZERO);
        if !missing.is_zero() {
            (fifo, unvalued) =
                self.move_units(missing, change.value - there_value, change.unvalued);
        }
        if missing.is_zero() || !there.is_zero() {
            let more = self.move_units(there, there_value, change.unvalued);
            fifo += more.0;
            unvalued += more.1;
        }
        // The layers have already dropped what the sales before took.
        let mut value = change.value - change.settled.unwrap_or_default();
        self.worth += value;
        if change.emptied == Some(true) && self.units.is_zero() && self.shortage.is_zero() {
            value -= std::mem::take(&mut self.worth);
        }
        (value, fifo, unvalued)
    }

    fn move_units(
        &mut self,
        qty: Decimal,
        value: Decimal,
        unvalued: Option<Decimal>,
    ) -> (Decimal, Decimal) {
        let old = self.unvalued;
        self.unvalued = unvalued.unwrap_or(old);
        let unvalued = self.unvalued - old;
        if qty.is_zero() {
            self.charges += value;
            return (value, unvalued);
        }
        if qty > Decimal::ZERO {
            // The till has already sold the first units of this receipt.
            // Keep only the remainder as a layer for future sales.
            let covered = qty.min(self.shortage);
            self.shortage -= covered;
            let left = qty - covered;
            if left.is_zero() {
                return (Decimal::ZERO, unvalued);
            }
            let remaining = if covered.is_zero() {
                value
            } else {
                value * left / qty
            };
            self.layers.push_back((left, remaining));
            self.units += left;
            return (remaining, unvalued);
        }
        let mut needed = (-qty).min(self.units);
        self.shortage += -qty - needed;
        let mut issued = if needed == self.units {
            self.charges
        } else {
            self.charges * needed / self.units
        };
        self.charges -= issued;
        self.units -= needed;
        while needed > Decimal::ZERO {
            let Some((units, cost)) = self.layers.pop_front() else {
                break;
            };
            if units <= needed {
                issued += cost;
                needed -= units;
            } else {
                let share = cost * needed / units;
                issued += share;
                self.layers.push_front((units - needed, cost - share));
                break;
            }
        }
        (-issued, unvalued)
    }
}

#[derive(Default, Serialize, Deserialize, PartialEq)]
struct Amounts {
    qty: Decimal,
    value: Decimal,
    fifo: Decimal,
    unvalued: Decimal,
}

/// Every product with stock or outstanding value on the requested day.
pub async fn on_day(handle: &Handle, day: NaiveDate, timezone: &str) -> Result<Vec<Worth>> {
    let day_end = xlarge_platform::clock::LocalDay {
        date: day,
        timezone: timezone.to_string(),
    }
    .ends_at();
    let held = checkpoint::products(handle).await?;
    if held.is_empty() {
        return Ok(Vec::new());
    }
    let mut sums = match checkpoint::read(handle, &held, &day.to_string(), day_end, false).await? {
        Some(sums) => sums,
        None => unversioned(handle, day, day_end).await?,
    };
    tokio::task::spawn_blocking(move || {
        let mut out: Vec<Worth> = held
            .into_iter()
            .filter_map(|row| {
                let sum = sums.remove(&(row.company.clone(), row.product.clone()))?;
                if sum.qty.is_zero() && sum.value.is_zero() && sum.fifo.is_zero() {
                    return None;
                }
                Some(Worth {
                    company: row.company,
                    product: row.product,
                    sku: row.sku.unwrap_or_default(),
                    name: row.name.unwrap_or_default(),
                    qty: sum.qty,
                    value: sum.value,
                    fifo: sum.fifo,
                    average: ((sum.qty > Decimal::ZERO && sum.qty > sum.unvalued)
                        || (sum.qty < Decimal::ZERO && sum.value < Decimal::ZERO))
                        .then(|| sum.value / sum.qty),
                    unvalued: sum.unvalued,
                })
            })
            .collect();
        out.sort_by(|a, b| {
            a.sku
                .cmp(&b.sku)
                .then_with(|| a.company.cmp(&b.company))
                .then_with(|| a.product.cmp(&b.product))
        });
        out
    })
    .await
    .map_err(|_| AppError::internal("stock.value_task_failed"))
}

/// Goods between two shelves change nothing here, on their way too. What they
/// settled as they arrived does, and is all that is read of them.
const COUNTS: &str = "reason NOT IN
    (IF settled = NONE THEN ['transit', 'transfer'] ELSE [] END)";
const MOVED: &str = "
    IF reason IN ['transit', 'transfer'] THEN 0dec ELSE qty END AS qty,
    IF reason IN ['transit', 'transfer'] THEN 0dec ELSE value END AS value,
    IF reason IN ['transit', 'transfer'] THEN NONE ELSE unvalued END AS unvalued,
    settled, there, there_value, on_hand_qty = 0dec AND on_hand_value = 0dec AS emptied";
/// What a line of a landed cost put on the stock value: on the goods' own size.
/// The version before put it on the product, and wrote no `left_already`.
const LANDED: &str = "
    IF move.variant = NONE OR left_already = NONE THEN NONE
        ELSE record::id(move.variant) END AS variant,
    <decimal>(amount - (left_already ?? 0))
        / [1dec,10dec,100dec,1000dec,10000dec][landed.places ?? 2] AS value";

// Imports can expose unversioned rows before the upgrade checkpoint.
// A single batch read still answers from immutable changes in that case.
async fn unversioned(
    handle: &Handle,
    day: NaiveDate,
    day_end: chrono::DateTime<chrono::Utc>,
) -> Result<HashMap<(String, String), Amounts>> {
    let (open, companies) = company::bound(handle);
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle.company_read().conn().query(format!(
        "SELECT record::id(product) AS product,
                record::id(company ?? type::record('company', 'the')) AS company,
                IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant, time::format(at, '%+') AS at,
                moved_on AS day, {MOVED}
         FROM stock_move_cost WHERE {COUNTS}
            {READ_AND} ORDER BY at, id {timeout};
         SELECT record::id(product) AS product,
                record::id(company ?? type::record('company', 'the')) AS company,
                IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant, time::format(at, '%+') AS at,
                day, 0dec AS qty, value
         FROM stock_value_share WHERE value != 0dec {READ_AND} {timeout};
         SELECT record::id(product) AS product,
                record::id(landed.company ?? type::record('company', 'the')) AS company,
                time::format(landed.posted_at ?? landed.at, '%+') AS at,
                landed.day AS day, 0dec AS qty,
                {LANDED}
         FROM stock_landed_cost_line WHERE landed.state = 'posted'
            AND ($xl_open = true OR record::id(landed.company ?? type::record('company', 'the')) IN $xl_companies)
            {timeout};"
    )).bind(("xl_open", open)).bind(("xl_companies", companies)).await?.check()?;
    let mut changes: Vec<Change> = response.take(0)?;
    changes.extend(response.take::<Vec<Change>>(1)?);
    changes.extend(response.take::<Vec<Change>>(2)?);
    tokio::task::spawn_blocking(move || {
        changes.sort_by_cached_key(|line| chrono::DateTime::parse_from_rfc3339(&line.at).ok());
        let mut pools = HashMap::new();
        let mut sums = HashMap::new();
        let day = day.to_string();
        for line in changes {
            let pool = pools
                .entry((
                    line.company.clone(),
                    line.product.clone(),
                    line.variant.clone(),
                ))
                .or_insert_with(Pool::default);
            let (value, fifo, unvalued) = pool.apply(&line);
            let included = match &line.day {
                Some(date) => date <= &day,
                None => chrono::DateTime::parse_from_rfc3339(&line.at).is_ok_and(|at| at < day_end),
            };
            if included {
                let sum = sums
                    .entry((line.company, line.product))
                    .or_insert_with(Amounts::default);
                sum.qty += line.qty;
                sum.value += value;
                sum.fifo += fifo;
                sum.unvalued += unvalued;
            }
        }
        sums
    })
    .await
    .map_err(|_| AppError::internal("stock.value_task_failed"))
}

#[cfg(test)]
#[derive(Debug, Deserialize, SurrealValue)]
struct Layer {
    product: String,
    company: String,
    qty: Decimal,
    value: Decimal,
}

#[cfg(test)]
/// What `qty` on hand is worth first in, first out: the newest priced layers
/// cover it, since the oldest went first. Stock no layer covers counts at
/// nothing, as it does at the average.
fn fifo(layers: &[Layer], product: &str, company: &str, qty: Decimal) -> Decimal {
    let mut pool = Pool::default();
    let mut worth = Decimal::ZERO;
    for layer in layers
        .iter()
        .rev()
        .filter(|layer| layer.product == product && layer.company == company)
    {
        worth += pool.move_units(layer.qty, layer.value, None).0;
    }
    worth
        + pool
            .move_units((qty - pool.units).min(Decimal::ZERO), Decimal::ZERO, None)
            .0
}

/// A page of a day's stock, by SKU.
pub async fn page(
    handle: &Handle,
    day: NaiveDate,
    timezone: &str,
    asked: &Page,
) -> Result<Listing<Worth>> {
    let all = on_day(handle, day, timezone).await?;
    let after = asked.cursor.as_deref().map(Cursor::decode).transpose()?;
    let limit = asked.limit() as usize;
    let rest: Vec<Worth> = all
        .into_iter()
        .filter(|row| {
            after.as_ref().is_none_or(|at| {
                let sku = at.sort.clone().unwrap_or_default();
                let key = format!("{}:{}", row.company, row.product);
                (row.sku.as_str(), key.as_str()) > (sku.as_str(), at.id.as_str())
            })
        })
        .collect();
    let more = rest.len() > limit;
    let rows: Vec<Worth> = rest.into_iter().take(limit).collect();
    let next_cursor = if more {
        rows.last().map(|row| {
            Cursor::at(row.sku.clone(), format!("{}:{}", row.company, row.product)).encode()
        })
    } else {
        None
    };
    Ok(Listing { rows, next_cursor })
}

/// A day's totals: what the books say stock is worth, and FIFO beside it.
pub async fn totals(handle: &Handle, day: NaiveDate, timezone: &str) -> Result<Totals> {
    let all = on_day(handle, day, timezone).await?;
    Ok(Totals {
        day: day.format("%Y-%m-%d").to_string(),
        products: all.len(),
        value: all.iter().map(|row| row.value).sum(),
        fifo: all.iter().map(|row| row.fifo).sum(),
        unvalued_products: all
            .iter()
            .filter(|row| row.unvalued > Decimal::ZERO)
            .count(),
    })
}

/// Stock on the management overview (spec 079): what it was worth at the end
/// of the period, never after today, against the end of the period before.
pub async fn overview(
    handle: &Handle,
    period: &xlarge_platform::clock::Period,
    today: NaiveDate,
    timezone: &str,
) -> Result<serde_json::Value> {
    let now = totals(handle, period.to.min(today), timezone).await?;
    let before = totals(handle, period.before_to.min(today), timezone).await?;
    Ok(serde_json::json!({
        "value": now.value,
        "valueChange": xlarge_platform::clock::Period::change_of(now.value, before.value),
        "unvaluedProducts": now.unvalued_products,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("a decimal")
    }

    #[test]
    fn fifo_keeps_the_newest_layers() {
        let layers = vec![
            Layer {
                product: "p".into(),
                company: "a".into(),
                qty: d("10"),
                value: d("30"),
            },
            Layer {
                product: "p".into(),
                company: "a".into(),
                qty: d("10"),
                value: d("20"),
            },
            Layer {
                product: "q".into(),
                company: "a".into(),
                qty: d("5"),
                value: d("500"),
            },
            Layer {
                product: "p".into(),
                company: "b".into(),
                qty: d("10"),
                value: d("1000"),
            },
        ];
        // Newest first: 10 at 3, then 10 at 2. Fifteen on hand: 10×3 + 5×2.
        assert_eq!(fifo(&layers, "p", "a", d("15")), d("40"));
        assert_eq!(fifo(&layers, "p", "a", d("25")), d("50"));
        assert_eq!(fifo(&layers, "q", "a", d("1")), d("100"));
        assert_eq!(fifo(&layers, "r", "a", d("1")), d("0"));
        assert_eq!(fifo(&layers, "p", "b", d("2")), d("200"));
    }

    #[test]
    fn a_day_is_the_period_s_last_never_after_today() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 10).expect("a day");
        let asked = serde_json::json!({ "to": "2026-09-30" });
        assert_eq!(
            day_of(Some(&asked), today),
            NaiveDate::from_ymd_opt(2026, 9, 30).expect("a day")
        );
        let later = serde_json::json!({ "to": "2026-12-31" });
        assert_eq!(day_of(Some(&later), today), today);
        assert_eq!(day_of(None, today), today);
    }

    /// The event costs a line as it is written and the upgrade's catching up
    /// costs the lines written before; they run the same words, or an
    /// upgraded workspace and a new one would value the same goods apart.
    #[test]
    fn the_catch_up_costs_a_line_as_the_event_does() {
        let bodies: Vec<&str> = crate::SCHEMA
            .split("-- a line costed: begin")
            .skip(1)
            .map(|rest| rest.split("-- a line costed: end").next().unwrap_or(""))
            .collect();
        assert_eq!(bodies.len(), 2, "the event's and the catch-up's");
        assert_eq!(bodies[0], bodies[1]);
        assert!(bodies[0].contains("SELECT VALUE id FROM stock_move_cost WHERE move = $move_id"));
        assert!(bodies[0].contains("DELETE type::record('stock_move_cost',"));
        assert!(bodies[0].contains("CREATE stock_move_cost"));
    }
}
