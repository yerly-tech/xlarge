//! The opening entry: one journal entry, checked against the residuals.

use std::io::{Cursor, Write};
use std::path::Path;

use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

struct World {
    db: Db,
    handle: Handle,
    registry: Registry,
    store: Store,
}

impl World {
    async fn new() -> Result<Self> {
        let db = Db::in_memory()
            .await?
            .with_clock(Clock::fixed("2026-10-31T09:00:00Z").expect("an instant"));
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
        xlarge_module_invoice::migrate(&handle).await?;
        xlarge_module_invoice::extend(&handle).await?;
        xlarge_module_accounting::migrate(&handle).await?;
        xlarge_module_accounting::ledger::seed(&handle).await?;
        xlarge_module_accounting::posting::seed(&handle).await?;
        xlarge_module_erp_import::migrate(&handle).await?;
        xlarge_platform::entitlement::grant(
            &db,
            "acme",
            "erp_import",
            Some("for a test".into()),
            None,
        )
        .await?;
        identity::create_user(
            &handle,
            NewUser {
                email: "owner@acme.test".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        let mut registry = Registry::new();
        registry.add(xlarge_platform::actions::definitions())?;
        registry.add(xlarge_module_erp_import::actions::definitions())?;
        Ok(Self {
            db,
            handle,
            registry,
            store: Store::in_memory(),
        })
    }

    async fn owner(&self) -> Result<Ctx> {
        let grant =
            identity::sign_in(&self.handle, "owner@acme.test", "a long enough password").await?;
        Ctx::open(&self.db, &self.store, "acme", &grant.token).await
    }

    async fn attach(&self, ctx: &Ctx, name: &str) -> Result<String> {
        let bytes = std::fs::read(fixture(name)).map_err(|err| {
            AppError::internal("action.bad_output").with("file", format!("{name}: {err}"))
        })?;
        self.hold(ctx, name, bytes, "text/csv").await
    }

    async fn hold(
        &self,
        ctx: &Ctx,
        name: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<String> {
        Ok(files::attach(
            ctx.handle(),
            ctx.files(),
            ctx.tenant(),
            &ctx.principal().user,
            NewAttachment {
                name,
                content_type,
                bytes,
                about: None,
                retention: Retention::Scratch,
            },
        )
        .await?
        .id)
    }
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/server/tests/fixtures/erp_import")
        .join(name)
}

fn pdf_zip(named: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(DateTime::default());
    for (name, bytes) in named {
        zip.start_file(*name, options).expect("a zip entry");
        zip.write_all(bytes).expect("a zip entry");
    }
    zip.finish().expect("a zip").into_inner()
}

fn files(
    partners: &str,
    products: &str,
    accounts: &str,
    invoices: &str,
    pdfs: &str,
    opening: &str,
    day: &str,
) -> Value {
    json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "products", "file": products},
            {"role": "accounts", "file": accounts},
            {"role": "invoices", "file": invoices},
            {"role": "pdfs", "file": pdfs},
            {"role": "opening", "file": opening, "day": day},
        ]
    })
}

async fn count(handle: &Handle, table: &str) -> Result<i64> {
    let mut response = handle
        .conn()
        .query(format!("SELECT count() AS n FROM {table} GROUP ALL"))
        .await
        .map_err(AppError::from)?;
    let counts: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(counts
        .first()
        .and_then(|row| row.get("n").or_else(|| row.get("count")))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0))
}

fn row<'a>(report: &'a Value, role: &str, external_id: &str) -> &'a Value {
    report["rows"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["role"] == role && row["externalId"] == external_id)
        })
        .unwrap_or_else(|| panic!("no {role} {external_id} in {report}"))
}

fn quiet(report: &Value) {
    let text = report.to_string();
    assert!(!text.contains("would "), "{text}");
    assert!(!text.contains("Acme"), "{text}");
    assert!(!text.contains("Bolt"), "{text}");
    assert!(!text.contains("INV/2024/0001"), "{text}");
}

