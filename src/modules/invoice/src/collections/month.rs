use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

use crate::model::{Invoiced, InvoicedMonth};

use super::{THROUGH_INVOICE, gross_of, part_of};

// ─────────────────────────── a salesperson's month ───────────────────────────

/// Each salesperson's invoiced month: the issued invoices of the month under
/// their name, net of what came back, in the workspace's currency at each
/// invoice's own rate, against their target, with the commission on it.
pub async fn invoiced_month(ctx: &Ctx, month: Option<&str>) -> Result<InvoicedMonth> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        currency: String,
        base_currency: String,
        places: i64,
        rate: Option<Decimal>,
        person: String,
        company: String,
    }
    #[derive(Deserialize, SurrealValue)]
    struct Charge {
        invoice: String,
        qty: Decimal,
        /// The invoice line's own quantity: the returned part is a share of it.
        line_qty: Decimal,
        unit_price: Decimal,
        discount: Decimal,
        vat_rate: Decimal,
        /// The net the line kept when its invoice was issued.
        issued_net: Option<Decimal>,
        net: Option<Decimal>,
    }
    let handle = ctx.handle();
    let month = match month.map(str::trim).filter(|month| !month.is_empty()) {
        Some(month) => {
            chrono::NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")
                .map_err(|_| AppError::new("invoice.not_a_month").on_field("month"))?;
            month.to_string()
        }
        None => ctx.today().to_string().chars().take(7).collect(),
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, currency, base_currency, places, rate,
                    record::id(salesperson ?? created_by) AS person,
                    record::id(company ?? type::record('company', 'the')) AS company
                 FROM invoice
                 WHERE state = 'issued' AND kind != 'return'
                   AND string::starts_with(issued_on ?? '', $month){READ_AND};
             SELECT record::id(invoice) AS invoice, qty, qty AS line_qty, unit_price, discount,
                    vat_rate, issued_net
                 FROM invoice_line
                 WHERE invoice.state = 'issued' AND invoice.kind != 'return'
                   AND string::starts_with(invoice.issued_on ?? '', $month)
                   AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.issued_net AS issued_net, net
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued'
                   AND invoice.kind != 'return'
                   AND string::starts_with(invoice.issued_on ?? '', $month)
                   AND {THROUGH_INVOICE};",
        ))
        .bind(("month", month.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut heads: Vec<Head> = response.take(0).map_err(AppError::from)?;
    // The company session cannot read `app_user` (spec 177). The id came
    // off the invoice; the address is read on the editor connection, which
    // is what a target is keyed by.
    for head in &mut heads {
        if let Ok(user) = xlarge_platform::identity::get_by_id(handle, &head.person).await {
            head.person = user.email;
        }
    }
    let charged: Vec<Charge> = response.take(1).map_err(AppError::from)?;
    let back: Vec<Charge> = response.take(2).map_err(AppError::from)?;
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let base_places = crate::invoices::places_of(handle, &base).await?;
    let mut rows: BTreeMap<String, Invoiced> = BTreeMap::new();
    let mut made: BTreeMap<String, BTreeMap<String, Decimal>> = BTreeMap::new();
    let blank = |person: &str| Invoiced {
        person: person.to_string(),
        name: String::new(),
        invoices: 0,
        invoiced: Decimal::ZERO,
        target: None,
        reached: None,
        commission_rate: None,
        commission: None,
    };
    for head in &heads {
        let places = u32::try_from(head.places).unwrap_or(2);
        let mut net = Decimal::ZERO;
        for (lines, sign) in [(&charged, Decimal::ONE), (&back, Decimal::NEGATIVE_ONE)] {
            for line in lines.iter().filter(|line| line.invoice == head.id) {
                // The net the line kept when it was issued, or the part of it
                // that came back: the invoice's own arithmetic.
                let line_net = match line.issued_net {
                    Some(kept) => part_of(kept, line.qty, line.line_qty, places)?,
                    None => {
                        gross_of(
                            line.qty,
                            line.unit_price,
                            line.discount,
                            line.vat_rate,
                            places,
                        )?
                        .0
                    }
                };
                net += sign * line.net.unwrap_or(line_net);
            }
        }
        if let Some(rate) = crate::invoices::exchange_rate(
            &head.currency,
            &head.base_currency,
            Some(head.rate.unwrap_or_default()),
        ) {
            net *= rate;
        }
        let row = rows
            .entry(head.person.clone())
            .or_insert_with(|| blank(&head.person));
        row.invoices += 1;
        row.invoiced += net;
        *made
            .entry(head.person.clone())
            .or_default()
            .entry(head.company.clone())
            .or_default() += net;
    }
    let targets = xlarge_module_sales::published::targets_of_month(handle, &month).await?;
    for target in &targets {
        rows.entry(target.person.clone())
            .or_insert_with(|| blank(&target.person));
    }
    for row in rows.values_mut() {
        if let Ok(user) = xlarge_platform::identity::get_user(handle, &row.person).await {
            row.name = user.name;
        }
        let mut invoiced = Rounding::HalfUp.apply(row.invoiced, base_places);
        invoiced.rescale(base_places);
        row.invoiced = invoiced;
        let made = made.get(&row.person).cloned().unwrap_or_default();
        let against =
            xlarge_module_sales::published::against(&row.person, &targets, &made, base_places);
        row.target = against.target;
        row.reached = against.reached;
        row.commission_rate = against.commission_rate;
        row.commission = against.commission;
    }
    Ok(InvoicedMonth {
        month,
        currency: base,
        rows: rows.into_values().collect(),
        next_cursor: None,
    })
}
