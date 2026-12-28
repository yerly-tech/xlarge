//! What the tax authority would refuse in a document's file, asked before the
//! number is taken.
//!
//! There is one list of its rules (`rules`), and nothing here repeats it. The
//! invoice is written as it is about to be issued and held to that list: an
//! e-invoice, an e-Archive one, an export, a return and a price note alike. So
//! no number is ever taken for a file the check refuses afterwards. What is
//! left here is the words: each refusal names one thing to put right, and
//! whose it is. A draft is saved whatever it lacks.
//!
//! An invoice that goes to the customer through the authority, and an export,
//! are asked for more than the rules: the city and the district that an address
//! needs to be one.
//!
//! A workspace that keeps its books in another currency than the lira does not
//! file with the authority. Its invoices take the e-Archive profile because
//! every invoice has one, and are not held to the list.

use std::collections::BTreeMap;

use serde::Serialize;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::identity::Kept;
use crate::model::{Identity, Invoice, InvoiceRow};
use crate::notes::Note;
use crate::rules::{self, Broken, Side, said};

/// One thing the file of an old document lacks: the words a new one is refused
/// with, which say where it is put right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Missing {
    pub code: String,
    pub params: BTreeMap<String, String>,
}

impl From<AppError> for Missing {
    fn from(refusal: AppError) -> Self {
        Self {
            code: refusal.code,
            params: refusal.params,
        }
    }
}

/// Where a file stands: whole and the same at every download, or `incomplete`,
/// which is given as it can be written and not kept.
pub fn state_of(missing: &[Missing]) -> &'static str {
    if missing.is_empty() {
        "kept"
    } else {
        "incomplete"
    }
}

/// Each thing once, in the order found.
pub fn each_once(found: impl IntoIterator<Item = AppError>) -> Vec<Missing> {
    let mut out: Vec<Missing> = Vec::new();
    for one in found.into_iter().map(Missing::from) {
        if !out.contains(&one) {
            out.push(one);
        }
    }
    out
}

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
        // Nobody has a number for them: the two names are what an e-Archive
        // file knows a person by.
        _ => {
            row.customer_tax_number = filled(now.tax_number);
            row.customer_tax_number.is_some()
                || !(blank(now.first_name.as_deref()) || blank(now.family_name.as_deref()))
        }
    };
    if named {
        row.customer_first_name = filled(now.first_name);
        row.customer_family_name = filled(now.family_name);
    }
    Ok(())
}

/// The first of these, as a refusal.
fn first(lacks: Vec<AppError>) -> Result<()> {
    lacks.into_iter().next().map_or(Ok(()), Err)
}

fn own(identity: &Identity) -> Result<()> {
    first(own_lacks(identity))
}

/// Everything the seller lacks.
fn own_lacks(identity: &Identity) -> Vec<AppError> {
    let mut lacks: Vec<AppError> = [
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
    ]
    .into_iter()
    .filter(|(value, _, _)| blank(value.as_deref()))
    .map(|(_, code, field)| AppError::new(code).on_field(field))
    .collect();
    if a_person(identity.tax_number.as_deref())
        && (blank(identity.first_name.as_deref()) || blank(identity.family_name.as_deref()))
    {
        lacks.push(AppError::new("invoice.file_needs_own_person").on_field("firstName"));
    }
    lacks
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

impl<'a> From<&'a xlarge_module_partners::published::Fiscal> for Buyer<'a> {
    fn from(found: &'a xlarge_module_partners::published::Fiscal) -> Self {
        Self {
            name: &found.name,
            tax_number: found.tax_number.as_deref(),
            city: found.city.as_deref(),
            district: found.district.as_deref(),
            first_name: found.first_name.as_deref(),
            family_name: found.family_name.as_deref(),
        }
    }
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
    first(customer_lacks(buyer))
}

/// Everything the customer lacks.
fn customer_lacks(buyer: &Buyer<'_>) -> Vec<AppError> {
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
    asked
        .into_iter()
        .filter(|(value, _, _)| blank(*value))
        .map(|(_, code, field)| {
            AppError::new(code)
                .with("partner", buyer.name)
                .on_field(field)
        })
        .collect()
}

/// Everything the two parties of an old despatch advice lack, as a new one is
/// asked for it.
pub fn parties_lack(
    seller: &Identity,
    buyer: &xlarge_module_partners::published::Fiscal,
) -> Vec<AppError> {
    let mut lacks = own_lacks(seller);
    lacks.extend(customer_lacks(&Buyer::from(buyer)));
    lacks
}

