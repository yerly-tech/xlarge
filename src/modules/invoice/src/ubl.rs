//! An issued invoice as UBL-TR 1.2 (spec 020, spec 178): the file an integrator
//! sends to the tax authority. Written here, sent by the enterprise module (P5).
//!
//! The profile is the invoice's — TEMELFATURA for e-Fatura, EARSIVFATURA for
//! e-Archive, IHRACAT for an export — and so are the seller's and the buyer's
//! identities, the lines, VAT by rate and exemption, withholding (TEVKIFAT and
//! WithholdingTaxTotal, from the line's code copied off the withholding table)
//! and the totals. The elements stand in the order the package's schema gives
//! them, and what its business rules ask for is written from what the product
//! keeps. The signature and `UBLExtensions` are the integrator's to add.
//!
//! Its UUID is the invoice's own id read as the 128 bits it is, so the file
//! written twice is the same file. An invoice issued before these rules keeps
//! the file it had (`before`): `file_rules`, stored at issue, says which. One
//! issued under the rules of December 2026 keeps its lines and totals as they
//! were then (`price`).

mod before;
mod countries;
mod price;

use rust_decimal::Decimal;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::model::{Identity, Invoice, Line};

use price::{Allowance, said};
pub(crate) use price::{after_discount, rules_of};

/// What a note issued now is marked with, and an invoice whose prices were
/// typed without the tax (`rules_of`).
pub(crate) const RULES: &str = "2027-01";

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

/// The rules take two decimals. A currency counted in thousandths is written
/// with two where its third is nought.
fn amount(tag: &str, mut value: Decimal, currency: &str) -> String {
    if value.scale() > 2 && value.normalize().scale() <= 2 {
        value.rescale(2);
    }
    format!(
        r#"<cbc:{tag} currencyID="{}">{value}</cbc:{tag}>"#,
        esc(currency)
    )
}

/// One party, as the file names it.
#[derive(Debug, Clone, Default)]
pub struct PartyOf<'a> {
    pub tax_number: Option<&'a str>,
    /// GS1 GLN. The rules have no such party scheme, so it is the endpoint.
    pub gln: Option<&'a str>,
    pub name: &'a str,
    pub first_name: Option<&'a str>,
    pub family_name: Option<&'a str>,
    pub address: Option<&'a str>,
    pub district: Option<&'a str>,
    pub city: Option<&'a str>,
    pub zip: Option<&'a str>,
    pub country: &'a str,
    pub tax_office: Option<&'a str>,
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

fn element(tag: &str, text: &str) -> String {
    format!("<cbc:{tag}>{}</cbc:{tag}>", esc(text))
}

/// The address alone, under the element the place calls for. The district and
/// the city are required elements; one nobody has typed is there and empty.
pub fn address(tag: &str, of: &PartyOf<'_>) -> String {
    let mut out = format!("<cac:{tag}>");
    if let Some(street) = filled(of.address) {
        out += &element("StreetName", street);
    }
    out += &element("CitySubdivisionName", filled(of.district).unwrap_or(""));
    out += &element("CityName", filled(of.city).unwrap_or(""));
    if let Some(zip) = filled(of.zip) {
        out += &element("PostalZone", zip);
    }
    out += "<cac:Country>";
    out += &element("IdentificationCode", of.country);
    out += &element("Name", countries::named(of.country));
    out += &format!("</cac:Country></cac:{tag}>");
    out
}

fn tax_scheme(office: Option<&str>) -> String {
    filled(office).map_or_else(String::new, |office| {
        format!(
            "<cac:PartyTaxScheme><cac:TaxScheme>{}</cac:TaxScheme></cac:PartyTaxScheme>",
            element("Name", office)
        )
    })
}

fn party(of: &PartyOf<'_>) -> String {
    format!("<cac:Party>{}</cac:Party>", party_parts(of))
}

/// What stands inside a party, for an element that is a party itself (a
/// despatch advice's `CarrierParty`) as for `cac:Party`.
pub fn party_parts(of: &PartyOf<'_>) -> String {
    let mut out = String::new();
    if let Some(gln) = filled(of.gln) {
        out += &format!(
            r#"<cbc:EndpointID schemeID="GLN">{}</cbc:EndpointID>"#,
            esc(gln)
        );
    }
    if let Some(number) = filled(of.tax_number) {
        out += &format!(
            r#"<cac:PartyIdentification><cbc:ID schemeID="{}">{}</cbc:ID></cac:PartyIdentification>"#,
            scheme(Some(number)),
            esc(number)
        );
    }
    out += &format!(
        "<cac:PartyName>{}</cac:PartyName>",
        element("Name", of.name)
    );
    out += &address("PostalAddress", of);
    out += &tax_scheme(of.tax_office);
    // A person's number asks for the person's two names.
    if scheme(filled(of.tax_number)) == "TCKN"
        && let (Some(first), Some(family)) = (filled(of.first_name), filled(of.family_name))
    {
        out += "<cac:Person>";
        out += &element("FirstName", first);
        out += &element("FamilyName", family);
        out += "</cac:Person>";
    }
    out
}

