//! The other company's bill is what the invoice was issued with (spec 189).
//!
//! Somebody changes the draft between its checks and its number, the issue is
//! refused, and the changed draft is issued again. The moment is made the same
//! every time: the real bills are wired behind [`Meanwhile`], which does what
//! somebody else would once purchase has been asked for the bill.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use serde_json::json;
use xlarge_module_invoice::intercompany::{Billed, Bills, Mirror};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Invoice, InvoiceChange, Issuing, NewInvoice, NewLine};
use xlarge_module_purchase::intercompany::{self, BILLS, Bill};
use xlarge_module_purchase::model::At;
use xlarge_platform::clock::Clock;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;

use crate::intercompany::{World, d, ready};

/// What somebody else does while this invoice is being issued, by its id.
static MEANWHILE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// What somebody else does while this issued invoice is being cancelled.
static MEANWHILE_CANCELLED: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// The invoices that were still there when their bill was taken back.
static STILL_THERE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Purchase's own bills, and then somebody else.
pub(crate) struct Meanwhile;

impl Bills for Meanwhile {
    fn with_issue<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
        bill: Option<Mirror>,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>> {
        Box::pin(async move {
            let billed = BILLS.with_issue(handle, source, bill).await?;
            let sql = MEANWHILE
                .lock()
                .expect("the list")
                .as_mut()
                .and_then(|list| list.remove(source));
            if let Some(sql) = sql {
                run(handle, &sql, source).await?;
            }
            Ok(billed)
        })
    }

    fn source_cancelled<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>> {
        Box::pin(async move {
            let mut response = handle
                .conn()
                .query("RETURN record::exists(type::record('invoice', $id))")
                .bind(("id", source.to_string()))
                .await?;
            if response.take::<Option<bool>>(0)? == Some(true) {
                STILL_THERE
                    .lock()
                    .expect("the list")
                    .push(source.to_string());
            }
            let taken = BILLS.source_cancelled(handle, source).await?;
            let sql = MEANWHILE_CANCELLED
                .lock()
                .expect("the list")
                .as_mut()
                .and_then(|list| list.remove(source));
            if let Some(sql) = sql {
                run(handle, &sql, source).await?;
            }
            Ok(taken)
        })
    }
}

pub(crate) fn meanwhile(invoice: &str, sql: &str) {
    MEANWHILE
        .lock()
        .expect("the list")
        .get_or_insert_default()
        .insert(invoice.to_string(), sql.to_string());
}

pub(crate) fn meanwhile_cancelled(invoice: &str, sql: &str) {
    MEANWHILE_CANCELLED
        .lock()
        .expect("the list")
        .get_or_insert_default()
        .insert(invoice.to_string(), sql.to_string());
}

pub(crate) async fn run(handle: &Handle, sql: &str, id: &str) -> Result<()> {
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

/// Company B's partner.
pub(crate) async fn south(world: &World) -> Result<String> {
    Ok(identity::company_of(&world.handle, "south")
        .await?
        .partner
        .expect("company B has a partner"))
}

/// A third company, and its partner.
pub(crate) async fn north(world: &World) -> Result<String> {
    let session = world.owner.principal().session.clone();
    identity::add_company(
        &world.handle,
        session.as_deref(),
        world.owner.actor(),
        &["the".to_string(), "south".to_string()],
        Some("the"),
        "north",
        "North",
    )
    .await?;
    xlarge_module_invoice::company_partner::ensure_all(&world.handle).await?;
    run(
        &world.handle,
        "UPDATE partner SET tax_number = '3333333334', version = version + 1
             WHERE name = 'North';",
        "",
    )
    .await?;
    Ok(identity::company_of(&world.handle, "north")
        .await?
        .partner
        .expect("company C has a partner"))
}

pub(crate) async fn an_ordinary_customer(world: &World) -> Result<String> {
    Ok(xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890"
        }))
        .expect("a customer"),
    )
    .await?
    .id)
}

pub(crate) async fn line(
    world: &World,
    id: &str,
    words: &str,
    price: &str,
    held: bool,
) -> Result<String> {
    Ok(invoices::add_line(
        &world.owner,
        NewLine {
            id: id.to_string(),
            product: None,
            description: Some(words.into()),
            qty: d("2"),
            unit: None,
            unit_price: d(price),
            discount: Some(d("10")),
            vat_code: "KDV20".into(),
            withholding_code: held.then(|| "604".into()),
        },
    )
    .await?
    .row
    .id)
}

