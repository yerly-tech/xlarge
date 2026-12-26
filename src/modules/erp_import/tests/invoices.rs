//! Open customer invoices from the sample export, then the same files again.

use std::io::{Cursor, Write};
use std::path::Path;

use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::tax_engine::{PolicyChange, set_policy};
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

fn files(partners: &str, products: &str, accounts: &str, invoices: &str, pdfs: &str) -> Value {
    json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "products", "file": products},
            {"role": "accounts", "file": accounts},
            {"role": "invoices", "file": invoices},
            {"role": "pdfs", "file": pdfs},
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

async fn record_id(handle: &Handle, kind: &str, external_id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record_id FROM ONLY erp_import_link
             WHERE kind = $kind AND external_id = $external_id",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("action.bad_output"))
}

fn quiet(report: &Value) {
    let text = report.to_string();
    assert!(!text.contains("would "), "{text}");
    assert!(!text.contains("Acme"), "{text}");
    assert!(!text.contains("Bolt"), "{text}");
    assert!(!text.contains("1234567890"), "{text}");
    assert!(!text.contains("10000000146"), "{text}");
    assert!(!text.contains("INV/2024/0001"), "{text}");
}

#[tokio::test]
async fn an_open_invoice_is_kept_and_a_second_load_leaves_it() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let partners = world.attach(&owner, "partners.csv").await?;
    let products = world.attach(&owner, "products.csv").await?;
    let accounts = world.attach(&owner, "accounts.csv").await?;
    let invoices = world.attach(&owner, "invoices.csv").await?;
    let pdf = std::fs::read(fixture("pdfs/invoice_1.pdf")).expect("the sample pdf");
    let zip = pdf_zip(&[
        ("invoice_1.pdf", &pdf),
        ("nobody.pdf", b"%PDF-1.4\nnobody\n%%EOF\n"),
    ]);
    let pdfs = world
        .hold(&owner, "invoices.zip", zip, "application/zip")
        .await?;
    let body = files(&partners, &products, &accounts, &invoices, &pdfs);

    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    // The company's own partner is already there (spec 189). The preview
    // added none: invoice, the journal and the load's links are still empty.
    assert_eq!(count(&world.handle, "partner").await?, 1);
    assert_eq!(count(&world.handle, "invoice").await?, 0);
    assert_eq!(count(&world.handle, "journal_entry").await?, 0);
    assert_eq!(count(&world.handle, "erp_import_link").await?, 0);
    assert_eq!(count(&world.handle, "invoice_payment").await?, 0);
    let abouts: Vec<String> = {
        let mut response = world
            .handle
            .conn()
            .query("SELECT VALUE about FROM attachment WHERE about != NONE")
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)?
    };
    assert!(abouts.is_empty(), "{abouts:?}");
    assert_eq!(
        row(&preview, "invoices", "invoice_1")["outcome"],
        "would create"
    );
    assert_eq!(row(&preview, "invoices", "invoice_1")["open"], "40");
    assert_eq!(row(&preview, "invoices", "invoice_1")["rate"], "20");
    assert_eq!(
        row(&preview, "invoices", "invoice_settled")["outcome"],
        "would skip"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_settled")["code"],
        "erp_import.settled"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_draft")["outcome"],
        "would refuse"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_draft")["code"],
        "erp_import.draft"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_cancelled")["code"],
        "erp_import.cancelled"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_credit")["code"],
        "erp_import.credit_note"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_bill")["outcome"],
        "would skip"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_bill")["code"],
        "erp_import.vendor_bill"
    );
    assert!(
        preview["rows"].as_array().is_some_and(|rows| rows
            .iter()
            .any(|row| row["code"] == "erp_import.receivable_not_in_books")),
        "{preview}"
    );
    assert_eq!(
        row(&preview, "pdfs", "invoice_1")["outcome"],
        "would create"
    );
    assert_eq!(row(&preview, "pdfs", "nobody")["outcome"], "would skip");
    assert_eq!(
        row(&preview, "pdfs", "nobody")["code"],
        "erp_import.pdf_unmatched"
    );

    let report = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await?;
    quiet(&report);
    assert_eq!(row(&report, "invoices", "invoice_1")["outcome"], "created");
    assert_eq!(row(&report, "invoices", "invoice_1")["open"], "40");
    assert_eq!(row(&report, "pdfs", "invoice_1")["outcome"], "created");
    assert_eq!(row(&report, "pdfs", "nobody")["outcome"], "skipped");
    assert_eq!(count(&world.handle, "invoice").await?, 1);
    assert_eq!(count(&world.handle, "invoice_payment").await?, 1);
    let id = record_id(&world.handle, "invoice", "invoice_1").await?;
    let invoice = invoices::get(&world.handle, &id).await?;
    assert_eq!(invoice.row.number.as_deref(), Some("INV/2024/0001"));
    assert_eq!(invoice.row.state, "issued");
    assert_eq!(invoice.row.profile, None);
    assert!(invoice.row.brought);
    assert_eq!(invoice.open, Decimal::from(40));
    assert_eq!(invoice.lines.len(), 1);
    assert_eq!(invoice.lines[0].row.vat_code, "KDV20");
    assert_eq!(invoice.lines[0].vat, Decimal::from(20));
    assert_eq!(invoice.payments.len(), 1);
    assert_eq!(invoice.payments[0].amount, Decimal::from(80));
    assert_eq!(invoice.payments[0].method, "other");
    assert_eq!(invoice.payments[0].paid_on, "2024-06-01");
    let stored = files::about(&world.handle, &format!("invoice:{id}")).await?;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].name, "invoice_1.pdf");
    assert_eq!(stored[0].content_type, "application/pdf");
    assert!(stored.iter().all(|file| !file.name.ends_with(".xml")));
    let names: Vec<String> = {
        let mut response = world
            .handle
            .conn()
            .query("SELECT VALUE name FROM attachment")
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)?
    };
    assert!(!names.iter().any(|name| name == "nobody.pdf"));

    let journals = count(&world.handle, "journal_entry").await?;
    xlarge_module_accounting::posting::run(&owner).await?;
    assert_eq!(count(&world.handle, "journal_entry").await?, journals);
    let documents: Vec<String> = {
        let mut response = world
            .handle
            .conn()
            .query("SELECT VALUE document FROM journal_entry WHERE document != NONE")
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)?
    };
    assert!(
        documents
            .iter()
            .all(|document| !document.starts_with("invoice:") && !document.starts_with("payment:")),
        "{documents:?}"
    );

    let again = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await?;
    quiet(&again);
    assert_eq!(row(&again, "invoices", "invoice_1")["outcome"], "left");
    assert_eq!(row(&again, "pdfs", "invoice_1")["outcome"], "left");
    assert_eq!(count(&world.handle, "invoice").await?, 1);
    assert_eq!(count(&world.handle, "invoice_payment").await?, 1);
    assert_eq!(
        files::about(&world.handle, &format!("invoice:{id}"))
            .await?
            .len(),
        1
    );

    xlarge_module_invoice::identity::set(
        &owner,
        serde_json::from_value(
            serde_json::json!({ "legalName": "Acme", "taxNumber": "1234567890" }),
        )
        .expect("an identity"),
    )
    .await?;
    let partner = record_id(&world.handle, "partner", "partner_acme").await?;
    let drafted = invoices::create(
        &owner,
        NewInvoice {
            partner: partner.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &owner,
        NewLine {
            id: drafted.row.id.clone(),
            product: Some("BOLT".into()),
            description: None,
            qty: Decimal::from(1),
            unit: None,
            unit_price: Decimal::from(100),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let drafted = invoices::get(&world.handle, &drafted.row.id).await?;
    let issued = invoices::issue(
        &owner,
        Issuing {
            id: drafted.row.id,
            version: drafted.row.version,
            rate: None,
        },
    )
    .await?;
    assert_eq!(issued.row.number.as_deref(), Some("EAR2026000000001"));

    let changed_csv = std::fs::read_to_string(fixture("invoices.csv"))
        .expect("invoices")
        .replace(",120,40,posted", ",120,41,posted");
    let changed = world
        .hold(
            &owner,
            "invoices-changed.csv",
            changed_csv.into_bytes(),
            "text/csv",
        )
        .await?;
    let moved = files(&partners, &products, &accounts, &changed, &pdfs);
    let refused = world
        .registry
        .call(&owner, "erp_import.commit", moved.clone())
        .await
        .expect_err("a file that was not dry-run");
    assert_eq!(refused.code, "erp_import.dry_run_required");
    assert_eq!(
        invoices::get(&world.handle, &id).await?.open,
        Decimal::from(40)
    );

    let looked = world
        .registry
        .call(&owner, "erp_import.preview", moved.clone())
        .await?;
    assert_eq!(
        row(&looked, "invoices", "invoice_1")["outcome"],
        "would refuse"
    );
    assert_eq!(
        row(&looked, "invoices", "invoice_1")["code"],
        "erp_import.disagrees"
    );
    let refused = world
        .registry
        .call(&owner, "erp_import.commit", moved)
        .await?;
    quiet(&refused);
    assert_eq!(row(&refused, "invoices", "invoice_1")["outcome"], "refused");
    assert_eq!(
        row(&refused, "invoices", "invoice_1")["code"],
        "erp_import.disagrees"
    );
    assert_eq!(
        invoices::get(&world.handle, &id).await?.open,
        Decimal::from(40)
    );
    assert_eq!(count(&world.handle, "invoice").await?, 2);
    Ok(())
}

const HEADING: &str = "External ID,Number,Partner,Date,Due Date,Currency,Total,Residual,Status,Type,Product,Internal Reference,Quantity,Unit Price,Tax";
const OPENING_DAY: &str = "2026-01-31";

/// One invoice of one line: 100 and 20 per cent VAT, 120 with 40 still open.
fn one_hundred(id: &str, number: &str, date: &str) -> String {
    format!(
        "{id},{number},partner_acme,{date},2026-12-31,TRY,120,40,posted,out_invoice,product_bolt,BOLT,1,100,20"
    )
}

/// The same partners, products and chart as the sample, these invoices, and an
/// opening whose receivable is `open`.
async fn load_of(world: &World, owner: &Ctx, invoices: &[String], open: &str) -> Result<Value> {
    let partners = world.attach(owner, "partners.csv").await?;
    let products = world.attach(owner, "products.csv").await?;
    let accounts = world.attach(owner, "accounts.csv").await?;
    let invoices = format!("{HEADING}\n{}\n", invoices.join("\n"));
    let invoices = world
        .hold(owner, "invoices.csv", invoices.into_bytes(), "text/csv")
        .await?;
    let opening = format!("Code,Debit,Credit,Partner\n120,{open},,partner_acme\n500,,{open},\n");
    let opening = world
        .hold(owner, "opening.csv", opening.into_bytes(), "text/csv")
        .await?;
    Ok(json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "products", "file": products},
            {"role": "accounts", "file": accounts},
            {"role": "invoices", "file": invoices},
            {"role": "opening", "file": opening, "day": OPENING_DAY},
        ]
    }))
}

