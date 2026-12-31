//! One lot's traceability pack (spec 108, decision 2).
//!
//! The story is read through the other modules' published doors, never their
//! tables. The lot's ledger is stock's `trace` (spec 178). Purchase publishes
//! no list of a lot's receipts, so a purchase is a receipt reference on that
//! ledger that was not made here, and what purchase still has on order. Sales
//! publishes no list of a lot's deliveries, so a delivery is an issue on the
//! ledger that did not go into production, named with the confirmed order's
//! code when it is one, plus the order a delivery note's line shipped. Making
//! is what stock says the lot was used into, what it was produced under, and
//! a bill that makes its product. Results and
//! certificates are the wired `evidence` (spec 207 step 3.3); with none
//! wired, the pack is the lot's stock, purchase, making and deliveries.
//!
//! The pages are made by the job `recall.make` and kept behind one link for
//! seven days, the same span as a scheduled report (spec 133). The job
//! `recall.forget` removes the files when that day has passed.

use std::collections::BTreeSet;
use std::io::{Cursor, Write};

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_stock::published::{LotRef, TraceLine};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::page::{Cursor as PageCursor, Listing, Page};
use xlarge_platform::report::{Column, Table};
use xlarge_platform::{ids, series, shared};

use crate::model::{Filter, PackRow};

const SERIES: &str = "recall.pack";
const SURFACE: &str = "recall.pack";
const KEPT_DAYS: i64 = 7;

const FIELDS: &str = "record::id(id) AS id, code, lot, lot_code, state, pdf, archive, token, \
     until, record::id(asked_by) AS asked_by";

/// How many packs one pass made.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    pub made: i64,
}

/// How many packs one pass forgot.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forgotten {
    pub forgotten: i64,
}

fn broken(_: impl std::fmt::Display) -> AppError {
    AppError::internal("recall.pack_not_built")
}

fn same(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

fn push(into: &mut Vec<String>, seen: &mut BTreeSet<String>, line: String) {
    if seen.insert(line.clone()) {
        into.push(line);
    }
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<PackRow> {
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('recall_pack', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<PackRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("recall.no_such_pack").with("id", id))
}

pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<PackRow>> {
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query,
    };
    let mut conditions: Vec<&str> = Vec::new();
    let binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(lot_code) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "recall_pack",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |pack: &PackRow| PageCursor::by_id(pack.id.clone()),
    )
    .await
}