/// The buyer of an export: the foreign company under the EXPORT party type,
/// its number as its own country's company number.
fn export_buyer(of: &PartyOf<'_>) -> String {
    let mut out = String::from(
        r#"<cac:Party><cac:PartyIdentification><cbc:ID schemeID="PARTYTYPE">EXPORT</cbc:ID></cac:PartyIdentification>"#,
    );
    out += &format!(
        "<cac:PartyName>{}</cac:PartyName>",
        element("Name", of.name)
    );
    out += &address("PostalAddress", of);
    out += "<cac:PartyLegalEntity>";
    out += &element("RegistrationName", of.name);
    if let Some(number) = filled(of.tax_number) {
        out += &element("CompanyID", number);
    }
    out += "</cac:PartyLegalEntity></cac:Party>";
    out
}

// turkish-on-purpose: an export invoice is addressed to the customs
// administration, named and numbered as the tax authority's own export
// example names it.
const CUSTOMS: PartyOf<'static> = PartyOf {
    tax_number: Some("1460415308"),
    gln: None,
    name: "Gümrük ve Ticaret Bakanlığı Gümrükler Genel Müdürlüğü- Bilgi İşlem Dairesi Başkanlığı",
    first_name: None,
    family_name: None,
    address: None,
    district: None,
    city: Some("Ankara"),
    zip: None,
    country: "TR",
    tax_office: Some("Ulus"),
};

/// An exemption as the file names it: the code and its reason in words.
#[derive(Clone, PartialEq, Eq)]
struct Exempt {
    code: String,
    reason: String,
}

fn exempt(code: Option<&str>, reason: Option<&str>) -> Option<Exempt> {
    let code = filled(code)?;
    Some(Exempt {
        code: code.to_string(),
        reason: filled(reason).map_or_else(|| crate::exemption::reason(code), str::to_string),
    })
}

/// One VAT subtotal: a rate, and the exemption that goes with it.
#[derive(Clone)]
struct Tax {
    rate: Decimal,
    exempt: Option<Exempt>,
    base: Decimal,
    vat: Decimal,
}

/// Whether the authority still takes a tax for its base at this rate: within
/// one smallest amount. Rounded lines can add up past it.
fn in_range(tax: Decimal, base: Decimal, rate: Decimal) -> bool {
    (tax - base * rate).abs() <= Decimal::new(1, tax.scale())
}

impl Tax {
    /// Whether a note's line is added up here. One that would take the subtotal
    /// out of the range has a subtotal of its own. A formula's VAT is not its
    /// rate's to begin with, and a debit's line without VAT stays with the
    /// others (`spread`).
    fn takes(&self, net: Decimal, vat: Decimal, credit: bool) -> bool {
        let rate = self.rate / Decimal::ONE_HUNDRED;
        in_range(self.vat + vat, self.base + net, rate)
            || !in_range(self.vat, self.base, rate)
            || !in_range(vat, net, rate)
            || (!credit && (vat.is_zero() || self.vat.is_zero()))
    }

    fn within(&self) -> bool {
        in_range(self.vat, self.base, self.rate / Decimal::ONE_HUNDRED)
    }

    fn with(&self, other: &Tax) -> Tax {
        Tax {
            base: self.base + other.base,
            vat: self.vat + other.vat,
            ..self.clone()
        }
    }

    fn same(&self, other: &Tax) -> bool {
        self.rate == other.rate && self.exempt == other.exempt
    }
}

/// A debit's lines without VAT, added to the ones with some, can take their
/// subtotal out of the range. Then each line with VAT begins a subtotal, and
/// the others go where there is most room. `lines` are the note's, one by one.
///
/// Where there is no room for them all, the one subtotal stays as it was, out
/// of the range: the authority asks an exemption of a subtotal without VAT
/// (TaxExemptionReasonCheck), and these lines have none.
fn spread(taxes: Vec<Tax>, lines: &[Tax]) -> Vec<Tax> {
    let mut out: Vec<Tax> = Vec::new();
    for tax in &taxes {
        if out.iter().any(|known| known.same(tax)) {
            continue;
        }
        let as_it_was = || taxes.iter().filter(|other| other.same(tax));
        let apart = if as_it_was().all(Tax::within) {
            None
        } else {
            apart(lines.iter().filter(|line| line.same(tax)))
        };
        match apart {
            Some(apart) => out.extend(apart),
            None => out.extend(as_it_was().cloned()),
        }
    }
    out
}

/// Lines of one rate in as few subtotals as `spread` finds with VAT in each and
/// all in the range, or none.
fn apart<'a>(lines: impl Iterator<Item = &'a Tax>) -> Option<Vec<Tax>> {
    let (mut free, mut parts): (Vec<Tax>, Vec<Tax>) =
        lines.cloned().partition(|line| line.vat.is_zero());
    free.sort_by_key(|line| std::cmp::Reverse(line.base));
    for line in free {
        let roomy = parts
            .iter_mut()
            .max_by_key(|part| part.vat * Decimal::ONE_HUNDRED - part.base * part.rate)?;
        *roomy = roomy.with(&line);
    }
    let mut out: Vec<Tax> = Vec::new();
    for part in parts {
        match out.iter_mut().find(|known| known.with(&part).within()) {
            Some(known) => *known = known.with(&part),
            None => out.push(part),
        }
    }
    out.iter().all(Tax::within).then_some(out)
}

