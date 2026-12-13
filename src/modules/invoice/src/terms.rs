//! Payment terms (spec 178, A5). A term is a name, optional early-payment
//! discount (2/10 net 30 is 2 percent within 10 days), and installments of a
//! percentage due after a number of days. Applying it to a draft copies that
//! onto the invoice. The due day is the latest installment, counted from the
//! day a draft was written and, once issued, from the issue day. Amounts are
//! worked out when the invoice is read, in whole minor units of its currency
//! (kuruş for the lira). Every installment but the latest is the percentage,
//! rounded down; the latest takes whatever is left, so the installments add up
//! to the invoice.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::money::Rounding;

use crate::invoices;
use crate::model::{
    ApplyPaymentTerm, Invoice, InvoiceRow, NewPaymentTerm, PaymentDiscount, PaymentInstallment,
    PaymentSchedule, PaymentScheduleLine,
};

/// The term as it was saved.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentTerm {
    pub id: String,
    pub name: String,
    pub discount_percent: Option<Decimal>,
    pub discount_days: Option<i64>,
    pub lines: Vec<PaymentInstallment>,
}

/// Save a term. A second save is a second term; nothing here is overwritten.
pub async fn save(ctx: &Ctx, input: NewPaymentTerm) -> Result<PaymentTerm> {
    let name = tidy_name(&input.name)?;
    let discount = discount_of(input.discount_percent, input.discount_days)?;
    checked_lines(&input.lines)?;
    let id = ids::new_id();
    let lines = binds(&input.lines);
    ctx.handle()
        .guarded(
            "CREATE type::record('payment_term', $id) SET
                 name = $name,
                 discount_percent = IF $set_discount THEN type::decimal($discount_percent) ELSE NONE END,
                 discount_days = IF $set_discount THEN $discount_days ELSE NONE END;
             FOR $line IN $lines {
                 CREATE type::record('payment_term_line', $line.id) SET
                     term = type::record('payment_term', $id),
                     position = $line.position,
                     percent = type::decimal($line.percent),
                     days = $line.days;
             };",
        )
        .bind("id", id.clone())
        .bind("name", name.clone())
        .bind("set_discount", discount.is_some())
        .bind(
            "discount_percent",
            discount
                .as_ref()
                .map(|(percent, _)| percent.to_string())
                .unwrap_or_else(|| "0".to_string()),
        )
        .bind("discount_days", discount.as_ref().map(|(_, days)| *days).unwrap_or(0))
        .bind("lines", lines)
        .run()
        .await?;
    Ok(PaymentTerm {
        id,
        name,
        discount_percent: discount.as_ref().map(|(percent, _)| *percent),
        discount_days: discount.as_ref().map(|(_, days)| *days),
        lines: input.lines,
    })
}

/// One term, or `invoice.no_such_payment_term`.
pub async fn load(handle: &Handle, id: &str) -> Result<PaymentTerm> {
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Head {
        name: String,
        discount_percent: Option<Decimal>,
        discount_days: Option<i64>,
    }
    let id = id.trim().to_string();
    let mut response = handle
        .conn()
        .query(
            "SELECT name, discount_percent, discount_days
             FROM type::record('payment_term', $id);
             SELECT percent, days FROM payment_term_line
             WHERE term = type::record('payment_term', $id) ORDER BY position",
        )
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let head =
        head.ok_or_else(|| AppError::not_found("invoice.no_such_payment_term").on_field("term"))?;
    let lines: Vec<PaymentInstallment> = response.take(1).map_err(AppError::from)?;
    Ok(PaymentTerm {
        id,
        name: head.name,
        discount_percent: head.discount_percent,
        discount_days: head.discount_days,
        lines,
    })
}

