//! What a caller may do with an export from another ERP.
//!
//! The dry run writes no partner, product, account, invoice or PDF. The
//! commit writes only what that dry run of the same files would create.

use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::load;

/// The report names many rows, so there is no one record to find later.
pub const SUBJECTS: &[SubjectDef] = &[];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "erp_import.preview",
            permission: "erp_import.load",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say what an export from another ERP would create, leave, refuse or skip, writing none of it",
            // The report names External IDs and account codes, not a person.
            personal: &[],
            handler: |ctx, input| Box::pin(async move { load::preview(&ctx, input).await }),
        },
        ActionDef {
            name: "erp_import.report",
            permission: "erp_import.load",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "List the last dry run or load, as the owner's screen shows it",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { load::screen_report(&ctx, input).await }),
        },
        ActionDef {
            name: "erp_import.commit",
            permission: "erp_import.load",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Load the partners, products, accounts, open customer invoices and opening entry a dry run of these same files accepted",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { load::commit(&ctx, input).await }),
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["erp_import.commit", "erp_import.preview"],
    };
