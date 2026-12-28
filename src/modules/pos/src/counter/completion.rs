use rust_decimal::Decimal;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event;
use xlarge_platform::series;

use super::{SERIES, at_places, currency, document_company, sale, session_row, stale};
use crate::model::{Paying, Reversing, Sale};

/// The series, made the first time a sale is completed.
async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "SAT-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// The books' two statements, for the cash and the card halves of one sale:
/// the platform's statement with its parameters named for each half.
fn the_books(named: &'static str) -> String {
    books::statement().replace("$books_", named)
}

/// Complete a draft: numbered, its goods off the shelf, the books told. What
/// was paid must cover it; a card pays at most the total, and change comes
/// out of the cash.
pub async fn complete(ctx: &Ctx, paying: Paying) -> Result<Sale> {
    completed(ctx, paying, false).await
}

/// [`complete`], for a sale whose money has already arrived by its pay link.
/// Its session may have closed since, before the payment came or while stock
/// was read-only. The sale stays the sale of that session, whose report is
/// final, and its receipt and its money are in the report of the session the
/// till closes next (`sessions::completed_of`), so in one report and once.
pub(crate) async fn complete_paid(ctx: &Ctx, paying: Paying) -> Result<Sale> {
    completed(ctx, paying, true).await
}

async fn completed(ctx: &Ctx, paying: Paying, already_paid: bool) -> Result<Sale> {
    let handle = ctx.handle();
    let now = sale(ctx, &paying.id).await?;
    if now.row.state != "draft" {
        return Err(AppError::new("pos.not_a_draft"));
    }
    // A till whose session has closed takes no more sales (spec 178, A46).
    let session = now
        .row
        .session
        .clone()
        .ok_or_else(|| AppError::new("pos.no_open_session"))?;
    let late = session_row(handle, &session).await?.state != "open";
    if late && !already_paid {
        return Err(AppError::new("pos.session_closed"));
    }
    if now.row.lines.is_empty() {
        return Err(AppError::new("pos.no_lines"));
    }
    let (_, places) = currency(ctx).await?;
    let cash = paying.cash.unwrap_or(Decimal::ZERO);
    let card = paying.card.unwrap_or(Decimal::ZERO);
    let transfer = paying.transfer.unwrap_or(Decimal::ZERO);
    if cash < Decimal::ZERO || card < Decimal::ZERO || transfer < Decimal::ZERO {
        return Err(AppError::new("pos.bad_payment"));
    }
    if card + transfer > now.due {
        return Err(AppError::new("pos.card_over_the_total").on_field("card"));
    }
    if cash + card + transfer < now.due {
        return Err(AppError::new("pos.not_paid")
            .with("gross", now.due)
            .with("short", now.due - cash - card - transfer));
    }
    let change = cash + card + transfer - now.due;
    // Change comes out of the cash, and only out of the cash (spec 178, A47).
    if change > cash {
        return Err(AppError::new("pos.change_is_not_cash").on_field("cash"));
    }
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let (open, companies) = company::bound(handle);
    // The goods leave the shelf after the sale is numbered: asked before both.
    ctx.refuse_read_only("stock", "pos.complete")?;

    // The number and the money, in the step that leaves the draft.
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    let mut taken = handle
        .guarded(format!(
            "{take}
             LET $moved = (UPDATE type::record('pos_sale', $id) SET code = $code,
                 state = 'completing', cash = <decimal>$cash, card = <decimal>$card,
                 transfer = <decimal>$transfer,
                 change = <decimal>$change, version = version + 1
             WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};
             RETURN $code;"
        ))
        .bind("id", &paying.id)
        .bind("version", paying.version)
        .bind("cash", cash.to_string())
        .bind("card", card.to_string())
        .bind("transfer", transfer.to_string())
        .bind("change", change.to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies.clone())
        .run()
        .await?;
    drop(_one_at_a_time);
    let code: String = taken
        .answer::<Option<String>>()?
        .ok_or_else(|| AppError::internal("pos.not_numbered"))?;

    // The goods, line by line; a line the shelf has not got undoes the rest.
    let by = ctx.principal().user.clone();
    let mut sold = 0;
    let mut short = None;
    for line in &now.row.lines {
        let selling = xlarge_module_stock::published::Selling {
            sku: line.sku.clone(),
            lot: None,
            shelf: now.row.shelf.clone(),
            qty: line.qty,
            reference: code.clone(),
        };
        match xlarge_module_stock::published::sell(handle, &by, selling, &today).await {
            Ok(()) => sold += 1,
            Err(err) => {
                short = Some(err);
                break;
            }
        }
    }
    if let Some(err) = short {
        for line in now.row.lines.iter().take(sold) {
            let back = xlarge_module_stock::published::Selling {
                sku: line.sku.clone(),
                lot: None,
                shelf: now.row.shelf.clone(),
                qty: line.qty,
                reference: code.clone(),
            };
            xlarge_module_stock::published::unsell(handle, &by, back, &today).await?;
        }
        handle
            .guarded(format!(
                "UPDATE type::record('pos_sale', $id) SET state = 'failed', version = version + 1
                 WHERE state = 'completing'{READ_AND};",
            ))
            .bind("id", &paying.id)
            .bind("xl_open", open)
            .bind("xl_companies", companies.clone())
            .run()
            .await?;
        return Err(err);
    }

    // Completed, and the books told: the cash, card and transfer halves, each
    // with its share of the VAT. A tip is part of what was paid and no part of
    // the VAT.
    let paid_in_cash = now.due - card - transfer;
    let card_vat = if now.due.is_zero() {
        Decimal::ZERO
    } else {
        at_places(now.vat * card / now.due, places)
    };
    let transfer_vat = if now.due.is_zero() {
        Decimal::ZERO
    } else {
        at_places(now.vat * transfer / now.due, places)
    };
    let cash_vat = now.vat - card_vat - transfer_vat;
    let company = document_company(handle, "pos_sale", &paying.id, "pos.no_such_sale").await?;
    let (cash_books, card_books, transfer_books) = (
        the_books("$cash_"),
        the_books("$card_"),
        the_books("$transfer_"),
    );
    // A completed sale is what a customer's points card earns on (spec 178,
    // A54). The event goes in with the write that completed it.
    let outbox = event::statement();
    let event_payload = serde_json::json!({
        "sale": now.row.id,
        "code": code,
        "partner": now.row.partner,
        "gross": now.due.to_string(),
        "day": today,
    });
    // A late sale is counted by the session open now. Moving that one's version
    // makes a close that has already read its figures read them again.
    let counted = if late {
        "UPDATE pos_session SET version = version + 1
             WHERE till = type::record('pos_till', $till) AND state = 'open';"
    } else {
        ""
    };
    handle
        .guarded(format!(
            "{counted}
             UPDATE type::record('pos_sale', $id) SET state = 'completed',
                 completed_at = time::now(), completed_on = $today, version = version + 1
             WHERE state = 'completing'{READ_AND};
             IF <decimal>$cash_amount > 0dec {{ {cash_books}; }};
             IF <decimal>$card_amount > 0dec {{ {card_books}; }};
             IF <decimal>$transfer_amount > 0dec {{ {transfer_books}; }};
             {outbox};"
        ))
        .bind("id", &paying.id)
        .bind("till", &now.row.till)
        .bind("today", &today)
        .bind("event_name", "pos.sale_completed")
        .bind("event_payload", event_payload)
        .bind("script_depth", i64::from(event::script_depth()))
        .bind("cash_document", format!("pos_sale:{}:cash", paying.id))
        .bind("cash_kind", books::kind::COUNTER_CASH)
        .bind("cash_day", &today)
        .bind("cash_reference", &code)
        .bind("cash_partner", now.row.partner.clone())
        .bind("cash_amount", paid_in_cash.to_string())
        .bind("cash_vat", cash_vat.to_string())
        .bind("cash_company", &company)
        .bind("card_document", format!("pos_sale:{}:card", paying.id))
        .bind("card_kind", books::kind::COUNTER_CARD)
        .bind("card_day", &today)
        .bind("card_reference", &code)
        .bind("card_partner", now.row.partner.clone())
        .bind("card_amount", card.to_string())
        .bind("card_vat", card_vat.to_string())
        .bind("card_company", &company)
        .bind(
            "transfer_document",
            format!("pos_sale:{}:transfer", paying.id),
        )
        .bind("transfer_kind", books::kind::COUNTER_TRANSFER)
        .bind("transfer_day", &today)
        .bind("transfer_reference", &code)
        .bind("transfer_partner", now.row.partner.clone())
        .bind("transfer_amount", transfer.to_string())
        .bind("transfer_vat", transfer_vat.to_string())
        .bind("transfer_company", &company)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    crate::display::show(handle, &now.row.till, None).await?;
    sale(ctx, &paying.id).await
}

