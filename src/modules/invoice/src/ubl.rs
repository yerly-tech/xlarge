//! An issued invoice as UBL-TR 1.2 (spec 020, spec 178): the file an integrator
//! sends to the tax authority. Written here, sent by the enterprise module (P5).
//!
//! The profile is the invoice's — TEMELFATURA for e-Fatura, EARSIVFATURA for
//! e-Archive, IHRACAT for an export — and so are the seller's and the buyer's
//! identities, the lines, VAT by rate, withholding (TEVKIFAT and
//! WithholdingTaxTotal, from the line's code copied off the withholding table)
//! and the totals. Its UUID is the invoice's own id read as the 128 bits it is,
//! so the file written twice is the same file.

use rust_decimal::Decimal;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::model::{Identity, Invoice};

/// Text as XML carries it.
fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Control characters other than tab and line ends are not XML.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// The invoice's id as a UUID: the ULID's 128 bits, grouped 8-4-4-4-12.
pub fn uuid_of(id: &str) -> String {
    let bits = ulid::Ulid::from_string(id).map(|ulid| ulid.0).unwrap_or(0);
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// A unit as UN/ECE Recommendation 20 names it, which UBL asks for.
fn unit_code(unit: Option<&str>) -> &'static str {
    match unit.unwrap_or("").to_ascii_uppercase().as_str() {
        "KG" => "KGM",
        "G" => "GRM",
        "MG" => "MGM",
        "TON" | "T" => "TNE",
        "L" => "LTR",
        "ML" => "MLT",
        "M" => "MTR",
        "M2" => "MTK",
        "M3" => "MTQ",
        "H" | "HOUR" => "HUR",
        "DAY" => "DAY",
        _ => "C62",
    }
}

fn scheme(tax_number: Option<&str>) -> &'static str {
    match tax_number.map(str::len) {
        Some(11) => "TCKN",
        _ => "VKN",
    }
}

fn amount(tag: &str, value: Decimal, currency: &str) -> String {
    format!(
        r#"<cbc:{tag} currencyID="{}">{value}</cbc:{tag}>"#,
        esc(currency)
    )
}

struct PartyOf<'a> {
    tax_number: Option<&'a str>,
    /// GS1 GLN, written after the tax number when the partner has one.
    gln: Option<&'a str>,
    name: &'a str,
    address: Option<&'a str>,
    city: Option<&'a str>,
    country: &'a str,
    tax_office: Option<&'a str>,
}

fn party(of: &PartyOf<'_>) -> String {
    let mut out = String::from("<cac:Party>");
    if let Some(number) = of.tax_number {
        out += &format!(
            r#"<cac:PartyIdentification><cbc:ID schemeID="{}">{}</cbc:ID></cac:PartyIdentification>"#,
            scheme(Some(number)),
            esc(number)
        );
    }
    if let Some(gln) = of.gln.map(str::trim).filter(|gln| !gln.is_empty()) {
        out += &format!(
            r#"<cac:PartyIdentification><cbc:ID schemeID="GLN">{gln}</cbc:ID></cac:PartyIdentification>"#,
            gln = esc(gln)
        );
    }
    out += &format!(
        "<cac:PartyName><cbc:Name>{}</cbc:Name></cac:PartyName>",
        esc(of.name)
    );
    out += "<cac:PostalAddress>";
    if let Some(address) = of.address {
        out += &format!("<cbc:StreetName>{}</cbc:StreetName>", esc(address));
    }
    out += &format!(
        "<cbc:CityName>{}</cbc:CityName><cac:Country><cbc:IdentificationCode>{}</cbc:IdentificationCode></cac:Country>",
        esc(of.city.unwrap_or("")),
        esc(of.country)
    );
    out += "</cac:PostalAddress>";
    if let Some(office) = of.tax_office {
        out += &format!(
            "<cac:PartyTaxScheme><cac:TaxScheme><cbc:Name>{}</cbc:Name></cac:TaxScheme></cac:PartyTaxScheme>",
            esc(office)
        );
    }
    out += "</cac:Party>";
    out
}

