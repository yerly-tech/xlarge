use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{LotEvent, NewLotEvent};

// ───────────────────────────── a lot's life ──────────────────────────

pub async fn record_lot_event(handle: &Handle, by: &str, input: NewLotEvent) -> Result<LotEvent> {
    let mut response = handle
        .conn()
        .query(
            "CREATE stock_lot_event SET
                 lot = type::record('stock_lot', $lot),
                 what = $what,
                 note = $note ?? NONE,
                 by = type::record('app_user', $by)
             RETURN record::id(id) AS id, record::id(lot) AS lot, what, note, at,
                    fn::named(by) AS by",
        )
        .bind(("lot", input.lot))
        .bind(("what", input.what))
        .bind(("note", tidy(input.note)))
        .bind(("by", by.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<LotEvent> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("stock.lot_event_not_recorded"))
}

/// What happened to a batch, oldest first, a page at a time. A batch recalled,
/// released and noted on for years has a history no answer should carry whole.
pub async fn lot_events(handle: &Handle, lot: &str, page: Page) -> Result<Listing<LotEvent>> {
    xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_lot_event",
            fields: "record::id(id) AS id, record::id(lot) AS lot, what, note, at, fn::named(by) AS by",
            order_by: "at",
            sort_key: SortKey::Time,
            newest_first: false,
            filter: &["lot = type::record('stock_lot', $lot)"],
        },
        &page,
        vec![("lot", serde_json::Value::String(lot.to_string()))],
        |row: &LotEvent| Cursor::at(row.at.to_rfc3339(), row.id.clone()),
    )
    .await
}