/// The seller and this customer, asked for a despatch advice.
pub(crate) async fn parties(
    handle: &Handle,
    partner: &str,
) -> Result<(xlarge_module_partners::published::Fiscal, String)> {
    own(&crate::identity::get(handle).await?)?;
    let (found, country) = known(handle, partner)
        .await?
        .ok_or_else(|| AppError::not_found("invoice.no_such_partner").on_field("partner"))?;
    customer(&Buyer::from(&found))?;
    Ok((found, country))
}

/// This customer as the card has them now, with their country, nothing asked.
pub(crate) async fn known(
    handle: &Handle,
    partner: &str,
) -> Result<Option<(xlarge_module_partners::published::Fiscal, String)>> {
    let Some(found) = xlarge_module_partners::published::fiscal_of(handle, partner).await? else {
        return Ok(None);
    };
    let country = crate::identity::partner_fiscal(handle, partner)
        .await?
        .country;
    Ok(Some((found, country)))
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
    customer(&Buyer::from(&found))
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
        return customer(&Buyer::from(&row));
    }
    let named =
        !blank(row.customer_first_name.as_deref()) && !blank(row.customer_family_name.as_deref());
    if row.customer_country == "TR"
        && row.base_currency == "TRY"
        && blank(row.customer_tax_number.as_deref())
        && !named
    {
        return Err(nobody(&row));
    }
    Ok(())
}

/// A customer at home with no number, and not a person known by name.
fn nobody(row: &InvoiceRow) -> AppError {
    AppError::new("invoice.file_needs_number_or_names")
        .with("partner", &row.customer_name)
        .on_field("taxNumber")
}

/// One line, as a refusal names it.
struct Said<'a> {
    description: &'a str,
    exemption: Option<&'a str>,
    withholding: Option<&'a str>,
    free: bool,
}

/// The document a refusal is about.
struct About<'a> {
    row: &'a InvoiceRow,
    profile: &'a str,
    lines: Vec<Said<'a>>,
    /// The line whose missing VAT nothing explains.
    unexplained: Option<&'a str>,
}

impl<'a> About<'a> {
    fn of(issued: &'a Invoice, profile: &'a str) -> Self {
        Self {
            row: &issued.row,
            profile,
            lines: issued
                .lines
                .iter()
                .map(|line| Said {
                    description: &line.row.description,
                    exemption: line.row.exemption_code.as_deref(),
                    withholding: line.row.withholding_code.as_deref(),
                    free: line.row.vat_rate.is_zero() || line.vat.is_zero(),
                })
                .collect(),
            unexplained: crate::ubl::unexplained(issued),
        }
    }

