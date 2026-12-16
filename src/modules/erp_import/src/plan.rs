//! What a commit would do with one export, decided before anything is written.
//!
//! A row is one of four outcomes: would create, would leave, would refuse,
//! would skip. The account code rule is the chart's own
//! (`^[0-9]{3}([.][0-9A-Z]{1,6})*$` in the accounting schema). A dot is never
//! inserted for the owner.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::Serialize;

use xlarge_module_accounting::published::by_code as account_by_code;
use xlarge_module_partners::published::tax_number_checked;
use xlarge_module_products::published::by_sku_or_barcode;
use xlarge_module_uom::published::unit_by_code;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::sheet::Table;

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

/// A line of an invoice the commit may create.
#[derive(Debug, Clone)]
pub struct InvoiceLineDraft {
    pub sku: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_code: String,
}

/// An open customer invoice the commit may create.
#[derive(Debug, Clone)]
pub struct InvoiceDraft {
    pub external_id: String,
    pub partner: String,
    pub number: String,
    pub currency: String,
    pub written_on: String,
    pub due_on: String,
    pub total: Decimal,
    pub paid: Decimal,
    pub lines: Vec<InvoiceLineDraft>,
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

pub async fn partners(handle: &Handle, table: &Table, file: &str) -> Result<Part> {
    let headers = Headers::new(&table.headers);
    let external = headers.require(&["externalid", "id"], "externalId")?;
    let name = headers.require(&["name"], "name")?;
    let tax = headers.find(&["taxid", "vat"]);
    let email = headers.find(&["email"]);
    let customer = headers.find(&["customer"]);
    let supplier = headers.find(&["supplier"]);
    let customer_rank = headers.find(&["customerrank"]);
    let supplier_rank = headers.find(&["supplierrank"]);
    let parent = headers.find(&["relatedcompany/externalid"]);
    let phone = headers.find(&["phone"]);
    let street = headers.find(&["street"]);
    let city = headers.find(&["city"]);
    let e_invoice_col = headers.find(&["e-invoice", "einvoice"]);
    let mut part = Part {
        unmapped: headers.unmapped(
            "partners",
            file,
            &[
                "externalid",
                "id",
                "name",
                "taxid",
                "vat",
                "email",
                "phone",
                "street",
                "city",
                "customer",
                "supplier",
                "customerrank",
                "supplierrank",
                "relatedcompany/externalid",
                "e-invoice",
                "einvoice",
            ],
        ),
        ..Part::default()
    };
    let mut seen = BTreeSet::new();
    for (index, cells) in table.rows.iter().enumerate() {
        let at = (index + 2) as u32;
        let id = cell(cells, external);
        if !cell(cells, parent).is_empty() {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                SKIP,
                Some(("", "erp_import.child_contact")),
                None,
            ));
            continue;
        }
        if id.is_empty() {
            part.rows.push(done(
                "partners",
                file,
                at,
                "",
                REFUSE,
                Some(("externalId", "erp_import.no_external_id")),
                None,
            ));
            continue;
        }
        if !seen.insert(id.to_string()) {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("externalId", "erp_import.duplicate_row")),
                None,
            ));
            continue;
        }
        if cell(cells, name).is_empty() {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("name", "field.required")),
                None,
            ));
            continue;
        }
        let tax_cell = cell(cells, tax);
        if !tax_cell.is_empty()
            && let Err(err) = tax_number_checked(Some(tax_cell.to_string()))
        {
            let field = err.field.unwrap_or_else(|| "taxNumber".to_string());
            let code = err.code;
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some((field.as_str(), code.as_str())),
                None,
            ));
            continue;
        }
        let mail = cell(cells, email);
        if !mail.is_empty() && !is_email(handle, mail).await? {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("email", "field.not_an_email")),
                None,
            ));
            continue;
        }
        let customer = match side(
            cell(cells, customer),
            cell(cells, customer_rank),
            "customer",
        ) {
            Ok(value) => value,
            Err(field) => {
                part.rows.push(done(
                    "partners",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some((field, "erp_import.not_a_flag")),
                    None,
                ));
                continue;
            }
        };
        let supplier = match side(
            cell(cells, supplier),
            cell(cells, supplier_rank),
            "supplier",
        ) {
            Ok(value) => value,
            Err(field) => {
                part.rows.push(done(
                    "partners",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some((field, "erp_import.not_a_flag")),
                    None,
                ));
                continue;
            }
        };
        if !customer && !supplier {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("customer", "erp_import.not_a_customer_or_supplier")),
                None,
            ));
            continue;
        }
        let kind = match (customer, supplier) {
            (true, true) => "both",
            (false, true) => "supplier",
            _ => "customer",
        };
        let name_cell = cell(cells, name);
        let phone_cell = cell(cells, phone);
        let street_cell = cell(cells, street);
        let city_cell = cell(cells, city);
        // Absent column: the fingerprint stays what a file without it hashed,
        // and the partner's flag is left unset.
        let e_invoice = if e_invoice_col.is_none() {
            None
        } else {
            match flag_of(cell(cells, e_invoice_col)) {
                Ok(value) => Some(value.unwrap_or(false)),
                Err(()) => {
                    part.rows.push(done(
                        "partners",
                        file,
                        at,
                        id,
                        REFUSE,
                        Some(("eInvoice", "erp_import.not_a_flag")),
                        None,
                    ));
                    continue;
                }
            }
        };
        let e_text = match e_invoice {
            Some(true) => "yes",
            Some(false) => "no",
            None => "",
        };
        let mut pairs = vec![
            ("name", name_cell),
            ("tax", tax_cell),
            ("email", mail),
            ("phone", phone_cell),
            ("address", street_cell),
            ("city", city_cell),
            ("kind", kind),
        ];
        if e_invoice.is_some() {
            pairs.push(("eInvoice", e_text));
        }
        let mark = fingerprint(&pairs);
        match remembered(handle, "partner", id).await? {
            Some(stored) if stored == mark => {
                part.rows
                    .push(done("partners", file, at, id, LEAVE, None, None));
            }
            Some(_) => {
                part.rows.push(done(
                    "partners",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some(("", "erp_import.disagrees")),
                    None,
                ));
            }
            None => {
                part.rows
                    .push(done("partners", file, at, id, CREATE, None, None));
                part.partners.push(PartnerDraft {
                    external_id: id.to_string(),
                    name: name_cell.to_string(),
                    kind: kind.to_string(),
                    tax_number: blank(tax_cell),
                    email: blank(mail),
                    phone: blank(phone_cell),
                    address: blank(street_cell),
                    city: blank(city_cell),
                    e_invoice,
                    fingerprint: mark,
                });
            }
        }
    }
    Ok(part)
}

