//! An invoice issued after the day it was drafted is due from the day it was
//! issued: its due day, its installments and its early-payment offer. The
//! issue day is the workspace's own calendar day, so the clocks here stand
//! where that day and the day in UTC differ, and on the night Berlin leaves
//! summer time.

use super::{World, d, draft, ready_in};
use xlarge_module_invoice::model::{
    ApplyPaymentTerm, Autopost, Invoice, Issuing, NewPaymentTerm, PaymentInstallment,
};
use xlarge_module_invoice::{identity as fiscal, invoices, terms, ubl};
use xlarge_platform::clock::Clock;
use xlarge_platform::error::{AppError, Result};

impl World {
    fn at(&self, instant: &str) {
        self.db
            .set_clock(Clock::fixed(instant).expect("an instant"));
    }
}

/// Two percent within ten days; half at once and half in thirty days.
async fn with_a_term(world: &World, invoice: &Invoice) -> Result<Invoice> {
    let part = |percent: &str, days| PaymentInstallment {
        percent: d(percent),
        days,
    };
    let term = terms::save(
        &world.ctx,
        NewPaymentTerm {
            name: "Half now".into(),
            discount_percent: Some(d("2")),
            discount_days: Some(10),
            lines: vec![part("50", 0), part("50", 30)],
        },
    )
    .await?;
    terms::apply(
        &world.ctx,
        ApplyPaymentTerm {
            id: invoice.row.id.clone(),
            term: term.id,
            version: invoice.row.version,
        },
    )
    .await
}

async fn issue(world: &World, invoice: &Invoice) -> Result<Invoice> {
    invoices::issue(
        &world.ctx,
        Issuing {
            id: invoice.row.id.clone(),
            version: invoice.row.version,
            rate: None,
        },
    )
    .await
}

/// The days a schedule names: each installment's, then the offer's last day.
fn days_of(invoice: &Invoice) -> (Vec<&str>, &str) {
    let terms = invoice.terms.as_ref().expect("a schedule");
    let offer = terms.discount.as_ref().expect("an early-payment offer");
    (
        terms
            .lines
            .iter()
            .map(|line| line.due_on.as_str())
            .collect(),
        offer.until.as_str(),
    )
}

// invariant 411
#[tokio::test]
async fn an_invoice_issued_later_is_due_from_its_issue_day() -> Result<()> {
    let world = ready_in(Some("Europe/Istanbul".into()), "2026-09-30T09:00:00Z").await?;
    let plain = draft(&world, Some(14)).await?;
    let at_once = draft(&world, Some(0)).await?;
    assert_eq!(
        plain.row.due_on, "2026-10-14",
        "a draft counts from its own day"
    );

    // Half past midnight on the 15th in Istanbul, still the 14th in UTC.
    world.at("2026-10-14T21:30:00Z");
    let issued = issue(&world, &plain).await?;
    assert_eq!(issued.row.written_on, "2026-09-30");
    assert_eq!(issued.row.issued_on.as_deref(), Some("2026-10-15"));
    assert_eq!(issued.row.due_on, "2026-10-29");
    assert_eq!(issued.row.payment_days, 14);

    // The e-invoice file and the event for whoever listens say the same day.
    let seller = fiscal::get(&world.handle).await?;
    let xml = ubl::document(&issued, &seller);
    assert!(xml.contains("<cbc:IssueDate>2026-10-15</cbc:IssueDate>"));
    assert!(xml.contains("<cbc:PaymentDueDate>2026-10-29</cbc:PaymentDueDate>"));
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload.dueOn FROM _outbox WHERE name = 'invoice.issued'")
        .await
        .map_err(AppError::from)?;
    let said: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(said, ["2026-10-29"]);

    // Due at once is due on the issue day, not before it.
    let issued = issue(&world, &at_once).await?;
    assert_eq!(issued.row.due_on, "2026-10-15");
    Ok(())
}

#[tokio::test]
async fn a_payment_term_is_counted_from_the_issue_day() -> Result<()> {
    let world = ready_in(Some("Europe/Istanbul".into()), "2026-09-30T09:00:00Z").await?;
    let ready = with_a_term(&world, &draft(&world, Some(0)).await?).await?;
    assert_eq!(
        days_of(&ready),
        (vec!["2026-09-30", "2026-10-30"], "2026-10-10")
    );

    world.at("2026-10-14T21:30:00Z");
    let issued = issue(&world, &ready).await?;
    assert_eq!(issued.row.issued_on.as_deref(), Some("2026-10-15"));
    assert_eq!(
        days_of(&issued),
        (vec!["2026-10-15", "2026-11-14"], "2026-10-25")
    );
    assert_eq!(issued.row.due_on, "2026-11-14");
    assert_eq!(issued.terms.expect("a schedule").due_on, "2026-11-14");
    Ok(())
}

