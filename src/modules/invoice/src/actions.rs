//! What this module publishes (spec 020): invoices, their lines, issuing and
//! cancelling, the printed page and the UBL-TR file, the workspace's fiscal
//! identity and what invoice keeps on a partner.

mod definitions;
mod fiscal;
mod invoicing;
mod parties;
mod settlement;
mod subjects;
mod support;
mod terms;

pub use definitions::definitions;
pub use subjects::SUBJECTS;

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[
            ("invoice.add_line", "id", "invoice"),
            ("invoice.credit_note", "invoice|id", "invoice"),
            ("invoice.debit_note", "invoice|id", "invoice"),
            ("invoice.delete_draft", "id", "invoice"),
            ("invoice.from_order", "salesOrder", "sales_order"),
        ],
        current: &[
            "invoice.add_tax_group",
            "invoice.create",
            "invoice.map_fiscal_account",
            "invoice.rewrite_tax_tags",
            "invoice.save_payment_term",
            "invoice.set_identity",
            "invoice.set_product_letter",
            "invoice.set_rounding",
            "invoice.set_tax_policy",
        ],
    };