pub async fn products(handle: &Handle, table: &Table, file: &str) -> Result<Part> {
    let headers = Headers::new(&table.headers);
    let external = headers.require(&["externalid", "id"], "externalId")?;
    let sku = headers.require(&["internalreference", "defaultcode"], "sku")?;
    let name = headers.require(&["name"], "name")?;
    let barcode = headers.find(&["barcode"]);
    let hs = headers.find(&["hscode"]);
    let kind = headers.require(&["producttype"], "productType")?;
    let unit = headers.require(&["unitofmeasure"], "unit")?;
    let mut part = Part {
        unmapped: headers.unmapped(
            "products",
            file,
            &[
                "externalid",
                "id",
                "internalreference",
                "defaultcode",
                "name",
                "barcode",
                "producttype",
                "unitofmeasure",
                "hscode",
            ],
        ),
        ..Part::default()
    };
    let mut seen = BTreeSet::new();
    let mut skus = BTreeSet::new();
    let mut barcodes = BTreeSet::new();
    for (index, cells) in table.rows.iter().enumerate() {
        let at = (index + 2) as u32;
        let id = cell(cells, external);
        if id.is_empty() {
            part.rows.push(done(
                "products",
                file,
                at,
                "",
                REFUSE,
                Some(("externalId", "erp_import.no_external_id")),
                None,
            ));
            continue;
        }
        if !seen.insert(id.to_string()) {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("externalId", "erp_import.duplicate_row")),
                None,
            ));
            continue;
        }
        let sku_cell = cell(cells, sku);
        if sku_cell.is_empty() {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("sku", "erp_import.no_sku")),
                None,
            ));
            continue;
        }
        if cell(cells, name).is_empty() {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("name", "field.required")),
                None,
            ));
            continue;
        }
        let hs_cell = cell(cells, hs);
        if !hs_cell.is_empty()
            && (hs_cell.len() != 12 || !hs_cell.chars().all(|c| c.is_ascii_digit()))
        {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("customsCode", "erp_import.bad_hs_code")),
                None,
            ));
            continue;
        }
        let Some(kind_name) = product_kind(cell(cells, kind)) else {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("productType", "erp_import.unknown_type")),
                None,
            ));
            continue;
        };
        let Some(unit_code) = unit_of(cell(cells, unit)) else {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("unit", "erp_import.unknown_unit")),
                None,
            ));
            continue;
        };
        if unit_by_code(handle, unit_code).await?.is_none() {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("unit", "products.no_such_unit")),
                None,
            ));
            continue;
        }
        let sku_key = fold_key(handle, sku_cell).await?;
        let name_cell = cell(cells, name);
        let barcode_cell = cell(cells, barcode);
        let barcode_key = if barcode_cell.is_empty() {
            None
        } else {
            Some(fold_key(handle, barcode_cell).await?)
        };
        let mark = fingerprint(&[
            ("sku", sku_cell),
            ("name", name_cell),
            ("barcode", barcode_cell),
            ("kind", kind_name),
            ("unit", unit_code),
            ("hs", hs_cell),
        ]);
        match remembered(handle, "product", id).await? {
            Some(stored) if stored == mark => {
                hold(&mut skus, &mut barcodes, &sku_key, &barcode_key);
                part.skus.insert(id.to_string(), sku_cell.to_string());
                part.rows
                    .push(done("products", file, at, id, LEAVE, None, None));
            }
            Some(_) => {
                hold(&mut skus, &mut barcodes, &sku_key, &barcode_key);
                part.rows.push(done(
                    "products",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some(("", "erp_import.disagrees")),
                    None,
                ));
            }
            None => {
                if skus.contains(&sku_key) || !by_sku_or_barcode(handle, sku_cell).await?.is_empty()
                {
                    part.rows.push(done(
                        "products",
                        file,
                        at,
                        id,
                        REFUSE,
                        Some(("sku", "erp_import.sku_taken")),
                        None,
                    ));
                    continue;
                }
                if let Some(key) = &barcode_key
                    && (barcodes.contains(key)
                        || !by_sku_or_barcode(handle, barcode_cell).await?.is_empty())
                {
                    part.rows.push(done(
                        "products",
                        file,
                        at,
                        id,
                        REFUSE,
                        Some(("barcode", "products.barcode_taken")),
                        None,
                    ));
                    continue;
                }
                hold(&mut skus, &mut barcodes, &sku_key, &barcode_key);
                part.skus.insert(id.to_string(), sku_cell.to_string());
                part.rows
                    .push(done("products", file, at, id, CREATE, None, None));
                part.products.push(ProductDraft {
                    external_id: id.to_string(),
                    sku: sku_cell.to_string(),
                    name: name_cell.to_string(),
                    barcode: blank(barcode_cell),
                    customs_code: blank(hs_cell),
                    kind: kind_name.to_string(),
                    unit: unit_code.to_string(),
                    fingerprint: mark,
                });
            }
        }
    }
    Ok(part)
}

