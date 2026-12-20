//! The posting run (spec 027): every issued invoice, payment and return is
//! posted once, from the profiles' accounts, in lira at its invoice's rate;
//! what was undone is reversed; a document in a closed month waits; an
//! account the chart has not refuses the posting by name.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_accounting::model::{Closing, NewAccount, Reopening};
use xlarge_module_accounting::posting::ProfileChange;
use xlarge_module_accounting::{check, ledger, posting};
use xlarge_module_invoice::model::{
    At, Invoice, Issuing, NewInvoice, NewLine, NewPayment, NewReturn, NewReturnLine,
    PartnerFiscalChange, Voiding,
};
use xlarge_module_invoice::rounding::RoundingChange;
use xlarge_module_invoice::{
    collections, identity as fiscal, invoices, notes, published, rounding,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
    customer: String,
    abroad: String,
    supplier: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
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
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    ledger::seed(&handle).await?;
    posting::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let partner = |body: serde_json::Value| async {
        Ok::<String, AppError>(
            xlarge_module_partners::actions::create(
                &handle,
                serde_json::from_value(body).expect("a partner"),
            )
            .await?
            .id,
        )
    };
    let customer = partner(json!({ "name": "Deniz Su", "kind": "customer" })).await?;
    let abroad = partner(json!({ "name": "Rhein Labor GmbH", "kind": "customer" })).await?;
    let supplier = partner(json!({ "name": "Reagent Co", "kind": "supplier" })).await?;
    let found = fiscal::partner_fiscal(&handle, &abroad).await?;
    fiscal::set_partner_fiscal(
        &ctx,
        PartnerFiscalChange {
            id: abroad.clone(),
            version: found.version,
            e_invoice: None,
            e_despatch: None,
            e_profile: None,
            tax_office: None,
            country: Some("de".into()),
            fiscal_position: None,
        },
    )
    .await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BUFFER".into(),
            name: "pH 7 buffer".into(),
            barcode: None,
            customs_code: Some("382200000000".into()),
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    Ok(World {
        handle,
        ctx,
        customer,
        abroad,
        supplier,
    })
}

/// An issued invoice for `partner`: `qty` at `price` under `vat`.
async fn an_invoice(
    world: &World,
    partner: &str,
    currency: Option<&str>,
    line: (&str, &str, &str),
    rate: Option<&str>,
) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: partner.into(),
            currency: currency.map(str::to_string),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d(line.0),
            unit: None,
            unit_price: d(line.1),
            discount: None,
            vat_code: line.2.into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: rate.map(d),
        },
    )
    .await
}

/// The lines of the entry standing for a document, as (account, debit,
/// credit, partner).
async fn posted(
    handle: &Handle,
    document: &str,
) -> Result<Vec<(String, Decimal, Decimal, Option<String>)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE document = $document AND source = 'posting'
               AND (ledger ?? 'VUK') = 'VUK'
               AND (SELECT VALUE id FROM journal_entry WHERE reverses = $parent.id
                   AND (ledger ?? 'VUK') = 'VUK')[0] = NONE",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let Some(id) = ids.first() else {
        return Ok(Vec::new());
    };
    let entry = ledger::entry(handle, id).await?;
    Ok(entry
        .lines
        .into_iter()
        .map(|line| (line.account, line.debit, line.credit, line.partner))
        .collect())
}

/// Every entry's debits and credits, added up: the trial balance's total.
async fn totals(handle: &Handle) -> Result<(Decimal, Decimal)> {
    let mut response = handle
        .conn()
        .query(
            "SELECT math::sum(lines.debit) AS debit, math::sum(lines.credit) AS credit
             FROM journal_entry",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let sum = |key: &str| -> Decimal {
        rows.iter()
            .map(|row| d(row[key].to_string().trim_matches('"')))
            .sum()
    };
    Ok((sum("debit"), sum("credit")))
}

async fn journal_rows(handle: &Handle, document: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, ledger,
                 IF base = NONE THEN NONE ELSE record::id(base) END AS base,
                 posting, number, seal
             FROM journal_entry WHERE document = $document AND source = 'posting'",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn assert_base_pair(handle: &Handle, document: &str) -> Result<()> {
    let rows = journal_rows(handle, document).await?;
    assert_eq!(rows.len(), 2, "{document}: {rows:?}");
    let vuk = rows
        .iter()
        .find(|row| row["ledger"] == "VUK")
        .expect("VUK entry");
    let mirror = rows
        .iter()
        .find(|row| row["ledger"] == "TFRS_IFRS")
        .expect("TFRS/IFRS entry");
    assert_eq!(mirror["base"], vuk["id"]);
    assert_eq!(mirror["posting"], vuk["posting"]);
    assert!(vuk["posting"].as_str().is_some_and(|key| !key.is_empty()));
    assert!(vuk["seal"].as_str().is_some_and(|seal| seal.len() == 64));
    assert!(mirror["seal"].as_str().is_some_and(|seal| seal.len() == 64));
    Ok(())
}

// invariant 422
#[tokio::test]
async fn every_document_is_posted_once_from_its_profile() -> Result<()> {
    let world = ready().await?;
    let home = an_invoice(&world, &world.customer, None, ("2", "500", "KDV20"), None).await?;
    let abroad = an_invoice(
        &world,
        &world.abroad,
        Some("USD"),
        ("1", "300", "KDV0"),
        Some("41.5"),
    )
    .await?;
    let paid = collections::record_payment(
        &world.ctx,
        NewPayment {
            id: home.row.id.clone(),
            paid_on: "2026-09-30".into(),
            amount: d("1200"),
            method: "transfer".into(),
            reference: Some("EFT-1".into()),
        },
    )
    .await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: home.row.id.clone(),
            document_kind: "return_invoice".into(),
            document_number: Some("DEN2026000000001".into()),
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 1,
            qty: d("1"),
        },
    )
    .await?;

    let ran = posting::run(&world.ctx).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (4, 0, 0),
        "{ran:?}"
    );
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    let customer = Some(world.customer.clone());
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", home.row.id)).await?,
        vec![
            ("120".into(), d("1200"), d("0"), customer.clone()),
            ("600".into(), d("0"), d("1000"), None),
            ("391".into(), d("0"), d("200"), None),
        ]
    );
    // In lira, at the invoice's rate; no VAT, no VAT line.
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", abroad.row.id)).await?,
        vec![
            ("120".into(), d("12450"), d("0"), Some(world.abroad.clone())),
            ("601".into(), d("0"), d("12450"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("payment:{}", paid.id)).await?,
        vec![
            ("102".into(), d("1200"), d("0"), None),
            ("120".into(), d("0"), d("1200"), customer.clone()),
        ]
    );
    // Their return invoice: the VAT is ours to deduct (Yerly Tech, 191).
    assert_eq!(
        posted(&world.handle, &format!("return:{}", back.row.id)).await?,
        vec![
            ("610".into(), d("500"), d("0"), None),
            ("191".into(), d("100"), d("0"), None),
            ("120".into(), d("0"), d("600"), customer),
        ]
    );
    for document in [
        format!("invoice:{}", home.row.id),
        format!("invoice:{}", abroad.row.id),
        format!("payment:{}", paid.id),
        format!("return:{}", back.row.id),
    ] {
        assert_base_pair(&world.handle, &document).await?;
    }
    let (debit, credit) = totals(&world.handle).await?;
    assert_eq!(debit, credit, "the trial balance balances");

    // A second run posts nothing, and the amounts are the same.
    let again = posting::run(&world.ctx).await?;
    assert_eq!((again.posted, again.reversed), (0, 0), "{again:?}");
    assert_eq!(totals(&world.handle).await?, (debit, credit));
    Ok(())
}

