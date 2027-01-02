use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use rust_decimal::Decimal;
use xlarge_platform::books::{self, CHECK_MONTH};
use xlarge_platform::clock::LocalDay;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event;
use xlarge_platform::series;

use super::{SERIES, at_places, currency, document_company, sale, session_row, stale};
use crate::model::{Paying, Reversing, Sale};

/// The series, made the first time a sale is completed.
async fn the_series(handle: &Handle) -> Result<series::Series> {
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
    if !already_paid && now.resumable {
        // The original tender and number are already on the sale.
        return finish_sale(ctx, &now).await;
    }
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
    if late && !already_paid && now.row.booked_at.is_none() {
        return Err(AppError::new("pos.session_closed"));
    }
    if now.row.lines.is_empty() {
        return Err(AppError::new("pos.no_lines"));
    }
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
    let (open, companies) = company::bound(handle);
    // The goods leave the shelf after the sale is numbered: asked before both.
    ctx.refuse_read_only("stock", "pos.complete")?;

    // The number and the money, in the step that leaves the draft.
    let numbering = the_series(handle).await?;
    let period = numbering.reset()?.period_of(
        now.row.booked_at.unwrap_or_else(|| ctx.now()),
        ctx.timezone(),
    );
    let mut take = series::taking(SERIES, &period, "code")?;
    if now.row.booked_at.is_some() {
        let current = numbering.reset()?.period_of(ctx.now(), ctx.timezone());
        if period != current {
            let fallback = series::taking(SERIES, &current, "fallback")?;
            let original = series::taking(SERIES, &period, "original")?;
            take = format!(
                "LET $code = IF fn::books_closed_between($period_day, $current_day) {{
                {fallback} $fallback
            }} ELSE {{ {original} $original }};"
            );
        }
    }
    let _one_at_a_time = series::hold(handle).await;
    if now.row.booked_at.is_some() {
        series::resume(handle, SERIES, &period, async {
            handle
                .company_read()
                .conn()
                .query(format!(
                    "SELECT VALUE code FROM pos_sale WHERE code != NONE {READ_AND}"
                ))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies.clone()))
                .await?
                .check()
        })
        .await?;
    }
    let mut taken = handle
        .guarded(format!(
            "{take}
             LET $moved = (UPDATE type::record('pos_sale', $id) SET code = $code,
                 state = 'completing', cash = <decimal>$cash, card = <decimal>$card,
                 transfer = <decimal>$transfer, atomic_handover = true,
                 change = <decimal>$change, version = version + 1
             WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};
             IF $by_link {{
                 LET $paid = (UPDATE pos_pay_link SET state = 'paid'
                     WHERE sale = type::record('pos_sale', $id) RETURN VALUE id);
                 IF array::len($paid) = 0 {{ THROW '{{\"code\":\"pos.pay_none\"}}' }};
             }};
             RETURN $code;"
        ))
        .bind("period_day", &now.row.booked_on)
        .bind(
            "current_day",
            LocalDay::of(ctx.now(), ctx.timezone()).date.to_string(),
        )
        .bind("by_link", already_paid)
        .bind("id", &paying.id)
        .bind("version", paying.version)
        .bind("cash", cash.to_string())
        .bind("card", card.to_string())
        .bind("transfer", transfer.to_string())
        .bind("change", change.to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    drop(_one_at_a_time);
    taken
        .answer::<Option<String>>()?
        .ok_or_else(|| AppError::internal("pos.not_numbered"))?;
    finish_sale(ctx, &sale(ctx, &paying.id).await?).await
}

