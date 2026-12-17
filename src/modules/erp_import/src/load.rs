//! The dry run, and the commit that follows it.
//!
//! The dry run reads the files the owner already attached, says what a
//! commit would do, and writes no partner, product, account, invoice,
//! journal line or PDF. It remembers the digest of each file it could read,
//! and the day typed with an opening file. The commit writes only when
//! those same bytes and that same day are offered again, and only the rows
//! the dry run would create. A second commit of the same file leaves them.
//!
//! Accounts, partners and products are planned before invoices, whatever
//! order the files were offered in, so a row can name something this same
//! load would create. PDFs are planned after the invoices they belong to.
//! The opening entry is planned last, against those invoices.
//!
//! The screen sends one attachment id per role. An empty call is the last
//! dry run the screen kept, so a commit does not read the file a second way.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use surrealdb::types::SurrealValue;

use xlarge_module_accounting::published::OpeningLine;
use xlarge_module_accounting::published::add_account;
use xlarge_module_accounting::published::{Once, add_entry_once, posted_under};
use xlarge_module_invoice::published::bring as bring_invoice;
use xlarge_module_invoice::published::mark_e_invoice;
use xlarge_module_invoice::published::{BroughtInvoice, BroughtLine};
use xlarge_module_partners::published::Brought as BroughtPartner;
use xlarge_module_partners::published::bring as bring_partner;
use xlarge_module_products::published::Brought as BroughtProduct;
use xlarge_module_products::published::bring as bring_product;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, Attachment, NewAttachment, Retention};
use xlarge_platform::identity::Role;

use crate::plan::{
    self, AccountDraft, InvoiceDraft, PartnerDraft, PdfDraft, ProductDraft, Row, Unmapped,
};
use crate::sheet::{self, Table};

const ORDER: [&str; 6] = [
    "accounts", "partners", "products", "invoices", "pdfs", "opening",
];

/// What the caller sent. The action's own shape is `files`. The screen sends
/// one attachment id per role, and a day, because a form has no list of files.
/// An empty call is the last dry run the screen kept.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Form {
    #[serde(default)]
    files: Vec<AskedFile>,
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    partners: Option<String>,
    #[serde(default)]
    products: Option<String>,
    #[serde(default)]
    accounts: Option<String>,
    #[serde(default)]
    invoices: Option<String>,
    #[serde(default)]
    pdfs: Option<String>,
    #[serde(default)]
    opening: Option<String>,
}

