use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::Serialize;

pub const CREATE: &str = "would create";
pub const LEAVE: &str = "would leave";
pub const REFUSE: &str = "would refuse";
pub const SKIP: &str = "would skip";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub role: String,
    pub file: String,
    pub row: u32,
    pub external_id: String,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// A sown account's other name. Never a person's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// What an open invoice would still be owed, as a decimal. Never a name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    /// The sale-rate percent a brought invoice's lines take. Never a name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unmapped {
    pub role: String,
    pub file: String,
    pub header: String,
}

/// A partner the commit may create. It stays off the report: the report names
/// the External ID, and the fingerprint is a hash.
#[derive(Debug)]
pub struct PartnerDraft {
    pub external_id: String,
    pub name: String,
    pub kind: String,
    pub tax_number: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub address: Option<String>,
    pub city: Option<String>,
    /// Set only when the file has an e-invoice column. Absence leaves the flag.
    pub e_invoice: Option<bool>,
    pub fingerprint: String,
}

/// A product the commit may create. Same rule as a partner draft.
#[derive(Debug)]
pub struct ProductDraft {
    pub external_id: String,
    pub sku: String,
    pub name: String,
    pub barcode: Option<String>,
    pub customs_code: Option<String>,
    pub kind: String,
    pub unit: String,
    pub fingerprint: String,
}

/// An account the commit may create. A sown account is never a draft.
#[derive(Debug)]
pub struct AccountDraft {
    pub code: String,
    pub name: String,
    pub kind: String,
    pub fingerprint: String,
}

/// An open customer invoice the commit may create.
#[derive(Debug, Clone)]
pub struct InvoiceDraft {
    pub external_id: String,
    pub partner: String,
    pub invoice: xlarge_module_invoice::published::BroughtInvoice,
    pub fingerprint: String,
}

/// One PDF from the zip, for an invoice this load creates or leaves.
#[derive(Debug)]
pub struct PdfDraft {
    pub external_id: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

/// An invoice a PDF can match: its External ID and the number it shows.
#[derive(Debug, Clone)]
pub struct InvoiceName {
    pub external_id: String,
    pub number: String,
}

/// Money still open for one partner: an invoice residual, or a vendor bill.
#[derive(Debug, Clone)]
pub struct PartnerMoney {
    pub partner: String,
    pub amount: Decimal,
    pub number: String,
}

/// One line of the opening entry. The partner is an External ID.
#[derive(Debug, Clone)]
pub struct OpeningLineDraft {
    pub code: String,
    pub partner: Option<String>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub note: Option<String>,
}

/// The one opening entry of a day.
#[derive(Debug, Clone)]
pub struct OpeningDraft {
    pub day: String,
    pub lines: Vec<OpeningLineDraft>,
    pub fingerprint: String,
}

#[derive(Debug, Default)]
pub struct Part {
    pub rows: Vec<Row>,
    pub unmapped: Vec<Unmapped>,
    pub partners: Vec<PartnerDraft>,
    pub products: Vec<ProductDraft>,
    pub accounts: Vec<AccountDraft>,
    pub invoices: Vec<InvoiceDraft>,
    pub invoice_numbers: BTreeSet<String>,
    pub pdfs: Vec<PdfDraft>,
    /// External id to SKU, for a product this file would create or leave.
    pub skus: BTreeMap<String, String>,
    /// Invoices this file would create or leave, so a PDF can name them.
    pub invoice_names: Vec<InvoiceName>,
    /// Account code to `receivable` or `payable`, from this file.
    pub sides: BTreeMap<String, String>,
    /// Accounts this file would create or leave.
    pub accounts_ready: BTreeSet<String>,
    /// Accounts this file skipped as deprecated.
    pub accounts_skipped: BTreeSet<String>,
    /// Open customer-invoice residuals this file would create or leave.
    pub open_residuals: Vec<PartnerMoney>,
    /// Vendor-bill residuals this file skipped.
    pub bill_residuals: Vec<PartnerMoney>,
    /// The opening entry, when this file would create one.
    pub opening: Option<OpeningDraft>,
}

impl Part {
    /// The modules the rows this file would create are written in.
    pub fn writes_in(&self) -> BTreeSet<&'static str> {
        let mut modules = BTreeSet::new();
        let created = |row: &&Row| row.outcome == CREATE;
        for row in self.rows.iter().filter(created) {
            match row.role.as_str() {
                "accounts" | "opening" => modules.insert("accounting"),
                "partners" => modules.insert("partners"),
                "products" => modules.insert("products"),
                "invoices" => modules.insert("invoice"),
                _ => false,
            };
        }
        // The e-invoice mark of a partner is the invoice's own row.
        let marked = |draft: &PartnerDraft| draft.e_invoice.is_some();
        if modules.contains("partners") && self.partners.iter().any(marked) {
            modules.insert("invoice");
        }
        modules
    }
}