pub async fn accounts(handle: &Handle, table: &Table, file: &str) -> Result<Part> {
    let headers = Headers::new(&table.headers);
    let code = headers.require(&["code"], "code")?;
    let name = headers
        .find(&["accountname"])
        .or_else(|| headers.find(&["name"]));
    if name.is_none() {
        return Err(AppError::new("erp_import.missing_header").on_field("name"));
    }
    let kind = headers.require(&["type"], "type")?;
    let deprecated = headers.find(&["deprecated"]);
    let mut part = Part {
        unmapped: headers.unmapped(
            "accounts",
            file,
            &["code", "accountname", "name", "type", "deprecated"],
        ),
        ..Part::default()
    };
    let mut seen = BTreeSet::new();
    for (index, cells) in table.rows.iter().enumerate() {
        let at = (index + 2) as u32;
        let code_cell = cell(cells, code).to_ascii_uppercase();
        if code_cell.is_empty() {
            part.rows.push(done(
                "accounts",
                file,
                at,
                "",
                REFUSE,
                Some(("code", "field.required")),
                None,
            ));
            continue;
        }
        if !seen.insert(code_cell.clone()) {
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                REFUSE,
                Some(("code", "erp_import.duplicate_row")),
                None,
            ));
            continue;
        }
        if !code_shape(&code_cell) {
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                REFUSE,
                Some(("code", "accounting.bad_code")),
                None,
            ));
            continue;
        }
        if truthy(cell(cells, deprecated)) {
            part.accounts_skipped.insert(code_cell.clone());
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                SKIP,
                Some(("", "erp_import.deprecated")),
                None,
            ));
            continue;
        }
        let raw_type = cell(cells, kind).to_string();
        let mapped = account_kind(&raw_type);
        let kind = match mapped {
            Some("") => {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("type", "erp_import.off_balance")),
                    None,
                ));
                continue;
            }
            Some(kind) => kind,
            None => {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("type", "erp_import.unknown_type")),
                    None,
                ));
                continue;
            }
        };
        let theirs = cell(cells, name);
        let mark = fingerprint(&[("name", theirs), ("kind", kind)]);
        if let Some(stored) = remembered(handle, "account", &code_cell).await? {
            if stored == mark {
                note_account(&mut part, &code_cell, &raw_type);
                part.rows
                    .push(done("accounts", file, at, &code_cell, LEAVE, None, None));
            } else {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("", "erp_import.disagrees")),
                    None,
                ));
            }
            continue;
        }
        if let Some(existing) = account_by_code(handle, &code_cell).await? {
            if existing.kind != kind {
                part.rows.push(done(
                    "accounts",
                    file,
                    at,
                    &code_cell,
                    REFUSE,
                    Some(("type", "erp_import.kind_disagrees")),
                    None,
                ));
                continue;
            }
            let other = (theirs != existing.name).then(|| theirs.to_string());
            note_account(&mut part, &code_cell, &raw_type);
            part.rows
                .push(done("accounts", file, at, &code_cell, LEAVE, None, other));
            continue;
        }
        if theirs.is_empty() {
            part.rows.push(done(
                "accounts",
                file,
                at,
                &code_cell,
                REFUSE,
                Some(("name", "field.required")),
                None,
            ));
            continue;
        }
        note_account(&mut part, &code_cell, &raw_type);
        part.rows
            .push(done("accounts", file, at, &code_cell, CREATE, None, None));
        part.accounts.push(AccountDraft {
            code: code_cell,
            name: theirs.to_string(),
            kind: kind.to_string(),
            fingerprint: mark,
        });
    }
    Ok(part)
}