struct Asked {
    files: Vec<AskedFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AskedFile {
    role: String,
    file: String,
    /// The day of an opening entry. The trial balance has no day column.
    #[serde(default)]
    day: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    rows: Vec<Row>,
    unmapped: Vec<Unmapped>,
}

struct Held {
    role: String,
    /// The attachment id, so a later commit of the same dry run can read it.
    id: String,
    name: String,
    checksum: String,
    bytes: Vec<u8>,
    table: Option<Table>,
    day: Option<String>,
}

struct Planned {
    role: String,
    name: String,
    checksum: String,
    part: std::result::Result<plan::Part, AppError>,
}

/// Only the owner, and not while a delegation is in their hand.
fn only_the_owner(ctx: &Ctx) -> Result<()> {
    if ctx.principal().delegation.is_some() {
        return Err(AppError::new("erp_import.not_while_delegated"));
    }
    if ctx.role() != Role::Owner {
        return Err(AppError::new("erp_import.owner_only"));
    }
    Ok(())
}

pub async fn preview(ctx: &Ctx, input: Value) -> Result<Value> {
    only_the_owner(ctx)?;
    let asked = asked(ctx, input).await?;
    let mut rows = Vec::new();
    let mut loaded = Vec::new();
    for file in &asked.files {
        let (attachment, bytes) = attachment(ctx, &file.file).await?;
        let table = if file.role == "pdfs" {
            None
        } else {
            match sheet::read(&attachment.name, &bytes) {
                Ok(table) => Some(table),
                Err(err) => {
                    rows.push(refused_file(&file.role, &attachment.name, err));
                    continue;
                }
            }
        };
        loaded.push(Held {
            role: file.role.clone(),
            id: file.file.clone(),
            name: attachment.name,
            checksum: attachment.checksum,
            bytes,
            table,
            day: file.day.clone(),
        });
    }
    let planned = plan_loaded(ctx, &loaded, false).await?;
    let mut unmapped = Vec::new();
    let mut kept = Vec::new();
    for item in planned {
        match item.part {
            Ok(mut part) => {
                remember(ctx, &item.role, &item.checksum).await?;
                kept.push(item.role);
                unmapped.append(&mut part.unmapped);
                rows.append(&mut part.rows);
            }
            Err(err) => rows.push(refused_file(&item.role, &item.name, err)),
        }
    }
    keep_screen(ctx, &loaded, &kept).await?;
    for row in &rows {
        store_row(ctx, row).await?;
    }
    report(rows, unmapped)
}

pub async fn commit(ctx: &Ctx, input: Value) -> Result<Value> {
    only_the_owner(ctx)?;
    let asked = asked(ctx, input).await?;
    let mut loaded = Vec::new();
    for file in &asked.files {
        let (attachment, bytes) = attachment(ctx, &file.file).await?;
        let digest = preview_digest(ctx, &file.role).await?;
        let offered = offered_digest(&attachment.checksum, file.day.as_deref());
        if digest.as_deref() != Some(offered.as_str()) {
            return Err(AppError::new("erp_import.dry_run_required").on_field("file"));
        }
        let table = if file.role == "pdfs" {
            None
        } else {
            Some(sheet::read(&attachment.name, &bytes)?)
        };
        loaded.push(Held {
            role: file.role.clone(),
            id: file.file.clone(),
            name: attachment.name,
            checksum: attachment.checksum,
            bytes,
            table,
            day: file.day.clone(),
        });
    }
    let planned = plan_loaded(ctx, &loaded, true).await?;
    // The report is written row by row as each settles, not at the end: the
    // door drops a request at its time limit, and what a dropped load had
    // already made must still be what the screen reads back.
    let kept: Vec<String> = loaded.iter().map(|held| held.role.clone()).collect();
    keep_screen(ctx, &loaded, &kept).await?;
    let mut rows = Vec::new();
    let mut unmapped = Vec::new();
    for item in planned {
        let Ok(mut part) = item.part else {
            return Err(AppError::internal("action.bad_output"));
        };
        unmapped.append(&mut std::mem::take(&mut part.unmapped));
        rows.extend(apply(ctx, &item.role, part).await?);
    }
    report(rows, unmapped)
}

/// The rows the screen lists. Outcome words are dictionary suffixes
/// (`erp_import.outcome.create`), not the report's own sentences.
pub async fn screen_report(ctx: &Ctx, input: Value) -> Result<Value> {
    only_the_owner(ctx)?;
    let _: Empty = xlarge_platform::wire::read(input)?;
    let company = company::write_company(ctx.handle(), None)?;
    let (open, companies) = company::bound(ctx.handle());
    let found: Vec<Stored> = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT role, external_id, outcome, code FROM erp_import_report
             WHERE company = type::record('company', $company){READ_AND}
             ORDER BY role, line"
        ))
        .bind(("company", company))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let rows: Vec<Value> = found
        .into_iter()
        .map(|row| {
            serde_json::json!({
                "role": row.role,
                "externalId": row.external_id,
                "outcome": screen_outcome(&row.outcome),
                "code": row.code,
            })
        })
        .collect();
    Ok(serde_json::json!({ "rows": rows }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Debug, Deserialize, SurrealValue)]
struct Stored {
    role: String,
    external_id: String,
    outcome: String,
    #[serde(default)]
    code: Option<String>,
}