/// Leave a pack waiting. The job makes its pages.
pub async fn ask(ctx: &Ctx, lot: &str) -> Result<PackRow> {
    let lot = lot.trim();
    if lot.is_empty() {
        return Err(AppError::new("field.required").on_field("lot"));
    }
    let named = xlarge_module_stock::published::lot_named(ctx.handle(), lot)
        .await?
        .ok_or_else(|| AppError::not_found("recall.no_such_lot").on_field("lot"))?;
    let id = ids::new_id();
    let period = series::period_now(ctx.handle(), SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    ctx.handle()
        .guarded(format!(
            "{take}
             CREATE type::record('recall_pack', $id) SET
                 code = $code, lot = $lot, lot_code = $lot_code, state = 'waiting',
                 pdf = NONE, archive = NONE, token = NONE, until = NONE,
                 asked_by = type::record('app_user', $me);"
        ))
        .bind("id", &id)
        .bind("lot", lot.to_string())
        .bind("lot_code", named.code)
        .bind("me", ctx.actor())
        .run()
        .await?;
    get(ctx, &id).await
}

/// Make every pack that is still waiting. A quiet pass changed nothing.
pub async fn make(ctx: &Ctx) -> Result<Made> {
    let waiting = waiting(ctx.handle()).await?;
    let mut made = 0;
    for pack in waiting {
        build(ctx, &pack).await?;
        made += 1;
    }
    Ok(Made { made })
}

/// Drop the files of packs whose link has passed its day.
pub async fn forget(ctx: &Ctx) -> Result<Forgotten> {
    let due = due(ctx).await?;
    let mut forgotten = 0;
    for pack in due {
        for file in [pack.pdf.as_deref(), pack.archive.as_deref()]
            .into_iter()
            .flatten()
        {
            match files::remove(ctx.handle(), ctx.files(), file).await {
                Ok(()) => {}
                Err(err) if err.status == 404 => {}
                Err(err) => return Err(err),
            }
        }
        shared::revoke(ctx.handle(), SURFACE, &pack.id).await?;
        ctx.handle()
            .guarded(
                "UPDATE type::record('recall_pack', $id) SET
                     state = 'expired', pdf = NONE, archive = NONE, token = NONE
                 WHERE state = 'ready'",
            )
            .bind("id", &pack.id)
            .run()
            .await?;
        forgotten += 1;
    }
    Ok(Forgotten { forgotten })
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Waiting {
    id: String,
    code: String,
    lot: String,
    lot_code: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Due {
    id: String,
    pdf: Option<String>,
    archive: Option<String>,
}

async fn waiting(handle: &Handle) -> Result<Vec<Waiting>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, lot, lot_code FROM recall_pack
             WHERE state = 'waiting' ORDER BY id LIMIT 20",
        )
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn due(ctx: &Ctx) -> Result<Vec<Due>> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, pdf, archive FROM recall_pack
             WHERE state = 'ready' AND until != NONE AND until < <datetime>$now
             ORDER BY id LIMIT 20",
        )
        .bind(("now", ctx.now().to_rfc3339()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

async fn build(ctx: &Ctx, pack: &Waiting) -> Result<()> {
    let lines = story(ctx, &pack.lot, &pack.lot_code).await?;
    let text = lines.join("\n") + "\n";
    let pdf = page(&pack.code, &pack.lot_code, &lines)?;
    let archive = zipped(&text, &pdf)?;
    let about = format!("recall_pack:{}", pack.id);
    let pdf_file = files::attach(
        ctx.handle(),
        ctx.files(),
        ctx.tenant(),
        ctx.actor(),
        NewAttachment {
            name: &format!("{}.pdf", pack.code),
            content_type: "application/pdf",
            bytes: pdf,
            about: Some(about.clone()),
            retention: Retention::Scratch,
        },
    )
    .await?;
    let zip_file = files::attach(
        ctx.handle(),
        ctx.files(),
        ctx.tenant(),
        ctx.actor(),
        NewAttachment {
            name: &format!("{}.zip", pack.code),
            content_type: "application/zip",
            bytes: archive,
            about: Some(about),
            retention: Retention::Scratch,
        },
    )
    .await?;
    let until = ctx.now() + chrono::Duration::days(KEPT_DAYS);
    let token = shared::sign(
        ctx.handle(),
        &shared::Shared::new(ctx.tenant(), SURFACE, &pack.id, "en", until),
        None,
    )
    .await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('recall_pack', $id) SET
                 state = 'ready', pdf = $pdf, archive = $archive, token = $link,
                 until = <datetime>$until
             WHERE state = 'waiting'",
        )
        .bind("id", &pack.id)
        .bind("pdf", &pdf_file.id)
        .bind("archive", &zip_file.id)
        .bind("link", &token)
        .bind("until", until.to_rfc3339())
        .run()
        .await?;
    Ok(())
}

fn page(code: &str, lot_code: &str, lines: &[String]) -> Result<Vec<u8>> {
    let rows = lines
        .iter()
        .map(|line| serde_json::json!({ "line": line }))
        .collect();
    xlarge_platform::report::to_pdf(&Table::new(
        format!("Pack {code}"),
        vec![Column::new("line", lot_code)],
        rows,
    ))
}

fn zipped(text: &str, pdf: &[u8]) -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    let mut archive = zip::ZipWriter::new(&mut cursor);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("pack.txt", options).map_err(broken)?;
    archive.write_all(text.as_bytes()).map_err(broken)?;
    archive.start_file("pack.pdf", options).map_err(broken)?;
    archive.write_all(pdf).map_err(broken)?;
    archive.finish().map_err(broken)?;
    Ok(cursor.into_inner())
}

async fn story(ctx: &Ctx, lot: &str, lot_code: &str) -> Result<Vec<String>> {
    let handle = ctx.handle();
    let named = xlarge_module_stock::published::lot_named(handle, lot)
        .await?
        .ok_or_else(|| AppError::not_found("recall.no_such_lot").on_field("lot"))?;
    let status =
        xlarge_module_stock::published::lot_status(handle, lot, &ctx.today().to_string()).await?;
    let mut lines = Vec::new();
    let mut seen = BTreeSet::new();

    let coming = xlarge_module_purchase::published::on_order(handle, &status.product).await?;
    if coming.is_sign_positive() && !coming.is_zero() {
        push(&mut lines, &mut seen, format!("purchase on order {coming}"));
    }

    // Every line of the lot's ledger, with its document and, where the
    // document is a delivery note, the order it shipped (stock's trace,
    // spec 178). A move is two lines: the place it left and the place it
    // entered. A code can name lots of several products; the pack is for one.
    let mut trail = xlarge_module_stock::published::trace(handle, lot_code).await?;
    trail.retain(|line| line.sku == named.sku && line.code == named.code);
    // What was made here: a receipt out of a production place, by the
    // order's number.
    let produced: BTreeSet<String> = trail
        .iter()
        .filter(|line| line.reason == "receipt" && line.kind == "production")
        .filter_map(document_of)
        .collect();
    let into = xlarge_module_stock::published::used_into(
        handle,
        &LotRef {
            sku: named.sku.clone(),
            code: named.code.clone(),
        },
    )
    .await?;
    let orders = xlarge_module_sales::published::confirmed_orders_named(handle).await?;

    let mut purchases = BTreeSet::new();
    let mut issues = BTreeSet::new();
    let mut shipped_under = BTreeSet::new();
    for line in &trail {
        let Some(reference) = document_of(line) else {
            continue;
        };
        if line.direction != "in" {
            continue;
        }
        if line.reason == "receipt" && !produced.iter().any(|made| same(made, &reference)) {
            purchases.insert(reference.clone());
        }
        // An issue into a production place is making, not a delivery.
        if line.reason == "issue" && line.kind != "production" {
            issues.insert(reference);
            if let Some(order) = &line.order {
                shipped_under.insert(order.clone());
            }
        }
    }
    for reference in purchases {
        push(&mut lines, &mut seen, format!("purchase {reference}"));
    }

    let mut making = BTreeSet::new();
    for reference in &into {
        making.insert(reference.clone());
        for part in xlarge_module_stock::published::used_under(handle, reference).await? {
            making.insert(format!("{} {}", part.sku, part.code));
        }
    }
    for reference in produced {
        making.insert(reference);
    }
    // The product's own bills, read by the product: never a page of all of
    // them that may stop before its own.
    for bill in
        xlarge_module_manufacturing::published::active_bills_of(handle, &status.product).await?
    {
        if !bill.name.trim().is_empty() {
            making.insert(bill.name);
        }
    }
    for item in making {
        push(&mut lines, &mut seen, format!("making {item}"));
    }

    let mut deliveries = BTreeSet::new();
    for reference in issues {
        let name = orders
            .iter()
            .find(|order| same(&order.code, &reference))
            .map(|order| order.code.clone())
            .unwrap_or(reference);
        deliveries.insert(name);
    }
    // A delivery note's line names the order it shipped: that order, by its
    // number, is a delivery too.
    for order in shipped_under {
        if let Some(found) = orders.iter().find(|named| named.id == order) {
            deliveries.insert(found.code.clone());
        }
    }
    for name in deliveries {
        push(&mut lines, &mut seen, format!("delivery {name}"));
    }

    let Some(evidence) = crate::evidence::source() else {
        return Ok(lines);
    };
    for value in evidence.results_of(ctx, lot).await? {
        push(&mut lines, &mut seen, format!("result {value}"));
    }
    let mut certificates = BTreeSet::new();
    for row in evidence.certificates(ctx, lot_code).await? {
        if same(&row.lot_code, lot_code) {
            certificates.insert(row.number);
        }
    }
    for number in certificates {
        push(&mut lines, &mut seen, format!("certificate {number}"));
    }
    Ok(lines)
}

/// A ledger line's document, when it names one.
fn document_of(line: &TraceLine) -> Option<String> {
    line.document
        .as_deref()
        .map(str::trim)
        .filter(|document| !document.is_empty())
        .map(str::to_string)
}
