//! Sales queued at the till while the server is unreachable (spec 178).
//!
//! The web client keeps each sale with a local number and prints a receipt
//! from that payload. When the line is back the queue is sent once; each
//! sale carries an idempotency key, so a queue sent twice writes each sale
//! once.
//!
//! The key names its sale from the moment the draft is made. A flush that finds
//! one looks at that sale: completed, it is the answer; numbered and not
//! completed, it is finished; still a draft, it is put away and rung up anew.
//! So a reply that was lost, or a server that stopped, leaves nothing the next
//! flush does not settle.

use chrono::{DateTime, Duration, Utc};
use rust_decimal::Decimal;
use xlarge_platform::clock::LocalDay;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{ids, once};

use crate::counter::{self, Queued};
use crate::model::{
    Flushed, FlushedSale, NewLine, NewSale, OfflineQueue, Paying, QueuedSale, Sale,
};

/// Format a receipt from a queued sale, with no write: the till prints this
/// while it is offline.
pub fn queued_receipt(sale: &QueuedSale, currency: &str) -> serde_json::Value {
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let mut rows = Vec::new();
    let mut net = Decimal::ZERO;
    for (at, queued) in sale.lines.iter().enumerate() {
        let price = queued.price.unwrap_or(Decimal::ZERO);
        let line_net = queued.qty * price;
        net += line_net;
        rows.push(serde_json::json!({
            "position": at + 1,
            "sku": queued.product,
            "name": queued.name.clone().unwrap_or_else(|| queued.product.clone()),
            "qty": queued.qty,
            "price": price,
            "net": line_net,
            "gross": line_net,
        }));
    }
    let heading = vec![
        line("pos.field.local_code", sale.local_code.clone()),
        line("pos.field.code", sale.local_code.clone()),
    ];
    let closing = vec![
        line("pos.field.net", net.to_string()),
        line("pos.field.gross", format!("{net} {currency}")),
        line(
            "pos.field.cash",
            sale.cash.map(|a| a.to_string()).unwrap_or_default(),
        ),
        line(
            "pos.field.card",
            sale.card.map(|a| a.to_string()).unwrap_or_default(),
        ),
        line(
            "pos.field.transfer",
            sale.transfer.map(|a| a.to_string()).unwrap_or_default(),
        ),
    ];
    serde_json::json!({
        "rows": rows,
        "printed": { "heading": heading, "closing": closing },
        "localCode": sale.local_code,
        "currency": currency,
    })
}

/// A queue key can name a sale even when it has no local code yet.
/// Only that queue may resume it or give the key back after a refusal.
pub(crate) async fn owns(ctx: &Ctx, id: &str) -> Result<bool> {
    let found: Vec<String> = ctx.handle().conn()
        .query("SELECT VALUE key FROM pos_offline_key WHERE sale = type::record('pos_sale', $id) LIMIT 1")
        .bind(("id", id.to_string())).await.map_err(AppError::from)?
        .take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

const MAX_OFFLINE_AGE: Duration = Duration::days(30);

/// One server sample per transmission. Subtracting the till's elapsed time
/// cancels a constant clock error, even across a local midnight or DST change.
#[derive(Clone, Copy)]
struct Transmission {
    received: DateTime<Utc>,
    till_now: Option<DateTime<Utc>>,
}

pub(crate) struct Booking {
    pub session: String,
    pub at: DateTime<Utc>,
    pub day: String,
    pub till_at: Option<DateTime<Utc>>,
    pub reason: Option<&'static str>,
}

/// Why the books no longer take a sale on the day of `at`: its month is
/// closed, or a later one, whose opening balance that day is part of.
async fn closed_since(ctx: &Ctx, at: DateTime<Utc>) -> Result<Option<&'static str>> {
    let day = |at| LocalDay::of(at, ctx.timezone()).date.to_string();
    let mut asked = ctx
        .handle()
        .conn()
        .query(
            "RETURN fn::books_closed($day);
             RETURN fn::books_closed_between($day, $today);",
        )
        .bind(("day", day(at)))
        .bind(("today", day(ctx.now())))
        .await?
        .check()?;
    let own: Option<bool> = asked.take(0)?;
    let since: Option<bool> = asked.take(1)?;
    Ok(if own == Some(true) {
        Some("closed")
    } else if since == Some(true) {
        Some("closed_later")
    } else {
        None
    })
}

