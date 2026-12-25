//! Invoice files beside UBL-TR (spec 191).
//!
//! Peppol BIS Billing 3.0 and XRechnung 3.0 as UBL are UBL 2.1. UN/CEFACT
//! CII D16B is the CrossIndustryInvoice that XRechnung CII and Factur-X
//! share. Factur-X EN 16931 attaches that CII file to a PDF/A-3b.
//!
//! Measured on typst 0.15.1 and typst-pdf 0.15.1: `pdf.attach` embeds the
//! file, and [`typst_pdf::PdfStandard::A_3b`] is what makes the attachment's
//! relationship count. The Factur-X XMP block is written afterwards with
//! lopdf 0.42, which this product already uses to read PDFs. No new crate.
//!
//! Nothing here is stored. The electronic address is the partner's one
//! Peppol scheme, or a GLN as scheme 0088 when that is all they have. The
//! tax number is the VAT identifier, prefixed with the country when it has
//! none. XRechnung's buyer reference (BT-10) is the partner's Leitweg-ID
//! when one is stored, otherwise the invoice note, otherwise the customer's
//! tax number. Payment means are code 58 with the IBAN copied onto the
//! invoice when it was issued: the company's own bank account in the
//! invoice's currency (crate::payee). Code 1 when no
//! account was copied. A partner's account is never the seller's. The seller's
//! country is TR, which is the country the fiscal identity is for.

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::model::{Identity, Invoice};

mod cii;
mod facturx;
mod read;
mod shared;
mod ubl;

use cii::{CiiKind, cii};
use ubl::ubl;

pub use facturx::facturx_pdf;
pub use read::{FacturXFile, ReadBack, read_cii, read_facturx, read_ubl};

/// Peppol BIS Billing 3.0 customization (BT-24).
pub const PEPPOL_CUSTOMIZATION: &str =
    "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0";
/// The billing process Peppol BIS and this XRechnung file name (BT-23).
pub const BILLING_PROFILE: &str = "urn:fdc:peppol.eu:2017:poacc:billing:01:1.0";
/// XRechnung 3.0, UBL and CII.
pub const XRECHNUNG_CUSTOMIZATION: &str =
    "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0";
/// UN/CEFACT CII D16B, the document namespace itself.
pub const CII_GUIDELINE: &str = "urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100";
/// Factur-X EN 16931 (the COMFORT profile).
pub const FACTURX_GUIDELINE: &str = "urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:en16931";

/// Which file an issued invoice is written as.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Peppol,
    Cii,
    XrechnungUbl,
    XrechnungCii,
    FacturX,
}

/// The standard's marker this kind writes: a customization or a guideline.
pub fn marker(kind: Kind) -> &'static str {
    match kind {
        Kind::Peppol => PEPPOL_CUSTOMIZATION,
        Kind::Cii => CII_GUIDELINE,
        Kind::XrechnungUbl | Kind::XrechnungCii => XRECHNUNG_CUSTOMIZATION,
        Kind::FacturX => FACTURX_GUIDELINE,
    }
}

/// A download name the export route will accept.
pub fn filename(number: &str, kind: Kind) -> String {
    let stem: String = number
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let stem = if stem.is_empty() { "invoice" } else { &stem };
    let suffix = match kind {
        Kind::Peppol => "peppol.xml",
        Kind::Cii => "cii.xml",
        Kind::XrechnungUbl => "xrechnung-ubl.xml",
        Kind::XrechnungCii => "xrechnung-cii.xml",
        Kind::FacturX => "factur-x.xml",
    };
    format!("{stem}-{suffix}")
}

/// One party's electronic address, already checked.
#[derive(Clone, Copy)]
pub struct PartyAddress<'a> {
    pub scheme: &'a str,
    pub id: &'a str,
}

/// What a file may add when the partner stored it. Empty stays the file
/// that names no account and no Leitweg-ID.
pub struct FileExtras<'a> {
    pub supplier: Option<PartyAddress<'a>>,
    pub customer: Option<PartyAddress<'a>>,
    /// The seller's account, as copied onto the invoice when it was issued.
    pub iban: Option<&'a str>,
    pub bic: Option<&'a str>,
    /// XRechnung BT-10. None keeps the note, then the tax number.
    pub buyer_reference: Option<&'a str>,
}

/// The file, with the partner's address and Leitweg-ID when stored, and the
/// seller account the invoice was issued with.
pub async fn written(
    handle: &Handle,
    invoice: &Invoice,
    seller: &Identity,
    kind: Kind,
) -> Result<String> {
    shared::can_be_carried(invoice)?;
    let tax = seller
        .tax_number
        .as_deref()
        .map(str::trim)
        .filter(|number| !number.is_empty());
    let supplier = match tax {
        Some(tax) => {
            xlarge_module_partners::published::electronic_address_for_tax(handle, tax).await?
        }
        None => None,
    };
    let customer =
        xlarge_module_partners::published::electronic_address(handle, &invoice.row.partner).await?;
    let leitweg =
        xlarge_module_partners::published::leitweg_of(handle, &invoice.row.partner).await?;
    let supplier = supplier.as_ref().map(|address| PartyAddress {
        scheme: address.scheme.as_str(),
        id: address.id.as_str(),
    });
    let customer = customer.as_ref().map(|address| PartyAddress {
        scheme: address.scheme.as_str(),
        id: address.id.as_str(),
    });
    Ok(with_parties(
        invoice,
        seller,
        &FileExtras {
            supplier,
            customer,
            // The account copied from the company's own when it was issued,
            // never one typed on a partner.
            iban: invoice.row.seller_iban.as_deref(),
            bic: invoice.row.seller_bic.as_deref(),
            buyer_reference: leitweg.as_deref(),
        },
        kind,
    ))
}

/// The same file from parties the caller already resolved. A GLN is scheme 0088.
pub fn document(
    invoice: &Invoice,
    seller: &Identity,
    supplier_gln: Option<&str>,
    customer_gln: Option<&str>,
    kind: Kind,
) -> String {
    let supplier = gln_address(supplier_gln);
    let customer = gln_address(customer_gln);
    with_parties(
        invoice,
        seller,
        &FileExtras {
            supplier,
            customer,
            iban: None,
            bic: None,
            buyer_reference: None,
        },
        kind,
    )
}

/// The file with a stored address, a Leitweg-ID, or a SEPA account.
pub fn with_parties(
    invoice: &Invoice,
    seller: &Identity,
    extras: &FileExtras<'_>,
    kind: Kind,
) -> String {
    let (invoice, rounding) = shared::carried(invoice);
    let invoice = invoice.as_ref();
    match kind {
        Kind::Peppol => ubl(invoice, seller, extras, rounding, false),
        Kind::XrechnungUbl => ubl(invoice, seller, extras, rounding, true),
        Kind::Cii => cii(invoice, seller, extras, rounding, CiiKind::Plain),
        Kind::XrechnungCii => cii(invoice, seller, extras, rounding, CiiKind::Xrechnung),
        Kind::FacturX => cii(invoice, seller, extras, rounding, CiiKind::FacturX),
    }
}

fn gln_address(gln: Option<&str>) -> Option<PartyAddress<'_>> {
    let id = gln.map(str::trim).filter(|gln| !gln.is_empty())?;
    Some(PartyAddress { scheme: "0088", id })
}
