#![cfg(test)]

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
        serde_json::from_value(serde_json::json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    let north = open(&db, &handle, "owner@example.com").await?;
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
    crate::collections::record_payment(
        &south,
        NewPayment {
            id: south_invoice.clone(),
            paid_on: "2026-09-30".into(),
            amount: d("10"),
            method: "transfer".into(),
            reference: None,
        },
    )
    .await?;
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
            qty: d("1"),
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
    for (src, name) in [
        (
            include_str!("book.rs"),
            "pub(super) async fn read_book_searched",
        ),
        (include_str!("book.rs"), "pub(super) async fn read_book_all"),
        (include_str!("month.rs"), "pub async fn invoiced_month"),
    ] {
        let start = src
            .find(name)
            .unwrap_or_else(|| panic!("{name} is missing"));
        let rest = &src[start + name.len()..];
        let end = [
            "\nasync fn ",
            "\npub(super) async fn ",
            "\npub async fn ",
            "\n// ─",
        ]
        .into_iter()
        .filter_map(|marker| rest.find(marker))
        .min()
        .unwrap_or(rest.len());
        assert!(
            rest[..end].contains("THROUGH_INVOICE"),
            "{name} reads child rows without the company predicate"
        );
    }
}