fn screen_outcome(outcome: &str) -> &'static str {
    match outcome {
        plan::CREATE => "create",
        plan::LEAVE => "leave",
        plan::REFUSE => "refuse",
        plan::SKIP => "skip",
        "created" => "created",
        "left" => "left",
        "refused" => "refused",
        "skipped" => "skipped",
        _ => "refuse",
    }
}

async fn asked(ctx: &Ctx, input: Value) -> Result<Asked> {
    let form: Form = xlarge_platform::wire::read(input)?;
    let named = named_files(&form);
    if !form.files.is_empty() && !named.is_empty() {
        return Err(AppError::new("erp_import.role_twice").on_field("role"));
    }
    let files = if !form.files.is_empty() {
        form.files
    } else if !named.is_empty() {
        named
    } else {
        screen_files(ctx).await?
    };
    if files.is_empty() {
        return Err(AppError::new("field.required").on_field("files"));
    }
    let mut seen = BTreeSet::new();
    for file in &files {
        if !ORDER.contains(&file.role.as_str()) {
            return Err(AppError::new("erp_import.unknown_role").on_field("role"));
        }
        if file.file.trim().is_empty() {
            return Err(AppError::new("field.required").on_field("file"));
        }
        if !seen.insert(file.role.as_str()) {
            return Err(AppError::new("erp_import.role_twice").on_field("role"));
        }
    }
    Ok(Asked { files })
}

fn named_files(form: &Form) -> Vec<AskedFile> {
    let day = filled(form.day.as_deref());
    [
        ("partners", form.partners.as_deref()),
        ("products", form.products.as_deref()),
        ("accounts", form.accounts.as_deref()),
        ("invoices", form.invoices.as_deref()),
        ("pdfs", form.pdfs.as_deref()),
        ("opening", form.opening.as_deref()),
    ]
    .into_iter()
    .filter_map(|(role, file)| {
        let file = filled(file)?;
        Some(AskedFile {
            role: role.to_string(),
            file,
            day: (role == "opening").then(|| day.clone()).flatten(),
        })
    })
    .collect()
}

fn filled(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ScreenFile {
    role: String,
    file: String,
    #[serde(default)]
    day: Option<String>,
}

async fn screen_files(ctx: &Ctx) -> Result<Vec<AskedFile>> {
    let company = company::write_company(ctx.handle(), None)?;
    let (open, companies) = company::bound(ctx.handle());
    let found: Vec<ScreenFile> = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT role, file, day FROM erp_import_screen
             WHERE company = type::record('company', $company){READ_AND}"
        ))
        .bind(("company", company))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let mut files: Vec<AskedFile> = found
        .into_iter()
        .map(|row| AskedFile {
            role: row.role,
            file: row.file,
            day: filled(row.day.as_deref()),
        })
        .collect();
    files.sort_by_key(|file| {
        ORDER
            .iter()
            .position(|role| *role == file.role)
            .unwrap_or(ORDER.len())
    });
    Ok(files)
}