    /// The first line that is so, by its description.
    fn line(&self, is: impl Fn(&Said<'_>) -> bool) -> &str {
        self.lines
            .iter()
            .find(|line| is(line))
            .or(self.lines.first())
            .map_or("", |line| line.description)
    }

    fn of_partner(&self, code: &str, field: &str) -> AppError {
        AppError::new(code)
            .with("partner", &self.row.customer_name)
            .on_field(field)
    }

    /// The rule the file would break, as what a person can do about it.
    fn refusal(&self, broken: &Broken) -> AppError {
        let about = broken.about.as_str();
        let seller = broken.side == Some(Side::Seller);
        let own = |code: &str, field: &str| AppError::new(code).on_field(field);
        let line =
            |code: &str, line: &str| AppError::new(code).with("line", line).on_field("lines");
        match *broken.rule {
            said::TAX_NUMBER if seller => own("invoice.file_needs_own_tax_number", "taxNumber"),
            said::TAX_NUMBER if self.profile == "earsiv" => nobody(self.row),
            said::TAX_NUMBER => self.of_partner("invoice.file_needs_tax_number", "taxNumber"),
            said::VKN_LENGTH | said::TCKN_LENGTH => AppError::new("invoice.file_refuses_number")
                .with("partner", about)
                .on_field("taxNumber"),
            said::PARTY_NAME if seller => own("invoice.file_needs_own_name", "legalName"),
            said::PERSON if seller => own("invoice.file_needs_own_person", "firstName"),
            said::PERSON if blank(self.row.customer_first_name.as_deref()) => {
                self.of_partner("invoice.file_needs_first_name", "firstName")
            }
            said::PERSON => self.of_partner("invoice.file_needs_family_name", "familyName"),
            said::CUSTOMS_BUYER => {
                self.of_partner("invoice.file_refuses_customs_buyer", "taxNumber")
            }
            said::EXEMPTION_REASON => self
                .of_partner("invoice.file_needs_exemption", "lines")
                .with(
                    "line",
                    self.unexplained
                        .unwrap_or_else(|| self.line(|line| line.free)),
                ),
            // A type of invoice nobody can be asked to put right: it is not
            // written here yet.
            said::SPECIAL_BASE_TYPE => line(
                "invoice.file_refuses_special_base",
                self.line(|line| line.exemption == Some(about)),
            )
            .with("code", about),
            said::EXEMPTION_CODE | said::EXEMPTION_TYPE | said::REGISTERED_EXPORT_TYPE => line(
                "invoice.file_refuses_exemption",
                self.line(|line| line.exemption == Some(about)),
            )
            .with("code", about),
            // On a line that has no VAT, 555 is the wrong code for that line.
            said::NOT_555_HERE | said::NO_555_AT_ZERO => {
                let at = |free: bool| {
                    self.lines
                        .iter()
                        .find(|line| line.exemption == Some("555") && line.free == free)
                };
                match at(true) {
                    Some(free) => {
                        line("invoice.file_refuses_exemption", free.description).with("code", "555")
                    }
                    None => line(
                        "invoice.file_refuses_555",
                        at(false).map_or("", |line| line.description),
                    ),
                }
            }
            said::PERMIT_LINE => line(
                "invoice.file_refuses_702",
                self.line(|line| line.exemption == Some("702")),
            ),
            said::WITHHOLDING_TYPE => line(
                "invoice.file_refuses_withheld_export",
                self.line(|line| line.withholding.is_some()),
            ),
            said::WITHHOLDING_CODE | said::WITHHOLDING_PERCENT => {
                let code = about.split(',').next().unwrap_or("").trim();
                line(
                    "invoice.file_refuses_withholding",
                    self.line(|line| line.withholding == Some(code)),
                )
                .with("code", code)
            }
            said::AMOUNT => AppError::new("invoice.file_refuses_amount")
                .with("amount", about)
                .on_field("lines"),
            said::ORIGINAL => AppError::new("invoice.file_needs_original")
                .with(
                    "number",
                    self.row.refers_to_number.as_deref().unwrap_or("-"),
                )
                .on_field("refersToNumber"),
            said::IBAN => self.of_partner("invoice.file_needs_iban", "sellerAccount"),
            said::EXPORT_TAX_OFFICE => own("invoice.file_needs_own_tax_office", "taxOffice"),
            said::INCOTERM | said::INCOTERM_CODE => {
                self.of_partner("invoice.file_needs_incoterm", "incoterm")
            }
            said::TRANSPORT_MODE | said::TRANSPORT_MODE_CODE => {
                self.of_partner("invoice.file_needs_transport_mode", "transportMode")
            }
            said::CUSTOMS_CODE => line("invoice.file_needs_customs_code", about),
            said::DAY_AHEAD | said::DAY_OLD => AppError::new("invoice.file_refuses_day")
                .with("day", about)
                .on_field("day"),
            said::COUNTRY => self
                .of_partner("invoice.file_refuses_country", "country")
                .with("country", about),
            said::CURRENCY => AppError::new("invoice.file_refuses_currency")
                .with("currency", about)
                .on_field("currency"),
            said::RATE => AppError::new("invoice.file_needs_lira_rate")
                .with("currency", about)
                .on_field("rate"),
            _ => AppError::new("invoice.file_refused")
                .with("rule", broken.rule.name)
                .with("about", about),
        }
    }
}

/// The first rule this file breaks today, if it breaks one.
fn broken(file: &str, today: chrono::NaiveDate) -> Result<Option<Broken>> {
    let all = rules::broken_on(file, today).map_err(|_| {
        // Text no XML can carry, in a name or a note.
        AppError::new("invoice.file_refused")
            .with("rule", "XML")
            .with("about", "?")
    })?;
    Ok(all.into_iter().next())
}

/// Hold this invoice to the authority's rules, written as it is about to be
/// issued: with a number of its series, its day, its rate and its rounding.
pub(crate) fn before_issue(
    issued: &Invoice,
    parties: &Kept,
    profile: &str,
    today: chrono::NaiveDate,
) -> Result<()> {
    let row = &issued.row;
    if profile == "earsiv" && row.base_currency != "TRY" {
        return Ok(());
    }
    // A return to a supplier abroad has the export's number and an e-Archive
    // file.
    let leaves = profile == "export" && row.kind != "return";
    if goes_out(profile) || leaves {
        own(&parties.seller)?;
    }
    if goes_out(profile) {
        customer(&Buyer::from(row))?;
    }
    let file = crate::ubl::document_with_gln(
        issued,
        &parties.seller,
        parties.seller_gln.as_deref(),
        parties.customer_gln.as_deref(),
    );
    let first = broken(&file, today)?;
    let about = About::of(issued, profile);
    // The place the goods go to is asked for before what each of them is.
    if leaves
        && blank(row.customer_city.as_deref())
        && first
            .as_ref()
            .is_none_or(|broken| *broken.rule == said::CUSTOMS_CODE)
    {
        return Err(about.of_partner("invoice.file_needs_city", "city"));
    }
    match first {
        Some(broken) => Err(about.refusal(&broken)),
        None => Ok(()),
    }
}

/// What the file of an invoice from before the rules lacks: that file is given
/// as it was, whatever the authority says of it now. Nothing for one issued
/// under them, which was held to them first, and for one that is not held to
/// them.
pub(crate) fn lacks(issued: &Invoice, seller: &Identity, file: &str) -> Vec<Missing> {
    let row = &issued.row;
    let Some(profile) = row.profile.as_deref() else {
        return Vec::new();
    };
    if row.file_rules.is_some() || (profile == "earsiv" && row.base_currency != "TRY") {
        return Vec::new();
    }
    let about = About::of(issued, profile);
    let Ok(all) = rules::broken(file) else {
        return each_once([breaks("XML", "?")]);
    };
    each_once(all.iter().flat_map(|broken| {
        let refusal = about.refusal(broken);
        // The rules ask a seller without a number for nothing else.
        let unnamed = *broken.rule == said::TAX_NUMBER
            && broken.side == Some(Side::Seller)
            && blank(seller.legal_name.as_deref());
        let name =
            unnamed.then(|| AppError::new("invoice.file_needs_own_name").on_field("legalName"));
        // A rule with no words of its own is a refusal to issue there.
        let refusal = if refusal.code == "invoice.file_refused" {
            breaks(broken.rule.name, &broken.about)
        } else {
            refusal
        };
        name.into_iter().chain([refusal])
    }))
}

fn breaks(rule: &str, about: &str) -> AppError {
    AppError::new("invoice.file_breaks")
        .with("rule", rule)
        .with("about", about)
}

/// The same for a price note, with both parties as they are now. `sold` is
/// its invoice.
pub(crate) fn for_note(
    note: &Note,
    sold: &Invoice,
    seller: &Identity,
    today: chrono::NaiveDate,
) -> Result<()> {
    if note.profile == "earsiv" && note.base_currency != "TRY" {
        return Ok(());
    }
    // The customer as the note has them, for a refusal to name.
    let mut row = sold.row.clone();
    row.customer_tax_number
        .clone_from(&note.customer_tax_number);
    row.customer_city.clone_from(&note.customer_city);
    row.customer_district.clone_from(&note.customer_district);
    row.customer_first_name
        .clone_from(&note.customer_first_name);
    row.customer_family_name
        .clone_from(&note.customer_family_name);
    if goes_out(&note.profile) {
        own(seller)?;
        customer(&Buyer::from(&row))?;
    }
    let Some(broken) = broken(&crate::ubl::note_document(note, sold, seller), today)? else {
        return Ok(());
    };
    let lines: Vec<Said<'_>> = note
        .lines
        .iter()
        .map(|line| Said {
            description: &line.description,
            exemption: line.exemption_code.as_deref(),
            withholding: line.withholding_code.as_deref(),
            free: line.vat.is_zero(),
        })
        .collect();
    let unexplained = lines
        .iter()
        .find(|line| line.free && line.exemption.is_none())
        .map(|line| line.description);
    // A note on an export goes as an e-Archive invoice.
    let profile = if note.profile == "export" {
        "earsiv"
    } else {
        &note.profile
    };
    Err(About {
        row: &row,
        profile,
        lines,
        unexplained,
    }
    .refusal(&broken))
}