/// The dry run refuses `id` with this code on this field, and with it the
/// opening that counts its open amount.
fn refused(preview: &Value, id: &str, code: &str, field: &str) {
    let invoice = row(preview, "invoices", id);
    assert_eq!(invoice["outcome"], "would refuse", "{id}: {preview}");
    assert_eq!(invoice["code"], code, "{id}: {preview}");
    assert_eq!(invoice["field"], field, "{id}: {preview}");
    assert_eq!(
        row(preview, "opening", OPENING_DAY)["outcome"],
        "would refuse",
        "{id}: {preview}"
    );
}

async fn policy(owner: &Ctx, price_included: bool, rounding: &str) -> Result<()> {
    set_policy(
        owner,
        PolicyChange {
            price_included,
            rounding: rounding.into(),
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn the_dry_run_refuses_a_number_the_write_would_refuse() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let journals = count(&world.handle, "journal_entry").await?;
    let long = format!("INV-{}", "1".repeat(37));
    let mut body = Value::Null;
    for number in [long.as_str(), "INV 2024 0001", "/INV/1", "inv/2024/0001"] {
        let invoices = [one_hundred("invoice_1", number, "2024-06-01")];
        body = load_of(&world, &owner, &invoices, "40").await?;
        let preview = world
            .registry
            .call(&owner, "erp_import.preview", body.clone())
            .await?;
        refused(&preview, "invoice_1", "invoice.number_shape", "number");
    }
    // Loaded all the same, the last of them leaves no receivable in the books
    // without its invoice.
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    assert_eq!(row(&report, "invoices", "invoice_1")["outcome"], "refused");
    assert_eq!(
        row(&report, "opening", OPENING_DAY)["outcome"],
        "refused",
        "{report}"
    );
    assert_eq!(count(&world.handle, "invoice").await?, 0);
    assert_eq!(count(&world.handle, "journal_entry").await?, journals);

    // Forty characters are the most a number has.
    let invoices = [one_hundred("invoice_1", &long[..40], "2024-06-01")];
    let body = load_of(&world, &owner, &invoices, "40").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_1")["outcome"],
        "would create",
        "{preview}"
    );
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    assert_eq!(row(&report, "invoices", "invoice_1")["outcome"], "created");
    assert_eq!(row(&report, "opening", OPENING_DAY)["outcome"], "created");
    Ok(())
}

#[tokio::test]
async fn the_dry_run_refuses_a_number_that_is_not_free() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    // Twice in one file: the first keeps it.
    let twice = [
        one_hundred("invoice_1", "INV/2024/0001", "2024-06-01"),
        one_hundred("invoice_2", "INV/2024/0001", "2024-06-02"),
    ];
    let body = load_of(&world, &owner, &twice, "80").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body)
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_1")["outcome"],
        "would create"
    );
    refused(&preview, "invoice_2", "erp_import.number_twice", "number");

    // A refused invoice does not keep its number from the next one.
    let after_a_refused = [
        one_hundred("invoice_1", "INV/2024/0001", "2026-11-15"),
        one_hundred("invoice_2", "INV/2024/0001", "2024-06-02"),
    ];
    let body = load_of(&world, &owner, &after_a_refused, "40").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_2")["outcome"],
        "would create",
        "{preview}"
    );
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    assert_eq!(row(&report, "invoices", "invoice_2")["outcome"], "created");

    // In the books already, under another External ID. The one that holds the
    // number is left.
    let held = [
        one_hundred("invoice_2", "INV/2024/0001", "2024-06-02"),
        one_hundred("invoice_3", "INV/2024/0001", "2024-06-03"),
    ];
    let body = load_of(&world, &owner, &held, "80").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body)
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_2")["outcome"],
        "would leave"
    );
    refused(&preview, "invoice_3", "invoice.number_taken", "number");
    Ok(())
}

