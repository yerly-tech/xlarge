//! What the tax authority's e-invoice file cannot go without, asked for before
//! the number is taken.
//!
//! Only an invoice that goes as an e-invoice is asked: one to a customer marked
//! as an e-invoice user, and an export of goods. A draft and an e-Archive
//! invoice are issued as before, a service sold abroad among them; their file
//! is written with what there is. Each refusal names one missing thing, and
//! whose it is.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Identity, Invoice, InvoiceRow};

fn blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

/// A person's tax number has eleven digits, a company's ten.
fn a_person(tax_number: Option<&str>) -> bool {
    tax_number.is_some_and(|number| number.trim().len() == 11)
}

/// The profiles that reach the customer through the tax authority.
fn goes_out(profile: &str) -> bool {
    matches!(profile, "efatura" | "ticari" | "kamu")
}

/// Take from the partner as it is now what the copy of the customer lacks, on
/// a draft being issued: what is issued is what is kept, and no download reads
/// the partner again.
///
/// An address is one thing. A district from the card beside a city from the
/// copy is a place that does not exist, so the copy's address stays, or the
/// card's replaces the whole of it. It does when the copy lacks a part its file
/// names and the card has every one of those, or when the copy has none at all.
/// A person's two names are one thing as well, and they belong to the number
/// they were typed with.
pub(crate) async fn fill(handle: &Handle, row: &mut InvoiceRow) -> Result<()> {
    let Some(now) = xlarge_module_partners::published::fiscal_of(handle, &row.partner).await?
    else {
        return Ok(());
    };
    let filled = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
    let home = row.customer_country == "TR";
    // A district is a Turkish address's own.
    let whole =
        |city: Option<&str>, district: Option<&str>| !blank(city) && (!home || !blank(district));
    let kept = whole(
        row.customer_city.as_deref(),
        row.customer_district.as_deref(),
    );
    let none = [
        &row.customer_address,
        &row.customer_city,
        &row.customer_district,
    ]
    .into_iter()
    .all(|part| blank(part.as_deref()));
    if !kept && (none || whole(now.city.as_deref(), now.district.as_deref())) {
        row.customer_address = filled(now.address);
        row.customer_city = filled(now.city);
        row.customer_district = filled(now.district);
    }
    let same = |kept: &str, now: Option<&str>| now.is_some_and(|now| now.trim() == kept.trim());
    let named = match row.customer_tax_number.as_deref() {
        Some(kept) if !kept.trim().is_empty() => {
            same(kept, now.tax_number.as_deref())
                && (blank(row.customer_first_name.as_deref())
                    || blank(row.customer_family_name.as_deref()))
        }
        _ => {
            row.customer_tax_number = filled(now.tax_number);
            row.customer_tax_number.is_some()
        }
    };
    if named {
        row.customer_first_name = filled(now.first_name);
        row.customer_family_name = filled(now.family_name);
    }
    Ok(())
}

fn own(identity: &Identity) -> Result<()> {
    for (value, code, field) in [
        (
            &identity.legal_name,
            "invoice.file_needs_own_name",
            "legalName",
        ),
        (
            &identity.tax_number,
            "invoice.file_needs_own_tax_number",
            "taxNumber",
        ),
        (&identity.city, "invoice.file_needs_own_city", "city"),
        (
            &identity.district,
            "invoice.file_needs_own_district",
            "district",
        ),
    ] {
        if blank(value.as_deref()) {
            return Err(AppError::new(code).on_field(field));
        }
    }
    if a_person(identity.tax_number.as_deref())
        && (blank(identity.first_name.as_deref()) || blank(identity.family_name.as_deref()))
    {
        return Err(AppError::new("invoice.file_needs_own_person").on_field("firstName"));
    }
    Ok(())
}

/// What a customer's part of the file is read from.
struct Buyer<'a> {
    name: &'a str,
    tax_number: Option<&'a str>,
    city: Option<&'a str>,
    district: Option<&'a str>,
    first_name: Option<&'a str>,
    family_name: Option<&'a str>,
}

impl<'a> From<&'a InvoiceRow> for Buyer<'a> {
    fn from(row: &'a InvoiceRow) -> Self {
        Self {
            name: &row.customer_name,
            tax_number: row.customer_tax_number.as_deref(),
            city: row.customer_city.as_deref(),
            district: row.customer_district.as_deref(),
            first_name: row.customer_first_name.as_deref(),
            family_name: row.customer_family_name.as_deref(),
        }
    }
}