/// Undo a completed sale: its goods back on the shelf (their cost back in the
/// books), and its revenue, VAT and money taken out of them.
pub async fn reverse(ctx: &Ctx, reversing: Reversing) -> Result<Sale> {
    let handle = ctx.handle();
    let now = sale(ctx, &reversing.id).await?;
    if now.row.state != "completed" {
        return Err(AppError::new("pos.not_completed"));
    }
    if now.row.version != reversing.version {
        return Err(stale(&reversing.id));
    }
    // A closed session's Z report is final: its sales are not reversed (spec
    // 178, A46).
    if let Some(session) = now.row.session.clone()
        && session_row(handle, &session).await?.state != "open"
    {
        return Err(AppError::new("pos.session_closed"));
    }
    let reason = reversing
        .reason
        .trim()
        .chars()
        .take(500)
        .collect::<String>();
    if reason.is_empty() {
        return Err(AppError::new("pos.reason_needed").on_field("reason"));
    }
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let code = now.row.code.clone().unwrap_or_default();
    let (open, companies) = company::bound(handle);
    // The goods go back after the sale is marked: asked before both.
    ctx.refuse_read_only("stock", "pos.reverse")?;
    // Taken first, at the version read, so two reversals at once make one.
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('pos_sale', $id) SET state = 'reversed',
                 reason = $reason, reversed_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'completed'{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};",
        ))
        .bind("id", &reversing.id)
        .bind("version", reversing.version)
        .bind("reason", &reason)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    let by = ctx.principal().user.clone();
    for line in &now.row.lines {
        let back = xlarge_module_stock::published::Selling {
            sku: line.sku.clone(),
            lot: None,
            shelf: now.row.shelf.clone(),
            qty: line.qty,
            reference: code.clone(),
        };
        xlarge_module_stock::published::unsell(handle, &by, back, &today).await?;
    }
    let card = now.row.card.unwrap_or(Decimal::ZERO);
    let transfer = now.row.transfer.unwrap_or(Decimal::ZERO);
    let (_, places) = currency(ctx).await?;
    let card_vat = if now.due.is_zero() {
        Decimal::ZERO
    } else {
        at_places(now.vat * card / now.due, places)
    };
    let transfer_vat = if now.due.is_zero() {
        Decimal::ZERO
    } else {
        at_places(now.vat * transfer / now.due, places)
    };
    let company = document_company(handle, "pos_sale", &reversing.id, "pos.no_such_sale").await?;
    let (cash_books, card_books, transfer_books) = (
        the_books("$cash_"),
        the_books("$card_"),
        the_books("$transfer_"),
    );
    handle
        .guarded(format!(
            "IF <decimal>$cash_amount > 0dec {{ {cash_books}; }};
             IF <decimal>$card_amount > 0dec {{ {card_books}; }};
             IF <decimal>$transfer_amount > 0dec {{ {transfer_books}; }};"
        ))
        .bind(
            "cash_document",
            format!("pos_sale:{}:cash_back", reversing.id),
        )
        .bind("cash_kind", books::kind::COUNTER_CASH_BACK)
        .bind("cash_day", &today)
        .bind("cash_reference", &code)
        .bind("cash_partner", now.row.partner.clone())
        .bind("cash_amount", (now.due - card - transfer).to_string())
        .bind("cash_vat", (now.vat - card_vat - transfer_vat).to_string())
        .bind("cash_company", &company)
        .bind(
            "card_document",
            format!("pos_sale:{}:card_back", reversing.id),
        )
        .bind("card_kind", books::kind::COUNTER_CARD_BACK)
        .bind("card_day", &today)
        .bind("card_reference", &code)
        .bind("card_partner", now.row.partner.clone())
        .bind("card_amount", card.to_string())
        .bind("card_vat", card_vat.to_string())
        .bind("card_company", &company)
        .bind(
            "transfer_document",
            format!("pos_sale:{}:transfer_back", reversing.id),
        )
        .bind("transfer_kind", books::kind::COUNTER_TRANSFER_BACK)
        .bind("transfer_day", &today)
        .bind("transfer_reference", &code)
        .bind("transfer_partner", now.row.partner.clone())
        .bind("transfer_amount", transfer.to_string())
        .bind("transfer_vat", transfer_vat.to_string())
        .bind("transfer_company", &company)
        .run()
        .await?;
    sale(ctx, &reversing.id).await
}