fn money(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

#[tokio::test]
async fn an_opening_entry_is_one_and_a_difference_writes_nothing() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let [partners, products, accounts, invoices, pdfs, opening] =
        with_attachments(&world, &owner).await?;
    let off = world.attach(&owner, "opening-off.csv").await?;
    let body = files(
        &partners,
        &products,
        &accounts,
        &invoices,
        &pdfs,
        &opening,
        "2026-01-31",
    );
    let partners_before = count(&world.handle, "partner").await?;
    let accounts_before = count(&world.handle, "account").await?;
    let journals_before = count(&world.handle, "journal_entry").await?;

    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(count(&world.handle, "partner").await?, partners_before);
    assert_eq!(count(&world.handle, "account").await?, accounts_before);
    assert_eq!(count(&world.handle, "invoice").await?, 0);
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before
    );
    assert_eq!(count(&world.handle, "erp_import_link").await?, 0);
    assert_eq!(
        row(&preview, "partners", "partner_acme")["outcome"],
        "would create"
    );
    assert_eq!(
        row(&preview, "accounts", "120")["detail"],
        "Trade receivables"
    );
    assert_eq!(
        row(&preview, "accounts", "120.01")["outcome"],
        "would create"
    );
    assert_eq!(
        row(&preview, "accounts", "131200")["code"],
        "accounting.bad_code"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_1")["outcome"],
        "would create"
    );
    assert_eq!(row(&preview, "invoices", "invoice_1")["open"], "40");
    assert_eq!(
        row(&preview, "invoices", "invoice_settled")["code"],
        "erp_import.settled"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_credit")["code"],
        "erp_import.credit_note"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_bill")["code"],
        "erp_import.vendor_bill"
    );
    assert_eq!(
        row(&preview, "pdfs", "invoice_1")["outcome"],
        "would create"
    );
    assert_eq!(
        row(&preview, "opening", "2026-01-31")["outcome"],
        "would create"
    );
    assert!(
        preview["rows"].as_array().is_some_and(|rows| {
            rows.iter()
                .all(|row| row["code"] != "erp_import.receivable_not_in_books")
        }),
        "{preview}"
    );

    let completion = || async {
        world
            .handle
            .conn()
            .query("RETURN _schema_version:accounting.backfill")
            .await?
            .take::<Option<i64>>(0)
    };
    assert_eq!(completion().await?, Some(1), "preview keeps the mark");
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await?;
    assert_eq!(completion().await?, None);
    xlarge_module_accounting::migrate(&world.handle).await?;
    assert_eq!(completion().await?, Some(1));
    quiet(&report);
    assert_eq!(row(&report, "opening", "2026-01-31")["outcome"], "created");
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2,
        "one VUK entry and its TFRS/IFRS mirror"
    );
    let entry = the_entry(&world.handle).await?;
    assert_eq!(entry.day, "2026-01-31");
    assert_eq!(entry.description, "Opening from another ERP");
    assert_eq!(entry.source, "manual");
    assert!(entry.reverses.is_none());
    assert!(entry.reversed_by.is_none());
    assert_eq!(entry.lines.len(), 3);
    let receivable = entry
        .lines
        .iter()
        .find(|line| line.account == "120")
        .expect("120");
    assert_eq!(receivable.debit.normalize(), money("40"));
    assert_eq!(receivable.credit.normalize(), Decimal::ZERO);
    assert_eq!(receivable.partner_name.as_deref(), Some("Acme"));
    let payable = entry
        .lines
        .iter()
        .find(|line| line.account == "320")
        .expect("320");
    assert_eq!(payable.credit.normalize(), money("25"));
    assert_eq!(payable.partner_name.as_deref(), Some("Bolt"));
    assert_eq!(payable.note.as_deref(), Some("BILL/2024/0007"));
    let equity = entry
        .lines
        .iter()
        .find(|line| line.account == "500")
        .expect("500");
    assert_eq!(equity.credit.normalize(), money("15"));
    assert!(equity.partner.is_none());

    let again = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await?;
    quiet(&again);
    assert_eq!(row(&again, "pdfs", "invoice_1")["outcome"], "left");
    assert_eq!(row(&again, "opening", "2026-01-31")["outcome"], "left");
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2
    );
    assert_eq!(count(&world.handle, "invoice").await?, 1);

    let moved = files(
        &partners,
        &products,
        &accounts,
        &invoices,
        &pdfs,
        &off,
        "2026-02-01",
    );
    let looked = world
        .registry
        .call(&owner, "erp_import.preview", moved.clone())
        .await?;
    assert_eq!(
        row(&looked, "opening", "partner_acme")["code"],
        "erp_import.opening_diff"
    );
    assert_eq!(row(&looked, "opening", "partner_acme")["detail"], "40|41");
    assert_eq!(
        row(&looked, "opening", "2026-02-01")["outcome"],
        "would refuse"
    );
    let refused = world
        .registry
        .call(&owner, "erp_import.commit", moved)
        .await?;
    quiet(&refused);
    assert_eq!(row(&refused, "opening", "2026-02-01")["outcome"], "refused");
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2
    );
    assert_eq!(
        the_entry(&world.handle)
            .await?
            .lines
            .iter()
            .find(|line| line.account == "120")
            .expect("120")
            .debit
            .normalize(),
        money("40")
    );

    let changed = world
        .hold(
            &owner,
            "opening-changed.csv",
            b"Code,Debit,Credit,Partner\n120,39,,partner_acme\n320,,24,partner_bolt\n500,,15,\n"
                .to_vec(),
            "text/csv",
        )
        .await?;
    let other = files(
        &partners,
        &products,
        &accounts,
        &invoices,
        &pdfs,
        &changed,
        "2026-01-31",
    );
    let seen = world
        .registry
        .call(&owner, "erp_import.preview", other.clone())
        .await?;
    assert_eq!(
        row(&seen, "opening", "2026-01-31")["code"],
        "erp_import.disagrees"
    );
    let kept = world
        .registry
        .call(&owner, "erp_import.commit", other)
        .await?;
    quiet(&kept);
    assert_eq!(row(&kept, "opening", "2026-01-31")["outcome"], "refused");
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2
    );
    assert!(the_entry(&world.handle).await?.reversed_by.is_none());
    assert_eq!(
        the_entry(&world.handle)
            .await?
            .lines
            .iter()
            .find(|line| line.account == "120")
            .expect("120")
            .debit
            .normalize(),
        money("40")
    );

    xlarge_module_accounting::ledger::close(
        &owner,
        xlarge_module_accounting::model::Closing {
            id: "2026-03".into(),
        },
    )
    .await?;
    let closed = files(
        &partners,
        &products,
        &accounts,
        &invoices,
        &pdfs,
        &opening,
        "2026-03-15",
    );
    let shut = world
        .registry
        .call(&owner, "erp_import.preview", closed.clone())
        .await?;
    assert_eq!(
        row(&shut, "opening", "2026-03-15")["code"],
        "accounting.period_closed"
    );
    let blocked = world
        .registry
        .call(&owner, "erp_import.commit", closed)
        .await?;
    quiet(&blocked);
    assert_eq!(row(&blocked, "opening", "2026-03-15")["outcome"], "refused");
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2
    );
    Ok(())
}

