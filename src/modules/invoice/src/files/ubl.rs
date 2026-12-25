use rust_decimal::Decimal;

use crate::model::{Identity, Invoice, Line};

use super::shared::{
    buyer_reference, category, country_code, esc, money, price, price_of, shares, type_code,
    unit_code, vat_id,
};
use super::{
    BILLING_PROFILE, FileExtras, PEPPOL_CUSTOMIZATION, PartyAddress, XRECHNUNG_CUSTOMIZATION,
};

pub(super) fn ubl(
    invoice: &Invoice,
    seller: &Identity,
    extras: &FileExtras<'_>,
    rounding: Decimal,
    xrechnung: bool,
) -> String {
    let row = &invoice.row;
    let currency = row.currency.as_str();
    let number = row.number.as_deref().unwrap_or("");
    let issued = row.issued_on.as_deref().unwrap_or(&row.written_on);
    let customization = if xrechnung {
        XRECHNUNG_CUSTOMIZATION
    } else {
        PEPPOL_CUSTOMIZATION
    };
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x.push_str(
        r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">"#,
    );
    x.push_str("<cbc:UBLVersionID>2.1</cbc:UBLVersionID>");
    x.push_str(&format!(
        "<cbc:CustomizationID>{customization}</cbc:CustomizationID>"
    ));
    x.push_str(&format!("<cbc:ProfileID>{BILLING_PROFILE}</cbc:ProfileID>"));
    x.push_str(&format!("<cbc:ID>{}</cbc:ID>", esc(number)));
    x.push_str(&format!("<cbc:IssueDate>{}</cbc:IssueDate>", esc(issued)));
    x.push_str(&format!("<cbc:DueDate>{}</cbc:DueDate>", esc(&row.due_on)));
    x.push_str(&format!(
        "<cbc:InvoiceTypeCode>{}</cbc:InvoiceTypeCode>",
        type_code(invoice)
    ));
    if let Some(note) = row.note.as_deref().filter(|note| !note.trim().is_empty()) {
        x.push_str(&format!("<cbc:Note>{}</cbc:Note>", esc(note.trim())));
    }
    x.push_str(&format!(
        "<cbc:DocumentCurrencyCode>{}</cbc:DocumentCurrencyCode>",
        esc(currency)
    ));
    if xrechnung {
        x.push_str(&format!(
            "<cbc:BuyerReference>{}</cbc:BuyerReference>",
            esc(&buyer_reference(invoice, extras.buyer_reference))
        ));
    }
    if row.kind == "return"
        && let (Some(referred), Some(day)) = (&row.refers_to_number, &row.refers_to_date)
    {
        x.push_str(&format!(
            "<cac:BillingReference><cac:InvoiceDocumentReference><cbc:ID>{}</cbc:ID><cbc:IssueDate>{}</cbc:IssueDate></cac:InvoiceDocumentReference></cac:BillingReference>",
            esc(referred),
            esc(day)
        ));
    }
    x.push_str("<cac:AccountingSupplierParty>");
    x.push_str(&party(
        seller.legal_name.as_deref().unwrap_or(""),
        seller.tax_number.as_deref(),
        seller.address.as_deref(),
        seller.city.as_deref(),
        "TR",
        extras.supplier,
    ));
    x.push_str("</cac:AccountingSupplierParty><cac:AccountingCustomerParty>");
    x.push_str(&party(
        &row.customer_name,
        row.customer_tax_number.as_deref(),
        row.customer_address.as_deref(),
        row.customer_city.as_deref(),
        &row.customer_country,
        extras.customer,
    ));
    x.push_str("</cac:AccountingCustomerParty>");
    x.push_str(&payment_ubl(extras.iban, extras.bic));
    x.push_str(&format!(
        "<cac:PaymentTerms><cbc:PaymentDueDate>{}</cbc:PaymentDueDate></cac:PaymentTerms>",
        esc(&row.due_on)
    ));
    x.push_str(&ubl_tax(invoice, currency));
    let extension = invoice.net + invoice.row.rounding;
    let payable = invoice.gross - invoice.withheld + rounding;
    x.push_str("<cac:LegalMonetaryTotal>");
    x.push_str(&amount("LineExtensionAmount", extension, currency));
    x.push_str(&amount("TaxExclusiveAmount", extension, currency));
    x.push_str(&amount("TaxInclusiveAmount", invoice.gross, currency));
    if !rounding.is_zero() {
        x.push_str(&amount("PayableRoundingAmount", rounding, currency));
    }
    x.push_str(&amount("PayableAmount", payable, currency));
    x.push_str("</cac:LegalMonetaryTotal>");
    for line in &invoice.lines {
        x.push_str(&ubl_line(line, currency, invoice.row.places));
    }
    if !invoice.row.rounding.is_zero() {
        x.push_str(&ubl_rounding(invoice.row.rounding, currency));
    }
    x.push_str("</Invoice>");
    x
}