fn note_account(part: &mut Part, code: &str, raw_type: &str) {
    part.accounts_ready.insert(code.to_string());
    let side = account_side(raw_type);
    if !side.is_empty() {
        part.sides.insert(code.to_string(), side.to_string());
    }
}

/// Three digits, then optional dot-segments of one to six letters or digits.
/// `120` and `120.01` pass. `131200` does not, and is not rewritten.
pub(crate) fn code_shape(code: &str) -> bool {
    let mut parts = code.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    first.len() == 3
        && first.chars().all(|c| c.is_ascii_digit())
        && parts.all(|part| {
            (1..=6).contains(&part.len())
                && part
                    .chars()
                    .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
        })
}

fn product_kind(cell: &str) -> Option<&'static str> {
    match fold(cell).as_str() {
        "storableproduct" | "product" => Some("stocked"),
        "consumable" | "consu" => Some("consumable"),
        "service" => Some("service"),
        _ => None,
    }
}

fn unit_of(cell: &str) -> Option<&'static str> {
    match fold(cell).as_str() {
        "units" | "unit" | "pcs" | "adet" => Some("PCS"),
        "kg" | "kilogram" => Some("KG"),
        "g" | "gram" => Some("G"),
        "t" | "ton" | "tonne" => Some("TON"),
        "l" | "litre" | "liter" => Some("L"),
        "ml" | "millilitre" | "milliliter" => Some("ML"),
        "m" | "metre" | "meter" => Some("M"),
        "cm" => Some("CM"),
        "h" | "hour" | "hours" => Some("H"),
        _ => None,
    }
}