/// The tax category of one rate: KDV (0015), with the exemption code an
/// export carries.
fn category(exemption: Option<&str>) -> String {
    let mut out = String::from("<cac:TaxCategory>");
    if let Some(code) = exemption {
        out += &format!(
            "<cbc:TaxExemptionReasonCode>{}</cbc:TaxExemptionReasonCode>",
            esc(code)
        );
    }
    out += "<cac:TaxScheme><cbc:Name>KDV</cbc:Name><cbc:TaxTypeCode>0015</cbc:TaxTypeCode></cac:TaxScheme></cac:TaxCategory>";
    out
}

/// The UBL-TR type (spec 178): a withheld return is TEVKIFATIADE, a return is
/// IADE, a registered export is IHRACKAYITLI, a sale that withholds is
/// TEVKIFAT, an export is ISTISNA, anything else is SATIS.
fn type_code(invoice: &Invoice) -> &'static str {
    if invoice.row.kind == "return" {
        sale_or_return(true, withholds(invoice))
    } else if invoice.row.registered_export {
        "IHRACKAYITLI"
    } else if !withholds(invoice) && invoice.row.profile.as_deref() == Some("export") {
        "ISTISNA"
    } else {
        sale_or_return(false, withholds(invoice))
    }
}

fn sale_or_return(returning: bool, withheld: bool) -> &'static str {
    match (returning, withheld) {
        (true, true) => "TEVKIFATIADE",
        (true, false) => "IADE",
        (false, true) => "TEVKIFAT",
        (false, false) => "SATIS",
    }
}

fn withholds(invoice: &Invoice) -> bool {
    invoice
        .lines
        .iter()
        .any(|line| line.row.withholding_code.is_some())
}

/// One withholding code's share of the VAT, grouped the way VAT is grouped.
struct WithholdingShare {
    code: String,
    fraction: Decimal,
    taxable: Decimal,
    withheld: Decimal,
}

impl WithholdingShare {
    fn invoice_line(line: &crate::model::Line) -> Option<Self> {
        Some(Self {
            code: line.row.withholding_code.clone()?,
            fraction: line.row.withholding_fraction?,
            taxable: line.vat,
            withheld: line.withheld,
        })
    }

    fn note_line(line: &crate::notes::NoteLine) -> Option<Self> {
        Some(Self {
            code: line.withholding_code.clone()?,
            fraction: line.withholding_fraction?,
            taxable: line.vat,
            withheld: line.withheld,
        })
    }
}

fn withholding_percent(fraction: Decimal) -> Decimal {
    (fraction * Decimal::ONE_HUNDRED).normalize()
}

/// The tax category of one withholding code: the code copied from the table
/// is the TaxTypeCode the revenue administration names.
fn withholding_category(code: &str) -> String {
    format!(
        "<cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV Tevkifat</cbc:Name><cbc:TaxTypeCode>{}</cbc:TaxTypeCode></cac:TaxScheme></cac:TaxCategory>",
        esc(code)
    )
}

fn withholding_subtotal(share: &WithholdingShare, currency: &str) -> String {
    let mut out = String::from("<cac:TaxSubtotal>");
    out += &amount("TaxableAmount", share.taxable, currency);
    out += &amount("TaxAmount", share.withheld, currency);
    out += &format!(
        "<cbc:Percent>{}</cbc:Percent>",
        withholding_percent(share.fraction)
    );
    out += &withholding_category(&share.code);
    out += "</cac:TaxSubtotal>";
    out
}

impl WithholdingShare {
    /// Whether the two add up to a tax the revenue administration still takes
    /// for its base: within one smallest amount. Rounded lines can add up past it.
    fn adds_up_with(&self, other: &Self) -> bool {
        let due = (self.taxable + other.taxable) * self.fraction;
        let unit = Decimal::new(1, other.withheld.scale());
        (self.withheld + other.withheld - due).abs() <= unit
    }
}