async fn the_entry(handle: &Handle) -> Result<xlarge_module_accounting::model::Entry> {
    let listing =
        xlarge_module_accounting::ledger::entries(handle, xlarge_platform::page::Page::default())
            .await?;
    listing
        .rows
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

/// Partners and accounts loaded, so an opening may be loaded alone.
async fn books_ready(world: &World, owner: &Ctx) -> Result<()> {
    let partners = world.attach(owner, "partners.csv").await?;
    let accounts = world.attach(owner, "accounts.csv").await?;
    let body = json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "accounts", "file": accounts},
        ]
    });
    world
        .registry
        .call(owner, "erp_import.preview", body.clone())
        .await?;
    world
        .registry
        .call(owner, "erp_import.commit", body)
        .await?;
    Ok(())
}

fn opening_alone(file: &str, day: &str) -> Value {
    json!({"files": [{"role": "opening", "file": file, "day": day}]})
}

#[tokio::test]
async fn two_commits_at_once_post_one_opening() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    books_ready(&world, &owner).await?;
    let opening = world.attach(&owner, "opening.csv").await?;
    let body = opening_alone(&opening, "2026-01-31");
    let journals_before = count(&world.handle, "journal_entry").await?;
    world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;

    let (left, right) = tokio::join!(
        world
            .registry
            .call(&owner, "erp_import.commit", body.clone()),
        world
            .registry
            .call(&owner, "erp_import.commit", body.clone()),
    );

    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2,
        "one VUK entry and its TFRS/IFRS mirror, not two of each: {left:?} {right:?}"
    );
    // A commit beside another may also stop at `db.busy` before it posts
    // (both clear the screen first); that is a refusal, not a second entry.
    let mut outcomes = Vec::new();
    for answer in [left, right] {
        match answer {
            Ok(report) => outcomes.push(row(&report, "opening", "2026-01-31")["outcome"].clone()),
            Err(err) => assert_eq!(err.code, "db.busy", "{err:?}"),
        }
    }
    assert!(outcomes.contains(&json!("created")), "{outcomes:?}");
    assert!(
        outcomes
            .iter()
            .all(|outcome| outcome == "created" || outcome == "left"),
        "{outcomes:?}"
    );
    let entry = the_entry(&world.handle).await?;
    assert_eq!(
        opening_link(&world.handle, "2026-01-31").await?,
        Some(entry.id)
    );
    Ok(())
}