impl Transmission {
    fn corrected(
        self,
        sold: Option<DateTime<Utc>>,
    ) -> std::result::Result<DateTime<Utc>, &'static str> {
        let age = self.till_now.ok_or("missing")? - sold.ok_or("missing")?;
        if age < Duration::zero() {
            return Err("future");
        }
        if age > MAX_OFFLINE_AGE {
            return Err("old");
        }
        self.received.checked_sub_signed(age).ok_or("old")
    }

    async fn book(self, ctx: &Ctx, till: &str, sold: Option<DateTime<Utc>>) -> Result<Booking> {
        let mut candidate = self.corrected(sold);
        if let Ok(at) = candidate
            && let Some(reason) = closed_since(ctx, at).await?
        {
            candidate = Err(reason);
        }
        // The day it came in, unless that one closed too while the sale
        // waited for a manager. Then it is today.
        let arrival = if candidate.is_err() && closed_since(ctx, self.received).await?.is_some() {
            ctx.now()
        } else {
            self.received
        };
        let handle = ctx.handle();
        let (open, companies) = company::bound(handle);
        // A counted shift still owns sales rung up during its interval. When
        // there is no match use the current drawer, or the last counted one
        // if the shop has closed for the night.
        let mut answer = handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT record::id(id) AS id, opened_at, closed_at FROM pos_session
             WHERE till = type::record('pos_till', $till) AND opened_at <= type::datetime($at)
             AND (closed_at = NONE OR (counted_at ?? closed_at) >= type::datetime($at)){READ_AND}
             ORDER BY opened_at DESC LIMIT 1;
             SELECT record::id(id) AS id, opened_at FROM pos_session
             WHERE till = type::record('pos_till', $till){READ_AND}
             ORDER BY opened_at DESC LIMIT 1"
            ))
            .bind(("till", till.to_owned()))
            .bind(("at", candidate.unwrap_or(self.received).to_rfc3339()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await?;
        #[derive(surrealdb::types::SurrealValue)]
        struct Shift {
            id: String,
        }
        let matched: Vec<Shift> = answer.take(0)?;
        let latest: Vec<Shift> = answer.take(1)?;
        let session = if let Some(shift) = matched.into_iter().next() {
            shift.id
        } else {
            candidate = candidate.and(Err("session"));
            latest
                .into_iter()
                .next()
                .ok_or_else(|| AppError::new("pos.no_open_session"))?
                .id
        };
        let at = candidate.unwrap_or(arrival);
        Ok(Booking {
            session,
            at,
            day: LocalDay::of(at, ctx.timezone()).date.to_string(),
            till_at: sold,
            reason: candidate.err(),
        })
    }
}

/// Send the till's queued sales. A key already kept answers the sale it
/// wrote, and writes nothing.
pub async fn flush(ctx: &Ctx, queue: OfflineQueue) -> Result<Flushed> {
    if queue.sales.is_empty() {
        return Err(AppError::new("pos.offline_empty").on_field("sales"));
    }
    let sent = Transmission {
        received: ctx.received_at(),
        till_now: queue.till_now,
    };
    let till = counter::till(ctx.handle(), &queue.till).await?;
    if !till.active {
        return Err(AppError::new("pos.till_closed").on_field("till"));
    }
    let mut sales = Vec::new();
    for item in queue.sales {
        sales.push(flush_one(ctx, &till.id, item, sent).await?);
    }
    Ok(Flushed { sales })
}

async fn flush_one(
    ctx: &Ctx,
    till: &str,
    item: QueuedSale,
    sent: Transmission,
) -> Result<FlushedSale> {
    let key = item.key.trim();
    if key.is_empty() || key.len() > once::LONGEST_KEY || !key.chars().all(|c| c.is_ascii_graphic())
    {
        return Err(AppError::new("pos.bad_offline_key").on_field("key"));
    }
    let local = item.local_code.trim();
    if local.is_empty() || local.len() > 40 {
        return Err(AppError::new("pos.bad_local_code").on_field("localCode"));
    }
    if item.lines.is_empty() {
        return Err(AppError::new("pos.no_lines").on_field("lines"));
    }
    let kept = look(ctx, key).await?;
    if let (Some(id), Some("completed" | "reversed")) =
        (kept.sale.as_deref(), kept.state.as_deref())
    {
        let sale = counter::sale(ctx, id).await?;
        return Ok(FlushedSale {
            local_code: sale
                .row
                .local_code
                .clone()
                .unwrap_or_else(|| local.to_string()),
            sale,
            repeated: true,
        });
    }
    // A sale that cannot be completed is neither rung up nor finished: it
    // stays in the till's queue, as it is.
    ctx.refuse_read_only("stock", "pos.complete")?;
    if let (Some(id), Some("completing")) = (kept.sale.as_deref(), kept.state.as_deref()) {
        let sale = counter::sale(ctx, id).await?;
        // An earlier version named the sale on its key only once it was
        // completed: its goods may be half out, and a person looks at it.
        if !kept.named && sale.row.atomic_handover != Some(true) {
            return Err(in_flight());
        }
        return match counter::finish_sale(ctx, &sale).await {
            Ok(sale) => Ok(rung_up(local, sale)),
            Err(err) => Err(put_away(ctx, key, id, err).await),
        };
    }
    let id = ids::new_id();
    let queued = Queued {
        booking: sent.book(ctx, till, item.sold_at).await?,
        key,
        local,
        left: kept.sale.as_deref(),
    };
    match ring_up(ctx, till, &item, &id, queued).await {
        Ok(sale) => Ok(rung_up(local, sale)),
        Err(err) => Err(put_away(ctx, key, &id, err).await),
    }
}

