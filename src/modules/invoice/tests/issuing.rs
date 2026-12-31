//! What happens to a draft between its checks and its number. Somebody deletes
//! it, changes it or issues it in that moment: the number is taken only for the
//! draft that was checked, and otherwise nothing is.
//!
//! The moment is made the same every time. An invoice to another company of the
//! workspace asks the host how that company's bill is written once its checks
//! are over and before its number is taken, and the writer here does what somebody
//! else would.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use xlarge_module_invoice::intercompany::{self, Billed, Bills, Mirror};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Invoice, NewLine};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::frozen::{World, d, draft, issue, ready};

/// What somebody else does while this invoice is being issued, by its id.
static MEANWHILE: Mutex<Option<HashMap<String, &'static str>>> = Mutex::new(None);

pub struct SomebodyElse;

impl Bills for SomebodyElse {
    fn with_issue<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
        _bill: Option<Mirror>,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>> {
        let sql = MEANWHILE
            .lock()
            .expect("the list")
            .as_mut()
            .and_then(|list| list.remove(source));
        Box::pin(async move {
            if let Some(sql) = sql {
                query(handle, sql, source).await?;
            }
            Ok(Billed::default())
        })
    }

    fn source_cancelled<'a>(
        &'a self,
        _handle: &'a Handle,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>> {
        GONE.lock().expect("the list").push(source.to_string());
        Box::pin(async { Ok(Billed::default()) })
    }
}

/// The invoices whose other company's bill was taken back.
static GONE: Mutex<Vec<String>> = Mutex::new(Vec::new());

async fn query(handle: &Handle, sql: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(sql.to_string())
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

/// A world whose customer is another company of the workspace.
async fn between() -> Result<World> {
    intercompany::wire(&SomebodyElse);
    let mut world = crate::frozen::ready_with(&["purchase"]).await?;
    query(
        &world.handle,
        "CREATE type::record('company', 'south') SET name = 'South'",
        "",
    )
    .await?;
    xlarge_module_invoice::company_partner::ensure_all(&world.handle).await?;
    let south = xlarge_platform::identity::company_of(&world.handle, "south")
        .await?
        .partner
        .expect("a company's partner");
    query(
        &world.handle,
        "UPDATE type::record('partner', $id) SET tax_number = '6666666662',
             address = 'Kordon 1', city = 'Izmir', version = version + 1",
        &south,
    )
    .await?;
    world.customer = south;
    Ok(world)
}

fn meanwhile(invoice: &Invoice, sql: &'static str) {
    MEANWHILE
        .lock()
        .expect("the list")
        .get_or_insert_default()
        .insert(invoice.row.id.clone(), sql);
}

async fn events(handle: &Handle) -> Result<usize> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE name FROM _outbox WHERE name = 'invoice.issued'")
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.len())
}

const LINES: [(Option<&str>, &str, &str, &str); 1] = [(None, "2", "10", "KDV20")];