/// Copy a term onto a draft and set the due day to the latest installment.
/// Applying again replaces the copied lines, so they are not added twice.
pub async fn apply(ctx: &Ctx, input: ApplyPaymentTerm) -> Result<Invoice> {
    let handle = ctx.handle();
    let invoice = invoices::get(handle, &input.id).await?;
    if !invoice.draft {
        return Err(AppError::new("invoice.frozen").on_field("state"));
    }
    if invoice.row.version != input.version {
        return Err(AppError::conflict("invoice.stale").on_field("version"));
    }
    let term = load(handle, &input.term).await?;
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let schedule = compute(
        &invoice.row.written_on,
        invoice.gross - invoice.withheld,
        places,
        &term.lines,
        term.discount_percent,
        term.discount_days,
    )?;
    let lines = binds(&term.lines);
    handle
        .guarded(
            "LET $invoice = type::record('invoice', $id);
             LET $row = (SELECT version, state FROM $invoice)[0];
             IF $row.state != 'draft' { THROW '{\"code\":\"invoice.frozen\",\"field\":\"state\"}' };
             IF $row.version != $version { THROW '{\"code\":\"invoice.stale\",\"field\":\"version\"}' };
             DELETE invoice_payment_line WHERE invoice = $invoice;
             FOR $line IN $lines {
                 CREATE type::record('invoice_payment_line', $line.id) SET
                     invoice = $invoice,
                     position = $line.position,
                     percent = type::decimal($line.percent),
                     days = $line.days;
             };
             UPDATE $invoice SET
                 payment_term = type::record('payment_term', $term),
                 payment_term_name = $name,
                 payment_discount_percent = IF $set_discount THEN type::decimal($discount_percent) ELSE NONE END,
                 payment_discount_days = IF $set_discount THEN $discount_days ELSE NONE END,
                 payment_days = $days,
                 due_on = $due,
                 version = version + 1
             WHERE version = $version;",
        )
        .bind("id", invoice.row.id.clone())
        .bind("version", invoice.row.version)
        .bind("term", term.id)
        .bind("name", term.name)
        .bind("set_discount", schedule.discount.is_some())
        .bind(
            "discount_percent",
            schedule
                .discount
                .as_ref()
                .map(|discount| discount.percent.to_string())
                .unwrap_or_else(|| "0".to_string()),
        )
        .bind(
            "discount_days",
            schedule.discount.as_ref().map(|discount| discount.days).unwrap_or(0),
        )
        .bind("days", schedule.payment_days)
        .bind("due", schedule.due_on)
        .bind("lines", lines)
        .run()
        .await?;
    invoices::get(handle, &invoice.row.id).await
}