/// `receivable`, `payable`, or nothing. Folding both into asset and
/// liability would make every liability demand a partner.
pub(crate) fn account_side(cell: &str) -> &'static str {
    match fold_letters(cell).as_str() {
        "receivable" | "assetreceivable" => "receivable",
        "payable" => "payable",
        _ => "",
    }
}

/// `""` is off-balance, which is refused rather than mapped.
fn account_kind(cell: &str) -> Option<&'static str> {
    match fold_letters(cell).as_str() {
        "receivable" | "bankandcash" | "currentassets" | "noncurrentassets" | "prepayments"
        | "fixedassets" | "assetreceivable" | "assetcurrent" => Some("asset"),
        "payable" | "creditcard" | "currentliabilities" | "noncurrentliabilities" => {
            Some("liability")
        }
        "equity" | "currentyearearnings" => Some("equity"),
        "income" | "otherincome" => Some("income"),
        "expense" | "expenses" | "depreciation" | "costofrevenue" => Some("expense"),
        "offbalancesheet" => Some(""),
        _ => None,
    }
}

fn side(flag: &str, rank: &str, field: &'static str) -> std::result::Result<bool, &'static str> {
    let flagged = flag_of(flag).map_err(|()| field)?;
    let ranked = if rank.is_empty() {
        false
    } else {
        let Ok(value) = Decimal::from_str_exact(rank) else {
            return Err(field);
        };
        value > Decimal::ZERO
    };
    Ok(flagged.unwrap_or(false) || ranked)
}

fn flag_of(cell: &str) -> std::result::Result<Option<bool>, ()> {
    if cell.is_empty() {
        return Ok(None);
    }
    match fold(cell).as_str() {
        "yes" | "true" | "1" | "evet" | "x" => Ok(Some(true)),
        "no" | "false" | "0" | "hayir" | "yok" => Ok(Some(false)),
        _ => Err(()),
    }
}

fn truthy(cell: &str) -> bool {
    matches!(fold(cell).as_str(), "yes" | "true" | "1" | "evet")
}

pub(crate) struct Headers {
    raw: Vec<String>,
    folded: Vec<String>,
}

impl Headers {
    pub(crate) fn new(headers: &[String]) -> Self {
        Self {
            folded: headers.iter().map(|header| fold(header)).collect(),
            raw: headers.to_vec(),
        }
    }

    pub(crate) fn find(&self, names: &[&str]) -> Option<usize> {
        self.folded
            .iter()
            .position(|header| names.contains(&header.as_str()))
    }

    pub(crate) fn require(&self, names: &[&str], field: &str) -> Result<usize> {
        self.find(names)
            .ok_or_else(|| AppError::new("erp_import.missing_header").on_field(field))
    }

    pub(crate) fn unmapped(&self, role: &str, file: &str, known: &[&str]) -> Vec<Unmapped> {
        let mut listed = Vec::new();
        let mut once = BTreeSet::new();
        for (header, raw) in self.folded.iter().zip(self.raw.iter()) {
            if known.contains(&header.as_str()) || !once.insert(header.clone()) {
                continue;
            }
            listed.push(Unmapped {
                role: role.to_string(),
                file: file.to_string(),
                header: raw.clone(),
            });
        }
        listed
    }
}

pub(crate) fn cell(row: &[String], index: impl Into<Option<usize>>) -> &str {
    index
        .into()
        .and_then(|index| row.get(index))
        .map(String::as_str)
        .unwrap_or("")
        .trim()
}

pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '_')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub(crate) fn fold_letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub(crate) fn done(
    role: &str,
    file: &str,
    row: u32,
    external_id: &str,
    outcome: &str,
    why: Option<(&str, &str)>,
    detail: Option<String>,
) -> Row {
    Row {
        role: role.to_string(),
        file: file.to_string(),
        row,
        external_id: external_id.to_string(),
        outcome: outcome.to_string(),
        // An empty field means the code stands alone (a skip names no column).
        field: why.and_then(|(field, _)| (!field.is_empty()).then(|| field.to_string())),
        code: why.map(|(_, code)| code.to_string()),
        detail,
        open: None,
        rate: None,
    }
}

