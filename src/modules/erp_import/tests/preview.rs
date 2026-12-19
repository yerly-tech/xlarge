//! The dry run of the sample export: every named row, and nothing written.

use std::path::Path;

use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    registry: Registry,
    store: Store,
}

impl World {
    async fn new() -> Result<Self> {
        let db = Db::in_memory().await?;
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
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_accounting::migrate(&handle).await?;
        xlarge_module_accounting::ledger::seed(&handle).await?;
        xlarge_module_erp_import::migrate(&handle).await?;
        for module in ["uom", "products", "accounting", "erp_import"] {
            xlarge_platform::entitlement::grant(
                &db,
                "acme",
                module,
                Some("for a test".into()),
                None,
            )
            .await?;
        }
        for (email, role) in [
            ("owner@acme.test", Role::Owner),
            ("manager@acme.test", Role::Manager),
        ] {
            identity::create_user(
                &handle,
                NewUser {
                    email: email.into(),
                    name: format!("{role:?}"),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?;
        }
        let mut registry = Registry::new();
        registry.add(xlarge_module_erp_import::actions::definitions())?;
        Ok(Self {
            db,
            handle,
            registry,
            store: Store::in_memory(),
        })
    }

    async fn as_(&self, who: &str) -> Result<Ctx> {
        let grant = identity::sign_in(
            &self.handle,
            &format!("{who}@acme.test"),
            "a long enough password",
        )
        .await?;
        Ctx::open(&self.db, &self.store, "acme", &grant.token).await
    }

    async fn attach(&self, ctx: &Ctx, name: &str) -> Result<String> {
        let bytes = std::fs::read(fixture(name)).map_err(|err| {
            AppError::internal("action.bad_output").with("file", format!("{name}: {err}"))
        })?;
        self.hold(ctx, name, bytes).await
    }

    async fn hold(&self, ctx: &Ctx, name: &str, bytes: Vec<u8>) -> Result<String> {
        Ok(files::attach(
            ctx.handle(),
            ctx.files(),
            ctx.tenant(),
            &ctx.principal().user,
            NewAttachment {
                name,
                content_type: "text/csv",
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

#[tokio::test]
async fn a_dry_run_names_every_row_and_writes_nothing() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let partners = world.attach(&owner, "partners.csv").await?;
    let products = world.attach(&owner, "products.csv").await?;
    let accounts = world.attach(&owner, "accounts.csv").await?;
    let before = (
        count(&world.handle, "partner").await?,
        count(&world.handle, "product").await?,
        count(&world.handle, "account").await?,
        count(&world.handle, "journal_entry").await?,
        count(&world.handle, "attachment").await?,
        count(&world.handle, "erp_import_link").await?,
    );
    let manager = world.as_("manager").await?;
    let refused = world
        .registry
        .call(
            &manager,
            "erp_import.preview",
            json!({
                "files": [
                    {"role": "partners", "file": partners},
                    {"role": "products", "file": products},
                    {"role": "accounts", "file": accounts},
                ]
            }),
        )
        .await
        .expect_err("a manager is not the owner");
    assert_eq!(refused.code, "action.not_allowed");

    let report = world
        .registry
        .call(
            &owner,
            "erp_import.preview",
            json!({
                "files": [
                    {"role": "partners", "file": partners},
                    {"role": "products", "file": products},
                    {"role": "accounts", "file": accounts},
                ]
            }),
        )
        .await?;
    assert!(
        report["unmapped"]
            .as_array()
            .is_some_and(|rows| rows.is_empty()),
        "every column of the sample is mapped: {report}"
    );
    assert_eq!(
        row(&report, "partners", "partner_acme")["outcome"],
        "would create"
    );
    assert_eq!(
        row(&report, "partners", "partner_bolt")["outcome"],
        "would create"
    );
    assert_eq!(
        report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["role"] == "partners" && row["code"] == "erp_import.no_external_id")
            .map(|row| row["outcome"].as_str()),
        Some(Some("would refuse"))
    );
    assert_eq!(
        row(&report, "partners", "partner_bad")["outcome"],
        "would refuse"
    );
    assert_eq!(
        row(&report, "partners", "partner_bad")["code"],
        "partners.not_a_tax_number"
    );
    assert_eq!(
        row(&report, "partners", "partner_ada")["outcome"],
        "would skip"
    );
    assert_eq!(
        row(&report, "partners", "partner_ada")["code"],
        "erp_import.child_contact"
    );
    assert_eq!(
        row(&report, "partners", "partner_mail")["outcome"],
        "would refuse"
    );
    assert_eq!(
        row(&report, "partners", "partner_mail")["code"],
        "field.not_an_email"
    );
    assert_eq!(
        row(&report, "products", "product_bolt")["outcome"],
        "would create"
    );
    assert_eq!(
        row(&report, "products", "product_service")["code"],
        "erp_import.no_sku"
    );
    assert_eq!(
        row(&report, "products", "product_dozen")["code"],
        "erp_import.unknown_unit"
    );
    assert_eq!(
        row(&report, "products", "product_copy")["code"],
        "products.barcode_taken"
    );
    assert_eq!(row(&report, "accounts", "120")["outcome"], "would leave");
    assert_eq!(
        row(&report, "accounts", "120")["detail"],
        "Trade receivables"
    );
    assert_eq!(
        row(&report, "accounts", "120.01")["outcome"],
        "would create"
    );
    assert_eq!(
        row(&report, "accounts", "131200")["code"],
        "accounting.bad_code"
    );
    assert_eq!(
        row(&report, "accounts", "900")["code"],
        "erp_import.off_balance"
    );
    assert_eq!(row(&report, "accounts", "199")["outcome"], "would skip");
    assert_eq!(
        row(&report, "accounts", "199")["code"],
        "erp_import.deprecated"
    );

    let after = (
        count(&world.handle, "partner").await?,
        count(&world.handle, "product").await?,
        count(&world.handle, "account").await?,
        count(&world.handle, "journal_entry").await?,
        count(&world.handle, "attachment").await?,
        count(&world.handle, "erp_import_link").await?,
    );
    assert_eq!(before, after, "the dry run writes none of those");
    assert_eq!(count(&world.handle, "erp_import_preview").await?, 3);
    Ok(())
}

/// Row 10,001, a second sheet and `01/03/2026` are refused before a plan,
/// so nothing is created and the file is not a dry run a commit could apply.
/// A manager is refused before either call reads the file.
#[tokio::test]
async fn a_huge_file_a_second_sheet_and_a_slash_date_write_nothing() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let mut many = String::from("Name\n");
    for index in 1..=10_001 {
        many.push_str(&format!("r{index}\n"));
    }
    let huge = world.hold(&owner, "many.csv", many.into_bytes()).await?;
    let sheets = world
        .hold(&owner, "two.xlsx", crate::book::xlsx_two_sheets())
        .await?;
    let slash = world
        .hold(&owner, "days.csv", b"Day\n01/03/2026\n".to_vec())
        .await?;
    let before = books(&world.handle).await?;

    let manager = world.as_("manager").await?;
    for action in ["erp_import.preview", "erp_import.commit"] {
        let refused = world
            .registry
            .call(
                &manager,
                action,
                json!({ "files": [{ "role": "partners", "file": huge }] }),
            )
            .await
            .expect_err("a manager is not the owner");
        assert_eq!(refused.code, "action.not_allowed");
    }
    assert_eq!(books(&world.handle).await?, before);

    for (file, code) in [
        (huge, "erp_import.too_many_rows"),
        (sheets, "erp_import.second_sheet"),
        (slash, "erp_import.ambiguous_date"),
    ] {
        let body = json!({ "files": [{ "role": "partners", "file": file }] });
        let report = world
            .registry
            .call(&owner, "erp_import.preview", body.clone())
            .await?;
        let rows = report["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 1, "{report}");
        assert_eq!(rows[0]["outcome"], "would refuse");
        assert_eq!(rows[0]["code"], code);
        assert_eq!(books(&world.handle).await?, before, "{code} wrote");
        let refused = world
            .registry
            .call(&owner, "erp_import.commit", body)
            .await
            .expect_err("a file the dry run could not read");
        assert_eq!(refused.code, "erp_import.dry_run_required");
        assert_eq!(books(&world.handle).await?, before, "{code} committed");
    }
    Ok(())
}

async fn books(handle: &Handle) -> Result<(i64, i64, i64, i64, i64, i64)> {
    Ok((
        count(handle, "partner").await?,
        count(handle, "product").await?,
        count(handle, "account").await?,
        count(handle, "journal_entry").await?,
        count(handle, "erp_import_link").await?,
        count(handle, "erp_import_preview").await?,
    ))
}

#[tokio::test]
async fn a_failed_screen_replacement_keeps_the_previous_files_and_report() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let partners = world.attach(&owner, "partners.csv").await?;
    let preview = json!({ "partners": partners });
    world
        .registry
        .call(&owner, "erp_import.preview", preview.clone())
        .await?;
    let rows = count(&world.handle, "erp_import_report").await?;
    assert!(rows > 0);
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT refuse_screen ON TABLE erp_import_screen WHEN $event = 'CREATE'
         THEN { THROW 'refused' };",
        )
        .await?
        .check()?;
    let _refusal = world
        .registry
        .call(&owner, "erp_import.preview", preview)
        .await
        .expect_err("screen refused");
    assert_eq!(count(&world.handle, "erp_import_screen").await?, 1);
    assert_eq!(count(&world.handle, "erp_import_report").await?, rows);
    Ok(())
}

#[tokio::test]
async fn the_screen_uses_the_same_dry_run_and_commit() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let manager = world.as_("manager").await?;
    let refused = world
        .registry
        .call(&manager, "erp_import.report", json!({}))
        .await
        .expect_err("a manager is not the owner");
    assert_eq!(refused.code, "action.not_allowed");

    let early = world
        .registry
        .call(&owner, "erp_import.commit", json!({}))
        .await
        .expect_err("nothing has been dry-run");
    assert_eq!(early.code, "field.required");
    assert_eq!(early.field.as_deref(), Some("files"));

    let partners = world.attach(&owner, "partners.csv").await?;
    let before = count(&world.handle, "partner").await?;
    let report = world
        .registry
        .call(
            &owner,
            "erp_import.preview",
            json!({ "partners": partners }),
        )
        .await?;
    assert_eq!(
        row(&report, "partners", "partner_acme")["outcome"],
        "would create"
    );
    assert_eq!(count(&world.handle, "partner").await?, before);
    assert_eq!(count(&world.handle, "erp_import_link").await?, 0);
    assert_eq!(count(&world.handle, "erp_import_screen").await?, 1);

    let listed = world
        .registry
        .call(&owner, "erp_import.report", json!({}))
        .await?;
    assert_eq!(
        row(&listed, "partners", "partner_acme")["outcome"],
        "create"
    );

    let committed = world
        .registry
        .call(&owner, "erp_import.commit", json!({}))
        .await?;
    assert_eq!(
        row(&committed, "partners", "partner_acme")["outcome"],
        "created"
    );
    let created = count(&world.handle, "partner").await?;
    assert!(
        created > before,
        "the empty commit wrote the dry run's partners"
    );

    let again = world
        .registry
        .call(&owner, "erp_import.commit", json!({}))
        .await?;
    assert_eq!(row(&again, "partners", "partner_acme")["outcome"], "left");
    assert_eq!(count(&world.handle, "partner").await?, created);

    let after = world
        .registry
        .call(&owner, "erp_import.report", json!({}))
        .await?;
    assert_eq!(row(&after, "partners", "partner_acme")["outcome"], "left");
    Ok(())
}