/// The schedule on an invoice, from the lines copied onto it and what it
/// comes to now. None when no term was applied.
pub async fn schedule_of(
    handle: &Handle,
    row: &InvoiceRow,
    total: Decimal,
) -> Result<Option<PaymentSchedule>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT percent, days FROM invoice_payment_line
             WHERE invoice = type::record('invoice', $id) ORDER BY position",
        )
        .bind(("id", row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<PaymentInstallment> = response.take(0).map_err(AppError::from)?;
    if lines.is_empty() {
        return Ok(None);
    }
    let places = u32::try_from(row.places).unwrap_or(2);
    // The day the terms count from is the stored due day less its days: the
    // day a draft was written, the day an invoice was issued. An invoice
    // issued before issuing moved the due day keeps the days it printed.
    let anchor = invoices::day_after(&row.due_on, -row.payment_days)?;
    let mut schedule = compute(
        &anchor,
        total,
        places,
        &lines,
        row.payment_discount_percent,
        row.payment_discount_days,
    )?;
    schedule.name = row.payment_term_name.clone().unwrap_or_default();
    Ok(Some(schedule))
}

/// Installments of `total` from `anchor`. `discount` is the early-payment
/// offer, not one of the installments. The latest installment (the greatest
/// number of days; the later line when two share it) receives the remainder.
pub fn compute(
    anchor: &str,
    total: Decimal,
    places: u32,
    lines: &[PaymentInstallment],
    discount_percent: Option<Decimal>,
    discount_days: Option<i64>,
) -> Result<PaymentSchedule> {
    checked_lines(lines)?;
    let discount = discount_of(discount_percent, discount_days)?;
    if total < Decimal::ZERO {
        return Err(AppError::new("invoice.amount_must_be_positive").on_field("amount"));
    }
    let total_minor = to_minor(total, places)?;
    // `max_by_key` keeps the later line when two installments fall on the same day.
    let last = lines
        .iter()
        .enumerate()
        .max_by_key(|(_, line)| line.days)
        .map(|(at, _)| at)
        .ok_or_else(|| AppError::new("invoice.payment_term_lines").on_field("lines"))?;
    let mut allocated = 0i64;
    let mut amounts = vec![0i64; lines.len()];
    for (at, line) in lines.iter().enumerate() {
        if at == last {
            continue;
        }
        let share = floored_share(total_minor, line.percent)?;
        amounts[at] = share;
        allocated += share;
    }
    let rest = total_minor - allocated;
    if rest < 0 {
        return Err(AppError::new("invoice.payment_term_lines").on_field("lines"));
    }
    amounts[last] = rest;
    let mut scheduled = Vec::with_capacity(lines.len());
    for (line, amount) in lines.iter().zip(amounts) {
        scheduled.push(PaymentScheduleLine {
            percent: line.percent,
            days: line.days,
            due_on: shift(anchor, line.days)?,
            amount: Decimal::new(amount, places),
        });
    }
    let latest = &scheduled[last];
    let offer = match discount {
        Some((percent, days)) => {
            let mut amount = Rounding::HalfUp.apply(total * percent / Decimal::ONE_HUNDRED, places);
            if amount > Rounding::HalfUp.apply(total, places) {
                amount = Rounding::HalfUp.apply(total, places);
            }
            Some(PaymentDiscount {
                percent,
                days,
                until: shift(anchor, days)?,
                amount,
            })
        }
        None => None,
    };
    Ok(PaymentSchedule {
        name: String::new(),
        payment_days: latest.days,
        due_on: latest.due_on.clone(),
        lines: scheduled,
        discount: offer,
    })
}

fn tidy_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::new("invoice.payment_term_name").on_field("name"));
    }
    Ok(name.to_string())
}

fn discount_of(percent: Option<Decimal>, days: Option<i64>) -> Result<Option<(Decimal, i64)>> {
    match (percent, days) {
        (None, None) => Ok(None),
        (Some(percent), Some(days))
            if percent > Decimal::ZERO && percent < Decimal::ONE_HUNDRED && days >= 0 =>
        {
            Ok(Some((percent, days)))
        }
        _ => Err(AppError::new("invoice.payment_term_discount").on_field("discountPercent")),
    }
}

fn checked_lines(lines: &[PaymentInstallment]) -> Result<()> {
    if lines.is_empty() {
        return Err(AppError::new("invoice.payment_term_lines").on_field("lines"));
    }
    for line in lines {
        if line.percent <= Decimal::ZERO || line.percent > Decimal::ONE_HUNDRED || line.days < 0 {
            return Err(AppError::new("invoice.payment_term_line").on_field("lines"));
        }
    }
    let sum: Decimal = lines.iter().map(|line| line.percent).sum();
    if sum != Decimal::ONE_HUNDRED {
        return Err(AppError::new("invoice.payment_term_lines").on_field("lines"));
    }
    Ok(())
}

fn binds(lines: &[PaymentInstallment]) -> Vec<serde_json::Value> {
    lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            serde_json::json!({
                "id": ids::new_id(),
                "position": at + 1,
                "percent": line.percent.to_string(),
                "days": line.days,
            })
        })
        .collect()
}

fn to_minor(total: Decimal, places: u32) -> Result<i64> {
    if places > 8 {
        return Err(AppError::new("invoice.payment_term_day").on_field("dueOn"));
    }
    let mut scaled = Rounding::HalfUp.apply(total, places);
    scaled.rescale(places);
    i64::try_from(scaled.mantissa())
        .map_err(|_| AppError::new("invoice.payment_term_lines").on_field("lines"))
}