/// A draft to company B with two lines, and the ids of the lines.
pub(crate) async fn draft(world: &World) -> Result<(String, Vec<String>)> {
    xlarge_module_invoice::published::load_withholding_codes(
        &world.handle,
        &[xlarge_module_invoice::published::WithholdingToLoad {
            code: "604".into(),
            name: "Half of the VAT".into(),
            fraction: d("0.5"),
        }],
    )
    .await?;
    let made = invoices::create(
        &world.owner,
        NewInvoice {
            partner: south(world).await?,
            currency: None,
            payment_days: Some(14),
            note: None,
        },
    )
    .await?;
    let lines = vec![
        line(world, &made.row.id, "Analysis", "50", false).await?,
        line(world, &made.row.id, "Sampling", "30", false).await?,
    ];
    Ok((made.row.id, lines))
}

/// Issue the draft as it is now.
pub(crate) async fn issue(world: &World, id: &str) -> Result<Invoice> {
    let now = invoices::get(world.owner.handle(), id).await?;
    invoices::issue(
        &world.owner,
        Issuing {
            id: id.to_string(),
            version: now.row.version,
            rate: (now.row.currency != "TRY").then(|| d("40")),
        },
    )
    .await
}

/// The issue is refused because of what somebody else did meanwhile.
async fn refused(world: &World, id: &str, sql: &str) -> Result<()> {
    meanwhile(id, sql);
    let err = issue(world, id).await.expect_err("it is another draft");
    assert_eq!(err.code, "invoice.stale", "{sql}");
    Ok(())
}

pub(crate) async fn change(world: &World, id: &str, change: serde_json::Value) -> Result<Invoice> {
    let now = invoices::get(world.owner.handle(), id).await?;
    let mut whole = json!({ "id": id, "version": now.row.version });
    for (key, value) in change.as_object().expect("an object") {
        whole[key] = value.clone();
    }
    let whole: InvoiceChange = serde_json::from_value(whole).expect("a change");
    invoices::update(&world.owner, whole).await
}

/// The live bills of this invoice, whichever company they are in.
async fn bills(world: &World, source: &str) -> Result<Vec<Bill>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM intercompany_bill
             WHERE source = $source AND state != 'cancelled'",
        )
        .bind(("source", source.to_string()))
        .await?;
    let ids: Vec<String> = response.take(0)?;
    let mut found = Vec::new();
    for id in ids {
        found.push(intercompany::get(world.owner.handle(), &id).await?);
    }
    Ok(found)
}

/// One live bill, and it says what the issued invoice says.
async fn the_same(world: &World, issued: &Invoice) -> Result<Bill> {
    assert_eq!(issued.row.state, "issued");
    let mut found = bills(world, &issued.row.id).await?;
    assert_eq!(found.len(), 1, "one bill: {found:?}");
    let bill = found.remove(0);
    assert_eq!(bill.state, "draft");
    assert_eq!(bill.currency, issued.row.currency);
    assert_eq!(Some(&bill.issued_on), issued.row.issued_on.as_ref());
    assert_eq!(bill.due_on, issued.row.due_on);
    assert_eq!(bill.withheld, issued.withheld);
    let billed: Vec<_> = bill
        .lines
        .iter()
        .map(|line| {
            (
                line.position,
                line.qty,
                line.unit_price,
                line.discount,
                line.vat_rate,
                line.withholding_code.clone(),
                line.withholding_fraction,
            )
        })
        .collect();
    let sold: Vec<_> = issued
        .lines
        .iter()
        .map(|line| {
            let row = &line.row;
            (
                row.position,
                row.qty,
                row.unit_price,
                row.discount,
                row.vat_rate,
                row.withholding_code.clone(),
                row.withholding_fraction,
            )
        })
        .collect();
    assert_eq!(billed, sold);
    // No line is left over from another try, under this bill or any other.
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE position FROM intercompany_bill_line")
        .await?;
    let all: Vec<i64> = response.take(0)?;
    assert_eq!(all.len(), billed.len(), "lines without a bill");
    Ok(bill)
}

