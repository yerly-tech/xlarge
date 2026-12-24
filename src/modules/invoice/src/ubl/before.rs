//! The file as it was written for an invoice or a note issued before the
//! writer followed the tax authority's rules of December 2026. An issued
//! document keeps its file, so this writer stays as it was: nothing here is
//! corrected, and nothing issued since is written by it.

use rust_decimal::Decimal;

use super::{amount, esc, scheme, unit_code, uuid_of};
use crate::model::{Identity, Invoice};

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
        if withholds(invoice) {
            "TEVKIFATIADE"
        } else {
            "IADE"
        }
    } else if invoice.row.registered_export {
        "IHRACKAYITLI"
    } else if withholds(invoice) {
        "TEVKIFAT"
    } else if invoice.row.profile.as_deref() == Some("export") {
        "ISTISNA"
    } else {
        "SATIS"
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

fn withholding_shares(invoice: &Invoice) -> Vec<WithholdingShare> {
    let mut shares: Vec<WithholdingShare> = Vec::new();
    for line in &invoice.lines {
        let Some(code) = line.row.withholding_code.as_deref() else {
            continue;
        };
        let fraction = line.row.withholding_fraction.unwrap_or(Decimal::ZERO);
        match shares.iter_mut().find(|share| share.code == code) {
            Some(share) => {
                share.taxable += line.vat;
                share.withheld += line.withheld;
            }
            None => shares.push(WithholdingShare {
                code: code.to_string(),
                fraction,
                taxable: line.vat,
                withheld: line.withheld,
            }),
        }
    }
    shares
}

fn withholding_percent(fraction: Decimal) -> Decimal {
    (fraction * Decimal::ONE_HUNDRED).normalize()
}

/// The tax category of one withholding code: the code copied from the table
/// is the TaxTypeCode GIB names.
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

/// Document-level WithholdingTaxTotal: one block, a subtotal per code.
fn withholding_total(invoice: &Invoice, currency: &str) -> String {
    let shares = withholding_shares(invoice);
    if shares.is_empty() {
        return String::new();
    }
    let mut out = String::from("<cac:WithholdingTaxTotal>");
    out += &amount("TaxAmount", invoice.withheld, currency);
    for share in &shares {
        out += &withholding_subtotal(share, currency);
    }
    out += "</cac:WithholdingTaxTotal>";
    out
}

fn line_withholding(line: &crate::model::Line, currency: &str) -> String {
    let Some(code) = line.row.withholding_code.as_deref() else {
        return String::new();
    };
    withholding_total_of(
        &WithholdingShare {
            code: code.to_string(),
            fraction: line.row.withholding_fraction.unwrap_or(Decimal::ZERO),
            taxable: line.vat,
            withheld: line.withheld,
        },
        currency,
    )
}

fn withholding_total_of(share: &WithholdingShare, currency: &str) -> String {
    let mut out = String::from("<cac:WithholdingTaxTotal>");
    out += &amount("TaxAmount", share.withheld, currency);
    out += &withholding_subtotal(share, currency);
    out += "</cac:WithholdingTaxTotal>";
    out
}

/// The same file with a GLN on each party that has one. The tax number stays
/// first; the GLN is a second `cac:PartyIdentification`.
pub(super) fn document_with_gln(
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
    x += &withholding_total(invoice, currency);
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
        x += &line_withholding(line, currency);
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

/// A price note as UBL-TR (spec 178), as it was written then.
pub(super) fn note_document(
    note: &crate::notes::Note,
    invoice: &Invoice,
    seller: &Identity,
) -> String {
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
    if debit {
        x += "<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode>";
        x += &format!(
            "<cbc:Note>{}</cbc:Note>",
            esc(&format!("Debit note for invoice {original_number}"))
        );
    } else {
        x += "<cbc:InvoiceTypeCode>IADE</cbc:InvoiceTypeCode>";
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
    x += "<cac:LegalMonetaryTotal>";
    x += &amount("LineExtensionAmount", note.net, currency);
    x += &amount("TaxExclusiveAmount", note.net, currency);
    x += &amount("TaxInclusiveAmount", note.gross, currency);
    x += &amount("PayableAmount", note.gross, currency);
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