fn hold(
    skus: &mut BTreeSet<String>,
    barcodes: &mut BTreeSet<String>,
    sku_key: &str,
    barcode_key: &Option<String>,
) {
    skus.insert(sku_key.to_string());
    if let Some(key) = barcode_key {
        barcodes.insert(key.clone());
    }
}

fn blank(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

/// The hash a second load compares. The lines are the values, never stored
/// beside the link as themselves.
pub(crate) fn fingerprint(pairs: &[(&str, &str)]) -> String {
    let mut text = String::new();
    for (key, value) in pairs {
        text.push_str(key);
        text.push('=');
        text.push_str(value);
        text.push('\n');
    }
    xlarge_platform::identity::digest_of(&text)
}

/// The record a previous commit stored for this External ID.
pub(crate) async fn linked(
    handle: &Handle,
    kind: &str,
    external_id: &str,
) -> Result<Option<String>> {
    let found: Option<String> = handle
        .conn()
        .query(
            "SELECT VALUE record_id FROM ONLY erp_import_link
             WHERE kind = $kind AND external_id = $external_id",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found)
}

pub(crate) async fn remembered(
    handle: &Handle,
    kind: &str,
    external_id: &str,
) -> Result<Option<String>> {
    let found: Option<String> = handle
        .conn()
        .query(
            "SELECT VALUE fingerprint FROM ONLY erp_import_link
             WHERE kind = $kind AND external_id = $external_id",
        )
        .bind(("kind", kind.to_string()))
        .bind(("external_id", external_id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(found)
}

async fn is_email(handle: &Handle, email: &str) -> Result<bool> {
    // The partner table's own check (`string::is_email`), so a dry run refuses
    // the address the write would refuse and no second rule grows beside it.
    let mut response = handle
        .conn()
        .query("RETURN string::is_email($email)")
        .bind(("email", email.to_string()))
        .await
        .map_err(AppError::from)?;
    let ok: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(ok.unwrap_or(false))
}

async fn fold_key(handle: &Handle, text: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("RETURN fn::fold_key($text)")
        .bind(("text", text.to_string()))
        .await
        .map_err(AppError::from)?;
    let folded: Option<String> = response.take(0).map_err(AppError::from)?;
    folded.ok_or_else(|| AppError::internal("action.bad_output"))
}
