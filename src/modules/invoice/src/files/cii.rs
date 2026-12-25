use rust_decimal::Decimal;

use crate::model::{Identity, Invoice, Line};

use super::shared::{
    buyer_reference, category, compact_date, country_code, esc, money, price, price_of, shares,
    type_code, unit_code, vat_id,
};
use super::{CII_GUIDELINE, FACTURX_GUIDELINE, FileExtras, PartyAddress, XRECHNUNG_CUSTOMIZATION};

const CII_NS: &str = r#" xmlns:rsm="urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100" xmlns:ram="urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100" xmlns:udt="urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100" xmlns:qdt="urn:un:unece:uncefact:data:standard:QualifiedDataType:100""#;

#[derive(Clone, Copy)]
pub(super) enum CiiKind {
    Plain,
    Xrechnung,
    FacturX,
}

pub(super) fn cii(
    invoice: &Invoice,
    seller: &Identity,
    extras: &FileExtras<'_>,
    rounding: Decimal,
    kind: CiiKind,
) -> String {
    let row = &invoice.row;
    let currency = row.currency.as_str();
    let number = row.number.as_deref().unwrap_or("");
    let issued = compact_date(row.issued_on.as_deref().unwrap_or(&row.written_on));
    let due = compact_date(&row.due_on);
    let guideline = match kind {
        CiiKind::Plain => CII_GUIDELINE,
        CiiKind::Xrechnung => XRECHNUNG_CUSTOMIZATION,
        CiiKind::FacturX => FACTURX_GUIDELINE,
    };
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x.push_str(&format!("<rsm:CrossIndustryInvoice{CII_NS}>"));
    x.push_str("<rsm:ExchangedDocumentContext><ram:GuidelineSpecifiedDocumentContextParameter>");
    x.push_str(&format!("<ram:ID>{}</ram:ID>", esc(guideline)));
    x.push_str("</ram:GuidelineSpecifiedDocumentContextParameter></rsm:ExchangedDocumentContext>");
    x.push_str("<rsm:ExchangedDocument>");
    x.push_str(&format!("<ram:ID>{}</ram:ID>", esc(number)));
    x.push_str(&format!(
        "<ram:TypeCode>{}</ram:TypeCode>",
        type_code(invoice)
    ));
    x.push_str(&format!(
        r#"<ram:IssueDateTime><udt:DateTimeString format="102">{issued}</udt:DateTimeString></ram:IssueDateTime>"#
    ));
    x.push_str("</rsm:ExchangedDocument><rsm:SupplyChainTradeTransaction>");
    for line in &invoice.lines {
        x.push_str(&cii_line(line, row.places));
    }
    if !row.rounding.is_zero() {
        x.push_str(&cii_rounding(row.rounding));
    }
    x.push_str("<ram:ApplicableHeaderTradeAgreement>");
    if matches!(kind, CiiKind::Xrechnung) {
        x.push_str(&format!(
            "<ram:BuyerReference>{}</ram:BuyerReference>",
            esc(&buyer_reference(invoice, extras.buyer_reference))
        ));
    }
    x.push_str(&cii_party(
        "SellerTradeParty",
        seller.legal_name.as_deref().unwrap_or(""),
        seller.tax_number.as_deref(),
        seller.address.as_deref(),
        seller.city.as_deref(),
        "TR",
        extras.supplier,
    ));
    x.push_str(&cii_party(
        "BuyerTradeParty",
        &row.customer_name,
        row.customer_tax_number.as_deref(),
        row.customer_address.as_deref(),
        row.customer_city.as_deref(),
        &row.customer_country,
        extras.customer,
    ));
    x.push_str("</ram:ApplicableHeaderTradeAgreement>");
    x.push_str("<ram:ApplicableHeaderTradeDelivery></ram:ApplicableHeaderTradeDelivery>");
    x.push_str("<ram:ApplicableHeaderTradeSettlement>");
    x.push_str(&format!(
        "<ram:InvoiceCurrencyCode>{}</ram:InvoiceCurrencyCode>",
        esc(currency)
    ));
    let means = payment_cii(extras.iban, extras.bic);
    if means.is_empty() {
        if matches!(kind, CiiKind::Xrechnung | CiiKind::FacturX) {
            x.push_str(
                "<ram:SpecifiedTradeSettlementPaymentMeans><ram:TypeCode>1</ram:TypeCode></ram:SpecifiedTradeSettlementPaymentMeans>",
            );
        }
    } else {
        x.push_str(&means);
    }
    for share in shares(invoice) {
        x.push_str(&cii_tax(share));
    }
    x.push_str(&format!(
        r#"<ram:SpecifiedTradePaymentTerms><ram:DueDateDateTime><udt:DateTimeString format="102">{due}</udt:DateTimeString></ram:DueDateDateTime></ram:SpecifiedTradePaymentTerms>"#
    ));
    let extension = invoice.net + row.rounding;
    let payable = invoice.gross - invoice.withheld + rounding;
    x.push_str("<ram:SpecifiedTradeSettlementHeaderMonetarySummation>");
    x.push_str(&format!(
        "<ram:LineTotalAmount>{}</ram:LineTotalAmount>",
        money(extension)
    ));
    x.push_str(&format!(
        "<ram:TaxBasisTotalAmount>{}</ram:TaxBasisTotalAmount>",
        money(extension)
    ));
    x.push_str(&format!(
        r#"<ram:TaxTotalAmount currencyID="{}">{}</ram:TaxTotalAmount>"#,
        esc(currency),
        money(invoice.vat)
    ));
    if !rounding.is_zero() {
        x.push_str(&format!(
            "<ram:RoundingAmount>{}</ram:RoundingAmount>",
            money(rounding)
        ));
    }
    x.push_str(&format!(
        "<ram:GrandTotalAmount>{}</ram:GrandTotalAmount>",
        money(invoice.gross)
    ));
    x.push_str(&format!(
        "<ram:DuePayableAmount>{}</ram:DuePayableAmount>",
        money(payable)
    ));
    x.push_str("</ram:SpecifiedTradeSettlementHeaderMonetarySummation>");
    if row.kind == "return"
        && let Some(referred) = &row.refers_to_number
    {
        x.push_str("<ram:InvoiceReferencedDocument>");
        x.push_str(&format!(
            "<ram:IssuerAssignedID>{}</ram:IssuerAssignedID>",
            esc(referred)
        ));
        if let Some(day) = &row.refers_to_date {
            x.push_str(&format!(
                r#"<ram:FormattedIssueDateTime><qdt:DateTimeString format="102">{}</qdt:DateTimeString></ram:FormattedIssueDateTime>"#,
                compact_date(day)
            ));
        }
        x.push_str("</ram:InvoiceReferencedDocument>");
    }
    x.push_str("</ram:ApplicableHeaderTradeSettlement></rsm:SupplyChainTradeTransaction></rsm:CrossIndustryInvoice>");
    x
}