#[tokio::test]
async fn the_dry_run_refuses_a_payment_dated_after_today() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let paid = [one_hundred("invoice_1", "INV/2026/0001", "2026-11-01")];
    let body = load_of(&world, &owner, &paid, "40").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body)
        .await?;
    refused(
        &preview,
        "invoice_1",
        "invoice.paid_in_the_future",
        "paidOn",
    );

    // The same day with nothing paid, and today part paid, are both written.
    let written = [
        one_hundred("invoice_1", "INV/2026/0001", "2026-11-01").replace(",120,40,", ",120,120,"),
        one_hundred("invoice_2", "INV/2026/0002", "2026-10-31"),
    ];
    let body = load_of(&world, &owner, &written, "160").await?;
    world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    for id in ["invoice_1", "invoice_2"] {
        assert_eq!(
            row(&report, "invoices", id)["outcome"],
            "created",
            "{report}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_dry_run_adds_the_lines_up_as_the_write_does() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    // 100 and 20 per cent is 120 when the price leaves the tax out.
    let left_out = [one_hundred("invoice_1", "INV/2024/0001", "2024-06-01")];
    // Two lines of 1.05 and 10 per cent: 2.32 rounded line by line, 2.31
    // rounded once.
    let by_line = [
        "invoice_2,INV/2024/0002,partner_acme,2024-06-02,2024-07-02,TRY,2.32,2.32,posted,out_invoice,product_bolt,BOLT,1,1.05,10".to_string(),
        ",,,,,,,,,,product_bolt,BOLT,1,1.05,10".to_string(),
    ];

    policy(&owner, true, "line").await?;
    let body = load_of(&world, &owner, &left_out, "40").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body)
        .await?;
    let code = "invoice.lines_do_not_add_up";
    refused(&preview, "invoice_1", code, "total");
    // A total that already is the price is the one this workspace writes.
    let included = [left_out[0].replace(",120,40,", ",100,40,")];
    let body = load_of(&world, &owner, &included, "40").await?;
    world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    assert_eq!(
        row(&report, "invoices", "invoice_1")["outcome"],
        "created",
        "{report}"
    );

    policy(&owner, false, "total").await?;
    let body = load_of(&world, &owner, &by_line, "2.32").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body)
        .await?;
    refused(&preview, "invoice_2", code, "total");
    let once = [by_line[0].replace("2.32", "2.31"), by_line[1].clone()];
    let body = load_of(&world, &owner, &once, "2.31").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body)
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_2")["outcome"],
        "would create",
        "{preview}"
    );

    policy(&owner, false, "line").await?;
    let body = load_of(&world, &owner, &once, "2.31").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body)
        .await?;
    refused(&preview, "invoice_2", code, "total");
    Ok(())
}