#[tokio::test]
async fn an_opening_whose_link_failed_is_linked_on_the_retry_not_posted_again() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    books_ready(&world, &owner).await?;
    let opening = world.attach(&owner, "opening.csv").await?;
    let body = opening_alone(&opening, "2026-01-31");
    let journals_before = count(&world.handle, "journal_entry").await?;
    world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    // Put a peer's completion between the start and the failed link.
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT finish_pass ON journal_entry WHEN $event = 'CREATE'
             THEN { UPDATE _schema_version:accounting SET backfill = 1 };
             DEFINE EVENT OVERWRITE test_refuses_opening_link ON TABLE erp_import_link
             WHEN $event = 'CREATE' AND $after.kind = 'opening'
             THEN { THROW '{\"code\":\"test.link_down\"}' };",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let cut = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await;
    assert!(cut.is_err(), "{cut:?}");
    let mark: Option<i64> = world
        .handle
        .conn()
        .query("RETURN _schema_version:accounting.backfill")
        .await?
        .take(0)?;
    assert_eq!(mark, None);
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2,
        "the entry was posted before the link failed"
    );
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT finish_pass ON journal_entry;
             REMOVE EVENT test_refuses_opening_link ON TABLE erp_import_link;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let again = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await?;
    quiet(&again);
    assert_eq!(row(&again, "opening", "2026-01-31")["outcome"], "left");
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2,
        "the retry links the entry already posted"
    );
    let entry = the_entry(&world.handle).await?;
    assert_eq!(
        opening_link(&world.handle, "2026-01-31").await?,
        Some(entry.id.clone())
    );

    // The same day with other lines, before any link: the books keep the
    // entry already posted and the load says the two disagree.
    world
        .handle
        .conn()
        .query("DELETE erp_import_link WHERE kind = 'opening';")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let changed = world
        .hold(
            &owner,
            "opening-changed.csv",
            b"Code,Debit,Credit,Partner\n120,39,,partner_acme\n320,,24,partner_bolt\n500,,15,\n"
                .to_vec(),
            "text/csv",
        )
        .await?;
    let other = opening_alone(&changed, "2026-01-31");
    let seen = world
        .registry
        .call(&owner, "erp_import.preview", other.clone())
        .await?;
    assert_eq!(
        row(&seen, "opening", "2026-01-31")["outcome"],
        "would create"
    );
    let kept = world
        .registry
        .call(&owner, "erp_import.commit", other)
        .await?;
    assert_eq!(row(&kept, "opening", "2026-01-31")["outcome"], "refused");
    assert_eq!(
        row(&kept, "opening", "2026-01-31")["code"],
        "erp_import.disagrees"
    );
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before + 2
    );
    assert_eq!(the_entry(&world.handle).await?.id, entry.id);
    Ok(())
}

