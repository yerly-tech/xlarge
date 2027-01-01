use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};

use super::{SALE_FIELDS, at_places, currency, fill_sms, sale, till, totals_with};
use crate::model::{Day, SaleFilter, SaleRow};

/// The sales of a day, at one till or all, newest first.
pub async fn sales(ctx: &Ctx, page: Page, filter: SaleFilter) -> Result<Listing<SaleRow>> {
    let day = filter
        .day
        .clone()
        .filter(|day| !day.trim().is_empty())
        .unwrap_or_else(|| ctx.today().date.format("%Y-%m-%d").to_string());
    let mut conditions: Vec<&'static str> =
        vec!["(completed_on = $day OR (completed_on = NONE AND state = 'draft'))"];
    let mut binds = page.query_binds();
    binds.push(("day", serde_json::json!(day)));
    if let Some(till) = filter.till.filter(|till| !till.trim().is_empty()) {
        conditions.push("till = type::record('pos_till', $till)");
        binds.push(("till", serde_json::json!(till)));
    }
    if page.searched().is_some() {
        conditions.push("fn::fold_key(code ?? '') CONTAINS fn::fold_key($query)");
    }
    conditions.push(READ_IN);
    company::extend_binds(ctx.handle(), &mut binds);
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "pos_sale",
            fields: SALE_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &SaleRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// A till's day, or every till's: how many sales were completed, what they
/// came to and how they were paid (cash less its change).
pub async fn day(ctx: &Ctx, filter: SaleFilter) -> Result<Day> {
    let day = filter
        .day
        .clone()
        .filter(|day| !day.trim().is_empty())
        .unwrap_or_else(|| ctx.today().date.format("%Y-%m-%d").to_string());
    let _wall = ctx.handle().company_read();
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {SALE_FIELDS} FROM pos_sale
             WHERE completed_on = $day AND state = 'completed'
                 AND ($till = NONE OR till = type::record('pos_till', $till)){READ_AND}"
        ))
        .bind(("day", day.clone()))
        .bind(("till", filter.till.filter(|till| !till.trim().is_empty())))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<SaleRow> = response.take(0).map_err(AppError::from)?;
    let (currency, places) = currency(ctx).await?;
    let (mut gross, mut card, mut transfer) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    let mut late_gross = None;
    for row in &rows {
        let (_, net, vat) = totals_with(
            &row.lines,
            row.discount.unwrap_or(Decimal::ZERO),
            row.loyalty_discount,
            places,
        );
        gross += net + vat + row.tip;
        if row.booked_at.is_some()
            && (row.after_count == Some(true)
                || xlarge_platform::clock::LocalDay::of(row.created_at, ctx.timezone())
                    .date
                    .to_string()
                    > day)
        {
            *late_gross.get_or_insert(Decimal::ZERO) += net + vat + row.tip;
        }
        card += row.card.unwrap_or(Decimal::ZERO);
        transfer += row.transfer.unwrap_or(Decimal::ZERO);
    }
    Ok(Day {
        late_gross: late_gross.map(|amount| at_places(amount, places)),
        day,
        sales: rows.len(),
        gross: at_places(gross, places),
        cash: at_places(gross - card - transfer, places),
        card: at_places(card, places),
        transfer: at_places(transfer, places),
        currency,
    })
}