fn tax_total(vat: Decimal, taxes: &[Tax], currency: &str) -> String {
    let mut out = String::from("<cac:TaxTotal>");
    out += &amount("TaxAmount", vat, currency);
    for tax in taxes {
        out += "<cac:TaxSubtotal>";
        out += &amount("TaxableAmount", tax.base, currency);
        out += &amount("TaxAmount", tax.vat, currency);
        out += &format!("<cbc:Percent>{}</cbc:Percent>", tax.rate.normalize());
        out += "<cac:TaxCategory>";
        if let Some(exempt) = &tax.exempt {
            out += &element("TaxExemptionReasonCode", &exempt.code);
            out += &element("TaxExemptionReason", &exempt.reason);
        }
        out += "<cac:TaxScheme><cbc:Name>KDV</cbc:Name><cbc:TaxTypeCode>0015</cbc:TaxTypeCode></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>";
    }
    out += "</cac:TaxTotal>";
    out
}

/// One withholding code's share of the VAT.
#[derive(Clone)]
struct Withheld {
    code: String,
    fraction: Decimal,
    taxable: Decimal,
    withheld: Decimal,
}

impl Withheld {
    /// What one line withholds, of an invoice or of a price note.
    fn of(
        code: Option<&String>,
        fraction: Option<Decimal>,
        taxable: Decimal,
        withheld: Decimal,
    ) -> Option<Self> {
        Some(Self {
            code: code?.clone(),
            fraction: fraction.unwrap_or(Decimal::ZERO),
            taxable,
            withheld,
        })
    }
}

/// The document's withholding: a subtotal per code and fraction. On a note
/// (`within`) a line that would take its subtotal out of the authority's range
/// has one of its own.
fn withheld_by_code<'a>(
    lines: impl Iterator<Item = &'a PaperLine<'a>>,
    within: bool,
) -> Vec<Withheld> {
    let mut out: Vec<Withheld> = Vec::new();
    for line in lines.filter_map(|line| line.withheld.as_ref()) {
        match out.iter_mut().find(|known| {
            known.code == line.code
                && known.fraction == line.fraction
                && (!within
                    || in_range(
                        known.withheld + line.withheld,
                        known.taxable + line.taxable,
                        line.fraction,
                    ))
        }) {
            Some(known) => {
                known.taxable += line.taxable;
                known.withheld += line.withheld;
            }
            None => out.push(line.clone()),
        }
    }
    out
}

/// One block, a subtotal per share; nothing when nothing is withheld.
fn withholding_total(shares: &[Withheld], currency: &str) -> String {
    if shares.is_empty() {
        return String::new();
    }
    let total: Decimal = shares.iter().map(|share| share.withheld).sum();
    let mut out = String::from("<cac:WithholdingTaxTotal>");
    out += &amount("TaxAmount", total, currency);
    for share in shares {
        out += "<cac:TaxSubtotal>";
        out += &amount("TaxableAmount", share.taxable, currency);
        out += &amount("TaxAmount", share.withheld, currency);
        out += &format!(
            "<cbc:Percent>{}</cbc:Percent>",
            (share.fraction * Decimal::ONE_HUNDRED).normalize()
        );
        out += &format!(
            "<cac:TaxCategory><cac:TaxScheme><cbc:Name>KDV Tevkifat</cbc:Name>{}</cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>",
            element("TaxTypeCode", &share.code)
        );
    }
    out += "</cac:WithholdingTaxTotal>";
    out
}

/// One line of the file.
struct PaperLine<'a> {
    id: String,
    qty: Decimal,
    unit: &'static str,
    price: Decimal,
    allowance: Option<Allowance>,
    net: Decimal,
    vat: Decimal,
    rate: Decimal,
    exempt: Option<Exempt>,
    withheld: Option<Withheld>,
    name: &'a str,
    customs: Option<&'a str>,
}

/// An invoice or a price note, ready to be written in the schema's order.
struct Paper<'a> {
    profile: &'static str,
    type_code: &'static str,
    number: &'a str,
    id: &'a str,
    day: &'a str,
    notes: Vec<String>,
    currency: &'a str,
    base_currency: &'a str,
    rate: Option<(Decimal, &'a str)>,
    /// The invoice a return or a credit points back to.
    original: Option<(&'a str, &'a str)>,
    seller: PartyOf<'a>,
    buyer: PartyOf<'a>,
    due_on: Option<&'a str>,
    iban: Option<&'a str>,
    incoterm: Option<&'a str>,
    transport_mode: Option<&'a str>,
    net: Decimal,
    vat: Decimal,
    /// What stands between the total and what is paid, when no line says it.
    rounding: Decimal,
    payable: Decimal,
    gross: Decimal,
    taxes: Vec<Tax>,
    withheld: Vec<Withheld>,
    lines: Vec<PaperLine<'a>>,
}