#[tokio::test]
async fn concurrent_posting_retries_leave_one_linked_pair() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(&world, &world.customer, None, ("1", "100", "KDV20"), None).await?;
    let document = format!("invoice:{}", invoice.row.id);

    let (first, second) = tokio::join!(posting::run(&world.ctx), posting::run(&world.ctx));
    let first = first?;
    let second = second?;
    assert_eq!(first.posted + second.posted, 1, "{first:?} {second:?}");
    assert!(first.refused.is_empty() && second.refused.is_empty());
    assert_base_pair(&world.handle, &document).await?;
    assert_eq!(posting::run(&world.ctx).await?.posted, 0);
    assert_base_pair(&world.handle, &document).await?;
    Ok(())
}

#[tokio::test]
async fn a_failed_mirror_rolls_back_vuk_and_the_retry_writes_the_pair_once() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(&world, &world.customer, None, ("1", "100", "KDV20"), None).await?;
    let document = format!("invoice:{}", invoice.row.id);
    let posting_key = format!("{document}#1");
    let cash = ledger::by_code(&world.handle, "100")
        .await?
        .expect("cash")
        .id;
    let bank = ledger::by_code(&world.handle, "102")
        .await?
        .expect("bank")
        .id;
    world
        .handle
        .conn()
        .query(
            "CREATE journal_entry:blocker SET ledger = 'TFRS_IFRS',
                 number = 'TFRS-BLOCK', day = '2026-09-30', period = '2026-09',
                 description = 'a conflicting mirror key', source = 'manual', journal = 'general',
                 posting = $posting, document = $document,
                 lines = [
                     { account: type::record('account', $cash), debit: 1dec, credit: 0dec },
                     { account: type::record('account', $bank), debit: 0dec, credit: 1dec }
                 ], created_by = 'owner@example.com'",
        )
        .bind(("posting", posting_key))
        .bind(("document", document.clone()))
        .bind(("cash", cash))
        .bind(("bank", bank))
        .await?
        .check()?;

    let err = posting::run(&world.ctx)
        .await
        .expect_err("the occupied TFRS/IFRS key refuses the pair");
    assert_eq!(err.code, "db.duplicate");
    assert!(journal_rows(&world.handle, &document).await?.is_empty());

    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT journal_entry_is_kept ON TABLE journal_entry;
             DELETE journal_entry:blocker;",
        )
        .await?
        .check()?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    let rows = journal_rows(&world.handle, &document).await?;
    assert_base_pair(&world.handle, &document).await?;
    assert!(
        rows.iter().all(|row| row["number"] == "SAT-2026-000001"),
        "the refused transaction consumed no number: {rows:?}"
    );
    assert_eq!(posting::run(&world.ctx).await?.posted, 0);
    assert_base_pair(&world.handle, &document).await?;
    Ok(())
}

async fn paid_usd_receivable(price: &str, vat: &str, payments: &[&str]) -> Result<Decimal> {
    let world = ready().await?;
    let invoice = an_invoice(
        &world,
        &world.customer,
        Some("USD"),
        ("1", price, vat),
        Some("41.5"),
    )
    .await?;
    let mut documents = vec![format!("invoice:{}", invoice.row.id)];
    for amount in payments {
        let id = pay_and_post(&world, &invoice, amount).await?;
        documents.push(format!("payment:{id}"));
    }
    let again = posting::run(&world.ctx).await?;
    assert_eq!((again.posted, again.reversed), (0, 0));
    assert!(again.refused.is_empty(), "{:?}", again.refused);
    let mut balance = Decimal::ZERO;
    for document in documents {
        let lines = posted(&world.handle, &document).await?;
        if document.starts_with("invoice:") && vat == "KDV20" {
            assert!(lines.contains(&("391".into(), d("0"), d("69.31"), None)));
            assert!(lines.contains(&("600".into(), d("0"), d("345.69"), None)));
        }
        let (_, debit, credit, _) = lines
            .into_iter()
            .find(|(account, _, _, partner)| {
                account == "120" && partner.as_ref() == Some(&world.customer)
            })
            .unwrap_or_else(|| panic!("missing receivable for {document}"));
        balance += debit - credit;
    }
    Ok(balance)
}

#[tokio::test]
async fn paid_usd_invoice_with_vat_clears_the_base_receivable() -> Result<()> {
    assert_eq!(
        paid_usd_receivable("8.33", "KDV20", &["10.00"]).await?,
        d("0.00")
    );
    Ok(())
}

#[tokio::test]
async fn paid_usd_invoice_in_two_parts_clears_the_base_receivable() -> Result<()> {
    assert_eq!(
        paid_usd_receivable("10.00", "KDV0", &["3.33", "6.67"]).await?,
        d("0.00")
    );
    Ok(())
}

async fn pay_and_post(world: &World, invoice: &Invoice, amount: &str) -> Result<String> {
    let paid = collections::record_payment(
        &world.ctx,
        NewPayment {
            id: invoice.row.id.clone(),
            paid_on: "2026-09-30".into(),
            amount: d(amount),
            method: "transfer".into(),
            reference: None,
        },
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    Ok(paid.id)
}

async fn assert_profit(world: &World, expected: Decimal) -> Result<()> {
    let period =
        xlarge_platform::clock::Period::asked("this_month", None, None, world.ctx.today().date)?;
    let earned = xlarge_module_accounting::profit::profitability(&world.ctx, period).await?;
    assert_eq!(earned.revenue, expected);
    for rows in [&earned.by_product, &earned.by_customer] {
        assert_eq!(
            rows.iter().map(|row| row.revenue).sum::<Decimal>(),
            expected
        );
    }
    Ok(())
}

async fn closing_adjustment(credit: bool) -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(
        &world,
        &world.customer,
        Some("USD"),
        ("10", "1", "KDV0"),
        Some("41.5"),
    )
    .await?;
    let paid = pay_and_post(&world, &invoice, "3.33").await?;
    let document = if credit {
        let note = notes::credit_note(
            &world.ctx,
            notes::NewNote {
                invoice: invoice.row.id.clone(),
                lines: vec![notes::NewNoteLine {
                    position: 1,
                    net: d("6.67"),
                }],
                note: None,
                day: None,
                credit_note: None,
                id: None,
            },
        )
        .await?;
        format!("note:{}", note.id)
    } else {
        let back = collections::start_return(
            &world.ctx,
            NewReturn {
                id: invoice.row.id.clone(),
                document_kind: "return_form".into(),
                document_number: None,
                document_on: "2026-09-30".into(),
                note: None,
            },
        )
        .await?;
        collections::add_return_line(
            &world.ctx,
            NewReturnLine {
                id: back.row.id.clone(),
                position: 1,
                qty: d("6.67"),
            },
        )
        .await?;
        format!("return:{}", back.row.id)
    };
    assert_eq!(
        invoices::get(&world.handle, &invoice.row.id).await?.open,
        d("0")
    );
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0));
    assert_eq!(
        posted(&world.handle, &format!("payment:{paid}")).await?[1].2,
        d("138.20")
    );
    assert!(posted(&world.handle, &document).await?.contains(&(
        "120".into(),
        d("0"),
        d("276.80"),
        Some(world.customer.clone())
    )));
    assert_profit(&world, d("138.20")).await?;
    let again = posting::run(&world.ctx).await?;
    assert_eq!((again.posted, again.reversed), (0, 0));
    Ok(())
}