/// Opening the till also picks up ordinary numbered sales. The offline
/// queue and paid links each have their own retry and payment checks.
pub(super) async fn resume_at(ctx: &Ctx, till: &str) -> Result<()> {
    if ctx.is_read_only("stock") {
        return Ok(());
    }
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let ids: Vec<String> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM pos_sale
             WHERE till = type::record('pos_till', $till) AND state = 'completing'
               AND atomic_handover = true {READ_AND}"
        ))
        .bind(("till", till.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    for id in ids {
        let now = sale(ctx, &id).await?;
        // A known refusal has already put this sale away with its number.
        if now.resumable
            && let Err(err) = finish_sale(ctx, &now).await
            && (err.outcome_is_unknown() || err.status >= 500)
        {
            return Err(err);
        }
    }
    Ok(())
}

/// The reason a queued sale gives for the day it came in, where its handover
/// found the sale's own month closed, or a later one.
fn moved_because(code: &str) -> Option<&'static str> {
    match code {
        "pos.date.closed" => Some("closed"),
        "pos.date.closed_later" => Some("closed_later"),
        _ => None,
    }
}

/// Resume handover using the saved number and tender. Only one caller
/// can move the sale out of `completing`.
pub(crate) async fn finish_sale(ctx: &Ctx, now: &Sale) -> Result<Sale> {
    ctx.refuse_read_only("stock", "pos.complete")?;
    let handle = ctx.handle();
    let id = &now.row.id;
    // A close between numbering and handover rolls back the entire
    // handover. Retry once on the current day, keeping the issued number.
    let result = match hand_over(ctx, now, None).await {
        Err(err) if now.row.booked_at.is_some() && moved_because(&err.code).is_some() => {
            hand_over(ctx, now, moved_because(&err.code)).await
        }
        result => result,
    };
    match result {
        Ok(()) => {
            crate::display::show(handle, &now.row.till, None).await?;
            sale(ctx, id).await
        }
        // It may be completed: left as it is, for the next call to find out.
        Err(err) if err.outcome_is_unknown() => Err(err),
        Err(err) => {
            let after = sale(ctx, id).await?;
            if matches!(after.row.state.as_str(), "completed" | "reversed") {
                return Ok(after);
            }
            // This customer's card has already paid. Keep the same number,
            // link and tender until the missing stock is received.
            if now.paid_by.is_some()
                && matches!(
                    err.code.as_str(),
                    "stock.would_go_negative" | "stock.lot_would_go_negative"
                )
            {
                return Err(err);
            }
            let (open, companies) = company::bound(handle);
            handle
                .guarded(format!(
                    "UPDATE type::record('pos_sale', $id) SET state = 'failed', version = version + 1
                     WHERE state = 'completing'{READ_AND};",
                ))
                .bind("id", id)
                .bind("xl_open", open)
                .bind("xl_companies", companies)
                .run()
                .await?;
            Err(err)
        }
    }
}

/// The count has already debited cash for an overage, or credited it for
/// a shortage. Offset exactly the late cash, first reducing the overage
/// and then increasing the shortage. Each leg has its own retry identity.
fn cash_postings() -> String {
    let payment = the_books("$cash_");
    let entry = the_books("$adjust_");
    format!(
        "{payment};
         IF $supplement {{
             LET $shift = (SELECT difference, company FROM type::record('pos_session', $rung_in)
                 WHERE state = 'closed'{READ_AND})[0];
             IF $shift = NONE OR ($shift.company ?? company:the) != type::record('company', $cash_company) {{
                 THROW '{{\"code\":\"pos.no_such_session\"}}'
             }};
             LET $late = type::record('pos_late_cash', [$cash_company, $rung_in]);
             LET $before_cash = $late.cash ?? 0dec;
             LET $received = <decimal>$cash_amount;
             UPSERT $late SET company = type::record('company', $cash_company),
                 cash = $before_cash + $received;
             LET $remaining = $shift.difference - $before_cash;
             LET $over = IF $remaining <= 0dec THEN 0dec
                         ELSE IF $remaining < $received THEN $remaining ELSE $received END;
             LET $adjust_day = IF fn::books_closed_between($count_day, $current)
                 THEN $current ELSE $count_day END;
             LET $adjust_company = $cash_company;
             LET $adjust_reference = $rung_in;
             IF $over > 0dec {{
                 LET $adjust_document = $cash_document + ':over';
                 LET $adjust_kind = 'counter.over';
                 LET $adjust_amount = 0dec - $over;
                 {entry};
             }};
             IF $received > $over {{
                 LET $adjust_document = $cash_document + ':short';
                 LET $adjust_kind = 'counter.short';
                 LET $adjust_amount = $received - $over;
                 {entry};
             }};
         }};"
    )
}