fn cii_line(line: &Line, places: i64) -> String {
    let row = &line.row;
    format!(
        "<ram:IncludedSupplyChainTradeLineItem><ram:AssociatedDocumentLineDocument><ram:LineID>{}</ram:LineID></ram:AssociatedDocumentLineDocument><ram:SpecifiedTradeProduct><ram:Name>{}</ram:Name></ram:SpecifiedTradeProduct><ram:SpecifiedLineTradeAgreement><ram:NetPriceProductTradePrice><ram:ChargeAmount>{}</ram:ChargeAmount></ram:NetPriceProductTradePrice></ram:SpecifiedLineTradeAgreement><ram:SpecifiedLineTradeDelivery><ram:BilledQuantity unitCode=\"{}\">{}</ram:BilledQuantity></ram:SpecifiedLineTradeDelivery><ram:SpecifiedLineTradeSettlement><ram:ApplicableTradeTax><ram:TypeCode>VAT</ram:TypeCode><ram:CategoryCode>{}</ram:CategoryCode><ram:RateApplicablePercent>{}</ram:RateApplicablePercent></ram:ApplicableTradeTax><ram:SpecifiedTradeSettlementLineMonetarySummation><ram:LineTotalAmount>{}</ram:LineTotalAmount></ram:SpecifiedTradeSettlementLineMonetarySummation></ram:SpecifiedLineTradeSettlement></ram:IncludedSupplyChainTradeLineItem>",
        row.position,
        esc(&row.description),
        price(price_of(line), places),
        unit_code(row.unit.as_deref()),
        row.qty.normalize(),
        category(row.vat_rate, row.exemption_code.as_deref()),
        row.vat_rate.normalize(),
        money(line.net)
    )
}