/// Document-level WithholdingTaxTotal: one block, a subtotal per code. On a
/// note (`within`) a line that would take its code's subtotal out of the range
/// has one of its own, as each line's VAT has.
fn withholding_total(
    lines: impl Iterator<Item = WithholdingShare>,
    withheld: Decimal,
    currency: &str,
    within: bool,
) -> String {
    let mut shares: Vec<WithholdingShare> = Vec::new();
    for line in lines {
        match shares.iter_mut().find(|share| {
            share.code == line.code
                && share.fraction == line.fraction
                && (!within || share.adds_up_with(&line))
        }) {
            Some(share) => {
                share.taxable += line.taxable;
                share.withheld += line.withheld;
            }
            None => shares.push(line),
        }
    }
    if shares.is_empty() {
        return String::new();
    }
    let mut out = String::from("<cac:WithholdingTaxTotal>");
    out += &amount("TaxAmount", withheld, currency);
    for share in &shares {
        out += &withholding_subtotal(share, currency);
    }
    out += "</cac:WithholdingTaxTotal>";
    out
}

fn line_withholding(share: Option<WithholdingShare>, currency: &str) -> String {
    let Some(share) = share else {
        return String::new();
    };
    let mut out = String::from("<cac:WithholdingTaxTotal>");
    out += &amount("TaxAmount", share.withheld, currency);
    out += &withholding_subtotal(&share, currency);
    out += "</cac:WithholdingTaxTotal>";
    out
}

/// The whole file, without a GLN. Callers that already hold the file's shape
/// stay on this; the action and the mailing look the numbers up.
pub fn document(invoice: &Invoice, seller: &Identity) -> String {
    document_with_gln(invoice, seller, None, None)
}