#[tokio::test]
async fn the_dry_run_refuses_an_invoice_to_a_supplier_the_load_would_create() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let supply = [one_hundred("invoice_1", "INV/2024/0001", "2024-06-01")
        .replace("partner_acme", "partner_bolt")];
    let body = load_of(&world, &owner, &supply, "40").await?;
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "partners", "partner_bolt")["outcome"],
        "would create"
    );
    refused(&preview, "invoice_1", "invoice.not_a_customer", "partner");
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    assert_eq!(
        row(&report, "partners", "partner_bolt")["outcome"],
        "created"
    );
    let invoice = row(&report, "invoices", "invoice_1");
    assert_eq!(invoice["outcome"], "refused", "{report}");
    assert_eq!(invoice["code"], "invoice.not_a_customer", "{report}");
    assert_eq!(invoice["field"], "partner", "{report}");
    assert_eq!(count(&world.handle, "invoice").await?, 0);
    Ok(())
}

#[tokio::test]
async fn a_both_partner_the_load_would_create_stays_accepted() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let partners = "\
External ID,Name,Tax ID,Email,Phone,Street,City,Customer,Supplier,Related Company/External ID
partner_both,Both,,,,,,yes,yes,
";
    let partners = world
        .hold(
            &owner,
            "partners-both.csv",
            partners.as_bytes().to_vec(),
            "text/csv",
        )
        .await?;
    let products = world.attach(&owner, "products.csv").await?;
    let row_text = one_hundred("invoice_1", "INV/2024/0001", "2024-06-01")
        .replace("partner_acme", "partner_both");
    let invoices = format!("{HEADING}\n{row_text}\n");
    let invoices = world
        .hold(
            &owner,
            "invoices-both.csv",
            invoices.into_bytes(),
            "text/csv",
        )
        .await?;
    let body = json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "products", "file": products},
            {"role": "invoices", "file": invoices},
        ]
    });
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_1")["outcome"],
        "would create",
        "{preview}"
    );
    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    assert_eq!(
        row(&report, "partners", "partner_both")["outcome"],
        "created",
        "{report}"
    );
    assert_eq!(
        row(&report, "invoices", "invoice_1")["outcome"],
        "created",
        "{report}"
    );
    Ok(())
}