#[tokio::test]
async fn settlement_return_after_payment() -> Result<()> {
    closing_adjustment(false).await
}

#[tokio::test]
async fn settlement_credit_after_payment() -> Result<()> {
    closing_adjustment(true).await
}

#[tokio::test]
async fn settlement_negative_remainder_debits_the_customer() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(
        &world,
        &world.customer,
        Some("USD"),
        ("1", "0.04", "KDV0"),
        Some("0.5"),
    )
    .await?;
    for _ in 0..3 {
        pay_and_post(&world, &invoice, "0.01").await?;
    }
    let last = pay_and_post(&world, &invoice, "0.01").await?;
    assert_eq!(
        posted(&world.handle, &format!("payment:{last}")).await?,
        vec![
            ("102".into(), d("0"), d("0.01"), None),
            (
                "120".into(),
                d("0.01"),
                d("0"),
                Some(world.customer.clone())
            ),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("fx:{last}")).await?[0].1,
        d("0.02")
    );
    let again = posting::run(&world.ctx).await?;
    assert_eq!((again.posted, again.reversed), (0, 0));
    Ok(())
}

#[tokio::test]
async fn settlement_void_reverses_the_rounding_gain() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(
        &world,
        &world.customer,
        Some("USD"),
        ("1", "10", "KDV0"),
        Some("41.5"),
    )
    .await?;
    pay_and_post(&world, &invoice, "3.33").await?;
    let last = pay_and_post(&world, &invoice, "6.67").await?;
    let fx = format!("fx:{last}");
    assert_eq!(posted(&world.handle, &fx).await?[1].2, d("0.01"));
    let payment = collections::payment(&world.handle, &last).await?;
    collections::void_payment(
        &world.ctx,
        Voiding {
            id: last.clone(),
            version: payment.version,
            void_reason: Some("bounced".into()),
        },
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 2));
    assert!(posted(&world.handle, &fx).await?.is_empty());
    assert!(
        posted(&world.handle, &format!("payment:{last}"))
            .await?
            .is_empty()
    );
    let again = posting::run(&world.ctx).await?;
    assert_eq!((again.posted, again.reversed), (0, 0));
    Ok(())
}

#[tokio::test]
async fn settlement_profit_keeps_the_legacy_sale_net() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(
        &world,
        &world.customer,
        Some("USD"),
        ("1", "8.33", "KDV20"),
        Some("41.5"),
    )
    .await?;
    let document = format!("invoice:{}", invoice.row.id);
    world.handle.conn().query(
        "CREATE journal_entry SET number = 'LEGACY', day = '2026-09-30', period = '2026-09',
         description = 'Before gross conversion', source = 'posting', document = $document,
         lines = [
            {account: (SELECT VALUE id FROM account WHERE code = '120')[0], partner: type::record('partner', $partner), debit: 415.01dec, credit: 0dec},
            {account: (SELECT VALUE id FROM account WHERE code = '600')[0], debit: 0dec, credit: 345.70dec},
            {account: (SELECT VALUE id FROM account WHERE code = '391')[0], debit: 0dec, credit: 69.31dec}
         ], created_by = 'owner@example.com'"
    ).bind(("document", document)).bind(("partner", world.customer.clone())).await?.check()?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 0));
    assert_profit(&world, d("345.70")).await
}