/// An amount at the file's two decimals, half up. One with no more stays as it is.
fn two(value: Decimal) -> Decimal {
    if value.scale() <= 2 {
        return value;
    }
    xlarge_platform::money::Rounding::HalfUp.apply(value, 2)
}

/// The totals with two decimals, which is all the rules take. An invoice in a
/// currency of thousandths is counted at two from its draft on
/// (`invoices::file_places_of`), so this changes only one that an earlier
/// version issued with a third: its file stays as it was. There each total is rounded on its own then,
/// and what that leaves between them is said where a rounding is
/// (`PayableRoundingAmount`), as the European files do it.
fn carried(mut paper: Paper<'_>) -> Paper<'_> {
    let exact = [paper.net, paper.vat, paper.gross, paper.payable]
        .into_iter()
        .all(|total| two(total) == total);
    if exact {
        return paper;
    }
    let withheld = two(paper.withheld.iter().map(|share| share.withheld).sum());
    paper.net = two(paper.net);
    paper.vat = two(paper.vat);
    paper.gross = paper.net + paper.vat;
    paper.payable = two(paper.payable);
    paper.rounding = paper.payable - (paper.gross - withheld);
    paper
}

fn written(paper: &Paper<'_>) -> String {
    let currency = paper.currency;
    let export = paper.profile == "IHRACAT";
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x += r#"<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">"#;
    x += &element("UBLVersionID", "2.1");
    x += &element("CustomizationID", "TR1.2");
    x += &element("ProfileID", paper.profile);
    x += &element("ID", paper.number);
    x += &element("CopyIndicator", "false");
    x += &element("UUID", &uuid_of(paper.id));
    x += &element("IssueDate", paper.day);
    x += &element("InvoiceTypeCode", paper.type_code);
    for note in &paper.notes {
        x += &element("Note", note);
    }
    x += &element("DocumentCurrencyCode", currency);
    x += &element("LineCountNumeric", &paper.lines.len().to_string());
    if let Some((number, day)) = paper.original {
        x += "<cac:BillingReference><cac:InvoiceDocumentReference>";
        x += &element("ID", number);
        x += &element("IssueDate", day);
        x += &element("DocumentTypeCode", "IADE");
        x += "</cac:InvoiceDocumentReference></cac:BillingReference>";
    }
    x += "<cac:AccountingSupplierParty>";
    x += &party(&paper.seller);
    x += "</cac:AccountingSupplierParty><cac:AccountingCustomerParty>";
    x += &party(if export { &CUSTOMS } else { &paper.buyer });
    x += "</cac:AccountingCustomerParty>";
    if export {
        x += "<cac:BuyerCustomerParty>";
        x += &export_buyer(&paper.buyer);
        x += "</cac:BuyerCustomerParty>";
    }
    if export || paper.incoterm.is_some() {
        x += "<cac:Delivery>";
        if export {
            x += &address("DeliveryAddress", &paper.buyer);
        }
        if let Some(term) = paper.incoterm {
            x += &format!(
                r#"<cac:DeliveryTerms><cbc:ID schemeID="INCOTERMS">{}</cbc:ID></cac:DeliveryTerms>"#,
                esc(term)
            );
        }
        x += "</cac:Delivery>";
    }
    // 42 is a payment to a bank account, and the account is the seller's own.
    if let Some(iban) = filled(paper.iban) {
        x += "<cac:PaymentMeans><cbc:PaymentMeansCode>42</cbc:PaymentMeansCode>";
        if let Some(due) = paper.due_on {
            x += &element("PaymentDueDate", due);
        }
        x += "<cac:PayeeFinancialAccount>";
        x += &element("ID", &iban.replace(' ', ""));
        x += &element("CurrencyCode", currency);
        x += "</cac:PayeeFinancialAccount></cac:PaymentMeans>";
    }
    if let Some(due) = paper.due_on {
        x += &format!(
            "<cac:PaymentTerms>{}</cac:PaymentTerms>",
            element("PaymentDueDate", due)
        );
    }
    if let Some((rate, day)) = paper.rate {
        x += "<cac:PricingExchangeRate>";
        x += &element("SourceCurrencyCode", currency);
        x += &element("TargetCurrencyCode", paper.base_currency);
        x += &element("CalculationRate", &rate.normalize().to_string());
        x += &element("Date", day);
        x += "</cac:PricingExchangeRate>";
    }
    x += &tax_total(paper.vat, &paper.taxes, currency);
    x += &withholding_total(&paper.withheld, currency);
    // The lines before their discounts, and the discounts (`price`).
    let allowances = paper
        .lines
        .iter()
        .filter_map(|line| line.allowance.as_ref());
    let taken_off: Decimal = allowances.map(|allowance| allowance.amount).sum();
    x += "<cac:LegalMonetaryTotal>";
    x += &amount("LineExtensionAmount", paper.net + taken_off, currency);
    x += &amount("TaxExclusiveAmount", paper.net, currency);
    x += &amount("TaxInclusiveAmount", paper.gross, currency);
    if !taken_off.is_zero() {
        x += &amount("AllowanceTotalAmount", taken_off, currency);
    }
    if !paper.rounding.is_zero() {
        x += &amount("PayableRoundingAmount", paper.rounding, currency);
    }
    x += &amount("PayableAmount", paper.payable, currency);
    x += "</cac:LegalMonetaryTotal>";
    for line in &paper.lines {
        x += &line_written(line, paper, export);
    }
    x += "</Invoice>";
    x
}

fn line_written(line: &PaperLine<'_>, paper: &Paper<'_>, export: bool) -> String {
    let currency = paper.currency;
    let mut x = String::from("<cac:InvoiceLine>");
    x += &element("ID", &line.id);
    x += &format!(
        r#"<cbc:InvoicedQuantity unitCode="{}">{}</cbc:InvoicedQuantity>"#,
        line.unit,
        line.qty.normalize()
    );
    x += &amount("LineExtensionAmount", line.net, currency);
    // What customs reads of each line: its tariff code and how it travels.
    if export {
        x += "<cac:Delivery><cac:Shipment>";
        x += &element("ID", &line.id);
        if let Some(code) = filled(line.customs) {
            x += &format!(
                "<cac:GoodsItem>{}</cac:GoodsItem>",
                element("RequiredCustomsID", code)
            );
        }
        if let Some(mode) = filled(paper.transport_mode) {
            x += &format!(
                "<cac:ShipmentStage>{}</cac:ShipmentStage>",
                element("TransportModeCode", mode)
            );
        }
        x += "</cac:Shipment></cac:Delivery>";
    }
    if let Some(allowance) = &line.allowance {
        x += "<cac:AllowanceCharge>";
        x += &element("ChargeIndicator", "false");
        if let Some(rate) = allowance.rate {
            x += &element("MultiplierFactorNumeric", &rate.to_string());
        }
        x += &amount("Amount", allowance.amount, currency);
        x += &amount("BaseAmount", allowance.base, currency);
        x += "</cac:AllowanceCharge>";
    }
    x += &tax_total(
        line.vat,
        &[Tax {
            rate: line.rate,
            exempt: line.exempt.clone(),
            base: line.net,
            vat: line.vat,
        }],
        currency,
    );
    x += &withholding_total(line.withheld.as_slice(), currency);
    x += &format!("<cac:Item>{}", element("Name", line.name));
    if let Some(code) = line.customs {
        x += &format!(
            r#"<cac:CommodityClassification><cbc:ItemClassificationCode listID="GTIP">{}</cbc:ItemClassificationCode></cac:CommodityClassification>"#,
            esc(code)
        );
    }
    x += "</cac:Item><cac:Price>";
    x += &amount("PriceAmount", line.price, currency);
    x += "</cac:Price></cac:InvoiceLine>";
    x
}

/// The scenario. A return and a credit are IADE, which the commercial and the
/// export scenarios do not take: the first goes as a basic invoice, the second
/// as an e-Archive one.
fn profile_of(profile: Option<&str>, back: bool) -> &'static str {
    match (profile, back) {
        (Some("efatura"), _) | (Some("ticari"), true) => "TEMELFATURA",
        (Some("ticari"), false) => "TICARIFATURA",
        (Some("kamu"), _) => "KAMU",
        (Some("export"), false) => "IHRACAT",
        _ => "EARSIVFATURA",
    }
}