fn party(
    name: &str,
    tax_number: Option<&str>,
    address: Option<&str>,
    city: Option<&str>,
    country: &str,
    endpoint: Option<PartyAddress<'_>>,
) -> String {
    let mut x = String::from("<cac:Party>");
    if let Some(endpoint) = endpoint {
        x.push_str(&format!(
            r#"<cbc:EndpointID schemeID="{}">{}</cbc:EndpointID>"#,
            esc(endpoint.scheme),
            esc(endpoint.id)
        ));
    }
    x.push_str(&format!(
        "<cac:PartyName><cbc:Name>{}</cbc:Name></cac:PartyName>",
        esc(name.trim())
    ));
    x.push_str(&address_ubl(address, city, country));
    if let Some(vat) = vat_id(tax_number, country) {
        x.push_str(&format!(
            "<cac:PartyTaxScheme><cbc:CompanyID>{}</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>",
            esc(&vat)
        ));
    }
    x.push_str(&format!(
        "<cac:PartyLegalEntity><cbc:RegistrationName>{}</cbc:RegistrationName></cac:PartyLegalEntity>",
        esc(name.trim())
    ));
    x.push_str("</cac:Party>");
    x
}

fn address_ubl(address: Option<&str>, city: Option<&str>, country: &str) -> String {
    let mut x = String::from("<cac:PostalAddress>");
    if let Some(street) = address.map(str::trim).filter(|street| !street.is_empty()) {
        x.push_str(&format!("<cbc:StreetName>{}</cbc:StreetName>", esc(street)));
    }
    if let Some(city) = city.map(str::trim).filter(|city| !city.is_empty()) {
        x.push_str(&format!("<cbc:CityName>{}</cbc:CityName>", esc(city)));
    }
    x.push_str(&format!(
        "<cac:Country><cbc:IdentificationCode>{}</cbc:IdentificationCode></cac:Country>",
        esc(&country_code(country))
    ));
    x.push_str("</cac:PostalAddress>");
    x
}

fn ubl_tax(invoice: &Invoice, currency: &str) -> String {
    let mut x = String::from("<cac:TaxTotal>");
    x.push_str(&amount("TaxAmount", invoice.vat, currency));
    for (rate, base, vat, exemption) in shares(invoice) {
        x.push_str("<cac:TaxSubtotal>");
        x.push_str(&amount("TaxableAmount", base, currency));
        x.push_str(&amount("TaxAmount", vat, currency));
        x.push_str(&format!(
            "<cac:TaxCategory><cbc:ID>{}</cbc:ID><cbc:Percent>{}</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:TaxCategory>",
            category(rate, exemption),
            rate.normalize()
        ));
        x.push_str("</cac:TaxSubtotal>");
    }
    x.push_str("</cac:TaxTotal>");
    x
}

fn ubl_line(line: &Line, currency: &str, places: i64) -> String {
    let row = &line.row;
    let mut x = String::from("<cac:InvoiceLine>");
    x.push_str(&format!("<cbc:ID>{}</cbc:ID>", row.position));
    x.push_str(&format!(
        r#"<cbc:InvoicedQuantity unitCode="{}">{}</cbc:InvoicedQuantity>"#,
        unit_code(row.unit.as_deref()),
        row.qty.normalize()
    ));
    x.push_str(&amount("LineExtensionAmount", line.net, currency));
    x.push_str(&format!(
        "<cac:Item><cbc:Name>{}</cbc:Name><cac:ClassifiedTaxCategory><cbc:ID>{}</cbc:ID><cbc:Percent>{}</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:ClassifiedTaxCategory></cac:Item>",
        esc(&row.description),
        category(row.vat_rate, row.exemption_code.as_deref()),
        row.vat_rate.normalize()
    ));
    x.push_str("<cac:Price>");
    x.push_str(&format!(
        r#"<cbc:PriceAmount currencyID="{}">{}</cbc:PriceAmount>"#,
        esc(currency),
        price(price_of(line), places)
    ));
    x.push_str("</cac:Price></cac:InvoiceLine>");
    x
}

fn ubl_rounding(rounding: Decimal, currency: &str) -> String {
    format!(
        "<cac:InvoiceLine><cbc:ID>Rounding</cbc:ID><cbc:InvoicedQuantity unitCode=\"C62\">1</cbc:InvoicedQuantity>{}<cac:Item><cbc:Name>Rounding</cbc:Name><cac:ClassifiedTaxCategory><cbc:ID>Z</cbc:ID><cbc:Percent>0</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:ClassifiedTaxCategory></cac:Item><cac:Price>{}</cac:Price></cac:InvoiceLine>",
        amount("LineExtensionAmount", rounding, currency),
        amount("PriceAmount", rounding, currency)
    )
}

fn amount(tag: &str, value: Decimal, currency: &str) -> String {
    format!(
        r#"<cbc:{tag} currencyID="{}">{}</cbc:{tag}>"#,
        esc(currency),
        money(value)
    )
}

/// Code 58 when an IBAN is stored, otherwise code 1.
fn payment_ubl(iban: Option<&str>, bic: Option<&str>) -> String {
    let Some(iban) = iban.map(str::trim).filter(|iban| !iban.is_empty()) else {
        return "<cac:PaymentMeans><cbc:PaymentMeansCode>1</cbc:PaymentMeansCode></cac:PaymentMeans>"
            .to_string();
    };
    let mut x = format!(
        "<cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode><cac:PayeeFinancialAccount><cbc:ID>{}</cbc:ID>",
        esc(iban)
    );
    if let Some(bic) = bic.map(str::trim).filter(|bic| !bic.is_empty()) {
        x.push_str(&format!(
            "<cac:FinancialInstitutionBranch><cbc:ID>{}</cbc:ID></cac:FinancialInstitutionBranch>",
            esc(bic)
        ));
    }
    x.push_str("</cac:PayeeFinancialAccount></cac:PaymentMeans>");
    x
}
