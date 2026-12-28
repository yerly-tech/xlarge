//! Sales queued at the till while the server is unreachable (spec 178).
//!
//! The web client keeps each sale with a local number and prints a receipt
//! from that payload. When the line is back the queue is sent once; each
//! sale carries an idempotency key, so a queue sent twice writes each sale
//! once.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::once;

use crate::counter;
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

/// Send the till's queued sales. A key already kept answers the sale it
/// wrote, and writes nothing.
pub async fn flush(ctx: &Ctx, queue: OfflineQueue) -> Result<Flushed> {
    if queue.sales.is_empty() {
        return Err(AppError::new("pos.offline_empty").on_field("sales"));
    }
    let till = counter::till(ctx.handle(), &queue.till).await?;
    if !till.active {
        return Err(AppError::new("pos.till_closed").on_field("till"));
    }
    let mut sales = Vec::new();
    for item in queue.sales {
        sales.push(flush_one(ctx, &till.id, item).await?);
    }
    Ok(Flushed { sales })
}

async fn flush_one(ctx: &Ctx, till: &str, item: QueuedSale) -> Result<FlushedSale> {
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
    if let Some(id) = existing(ctx, key).await? {
        let sale = counter::sale(ctx, &id).await?;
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
    // A sale that cannot be completed is not rung up: it stays in the till's
    // queue with its key free.
    ctx.refuse_read_only("stock", "pos.complete")?;
    if let Some(id) = take_key(ctx, key, till, local).await? {
        let sale = counter::sale(ctx, &id).await?;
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
    match ring_up(ctx, till, &item, local).await {
        Ok(sale) => {
            bind_key(ctx, key, &sale.row.id).await?;
            Ok(FlushedSale {
                local_code: local.to_string(),
                sale,
                repeated: false,
            })
        }
        Err(err) => {
            drop_key(ctx, key).await;
            Err(err)
        }
    }
}

async fn existing(ctx: &Ctx, key: &str) -> Result<Option<String>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "RETURN (SELECT VALUE record::id(sale) FROM pos_offline_key
                 WHERE key = $key AND sale != NONE)[0]",
        )
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

async fn take_key(ctx: &Ctx, key: &str, till: &str, local: &str) -> Result<Option<String>> {
    match ctx
        .handle()
        .guarded(
            "LET $was = (SELECT record::id(sale) AS sale FROM pos_offline_key
                 WHERE key = $key)[0];
             IF $was != NONE {
                 IF $was.sale = NONE {
                     THROW '{\"code\":\"pos.offline_in_flight\",\"field\":\"key\"}'
                 };
                 RETURN $was.sale;
             };
             CREATE pos_offline_key SET key = $key,
                 till = type::record('pos_till', $till),
                 local_code = $local, sale = NONE;
             RETURN NONE;",
        )
        .bind("key", key.to_string())
        .bind("till", till.to_string())
        .bind("local", local.to_string())
        .run_block()
        .await
    {
        Ok(mut rows) => Ok(rows.answer()?),
        Err(err) if err.code == "db.duplicate" => match existing(ctx, key).await? {
            Some(id) => Ok(Some(id)),
            None => Err(AppError::conflict("pos.offline_in_flight").on_field("key")),
        },
        Err(err) => Err(err),
    }
}

async fn bind_key(ctx: &Ctx, key: &str, sale: &str) -> Result<()> {
    ctx.handle()
        .guarded(
            "UPDATE pos_offline_key SET sale = type::record('pos_sale', $sale)
             WHERE key = $key;",
        )
        .bind("key", key.to_string())
        .bind("sale", sale.to_string())
        .run()
        .await?;
    Ok(())
}

async fn drop_key(ctx: &Ctx, key: &str) {
    let _ = ctx
        .handle()
        .guarded("DELETE pos_offline_key WHERE key = $key AND sale = NONE;")
        .bind("key", key.to_string())
        .run()
        .await;
}

async fn ring_up(ctx: &Ctx, till: &str, item: &QueuedSale, local: &str) -> Result<Sale> {
    let mut draft = counter::open(
        ctx,
        NewSale {
            till: till.to_string(),
            partner: item.partner.clone(),
        },
    )
    .await?;
    let (open, companies) = company::bound(ctx.handle());
    if let Err(err) = ctx
        .handle()
        .guarded(format!(
            "UPDATE type::record('pos_sale', $id) SET local_code = $local, version = version + 1
             WHERE state = 'draft'{READ_AND};",
        ))
        .bind("id", draft.row.id.clone())
        .bind("local", local.to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies.clone())
        .run()
        .await
    {
        abandon(ctx, &draft.row.id).await;
        return Err(err);
    }
    draft.row.version += 1;
    draft.row.local_code = Some(local.to_string());
    for queued in &item.lines {
        draft = match counter::add_line(
            ctx,
            NewLine {
                id: draft.row.id.clone(),
                version: draft.row.version,
                product: queued.product.clone(),
                qty: queued.qty,
                price: None,
            },
        )
        .await
        {
            Ok(sale) => sale,
            Err(err) => {
                abandon(ctx, &draft.row.id).await;
                return Err(err);
            }
        };
    }
    match counter::complete(
        ctx,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: item.cash,
            card: item.card,
            transfer: item.transfer,
        },
    )
    .await
    {
        Ok(sale) => Ok(sale),
        Err(err) => {
            abandon(ctx, &draft.row.id).await;
            Err(err)
        }
    }
}

async fn abandon(ctx: &Ctx, id: &str) {
    let (open, companies) = company::bound(ctx.handle());
    let _ = ctx
        .handle()
        .guarded(format!(
            "DELETE type::record('pos_sale', $id) WHERE state = 'draft'{READ_AND};",
        ))
        .bind("id", id.to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await;
}