fn withholds(invoice: &Invoice) -> bool {
    invoice
        .lines
        .iter()
        .any(|line| line.row.withholding_code.is_some())
}

fn exempts<'a>(mut codes: impl Iterator<Item = Option<&'a str>>) -> bool {
    codes.any(|code| code.is_some_and(crate::exemption::exempts))
}

/// The UBL-TR type (spec 178): a withheld return is TEVKIFATIADE, a return is
/// IADE, a registered export is IHRACKAYITLI, a sale that withholds is
/// TEVKIFAT, an export or a sale with an exempt line is ISTISNA, anything
/// else is SATIS.
fn type_code(invoice: &Invoice) -> &'static str {
    let row = &invoice.row;
    if row.kind == "return" {
        if withholds(invoice) {
            "TEVKIFATIADE"
        } else {
            "IADE"
        }
    } else if row.registered_export {
        "IHRACKAYITLI"
    } else if withholds(invoice) {
        "TEVKIFAT"
    } else if row.profile.as_deref() == Some("export")
        || exempts(
            invoice
                .lines
                .iter()
                .map(|line| line.row.exemption_code.as_deref()),
        )
    {
        "ISTISNA"
    } else {
        "SATIS"
    }
}

fn exempt_of(line: &Line) -> Option<Exempt> {
    exempt(
        line.row.exemption_code.as_deref(),
        line.row.exemption_reason.as_deref(),
    )
}