#[tokio::test]
async fn a_line_changed_before_the_number_is_on_the_bill() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    refused(
        &world,
        &id,
        "UPDATE invoice_line SET unit_price = 70dec, qty = 3dec
             WHERE invoice = type::record('invoice', $id) AND position = 1;",
    )
    .await?;
    let issued = issue(&world, &id).await?;
    assert_eq!(issued.lines[0].row.unit_price, d("70"));
    the_same(&world, &issued).await?;
    Ok(())
}

#[tokio::test]
async fn a_line_removed_before_the_number_is_not_on_the_bill() -> Result<()> {
    let world = ready().await?;
    let (id, lines) = draft(&world).await?;
    refused(
        &world,
        &id,
        "DELETE invoice_line WHERE invoice = type::record('invoice', $id) AND position = 2;",
    )
    .await?;
    let issued = issue(&world, &id).await?;
    assert_eq!(issued.lines.len(), 1);
    assert_eq!(issued.lines[0].row.id, lines[0]);
    the_same(&world, &issued).await?;
    Ok(())
}

/// The currency, the day, the terms and the withholding all move between the
/// two tries.
#[tokio::test]
async fn the_whole_bill_is_the_issued_invoice_s() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    refused(
        &world,
        &id,
        "UPDATE type::record('invoice', $id) SET note = 'Another', version = version + 1;",
    )
    .await?;
    line(&world, &id, "Advice", "1000", true).await?;
    change(&world, &id, json!({ "currency": "EUR", "paymentDays": 30 })).await?;
    world
        .db
        .set_clock(Clock::fixed("2026-11-18T09:00:00Z").expect("an instant"));
    let issued = issue(&world, &id).await?;
    assert_eq!(issued.withheld, d("180"));
    let bill = the_same(&world, &issued).await?;
    assert_eq!(bill.currency, "EUR");
    assert_eq!(bill.issued_on, "2026-11-18");
    assert_eq!(bill.due_on, "2026-12-18");
    assert_eq!(bill.withheld, d("180"));
    Ok(())
}

#[tokio::test]
async fn a_due_day_and_a_price_changed_alone_are_on_the_bill() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    refused(
        &world,
        &id,
        "UPDATE type::record('invoice', $id) SET payment_days = 45, due_on = '2026-12-31',
             version = version + 1;
         UPDATE invoice_line SET unit_price = 51dec
             WHERE invoice = type::record('invoice', $id) AND position = 1;",
    )
    .await?;
    let issued = issue(&world, &id).await?;
    let bill = the_same(&world, &issued).await?;
    assert_eq!(bill.due_on, "2026-12-31");
    assert_eq!(bill.lines[0].unit_price, d("51"));
    Ok(())
}

/// A refused issue leaves the other company nothing to post, whatever it was
/// refused for.
#[tokio::test]
async fn an_invoice_without_a_number_has_no_bill() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    refused(
        &world,
        &id,
        "UPDATE type::record('invoice', $id) SET note = 'Another', version = version + 1;",
    )
    .await?;
    let found = bills(&world, &id).await?;
    assert!(found.is_empty(), "{found:?}");
    Ok(())
}

/// Both have passed every check when the first takes its number.
#[tokio::test]
async fn two_issues_at_once_leave_one_bill() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    let turn = xlarge_platform::series::hold(&world.handle).await;
    let (first, second, ()) = tokio::join!(issue(&world, &id), issue(&world, &id), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        drop(turn);
    });
    let (issued, refused) = match (first, second) {
        (Ok(issued), Err(refused)) | (Err(refused), Ok(issued)) => (issued, refused),
        other => panic!("one of the two: {other:?}"),
    };
    assert_eq!(refused.code, "invoice.stale");
    let bill = the_same(&world, &issued).await?;
    assert_eq!(bill.version, 1, "nobody wrote it a second time");
    Ok(())
}