fn cii_rounding(rounding: Decimal) -> String {
    format!(
        "<ram:IncludedSupplyChainTradeLineItem><ram:AssociatedDocumentLineDocument><ram:LineID>Rounding</ram:LineID></ram:AssociatedDocumentLineDocument><ram:SpecifiedTradeProduct><ram:Name>Rounding</ram:Name></ram:SpecifiedTradeProduct><ram:SpecifiedLineTradeAgreement><ram:NetPriceProductTradePrice><ram:ChargeAmount>{}</ram:ChargeAmount></ram:NetPriceProductTradePrice></ram:SpecifiedLineTradeAgreement><ram:SpecifiedLineTradeDelivery><ram:BilledQuantity unitCode=\"C62\">1</ram:BilledQuantity></ram:SpecifiedLineTradeDelivery><ram:SpecifiedLineTradeSettlement><ram:ApplicableTradeTax><ram:TypeCode>VAT</ram:TypeCode><ram:CategoryCode>Z</ram:CategoryCode><ram:RateApplicablePercent>0</ram:RateApplicablePercent></ram:ApplicableTradeTax><ram:SpecifiedTradeSettlementLineMonetarySummation><ram:LineTotalAmount>{}</ram:LineTotalAmount></ram:SpecifiedTradeSettlementLineMonetarySummation></ram:SpecifiedLineTradeSettlement></ram:IncludedSupplyChainTradeLineItem>",
        money(rounding),
        money(rounding)
    )
}

fn cii_party(
    tag: &str,
    name: &str,
    tax_number: Option<&str>,
    address: Option<&str>,
    city: Option<&str>,
    country: &str,
    endpoint: Option<PartyAddress<'_>>,
) -> String {
    let mut x = format!("<ram:{tag}>");
    if let Some(endpoint) = endpoint {
        x.push_str(&format!(
            r#"<ram:GlobalID schemeID="{}">{}</ram:GlobalID>"#,
            esc(endpoint.scheme),
            esc(endpoint.id)
        ));
    }
    x.push_str(&format!("<ram:Name>{}</ram:Name>", esc(name.trim())));
    x.push_str("<ram:PostalTradeAddress>");
    if let Some(street) = address.map(str::trim).filter(|street| !street.is_empty()) {
        x.push_str(&format!("<ram:LineOne>{}</ram:LineOne>", esc(street)));
    }
    if let Some(city) = city.map(str::trim).filter(|city| !city.is_empty()) {
        x.push_str(&format!("<ram:CityName>{}</ram:CityName>", esc(city)));
    }
    x.push_str(&format!(
        "<ram:CountryID>{}</ram:CountryID>",
        esc(&country_code(country))
    ));
    x.push_str("</ram:PostalTradeAddress>");
    if let Some(vat) = vat_id(tax_number, country) {
        x.push_str(&format!(
            r#"<ram:SpecifiedTaxRegistration><ram:ID schemeID="VA">{}</ram:ID></ram:SpecifiedTaxRegistration>"#,
            esc(&vat)
        ));
    }
    x.push_str(&format!("</ram:{tag}>"));
    x
}

fn cii_tax(share: (Decimal, Decimal, Decimal, Option<&str>)) -> String {
    let (rate, base, vat, exemption) = share;
    format!(
        r#"<ram:ApplicableTradeTax><ram:CalculatedAmount>{}</ram:CalculatedAmount><ram:TypeCode>VAT</ram:TypeCode><ram:BasisAmount>{}</ram:BasisAmount><ram:CategoryCode>{}</ram:CategoryCode><ram:RateApplicablePercent>{}</ram:RateApplicablePercent></ram:ApplicableTradeTax>"#,
        money(vat),
        money(base),
        category(rate, exemption),
        rate.normalize(),
    )
}

/// Code 58 when an IBAN is stored. Empty when there is no account: the caller
/// writes code 1 for the files that always name a means.
fn payment_cii(iban: Option<&str>, bic: Option<&str>) -> String {
    let Some(iban) = iban.map(str::trim).filter(|iban| !iban.is_empty()) else {
        return String::new();
    };
    let mut x = format!(
        "<ram:SpecifiedTradeSettlementPaymentMeans><ram:TypeCode>58</ram:TypeCode><ram:PayeePartyCreditorFinancialAccount><ram:IBANID>{}</ram:IBANID></ram:PayeePartyCreditorFinancialAccount>",
        esc(iban)
    );
    if let Some(bic) = bic.map(str::trim).filter(|bic| !bic.is_empty()) {
        x.push_str(&format!(
            "<ram:PayeeSpecifiedCreditorFinancialInstitution><ram:BICID>{}</ram:BICID></ram:PayeeSpecifiedCreditorFinancialInstitution>",
            esc(bic)
        ));
    }
    x.push_str("</ram:SpecifiedTradeSettlementPaymentMeans>");
    x
}