/// The document's VAT, by rate and by exemption. One exemption under a rate
/// takes the rate's own rounded figures; several under one split it by line.
/// `less` takes the withheld part off, as a withheld return is written.
///
/// An advance that covers the whole invoice takes back all the VAT charged at
/// its rate. The two are written apart then: together they are a nought, which
/// the rules read as VAT nobody was charged.
fn taxes_of(invoice: &Invoice, less: bool) -> Vec<Tax> {
    let mut out = Vec::new();
    for share in &invoice.vat_by_rate {
        let mut found: Vec<(bool, Tax)> = Vec::new();
        let mut withheld = Decimal::ZERO;
        let lines: Vec<&Line> = invoice
            .lines
            .iter()
            .filter(|line| line.row.vat_code == share.code && line.row.vat_rate == share.rate)
            .collect();
        let covered = share.vat.is_zero() && lines.iter().any(|line| line.vat > Decimal::ZERO);
        for line in lines {
            let back = covered && line.vat < Decimal::ZERO;
            let exempt = exempt_of(line);
            let held = if less { line.withheld } else { Decimal::ZERO };
            withheld += held;
            match found
                .iter_mut()
                .find(|(taken, tax)| *taken == back && tax.exempt == exempt)
            {
                Some((_, tax)) => {
                    tax.base += line.net;
                    tax.vat += line.vat - held;
                }
                None => found.push((
                    back,
                    Tax {
                        rate: share.rate,
                        exempt,
                        base: line.net,
                        vat: line.vat - held,
                    },
                )),
            }
        }
        if found.len() > 1 {
            out.extend(found.into_iter().map(|(_, tax)| tax));
        } else {
            out.push(Tax {
                rate: share.rate,
                exempt: found.pop().and_then(|(_, tax)| tax.exempt),
                base: share.base,
                vat: share.vat - withheld,
            });
        }
    }
    out
}

/// A line whose VAT comes to nought in the document's totals with no reason
/// beside it, by its description. The file adds the lines of one rate up, so a
/// free line beside a charged one at the same rate needs none.
pub(crate) fn unexplained(invoice: &Invoice) -> Option<&str> {
    let less = invoice.row.kind == "return" && withholds(invoice);
    let rate = taxes_of(invoice, less)
        .into_iter()
        .find(|tax| tax.vat.is_zero() && tax.exempt.is_none())?
        .rate;
    invoice
        .lines
        .iter()
        .find(|line| line.row.vat_rate == rate && line.row.exemption_code.is_none())
        .map(|line| line.row.description.as_str())
}

fn seller_of<'a>(seller: &'a Identity, gln: Option<&'a str>) -> PartyOf<'a> {
    PartyOf {
        tax_number: seller.tax_number.as_deref(),
        gln,
        name: seller.legal_name.as_deref().unwrap_or(""),
        first_name: seller.first_name.as_deref(),
        family_name: seller.family_name.as_deref(),
        address: seller.address.as_deref(),
        district: seller.district.as_deref(),
        city: seller.city.as_deref(),
        zip: None,
        country: "TR",
        tax_office: seller.tax_office.as_deref(),
    }
}

/// The number an e-Archive file gives a person who gave none: eleven ones,
/// beside the person's own two names, as the authority's guide has it.
const NO_NUMBER_GIVEN: &str = "11111111111";

/// The buyer's number on a file that is not an export's. A customer abroad has
/// no Turkish one, unless it is an e-invoice user: a company in a free zone.
/// `names` are a person's two, when the customer is one.
fn buyer_number<'a>(
    row: &crate::model::InvoiceRow,
    number: Option<&'a str>,
    names: [Option<&str>; 2],
    profile: &str,
) -> Option<&'a str> {
    let archived = profile == "EARSIVFATURA";
    let turkish = filled(number).is_some_and(|number| {
        matches!(number.len(), 10 | 11) && number.bytes().all(|byte| byte.is_ascii_digit())
    });
    if row.customer_country != "TR"
        && profile != "IHRACAT"
        && (!row.customer_e_invoice || (archived && !turkish))
    {
        Some(crate::abroad::NO_TURKISH_NUMBER)
    } else if archived
        && filled(number).is_none()
        && names.into_iter().all(|name| filled(name).is_some())
    {
        Some(NO_NUMBER_GIVEN)
    } else {
        number
    }
}

/// The whole file, without a GLN. Callers that already hold the file's shape
/// stay on this; the action and the mailing look the numbers up.
pub fn document(invoice: &Invoice, seller: &Identity) -> String {
    document_with_gln(invoice, seller, None, None)
}