/// A sale's receipt, as the workspace's printed page draws it (spec 088): the
/// fiscal identity where the workspace has invoicing, then its number, till
/// and moment above the lines, and under them the net, the VAT by rate, the
/// total, the payments and the change. The page's own name and logo are the
/// workspace's. It claims nothing fiscal: the till's certified register prints
/// that, and this page carries no legal sentence.
pub async fn receipt(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let sale = sale(ctx, id).await?;
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let money = |amount: Option<Decimal>| amount.map(|a| a.to_string()).unwrap_or_default();
    let mut heading = Vec::new();
    // Invoice is reached only where the workspace has it (spec 081). A shop
    // without it still prints the sale.
    if ctx.workspace_has("invoice") {
        let seller = xlarge_module_invoice::published::seller(ctx.handle()).await?;
        for (label, value) in [
            ("invoice.field.legal_name", seller.legal_name),
            ("invoice.field.tax_number", seller.tax_number),
            ("invoice.field.tax_office", seller.tax_office),
            ("invoice.field.address", seller.address),
            ("invoice.field.city", seller.city),
        ] {
            if let Some(value) = value.filter(|text| !text.trim().is_empty()) {
                heading.push(line(label, value));
            }
        }
    }
    heading.push(line(
        "pos.field.code",
        sale.row.code.clone().unwrap_or_default(),
    ));
    if let Some(local) = sale
        .row
        .local_code
        .as_deref()
        .filter(|code| !code.is_empty())
    {
        heading.push(line("pos.field.local_code", local.to_string()));
    }
    heading.extend([
        line("pos.field.till", sale.row.till_name.clone()),
        line(
            "pos.field.cashier",
            sale.row.cashier_name.clone().unwrap_or_default(),
        ),
        line(
            "pos.field.completed_at",
            sale.row
                .completed_at
                .map(|at| at.to_rfc3339())
                .unwrap_or_default(),
        ),
        line(
            "pos.field.partner",
            sale.row.partner_name.clone().unwrap_or_default(),
        ),
    ]);
    let mut closing = vec![line("pos.field.net", sale.net.to_string())];
    // One line per rate, in the order the lines met it, rather than one VAT
    // total that hides a second rate.
    let mut rates: Vec<(Decimal, Decimal)> = Vec::new();
    for view in &sale.views {
        match rates.iter_mut().find(|(rate, _)| *rate == view.line.rate) {
            Some((_, tax)) => *tax += view.tax,
            None => rates.push((view.line.rate, view.tax)),
        }
    }
    for (rate, tax) in rates {
        closing.push(line(
            "pos.field.vat",
            format!("{}% {}", rate.normalize(), tax),
        ));
    }
    closing.extend([line(
        "pos.field.gross",
        format!("{} {}", sale.gross, sale.currency),
    )]);
    if !sale.tip.is_zero() {
        closing.push(line(
            "pos.field.tip",
            format!("{} {}", sale.tip, sale.currency),
        ));
        closing.push(line(
            "pos.field.due",
            format!("{} {}", sale.due, sale.currency),
        ));
    }
    if let Some(discount) = sale.row.discount.filter(|discount| !discount.is_zero()) {
        closing.push(line(
            "pos.field.discount",
            format!("{}%", discount.normalize()),
        ));
    }
    if let Some(name) = sale
        .row
        .discount_product_name
        .clone()
        .filter(|name| !name.is_empty())
    {
        closing.push(line("pos.field.discount_product", name));
    }
    closing.extend([
        line("pos.field.cash", money(sale.row.cash)),
        line("pos.field.card", money(sale.row.card)),
        line("pos.field.transfer", money(sale.row.transfer)),
        line("pos.field.change", money(sale.row.change)),
    ]);
    Ok(serde_json::json!({
        "rows": sale.views,
        "printed": { "heading": heading, "closing": closing },
    }))
}

pub(crate) fn communication(ctx: &Ctx) -> Result<()> {
    if !ctx.workspace_has("communication") {
        return Err(AppError::new("pos.sms_not_configured"));
    }
    Ok(())
}

/// Send a completed sale's receipt to a phone (spec 192). It is one text, and
/// a workspace without communication has no SMS settings: that is said, not
/// worked around.
pub async fn sms_receipt(ctx: &Ctx, asked: &crate::model::SmsReceipt) -> Result<serde_json::Value> {
    communication(ctx)?;
    let sale = sale(ctx, &asked.id).await?;
    if sale.draft || !sale.reversible {
        return Err(AppError::new("pos.sms_only_completed").on_field("id"));
    }
    let code = sale.row.code.clone().unwrap_or_default();
    let amount = sale.due.normalize().to_string();
    let till = till(ctx.handle(), &sale.row.till).await?;
    let body = match till.sms_template.as_deref() {
        Some(template) => fill_sms(
            template,
            &code,
            &amount,
            &sale.currency,
            &sale.row.till_name,
        ),
        None => format!("Receipt {code}: {amount} {}", sale.currency),
    };
    let sent =
        xlarge_module_communication::published::send(ctx, &asked.phone, &body, "receipt").await?;
    Ok(serde_json::json!({
        "to": sent.to,
        "id": sent.id,
        "state": sent.state,
        "body": body,
    }))
}
