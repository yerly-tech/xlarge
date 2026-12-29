//! The partner that is a company (spec 189, ADR 0050).
//!
//! The platform owns the slot. The invoice module writes the partner, because
//! a partner is that module's neighbour's table and this crate names no
//! module. The host wires that writer once. Until then, nothing is written:
//! a migration that can see the partner table writes the ones already due.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use crate::db::Handle;
use crate::error::Result;

/// Writes the partner for one company. The future is boxed so the host can
/// hold one implementation.
pub trait Maker: Send + Sync {
    fn fill<'a>(
        &'a self,
        handle: &'a Handle,
        company: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored.
static PORT: OnceLock<&'static dyn Maker> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(maker: &'static dyn Maker) {
    let _ = PORT.set(maker);
}

/// Whether the host has wired a writer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// Write the partner for `company`, when a writer is wired. Unwired, this
/// does nothing: the books' migration writes it when it can.
pub async fn fill(handle: &Handle, company: &str) -> Result<()> {
    if let Some(maker) = PORT.get().copied() {
        maker.fill(handle, company).await?;
    }
    Ok(())
}

/// At first sign-in the company's generated partner can still have the same
/// placeholder. Name the two records together, preserving any correction.
/// Older workspaces and companies without a link use the identity path.
pub async fn use_workspace_name(handle: &Handle, workspace_name: &str) -> Result<()> {
    name_workspace(handle, workspace_name, false).await
}

/// Older installations named the company without naming its partner. Check
/// that link on server startup only, never on each request.
pub async fn at_startup(handle: &Handle, workspace_name: &str) -> Result<()> {
    name_workspace(handle, workspace_name, true).await
}

async fn name_workspace(handle: &Handle, workspace_name: &str, startup: bool) -> Result<()> {
    use crate::identity::{self, DEFAULT_COMPANY};
    let wanted = workspace_name.trim();
    if wanted.is_empty()
        || crate::schema::definitions_version(handle, "identity")
            .await?
            .is_none_or(|version| version < 89)
    {
        return Ok(());
    }
    let company = match identity::company_of(handle, DEFAULT_COMPANY).await {
        Ok(company) => company,
        Err(error) if error.code == "identity.no_such_company" => {
            return identity::use_workspace_name(handle, wanted).await;
        }
        Err(error) => return Err(error),
    };
    let placeholder = company.name == "Company" || company.name == handle.tenant_key();
    if !placeholder {
        if startup && let Some(partner) = company.partner {
            handle
                .guarded(
                    "UPDATE type::record('partner', $partner) SET name = $name, version += 1
                 WHERE name IN ['Company', $key]",
                )
                .bind("partner", partner)
                .bind("name", company.name)
                .bind("key", handle.tenant_key().to_owned())
                .run()
                .await?;
        }
        return Ok(());
    }
    if company.name == wanted {
        return Ok(());
    }
    if company.partner.is_none() {
        return identity::use_workspace_name(handle, wanted).await;
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('company', $id) SET name = $name
                             WHERE name = $old RETURN AFTER);
             LET $linked = $changed[0].partner;
             IF $linked != NONE {
                 UPDATE $linked SET name = $name, version += 1 WHERE name IN ['Company', $key];
             }",
        )
        .bind("id", DEFAULT_COMPANY)
        .bind("name", wanted.to_owned())
        .bind("old", company.name)
        .bind("key", handle.tenant_key().to_owned())
        .run()
        .await?;
    Ok(())
}