fn customer(buyer: &Buyer<'_>) -> Result<()> {
    let mut asked = vec![
        (
            buyer.tax_number,
            "invoice.file_needs_tax_number",
            "taxNumber",
        ),
        (buyer.city, "invoice.file_needs_city", "city"),
        (buyer.district, "invoice.file_needs_district", "district"),
    ];
    if a_person(buyer.tax_number) {
        asked.push((
            buyer.first_name,
            "invoice.file_needs_first_name",
            "firstName",
        ));
        asked.push((
            buyer.family_name,
            "invoice.file_needs_family_name",
            "familyName",
        ));
    }
    for (value, code, field) in asked {
        if blank(value) {
            return Err(AppError::new(code)
                .with("partner", buyer.name)
                .on_field(field));
        }
    }
    Ok(())
}

/// The seller and this customer, asked for a despatch advice.
pub(crate) async fn parties(
    handle: &Handle,
    partner: &str,
) -> Result<(xlarge_module_partners::published::Fiscal, String)> {
    own(&crate::identity::get(handle).await?)?;
    let found = xlarge_module_partners::published::fiscal_of(handle, partner)
        .await?
        .ok_or_else(|| AppError::not_found("invoice.no_such_partner").on_field("partner"))?;
    customer(&Buyer {
        name: &found.name,
        tax_number: found.tax_number.as_deref(),
        city: found.city.as_deref(),
        district: found.district.as_deref(),
        first_name: found.first_name.as_deref(),
        family_name: found.family_name.as_deref(),
    })?;
    let country = crate::identity::partner_fiscal(handle, partner)
        .await?
        .country;
    Ok((found, country))
}

/// What this partner's card lacks for the file its invoices go out with, asked
/// when automatic posting is switched on. Nothing is asked of one whose
/// invoices are e-Archive.
pub async fn card(handle: &Handle, partner: &str) -> Result<()> {
    let fiscal = crate::identity::partner_fiscal(handle, partner).await?;
    let found = xlarge_module_partners::published::fiscal_of(handle, partner).await?;
    let Some(found) = found.filter(|_| fiscal.e_invoice) else {
        return Ok(());
    };
    customer(&Buyer {
        name: &found.name,
        tax_number: found.tax_number.as_deref(),
        city: found.city.as_deref(),
        district: found.district.as_deref(),
        first_name: found.first_name.as_deref(),
        family_name: found.family_name.as_deref(),
    })
}

/// Answers partners' question when somebody switches a partner's automatic
/// posting on. The host wires it.
pub struct Asked;

pub static ASKED: Asked = Asked;

impl xlarge_module_partners::published::Card for Asked {
    fn whole<'a>(
        &'a self,
        ctx: &'a xlarge_platform::context::Ctx,
        partner: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.workspace_has("invoice") {
                return Ok(());
            }
            card(ctx.handle(), partner).await
        })
    }
}

/// The same for the customer of one draft, whose own copy counts as well.
pub(crate) async fn card_of(handle: &Handle, invoice: &Invoice) -> Result<()> {
    let mut row = invoice.row.clone();
    fill(handle, &mut row).await?;
    if row.customer_e_invoice {
        customer(&Buyer::from(&row))?;
    }
    Ok(())
}

/// A Turkish IBAN as the public-sector scenario takes it.
fn turkish_iban(iban: Option<&str>) -> bool {
    iban.is_some_and(|iban| {
        let iban = iban.replace(' ', "");
        iban.len() == 26
            && iban.starts_with("TR")
            && iban[2..9].chars().all(|c| c.is_ascii_digit())
            && iban[9..]
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
    })
}

/// Three letters or digits, the year and nine digits: the number an e-invoice
/// has, and so the only one a return may point back to.
fn e_invoice_number(number: Option<&str>) -> bool {
    number.is_some_and(|number| {
        let number = number.trim().as_bytes();
        number.len() == 16
            && number[..3]
                .iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && number[3..].iter().all(u8::is_ascii_digit)
    })
}

/// Whether 555 may stand on this invoice: not on a public body's, and only
/// where every line has VAT. The cash-rounding line has none.
fn takes_555(invoice: &Invoice, profile: &str, rounded: bool) -> bool {
    profile != "kamu"
        && !rounded
        && !invoice.row.registered_export
        && invoice
            .lines
            .iter()
            .all(|line| !line.row.vat_rate.is_zero() && !line.vat.is_zero())
}