/// The same file with a GLN on each party that has one, as its endpoint.
pub fn document_with_gln(
    invoice: &Invoice,
    seller: &Identity,
    supplier_gln: Option<&str>,
    customer_gln: Option<&str>,
) -> String {
    let row = &invoice.row;
    if row.file_rules.is_none() {
        return before::document_with_gln(invoice, seller, supplier_gln, customer_gln);
    }
    let back = row.kind == "return";
    // The rules keep WithholdingTaxTotal off a withheld return: its VAT is
    // what is left of it.
    let less = back && withholds(invoice);
    let taken = if less {
        invoice.withheld
    } else {
        Decimal::ZERO
    };
    let mut lines: Vec<PaperLine<'_>> = invoice
        .lines
        .iter()
        .map(|line| (line, said(line, row.file_rules.as_deref())))
        .map(|(line, (price, allowance))| PaperLine {
            id: line.row.position.to_string(),
            qty: line.row.qty,
            unit: unit_code(line.row.unit.as_deref()),
            price,
            allowance,
            net: line.net,
            vat: if less {
                line.vat - line.withheld
            } else {
                line.vat
            },
            rate: line.row.vat_rate,
            exempt: exempt_of(line),
            withheld: Withheld::of(
                line.row.withholding_code.as_ref().filter(|_| !less),
                line.row.withholding_fraction,
                line.vat,
                line.withheld,
            ),
            name: &line.row.description,
            customs: line.row.customs_code.as_deref(),
        })
        .collect();
    let profile = profile_of(row.profile.as_deref(), back);
    // The cash-rounding plug is part of the extension and of what is payable,
    // and it carries no VAT (spec 178). Two kinds of invoice have no line for
    // it: an export, where every line is goods with a customs code, and one
    // with exemption 555, where the authority takes no line at 0% VAT. Its
    // guide gives the totals a place of their own, `PayableRoundingAmount`:
    // the amount between the total and what is paid (UBL-TR common elements
    // 0.7, MonetaryTotal). No rule of the package forbids it there.
    let on_no_line = profile == "IHRACAT"
        || invoice
            .lines
            .iter()
            .any(|line| line.row.exemption_code.as_deref() == Some("555"));
    let (rounding, apart) = if on_no_line {
        (Decimal::ZERO, row.rounding)
    } else {
        (row.rounding, Decimal::ZERO)
    };
    if !rounding.is_zero() {
        lines.push(PaperLine {
            id: "Rounding".into(),
            qty: Decimal::ONE,
            unit: "C62",
            price: rounding,
            allowance: None,
            net: rounding,
            vat: Decimal::ZERO,
            rate: Decimal::ZERO,
            exempt: None,
            withheld: None,
            name: "Rounding",
            customs: None,
        });
    }
    written(&carried(Paper {
        profile,
        type_code: type_code(invoice),
        number: row.number.as_deref().unwrap_or(""),
        id: &row.id,
        day: row.issued_on.as_deref().unwrap_or(&row.written_on),
        notes: row.note.iter().cloned().collect(),
        currency: &row.currency,
        base_currency: &row.base_currency,
        rate: row.rate.zip(row.rate_day.as_deref()),
        // The supplier's own invoice a return undoes, as GIB asks of an IADE.
        original: back
            .then(|| {
                row.refers_to_number
                    .as_deref()
                    .zip(row.refers_to_date.as_deref())
            })
            .flatten(),
        seller: seller_of(seller, supplier_gln),
        buyer: PartyOf {
            tax_number: buyer_number(
                row,
                row.customer_tax_number.as_deref(),
                [
                    row.customer_first_name.as_deref(),
                    row.customer_family_name.as_deref(),
                ],
                profile,
            ),
            gln: customer_gln,
            name: &row.customer_name,
            first_name: row.customer_first_name.as_deref(),
            family_name: row.customer_family_name.as_deref(),
            address: row.customer_address.as_deref(),
            district: row.customer_district.as_deref(),
            city: row.customer_city.as_deref(),
            zip: None,
            country: &row.customer_country,
            tax_office: row.customer_tax_office.as_deref(),
        },
        due_on: Some(&row.due_on),
        iban: row.seller_iban.as_deref(),
        incoterm: row.incoterm.as_deref(),
        transport_mode: row.transport_mode.as_deref(),
        net: invoice.net + rounding,
        vat: invoice.vat - taken,
        rounding: apart,
        gross: invoice.gross - taken - apart,
        payable: invoice.gross - invoice.withheld,
        taxes: taxes_of(invoice, less),
        withheld: withheld_by_code(lines.iter(), false),
        lines,
    }))
}

