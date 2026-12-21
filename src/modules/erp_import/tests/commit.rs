//! Committing the sample export, then loading it again.

use std::path::Path;

use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;
use xlarge_platform::test_support::deadline;

const RENAMED: &str = "\
External ID,Name,Tax ID,Email,Phone,Street,City,Customer,Supplier,Related Company/External ID
partner_acme,Renamed,1234567890,,,,,yes,no,
partner_new,Cedar,1000000000,,,,,yes,no,
";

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
        registry.add(xlarge_platform::actions::definitions())?;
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

fn files(partners: &str, products: &str, accounts: &str) -> Value {
    json!({
        "files": [
            {"role": "partners", "file": partners},
            {"role": "products", "file": products},
            {"role": "accounts", "file": accounts},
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

async fn fingerprint(handle: &Handle, kind: &str, external_id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE fingerprint FROM ONLY erp_import_link
             WHERE kind = $kind AND external_id = $external_id",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("action.bad_output"))
}

async fn column(handle: &Handle, table: &str, id: &str, column: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE {column} FROM type::record('{table}', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("action.bad_output"))
}

async fn account_name(handle: &Handle, code: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE name FROM ONLY account WHERE code = $code")
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::internal("action.bad_output"))
}

// turkish-on-purpose: the chart this product sows calls 120 by this name, and a load must not rename it.
const SOWN_RECEIVABLE: &str = "Alıcılar";

fn quiet(report: &Value) {
    let text = report.to_string();
    assert!(!text.contains("would "), "{text}");
    assert!(!text.contains("Acme"), "{text}");
    assert!(!text.contains("Bolt"), "{text}");
    assert!(!text.contains("1234567890"), "{text}");
    assert!(!text.contains("10000000146"), "{text}");
    assert!(!text.contains("not-an-email"), "{text}");
    assert!(!text.contains("Renamed"), "{text}");
    assert!(!text.contains("Cedar"), "{text}");
}

#[tokio::test]
async fn a_commit_leaves_a_second_load_and_refuses_a_disagreement() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let partners = world.attach(&owner, "partners.csv").await?;
    let products = world.attach(&owner, "products.csv").await?;
    let accounts = world.attach(&owner, "accounts.csv").await?;
    let body = files(&partners, &products, &accounts);
    let accounts_before = count(&world.handle, "account").await?;
    let journals = count(&world.handle, "journal_entry").await?;
    let attachments = count(&world.handle, "attachment").await?;

    let manager = world.as_("manager").await?;
    let refused = world
        .registry
        .call(&manager, "erp_import.commit", body.clone())
        .await
        .expect_err("a manager is not the owner");
    assert_eq!(refused.code, "action.not_allowed");

    let manager_id = identity::get_user(&world.handle, "manager@acme.test")
        .await?
        .id;
    world
        .registry
        .call(
            &owner,
            "identity.give",
            json!({ "id": manager_id, "permission": "erp_import.load" }),
        )
        .await?;
    let manager = world.as_("manager").await?;
    let refused = world
        .registry
        .call(&manager, "erp_import.commit", body.clone())
        .await
        .expect_err("an added permission does not make a manager the owner");
    assert_eq!(refused.code, "erp_import.owner_only");

    world
        .registry
        .call(&owner, "identity.delegate", json!({ "id": manager_id }))
        .await?;
    let manager = world.as_("manager").await?;
    assert!(manager.principal().delegation.is_some());
    let refused = world
        .registry
        .call(&manager, "erp_import.commit", body.clone())
        .await
        .expect_err("a delegation is not the owner");
    assert_eq!(refused.code, "erp_import.not_while_delegated");
    assert_eq!(count(&world.handle, "partner").await?, 0);
    assert_eq!(count(&world.handle, "erp_import_link").await?, 0);
    assert_eq!(count(&world.handle, "erp_import_preview").await?, 0);

    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "partners", "partner_acme")["outcome"],
        "would create"
    );
    assert_eq!(
        row(&preview, "accounts", "120.01")["outcome"],
        "would create"
    );

    let report = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await?;
    quiet(&report);
    assert_eq!(
        row(&report, "partners", "partner_acme")["outcome"],
        "created"
    );
    assert_eq!(
        row(&report, "partners", "partner_bolt")["outcome"],
        "created"
    );
    assert_eq!(
        row(&report, "partners", "partner_bad")["code"],
        "partners.not_a_tax_number"
    );
    assert_eq!(
        row(&report, "partners", "partner_ada")["outcome"],
        "skipped"
    );
    assert_eq!(
        row(&report, "products", "product_bolt")["outcome"],
        "created"
    );
    assert_eq!(
        row(&report, "products", "product_service")["code"],
        "erp_import.no_sku"
    );
    assert_eq!(
        row(&report, "products", "product_copy")["code"],
        "products.barcode_taken"
    );
    assert_eq!(row(&report, "accounts", "120")["outcome"], "left");
    assert_eq!(
        row(&report, "accounts", "120")["detail"],
        "Trade receivables"
    );
    assert_eq!(row(&report, "accounts", "120.01")["outcome"], "created");
    assert_eq!(
        row(&report, "accounts", "131200")["code"],
        "accounting.bad_code"
    );
    assert_eq!(row(&report, "accounts", "199")["outcome"], "skipped");
    assert_eq!(count(&world.handle, "partner").await?, 2);
    assert_eq!(count(&world.handle, "product").await?, 1);
    assert_eq!(count(&world.handle, "account").await?, accounts_before + 1);
    assert_eq!(count(&world.handle, "erp_import_link").await?, 6);
    assert_eq!(count(&world.handle, "journal_entry").await?, journals);
    assert_eq!(count(&world.handle, "attachment").await?, attachments);
    assert_eq!(count(&world.handle, "erp_import_preview").await?, 3);

    let acme = record_id(&world.handle, "partner", "partner_acme").await?;
    assert_eq!(
        column(&world.handle, "partner", &acme, "name").await?,
        "Acme"
    );
    assert_eq!(
        column(&world.handle, "partner", &acme, "kind").await?,
        "customer"
    );
    assert_eq!(
        column(&world.handle, "partner", &acme, "tax_number").await?,
        "1234567890"
    );
    let bolt = record_id(&world.handle, "partner", "partner_bolt").await?;
    assert_eq!(
        column(&world.handle, "partner", &bolt, "kind").await?,
        "supplier"
    );
    let product = record_id(&world.handle, "product", "product_bolt").await?;
    assert_eq!(
        column(&world.handle, "product", &product, "sku").await?,
        "BOLT"
    );
    assert_eq!(account_name(&world.handle, "120").await?, SOWN_RECEIVABLE);
    assert_eq!(
        account_name(&world.handle, "120.01").await?,
        "Acme receivable"
    );
    let mark = fingerprint(&world.handle, "partner", "partner_acme").await?;
    assert_eq!(mark.len(), 64);
    assert!(mark.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!mark.contains("Acme"));

    let again = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(
        row(&again, "partners", "partner_acme")["outcome"],
        "would leave"
    );
    assert_eq!(
        row(&again, "products", "product_bolt")["outcome"],
        "would leave"
    );
    assert_eq!(row(&again, "accounts", "120.01")["outcome"], "would leave");
    assert_eq!(
        row(&again, "accounts", "120")["detail"],
        "Trade receivables"
    );

    let second = world
        .registry
        .call(&owner, "erp_import.commit", body.clone())
        .await?;
    quiet(&second);
    assert_eq!(row(&second, "partners", "partner_acme")["outcome"], "left");
    assert_eq!(row(&second, "products", "product_bolt")["outcome"], "left");
    assert_eq!(row(&second, "accounts", "120.01")["outcome"], "left");
    assert_eq!(count(&world.handle, "partner").await?, 2);
    assert_eq!(count(&world.handle, "product").await?, 1);
    assert_eq!(count(&world.handle, "account").await?, accounts_before + 1);
    assert_eq!(count(&world.handle, "erp_import_link").await?, 6);
    assert_eq!(
        column(&world.handle, "partner", &acme, "name").await?,
        "Acme"
    );

    let renamed = world
        .hold(&owner, "partners-renamed.csv", RENAMED.as_bytes().to_vec())
        .await?;
    let changed = json!({ "files": [{ "role": "partners", "file": renamed }] });
    let refused = world
        .registry
        .call(&owner, "erp_import.commit", changed.clone())
        .await
        .expect_err("a file that was not dry-run");
    assert_eq!(refused.code, "erp_import.dry_run_required");
    assert_eq!(count(&world.handle, "partner").await?, 2);
    assert_eq!(
        column(&world.handle, "partner", &acme, "name").await?,
        "Acme"
    );

    let looked = world
        .registry
        .call(&owner, "erp_import.preview", changed.clone())
        .await?;
    assert_eq!(
        row(&looked, "partners", "partner_acme")["outcome"],
        "would refuse"
    );
    assert_eq!(
        row(&looked, "partners", "partner_acme")["code"],
        "erp_import.disagrees"
    );
    assert_eq!(
        row(&looked, "partners", "partner_new")["outcome"],
        "would create"
    );
    let loaded = world
        .registry
        .call(&owner, "erp_import.commit", changed)
        .await?;
    quiet(&loaded);
    assert_eq!(
        row(&loaded, "partners", "partner_acme")["outcome"],
        "refused"
    );
    assert_eq!(
        row(&loaded, "partners", "partner_acme")["code"],
        "erp_import.disagrees"
    );
    assert_eq!(
        row(&loaded, "partners", "partner_new")["outcome"],
        "created"
    );
    assert_eq!(count(&world.handle, "partner").await?, 3);
    assert_eq!(count(&world.handle, "erp_import_link").await?, 7);
    assert_eq!(
        column(&world.handle, "partner", &acme, "name").await?,
        "Acme"
    );
    let cedar = record_id(&world.handle, "partner", "partner_new").await?;
    assert_eq!(
        column(&world.handle, "partner", &cedar, "name").await?,
        "Cedar"
    );
    assert_eq!(account_name(&world.handle, "120").await?, SOWN_RECEIVABLE);
    assert_eq!(count(&world.handle, "journal_entry").await?, journals);
    Ok(())
}