/// The same file with a GLN on each party that has one. The tax number stays
/// first; the GLN is a second `cac:PartyIdentification`.
pub fn document_with_gln(
    invoice: &Invoice,
    seller: &Identity,
    supplier_gln: Option<&str>,
    customer_gln: Option<&str>,
) -> String {
    let row = &invoice.row;
    let currency = row.currency.as_str();
    let profile = match row.profile.as_deref() {
        Some("efatura") => "TEMELFATURA",
        Some("ticari") => "TICARIFATURA",
        Some("kamu") => "KAMU",
        Some("export") => "IHRACAT",
        _ => "EARSIVFATURA",
    };
    let exempt = row.profile.as_deref() == Some("export");
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x += r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">"#;
    x += "<cbc:UBLVersionID>2.1</cbc:UBLVersionID><cbc:CustomizationID>TR1.2</cbc:CustomizationID>";
    x += &format!("<cbc:ProfileID>{profile}</cbc:ProfileID>");
    x += &format!(
        "<cbc:ID>{}</cbc:ID>",
        esc(row.number.as_deref().unwrap_or(""))
    );
    x += "<cbc:CopyIndicator>false</cbc:CopyIndicator>";
    x += &format!("<cbc:UUID>{}</cbc:UUID>", uuid_of(&row.id));
    x += &format!(
        "<cbc:IssueDate>{}</cbc:IssueDate>",
        esc(row.issued_on.as_deref().unwrap_or(&row.written_on))
    );
    // A return to a supplier is IADE (spec 025). A sale that withholds is
    // TEVKIFAT, from the line's code copied off the withholding table (spec 178).
    let returned = row.kind == "return";
    x += &format!(
        "<cbc:InvoiceTypeCode>{}</cbc:InvoiceTypeCode>",
        type_code(invoice)
    );
    if let Some(note) = &row.note {
        x += &format!("<cbc:Note>{}</cbc:Note>", esc(note));
    }
    x += &format!(
        "<cbc:DocumentCurrencyCode>{}</cbc:DocumentCurrencyCode>",
        esc(currency)
    );
    let rounding = invoice.row.rounding;
    let line_count = invoice.lines.len() + usize::from(!rounding.is_zero());
    x += &format!("<cbc:LineCountNumeric>{line_count}</cbc:LineCountNumeric>",);
    // The supplier's own invoice a return undoes, as GIB asks of an IADE.
    if let (true, Some(number), Some(day)) = (returned, &row.refers_to_number, &row.refers_to_date)
    {
        x += &format!(
            "<cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>{}</cbc:ID><cbc:IssueDate>{}</cbc:IssueDate></cac:InvoiceDocumentReference></cac:BillingReference>",
            esc(number),
            esc(day)
        );
    }
    if let (Some(rate), Some(day)) = (row.rate, &row.rate_day) {
        x += &format!(
            "<cac:PricingExchangeRate><cbc:SourceCurrencyCode>{}</cbc:SourceCurrencyCode><cbc:TargetCurrencyCode>{}</cbc:TargetCurrencyCode><cbc:CalculationRate>{}</cbc:CalculationRate><cbc:Date>{}</cbc:Date></cac:PricingExchangeRate>",
            esc(currency),
            esc(&row.base_currency),
            rate.normalize(),
            esc(day)
        );
    }
    x += "<cac:AccountingSupplierParty>";
    x += &party(&PartyOf {
        tax_number: seller.tax_number.as_deref(),
        gln: supplier_gln,
        name: seller.legal_name.as_deref().unwrap_or(""),
        address: seller.address.as_deref(),
        city: seller.city.as_deref(),
        country: "TR",
        tax_office: seller.tax_office.as_deref(),
    });
    x += "</cac:AccountingSupplierParty><cac:AccountingCustomerParty>";
    x += &party(&PartyOf {
        tax_number: row.customer_tax_number.as_deref(),
        gln: customer_gln,
        name: &row.customer_name,
        address: row.customer_address.as_deref(),
        city: row.customer_city.as_deref(),
        country: &row.customer_country,
        tax_office: row.customer_tax_office.as_deref(),
    });
    x += "</cac:AccountingCustomerParty>";
    x += &format!(
        "<cac:PaymentTerms><cbc:PaymentDueDate>{}</cbc:PaymentDueDate></cac:PaymentTerms>",
        esc(&row.due_on)
    );
    if let Some(term) = &row.incoterm {
        x += &format!(
            "<cac:DeliveryTerms><cbc:ID>{}</cbc:ID></cac:DeliveryTerms>",
            esc(term)
        );
    }
    x += "<cac:TaxTotal>";
    x += &amount("TaxAmount", invoice.vat, currency);
    for share in &invoice.vat_by_rate {
        x += "<cac:TaxSubtotal>";
        x += &amount("TaxableAmount", share.base, currency);
        x += &amount("TaxAmount", share.vat, currency);
        x += &format!("<cbc:Percent>{}</cbc:Percent>", share.rate.normalize());
        x += &category(if exempt { Some("301") } else { None });
        x += "</cac:TaxSubtotal>";
    }
    x += "</cac:TaxTotal>";
    // WithholdingTaxTotal from the codes the lines already carry, copied from
    // the withholding table. PayableAmount is the gross less that withheld VAT
    // (spec 163, spec 178).
    x += &withholding_total(
        invoice
            .lines
            .iter()
            .filter_map(WithholdingShare::invoice_line),
        invoice.withheld,
        currency,
        false,
    );
    // The cash-rounding plug is part of the extension and of what is payable,
    // and it carries no VAT (spec 178).
    let extension = invoice.net + rounding;
    x += "<cac:LegalMonetaryTotal>";
    x += &amount("LineExtensionAmount", extension, currency);
    x += &amount("TaxExclusiveAmount", extension, currency);
    x += &amount("TaxInclusiveAmount", invoice.gross, currency);
    x += &amount("PayableAmount", invoice.gross - invoice.withheld, currency);
    x += "</cac:LegalMonetaryTotal>";
    for line in &invoice.lines {
        let l = &line.row;
        x += "<cac:InvoiceLine>";
        x += &format!("<cbc:ID>{}</cbc:ID>", l.position);
        x += &format!(
            r#"<cbc:InvoicedQuantity unitCode="{}">{}</cbc:InvoicedQuantity>"#,
            unit_code(l.unit.as_deref()),
            l.qty.normalize()
        );
        x += &amount("LineExtensionAmount", line.net, currency);
        x += "<cac:TaxTotal>";
        x += &amount("TaxAmount", line.vat, currency);
        x += "<cac:TaxSubtotal>";
        x += &amount("TaxableAmount", line.net, currency);
        x += &amount("TaxAmount", line.vat, currency);
        x += &format!("<cbc:Percent>{}</cbc:Percent>", l.vat_rate.normalize());
        x += &category(l.exemption_code.as_deref());
        x += "</cac:TaxSubtotal></cac:TaxTotal>";
        x += &line_withholding(WithholdingShare::invoice_line(line), currency);
        x += &format!("<cac:Item><cbc:Name>{}</cbc:Name>", esc(&l.description));
        if let Some(code) = &l.customs_code {
            x += &format!(
                r#"<cac:CommodityClassification><cbc:ItemClassificationCode listID="GTIP">{}</cbc:ItemClassificationCode></cac:CommodityClassification>"#,
                esc(code)
            );
        }
        x += "</cac:Item><cac:Price>";
        x += &amount("PriceAmount", l.unit_price, currency);
        x += "</cac:Price></cac:InvoiceLine>";
    }
    if !rounding.is_zero() {
        x += "<cac:InvoiceLine>";
        x += "<cbc:ID>Rounding</cbc:ID>";
        x += r#"<cbc:InvoicedQuantity unitCode="C62">1</cbc:InvoicedQuantity>"#;
        x += &amount("LineExtensionAmount", rounding, currency);
        x += "<cac:TaxTotal>";
        x += &amount("TaxAmount", Decimal::ZERO, currency);
        x += "<cac:TaxSubtotal>";
        x += &amount("TaxableAmount", rounding, currency);
        x += &amount("TaxAmount", Decimal::ZERO, currency);
        x += "<cbc:Percent>0</cbc:Percent>";
        x += &category(None);
        x += "</cac:TaxSubtotal></cac:TaxTotal>";
        x += "<cac:Item><cbc:Name>Rounding</cbc:Name></cac:Item><cac:Price>";
        x += &amount("PriceAmount", rounding, currency);
        x += "</cac:Price></cac:InvoiceLine>";
    }
    x += "</Invoice>";
    x
}