fn floored_share(total_minor: i64, percent: Decimal) -> Result<i64> {
    // Down, not half-up: a half-up share on every line can leave the last one
    // short of zero. What is left goes on the latest installment.
    let mut whole = Rounding::Down.apply(
        Decimal::from(total_minor) * percent / Decimal::ONE_HUNDRED,
        0,
    );
    whole.rescale(0);
    i64::try_from(whole.mantissa())
        .map_err(|_| AppError::new("invoice.payment_term_lines").on_field("lines"))
}

fn shift(day: &str, days: i64) -> Result<String> {
    let start = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|_| AppError::internal("invoice.bad_day"))?;
    let due = start
        .checked_add_signed(chrono::Duration::days(days))
        .ok_or_else(|| AppError::new("invoice.payment_term_day").on_field("dueOn"))?;
    Ok(due.format("%Y-%m-%d").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(percent: &str, days: i64) -> PaymentInstallment {
        PaymentInstallment {
            percent: Decimal::from_str_exact(percent).expect("percent"),
            days,
        }
    }

    fn money(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("money")
    }

    #[test]
    fn net_30_is_the_whole_amount_thirty_days_on() {
        let schedule = compute(
            "2026-09-30",
            money("100.00"),
            2,
            &[line("100", 30)],
            None,
            None,
        )
        .expect("term");
        assert_eq!(schedule.due_on, "2026-10-30");
        assert_eq!(schedule.payment_days, 30);
        assert_eq!(schedule.lines[0].amount, money("100.00"));
        assert!(schedule.discount.is_none());
    }

    #[test]
    fn two_ten_net_30_offers_the_discount_and_keeps_the_net_date() {
        let schedule = compute(
            "2026-09-30",
            money("10.01"),
            2,
            &[line("100", 30)],
            Some(money("2")),
            Some(10),
        )
        .expect("term");
        let discount = schedule.discount.expect("discount");
        assert_eq!(discount.until, "2026-10-10");
        assert_eq!(discount.amount, money("0.20"));
        assert_eq!(schedule.due_on, "2026-10-30");
        assert_eq!(schedule.lines[0].amount, money("10.01"));
    }

    #[test]
    fn the_remainder_of_the_kurus_is_on_the_latest_installment() {
        let schedule = compute(
            "2026-09-30",
            money("10.01"),
            2,
            &[line("50", 30), line("50", 0)],
            None,
            None,
        )
        .expect("term");
        assert_eq!(schedule.lines[0].amount, money("5.01"));
        assert_eq!(schedule.lines[0].due_on, "2026-10-30");
        assert_eq!(schedule.lines[1].amount, money("5.00"));
        assert_eq!(schedule.lines[1].due_on, "2026-09-30");
        assert_eq!(schedule.due_on, "2026-10-30");
        let thirds = compute(
            "2026-09-30",
            money("1.00"),
            2,
            &[line("33.34", 0), line("33.33", 30), line("33.33", 60)],
            None,
            None,
        )
        .expect("thirds");
        assert_eq!(thirds.lines[0].amount, money("0.33"));
        assert_eq!(thirds.lines[1].amount, money("0.33"));
        assert_eq!(thirds.lines[2].amount, money("0.34"));
        assert_eq!(
            thirds.lines.iter().map(|line| line.amount).sum::<Decimal>(),
            money("1.00")
        );
    }

    #[test]
    fn percentages_that_do_not_add_up_are_refused() {
        let err = compute(
            "2026-09-30",
            money("10.00"),
            2,
            &[line("40", 0), line("40", 30)],
            None,
            None,
        )
        .expect_err("short");
        assert_eq!(err.code, "invoice.payment_term_lines");
        let err = compute(
            "2026-09-30",
            money("10.00"),
            2,
            &[line("100", 30)],
            Some(money("2")),
            Some(-1),
        )
        .expect_err("discount");
        assert_eq!(err.code, "invoice.payment_term_discount");
    }
}