/// A dollar invoice paid on a day whose rate is not the invoice's posts the
/// gap once: more lira is a gain on 646, less is a loss on 656, against the
/// cash account. The receivable still clears at the invoice's rate. A second
/// run adds nothing.
#[tokio::test]
async fn a_foreign_payment_posts_the_exchange_difference_once() -> Result<()> {
    let world = ready().await?;
    for (day, rate) in [("2026-09-30", "32"), ("2026-09-29", "28")] {
        xlarge_module_currency::actions::set_rate(
            &world.handle,
            serde_json::from_value(json!({ "currency": "USD", "day": day, "rate": rate }))
                .expect("a rate"),
            "TRY",
            "2026-09-30",
            world.ctx.actor(),
        )
        .await?;
    }
    let dearer = an_invoice(
        &world,
        &world.abroad,
        Some("USD"),
        ("1", "10", "KDV0"),
        Some("30"),
    )
    .await?;
    let cheaper = an_invoice(
        &world,
        &world.abroad,
        Some("USD"),
        ("1", "10", "KDV0"),
        Some("30"),
    )
    .await?;
    let gained = collections::record_payment(
        &world.ctx,
        NewPayment {
            id: dearer.row.id,
            paid_on: "2026-09-30".into(),
            amount: d("10"),
            method: "transfer".into(),
            reference: Some("FX-GAIN".into()),
        },
    )
    .await?;
    let lost = collections::record_payment(
        &world.ctx,
        NewPayment {
            id: cheaper.row.id,
            paid_on: "2026-09-29".into(),
            amount: d("10"),
            method: "transfer".into(),
            reference: Some("FX-LOSS".into()),
        },
    )
    .await?;

    let ran = posting::run(&world.ctx).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(ran.posted, 6, "{ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("payment:{}", gained.id)).await?,
        vec![
            ("102".into(), d("300"), d("0"), None),
            ("120".into(), d("0"), d("300"), Some(world.abroad.clone())),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("fx:{}", gained.id)).await?,
        vec![
            ("102".into(), d("20"), d("0"), None),
            ("646".into(), d("0"), d("20"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("fx:{}", lost.id)).await?,
        vec![
            ("656".into(), d("20"), d("0"), None),
            ("102".into(), d("0"), d("20"), None),
        ]
    );

    let again = posting::run(&world.ctx).await?;
    assert_eq!((again.posted, again.reversed), (0, 0), "{again:?}");
    assert_eq!(
        posted(&world.handle, &format!("fx:{}", gained.id))
            .await?
            .len(),
        2
    );
    assert_eq!(
        posted(&world.handle, &format!("fx:{}", lost.id))
            .await?
            .len(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn what_is_undone_is_reversed_and_a_closed_month_waits() -> Result<()> {
    let world = ready().await?;
    let home = an_invoice(&world, &world.customer, None, ("1", "100", "KDV20"), None).await?;
    let paid = collections::record_payment(
        &world.ctx,
        NewPayment {
            id: home.row.id.clone(),
            paid_on: "2026-09-30".into(),
            amount: d("50"),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    assert_eq!(posting::run(&world.ctx).await?.posted, 2);

    // The payment voided, then the invoice cancelled: both reversed.
    let paid = collections::payment(&world.handle, &paid.id).await?;
    collections::void_payment(
        &world.ctx,
        Voiding {
            id: paid.id.clone(),
            version: paid.version,
            void_reason: Some("bounced".into()),
        },
    )
    .await?;
    let home = invoices::get(&world.handle, &home.row.id).await?;
    invoices::cancel(
        &world.ctx,
        At {
            id: home.row.id.clone(),
            version: home.row.version,
        },
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 2), "{ran:?}");
    assert!(
        posted(&world.handle, &format!("invoice:{}", home.row.id))
            .await?
            .is_empty()
    );

    // An invoice whose month is closed waits, and is posted once it opens.
    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    let late = an_invoice(&world, &world.customer, None, ("1", "70", "KDV20"), None).await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.waiting), (0, 1), "{ran:?}");
    ledger::reopen(
        &world.ctx,
        Reopening {
            id: "2026-09".into(),
            reopen_reason: "A missed invoice".into(),
        },
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!(ran.posted, 1, "{ran:?}");
    assert!(
        !posted(&world.handle, &format!("invoice:{}", late.row.id))
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn an_account_the_chart_has_not_refuses_the_posting_by_name() -> Result<()> {
    let world = ready().await?;
    let home = an_invoice(&world, &world.customer, None, ("1", "100", "KDV20"), None).await?;
    // 104 is a gap the uniform chart leaves empty, so the profile names an
    // account the workspace does not have.
    world
        .handle
        .conn()
        .query("UPDATE posting_profile:`sale.home` SET lines[2].account = '104', version += 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!(ran.posted, 0);
    assert_eq!(ran.refused.len(), 1, "{ran:?}");
    assert_eq!(ran.refused[0].code, "accounting.profile_account_missing");
    assert_eq!(ran.refused[0].account, "104");
    assert_eq!(
        ran.refused[0].reference,
        home.row.number.clone().unwrap_or_default()
    );
    Ok(())
}

/// Our IADE to a supplier: its VAT is calculated, ours to pay (Yerly Tech, 391).
#[tokio::test]
async fn a_return_to_a_supplier_posts_its_vat_as_calculated() -> Result<()> {
    let world = ready().await?;
    let (id, written) = published::return_to_supplier(
        &world.ctx,
        published::ReturnToSupplier {
            partner: world.supplier.clone(),
            currency: "TRY".into(),
            refers_to_number: "ABC2026000000123".into(),
            refers_to_date: "2026-09-01".into(),
            note: None,
            lines: vec![published::ReturnLine {
                sku: "BUFFER".into(),
                description: "pH 7 buffer".into(),
                qty: d("2"),
                unit: None,
                unit_price: d("50"),
                vat_code: "KDV20A".into(),
                vat_rate: d("20"),
            }],
        },
    )
    .await?;
    world
        .handle
        .guarded(written.statement)
        .bind(written.bind, written.values)
        .bind("return_code", "TIA-2026-0001")
        .bind("xl_open", true)
        .bind("xl_companies", Vec::<String>::new())
        .run()
        .await?;
    let draft = invoices::get(&world.handle, &id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    posting::run(&world.ctx).await?;
    assert_eq!(
        posted(&world.handle, &format!("invoice:{id}")).await?,
        vec![
            ("320".into(), d("120"), d("0"), Some(world.supplier.clone())),
            ("153".into(), d("0"), d("100"), None),
            ("391".into(), d("0"), d("20"), None),
        ]
    );
    let owed = xlarge_module_accounting::statements::receivables(&world.ctx).await?;
    assert_eq!(
        (owed.total, owed.partners),
        (d("0"), 0),
        "a supplier return settles payables and adds nothing to customer receivables"
    );
    Ok(())
}

/// Statements are worked out from the journal when they are read, never
/// stored: the trial balance balances, the income statement's net is the
/// balance sheet's result, the assets equal the sources, and a partner's
/// statement closes at their balance.
// invariant 418
// invariant 428
// invariant 429
// invariant 432
// invariant 433
// invariant 434
// invariant 435
// invariant 436
// invariant 437
// invariant 439
// invariant 440
// invariant 450
#[tokio::test]
async fn statements_are_worked_out_from_the_journal() -> Result<()> {
    use xlarge_module_accounting::statements::{self, At, OfPartner, Range};
    let world = ready().await?;
    // An empty ledger's balance sheet is nought on both sides.
    let empty = statements::balance_sheet(&world.ctx, At::default()).await?;
    assert_eq!((empty.assets, empty.sources), (d("0"), d("0")));

    let home = an_invoice(&world, &world.customer, None, ("2", "500", "KDV20"), None).await?;
    collections::record_payment(
        &world.ctx,
        NewPayment {
            id: home.row.id.clone(),
            paid_on: "2026-09-30".into(),
            amount: d("1200"),
            method: "transfer".into(),
            reference: None,
        },
    )
    .await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: home.row.id.clone(),
            document_kind: "return_invoice".into(),
            document_number: Some("DEN2026000000001".into()),
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 1,
            qty: d("1"),
        },
    )
    .await?;
    an_invoice(&world, &world.abroad, None, ("1", "300", "KDV0"), None).await?;
    posting::run(&world.ctx).await?;

    let range = || Range {
        from: Some("2026-01-01".into()),
        to: Some("2026-09-30".into()),
        ..Range::default()
    };
    let trial = statements::trial_balance(&world.ctx, range()).await?;
    assert_eq!(trial.debit, trial.credit, "the trial balance balances");
    let of = |code: &str| {
        trial
            .rows
            .iter()
            .find(|row| row.code == code && row.kind != "total")
            .map(|row| (row.debit, row.credit, row.balance))
    };
    assert_eq!(of("120"), Some((d("1500"), d("1800"), d("-300"))));
    assert_eq!(of("102"), Some((d("1200"), d("0"), d("1200"))));
    assert_eq!(of("610"), Some((d("500"), d("0"), d("500"))));

    let income = statements::income_statement(&world.ctx, range()).await?;
    // 600 and 601 less the return on 610.
    assert_eq!(
        (income.income, income.expense, income.net),
        (d("800"), d("0"), d("800"))
    );
    let sheet = statements::balance_sheet(
        &world.ctx,
        At {
            at: Some("2026-09-30".into()),
            ..At::default()
        },
    )
    .await?;
    assert_eq!(
        sheet.result, income.net,
        "the year's result is the income statement's net"
    );
    assert_eq!(
        sheet.assets, sheet.sources,
        "assets equal liabilities, equity and the result"
    );
    // 102 1200, 120 -300, 191 100.
    assert_eq!(sheet.assets, d("1000"));

    let customer = || Some(world.customer.clone());
    let statement = statements::partner_statement(
        &world.ctx,
        OfPartner {
            id: customer(),
            from: Some("2026-09-01".into()),
            to: Some("2026-09-30".into()),
            ..OfPartner::default()
        },
    )
    .await?;
    assert_eq!(statement.opening, d("0"));
    let balances: Vec<Decimal> = statement
        .rows
        .iter()
        .filter(|row| row.kind == "movement")
        .map(|row| row.balance)
        .collect();
    assert_eq!(
        balances,
        vec![d("1200"), d("0"), d("-600")],
        "a running balance"
    );
    let balance = statements::partner_balance(&world.ctx, &world.customer).await?;
    assert_eq!(
        statement.closing, balance.balance,
        "the statement closes at the balance"
    );
    // Opened after it all: what came before is its opening.
    let later = statements::partner_statement(
        &world.ctx,
        OfPartner {
            id: customer(),
            from: Some("2026-10-01".into()),
            to: Some("2026-12-31".into()),
            ..OfPartner::default()
        },
    )
    .await?;
    let moved = later
        .rows
        .iter()
        .filter(|row| row.kind == "movement")
        .count();
    assert_eq!(
        (later.opening, moved, later.closing),
        (d("-600"), 0, d("-600"))
    );

    // What customers owe: the abroad customer's 300; the one in credit owes
    // nothing.
    let owed = statements::receivables(&world.ctx).await?;
    assert_eq!((owed.total, owed.partners), (d("300"), 1));
    Ok(())
}

/// Documents and the journal compared: not posted yet is a note, a month
/// closed under one is an error, errors first; the owner and the accountant
/// are told once a day.
// invariant 412
// invariant 430
// invariant 445
#[tokio::test]
async fn the_check_finds_what_the_journal_lacks_errors_first() -> Result<()> {
    use xlarge_module_accounting::check;
    let world = ready().await?;
    let early = an_invoice(&world, &world.customer, None, ("1", "100", "KDV20"), None).await?;
    let found = check::findings(&world.ctx).await?;
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].severity.as_str(), found[0].kind.as_str()),
        ("info", "not_posted")
    );
    posting::run(&world.ctx).await?;
    assert!(
        check::findings(&world.ctx).await?.is_empty(),
        "posted, nothing to find"
    );

    // Cancelled after posting, then its month closed: the reversal waits.
    let early = invoices::get(&world.handle, &early.row.id).await?;
    invoices::cancel(
        &world.ctx,
        At {
            id: early.row.id.clone(),
            version: early.row.version,
        },
    )
    .await?;
    an_invoice(&world, &world.customer, None, ("1", "40", "KDV20"), None).await?;
    let found = check::findings(&world.ctx).await?;
    assert_eq!(found.len(), 2, "{found:?}");
    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    let found = check::findings(&world.ctx).await?;
    assert!(
        found
            .iter()
            .all(|f| f.kind == "closed_month" && f.severity == "error"),
        "{found:?}"
    );

    let checked = check::check(&world.ctx).await?;
    assert_eq!(checked.errors, 2);
    check::check(&world.ctx).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE role FROM notification WHERE code = 'accounting.alert.findings'")
        .await
        .map_err(AppError::from)?;
    let mut told: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    told.sort();
    assert_eq!(
        told,
        vec![Some("accountant".to_string()), Some("owner".to_string())],
        "the owner and the accountant, once a day"
    );
    Ok(())
}

// spec 079
#[tokio::test]
async fn a_posting_run_collects_a_receipt_still_waiting_in_the_outbox() -> Result<()> {
    let world = ready().await?;
    xlarge_platform::event::publish(
        &world.handle,
        xlarge_platform::books::DUE,
        json!({
            "document": "receipt:R1",
            "kind": "receipt.stock",
            "day": "2026-09-30",
            "reference": "SAS-2026-0001",
            "partner": world.supplier,
            "amount": "40"
        }),
    )
    .await?;
    xlarge_platform::event::publish(&world.handle, "stock.received", json!({ "receipt": "R1" }))
        .await?;

    let ran = posting::run(&world.ctx).await?;
    assert_eq!(ran.posted, 1, "{ran:?}");
    assert_eq!(posted(&world.handle, "receipt:R1").await?.len(), 2);
    assert_eq!(
        xlarge_platform::event::pending(&world.handle).await?.len(),
        2,
        "the ordinary drain still owns delivery, including unrelated events"
    );
    Ok(())
}

#[tokio::test]
async fn what_goods_cost_and_were_worth_is_posted_once_by_its_profile() -> Result<()> {
    use xlarge_module_accounting::{check, events, intake};
    let world = ready().await?;
    assert_eq!(
        events::definitions()[0].event,
        xlarge_platform::books::DUE,
        "the ledger hears the platform's event, so it depends on no module that moves goods"
    );
    let due = |document: &str, kind: &str, day: &str, partner: Option<&str>, amount: &str| {
        json!({
            "document": document, "kind": kind, "day": day,
            "reference": "IRS-2026-0001", "partner": partner, "amount": amount,
        })
    };
    for payload in [
        due("delivery:D1", "delivery.cost", "2026-09-29", None, "72.004"),
        due("stock_move:M1", "return.cost", "2026-09-29", None, "24"),
        due(
            "receipt:R1",
            "receipt.stock",
            "2026-09-28",
            Some(&world.supplier),
            "1000",
        ),
    ] {
        intake::keep(&world.ctx, &payload).await?;
        // An event may be delivered twice; a document is kept once.
        intake::keep(&world.ctx, &payload).await?;
    }

    let ran = posting::run(&world.ctx).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (3, 0, 0),
        "{ran:?}"
    );
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted(&world.handle, "delivery:D1").await?,
        vec![
            ("621".into(), d("72.00"), d("0"), None),
            ("153".into(), d("0"), d("72.00"), None),
        ],
        "rounded to the lira's places where the entry is written"
    );
    assert_eq!(
        posted(&world.handle, "stock_move:M1").await?,
        vec![
            ("153".into(), d("24"), d("0"), None),
            ("621".into(), d("0"), d("24"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, "receipt:R1").await?,
        vec![
            ("153".into(), d("1000"), d("0"), None),
            (
                "320".into(),
                d("0"),
                d("1000"),
                Some(world.supplier.clone())
            ),
        ]
    );
    for document in ["delivery:D1", "stock_move:M1", "receipt:R1"] {
        assert_base_pair(&world.handle, document).await?;
    }
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 0), "{ran:?}");

    // A delivery in a closed month waits, and the check says so.
    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    intake::keep(
        &world.ctx,
        &due("delivery:D2", "delivery.cost", "2026-09-30", None, "5"),
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.waiting), (0, 1), "{ran:?}");
    let found = check::findings(&world.ctx).await?;
    assert!(
        found
            .iter()
            .any(|finding| finding.document == "delivery:D2" && finding.kind == "closed_month"),
        "{found:?}"
    );

    // What was kept is kept as it came.
    let Err(err) = world.handle.guarded("DELETE posting_intake;").run().await else {
        panic!("a kept entry was deleted");
    };
    assert_eq!(err.code, "accounting.intake_is_kept");
    Ok(())
}

/// A stocktake surplus, a shortage and scrap post once, at the cost the move
/// named, and a closed month waits (spec 143).
#[tokio::test]
async fn a_stocktake_and_scrap_post_once_by_their_profiles() -> Result<()> {
    use xlarge_module_accounting::intake;
    let world = ready().await?;
    let due = |document: &str, kind: &str, amount: &str| {
        json!({
            "document": document, "kind": kind, "day": "2026-09-29",
            "reference": "SAY-2026-0001", "partner": null, "amount": amount,
            "lines": [{ "product": "p-salt", "sku": "SALT", "name": "Salt",
                        "qty": "2", "cost": amount }],
        })
    };
    for payload in [
        due("stock_move:SURPLUS", "stocktake.surplus", "10"),
        due("stock_move:SHORT", "stocktake.shortage", "8"),
        due("stock_move:SCRAP", "stock.scrap", "4"),
    ] {
        intake::keep(&world.ctx, &payload).await?;
        intake::keep(&world.ctx, &payload).await?;
    }
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.waiting), (3, 0), "{ran:?}");
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted(&world.handle, "stock_move:SURPLUS").await?,
        vec![
            ("153".into(), d("10"), d("0"), None),
            ("397".into(), d("0"), d("10"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, "stock_move:SHORT").await?,
        vec![
            ("197".into(), d("8"), d("0"), None),
            ("153".into(), d("0"), d("8"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, "stock_move:SCRAP").await?,
        vec![
            ("689".into(), d("4"), d("0"), None),
            ("153".into(), d("0"), d("4"), None),
        ]
    );
    let ran = posting::run(&world.ctx).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 0, 0),
        "{ran:?}"
    );

    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    intake::keep(
        &world.ctx,
        &due("stock_move:LATER", "stocktake.surplus", "1"),
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.waiting), (0, 1), "{ran:?}");
    Ok(())
}