#[tokio::test]
async fn an_existing_partner_keeps_its_stored_kind_when_the_file_changes_it() -> Result<()> {
    let world = World::new().await?;
    let owner = world.owner().await?;
    let partners = world.attach(&owner, "partners.csv").await?;
    let products = world.attach(&owner, "products.csv").await?;
    let first = json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "products", "file": products},
        ]
    });
    world
        .registry
        .call(&owner, "erp_import.preview", first.clone())
        .await?;
    let report = world
        .registry
        .call(&owner, "erp_import.commit", first)
        .await?;
    assert_eq!(
        row(&report, "partners", "partner_acme")["outcome"],
        "created"
    );
    assert_eq!(
        row(&report, "partners", "partner_bolt")["outcome"],
        "created"
    );

    let changed = std::fs::read_to_string(fixture("partners.csv"))
        .expect("partners")
        .replace(
            "partner_acme,Acme,1234567890,,,,,yes,no,",
            "partner_acme,Acme,1234567890,,,,,no,yes,",
        )
        .replace(
            "partner_bolt,Bolt,10000000146,,,,,no,yes,",
            "partner_bolt,Bolt,10000000146,,,,,yes,no,",
        );
    let partners = world
        .hold(
            &owner,
            "partners-changed.csv",
            changed.into_bytes(),
            "text/csv",
        )
        .await?;
    let invoices = [
        one_hundred("invoice_1", "INV/2024/0001", "2024-06-01"),
        one_hundred("invoice_2", "INV/2024/0002", "2024-06-02")
            .replace("partner_acme", "partner_bolt"),
    ];
    let invoices = format!("{HEADING}\n{}\n", invoices.join("\n"));
    let invoices = world
        .hold(
            &owner,
            "invoices-changed.csv",
            invoices.into_bytes(),
            "text/csv",
        )
        .await?;
    let body = json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "invoices", "file": invoices},
        ]
    });
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    for id in ["partner_acme", "partner_bolt"] {
        assert_eq!(
            row(&preview, "partners", id)["outcome"],
            "would refuse",
            "{preview}"
        );
        assert_eq!(
            row(&preview, "partners", id)["code"],
            "erp_import.disagrees"
        );
    }
    assert_eq!(
        row(&preview, "invoices", "invoice_1")["outcome"],
        "would create",
        "{preview}"
    );
    let refused_row = row(&preview, "invoices", "invoice_2");
    assert_eq!(refused_row["outcome"], "would refuse", "{preview}");
    assert_eq!(refused_row["code"], "invoice.not_a_customer", "{preview}");
    assert_eq!(refused_row["field"], "partner", "{preview}");

    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    for id in ["partner_acme", "partner_bolt"] {
        assert_eq!(
            row(&report, "partners", id)["outcome"],
            "refused",
            "{report}"
        );
    }
    assert_eq!(
        row(&report, "invoices", "invoice_1")["outcome"],
        "created",
        "{report}"
    );
    let refused_row = row(&report, "invoices", "invoice_2");
    assert_eq!(refused_row["outcome"], "refused", "{report}");
    assert_eq!(refused_row["code"], "invoice.not_a_customer", "{report}");
    assert_eq!(refused_row["field"], "partner", "{report}");
    Ok(())
}
