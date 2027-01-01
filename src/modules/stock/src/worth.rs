//! What stock is worth on a day (spec 079).
//!
//! The moving weighted average is kept by the database as goods move
//! (`stock_move_costs` in `schema.surql`): every line at a shelf leaves a
//! `stock_move_cost` row with what that company held of the product right
//! after it and what that was worth. A day's value is the company's last such
//! row of the day, so nothing is folded again here. FIFO is a report beside it,
//! from the receipts' own layers: the books stay on the average, since the
//! warehouse issues by expiry (ADR 0019).

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};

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
    /// The moving average on that day; none for stock nothing was ever paid
    /// for.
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
    pub corrections: Decimal,
    pub corrected: bool,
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
    product: String,
    company: String,
    sku: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Closing {
    product: String,
    company: String,
    last: Last,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Last {
    day: Option<String>,
    on_hand_qty: Decimal,
    on_hand_value: Decimal,
    average: Option<Decimal>,
    unvalued: Decimal,
    /// The moment of the line, so a landed cost or a bill's difference posted
    /// after it is added once and a later move already carries it.
    at: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Added {
    day: String,
    product: String,
    company: String,
    value: Decimal,
    posted_at: String,
}

/// What landed costs and suppliers' bills added to a product's value, or took
/// off it, after the last move the product had: one posted before that move is
/// already in its average, and adding it again would count it twice.
fn added_after(last: &Last, added: &[Added], product: &str, company: &str) -> Decimal {
    let Ok(last_at) = chrono::DateTime::parse_from_rfc3339(&last.at) else {
        return Decimal::ZERO;
    };
    added
        .iter()
        .filter(|row| {
            row.product == product
                && row.company == company
                && chrono::DateTime::parse_from_rfc3339(&row.posted_at).is_ok_and(|posted| {
                    last.day
                        .as_ref()
                        .map_or(posted > last_at, |day| (&row.day, posted) > (day, last_at))
                })
        })
        .fold(Decimal::ZERO, |sum, row| sum + row.value)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Layer {
    movement: String,
    sources: Vec<String>,
    movement_day: String,
    entered: String,
    on_hand_qty: Decimal,
    product: String,
    company: String,
    qty: Decimal,
    value: Decimal,
}

/// Every product with stock on `day`, its value at the moving average and
/// FIFO, by SKU.
pub async fn on_day(handle: &Handle, day: NaiveDate, timezone: &str) -> Result<Vec<Worth>> {
    // A line written before moves carried their day falls on the day its
    // moment is, where the workspace is: in UTC it can be the day before.
    let day_end = xlarge_platform::clock::LocalDay {
        date: day,
        timezone: timezone.to_string(),
    }
    .ends_at();
    let day = day.format("%Y-%m-%d").to_string();
    let (open, companies) = company::bound(handle);
    // A read over a workspace's data carries the platform's read deadline,
    // the database's own TIMEOUT, and the arithmetic runs on the CPU pool, not
    // on a Tokio worker.
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            // Pick the last line per product and company in one pass.
            // Entry time and the immutable move id break ties as the cost event
            // does, without a separate query for each running balance.
            "SELECT record::id(product) AS product,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    product.sku AS sku, product.name AS name
                 FROM stock_cost WHERE {READ_IN} {timeout};
             SELECT record::id(product) AS product,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    array::max([moved_on ?? time::format(at, '%Y-%m-%d'), at, move, {{
                        day: moved_on, on_hand_qty: on_hand_qty, on_hand_value: on_hand_value,
                        average: average, unvalued: unvalued, at: time::format(at, '%+')
                    }}])[3] AS last
                 FROM stock_move_cost
                 WHERE ((moved_on IS NOT NONE AND moved_on <= $day) OR (moved_on IS NONE AND at < type::datetime($day_end)))
                   {READ_AND}
                 GROUP BY product, company {timeout};
             -- A charge is shared by the units still there on its day.
             -- Keep departures too so we know how many units that was.
             SELECT record::id(product) AS product,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    record::id(move) AS movement,
                    (move.cost_sources ?? []).map(|$source| record::id($source)) AS sources,
                    qty, value, on_hand_qty, time::format(at, '%+') AS entered,
                    moved_on ?? time::format(at, '%Y-%m-%d') AS movement_day
                 FROM stock_move_cost
                 WHERE ((moved_on IS NOT NONE AND moved_on <= $day) OR (moved_on IS NONE AND at < type::datetime($day_end)))
                   {READ_AND}
                 ORDER BY movement_day DESC, at DESC, move DESC {timeout};
             -- What suppliers' bills added to the goods on the shelf, or took
             -- off them, on the days the books put it on 153.
             SELECT record::id(product) AS product,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    day, value, time::format(at, '%+') AS posted_at
                 FROM stock_value_share
                 WHERE day <= $day AND value != 0dec {READ_AND} {timeout};",
        ))
        .bind(("day", day.clone()))
        .bind(("day_end", day_end.to_rfc3339()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let held: Vec<Held> = response.take(0).map_err(AppError::from)?;
    let closing: Vec<Closing> = response.take(1).map_err(AppError::from)?;
    let mut last_by: HashMap<_, _> = closing
        .into_iter()
        .map(|line| ((line.product, line.company), line.last))
        .collect();
    let layers: Vec<Layer> = response.take(2).map_err(AppError::from)?;
    let mut added: Vec<Added> = response.take(3).map_err(AppError::from)?;
    // A landed line has no company of its own. The editor connection can name
    // the document's company; the predicate is the wall. A company session is
    // not granted that graph, and a missing parent must not read as
    // `company:the`.
    #[derive(Deserialize, SurrealValue)]
    struct Posted {
        day: String,
        product: String,
        company: String,
        minor: i64,
        places: u32,
        posted_at: String,
    }
    let mut landed = handle
        .conn()
        .query(
            "SELECT record::id(product) AS product,
                    record::id(landed.company ?? type::record('company', 'the')) AS company,
                    landed.day AS day, math::sum(amount) AS minor,
                    landed.places ?? 2 AS places,
                    time::format(landed.posted_at, '%+') AS posted_at
             FROM stock_landed_cost_line
             WHERE landed.state = 'posted' AND landed.day <= $day
               AND ($xl_open = true OR \
                    record::id(landed.company ?? type::record('company', 'the')) IN $xl_companies)
             GROUP BY product, company, day, places, posted_at;",
        )
        .bind(("day", day))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let landed: Vec<Posted> = landed.take(0).map_err(AppError::from)?;
    added.extend(landed.into_iter().map(|row| Added {
        day: row.day,
        product: row.product,
        company: row.company,
        value: Decimal::new(row.minor, row.places),
        posted_at: row.posted_at,
    }));
    // Every layer belongs to one product and company: grouping once turns the
    // old scan of all layers for every product into one pass over them,
    // so the work grows with the moves, not their square.
    let mut added_by: HashMap<(String, String), Vec<Added>> = HashMap::new();
    for row in added {
        added_by
            .entry((row.product.clone(), row.company.clone()))
            .or_default()
            .push(row);
    }
    // The arithmetic is the CPU's, not a Tokio worker's: a large workspace's
    // day must not hold the server's async threads while it is worked out.
    tokio::task::spawn_blocking(move || {
        // Only builds and transfers need the difference between the two
        // costs of a departure. Its output follows the same source links.
        let needed: std::collections::HashSet<_> = layers
            .iter()
            .flat_map(|l| l.sources.iter().cloned())
            .collect();
        let mut differences = HashMap::new();
        let mut layers_by: HashMap<(String, String), Vec<Layer>> = HashMap::new();
        for mut layer in layers.into_iter().rev() {
            let key = (layer.product.clone(), layer.company.clone());
            let own = layers_by.entry(key.clone()).or_default();
            for source in &layer.sources {
                layer.value += differences
                    .get(&(layer.company.clone(), source.clone()))
                    .copied()
                    .unwrap_or(Decimal::ZERO);
            }
            if needed.contains(&layer.movement) {
                let charges = added_by
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .filter(|c| (&c.day, &c.posted_at) < (&layer.movement_day, &layer.entered))
                    .collect::<Vec<_>>();
                let balance = |qty| {
                    fifo(own, &layer.product, &layer.company, qty)
                        + fifo_charges(own, charges.iter().copied(), qty)
                };
                let issued = balance(layer.on_hand_qty - layer.qty) - balance(layer.on_hand_qty);
                differences.insert(
                    (layer.company.clone(), layer.movement.clone()),
                    issued + layer.value,
                );
            }
            own.push(layer);
        }
        let mut out: Vec<Worth> = held
            .into_iter()
            .filter_map(|row| {
                let key = (row.product.clone(), row.company.clone());
                let last = last_by
                    .remove(&key)
                    .filter(|last| last.on_hand_qty > Decimal::ZERO)?;
                let own = layers_by.get(&key).map(Vec::as_slice).unwrap_or(&[]);
                let own_added = added_by.get(&key).map(Vec::as_slice).unwrap_or(&[]);
                let extra = added_after(&last, own_added, &row.product, &row.company);
                let value = last.on_hand_value + extra;
                Some(Worth {
                    // A cheaper bill can take off more than the newest layers
                    // alone are worth; goods on a shelf are never below nought.
                    fifo: (fifo(own, &row.product, &row.company, last.on_hand_qty)
                        + fifo_charges(own, own_added.iter(), last.on_hand_qty))
                    .max(Decimal::ZERO),
                    product: row.product,
                    company: row.company,
                    sku: row.sku.unwrap_or_default(),
                    name: row.name.unwrap_or_default(),
                    qty: last.on_hand_qty,
                    // Bills and freight can change the value between moves.
                    // Keep an unknown cost unknown on an unpriced shelf.
                    average: last.average.map(|known| {
                        if extra.is_zero() {
                            known
                        } else {
                            value / last.on_hand_qty
                        }
                    }),
                    value,
                    unvalued: last.unvalued,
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

/// FIFO consumes older units first. Of the units held when freight or
/// a bill was recorded, only those behind all newer arrivals remain.
fn fifo_charges<'a>(
    layers: &[Layer],
    charges: impl Iterator<Item = &'a Added>,
    qty: Decimal,
) -> Decimal {
    charges
        .map(|charge| {
            let mut left = qty;
            for layer in layers.iter().rev() {
                if (&layer.movement_day, &layer.entered) <= (&charge.day, &charge.posted_at) {
                    return if layer.on_hand_qty > Decimal::ZERO {
                        charge.value * left.min(layer.on_hand_qty) / layer.on_hand_qty
                    } else {
                        Decimal::ZERO
                    };
                }
                left -= layer.qty.max(Decimal::ZERO);
                if left <= Decimal::ZERO {
                    break;
                }
            }
            Decimal::ZERO
        })
        .sum()
}

/// What `qty` on hand is worth first in, first out: the newest priced layers
/// cover it, since the oldest went first. Stock no layer covers counts at
/// nothing, as it does at the average.
fn fifo(layers: &[Layer], product: &str, company: &str, qty: Decimal) -> Decimal {
    let mut left = qty;
    let mut worth = Decimal::ZERO;
    for layer in layers.iter().rev().filter(|layer| {
        layer.qty > Decimal::ZERO && layer.product == product && layer.company == company
    }) {
        if left <= Decimal::ZERO {
            break;
        }
        let taken = layer.qty.min(left);
        worth += layer.value * taken / layer.qty;
        left -= taken;
    }
    worth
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
    let corrections = xlarge_platform::books::stock_corrections(handle, day).await?;
    Ok(Totals {
        corrections,
        corrected: !corrections.is_zero(),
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
                movement: String::new(),
                sources: vec![],
                entered: String::new(),
                movement_day: String::new(),
                on_hand_qty: Decimal::ZERO,
                product: "p".into(),
                company: "a".into(),
                qty: d("10"),
                value: d("30"),
            },
            Layer {
                movement: String::new(),
                sources: vec![],
                entered: String::new(),
                movement_day: String::new(),
                on_hand_qty: Decimal::ZERO,
                product: "p".into(),
                company: "a".into(),
                qty: d("10"),
                value: d("20"),
            },
            Layer {
                movement: String::new(),
                sources: vec![],
                entered: String::new(),
                movement_day: String::new(),
                on_hand_qty: Decimal::ZERO,
                product: "q".into(),
                company: "a".into(),
                qty: d("5"),
                value: d("500"),
            },
            Layer {
                movement: String::new(),
                sources: vec![],
                entered: String::new(),
                movement_day: String::new(),
                on_hand_qty: Decimal::ZERO,
                product: "p".into(),
                company: "b".into(),
                qty: d("10"),
                value: d("1000"),
            },
        ];
        let layers: Vec<_> = layers.into_iter().rev().collect();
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