/// A price note as UBL-TR (spec 178).
///
/// A credit uses the return type and names the invoice in BillingReference.
/// A debit uses the sale type and names the original in a note.
/// Both carry withholding at line and document level when applicable.
/// Only the payable amount deducts it from the tax-inclusive total.
///
/// The stored lines have no quantity. UBL requires InvoicedQuantity, so the
/// file writes quantity 1 and unit C62, with the price equal to the net.
/// That quantity is the file's, not a stock movement.
pub fn note_document(note: &crate::notes::Note, invoice: &Invoice, seller: &Identity) -> String {
    let currency = note.currency.as_str();
    let profile = match note.profile.as_str() {
        "efatura" => "TEMELFATURA",
        "ticari" => "TICARIFATURA",
        "kamu" => "KAMU",
        "export" => "IHRACAT",
        _ => "EARSIVFATURA",
    };
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x += r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">"#;
    x += "<cbc:UBLVersionID>2.1</cbc:UBLVersionID><cbc:CustomizationID>TR1.2</cbc:CustomizationID>";
    x += &format!("<cbc:ProfileID>{profile}</cbc:ProfileID>");
    x += &format!("<cbc:ID>{}</cbc:ID>", esc(&note.number));
    x += "<cbc:CopyIndicator>false</cbc:CopyIndicator>";
    x += &format!("<cbc:UUID>{}</cbc:UUID>", uuid_of(&note.id));
    x += &format!("<cbc:IssueDate>{}</cbc:IssueDate>", esc(&note.issued_on));
    let debit = note.direction == "debit";
    let original_number = invoice.row.number.as_deref().unwrap_or("");
    let kind = sale_or_return(
        !debit,
        note.lines
            .iter()
            .any(|line| line.withholding_code.is_some()),
    );
    x += &format!("<cbc:InvoiceTypeCode>{kind}</cbc:InvoiceTypeCode>");
    if debit {
        x += &format!(
            "<cbc:Note>{}</cbc:Note>",
            esc(&format!("Debit note for invoice {original_number}"))
        );
    }
    if let Some(text) = &note.note {
        x += &format!("<cbc:Note>{}</cbc:Note>", esc(text));
    }
    x += &format!(
        "<cbc:DocumentCurrencyCode>{}</cbc:DocumentCurrencyCode>",
        esc(currency)
    );
    x += &format!(
        "<cbc:LineCountNumeric>{}</cbc:LineCountNumeric>",
        note.lines.len()
    );
    let original_day = invoice
        .row
        .issued_on
        .as_deref()
        .unwrap_or(&invoice.row.written_on);
    if !debit {
        x += &format!(
            "<cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>{}</cbc:ID><cbc:IssueDate>{}</cbc:IssueDate></cac:InvoiceDocumentReference></cac:BillingReference>",
            esc(original_number),
            esc(original_day)
        );
    }
    x += "<cac:AccountingSupplierParty>";
    x += &party(&PartyOf {
        tax_number: seller.tax_number.as_deref(),
        gln: None,
        name: seller.legal_name.as_deref().unwrap_or(""),
        address: seller.address.as_deref(),
        city: seller.city.as_deref(),
        country: "TR",
        tax_office: seller.tax_office.as_deref(),
    });
    x += "</cac:AccountingSupplierParty><cac:AccountingCustomerParty>";
    x += &party(&PartyOf {
        tax_number: invoice.row.customer_tax_number.as_deref(),
        gln: None,
        name: &invoice.row.customer_name,
        address: invoice.row.customer_address.as_deref(),
        city: invoice.row.customer_city.as_deref(),
        country: &invoice.row.customer_country,
        tax_office: invoice.row.customer_tax_office.as_deref(),
    });
    x += "</cac:AccountingCustomerParty>";
    x += "<cac:TaxTotal>";
    x += &amount("TaxAmount", note.vat, currency);
    for line in &note.lines {
        x += "<cac:TaxSubtotal>";
        x += &amount("TaxableAmount", line.net, currency);
        x += &amount("TaxAmount", line.vat, currency);
        x += &format!("<cbc:Percent>{}</cbc:Percent>", line.vat_rate.normalize());
        x += &category(line.exemption_code.as_deref());
        x += "</cac:TaxSubtotal>";
    }
    x += "</cac:TaxTotal>";
    x += &withholding_total(
        note.lines.iter().filter_map(WithholdingShare::note_line),
        note.withheld,
        currency,
        true,
    );
    x += "<cac:LegalMonetaryTotal>";
    x += &amount("LineExtensionAmount", note.net, currency);
    x += &amount("TaxExclusiveAmount", note.net, currency);
    x += &amount("TaxInclusiveAmount", note.gross, currency);
    x += &amount("PayableAmount", note.gross - note.withheld, currency);
    x += "</cac:LegalMonetaryTotal>";
    for line in &note.lines {
        x += "<cac:InvoiceLine>";
        x += &format!("<cbc:ID>{}</cbc:ID>", line.position);
        x += r#"<cbc:InvoicedQuantity unitCode="C62">1</cbc:InvoicedQuantity>"#;
        x += &amount("LineExtensionAmount", line.net, currency);
        x += "<cac:TaxTotal>";
        x += &amount("TaxAmount", line.vat, currency);
        x += "<cac:TaxSubtotal>";
        x += &amount("TaxableAmount", line.net, currency);
        x += &amount("TaxAmount", line.vat, currency);
        x += &format!("<cbc:Percent>{}</cbc:Percent>", line.vat_rate.normalize());
        x += &category(line.exemption_code.as_deref());
        x += "</cac:TaxSubtotal></cac:TaxTotal>";
        x += &line_withholding(WithholdingShare::note_line(line), currency);
        x += &format!(
            "<cac:Item><cbc:Name>{}</cbc:Name></cac:Item>",
            esc(&line.description)
        );
        x += "<cac:Price>";
        x += &amount("PriceAmount", line.net, currency);
        x += "</cac:Price></cac:InvoiceLine>";
    }
    x += "</Invoice>";
    x
}

/// The file the action and the mailing hand out. A GLN is read from the
/// partner when the file is written: the customer's own, and, when the seller
/// has a tax number, a partner who carries that number. It is not copied onto
/// the invoice, so a later change of the partner is what the next file says.
pub async fn file(handle: &Handle, invoice: &Invoice, seller: &Identity) -> Result<String> {
    let customer = xlarge_module_partners::published::gln_of(handle, &invoice.row.partner).await?;
    let supplier = match seller
        .tax_number
        .as_deref()
        .map(str::trim)
        .filter(|number| !number.is_empty())
    {
        Some(tax) => xlarge_module_partners::published::gln_for_tax_number(handle, tax).await?,
        None => None,
    };
    Ok(document_with_gln(
        invoice,
        seller,
        supplier.as_deref(),
        customer.as_deref(),
    ))
}