// spec 079
#[tokio::test]
async fn what_the_business_earned_meets_the_ledger_by_product_and_by_customer() -> Result<()> {
    use xlarge_module_accounting::kpi::{self, KpiMonth, NewKpi};
    use xlarge_module_accounting::{intake, profit};
    use xlarge_platform::clock::Period;
    let world = ready().await?;
    // Two of the buffer at 500, and an analysis abroad at 300.
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: Some("BUFFER".into()),
            description: None,
            qty: d("2"),
            unit: None,
            unit_price: d("500"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    an_invoice(&world, &world.abroad, None, ("1", "300", "KDV0"), None).await?;
    // The buffer delivered from two shelves, and one back by hand.
    let line = |cost: &str| {
        json!({ "product": "p-buffer", "sku": "BUFFER", "name": "pH 7 buffer",
                "qty": "1", "cost": cost })
    };
    intake::keep(
        &world.ctx,
        &json!({ "document": "delivery:D1", "kind": "delivery.cost", "day": "2026-09-30",
                 "reference": "IRS-2026-0001", "partner": world.customer,
                 "amount": "400.001", "lines": [line("333.335"), line("66.666")] }),
    )
    .await?;
    intake::keep(
        &world.ctx,
        &json!({ "document": "stock_move:M1", "kind": "return.cost", "day": "2026-09-30",
                 "reference": "IRS-2026-0001", "partner": null,
                 "amount": "66.666", "lines": [line("66.666")] }),
    )
    .await?;
    posting::run(&world.ctx).await?;
    assert_eq!(
        posted(&world.handle, "delivery:D1").await?[0].1,
        d("400.01"),
        "each line rounded, then added up"
    );

    let period = Period::asked("this_month", None, None, world.ctx.today().date)?;
    let earned = profit::profitability(&world.ctx, period.clone()).await?;
    assert_eq!(
        (earned.revenue, earned.cost, earned.margin),
        (d("1300"), d("333.34"), d("966.66"))
    );
    assert_eq!(earned.share, Some(d("74.4")));
    for rows in [&earned.by_product, &earned.by_customer] {
        let revenue: Decimal = rows.iter().map(|row| row.revenue).sum();
        let cost: Decimal = rows.iter().map(|row| row.cost).sum();
        assert_eq!(
            (revenue, cost),
            (earned.revenue, earned.cost),
            "the rows meet the ledger: {rows:?}"
        );
    }
    let buffer = earned
        .by_product
        .iter()
        .find(|row| row.key == "BUFFER")
        .expect("the buffer");
    assert_eq!(
        (buffer.revenue, buffer.cost, buffer.name.as_str()),
        (d("1000"), d("333.34"), "pH 7 buffer")
    );
    let customer = earned
        .by_customer
        .iter()
        .find(|row| row.key == world.customer)
        .expect("the customer");
    assert_eq!(
        (customer.revenue, customer.cost, customer.name.as_str()),
        (d("1000"), d("400.01"), "Deniz Su")
    );

    // A figure of the workspace's own, against its target.
    let figure = kpi::add(
        &world.ctx,
        NewKpi {
            name: "Results on time".into(),
            unit: "%".into(),
            direction: "up".into(),
        },
    )
    .await?;
    let err = kpi::add(
        &world.ctx,
        NewKpi {
            name: " results on TIME".into(),
            unit: "%".into(),
            direction: "up".into(),
        },
    )
    .await
    .expect_err("one name once");
    assert_eq!(err.code, "accounting.kpi_exists");
    let set = |target: Option<Option<&str>>, value: Option<Option<&str>>| KpiMonth {
        kpi: figure.id.clone(),
        month: None,
        target: target.map(|target| target.map(d)),
        value: value.map(|value| value.map(d)),
    };
    let met = kpi::set(&world.ctx, set(Some(Some("95")), Some(Some("97")))).await?;
    assert_eq!((met.month.as_str(), met.reached), ("2026-09", Some(true)));
    let missed = kpi::set(&world.ctx, set(None, Some(Some("90")))).await?;
    assert_eq!(
        (missed.target, missed.value, missed.reached),
        (Some(d("95")), Some(d("90")), Some(false)),
        "a target not sent stays as it was"
    );

    // The overview: revenue, margin, what customers owe, the figure.
    let overview = profit::overview(&world.ctx, &period).await?;
    assert_eq!(overview["revenue"].as_str(), Some("1300"));
    assert_eq!(overview["owed"].as_str(), Some("1500"));
    assert_eq!(overview["kpis"][0]["reached"], json!(false));
    Ok(())
}

/// A workspace that already posted the whole gross keeps the account the
/// owner named, and gains an empty withheld line (spec 163).
#[tokio::test]
async fn an_existing_profile_keeps_the_account_the_owner_named() -> Result<()> {
    let world = ready().await?;
    let lines = json!([
        { "side": "debit", "amount": "gross", "account": "120.01", "partner": true },
        { "side": "credit", "amount": "net", "account": "600", "partner": false },
        { "side": "credit", "amount": "vat", "account": "391", "partner": false },
    ]);
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('posting_profile', 'sale.home') SET lines = $lines, version += 1",
        )
        .bind(("lines", lines))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    posting::seed(&world.handle).await?;
    let profile = posting::profile(&world.handle, "sale.home").await?;
    let partner = profile
        .lines
        .iter()
        .find(|line| line.partner)
        .expect("the partner line");
    assert_eq!(
        (
            partner.amount.as_str(),
            partner.account.as_str(),
            partner.side.as_str()
        ),
        ("owed", "120.01", "debit")
    );
    let withheld = profile
        .lines
        .iter()
        .find(|line| line.amount == "withheld")
        .expect("the withheld line");
    assert_eq!(
        (
            withheld.account.as_str(),
            withheld.side.as_str(),
            withheld.partner
        ),
        ("", "debit", false)
    );
    Ok(())
}

