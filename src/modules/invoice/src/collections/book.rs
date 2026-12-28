use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::model::Receivable;

use super::{Owed, THROUGH_INVOICE, gross_of, part_of};

pub(super) mod receivables;

// ─────────────────────────── the book ───────────────────────────

/// The receivables' searched rows: the issued customer invoices, found by the
/// state index before the word is checked, so a palette ask does not read
/// every draft (spec 165). A return to a supplier is never a customer
/// receivable.
pub const RECEIVABLES_SEARCH: &str = "state = 'issued' \
     AND kind != 'return' \
     AND (number @@ $query OR customer_name @@ $query)";

/// The book narrowed by the same full-text index the invoices list uses
/// (spec 165), and no more heads than the page asked for: reading every issued
/// invoice and filtering in Rust is the scan this spec removes.
async fn read_book_searched(
    ctx: &Ctx,
    text: &str,
    limit: Option<u32>,
) -> Result<(
    Vec<BookHead>,
    Vec<BookCharge>,
    Vec<BookPaid>,
    Vec<BookBack>,
    Vec<BookCredit>,
)> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, record::id(partner) AS partner, customer_name,
                    currency, places, rounding ?? 0dec AS rounding, issued_on, due_on,
                    reversal_closings ?? [] AS closings
                 FROM invoice WITH INDEX invoice_state
                 WHERE {RECEIVABLES_SEARCH}{READ_AND} ORDER BY id LIMIT $limit;
             SELECT record::id(invoice) AS invoice, qty, unit_price, discount, vat_rate,
                    withholding_fraction, line_kind ?? 'product' AS line_kind, signed_gross, position,
                    loyalty_discount ?? 0 AS loyalty_discount, issued_net, issued_vat, issued_withheld
                 FROM invoice_line WHERE invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, held AS amount
                 FROM invoice_payment WHERE voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.withholding_fraction AS withholding_fraction,
                    line.issued_net AS issued_net, line.issued_vat AS issued_vat,
                    line.issued_withheld AS issued_withheld, net, vat, withheld
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, net, vat, withheld, line.vat_rate AS vat_rate,
                    line.vat_formula AS vat_formula, line.issued_net AS issued_net,
                    line.issued_vat AS issued_vat, document.direction AS direction
                 FROM invoice_note_line
                 WHERE document.direction IN ['credit', 'debit'] AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};"
        ))
        .bind(("query", text.to_string()))
        .bind(("limit", limit.unwrap_or(u32::MAX)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<BookHead> = response.take(0).map_err(AppError::from)?;
    let charged: Vec<BookCharge> = response.take(1).map_err(AppError::from)?;
    let paid: Vec<BookPaid> = response.take(2).map_err(AppError::from)?;
    let back: Vec<BookBack> = response.take(3).map_err(AppError::from)?;
    let credits: Vec<BookCredit> = response.take(4).map_err(AppError::from)?;
    Ok((heads, charged, paid, back, credits))
}

/// The whole book, newest first: what the receivables, credits and aging show
/// when nobody has typed a search.
async fn read_book_all(
    ctx: &Ctx,
) -> Result<(
    Vec<BookHead>,
    Vec<BookCharge>,
    Vec<BookPaid>,
    Vec<BookBack>,
    Vec<BookCredit>,
)> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, record::id(partner) AS partner, customer_name,
                    currency, places, rounding ?? 0dec AS rounding, issued_on, due_on,
                    reversal_closings ?? [] AS closings
                 FROM invoice WHERE state = 'issued' AND kind != 'return'{READ_AND} ORDER BY id DESC;
             SELECT record::id(invoice) AS invoice, qty, unit_price, discount, vat_rate,
                    withholding_fraction, line_kind ?? 'product' AS line_kind, signed_gross, position,
                    loyalty_discount ?? 0 AS loyalty_discount, issued_net, issued_vat, issued_withheld
                 FROM invoice_line WHERE invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, held AS amount
                 FROM invoice_payment WHERE voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.withholding_fraction AS withholding_fraction,
                    line.issued_net AS issued_net, line.issued_vat AS issued_vat,
                    line.issued_withheld AS issued_withheld, net, vat, withheld
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, net, vat, withheld, line.vat_rate AS vat_rate,
                    line.vat_formula AS vat_formula, line.issued_net AS issued_net,
                    line.issued_vat AS issued_vat, document.direction AS direction
                 FROM invoice_note_line
                 WHERE document.direction IN ['credit', 'debit'] AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<BookHead> = response.take(0).map_err(AppError::from)?;
    let charged: Vec<BookCharge> = response.take(1).map_err(AppError::from)?;
    let paid: Vec<BookPaid> = response.take(2).map_err(AppError::from)?;
    let back: Vec<BookBack> = response.take(3).map_err(AppError::from)?;
    let credits: Vec<BookCredit> = response.take(4).map_err(AppError::from)?;
    Ok((heads, charged, paid, back, credits))
}