/// A price note as UBL-TR (spec 178).
///
/// A credit is type IADE and names the original invoice in BillingReference.
/// Turkey's invoice types have no separate price-credit code; IADE is the
/// one that points back.
///
/// A debit is a sale. GIB's InvoiceTypeCode list has no debit-note type: the
/// codes are SATIS, IADE, TEVKIFAT, TEVKIFATIADE, ISTISNA, OZELMATRAH and
/// IHRACKAYITLI. A price difference or late interest that raises the original
/// is therefore an ordinary sale invoice (TEVKIFAT when it withholds, ISTISNA
/// when its line is exempt, IHRACKAYITLI when the original is a registered
/// export), and the original is named in a note. BillingReference is how an
/// IADE points back; a SATIS does not carry one.
///
/// Both carry the VAT their lines withhold, on the line and in the totals, and
/// only the payable amount is less by it. A credit that withholds is IADE too:
/// the rules take a WithholdingTaxTotal on that type and refuse it on
/// TEVKIFATIADE, whose VAT is only what was not withheld.
///
/// The stored lines have no quantity. UBL requires InvoicedQuantity, so the
/// file writes quantity 1 and unit C62, with the price equal to the net.
/// That quantity is the file's, not a stock movement.
pub fn note_document(note: &crate::notes::Note, invoice: &Invoice, seller: &Identity) -> String {
    if note.file_rules.is_none() {
        return before::note_document(note, invoice, seller);
    }
    let seller = note.seller.as_ref().unwrap_or(seller);
    let row = &invoice.row;
    let credit = note.direction != "debit";
    let original = row.number.as_deref().unwrap_or("");
    let mut notes = Vec::new();
    if !credit {
        notes.push(format!("Debit note for invoice {original}"));
    }
    notes.extend(note.note.iter().cloned());
    let mut taxes: Vec<Tax> = Vec::new();
    let mut each = Vec::new();
    let mut lines = Vec::new();
    for line in &note.lines {
        let exempt = exempt(
            line.exemption_code.as_deref(),
            line.exemption_reason.as_deref(),
        );
        let own = Tax {
            rate: line.vat_rate,
            exempt: exempt.clone(),
            base: line.net,
            vat: line.vat,
        };
        // A note from before its lines kept their VAT has one subtotal a rate.
        match taxes.iter_mut().find(|tax| {
            tax.same(&own) && (!note.keeps_vat || tax.takes(line.net, line.vat, credit))
        }) {
            Some(tax) => *tax = tax.with(&own),
            None => taxes.push(own.clone()),
        }
        each.push(own);
        lines.push(PaperLine {
            id: line.position.to_string(),
            qty: Decimal::ONE,
            unit: "C62",
            price: line.net,
            allowance: None,
            net: line.net,
            vat: line.vat,
            rate: line.vat_rate,
            exempt,
            withheld: Withheld::of(
                line.withholding_code.as_ref(),
                line.withholding_fraction,
                line.vat,
                line.withheld,
            ),
            name: &line.description,
            customs: invoice
                .lines
                .iter()
                .find(|sold| sold.row.position == line.position)
                .and_then(|sold| sold.row.customs_code.as_deref()),
        });
    }
    if !credit && note.keeps_vat {
        taxes = spread(taxes, &each);
    }
    let withheld = withheld_by_code(lines.iter(), true);
    let exempted = row.profile.as_deref() == Some("export")
        || exempts(note.lines.iter().map(|line| line.exemption_code.as_deref()));
    // A note moves a price, not goods: nothing passes customs with it, so one
    // on an export goes as an e-Archive invoice.
    let profile = match profile_of(Some(&note.profile), credit) {
        "IHRACAT" => "EARSIVFATURA",
        profile => profile,
    };
    written(&carried(Paper {
        profile,
        type_code: if credit {
            "IADE"
        } else if row.registered_export {
            // It raises a sale that was one, and its lines say so (7xx).
            "IHRACKAYITLI"
        } else if lines.iter().any(|line| line.withheld.is_some()) {
            "TEVKIFAT"
        } else if exempted {
            "ISTISNA"
        } else {
            "SATIS"
        },
        number: &note.number,
        id: &note.id,
        day: &note.issued_on,
        notes,
        currency: &note.currency,
        base_currency: &note.base_currency,
        // An invoice from before the rate's day was kept had the rate of its
        // own day.
        rate: note
            .rate
            .zip(row.rate_day.as_deref().or(row.issued_on.as_deref())),
        original: credit.then(|| {
            (
                original,
                row.issued_on.as_deref().unwrap_or(&row.written_on),
            )
        }),
        seller: seller_of(seller, None),
        buyer: PartyOf {
            tax_number: buyer_number(
                row,
                note.customer_tax_number.as_deref(),
                [
                    note.customer_first_name.as_deref(),
                    note.customer_family_name.as_deref(),
                ],
                profile,
            ),
            gln: None,
            name: &row.customer_name,
            first_name: note.customer_first_name.as_deref(),
            family_name: note.customer_family_name.as_deref(),
            address: note.customer_address.as_deref(),
            district: note.customer_district.as_deref(),
            city: note.customer_city.as_deref(),
            zip: None,
            country: &row.customer_country,
            tax_office: row.customer_tax_office.as_deref(),
        },
        due_on: None,
        iban: row.seller_iban.as_deref(),
        incoterm: row.incoterm.as_deref(),
        transport_mode: row.transport_mode.as_deref(),
        net: note.net,
        vat: note.vat,
        rounding: Decimal::ZERO,
        gross: note.gross,
        payable: note.gross - note.withheld,
        taxes,
        withheld,
        lines,
    }))
}

/// The file the action and the mailing hand out, the same bytes each time:
/// the customer, the seller and either's GLN are the ones kept when the
/// invoice was issued. An invoice issued before they were kept reads the GLNs
/// from the partners and takes the seller it is given, as it always did.
pub async fn file(handle: &Handle, invoice: &Invoice, seller: &Identity) -> Result<String> {
    let parties = match crate::identity::kept_on(handle, &invoice.row.id).await? {
        Some(kept) => kept,
        None => crate::identity::now_of(handle, &invoice.row.partner, seller).await?,
    };
    Ok(document_with_gln(
        invoice,
        &parties.seller,
        parties.seller_gln.as_deref(),
        parties.customer_gln.as_deref(),
    ))
}