/// A workspace whose supplier returns credited 153 with the IADE's whole net
/// gains the rate's gain and loss lines, once, and keeps the stock account
/// the owner named.
#[tokio::test]
async fn an_existing_supplier_return_profile_gains_the_rates_lines_once() -> Result<()> {
    let world = ready().await?;
    let lines = json!([
        { "side": "debit", "amount": "gross", "account": "320.01", "partner": true },
        { "side": "credit", "amount": "net", "account": "153.01", "partner": false },
        { "side": "credit", "amount": "vat", "account": "391", "partner": false },
    ]);
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('posting_profile', 'return.supplier') SET lines = $lines, version += 1",
        )
        .bind(("lines", lines))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    posting::seed(&world.handle).await?;
    let profile = posting::profile(&world.handle, "return.supplier").await?;
    let lines: Vec<(&str, &str, &str)> = profile
        .lines
        .iter()
        .map(|line| {
            (
                line.side.as_str(),
                line.amount.as_str(),
                line.account.as_str(),
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            ("debit", "owed", "320.01"),
            ("credit", "other", "153.01"),
            ("credit", "vat", "391"),
            ("debit", "withheld", ""),
            ("credit", "gain", "646"),
            ("debit", "loss", "656"),
        ]
    );
    posting::seed(&world.handle).await?;
    let again = posting::profile(&world.handle, "return.supplier").await?;
    assert_eq!(again.version, profile.version);
    Ok(())
}