/// A row of the book's head query, its lines, and its payments.
#[derive(Deserialize, SurrealValue)]
struct BookHead {
    id: String,
    number: Option<String>,
    partner: String,
    customer_name: String,
    currency: String,
    places: i64,
    rounding: Decimal,
    issued_on: Option<String>,
    due_on: String,
    closings: Vec<crate::allocation::Closing>,
}
#[derive(Deserialize, SurrealValue)]
struct BookCharge {
    invoice: String,
    qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
    withholding_fraction: Option<Decimal>,
    line_kind: String,
    signed_gross: Option<Decimal>,
    position: i64,
    loyalty_discount: i64,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    issued_withheld: Option<Decimal>,
}
impl BookCharge {
    /// What the line kept when its invoice was issued: net, VAT, withholding.
    fn kept(&self) -> Option<(Decimal, Decimal, Decimal)> {
        Some((self.issued_net?, self.issued_vat?, self.issued_withheld?))
    }
}
/// A returned quantity, with the line it came back from.
#[derive(Deserialize, SurrealValue)]
struct BookBack {
    net: Option<Decimal>,
    vat: Option<Decimal>,
    withheld: Option<Decimal>,
    invoice: String,
    qty: Decimal,
    line_qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
    withholding_fraction: Option<Decimal>,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    issued_withheld: Option<Decimal>,
}
/// What a live payment still holds.
#[derive(Deserialize, SurrealValue)]
struct BookPaid {
    invoice: String,
    amount: Decimal,
}
#[derive(Deserialize, SurrealValue)]
struct BookCredit {
    vat: Option<Decimal>,
    withheld: Option<Decimal>,
    invoice: String,
    net: Decimal,
    vat_rate: Decimal,
    vat_formula: Option<String>,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    direction: String,
}

/// The lines' gross and the VAT withheld, when the workspace's tax policy is
/// not today's. A down-payment line keeps the signed gross it was paid at.
/// The other lines go through the same engine the invoice screen uses, so a
/// price that already includes the tax, and a document rounded once, are one
/// amount here and there (spec 178).
fn policy_document(
    lines: &[&BookCharge],
    policy: &crate::tax_engine::Policy,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    use crate::tax_engine::{Charge, TaxLine};
    let mut ordered: Vec<&BookCharge> = lines.to_vec();
    ordered.sort_by_key(|line| line.position);
    let mut gross = Decimal::ZERO;
    let mut inputs = Vec::new();
    for line in ordered {
        if line.line_kind == "down_payment" {
            gross += line.signed_gross.unwrap_or(Decimal::ZERO);
            continue;
        }
        let mut charges = vec![Charge {
            code: "kdv".into(),
            group: "kdv".into(),
            percent: line.vat_rate,
            per_unit: Decimal::ZERO,
            sequence: 10,
            on_taxes: false,
            slices: Vec::new(),
            formula: None,
        }];
        if let Some(fraction) = line
            .withholding_fraction
            .filter(|fraction| !fraction.is_zero())
        {
            charges.push(Charge {
                code: "withholding".into(),
                group: "withholding".into(),
                percent: xlarge_platform::formula::multiply(fraction, Decimal::ONE_HUNDRED)?,
                per_unit: Decimal::ZERO,
                sequence: 20,
                on_taxes: true,
                slices: Vec::new(),
                formula: None,
            });
        }
        inputs.push(TaxLine {
            qty: line.qty,
            unit_price: line.unit_price,
            discount: line.discount,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges,
        });
    }
    let mut withheld = Decimal::ZERO;
    if !inputs.is_empty() {
        for worked in crate::tax_engine::compute(&inputs, policy, places)? {
            gross += worked.gross;
            withheld += worked.of_group("withholding");
        }
    }
    gross.rescale(places);
    withheld.rescale(places);
    Ok((gross, withheld))
}

