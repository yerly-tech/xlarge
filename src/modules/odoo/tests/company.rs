//! A dry run belongs to the company it was made in.

use std::io::{Cursor, Write};
use std::path::Path;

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
        xlarge_module_odoo::migrate(&handle).await?;
        xlarge_platform::entitlement::grant(&db, "acme", "odoo", Some("for a test".into()), None)
            .await?;
        let owner = identity::create_user(
            &handle,
            NewUser {
                email: "owner@acme.test".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        identity::add_company(
            &handle,
            None,
            &owner.id,
            &["the".to_string()],
            Some("the"),
            "south",
            "South",
        )
        .await?;
        let mut registry = Registry::new();
        registry.add(xlarge_platform::actions::definitions())?;
        registry.add(xlarge_module_odoo::actions::definitions())?;
        Ok(Self {
            db,
            handle,
            registry,
            store: Store::in_memory(),
        })
    }

    /// The owner, working in `company`. The owner is in `the` and `south`.
    async fn owner_in(&self, company: &str) -> Result<Ctx> {
        let grant =
            identity::sign_in(&self.handle, "owner@acme.test", "a long enough password").await?;
        let ctx = Ctx::open(&self.db, &self.store, "acme", &grant.token).await?;
        let session = ctx.principal().session.clone().expect("a session");
        identity::set_current_company(&self.handle, &session, &ctx.principal().user, company)
            .await?;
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
        .join("../../apps/server/tests/fixtures/odoo")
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

/// The companies of the rows of a table, in order.
async fn companies(handle: &Handle, table: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company) FROM {table} ORDER BY company"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[tokio::test]
async fn a_dry_run_is_loaded_only_in_the_company_it_was_made_in() -> Result<()> {
    let world = World::new().await?;
    let the = world.owner_in("the").await?;
    let partners = world.attach(&the, "partners.csv").await?;
    let products = world.attach(&the, "products.csv").await?;
    let accounts = world.attach(&the, "accounts.csv").await?;
    let invoices = world.attach(&the, "invoices.csv").await?;
    let opening = world.attach(&the, "opening.csv").await?;
    let pdf = std::fs::read(fixture("pdfs/invoice_1.pdf")).expect("the sample pdf");
    let pdfs = world
        .hold(
            &the,
            "invoices.zip",
            pdf_zip(&[("pdfs/invoice_1.pdf", &pdf)]),
            "application/zip",
        )
        .await?;
    let body = files(
        &partners,
        &products,
        &accounts,
        &invoices,
        &pdfs,
        &opening,
        "2026-01-31",
    );
    let journals_before = count(&world.handle, "journal_entry").await?;
    let preview = world
        .registry
        .call(&the, "odoo.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_1")["outcome"],
        "would create"
    );

    // The owner switches to south. The dry run made in `the` is not south's.
    let south = world.owner_in("south").await?;
    let listed = world
        .registry
        .call(&south, "odoo.report", json!({}))
        .await?;
    assert_eq!(
        listed["rows"],
        json!([]),
        "south lists the's dry run: {listed}"
    );
    let empty = world.registry.call(&south, "odoo.commit", json!({})).await;
    assert!(
        empty.is_err(),
        "an empty commit in south loaded the's dry run: {empty:?}"
    );
    let named = world
        .registry
        .call(&south, "odoo.commit", body.clone())
        .await
        .expect_err("south never dry-ran these files");
    assert_eq!(named.code, "odoo.dry_run_required", "{named:?}");
    assert_eq!(count(&world.handle, "invoice").await?, 0);
    assert_eq!(
        count(&world.handle, "journal_entry").await?,
        journals_before
    );
    assert_eq!(count(&world.handle, "odoo_link").await?, 0);

    // Back in `the`, its own dry run is still there and loads there.
    let the = world.owner_in("the").await?;
    let listed = world.registry.call(&the, "odoo.report", json!({})).await?;
    assert!(
        listed["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["externalId"] == "invoice_1")),
        "{listed}"
    );
    let report = world.registry.call(&the, "odoo.commit", json!({})).await?;
    assert_eq!(row(&report, "invoices", "invoice_1")["outcome"], "created");
    assert_eq!(row(&report, "opening", "2026-01-31")["outcome"], "created");
    assert_eq!(companies(&world.handle, "invoice").await?, ["the"]);
    assert_eq!(
        companies(&world.handle, "journal_entry").await?,
        ["the", "the"],
        "one VUK entry and its TFRS/IFRS mirror, both the's"
    );
    Ok(())
}

#[tokio::test]
async fn a_number_is_free_in_a_company_that_does_not_hold_it() -> Result<()> {
    let world = World::new().await?;
    let the = world.owner_in("the").await?;
    let sample = std::fs::read_to_string(fixture("invoices.csv")).expect("the sample invoices");
    let load = async |ctx: &Ctx, invoices: String| -> Result<Value> {
        let invoices = invoices.into_bytes();
        Ok(json!({
            "files": [
                {"role": "partners", "file": world.attach(ctx, "partners.csv").await?},
                {"role": "products", "file": world.attach(ctx, "products.csv").await?},
                {"role": "invoices", "file": world.hold(ctx, "invoices.csv", invoices, "text/csv").await?},
            ]
        }))
    };
    let body = load(&the, sample.clone()).await?;
    world
        .registry
        .call(&the, "odoo.preview", body.clone())
        .await?;
    let report = world.registry.call(&the, "odoo.commit", body).await?;
    assert_eq!(row(&report, "invoices", "invoice_1")["outcome"], "created");

    // INV/2024/0001 again, under another External ID.
    let other = sample.replace("invoice_1,", "invoice_9,");
    let body = load(&the, other.clone()).await?;
    let preview = world.registry.call(&the, "odoo.preview", body).await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_9")["outcome"],
        "would refuse",
        "{preview}"
    );
    assert_eq!(
        row(&preview, "invoices", "invoice_9")["code"],
        "invoice.number_taken"
    );

    let south = world.owner_in("south").await?;
    let body = load(&south, other).await?;
    let preview = world
        .registry
        .call(&south, "odoo.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "invoices", "invoice_9")["outcome"],
        "would create",
        "{preview}"
    );
    let report = world.registry.call(&south, "odoo.commit", body).await?;
    assert_eq!(row(&report, "invoices", "invoice_9")["outcome"], "created");
    assert_eq!(companies(&world.handle, "invoice").await?, ["south", "the"]);
    Ok(())
}