/// Withholding posts only after the profile names an account. The withheld
/// line ships with none. A closed month is the finding while the month stays
/// closed (spec 163). `136.01` is a sub-account the workspace opens; `136`
/// itself is the uniform chart's other receivables.
#[tokio::test]
async fn a_withheld_invoice_posts_only_when_an_account_is_named() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "CREATE invoice_withholding SET code = 'NOT-A-GIB-CODE', name = 'half for a test', fraction = 0.5dec",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: Some("NOT-A-GIB-CODE".into()),
        },
    )
    .await?;
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let issued = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    let document = format!("invoice:{}", issued.row.id);
    let ran = posting::run(&world.ctx).await?;
    assert_eq!(ran.posted, 0, "{ran:?}");
    assert_eq!(ran.refused.len(), 1, "{ran:?}");
    assert_eq!(
        ran.refused[0].code,
        "accounting.withholding_account_missing"
    );
    assert_eq!(ran.refused[0].account, "");
    assert!(posted(&world.handle, &document).await?.is_empty());
    let finding = check::findings(&world.ctx)
        .await?
        .into_iter()
        .find(|found| found.document == document)
        .expect("a finding");
    assert_eq!(
        (finding.severity.as_str(), finding.kind.as_str()),
        ("error", "withholding_account")
    );

    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    let finding = check::findings(&world.ctx)
        .await?
        .into_iter()
        .find(|found| found.document == document)
        .expect("a finding");
    assert_eq!(finding.kind, "closed_month");
    ledger::reopen(
        &world.ctx,
        Reopening {
            id: "2026-09".into(),
            reopen_reason: "Name the withheld account".into(),
        },
    )
    .await?;

    ledger::add_account(
        &world.ctx,
        NewAccount {
            code: "136.01".into(),
            name: "Withheld for a test".into(),
            kind: "asset".into(),
        },
    )
    .await?;
    let profile = posting::profile(&world.handle, "sale.home").await?;
    let position = profile
        .lines
        .iter()
        .find(|line| line.amount == "withheld")
        .expect("the withheld line")
        .position;
    posting::update_profile(
        &world.ctx,
        ProfileChange {
            id: "sale.home".into(),
            version: Some(profile.version),
            position,
            account: "136.01".into(),
        },
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!(ran.posted, 1, "{ran:?}");
    let lines = posted(&world.handle, &document).await?;
    assert_eq!(
        lines,
        vec![
            ("120".into(), d("110"), d("0"), Some(world.customer.clone())),
            ("136.01".into(), d("10"), d("0"), None),
            ("600".into(), d("0"), d("100"), None),
            ("391".into(), d("0"), d("20"), None),
        ]
    );
    let debit: Decimal = lines.iter().map(|line| line.1).sum();
    let credit: Decimal = lines.iter().map(|line| line.2).sum();
    assert_eq!((debit, credit), (d("120"), d("120")));
    Ok(())
}