/// The partners file the cut-off and measuring tests load: `rows` new partners.
fn many_partners(rows: usize) -> Vec<u8> {
    let mut csv = String::from(
        "External ID,Name,Tax ID,Email,Phone,Street,City,Customer,Supplier,Related Company/External ID\n",
    );
    for n in 0..rows {
        csv.push_str(&format!("partner_{n:05},Partner {n},,,,,,yes,no,\n"));
    }
    csv.into_bytes()
}

async fn linked_partners(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE external_id FROM erp_import_link WHERE kind = 'partner'")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The door drops a request at its time limit, and a long load is dropped
/// part way. What it had already made must be in the report the screen reads
/// back, not the dry run's "would create".
#[tokio::test]
async fn a_commit_cut_off_part_way_reports_what_it_had_made() -> Result<()> {
    const ROWS: usize = 200;
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let partners = world
        .hold(&owner, "partners.csv", many_partners(ROWS))
        .await?;
    let body = json!({ "files": [{ "role": "partners", "file": partners }] });
    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    assert_eq!(
        row(&preview, "partners", "partner_00000")["outcome"],
        "would create"
    );

    let mut commit = Box::pin(world.registry.call(&owner, "erp_import.commit", body));
    let slice = deadline(5);
    let waited = std::time::Instant::now();
    // Two partners linked: the first one has settled, whatever the second is doing.
    while linked_partners(&world.handle).await?.len() < 2 {
        assert!(
            tokio::time::timeout(slice, &mut commit).await.is_err(),
            "the commit ended before it was cut off"
        );
        assert!(
            waited.elapsed() < xlarge_platform::db::TEST_BUDGET,
            "the commit linked no partner in time"
        );
    }
    // What the door does at its limit: the request's future is dropped.
    drop(commit);

    let made = linked_partners(&world.handle).await?;
    assert!(made.len() < ROWS, "the cut came after the last row");
    let report = world
        .registry
        .call(&owner, "erp_import.report", json!({}))
        .await?;
    let reported: Vec<String> = report["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter(|row| row["outcome"] == "created")
                .filter_map(|row| row["externalId"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    for external_id in &reported {
        assert!(
            made.contains(external_id),
            "{external_id} reported, not made"
        );
    }
    // The cut may fall between the last link and its report row, never earlier.
    assert!(
        reported.len() + 1 >= made.len(),
        "made {made:?}, the report says created only {reported:?}"
    );
    Ok(())
}

/// How long the door's 30 s must cover: a commit of the largest file a load
/// reads, 10,000 rows. Run it in a release build:
/// `cargo test --release -p xlarge-module-erp-import --test it ten_thousand -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement, not a check; run it in a release build"]
async fn ten_thousand_partners_measured() -> Result<()> {
    const ROWS: usize = 10_000;
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let partners = world
        .hold(&owner, "partners.csv", many_partners(ROWS))
        .await?;
    let body = json!({ "files": [{ "role": "partners", "file": partners }] });
    let started = std::time::Instant::now();
    world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    let previewed = started.elapsed();
    let started = std::time::Instant::now();
    world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    let committed = started.elapsed();
    assert_eq!(linked_partners(&world.handle).await?.len(), ROWS);
    println!("{ROWS} partners: dry run {previewed:?}, commit {committed:?}");
    Ok(())
}

/// A code is the text the file wrote. A leading or a
/// trailing zero survives in a code, a tax number, a barcode, a SKU and a
/// phone; only a number column is read as a number.
#[tokio::test]
async fn a_text_column_stays_text() -> Result<()> {
    let world = World::new().await?;
    let owner = world.as_("owner").await?;
    let partners_csv = "\
External ID,Name,Tax ID,Email,Phone,Street,City,Customer,Supplier,Related Company/External ID
partner_leading,Leading,0123456789,,05321234567,,,yes,no,
";
    let products_csv = "\
External ID,Internal Reference,Name,Barcode,Product Type,Unit of Measure,HS Code
product_leading,0042,Leading,0012345678905,Consumable,Units,010121000000
";
    let accounts_csv = "\
Code,Account Name,Type
120.00,Account 120.00,Receivable
120.10,Account 120.10,Receivable
120.001,Account 120.001,Receivable
";
    let partners = world
        .hold(
            &owner,
            "partners-leading.csv",
            partners_csv.as_bytes().to_vec(),
        )
        .await?;
    let products = world
        .hold(
            &owner,
            "products-leading.csv",
            products_csv.as_bytes().to_vec(),
        )
        .await?;
    let accounts = world
        .hold(
            &owner,
            "accounts-leading.csv",
            accounts_csv.as_bytes().to_vec(),
        )
        .await?;
    let body = files(&partners, &products, &accounts);

    let preview = world
        .registry
        .call(&owner, "erp_import.preview", body.clone())
        .await?;
    for (role, external_id) in [
        ("partners", "partner_leading"),
        ("products", "product_leading"),
        ("accounts", "120.00"),
        ("accounts", "120.10"),
        ("accounts", "120.001"),
    ] {
        assert_eq!(
            row(&preview, role, external_id)["outcome"],
            "would create",
            "{role} {external_id}: {preview}"
        );
    }

    let report = world
        .registry
        .call(&owner, "erp_import.commit", body)
        .await?;
    for (role, external_id) in [
        ("partners", "partner_leading"),
        ("products", "product_leading"),
        ("accounts", "120.00"),
        ("accounts", "120.10"),
        ("accounts", "120.001"),
    ] {
        assert_eq!(
            row(&report, role, external_id)["outcome"],
            "created",
            "{role} {external_id}: {report}"
        );
    }

    let partner = record_id(&world.handle, "partner", "partner_leading").await?;
    assert_eq!(
        column(&world.handle, "partner", &partner, "tax_number").await?,
        "0123456789"
    );
    assert_eq!(
        column(&world.handle, "partner", &partner, "phone").await?,
        "+905321234567"
    );
    let product = record_id(&world.handle, "product", "product_leading").await?;
    assert_eq!(
        column(&world.handle, "product", &product, "sku").await?,
        "0042"
    );
    assert_eq!(
        column(&world.handle, "product", &product, "barcode").await?,
        "0012345678905"
    );
    assert_eq!(
        column(&world.handle, "product", &product, "customs_code").await?,
        "010121000000"
    );
    assert_eq!(
        account_name(&world.handle, "120.00").await?,
        "Account 120.00"
    );
    assert_eq!(
        account_name(&world.handle, "120.10").await?,
        "Account 120.10"
    );
    assert_eq!(
        account_name(&world.handle, "120.001").await?,
        "Account 120.001"
    );
    Ok(())
}