#[tokio::test]
async fn an_auto_posted_invoice_is_due_from_its_posting_day_over_the_clock_change() -> Result<()> {
    let world = ready_in(Some("Europe/Berlin".into()), "2026-10-20T09:00:00Z").await?;
    let partner = xlarge_module_partners::actions::get(&world.handle, &world.customer).await?;
    xlarge_module_partners::actions::set_auto_post(
        &world.handle,
        &partner.id,
        partner.version,
        true,
    )
    .await?;
    // Two drafts for the 25th, the day of twenty-five hours in Berlin.
    let mut drafts = Vec::new();
    for draft in [
        draft(&world, Some(14)).await?,
        with_a_term(&world, &draft(&world, Some(0)).await?).await?,
    ] {
        let opted = invoices::set_autopost(
            &world.ctx,
            Autopost {
                id: draft.row.id.clone(),
                version: draft.row.version,
                auto_post: "at_date".into(),
                post_on: Some("2026-10-25".into()),
            },
        )
        .await?;
        drafts.push(opted.row.id);
    }
    let by_hand = draft(&world, Some(14)).await?;

    // Half past eleven at night on the 24th, summer time: not yet.
    world.at("2026-10-24T21:30:00Z");
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 0);
    // The job ran two days late; the invoice is still dated the 25th.
    world.at("2026-10-27T09:00:00Z");
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 2);
    let plain = invoices::get(&world.handle, &drafts[0]).await?;
    assert_eq!(plain.row.issued_on.as_deref(), Some("2026-10-25"));
    assert_eq!(plain.row.due_on, "2026-11-08");
    let termed = invoices::get(&world.handle, &drafts[1]).await?;
    assert_eq!(
        days_of(&termed),
        (vec!["2026-10-25", "2026-11-24"], "2026-11-04")
    );
    assert_eq!(termed.row.due_on, "2026-11-24");

    // By hand at half past midnight on the 28th, winter time, the 27th in UTC.
    world.at("2026-10-27T23:30:00Z");
    let issued = issue(&world, &by_hand).await?;
    assert_eq!(issued.row.issued_on.as_deref(), Some("2026-10-28"));
    assert_eq!(issued.row.due_on, "2026-11-11");
    Ok(())
}

/// An invoice an older build issued kept the due day of its draft, and it is
/// frozen: its schedule goes on naming the days it was printed with.
#[tokio::test]
async fn an_invoice_issued_before_this_keeps_the_days_it_was_printed_with() -> Result<()> {
    let world = ready_in(Some("Europe/Istanbul".into()), "2026-09-30T09:00:00Z").await?;
    let ready = with_a_term(&world, &draft(&world, Some(0)).await?).await?;
    // What the older build wrote at issue: every field but the due day.
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('invoice', $id) SET state = 'issued',
                 number = 'EAR2026000000001', profile = 'earsiv',
                 issued_on = '2026-10-15', version = version + 1",
        )
        .bind(("id", ready.row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let old = invoices::get(&world.handle, &ready.row.id).await?;
    assert_eq!(old.row.issued_on.as_deref(), Some("2026-10-15"));
    assert_eq!(old.row.due_on, "2026-10-30");
    assert_eq!(
        days_of(&old),
        (vec!["2026-09-30", "2026-10-30"], "2026-10-10")
    );
    Ok(())
}

#[tokio::test]
async fn late_documents_issue_in_the_scheduled_year() -> Result<()> {
    let world = ready_in(Some("Europe/Istanbul".into()), "2026-12-30T09:00:00Z").await?;
    let december = issue(&world, &draft(&world, Some(14)).await?).await?;
    assert!(
        december
            .row
            .number
            .as_deref()
            .expect("number")
            .ends_with("2026000000001")
    );
    issue(&world, &draft(&world, Some(14)).await?).await?;
    super::opt_in(&world, &world.customer).await?;
    let pending = draft(&world, Some(14)).await?;
    invoices::set_autopost(
        &world.ctx,
        Autopost {
            id: pending.row.id.clone(),
            version: pending.row.version,
            auto_post: "at_date".into(),
            post_on: Some("2026-12-31".into()),
        },
    )
    .await?;
    let manual = draft(&world, Some(14)).await?;
    world.at("2026-12-31T21:10:00Z");
    let january = issue(&world, &manual).await?;
    assert!(
        january
            .row
            .number
            .as_deref()
            .expect("number")
            .ends_with("2027000000001")
    );
    // An earlier installation retained only the latest period.
    world
        .handle
        .guarded("DELETE type::record('number_series', ['invoice.earsiv', '2026']);")
        .run()
        .await?;
    assert_eq!(invoices::autopost_due(&world.ctx).await?, 1);
    let late = invoices::get(&world.handle, &pending.row.id).await?;
    assert!(
        late.row
            .number
            .as_deref()
            .expect("number")
            .ends_with("2026000000003")
    );
    Ok(())
}