/// A price credit note reverses the revenue and the output VAT of its amount,
/// and the trial balance still balances (spec 178). Not 610: nothing came back.
#[tokio::test]
async fn a_price_credit_note_reverses_revenue_and_output_vat() -> Result<()> {
    let world = ready().await?;
    let home = an_invoice(&world, &world.customer, None, ("1", "100", "KDV20"), None).await?;
    let note = notes::credit_note(
        &world.ctx,
        notes::NewNote {
            invoice: home.row.id.clone(),
            lines: vec![notes::NewNoteLine {
                position: 1,
                net: d("50"),
            }],
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", home.row.id)).await?,
        vec![
            ("120".into(), d("120"), d("0"), Some(world.customer.clone())),
            ("600".into(), d("0"), d("100"), None),
            ("391".into(), d("0"), d("20"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("note:{}", note.id)).await?,
        vec![
            ("600".into(), d("50"), d("0"), None),
            ("391".into(), d("10"), d("0"), None),
            ("120".into(), d("0"), d("60"), Some(world.customer.clone())),
        ]
    );
    let (debit, credit) = totals(&world.handle).await?;
    assert_eq!(debit, credit, "the trial balance balances");
    Ok(())
}

/// A price debit note adds revenue and output VAT, and the trial balance
/// still balances (spec 178).
#[tokio::test]
async fn a_price_debit_note_adds_revenue_and_output_vat() -> Result<()> {
    let world = ready().await?;
    let home = an_invoice(&world, &world.customer, None, ("1", "100", "KDV20"), None).await?;
    let note = notes::debit_note(
        &world.ctx,
        notes::NewNote {
            invoice: home.row.id.clone(),
            lines: vec![notes::NewNoteLine {
                position: 1,
                net: d("40"),
            }],
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", home.row.id)).await?,
        vec![
            ("120".into(), d("120"), d("0"), Some(world.customer.clone())),
            ("600".into(), d("0"), d("100"), None),
            ("391".into(), d("0"), d("20"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("note:{}", note.id)).await?,
        vec![
            ("120".into(), d("48"), d("0"), Some(world.customer.clone())),
            ("600".into(), d("0"), d("40"), None),
            ("391".into(), d("0"), d("8"), None),
        ]
    );
    let (debit, credit) = totals(&world.handle).await?;
    assert_eq!(debit, credit, "the trial balance balances");
    Ok(())
}

/// Cash rounding stays off the sale's revenue lines. The difference is its
/// own entry, to the account the setting named (spec 178). 10.02 rounds down
/// to 10.00; 10.03 rounds up to 10.05.
#[tokio::test]
async fn cash_rounding_posts_the_difference_apart_from_the_sale() -> Result<()> {
    let world = ready().await?;
    rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.05".into(),
            account: Some("689".into()),
        },
    )
    .await?;
    let down = an_invoice(&world, &world.customer, None, ("1", "10.02", "KDV0"), None).await?;
    let up = an_invoice(&world, &world.customer, None, ("1", "10.03", "KDV0"), None).await?;
    assert_eq!((down.gross, up.gross), (d("10.00"), d("10.05")));
    let ran = posting::run(&world.ctx).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", down.row.id)).await?,
        vec![
            (
                "120".into(),
                d("10.02"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("600".into(), d("0"), d("10.02"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("rounding:{}", down.row.id)).await?,
        vec![
            ("689".into(), d("0.02"), d("0"), None),
            (
                "120".into(),
                d("0"),
                d("0.02"),
                Some(world.customer.clone())
            ),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", up.row.id)).await?,
        vec![
            (
                "120".into(),
                d("10.03"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("600".into(), d("0"), d("10.03"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("rounding:{}", up.row.id)).await?,
        vec![
            (
                "120".into(),
                d("0.02"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("689".into(), d("0"), d("0.02"), None),
        ]
    );
    let (debit, credit) = totals(&world.handle).await?;
    assert_eq!(debit, credit, "the trial balance balances");
    Ok(())
}

/// A partner's fiscal position maps the selling rate and the revenue account.
/// The profile stays the home one; only the code changes (spec 178).
#[tokio::test]
async fn a_partners_fiscal_position_maps_the_tax_and_the_account() -> Result<()> {
    use xlarge_module_invoice::fiscal::{
        self as positions, AccountMapInput, PositionInput, TaxMapInput,
    };
    let world = ready().await?;
    ledger::add_account(
        &world.ctx,
        NewAccount {
            code: "600.01".into(),
            name: "Home sales, reduced".into(),
            kind: "income".into(),
        },
    )
    .await?;
    let reduced = positions::save(
        &world.handle,
        PositionInput {
            id: None,
            version: None,
            name: "Reduced".into(),
            country: None,
            abroad: Some(false),
            exemption_code: None,
            archived: None,
        },
    )
    .await?;
    positions::map_tax(
        &world.handle,
        TaxMapInput {
            position: reduced.id.clone(),
            from_code: "KDV20".into(),
            to_code: "KDV10".into(),
            exemption_code: Some(None),
        },
    )
    .await?;
    positions::map_account(
        &world.handle,
        AccountMapInput {
            position: reduced.id.clone(),
            from_account: "600".into(),
            to_account: "600.01".into(),
        },
    )
    .await?;
    let found = fiscal::partner_fiscal(&world.handle, &world.customer).await?;
    fiscal::set_partner_fiscal(
        &world.ctx,
        PartnerFiscalChange {
            id: world.customer.clone(),
            version: found.version,
            e_invoice: None,
            e_despatch: None,
            e_profile: None,
            tax_office: None,
            country: None,
            fiscal_position: Some(Some(reduced.id)),
        },
    )
    .await?;
    let home = an_invoice(&world, &world.customer, None, ("2", "500", "KDV20"), None).await?;
    assert_eq!(home.lines[0].row.vat_code, "KDV10");
    assert_eq!(home.lines[0].row.vat_rate, d("10"));
    let ran = posting::run(&world.ctx).await?;
    assert_eq!(ran.posted, 1, "{ran:?}");
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", home.row.id)).await?,
        vec![
            (
                "120".into(),
                d("1100"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("600.01".into(), d("0"), d("1000"), None),
            ("391".into(), d("0"), d("100"), None),
        ]
    );
    Ok(())
}

/// Spec 178, C18: a dropship purchase posts to the cost of goods and the
/// supplier. Account 153 is not in the entry.
#[tokio::test]
async fn a_dropship_invoice_posts_to_the_cost_of_goods() -> Result<()> {
    use xlarge_module_accounting::intake;
    let world = ready().await?;
    intake::keep(
        &world.ctx,
        &json!({
            "document": "supplier_invoice:DS:cost",
            "kind": "dropship.cost",
            "day": "2026-09-29",
            "reference": "DS-1",
            "partner": world.supplier,
            "amount": "100",
        }),
    )
    .await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!(ran.posted, 1, "{ran:?}");
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    let lines = posted(&world.handle, "supplier_invoice:DS:cost").await?;
    assert_eq!(
        lines,
        vec![
            ("621".into(), d("100"), d("0"), None),
            ("320".into(), d("0"), d("100"), Some(world.supplier.clone())),
        ]
    );
    assert!(lines.iter().all(|line| line.0 != "153"));
    Ok(())
}

/// A provider fee posts only from lines whose amount word is `fee`, and only
/// when those lines name accounts and balance (spec 185). No account is chosen
/// in code.
#[tokio::test]
async fn a_fee_posts_only_when_the_profile_names_balancing_accounts() -> Result<()> {
    let world = ready().await?;
    let day = "2026-09-30";
    let none = xlarge_module_accounting::published::post_fee(
        &world.ctx,
        "sale.home",
        day,
        "payment fee",
        d("1.25"),
    )
    .await?;
    assert!(none.is_none(), "sale.home names no fee line");
    let missing = xlarge_module_accounting::published::post_fee(
        &world.ctx,
        "payment.fee",
        day,
        "payment fee",
        d("1.25"),
    )
    .await?;
    assert!(
        missing.is_none(),
        "a profile that is not there posts nothing"
    );

    world
        .handle
        .conn()
        .query(
            "CREATE type::record('posting_profile', 'payment.fee.one') SET lines = [
                 { side: 'debit', amount: 'fee', account: '100', partner: false }
             ];
             CREATE type::record('posting_profile', 'payment.fee.empty') SET lines = [
                 { side: 'debit', amount: 'fee', account: '', partner: false },
                 { side: 'credit', amount: 'fee', account: '100', partner: false }
             ];
             CREATE type::record('posting_profile', 'payment.fee') SET lines = [
                 { side: 'debit', amount: 'fee', account: '100', partner: false },
                 { side: 'credit', amount: 'fee', account: '102', partner: false }
             ];",
        )
        .await?
        .check()?;
    let one_side = xlarge_module_accounting::published::post_fee(
        &world.ctx,
        "payment.fee.one",
        day,
        "payment fee",
        d("1.25"),
    )
    .await?;
    assert!(one_side.is_none());
    let empty = xlarge_module_accounting::published::post_fee(
        &world.ctx,
        "payment.fee.empty",
        day,
        "payment fee",
        d("1.25"),
    )
    .await?;
    assert!(empty.is_none());

    let posted = xlarge_module_accounting::published::post_fee(
        &world.ctx,
        "payment.fee",
        day,
        "payment fee",
        d("1.25"),
    )
    .await?
    .expect("the fee lines balance");
    let entry = ledger::entry(&world.handle, &posted).await?;
    assert_eq!(entry.description, "payment fee");
    assert_eq!(entry.debit, d("1.25"));
    assert_eq!(entry.credit, d("1.25"));
    assert_eq!(entry.lines.len(), 2);
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE ledger = 'TFRS_IFRS' AND base = type::record('journal_entry', $entry)",
        )
        .bind(("entry", posted))
        .await
        .map_err(AppError::from)?;
    let mirrors: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(mirrors.len(), 1);
    Ok(())
}

fn goods(document: &str, sku: &str, cost: &str, company: Option<&str>) -> serde_json::Value {
    let mut payload = json!({
        "document": document, "kind": "delivery.cost", "day": "2026-09-30",
        "reference": document, "amount": cost,
        "lines": [{ "product": sku, "sku": sku, "name": sku, "qty": "1", "cost": cost }],
    });
    if let Some(company) = company {
        payload["company"] = json!(company);
    }
    payload
}

/// Profitability's product costs stay inside the companies the request may
/// see. A delivery with no company reads as `company:the`. The night run
/// still posts every company's goods.
#[tokio::test]
async fn profitability_keeps_to_the_request_s_companies() -> Result<()> {
    use xlarge_module_accounting::{intake, profit};
    use xlarge_platform::clock::Period;
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'subsidiary') SET name = 'Subsidiary'")
        .await?
        .check()?;
    let owner = identity::get_user(&world.handle, "owner@example.com").await?;
    identity::add_company_member(&world.handle, "the", &owner.id).await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let here = Ctx::open(world.ctx.db(), &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(here.companies(), vec!["the".to_string()]);

    intake::keep(&here, &goods("delivery:A", "SKU-A", "10", Some("the"))).await?;
    intake::keep(
        &here,
        &goods("delivery:B", "SKU-B", "40", Some("subsidiary")),
    )
    .await?;
    intake::keep(&here, &goods("delivery:C", "SKU-C", "5", None)).await?;

    let period = Period::asked("this_month", None, None, here.today().date)?;
    let earned = profit::profitability(&here, period).await?;
    let cost: Decimal = earned.by_product.iter().map(|row| row.cost).sum();
    assert_eq!(cost.normalize(), Decimal::from(15));
    assert!(earned.by_product.iter().all(|row| row.key != "SKU-B"));

    let machine = Ctx::system(world.ctx.db(), &Store::in_memory(), "acme").await?;
    let ran = posting::run(&machine).await?;
    assert_eq!(ran.posted, 3, "{ran:?}");
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    Ok(())
}