/// Every issued invoice with what was paid and returned against it: the one
/// read the receivables, the credits and the aging are drawn from. Drafts and
/// cancelled invoices are not owed anything (376).
async fn book(ctx: &Ctx, search: Option<(&str, Option<u32>)>) -> Result<Vec<Receivable>> {
    let (heads, charged, paid, back, credits) = match search {
        Some((text, limit)) => read_book_searched(ctx, text, limit).await?,
        None => read_book_all(ctx).await?,
    };
    let places: BTreeMap<&str, u32> = heads
        .iter()
        .map(|head| (head.id.as_str(), u32::try_from(head.places).unwrap_or(2)))
        .collect();
    let policy = crate::tax_engine::policy(ctx.handle()).await?;
    #[derive(Clone, Copy, Default)]
    struct Sums {
        gross: Decimal,
        paid: Decimal,
        returned: Decimal,
        withheld: Decimal,
        returned_withheld: Decimal,
        credited: Decimal,
        debited: Decimal,
    }
    let mut sums: BTreeMap<&str, Sums> = BTreeMap::new();
    // A return is the part of the line it reverses, as the invoice screen
    // prices it, even when the document itself was rounded once.
    for line in &back {
        let Some(at) = places.get(line.invoice.as_str()) else {
            continue;
        };
        let (net, vat, held) = match (line.issued_net, line.issued_vat, line.issued_withheld) {
            (Some(net), Some(vat), Some(held)) => (
                part_of(net, line.qty, line.line_qty, *at)?,
                part_of(vat, line.qty, line.line_qty, *at)?,
                part_of(held, line.qty, line.line_qty, *at)?,
            ),
            _ => {
                let (net, vat) =
                    gross_of(line.qty, line.unit_price, line.discount, line.vat_rate, *at)?;
                let held = crate::invoices::withheld_of(vat, line.withholding_fraction, *at)?;
                (net, vat, held)
            }
        };
        let sum = sums.entry(line.invoice.as_str()).or_default();
        sum.returned += line.net.unwrap_or(net) + line.vat.unwrap_or(vat);
        sum.returned_withheld += line.withheld.unwrap_or(held);
    }
    // An issued invoice reads what its lines kept when it was issued: the
    // screen's arithmetic, with the tax policy, a formula tax and a loyalty
    // discount in it. One whose lines kept nothing (an older build's, before
    // its backfill) is worked out again below.
    let mut kept: BTreeMap<&str, Option<(Decimal, Decimal)>> = BTreeMap::new();
    for line in &charged {
        if !places.contains_key(line.invoice.as_str()) {
            continue;
        }
        let entry = kept
            .entry(line.invoice.as_str())
            .or_insert(Some((Decimal::ZERO, Decimal::ZERO)));
        *entry = match (*entry, line.kept()) {
            (Some((gross, withheld)), Some((net, vat, held))) => {
                Some((gross + net + vat, withheld + held))
            }
            _ => None,
        };
    }
    let mut unkept: Vec<&BookCharge> = Vec::new();
    for line in &charged {
        match kept.get(line.invoice.as_str()) {
            Some(Some(_)) | None => {}
            Some(None) => unkept.push(line),
        }
    }
    for (id, figures) in &kept {
        if let Some((gross, withheld)) = figures {
            let sum = sums.entry(id).or_default();
            sum.gross += *gross;
            sum.withheld += *withheld;
        }
    }
    for line in &unkept {
        if line.line_kind == "down_payment" || line.loyalty_discount <= 0 {
            continue;
        }
        let at = places[line.invoice.as_str()];
        sums.entry(line.invoice.as_str()).or_default().gross -=
            xlarge_module_sales::published::money_of(line.loyalty_discount, at);
    }
    if policy.is_today() {
        for line in &unkept {
            let at = places[line.invoice.as_str()];
            let sum = sums.entry(line.invoice.as_str()).or_default();
            if line.line_kind == "down_payment" {
                sum.gross += line.signed_gross.unwrap_or(Decimal::ZERO);
                continue;
            }
            let (net, vat) = gross_of(line.qty, line.unit_price, line.discount, line.vat_rate, at)?;
            let held = crate::invoices::withheld_of(vat, line.withholding_fraction, at)?;
            sum.gross += net + vat;
            sum.withheld += held;
        }
    } else {
        let mut grouped: BTreeMap<&str, Vec<&BookCharge>> = BTreeMap::new();
        for line in &unkept {
            grouped.entry(line.invoice.as_str()).or_default().push(line);
        }
        for (id, lines) in grouped {
            let at = places[id];
            let (gross, withheld) = policy_document(&lines, &policy, at)?;
            let sum = sums.entry(id).or_default();
            sum.gross += gross;
            sum.withheld += withheld;
        }
    }
    for payment in &paid {
        sums.entry(payment.invoice.as_str()).or_default().paid += payment.amount;
    }
    for line in &credits {
        let Some(at) = places.get(line.invoice.as_str()) else {
            continue;
        };
        let kept = line.issued_net.zip(line.issued_vat);
        let (net, vat) = crate::notes::priced(
            line.net,
            line.vat_rate,
            line.vat_formula.as_deref(),
            kept,
            *at,
        )?;
        let sum = sums.entry(line.invoice.as_str()).or_default();
        let payable = net + line.vat.unwrap_or(vat) - line.withheld.unwrap_or_default();
        if line.direction == "debit" {
            sum.debited += payable;
        } else {
            sum.credited += payable;
        }
    }
    let today = ctx.today().to_string();
    let today = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d")
        .map_err(|_| AppError::internal("invoice.bad_day"))?;
    let mut rows = Vec::with_capacity(heads.len());
    for head in &heads {
        let at = places.get(head.id.as_str()).copied().unwrap_or(2);
        let mut sums = sums.get(head.id.as_str()).copied().unwrap_or_default();
        sums.gross += head.rounding;
        for closing in &head.closings {
            sums.credited += crate::allocation::amount(closing.payable()?, at);
        }
        sums.gross.rescale(at);
        sums.withheld.rescale(at);
        sums.credited.rescale(at);
        sums.debited.rescale(at);
        // Collected at the till (spec 088): nothing stays open to chase.
        // What was collected is the gross less any withholding.
        if crate::invoices::paid_by_counter_sale(ctx.handle(), &head.id).await? {
            sums.paid += sums.gross - sums.withheld;
        }
        let owed = Owed::of(
            sums.gross - sums.withheld - sums.credited + sums.debited,
            sums.paid,
            sums.returned - sums.returned_withheld,
            at,
        );
        let gross = sums.gross;
        let withheld = sums.withheld;
        let days_overdue = chrono::NaiveDate::parse_from_str(&head.due_on, "%Y-%m-%d")
            .map(|due| (today - due).num_days().max(0))
            .unwrap_or(0);
        rows.push(Receivable {
            id: head.id.clone(),
            number: head.number.clone(),
            partner: head.partner.clone(),
            customer_name: head.customer_name.clone(),
            currency: head.currency.clone(),
            issued_on: head.issued_on.clone(),
            due_on: head.due_on.clone(),
            days_overdue,
            gross,
            withheld,
            paid: owed.paid,
            returned: owed.returned,
            open: owed.open,
            credit: owed.credit,
            payment_state: owed.state.to_string(),
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod book_company {
    use rust_decimal::Decimal;
    use xlarge_platform::clock::Clock;
    use xlarge_platform::context::Ctx;
    use xlarge_platform::db::{Db, Handle, TenantId};
    use xlarge_platform::error::Result;
    use xlarge_platform::files::Store;
    use xlarge_platform::identity::{self, NewUser, Role};
    use xlarge_platform::tenant;

    use crate::invoices;
    use crate::model::{Issuing, NewInvoice, NewLine, NewPayment, NewReturn, NewReturnLine};
    use crate::notes::{self, NewNote, NewNoteLine};

    use super::{read_book_all, read_book_searched};

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    async fn north_and_south() -> Result<(Ctx, String, String)> {
        let db = Db::in_memory()
            .await?
            .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
        tenant::create(
            &db,
            tenant::NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&handle).await?;
        xlarge_module_partners::migrate(&handle).await?;
        xlarge_module_uom::migrate(&handle).await?;
        xlarge_module_uom::actions::seed(&handle).await?;
        xlarge_module_tax::migrate(&handle).await?;
        xlarge_module_tax::actions::seed(&handle).await?;
        xlarge_module_currency::migrate(&handle).await?;
        xlarge_module_currency::actions::seed(&handle).await?;
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_sales::migrate(&handle).await?;
        xlarge_module_sales::extend(&handle).await?;
        xlarge_module_sales::actions::seed(&handle).await?;
        crate::migrate(&handle).await?;
        crate::extend(&handle).await?;
        crate::seed(&handle).await?;
        for module in ["partners", "sales", "invoice"] {
            xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
        }
        for (email, name, role) in [
            ("owner@example.com", "Owner", Role::Owner),
            ("seller@example.com", "Seller", Role::Manager),
            ("operator@example.com", "Operator", Role::Operator),
        ] {
            identity::create_user(
                &handle,
                NewUser {
                    email: email.into(),
                    name: name.into(),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?;
        }
        let customer = xlarge_module_partners::actions::create(
            &handle,
            serde_json::from_value(serde_json::json!({
                "name": "Deniz Su", "kind": "customer", "firstName": "Deniz", "familyName": "Su",
            }))
            .expect("a partner"),
        )
        .await?
        .id;
        let north = open(&db, &handle, "owner@example.com").await?;
        crate::identity::set(
            &north,
            serde_json::from_value(
                serde_json::json!({ "legalName": "Acme", "taxNumber": "1234567890" }),
            )
            .expect("an identity"),
        )
        .await?;
        let north_invoice = issue(&north, &customer).await?;
        handle
            .conn()
            .query("CREATE type::record('company', 'south') SET name = 'South'")
            .await?
            .check()?;
        let seller = identity::get_user(&handle, "seller@example.com").await?;
        identity::add_company_member(&handle, "south", &seller.id).await?;
        let south = open(&db, &handle, "seller@example.com").await?;
        let south_invoice = issue(&south, &customer).await?;
        let payment = crate::collections::record_payment(
            &south,
            NewPayment {
                id: south_invoice.clone(),
                paid_on: "2026-09-30".into(),
                amount: d("17"),
                method: "transfer".into(),
                reference: None,
            },
        )
        .await?;
        let written = crate::published::payment_refunded(&south, &payment.id, d("17")).await?;
        let (all, companies) = xlarge_platform::company::bound(south.handle());
        south
            .handle()
            .guarded(written.statement)
            .bind(written.bind, written.values)
            .bind("xl_open", all)
            .bind("xl_companies", companies)
            .run()
            .await?;
        let operator = identity::get_user(&handle, "operator@example.com").await?;
        identity::add_company_member(&handle, "the", &operator.id).await?;
        let operator = open(&db, &handle, "operator@example.com").await?;
        assert_eq!(crate::posting::refunds(south.handle()).await?.len(), 1);
        assert!(crate::posting::refunds(operator.handle()).await?.is_empty());
        let back = crate::collections::start_return(
            &south,
            NewReturn {
                id: south_invoice.clone(),
                document_kind: "return_invoice".into(),
                document_number: Some("abc2026000000099".into()),
                document_on: "2026-09-30".into(),
                note: None,
            },
        )
        .await?;
        crate::collections::add_return_line(
            &south,
            NewReturnLine {
                id: back.row.id,
                position: 1,
                // Leave room for the price credit on the same line below.
                qty: d("0.5"),
            },
        )
        .await?;
        notes::credit_note(
            &south,
            NewNote {
                invoice: south_invoice.clone(),
                id: None,
                lines: vec![NewNoteLine {
                    position: 1,
                    net: d("5"),
                }],
                note: None,
                day: None,
                credit_note: None,
            },
        )
        .await?;
        Ok((north, north_invoice, south_invoice))
    }

    async fn open(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
        let grant = identity::sign_in(handle, email, "a long enough password").await?;
        Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
    }

    async fn issue(ctx: &Ctx, partner: &str) -> Result<String> {
        let draft = invoices::create(
            ctx,
            NewInvoice {
                partner: partner.into(),
                currency: None,
                payment_days: Some(30),
                note: None,
            },
        )
        .await?;
        invoices::add_line(
            ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d("1"),
                unit: None,
                unit_price: d("100"),
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code: None,
            },
        )
        .await?;
        let draft = invoices::get(ctx.handle(), &draft.row.id).await?;
        let issued = invoices::issue(
            ctx,
            Issuing {
                id: draft.row.id,
                version: draft.row.version,
                rate: None,
            },
        )
        .await?;
        Ok(issued.row.id)
    }

    fn keeps_theirs_out(ids: &[String], theirs: &str) {
        assert!(
            !ids.iter().any(|id| id == theirs),
            "another company's row was loaded"
        );
    }

    /// The receivables book must not load another company's lines, payments,
    /// returns or price notes into this process (spec 189).
    #[tokio::test]
    async fn the_book_does_not_load_another_companys_lines() -> Result<()> {
        let (north, ours, theirs) = north_and_south().await?;
        let (heads, charged, paid, back, credits) = read_book_all(&north).await?;
        assert!(heads.iter().any(|head| head.id == ours));
        keeps_theirs_out(
            &heads.iter().map(|head| head.id.clone()).collect::<Vec<_>>(),
            &theirs,
        );
        assert!(
            charged.iter().any(|line| line.invoice == ours),
            "our line was not loaded"
        );
        keeps_theirs_out(
            &charged
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );
        keeps_theirs_out(
            &paid
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );
        keeps_theirs_out(
            &back
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );
        keeps_theirs_out(
            &credits
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );

        let (heads, charged, paid, back, credits) =
            read_book_searched(&north, "Deniz", Some(20)).await?;
        assert!(heads.iter().any(|head| head.id == ours));
        assert!(charged.iter().all(|line| line.invoice != theirs));
        assert!(paid.iter().all(|line| line.invoice != theirs));
        assert!(back.iter().all(|line| line.invoice != theirs));
        assert!(credits.iter().all(|line| line.invoice != theirs));
        Ok(())
    }

    /// Each book read names the wall on its child queries. The company session
    /// already hides a linked invoice it cannot see; the predicate is what
    /// keeps the rows out when that link is readable.
    #[test]
    fn the_book_reads_name_the_invoice_company() {
        let src = [include_str!("book.rs"), include_str!("month.rs")].concat();
        for name in [
            "async fn read_book_searched",
            "async fn read_book_all",
            "pub async fn invoiced_month",
        ] {
            let start = src
                .find(name)
                .unwrap_or_else(|| panic!("{name} is missing"));
            let rest = &src[start + name.len()..];
            let end = rest
                .find("\nasync fn ")
                .or_else(|| rest.find("\npub async fn "))
                .or_else(|| rest.find("\n// ─"))
                .unwrap_or(rest.len());
            assert!(
                rest[..end].contains("THROUGH_INVOICE"),
                "{name} reads child rows without the company predicate"
            );
        }
    }
}