fn lines(invoice: &Invoice, profile: &str, rounded: bool) -> Result<()> {
    let back = invoice.row.kind == "return";
    let registered = invoice.row.registered_export && !back;
    let withheld = invoice
        .lines
        .iter()
        .any(|line| line.row.withholding_code.is_some());
    // A return and a registered export need no reason; a withheld return does.
    if (!back || withheld)
        && !invoice.row.registered_export
        && let Some(line) = crate::ubl::unexplained(invoice)
    {
        return Err(AppError::new("invoice.file_needs_exemption")
            .with("partner", &invoice.row.customer_name)
            .with("line", line)
            .on_field("lines"));
    }
    for line in &invoice.lines {
        let free = line.row.vat_rate.is_zero() || line.vat.is_zero();
        let refused = |code: &str| {
            Err(AppError::new(code)
                .with("line", &line.row.description)
                .on_field("lines"))
        };
        if registered && line.row.withholding_code.is_some() {
            return refused("invoice.file_refuses_withheld_export");
        }
        let Some(code) = line.row.exemption_code.as_deref() else {
            continue;
        };
        // The buyer's line on its permit goes with 702, and an invoice line
        // has no place for it.
        if registered && code == "702" {
            return refused("invoice.file_refuses_702");
        }
        if code == "555" && !free && !takes_555(invoice, profile, rounded) {
            return refused("invoice.file_refuses_555");
        }
        // 555 goes on a line that has VAT; an exemption on one that has none,
        // on an invoice that withholds nothing; 7xx on a registered export.
        // 8xx asks for a type this product does not write.
        let fits = match code {
            "555" => !free,
            _ if code.starts_with('8') => back,
            _ if code.starts_with('7') => back || invoice.row.registered_export,
            _ if crate::exemption::exempts(code) => back || !withheld,
            _ => true,
        };
        if !fits {
            return Err(AppError::new("invoice.file_refuses_exemption")
                .with("code", code)
                .with("line", &line.row.description)
                .on_field("lines"));
        }
    }
    Ok(())
}

/// Goods that leave through customs. A return to a supplier abroad has the
/// export's number and an e-Archive file, which asks for none of this.
fn export(invoice: &Invoice, identity: &Identity, unnumbered: Option<&str>) -> Result<()> {
    let row = &invoice.row;
    if row.kind == "return" {
        return Ok(());
    }
    own(identity)?;
    if blank(identity.tax_office.as_deref()) {
        return Err(AppError::new("invoice.file_needs_own_tax_office").on_field("taxOffice"));
    }
    let missing = |code: &str, field: &str| {
        Err(AppError::new(code)
            .with("partner", &row.customer_name)
            .on_field(field))
    };
    if row.incoterm.is_none() {
        return missing("invoice.file_needs_incoterm", "incoterm");
    }
    if row.transport_mode.is_none() {
        return missing("invoice.file_needs_transport_mode", "transportMode");
    }
    if blank(row.customer_city.as_deref()) {
        return missing("invoice.file_needs_city", "city");
    }
    if let Some(line) = unnumbered {
        return Err(AppError::new("invoice.file_needs_customs_code")
            .with("line", line)
            .on_field("lines"));
    }
    Ok(())
}

/// What the invoice's own rows do not say of its file.
pub(crate) struct Beside<'a> {
    pub iban: Option<&'a str>,
    /// An export line whose product has no customs code.
    pub unnumbered: Option<&'a str>,
    /// The total is rounded to cash, which writes a line without VAT.
    pub rounded: bool,
}

/// Ask for what this invoice's file cannot go without.
pub(crate) fn before_issue(
    invoice: &Invoice,
    identity: &Identity,
    profile: &str,
    beside: &Beside<'_>,
) -> Result<()> {
    if profile == "export" {
        return export(invoice, identity, beside.unnumbered);
    }
    if !goes_out(profile) {
        return Ok(());
    }
    own(identity)?;
    customer(&Buyer::from(&invoice.row))?;
    lines(invoice, profile, beside.rounded)?;
    if invoice.row.kind == "return" && !e_invoice_number(invoice.row.refers_to_number.as_deref()) {
        return Err(AppError::new("invoice.file_needs_original")
            .with(
                "number",
                invoice.row.refers_to_number.as_deref().unwrap_or("-"),
            )
            .on_field("refersToNumber"));
    }
    if profile == "kamu" && !turkish_iban(beside.iban) {
        return Err(AppError::new("invoice.file_needs_iban")
            .with("partner", &invoice.row.customer_name)
            .on_field("sellerAccount"));
    }
    Ok(())
}

/// The same for a price note: both parties, as they are now.
pub(crate) fn for_note(buyer: &InvoiceRow, identity: &Identity, profile: &str) -> Result<()> {
    if !goes_out(profile) {
        return Ok(());
    }
    own(identity)?;
    customer(&Buyer::from(buyer))
}
