//! Open customer invoices from the sample export, then the same files again.

use std::io::{Cursor, Write};
use std::path::Path;

use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::model::{Issuing, NewInvoice, NewLine};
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