/// The next invoice has the first number of its series, and there is one event:
/// its own.
async fn nothing_was_taken(world: &World) -> Result<()> {
    let next = issue(world, &draft(world, &LINES).await?).await?;
    assert_eq!(next.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(events(&world.handle).await?, 1);
    Ok(())
}

#[tokio::test]
async fn a_draft_deleted_while_it_is_issued_takes_no_number() -> Result<()> {
    let world = between().await?;
    let sold = draft(&world, &LINES).await?;
    meanwhile(
        &sold,
        "DELETE invoice_line WHERE invoice = type::record('invoice', $id);
         DELETE type::record('invoice', $id);",
    );
    let err = issue(&world, &sold).await.expect_err("it is gone");
    assert_eq!(err.code, "invoice.no_such_invoice");
    // The other company does not keep a bill for an invoice nobody will issue.
    assert!(GONE.lock().expect("the list").contains(&sold.row.id));
    nothing_was_taken(&world).await
}

#[tokio::test]
async fn a_draft_changed_while_it_is_issued_takes_no_number() -> Result<()> {
    let world = between().await?;
    for change in [
        "UPDATE type::record('invoice', $id) SET note = 'Another', version = version + 1;",
        // A line has no version of its own, and moves none.
        "UPDATE invoice_line SET unit_price = 999dec
             WHERE invoice = type::record('invoice', $id);",
        "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 2,
             description = 'More', qty = 1dec, unit_price = 5dec, discount = 0dec,
             vat_code = 'KDV20', vat_rate = 20dec;",
        "DELETE invoice_line WHERE invoice = type::record('invoice', $id);",
    ] {
        let sold = draft(&world, &LINES).await?;
        meanwhile(&sold, change);
        let err = issue(&world, &sold).await.expect_err("it is another draft");
        assert_eq!(err.code, "invoice.stale", "{change}");
        let now = invoices::get(&world.handle, &sold.row.id).await?;
        assert_eq!(
            (now.row.state.as_str(), now.row.number.as_deref()),
            ("draft", None),
            "{change}"
        );
        assert!(!GONE.lock().expect("the list").contains(&sold.row.id));
    }
    nothing_was_taken(&world).await
}

/// Both have passed every check when the first takes its number.
#[tokio::test]
async fn of_two_who_issue_at_once_one_does_and_the_other_is_told() -> Result<()> {
    let world = ready().await?;
    let sold = draft(&world, &LINES).await?;
    let turn = xlarge_platform::series::hold(&world.handle).await;
    let (first, second, ()) = tokio::join!(issue(&world, &sold), issue(&world, &sold), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        drop(turn);
    });
    let (issued, refused) = match (first, second) {
        (Ok(issued), Err(refused)) | (Err(refused), Ok(issued)) => (issued, refused),
        other => panic!("one of the two: {other:?}"),
    };
    assert_eq!(issued.row.number.as_deref(), Some("EAR2026000000001"));
    assert_eq!(refused.code, "invoice.stale");
    let next = issue(&world, &draft(&world, &LINES).await?).await?;
    assert_eq!(next.row.number.as_deref(), Some("EAR2026000000002"));
    assert_eq!(events(&world.handle).await?, 2);
    Ok(())
}

/// A line added while the invoice is issued is on it and checked, or is
/// refused, or refuses the issue. It is never on an issued invoice that was
/// checked without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_line_added_while_it_is_issued_is_never_unchecked() -> Result<()> {
    let world = ready().await?;
    for _ in 0..12 {
        let sold = draft(&world, &LINES).await?;
        let more = NewLine {
            id: sold.row.id.clone(),
            product: None,
            description: Some("More".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("5"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        };
        let (issued, _) = tokio::join!(issue(&world, &sold), invoices::add_line(&world.ctx, more));
        let mut response = world
            .handle
            .conn()
            .query(
                "SELECT VALUE position FROM invoice_line
                 WHERE invoice = type::record('invoice', $id)
                   AND invoice.state = 'issued' AND issued_net = NONE",
            )
            .bind(("id", sold.row.id.clone()))
            .await
            .map_err(AppError::from)?;
        let unchecked: Vec<i64> = response.take(0).map_err(AppError::from)?;
        assert!(unchecked.is_empty(), "{unchecked:?}");
        if let Err(refused) = issued {
            assert_eq!(refused.code, "invoice.stale");
        }
    }
    Ok(())
}

#[tokio::test]
async fn invoice_and_payment_headers_skip_the_rows_of_computed_totals() -> Result<()> {
    let world = ready().await?;
    let sold = issue(&world, &draft(&world, &LINES).await?).await?;
    let id = &sold.row.id;
    let payment = xlarge_module_invoice::collections::record_payment(
        &world.ctx,
        xlarge_module_invoice::model::NewPayment {
            id: id.clone(),
            paid_on: "2026-09-30".into(),
            method: "cash".into(),
            amount: d("1"),
            reference: None,
        },
    )
    .await?;
    query(
        &world.handle,
        "DEFINE FIELD OVERWRITE total ON invoice COMPUTED { THROW 'unneeded total' }",
        id,
    )
    .await?;
    assert!(
        query(
            &world.handle,
            "SELECT total FROM invoice WHERE id = type::record('invoice', $id)",
            id
        )
        .await
        .is_err()
    );
    let read = invoices::get(&world.handle, id).await?;
    assert_eq!(read.payments[0].invoice_number, sold.row.number);
    let paid = xlarge_module_invoice::collections::payment(&world.handle, &payment.id).await?;
    assert_eq!(paid.invoice_number, sold.row.number);
    assert_eq!(paid.currency, sold.row.currency);
    let posted = xlarge_module_invoice::published::to_post(&world.ctx, "UTC").await?;
    assert!(
        posted
            .iter()
            .any(|row| row.document == format!("payment:{}", payment.id))
    );
    assert_eq!(read.gross, sold.gross);
    Ok(())
}