/// A bill an earlier version wrote ahead of an issue that was then refused,
/// with what the draft said that day.
async fn left_behind(world: &World, source: &str) -> Result<String> {
    let id = format!("left{source}");
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('intercompany_bill', $id) SET
                 company = type::record('company', 'south'), source = $source,
                 supplier = (SELECT VALUE partner FROM type::record('company', 'the'))[0],
                 currency = 'TRY', issued_on = '2026-11-02', due_on = '2026-11-09',
                 state = 'draft';
             CREATE intercompany_bill_line SET
                 bill = type::record('intercompany_bill', $id), position = 1,
                 qty = 9dec, unit_price = 9dec, vat_rate = 10dec, discount = 0dec;",
        )
        .bind(("id", id.clone()))
        .bind(("source", source.to_string()))
        .await?
        .check()?;
    Ok(id)
}

fn at(id: &str, version: i64) -> At {
    At {
        id: id.to_string(),
        version,
    }
}

#[tokio::test]
async fn a_bill_is_not_posted_before_its_invoice_is_issued() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    let bill = left_behind(&world, &id).await?;
    let err = intercompany::post(&world.owner, at(&bill, 1))
        .await
        .expect_err("the invoice has no number");
    assert_eq!(err.code, "purchase.intercompany_not_issued");
    let left = intercompany::get(world.owner.handle(), &bill).await?;
    assert_eq!((left.state.as_str(), left.version), ("draft", 1));

    // Issued, the bill is the invoice's. Who had the old one open is told.
    let issued = issue(&world, &id).await?;
    let now = the_same(&world, &issued).await?;
    let err = intercompany::post(&world.owner, at(&bill, 1))
        .await
        .expect_err("it is another bill now");
    assert_eq!(err.code, "purchase.stale");
    let posted = intercompany::post(&world.owner, at(&now.id, now.version)).await?;
    assert_eq!(posted.state, "posted");
    Ok(())
}

/// A draft thrown away takes the bill with it, but goes first: as long as it is
/// there somebody may issue it, and an issued invoice keeps its bill.
#[tokio::test]
async fn a_draft_thrown_away_goes_before_its_bill() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    let bill = left_behind(&world, &id).await?;
    let now = invoices::get(world.owner.handle(), &id).await?;
    let gone = xlarge_module_invoice::model::At {
        id: id.clone(),
        version: now.row.version,
    };
    invoices::delete_draft(&world.owner, gone).await?;
    assert!(!STILL_THERE.lock().expect("the list").contains(&id));
    let left = intercompany::get(world.owner.handle(), &bill).await?;
    assert_eq!(left.state, "cancelled");
    Ok(())
}

/// A bill whose invoice is gone is not posted.
#[tokio::test]
async fn a_bill_whose_invoice_is_gone_is_not_posted() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    let bill = left_behind(&world, &id).await?;
    run(
        &world.handle,
        "DELETE invoice_line WHERE invoice = type::record('invoice', $id);
         DELETE type::record('invoice', $id);",
        &id,
    )
    .await?;
    let err = intercompany::post(&world.owner, at(&bill, 1))
        .await
        .expect_err("there is no invoice");
    assert_eq!(err.code, "purchase.intercompany_not_issued");
    Ok(())
}

/// What the buyer has posted stays, and the person who issues is told.
#[tokio::test]
async fn a_posted_bill_is_never_changed() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    let bill = left_behind(&world, &id).await?;
    // Before this version it could be posted ahead of its invoice.
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('intercompany_bill', $id)
                 SET state = 'posted', version = version + 1",
        )
        .bind(("id", bill.clone()))
        .await?
        .check()?;
    // It says other lines than the invoice now has, so there is no number: the
    // two books would never agree. `intercompany_figures.rs` has the bill that
    // is the same, which lets the issue go on with the warning.
    let before = intercompany::get(world.owner.handle(), &bill).await?;
    let err = issue(&world, &id)
        .await
        .expect_err("the bill says otherwise");
    assert_eq!(err.code, "purchase.intercompany_posted_otherwise");
    let left = xlarge_module_invoice::invoices::get(world.owner.handle(), &id).await?;
    assert_eq!((left.row.state.as_str(), left.row.number), ("draft", None));
    let after = intercompany::get(world.owner.handle(), &bill).await?;
    assert_eq!(json!(after), json!(before));
    assert_eq!(bills(&world, &id).await?.len(), 1);

    // One posted after its invoice: a second issue is refused and moves nothing.
    let (id, _) = draft(&world).await?;
    let issued = issue(&world, &id).await?;
    assert!(issued.intercompany_warning.is_none());
    let bill = bills(&world, &id).await?.remove(0);
    let posted = intercompany::post(&world.owner, at(&bill.id, bill.version)).await?;
    let err = issue(&world, &id).await.expect_err("it is issued");
    assert_eq!(err.code, "invoice.not_a_draft");
    let after = intercompany::get(world.owner.handle(), &bill.id).await?;
    assert_eq!(json!(after), json!(posted));
    Ok(())
}

