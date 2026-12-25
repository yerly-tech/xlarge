use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, Attachment};

use super::{Asked, AskedFile, Form, ORDER, filled};

pub(super) async fn asked(ctx: &Ctx, input: Value) -> Result<Asked> {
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
pub(super) async fn attachment(ctx: &Ctx, id: &str) -> Result<(Attachment, Vec<u8>)> {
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
