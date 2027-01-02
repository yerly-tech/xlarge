//! What an incoming file says is read where it is said. A name, a number or an
//! amount may stand at more than one place of the file, and each is taken from
//! the thing it is asked of.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use xlarge_module_edocument::{check, peppol};
use xlarge_module_invoice::files::{self, Kind};
use xlarge_module_invoice::model::{Identity, Invoice};
use xlarge_module_invoice::ubl;
use xlarge_platform::error::Result;

use super::check::paper;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 12).expect("a day")
}

/// Our own invoice of ten at 125.00 less a fifth: 1000.00, and 200.00 of VAT.
pub(super) fn discounted() -> (Invoice, Identity) {
    let (mut invoice, seller) = paper("efatura", "sale", false, false);
    invoice.row.file_rules = Some("2027-01".into());
    let line = &mut invoice.lines[0];
    (line.row.qty, line.row.unit_price, line.row.discount) = (d("10"), d("125.00"), d("20"));
    (line.net, line.vat, line.gross) = (d("1000.00"), d("200.00"), d("1200.00"));
    (invoice.net, invoice.vat, invoice.gross) = (d("1000.00"), d("200.00"), d("1200.00"));
    let share = &mut invoice.vat_by_rate[0];
    (share.base, share.vat) = (d("1000.00"), d("200.00"));
    (invoice, seller)
}

/// The line's taxes stand before its item, and a tax has a name too.
#[test]
fn our_own_line_is_read_with_its_own_name() -> Result<()> {
    let (invoice, seller) = discounted();
    let xml = ubl::document(&invoice, &seller);
    assert!(
        xml.find("<cbc:Name>KDV</cbc:Name>") < xml.find("<cbc:Name>Paper</cbc:Name>"),
        "{xml}"
    );
    let read = check::read_incoming(&xml, today())?;
    assert_eq!(read.lines[0].name, "Paper");
    assert_eq!((read.net_kurus, read.vat_kurus), (100_000, 20_000));
    let line = &read.lines[0];
    assert_eq!((line.net_kurus, line.vat_kurus), (100_000, 20_000));
    assert_eq!(line.discount_kurus, 25_000);

    // An export's line says where the goods go before it says what they are.
    let (export, seller) = paper("export", "sale", false, false);
    let read = check::read_incoming(&ubl::document(&export, &seller), today())?;
    assert_eq!(read.lines[0].name, "Paper");
    Ok(())
}

/// A file with every name, number and amount at a second place, before the one
/// that is meant wherever the schema has it so.
const BUSY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- <cbc:ID>not this</cbc:ID> -->
<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2" xmlns:ext="urn:oasis:names:specification:ubl:schema:xsd:CommonExtensionComponents-2">
<ext:UBLExtensions><ext:UBLExtension><cbc:ID>EXT</cbc:ID><cbc:Name>An extension</cbc:Name><ext:ExtensionContent/></ext:UBLExtension></ext:UBLExtensions>
<cbc:CustomizationID>TR1.2</cbc:CustomizationID>
<cbc:ProfileID>TEMELFATURA</cbc:ProfileID>
<cbc:ID>ABC2026000000007</cbc:ID>
<cbc:UUID>uuid-busy</cbc:UUID>
<cbc:IssueDate>2026-10-02</cbc:IssueDate>
<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode>
<cbc:Note>&lt;cbc:ID&gt;a note&lt;/cbc:ID&gt;</cbc:Note>
<cac:AccountingSupplierParty><cac:Party>
<cac:PartyIdentification><cbc:ID schemeID="MERSISNO">0123456789012345</cbc:ID></cac:PartyIdentification>
<cac:PartyIdentification><cbc:ID schemeID="VKN">1234567890</cbc:ID></cac:PartyIdentification>
<cac:PostalAddress><cbc:ID>42</cbc:ID><cac:Country><cbc:Name>Country</cbc:Name></cac:Country></cac:PostalAddress>
<cac:AgentParty><cac:PartyName><cbc:Name>The branch</cbc:Name></cac:PartyName><cac:Person><cbc:FirstName>No</cbc:FirstName><cbc:FamilyName>Body</cbc:FamilyName></cac:Person></cac:AgentParty>
<cac:Person><cbc:FirstName>Ada</cbc:FirstName><cbc:FamilyName>North</cbc:FamilyName></cac:Person>
</cac:Party></cac:AccountingSupplierParty>
<cac:AllowanceCharge><cbc:ChargeIndicator>false</cbc:ChargeIndicator><cbc:Amount currencyID="TRY">0.00</cbc:Amount><cac:TaxTotal><cbc:TaxAmount currencyID="TRY">7.77</cbc:TaxAmount></cac:TaxTotal></cac:AllowanceCharge>
<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">18.00</cbc:TaxAmount><cac:TaxSubtotal><cbc:TaxAmount currencyID="TRY">18.00</cbc:TaxAmount><cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV</cbc:Name></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal></cac:TaxTotal>
<cac:LegalMonetaryTotal><cbc:LineExtensionAmount currencyID="TRY">100.00</cbc:LineExtensionAmount><cbc:TaxExclusiveAmount currencyID="TRY">90.00</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal>
<cac:InvoiceLine>
<cbc:ID>1</cbc:ID>
<cbc:Note>A note &amp; more</cbc:Note>
<cbc:InvoicedQuantity unitCode="C62">10</cbc:InvoicedQuantity>
<cbc:LineExtensionAmount currencyID="TRY">90.00</cbc:LineExtensionAmount>
<cac:Delivery><cac:DeliveryAddress><cac:Country><cbc:Name>Elsewhere</cbc:Name></cac:Country></cac:DeliveryAddress></cac:Delivery>
<cac:AllowanceCharge><cbc:ChargeIndicator>false</cbc:ChargeIndicator><cbc:Amount currencyID="TRY">12.00</cbc:Amount><cbc:BaseAmount currencyID="TRY">100.00</cbc:BaseAmount><cac:TaxTotal><cbc:TaxAmount currencyID="TRY">2.40</cbc:TaxAmount></cac:TaxTotal></cac:AllowanceCharge>
<cac:AllowanceCharge><cbc:ChargeIndicator>true</cbc:ChargeIndicator><cbc:Amount currencyID="TRY">2.00</cbc:Amount></cac:AllowanceCharge>
<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">18.00</cbc:TaxAmount><cac:TaxSubtotal><cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV</cbc:Name></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal></cac:TaxTotal>
<cac:Item><cbc:Description>Long words</cbc:Description><cac:OriginCountry><cbc:Name>Origin</cbc:Name></cac:OriginCountry><cbc:Name>Press</cbc:Name></cac:Item>
<cac:Price><cbc:PriceAmount currencyID="TRY">10</cbc:PriceAmount></cac:Price>
</cac:InvoiceLine>
</Invoice>"#;