/// The customer is somebody else on the second try.
#[tokio::test]
async fn a_customer_who_is_no_company_leaves_no_bill() -> Result<()> {
    let world = ready().await?;
    let customer = an_ordinary_customer(&world).await?;
    let (id, _) = draft(&world).await?;
    refused(
        &world,
        &id,
        "UPDATE type::record('invoice', $id) SET note = 'Another', version = version + 1;",
    )
    .await?;
    change(&world, &id, json!({ "partner": customer })).await?;
    let issued = issue(&world, &id).await?;
    assert!(issued.intercompany_warning.is_none());
    let found = bills(&world, &id).await?;
    assert!(found.is_empty(), "{found:?}");

    // The same with a bill an earlier version left.
    let (id, _) = draft(&world).await?;
    left_behind(&world, &id).await?;
    change(&world, &id, json!({ "partner": customer })).await?;
    issue(&world, &id).await?;
    let found = bills(&world, &id).await?;
    assert!(found.is_empty(), "{found:?}");
    Ok(())
}

/// A third company instead of the second: the bill is in the third.
#[tokio::test]
async fn a_customer_who_is_a_third_company_has_the_bill() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    left_behind(&world, &id).await?;
    let north = north(&world).await?;
    change(&world, &id, json!({ "partner": north })).await?;
    issue(&world, &id).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM intercompany_bill WHERE source = $source")
        .bind(("source", id))
        .await?;
    let companies: Vec<String> = response.take(0)?;
    assert_eq!(companies, ["north"]);
    Ok(())
}

/// A bill taken back, by a delete that was then refused, comes with the issue.
#[tokio::test]
async fn a_bill_taken_back_before_the_issue_is_written_with_it() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    left_behind(&world, &id).await?;
    let warning = xlarge_module_invoice::intercompany::on_cancelled(&world.handle, &id).await?;
    assert!(warning.is_none());
    let issued = issue(&world, &id).await?;
    the_same(&world, &issued).await?;
    Ok(())
}

/// How a store finds the bills that differ from their issued invoice. Nothing
/// changes them; this only holds the query the README gives.
#[tokio::test]
async fn the_bills_that_differ_can_be_found() -> Result<()> {
    let world = ready().await?;
    let (good, _) = draft(&world).await?;
    issue(&world, &good).await?;
    let (bad, _) = draft(&world).await?;
    issue(&world, &bad).await?;
    let query = include_str!("../README.md")
        .split("```surql")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("the README's query");
    let differing = || async {
        let mut response = world.handle.conn().query(query).await?;
        let rows: Vec<serde_json::Value> = response.take(0)?;
        Ok::<_, AppError>(rows)
    };
    assert_eq!(differing().await?, Vec::<serde_json::Value>::new());
    let bill = bills(&world, &bad).await?.remove(0);
    world
        .handle
        .conn()
        .query(
            "DELETE intercompany_bill_line
             WHERE bill = type::record('intercompany_bill', $id) AND position = 2",
        )
        .bind(("id", bill.id.clone()))
        .await?
        .check()?;
    let found = differing().await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["source"], json!(bad));
    assert_eq!(found[0]["bill"], json!(bill.id));
    Ok(())
}

/// A workspace that never turned purchase on has no table of bills, and
/// invoices its ordinary customers all the same.
#[tokio::test]
async fn an_ordinary_invoice_needs_no_purchase() -> Result<()> {
    let world = ready().await?;
    let customer = an_ordinary_customer(&world).await?;
    let (id, _) = draft(&world).await?;
    change(&world, &id, json!({ "partner": customer })).await?;
    run(
        &world.handle,
        "REMOVE TABLE intercompany_bill_line; REMOVE TABLE intercompany_bill;",
        "",
    )
    .await?;
    assert_eq!(issue(&world, &id).await?.row.state, "issued");
    Ok(())
}