/// An older build posted the opening under the module's earlier key and
/// stopped before it wrote its link. The ledger keeps an entry as it was
/// written, key and all, so after the upgrade the retry finds that entry and
/// links it, and the books get no second opening.
#[tokio::test]
async fn a_half_finished_opening_from_the_earlier_key_is_not_posted_twice() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    books_ready(&world, &owner).await?;
    let opening = world.attach(&owner, "opening.csv").await?;
    let body = opening_alone(&opening, "2026-01-31");
    world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    let partner = |external_id: &'static str| {
        let handle = world.handle.clone();
        async move {
            let found: Vec<String> = handle
                .conn()
                .query(
                    "SELECT VALUE record_id FROM erp_import_link
                     WHERE kind = 'partner' AND external_id = $id",
                )
                .bind(("id", external_id))
                .await
                .map_err(AppError::from)?
                .take(0)
                .map_err(AppError::from)?;
            found
                .into_iter()
                .next()
                .ok_or_else(|| AppError::internal("action.bad_output"))
        }
    };
    let line = |account: &str, partner: Option<String>, debit: &str, credit: &str| {
        xlarge_module_accounting::published::OpeningLine {
            account: account.into(),
            partner,
            debit: money(debit),
            credit: money(credit),
            note: None,
        }
    };
    // What the older build posted for opening.csv, under its own key.
    let company = xlarge_platform::company::write_company(owner.handle(), None)?;
    let earlier = format!(
        "{}.opening:{company}:2026-01-31",
        xlarge_module_erp_import::EARLIER_KEY
    );
    let posted = xlarge_module_accounting::published::add_entry_once(
        &owner,
        &earlier,
        "2026-01-31",
        "Opening from another ERP",
        vec![
            line("120", Some(partner("partner_acme").await?), "40", "0"),
            line("320", Some(partner("partner_bolt").await?), "0", "25"),
            line("500", None, "0", "15"),
        ],
    )
    .await?;
    let xlarge_module_accounting::published::Once::Written(entry) = posted else {
        panic!("the older build's entry was not written: {posted:?}");
    };
    let journals_before = count(&world.handle, "journal_entry").await?;
    assert_eq!(opening_link(&world.handle, "2026-01-31").await?, None);

    let again = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    quiet(&again);
    assert_eq!(row(&again, "opening", "2026-01-31")["outcome"], "left");
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before,
        "the opening the older build posted is not posted again"
    );
    assert_eq!(
        opening_link(&world.handle, "2026-01-31").await?,
        Some(entry)
    );
    Ok(())
}

async fn opening_link(handle: &Handle, day: &str) -> Result<Option<String>> {
    let found: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE record_id FROM erp_import_link WHERE kind = 'opening' AND external_id = $day",
        )
        .bind(("day", day.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(found.len() <= 1, "{found:?}");
    Ok(found.into_iter().next())
}

async fn with_attachments(world: &World, owner: &Ctx) -> Result<[String; 6]> {
    let partners = world.attach(owner, "partners.csv").await?;
    let products = world.attach(owner, "products.csv").await?;
    let accounts = world.attach(owner, "accounts.csv").await?;
    let invoices = world.attach(owner, "invoices.csv").await?;
    let opening = world.attach(owner, "opening.csv").await?;
    let pdf = std::fs::read(fixture("pdfs/invoice_1.pdf")).expect("the sample pdf");
    let pdfs = world
        .hold(
            owner,
            "invoices.zip",
            pdf_zip(&[("pdfs/invoice_1.pdf", &pdf)]),
            "application/zip",
        )
        .await?;
    Ok([partners, products, accounts, invoices, pdfs, opening])
}

#[tokio::test]
async fn an_opening_cut_after_its_attachment_cannot_keep_a_peer_mark() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let [partners, products, accounts, invoices, pdfs, opening] =
        with_attachments(&world, &owner).await?;
    let body = files(
        &partners,
        &products,
        &accounts,
        &invoices,
        &pdfs,
        &opening,
        "2026-01-31",
    );
    world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    let peer = world.db.tenant_as_server(&TenantId::parse("acme")?).await?;
    let before = count(&peer, "attachment").await?;
    let module = xlarge_module_accounting::manifest()?;
    let mut ran = false;
    {
        let load = world.registry.call(&owner, "erp_import.commit", body);
        tokio::pin!(load);
        tokio::select! {
            result = &mut load => panic!("load finished before the cut: {result:?}"),
            seen = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, async {
                while count(&peer, "attachment").await? == before {
                    tokio::task::yield_now().await;
                }
                Ok::<_, AppError>(())
            }) => seen.expect("invoice attachment")?,
        }
        // Both handles share the in-process schema lock, which the paused
        // writer may hold. A peer only needs to finish the post-schema pass.
        tokio::time::timeout(
            xlarge_platform::db::TEST_BUDGET,
            xlarge_platform::schema::backfill(&peer, &module, 1, async {
                ran = true;
                Ok(())
            }),
        )
        .await
        .expect("peer pass")?;
    }
    assert!(ran);
    let mark: Option<i64> = peer
        .conn()
        .query("RETURN _schema_version:accounting.backfill")
        .await?
        .take(0)?;
    assert_eq!(mark, None);
    Ok(())
}