#[test]
fn each_thing_is_read_where_it_is_said() -> Result<()> {
    let read = check::read_incoming(BUSY, today())?;
    assert_eq!(read.header.number, "ABC2026000000007");
    assert_eq!(read.supplier_name, "Ada North");
    assert_eq!(read.supplier_tax.as_deref(), Some("1234567890"));
    assert_eq!((read.net_kurus, read.vat_kurus), (9_000, 1_800));
    let line = &read.lines[0];
    assert_eq!((line.position, line.qty), (1, d("10")));
    assert_eq!(line.name, "Press");
    assert_eq!((line.net_kurus, line.vat_kurus), (9_000, 1_800));
    // Not what it was taken off, nor its tax, nor the charge beside it.
    assert_eq!(line.discount_kurus, 1_200);
    Ok(())
}

/// A line with no name of its own has none: another's is not taken for it.
#[test]
fn a_line_without_a_name_is_refused() {
    let nameless = BUSY.replace("<cbc:Name>Press</cbc:Name>", "");
    let refused = check::read_incoming(&nameless, today()).expect_err("no name");
    assert_eq!(refused.code, "edocument.bad_file");
    assert_eq!(refused.field.as_deref(), Some("name"));
}

/// Our own Peppol file: its amounts name their currency, as the norm asks. One
/// that says its VAT in a second currency too is read in the invoice's own.
#[test]
fn our_own_peppol_file_is_read_back() -> Result<()> {
    let (mut invoice, mut seller) = discounted();
    invoice.row.currency = "EUR".into();
    seller.legal_name = Some("North & Mill".into());
    let xml = files::document(&invoice, &seller, None, None, Kind::Peppol);
    let twice = xml.replacen(
        "<cac:TaxTotal>",
        r#"<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">9999.00</cbc:TaxAmount></cac:TaxTotal><cac:TaxTotal>"#,
        1,
    );
    for xml in [xml, twice] {
        let read = peppol::draft(&xml)?;
        assert_eq!(read.supplier_name, "North & Mill");
        assert_eq!(read.supplier_tax.as_deref(), Some("TR1234567890"));
        assert_eq!(read.number, "EAR2026000000001");
        assert_eq!(read.currency, "EUR");
        assert_eq!((read.net_kurus, read.vat_kurus), (100_000, 20_000));
        let line = &read.lines[0];
        assert_eq!((line.name.as_str(), line.qty.as_str()), ("Paper", "10"));
        assert_eq!(line.net_kurus, 100_000);
    }
    Ok(())
}