fn rung_up(local: &str, sale: Sale) -> FlushedSale {
    FlushedSale {
        local_code: local.to_string(),
        sale,
        repeated: false,
    }
}

fn in_flight() -> AppError {
    AppError::conflict("pos.offline_in_flight").on_field("key")
}

/// What became of a key so far.
#[derive(Default, serde::Deserialize)]
struct Kept {
    /// The sale it names. An earlier version named the sale only once it was
    /// completed, so a stop left a key without one: what it had numbered by
    /// then is found by the till's own number, among those no key names.
    sale: Option<String>,
    named: bool,
    state: Option<String>,
}

async fn look(ctx: &Ctx, key: &str) -> Result<Kept> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "LET $key_row = (SELECT * FROM pos_offline_key WHERE key = $key)[0];
             LET $sale = IF $key_row = NONE {{ NONE }}
                 ELSE IF $key_row.sale != NONE {{ $key_row.sale }}
                 ELSE {{ (SELECT id, created_at FROM pos_sale
                     WHERE till = $key_row.till AND local_code = $key_row.local_code
                       AND created_at >= $key_row.created_at
                       AND state IN ['completing', 'completed', 'reversed']
                       AND id NOT IN (SELECT VALUE sale FROM pos_offline_key
                           WHERE local_code = $key_row.local_code AND sale != NONE){READ_AND}
                     ORDER BY created_at LIMIT 1)[0].id }};
             RETURN IF $sale = NONE {{ NONE }} ELSE {{ {{
                 sale: record::id($sale),
                 named: $key_row.sale != NONE,
                 state: (SELECT VALUE state
                     FROM type::record('pos_sale', record::id($sale)))[0]
             }} }};",
        ))
        .bind(("key", key.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<serde_json::Value> = response.take(2).map_err(AppError::from)?;
    found
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| AppError::internal("action.bad_output"))
        .map(Option::unwrap_or_default)
}

/// A try that was refused gives its key back with its draft, so the same sale
/// can be sent again. A sale that may have been completed keeps its key: the
/// next flush finds out what became of it.
async fn put_away(ctx: &Ctx, key: &str, id: &str, err: AppError) -> AppError {
    if err.outcome_is_unknown() {
        return err;
    }
    let (open, companies) = company::bound(ctx.handle());
    let given_back = ctx
        .handle()
        .guarded(format!(
            "LET $sale = type::record('pos_sale', $id);
             LET $mine = array::len((SELECT VALUE id FROM pos_offline_key
                 WHERE key = $key AND sale = $sale)) > 0;
             IF $mine AND ((SELECT VALUE state FROM $sale)[0] ?? 'draft') IN ['draft', 'failed'] {{
                 DELETE pos_offline_key WHERE key = $key;
                 DELETE type::record('pos_sale', $id) WHERE state = 'draft'{READ_AND};
             }};
             RETURN $mine;",
        ))
        .bind("key", key)
        .bind("id", id)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await
        .and_then(|mut done| done.answer::<Option<bool>>());
    match given_back {
        // Somebody else sent the same sale and took the key over, with the
        // draft this try was filling.
        Ok(Some(false))
            if matches!(
                err.code.as_str(),
                "pos.stale" | "pos.no_such_sale" | "pos.not_a_draft" | "db.duplicate"
            ) =>
        {
            in_flight()
        }
        Ok(_) => err,
        Err(kept) => {
            tracing::warn!(kind = %kept.code, "a queued sale's key was not given back");
            err
        }
    }
}

async fn ring_up(
    ctx: &Ctx,
    till: &str,
    item: &QueuedSale,
    id: &str,
    queued: Queued<'_>,
) -> Result<Sale> {
    let opening = NewSale {
        till: till.to_string(),
        partner: item.partner.clone(),
    };
    let mut draft = counter::open_queued(ctx, opening, id, queued).await?;
    for queued in &item.lines {
        draft = counter::add_line(
            ctx,
            NewLine {
                id: id.to_string(),
                version: draft.row.version,
                product: queued.product.clone(),
                qty: queued.qty,
                price: None,
            },
        )
        .await?;
    }
    counter::complete(
        ctx,
        Paying {
            id: id.to_string(),
            version: draft.row.version,
            cash: item.cash,
            card: item.card,
            transfer: item.transfer,
        },
    )
    .await
}