/// Replace the screen's files and empty its report, in the company this
/// request works in; the caller stores the rows. Digests of other roles stay,
/// so an earlier dry run of a file this call did not offer is still a dry run.
async fn keep_screen(ctx: &Ctx, loaded: &[Held], kept: &[String]) -> Result<()> {
    let company = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .conn()
        .query("DELETE erp_import_screen WHERE company = type::record('company', $company)")
        .bind(("company", company.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    ctx.handle()
        .conn()
        .query("DELETE erp_import_report WHERE company = type::record('company', $company)")
        .bind(("company", company))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    for role in kept {
        let held = loaded
            .iter()
            .find(|one| one.role == *role)
            .ok_or_else(|| AppError::internal("action.bad_output"))?;
        store_file(ctx, held).await?;
    }
    Ok(())
}

async fn store_file(ctx: &Ctx, held: &Held) -> Result<()> {
    let company = company::write_company(ctx.handle(), None)?;
    let role = held.role.clone();
    let file = held.id.clone();
    if let Some(day) = filled(held.day.as_deref()) {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_screen SET company = type::record('company', $company),
                 role = $role, file = $file, day = $day",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .bind(("day", day))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    } else {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_screen SET company = type::record('company', $company),
                 role = $role, file = $file",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}

async fn store_row(ctx: &Ctx, row: &Row) -> Result<()> {
    let company = company::write_company(ctx.handle(), None)?;
    let role = row.role.clone();
    let file = row.file.clone();
    let line = i64::from(row.row);
    let external_id = row.external_id.clone();
    let outcome = row.outcome.clone();
    if let Some(code) = row.code.clone() {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_report SET company = type::record('company', $company),
                 role = $role, file = $file, line = $line,
                 external_id = $external_id, outcome = $outcome, code = $code",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .bind(("line", line))
            .bind(("external_id", external_id))
            .bind(("outcome", outcome))
            .bind(("code", code))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    } else {
        ctx.handle()
            .conn()
            .query(
                "CREATE erp_import_report SET company = type::record('company', $company),
                 role = $role, file = $file, line = $line,
                 external_id = $external_id, outcome = $outcome",
            )
            .bind(("company", company))
            .bind(("role", role))
            .bind(("file", file))
            .bind(("line", line))
            .bind(("external_id", external_id))
            .bind(("outcome", outcome))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}

async fn attachment(ctx: &Ctx, id: &str) -> Result<(Attachment, Vec<u8>)> {
    files::read(ctx.handle(), ctx.files(), id.trim())
        .await
        .map_err(|err| {
            if err.code == "files.not_found" {
                err.on_field("file")
            } else {
                err
            }
        })
}

/// Plan every file before any write. `strict` is the commit: the first file
/// that cannot be planned refuses the whole commit. The dry run records that
/// file and carries on with the others.
async fn plan_loaded(ctx: &Ctx, loaded: &[Held], strict: bool) -> Result<Vec<Planned>> {
    let mut masters: BTreeMap<String, plan::Part> = BTreeMap::new();
    let mut failed: BTreeMap<String, AppError> = BTreeMap::new();
    for role in ["accounts", "partners", "products"] {
        let Some(held) = loaded.iter().find(|one| one.role == role) else {
            continue;
        };
        let Some(table) = held.table.as_ref() else {
            return Err(AppError::internal("action.bad_output"));
        };
        match plan_sheet(ctx, role, table, &held.name).await {
            Ok(part) => {
                masters.insert(role.to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert(role.to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    let mut partners = BTreeSet::new();
    if let Some(part) = masters.get("partners") {
        for row in &part.rows {
            if row.outcome == plan::CREATE || row.outcome == plan::LEAVE {
                partners.insert(row.external_id.clone());
            }
        }
    }
    let skus = masters
        .get("products")
        .map(|part| part.skus.clone())
        .unwrap_or_default();
    if let Some(held) = loaded.iter().find(|one| one.role == "invoices") {
        let Some(table) = held.table.as_ref() else {
            return Err(AppError::internal("action.bad_output"));
        };
        let base = xlarge_platform::tenant::get_by_handle(ctx)
            .await?
            .base_currency;
        match crate::invoices::plan(ctx.handle(), table, &held.name, &partners, &skus, &base).await
        {
            Ok(part) => {
                masters.insert("invoices".to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert("invoices".to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    if loaded.iter().all(|one| one.role != "opening")
        && let Some(part) = masters.get_mut("invoices")
        && part
            .rows
            .iter()
            .any(|row| row.outcome == plan::CREATE || row.outcome == plan::LEAVE)
    {
        let file = part
            .rows
            .iter()
            .find(|row| row.outcome == plan::CREATE || row.outcome == plan::LEAVE)
            .map(|row| row.file.clone())
            .unwrap_or_default();
        part.rows.push(plan::done(
            "invoices",
            &file,
            0,
            "",
            plan::SKIP,
            Some(("", "erp_import.receivable_not_in_books")),
            None,
        ));
    }
    let names = masters
        .get("invoices")
        .map(|part| part.invoice_names.clone())
        .unwrap_or_default();
    if let Some(held) = loaded.iter().find(|one| one.role == "pdfs") {
        match crate::pdf::plan(ctx.handle(), &held.name, &held.bytes, &names).await {
            Ok(part) => {
                masters.insert("pdfs".to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert("pdfs".to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    if let Some(held) = loaded.iter().find(|one| one.role == "opening") {
        let Some(table) = held.table.as_ref() else {
            return Err(AppError::internal("action.bad_output"));
        };
        let base = xlarge_platform::tenant::get_by_handle(ctx)
            .await?
            .base_currency;
        let sides = masters
            .get("accounts")
            .map(|part| part.sides.clone())
            .unwrap_or_default();
        let ready = masters
            .get("accounts")
            .map(|part| part.accounts_ready.clone())
            .unwrap_or_default();
        let skipped = masters
            .get("accounts")
            .map(|part| part.accounts_skipped.clone())
            .unwrap_or_default();
        let residuals = masters
            .get("invoices")
            .map(|part| part.open_residuals.clone())
            .unwrap_or_default();
        let bills = masters
            .get("invoices")
            .map(|part| part.bill_residuals.clone())
            .unwrap_or_default();
        let invoices_loaded = loaded.iter().any(|one| one.role == "invoices");
        let day = held.day.clone().unwrap_or_default();
        let books = crate::opening::Books {
            base: &base,
            partners: &partners,
            sides: &sides,
            ready: &ready,
            skipped: &skipped,
            residuals: &residuals,
            bills: &bills,
            invoices_loaded,
        };
        match crate::opening::plan(ctx.handle(), table, &held.name, &day, &books).await {
            Ok(part) => {
                masters.insert("opening".to_string(), part);
            }
            Err(err) if !strict => {
                failed.insert("opening".to_string(), err);
            }
            Err(err) => return Err(err),
        }
    }
    let mut planned = Vec::new();
    for role in ORDER {
        let Some(held) = loaded.iter().find(|one| one.role == role) else {
            continue;
        };
        let part = if let Some(err) = failed.remove(role) {
            Err(err)
        } else if let Some(part) = masters.remove(role) {
            Ok(part)
        } else {
            return Err(AppError::internal("action.bad_output"));
        };
        planned.push(Planned {
            role: role.to_string(),
            name: held.name.clone(),
            checksum: offered_digest(&held.checksum, held.day.as_deref()),
            part,
        });
    }
    Ok(planned)
}

async fn plan_sheet(ctx: &Ctx, role: &str, table: &Table, name: &str) -> Result<plan::Part> {
    match role {
        "partners" => plan::partners(ctx.handle(), table, name).await,
        "products" => plan::products(ctx.handle(), table, name).await,
        "accounts" => plan::accounts(ctx.handle(), table, name).await,
        _ => Err(AppError::internal("action.bad_output")),
    }
}

async fn apply(ctx: &Ctx, role: &str, part: plan::Part) -> Result<Vec<Row>> {
    match role {
        "accounts" => apply_accounts(ctx, part).await,
        "partners" => apply_partners(ctx, part).await,
        "products" => apply_products(ctx, part).await,
        "invoices" => apply_invoices(ctx, part).await,
        "pdfs" => apply_pdfs(ctx, part).await,
        "opening" => apply_opening(ctx, part).await,
        _ => Err(AppError::internal("action.bad_output")),
    }
}

async fn apply_accounts(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    for (code, side) in &part.sides {
        if plan::linked(ctx.handle(), "account_side", code)
            .await?
            .is_none()
        {
            link(ctx, "account_side", code, side, side).await?;
        }
    }
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let draft = account_draft(&part.accounts, &row.external_id)?;
            let code = draft.code.clone();
            let name = draft.name.clone();
            let kind = draft.kind.clone();
            let fingerprint = draft.fingerprint.clone();
            match add_account(ctx, &code, &name, &kind).await {
                Ok(id) => link(ctx, "account", &code, &id, &fingerprint).await?,
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn account_draft<'a>(drafts: &'a [AccountDraft], code: &str) -> Result<&'a AccountDraft> {
    drafts
        .iter()
        .find(|draft| draft.code == code)
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

async fn apply_partners(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let (brought, fingerprint, e_invoice) =
                partner_brought(&part.partners, &row.external_id)?;
            let external_id = row.external_id.clone();
            match bring_partner(ctx.handle(), brought).await {
                Ok(id) => {
                    if let Some(flag) = e_invoice
                        && let Err(err) = mark_e_invoice(ctx, &id, flag).await
                    {
                        refuse_row(&mut row, err);
                        out.push(settled(ctx, row).await?);
                        continue;
                    }
                    link(ctx, "partner", &external_id, &id, &fingerprint).await?;
                }
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn partner_brought(
    drafts: &[PartnerDraft],
    external_id: &str,
) -> Result<(BroughtPartner, String, Option<bool>)> {
    let draft = drafts
        .iter()
        .find(|draft| draft.external_id == external_id)
        .ok_or_else(|| AppError::internal("action.bad_output"))?;
    Ok((
        BroughtPartner {
            name: draft.name.clone(),
            kind: draft.kind.clone(),
            tax_number: draft.tax_number.clone(),
            email: draft.email.clone(),
            phone: draft.phone.clone(),
            address: draft.address.clone(),
            city: draft.city.clone(),
        },
        draft.fingerprint.clone(),
        draft.e_invoice,
    ))
}

async fn apply_products(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let (brought, fingerprint) = product_brought(&part.products, &row.external_id)?;
            let external_id = row.external_id.clone();
            match bring_product(ctx.handle(), brought).await {
                Ok(id) => link(ctx, "product", &external_id, &id, &fingerprint).await?,
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn product_brought(drafts: &[ProductDraft], external_id: &str) -> Result<(BroughtProduct, String)> {
    let draft = drafts
        .iter()
        .find(|draft| draft.external_id == external_id)
        .ok_or_else(|| AppError::internal("action.bad_output"))?;
    Ok((
        BroughtProduct {
            sku: draft.sku.clone(),
            name: draft.name.clone(),
            barcode: draft.barcode.clone(),
            customs_code: draft.customs_code.clone(),
            kind: draft.kind.clone(),
            unit: draft.unit.clone(),
        },
        draft.fingerprint.clone(),
    ))
}

async fn apply_invoices(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let draft = invoice_draft(&part.invoices, &row.external_id)?;
            let external_id = draft.external_id.clone();
            let fingerprint = draft.fingerprint.clone();
            let Some(partner) = plan::linked(ctx.handle(), "partner", &draft.partner).await? else {
                refuse_row(
                    &mut row,
                    AppError::new("erp_import.missing_partner").on_field("partner"),
                );
                out.push(settled(ctx, row).await?);
                continue;
            };
            match bring_invoice(ctx, brought_invoice(draft, partner)).await {
                Ok(id) => link(ctx, "invoice", &external_id, &id, &fingerprint).await?,
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn invoice_draft(drafts: &[InvoiceDraft], external_id: &str) -> Result<InvoiceDraft> {
    drafts
        .iter()
        .find(|draft| draft.external_id == external_id)
        .cloned()
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

fn brought_invoice(draft: InvoiceDraft, partner: String) -> BroughtInvoice {
    BroughtInvoice {
        partner,
        number: draft.number,
        currency: draft.currency,
        written_on: draft.written_on,
        due_on: draft.due_on,
        total: draft.total,
        paid: draft.paid,
        lines: draft
            .lines
            .into_iter()
            .map(|line| BroughtLine {
                sku: line.sku,
                description: line.description,
                qty: line.qty,
                unit_price: line.unit_price,
                vat_code: line.vat_code,
            })
            .collect(),
    }
}

async fn apply_pdfs(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let Some(draft) = pdf_draft(&part.pdfs, &row.external_id) else {
                return Err(AppError::internal("action.bad_output"));
            };
            let Some(id) = plan::linked(ctx.handle(), "invoice", &draft.external_id).await? else {
                refuse_row(
                    &mut row,
                    AppError::new("erp_import.pdf_unmatched").on_field("file"),
                );
                out.push(settled(ctx, row).await?);
                continue;
            };
            match files::attach(
                ctx.handle(),
                ctx.files(),
                ctx.tenant(),
                &ctx.principal().user,
                NewAttachment {
                    name: &draft.name,
                    content_type: "application/pdf",
                    bytes: draft.bytes.clone(),
                    about: Some(format!("invoice:{id}")),
                    retention: Retention::Ordinary,
                },
            )
            .await
            {
                Ok(_) => {}
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

async fn apply_opening(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let draft = part.opening.clone();
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let Some(draft) = draft.clone() else {
                return Err(AppError::internal("action.bad_output"));
            };
            match write_opening(ctx, &draft).await {
                Ok(Once::Written(id)) => link_opening(ctx, &draft, &id).await?,
                // Posted by a commit that stopped before its link, or by one
                // running beside this one: link it, do not post it again.
                Ok(Once::Same(id)) => {
                    link_opening(ctx, &draft, &id).await?;
                    row.outcome = plan::LEAVE.to_string();
                }
                Ok(Once::Differs(_)) => refuse_row(&mut row, AppError::new("erp_import.disagrees")),
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

/// The opening's link, once: a commit beside this one may have made it.
async fn link_opening(ctx: &Ctx, draft: &plan::OpeningDraft, id: &str) -> Result<()> {
    if plan::linked(ctx.handle(), "opening", &draft.day)
        .await?
        .as_deref()
        == Some(id)
    {
        return Ok(());
    }
    match link(ctx, "opening", &draft.day, id, &draft.fingerprint).await {
        Ok(()) => Ok(()),
        Err(err) => match plan::linked(ctx.handle(), "opening", &draft.day).await? {
            Some(linked) if linked == id => Ok(()),
            _ => Err(err),
        },
    }
}

/// The opening entry, posted once per company and day: the key is the
/// company's because the ledger's posting index is not.
async fn write_opening(ctx: &Ctx, draft: &plan::OpeningDraft) -> Result<Once> {
    let mut lines = Vec::new();
    for line in &draft.lines {
        let partner = match &line.partner {
            Some(external_id) => Some(
                plan::linked(ctx.handle(), "partner", external_id)
                    .await?
                    .ok_or_else(|| {
                        AppError::new("erp_import.missing_partner").on_field("partner")
                    })?,
            ),
            None => None,
        };
        lines.push(OpeningLine {
            account: line.code.clone(),
            partner,
            debit: line.debit,
            credit: line.credit,
            note: line.note.clone(),
        });
    }
    let company = xlarge_platform::company::write_company(ctx.handle(), None)?;
    let posting = opening_posting(ctx, &company, &draft.day).await?;
    add_entry_once(
        ctx,
        &posting,
        &draft.day,
        crate::opening::DESCRIPTION,
        lines,
    )
    .await
}

/// The opening's posting key. An earlier build posted it under the module's
/// earlier key, and the ledger keeps an entry as it was written, key and all:
/// an opening that build posted and did not link is found under that key, and
/// linked, rather than posted a second time under the key now.
async fn opening_posting(ctx: &Ctx, company: &str, day: &str) -> Result<String> {
    let earlier = format!("{}.opening:{company}:{day}", crate::EARLIER_KEY);
    if posted_under(ctx.handle(), &earlier).await?.is_some() {
        return Ok(earlier);
    }
    Ok(format!("erp_import.opening:{company}:{day}"))
}

/// The dry run remembers the file's checksum. An opening file also remembers
/// the day, so a different day needs a new dry run.
fn offered_digest(checksum: &str, day: Option<&str>) -> String {
    match day.map(str::trim).filter(|day| !day.is_empty()) {
        Some(day) => format!("{checksum}|{day}"),
        None => checksum.to_string(),
    }
}

fn pdf_draft<'a>(drafts: &'a [PdfDraft], external_id: &str) -> Option<&'a PdfDraft> {
    drafts.iter().find(|draft| draft.external_id == external_id)
}

/// A committed row, settled and kept in the screen's report at once.
async fn settled(ctx: &Ctx, row: Row) -> Result<Row> {
    let row = settle(row);
    store_row(ctx, &row).await?;
    Ok(row)
}

fn settle(mut row: Row) -> Row {
    row.outcome = match row.outcome.as_str() {
        plan::CREATE => "created",
        plan::LEAVE => "left",
        plan::REFUSE => "refused",
        plan::SKIP => "skipped",
        other => other,
    }
    .to_string();
    row
}

fn refuse_row(row: &mut Row, err: AppError) {
    row.outcome = plan::REFUSE.to_string();
    row.field = err.field;
    row.code = Some(err.code);
    row.detail = None;
}

fn refused_file(role: &str, file: &str, err: AppError) -> Row {
    Row {
        role: role.to_string(),
        file: file.to_string(),
        row: 0,
        external_id: String::new(),
        outcome: plan::REFUSE.to_string(),
        field: err.field,
        code: Some(err.code),
        detail: None,
        open: None,
        rate: None,
    }
}

fn report(rows: Vec<Row>, unmapped: Vec<Unmapped>) -> Result<Value> {
    serde_json::to_value(Report { rows, unmapped })
        .map_err(|_| AppError::internal("action.bad_output"))
}

/// The digest of this role's dry run in the company this request works in.
async fn preview_digest(ctx: &Ctx, role: &str) -> Result<Option<String>> {
    let company = company::write_company(ctx.handle(), None)?;
    let (open, companies) = company::bound(ctx.handle());
    let found: Option<String> = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE digest FROM ONLY erp_import_preview
             WHERE company = type::record('company', $company) AND role = $role{READ_AND}"
        ))
        .bind(("company", company))
        .bind(("role", role.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found)
}

async fn link(
    ctx: &Ctx,
    kind: &str,
    external_id: &str,
    record_id: &str,
    fingerprint: &str,
) -> Result<()> {
    ctx.handle()
        .conn()
        .query(
            "CREATE erp_import_link SET kind = $kind, external_id = $external_id,
             record_id = $record_id, fingerprint = $fingerprint",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .bind(("record_id", record_id.to_string()))
        .bind(("fingerprint", fingerprint.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Keep a dry run's digest in the company this request works in.
async fn remember(ctx: &Ctx, role: &str, digest: &str) -> Result<()> {
    let handle = ctx.handle();
    let company = company::write_company(handle, None)?;
    let (open, companies) = company::bound(handle);
    // One value, or none when this file has not been dry-run in this company.
    let found: Option<i64> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE version FROM ONLY erp_import_preview
             WHERE company = type::record('company', $company) AND role = $role{READ_AND}"
        ))
        .bind(("company", company.clone()))
        .bind(("role", role.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    if found.is_none() {
        handle
            .conn()
            .query(
                "CREATE erp_import_preview SET company = type::record('company', $company),
                 role = $role, digest = $digest",
            )
            .bind(("company", company))
            .bind(("role", role.to_string()))
            .bind(("digest", digest.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    } else {
        handle
            .conn()
            .query(
                "UPDATE erp_import_preview SET digest = $digest, version = version + 1
                 WHERE company = type::record('company', $company) AND role = $role",
            )
            .bind(("company", company))
            .bind(("role", role.to_string()))
            .bind(("digest", digest.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}