/// Every month from `first` to `last`, as the ledger names them.
fn months(first: NaiveDate, last: NaiveDate) -> Vec<String> {
    let named = |day: NaiveDate| day.format("%Y-%m").to_string();
    let end = named(last);
    first
        .with_day(1)
        .into_iter()
        .flat_map(|month| (0..).map_while(move |more| month.checked_add_months(Months::new(more))))
        .map(named)
        .take_while(|month| *month <= end)
        .collect()
}

/// When the goods of a queued sale left the shop. A sale `moved` to another
/// day than its own, because its month is closed, still left at the till's
/// moment. A till that gave no time, or one still to come, is taken at the
/// moment the sale is booked at.
fn left_at(booked: DateTime<Utc>, till: Option<DateTime<Utc>>, moved: bool) -> DateTime<Utc> {
    match till {
        Some(till) if moved => till.min(booked),
        _ => booked,
    }
}

/// One transaction: the sale completed, its goods off the shelf, and the books
/// told. A line the shelf has not got refuses all of it, unless the sale comes
/// from the offline queue: its goods have left the shop, so the shelf goes
/// below zero and says so. `moved` is why such a sale takes today, unless it
/// gave a reason before.
async fn hand_over(ctx: &Ctx, now: &Sale, moved: Option<&'static str>) -> Result<()> {
    let handle = ctx.handle();
    let id = &now.row.id;
    let code = now
        .row
        .code
        .clone()
        .ok_or_else(|| AppError::internal("pos.not_numbered"))?;
    let instant = ctx.now();
    let current_day = LocalDay::of(instant, ctx.timezone()).date;
    let sold_on = match (&now.row.booked_on, moved) {
        (Some(day), None) => day
            .parse()
            .map_err(|_| AppError::internal("pos.bad_sale_day"))?,
        _ => current_day,
    };
    let (current, today) = (current_day.to_string(), sold_on.to_string());
    let left_at = now
        .row
        .booked_at
        .map(|booked| left_at(booked, now.row.till_at, now.row.date_reason.is_some()));
    let offline = left_at.is_some();
    let (_, places) = currency(ctx).await?;
    let selling = now
        .row
        .lines
        .iter()
        .map(|line| xlarge_module_stock::published::Selling {
            sku: line.sku.clone(),
            lot: None,
            shelf: now.row.shelf.clone(),
            qty: line.qty,
            reference: code.clone(),
        })
        .collect();
    let by = ctx.principal().user.clone();
    // The goods leave in the sale's company, whichever one the person has open.
    let company = document_company(handle, "pos_sale", id, "pos.no_such_sale").await?;
    let handle = &handle.working_in(&company)?;
    let goods = if let Some(left_at) = left_at {
        xlarge_module_stock::published::recorded_sale(
            handle,
            &by,
            id,
            selling,
            left_at,
            sold_on,
            current_day,
        )
        .await?
    } else {
        xlarge_module_stock::published::sale_moves(handle, &by, selling, &today).await?
    };

    // The books are told the cash, card and transfer halves, each with its
    // share of the VAT. A tip is part of what was paid and no part of the VAT.
    let card = now.row.card.unwrap_or(Decimal::ZERO);
    let transfer = now.row.transfer.unwrap_or(Decimal::ZERO);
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
    let (cash_books, card_books, transfer_books) = (
        cash_postings(),
        the_books("$card_"),
        the_books("$transfer_"),
    );
    // A completed sale is what a customer's points card earns on (spec 178,
    // A54). The event goes in with the write that completed it.
    let outbox = event::statement();
    let event_payload = serde_json::json!({
        "sale": id,
        "code": code,
        "partner": now.row.partner,
        "gross": now.due.to_string(),
        "day": today,
    });
    // The overage or shortage was posted on the count day. The original
    // sale can be earlier, particularly when a shift ran past midnight.
    let count_day = if let (Some(session), Some(_)) = (&now.row.session, now.row.booked_at) {
        let shift = session_row(handle, session).await?;
        shift
            .counted_at
            .or(shift.closed_at)
            .map(|at| LocalDay::of(at, ctx.timezone()).date)
    } else {
        None
    };
    // Every month this write may still choose a day in, or carry a balance
    // through: closing one of them at this moment must see the sale.
    let guarded = if offline {
        months(
            count_day.map_or(sold_on, |day| day.min(sold_on)),
            current_day,
        )
    } else {
        Vec::new()
    };
    let moves = &goods.statement;
    let (open, companies) = company::bound(handle);
    // Write the session whose figures change, so a concurrent close must
    // read them again. An offline receipt arriving after the count goes
    // into the supplement. Late pay links keep their next-session rule.
    let mut write = handle
        .guarded(format!(
            "FOR $month IN $guarded {{ {CHECK_MONTH} }};
             IF $offline AND $today != $current AND fn::books_closed_between($today, $current) {{
                 IF fn::books_closed($today) {{ THROW '{{\"code\":\"pos.date.closed\"}}' }};
                 THROW '{{\"code\":\"pos.date.closed_later\"}}'
             }};
             LET $own = (UPDATE type::record('pos_session', $rung_in) SET version += 1
                 WHERE state = 'open'{READ_AND} RETURN VALUE id);
             LET $supplement = array::len($own) = 0 AND $offline;
             IF array::len($own) = 0 AND $offline = false {{
                 IF array::len(SELECT id FROM pos_pay_link
                     WHERE sale = type::record('pos_sale', $id) AND state = 'paid'
                       AND payment = $paid_by) = 0 {{
                     THROW '{{\"code\":\"pos.session_closed\"}}'
                 }};
                 UPDATE pos_session SET version += 1
                 WHERE till = type::record('pos_till', $till) AND state = 'open'{READ_AND}
             }};
             LET $moved = (UPDATE type::record('pos_sale', $id) SET state = 'completed',
                 date_reason = date_reason ?? $moved_because ?? NONE,
                 completed_at = IF $moved_because THEN type::datetime($instant) ELSE booked_at ?? time::now() END, completed_on = $today,
                 added_later = $offline AND $today < $current,
                 after_count = $supplement, version = version + 1
             WHERE state = 'completing'{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};
             {moves};
             IF <decimal>$cash_amount > 0dec {{ {cash_books}; }};
             IF <decimal>$card_amount > 0dec {{ {card_books}; }};
             IF <decimal>$transfer_amount > 0dec {{ {transfer_books}; }};
             {outbox};"
        ))
        .bind("id", id)
        .bind("count_day", count_day.unwrap_or(current_day).to_string())
        .bind("guarded", guarded)
        .bind("current", current)
        .bind("moved_because", moved)
        .bind("instant", instant)
        .bind("offline", offline)
        .bind("paid_by", now.paid_by.as_deref().unwrap_or_default())
        .bind("rung_in", now.row.session.clone().unwrap_or_default())
        .bind("till", &now.row.till)
        .bind("today", &today)
        .bind("event_name", "pos.sale_completed")
        .bind("event_payload", event_payload)
        .bind("script_depth", i64::from(event::script_depth()))
        .bind("cash_document", format!("pos_sale:{id}:cash"))
        .bind("cash_kind", books::kind::COUNTER_CASH)
        .bind("cash_day", &today)
        .bind("cash_reference", &code)
        .bind("cash_partner", now.row.partner.clone())
        .bind("cash_amount", paid_in_cash.to_string())
        .bind("cash_vat", cash_vat.to_string())
        .bind("cash_company", &company)
        .bind("card_document", format!("pos_sale:{id}:card"))
        .bind("card_kind", books::kind::COUNTER_CARD)
        .bind("card_day", &today)
        .bind("card_reference", &code)
        .bind("card_partner", now.row.partner.clone())
        .bind("card_amount", card.to_string())
        .bind("card_vat", card_vat.to_string())
        .bind("card_company", &company)
        .bind("transfer_document", format!("pos_sale:{id}:transfer"))
        .bind("transfer_kind", books::kind::COUNTER_TRANSFER)
        .bind("transfer_day", &today)
        .bind("transfer_reference", &code)
        .bind("transfer_partner", now.row.partner.clone())
        .bind("transfer_amount", transfer.to_string())
        .bind("transfer_vat", transfer_vat.to_string())
        .bind("transfer_company", &company)
        .bind("xl_open", open)
        .bind("xl_companies", companies);
    for (key, value) in goods.binds {
        write = write.bind(key, value);
    }
    if let Some(payment) = &now.paid_by {
        write = crate::pay::port()?.require_payment(write, payment);
    }
    write.run().await?;
    Ok(())
}

// The same state is bound in the atomic reversal. Older sales have no session.
const REVERSIBLE_SESSION: &str = "open";

pub(crate) async fn can_reverse(handle: &Handle, sale: &Sale) -> Result<bool> {
    if !sale.reversible {
        return Ok(false);
    }
    let Some(id) = &sale.row.session else {
        return Ok(true);
    };
    match session_row(handle, id).await {
        Ok(session) => {
            Ok(session.state == REVERSIBLE_SESSION || sale.row.after_count == Some(true))
        }
        Err(error) if error.code == "pos.no_such_session" => Ok(false),
        Err(error) => Err(error),
    }
}

/// How long a reversal written by the version before may still be at work. It
/// marked the sale first and wrote the rest after, inside one request, and a
/// request is cut long before this.
const STILL_AT_WORK: chrono::Duration = chrono::Duration::minutes(1);

/// What reversing a sale still has to do.
struct Owed {
    goods: Vec<xlarge_module_stock::published::Selling>,
    books: bool,
}

impl Owed {
    /// A completed sale: every line and the books.
    fn whole(sale: &Sale) -> Self {
        let goods = sale
            .row
            .lines
            .iter()
            .map(|line| back(sale, line.sku.clone(), line.qty))
            .collect();
        Self { goods, books: true }
    }
}

fn back(sale: &Sale, sku: String, qty: Decimal) -> xlarge_module_stock::published::Selling {
    xlarge_module_stock::published::Selling {
        sku,
        lot: None,
        shelf: sale.row.shelf.clone(),
        qty,
        reference: sale.row.code.clone().unwrap_or_default(),
    }
}

/// The books' names for the three halves of a sale's reversal.
fn books_back(id: &str) -> [String; 3] {
    [
        format!("pos_sale:{id}:cash_back"),
        format!("pos_sale:{id}:card_back"),
        format!("pos_sale:{id}:transfer_back"),
    ]
}

/// What a reversal the version before stopped half way still owes, or none
/// when nothing is missing. Its goods that came back are counted by the sale's
/// number, line by line, and its books are the outbox's.
async fn still_owed(ctx: &Ctx, sale: &Sale) -> Result<Option<Owed>> {
    let (Some(at), Some(code)) = (sale.row.reversed_at, sale.row.code.as_deref()) else {
        return Ok(None);
    };
    if sale.row.reversal_finished_at.is_some()
        || sale.row.state != "reversed"
        || chrono::Utc::now() - at < STILL_AT_WORK
    {
        return Ok(None);
    }
    let handle = ctx.handle();
    let products = sale
        .row
        .lines
        .iter()
        .map(|line| line.product.clone())
        .collect();
    let mut returned = xlarge_module_stock::published::come_back(handle, code, products).await?;
    let mut goods = Vec::new();
    for line in &sale.row.lines {
        let here = returned.entry(line.product.clone()).or_default();
        let counted = line.qty.min(*here);
        *here -= counted;
        if counted < line.qty {
            goods.push(back(sale, line.sku.clone(), line.qty - counted));
        }
    }
    let books =
        !sale.due.is_zero() && !books::told(handle, books_back(&sale.row.id).to_vec(), at).await?;
    Ok((books || !goods.is_empty()).then_some(Owed { goods, books }))
}

/// Whether a reversed sale is one the version before left half done, which
/// reversing it again finishes.
pub async fn reversal_unfinished(ctx: &Ctx, sale: &Sale) -> Result<bool> {
    Ok(still_owed(ctx, sale).await?.is_some())
}

/// Undo a completed sale in one transaction: the sale marked, its goods back
/// on the shelf (their cost back in the books), and its revenue, VAT and money
/// taken out of them. A line the shelf refuses leaves all of it as it was. A
/// sale the version before left half reversed is taken up where it stopped,
/// with the reason it was given then.
///
/// The points the sale earned, the invoice written from it and a payment by
/// its link are other records, and stay as they are.
pub async fn reverse(ctx: &Ctx, reversing: Reversing) -> Result<Sale> {
    reverse_with_stock_choice(ctx, reversing, false).await
}

pub(crate) async fn reverse_with_stock_choice(
    ctx: &Ctx,
    reversing: Reversing,
    goods_already_back: bool,
) -> Result<Sale> {
    let handle = ctx.handle();
    let now = sale(ctx, &reversing.id).await?;
    let left = still_owed(ctx, &now).await?;
    if (!now.reversible || goods_already_back) && left.is_none() {
        return Err(AppError::new("pos.not_completed"));
    }
    if now.row.version != reversing.version {
        return Err(stale(&reversing.id));
    }
    let reason = match &left {
        Some(_) => now.row.reason.clone().unwrap_or_default(),
        None => reversing.reason.trim().chars().take(500).collect(),
    };
    if left.is_none() && reason.is_empty() {
        return Err(AppError::new("pos.reason_needed").on_field("reason"));
    }
    ctx.remember(&now.row);
    if !goods_already_back {
        ctx.refuse_read_only("stock", "pos.reverse")?;
    }
    // A closed session's Z report is final: its sales are not reversed (spec
    // 178, A46). It left out a sale that was marked before it closed.
    // A supplement was also left out. Its refund moves cash today,
    // without undoing the reconciliation of the original count.
    let rung_in = if left.is_some() || now.row.after_count == Some(true) {
        None
    } else {
        now.row.session.clone()
    };
    let owed = left.unwrap_or_else(|| Owed::whole(&now));
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let code = now.row.code.clone().unwrap_or_default();
    let by = ctx.principal().user.clone();
    // The goods come back in the sale's company, as they left.
    let company = document_company(handle, "pos_sale", &reversing.id, "pos.no_such_sale").await?;
    let handle = &handle.working_in(&company)?;
    let skipped = goods_already_back.then(|| {
        owed.goods
            .iter()
            .map(|line| serde_json::json!({"sku":line.sku,"qty":line.qty.to_string()}))
            .collect::<Vec<_>>()
    });
    let goods = if goods_already_back || owed.goods.is_empty() {
        None
    } else {
        Some(if now.row.booked_at.is_some() {
            xlarge_module_stock::published::recorded_return(
                handle,
                &by,
                &reversing.id,
                owed.goods,
                &today,
            )
            .await?
        } else {
            xlarge_module_stock::published::unsell_moves(handle, &by, owed.goods, &today).await?
        })
    };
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
    let (cash_books, card_books, transfer_books) = (
        the_books("$cash_"),
        the_books("$card_"),
        the_books("$transfer_"),
    );
    let [cash_document, card_document, transfer_document] = books_back(&reversing.id);
    let (open, companies) = company::bound(handle);
    // The sale is taken first, at the version read, so two at once make one.
    let mut write = handle
        .guarded(format!(
            "-- A sale from before the till had sessions belongs to none.
             IF ($rung_in ?? NONE) != NONE {{
                 LET $own = (UPDATE type::record('pos_session', $rung_in) SET version += 1
                     WHERE state = $session_open{READ_AND} RETURN VALUE id);
                 IF array::len($own) = 0 {{
                     THROW '{{\"code\":\"pos.session_closed\"}}'
                 }};
             }};
             IF $refund_from_till AND <decimal>$cash_amount > 0dec {{
                 UPDATE pos_session SET version += 1,
                     refunded_cash = (refunded_cash ?? 0dec) + <decimal>$cash_amount
                 WHERE till = type::record('pos_till', $till) AND state = 'open'
                     AND (company ?? company:the) = type::record('company', $cash_company){READ_AND};
             }};
             LET $finished = time::now();
             LET $moved = (UPDATE type::record('pos_sale', $id) SET state = 'reversed',
                 reason = $why, reversed_at = reversed_at ?? $finished,
                 reversal_finish = IF $already THEN {{
                     at: $finished, goods_already_back: true,
                     by: type::record('app_user', $finished_by),
                     skipped: array::map($skipped, |$line| {{ sku: $line.sku, qty: type::decimal($line.qty) }})
                 }} ELSE {{ at: $finished, goods_already_back: false }} END,
                 version = version + 1
             WHERE version = $version AND state = $was{READ_AND} RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};
             IF $tell AND <decimal>$cash_amount > 0dec {{ {cash_books}; }};
             IF $tell AND <decimal>$card_amount > 0dec {{ {card_books}; }};
             IF $tell AND <decimal>$transfer_amount > 0dec {{ {transfer_books}; }};",
        ))
        .bind("refund_from_till", now.row.after_count == Some(true) && owed.books)
        .bind("till", &now.row.till)
        .bind("rung_in", rung_in)
        .bind("session_open", REVERSIBLE_SESSION)
        .bind("id", &reversing.id)
        .bind("version", reversing.version)
        .bind("was", &now.row.state)
        .bind("why", &reason)
        .bind("already", goods_already_back)
        .bind("finished_by", &by)
        .bind("skipped", skipped)
        .bind("tell", owed.books)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("cash_document", cash_document)
        .bind("cash_kind", books::kind::COUNTER_CASH_BACK)
        .bind("cash_day", &today)
        .bind("cash_reference", &code)
        .bind("cash_partner", now.row.partner.clone())
        .bind("cash_amount", (now.due - card - transfer).to_string())
        .bind("cash_vat", (now.vat - card_vat - transfer_vat).to_string())
        .bind("cash_company", &company)
        .bind("card_document", card_document)
        .bind("card_kind", books::kind::COUNTER_CARD_BACK)
        .bind("card_day", &today)
        .bind("card_reference", &code)
        .bind("card_partner", now.row.partner.clone())
        .bind("card_amount", card.to_string())
        .bind("card_vat", card_vat.to_string())
        .bind("card_company", &company)
        .bind("transfer_document", transfer_document)
        .bind("transfer_kind", books::kind::COUNTER_TRANSFER_BACK)
        .bind("transfer_day", &today)
        .bind("transfer_reference", &code)
        .bind("transfer_partner", now.row.partner.clone())
        .bind("transfer_amount", transfer.to_string())
        .bind("transfer_vat", transfer_vat.to_string())
        .bind("transfer_company", &company);
    if let Some(goods) = goods {
        write = goods.append_to(write);
    }
    if let Err(err) = write.run().await {
        // The answer was lost and the write may be there: the row says so.
        if err.outcome_is_unknown()
            && let Ok(after) = sale(ctx, &reversing.id).await
            && after.row.state == "reversed"
            && after.row.goods_already_back == Some(goods_already_back)
            && after.row.version == reversing.version + 1
        {
            return Ok(after);
        }
        return Err(err);
    }
    sale(ctx, &reversing.id).await
}

#[cfg(test)]
mod tests {
    use super::left_at;

    #[test]
    fn a_sale_moved_to_today_left_at_the_till_s_own_moment() {
        let at = |text: &str| text.parse().expect("a moment");
        let (sold, late) = (at("2026-12-31T20:00:00Z"), at("2027-01-07T20:00:00Z"));
        assert_eq!(left_at(late, Some(sold), true), sold, "its month is closed");
        assert_eq!(left_at(sold, Some(late), true), sold, "still to come");
        assert_eq!(left_at(late, None, true), late, "no time given");
        // A till whose clock is wrong has been corrected in the booking.
        assert_eq!(left_at(late, Some(sold), false), late, "on its own day");
    }
}
