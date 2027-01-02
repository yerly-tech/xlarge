//! The e-despatch file (spec 178): a UBL-TR 1.2 despatch advice written from a
//! delivery, checked the way the invoice file is. Sending it stays with the
//! enterprise module. This build wires no provider.


use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::{
    Missing, PartyOf, each_once, parties_lack, party_address, party_parts, state_of,
};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::series;

/// The series the file's number is counted from. The letters come from the
/// fiscal identity (`EIR` until changed) and are not this prefix.
const SERIES: &str = "edocument.despatch";

/// One line of the file, in the shape stock publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLine {
    pub position: i64,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
}

/// Who carries the goods: a driver with the vehicle's plate, a carrier, or
/// both. The file cannot go without one of the two.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Carried {
    pub plate: Option<String>,
    /// What the person said of the plate. A file written before anybody was
    /// asked has no answer, and its shape says it as it always did.
    pub foreign_plate: Option<bool>,
    pub driver_first_name: Option<String>,
    pub driver_family_name: Option<String>,
    /// The driver's identity number.
    pub driver_number: Option<String>,
    pub carrier_name: Option<String>,
    pub carrier_tax_number: Option<String>,
}

/// What the file is built from. The number is stored, so a second write of
/// the same delivery is the same file.
#[derive(Debug, Clone)]
pub struct Note<'a> {
    pub id: String,
    pub number: String,
    pub shipped_on: String,
    /// `09:30:00`, when the goods left.
    pub shipped_at: String,
    pub customer: PartyOf<'a>,
    pub supplier: PartyOf<'a>,
    pub carried: Carried,
    pub lines: Vec<NoteLine>,
}

/// The file a download hands back.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DespatchFile {
    pub id: String,
    pub number: String,
    pub xml: String,
    pub filename: String,
    /// `kept`: whole, and the same bytes at every download. `incomplete`: from
    /// before the rules, given as it can be written, and not kept.
    pub state: String,
    /// What an incomplete one lacks, in the words a new one is refused with.
    pub missing: Vec<Missing>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ask {
    pub id: String,
    pub plate: Option<String>,
    /// The vehicle is registered abroad. A plate that is not shaped like a
    /// Turkish one is refused without it: a typing mistake is not a foreign
    /// plate.
    pub foreign_plate: Option<bool>,
    /// `09:30`. Left out, the hour the delivery note was written.
    pub time: Option<String>,
    pub driver_first_name: Option<String>,
    pub driver_family_name: Option<String>,
    pub driver_number: Option<String>,
    pub carrier_name: Option<String>,
    pub carrier_tax_number: Option<String>,
}

fn tag(name: &str, text: &str) -> String {
    format!("<cbc:{name}>{}</cbc:{name}>", esc(text))
}

/// The UBL-TR 1.2 despatch advice, in the order the package's schema gives.
/// The signature is the integrator's to add. A note with no line is refused.
pub fn document(note: &Note<'_>) -> Result<String> {
    if note.lines.is_empty() {
        return Err(AppError::new("edocument.despatch_needs_lines").on_field("lines"));
    }
    let day = day_of(&note.shipped_on);
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x += r#"<DespatchAdvice xmlns="urn:oasis:names:specification:ubl:schema:xsd:DespatchAdvice-2" xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2" xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">"#;
    x += &tag("UBLVersionID", "2.1");
    x += &tag("CustomizationID", "TR1.2");
    x += &tag("ProfileID", "TEMELIRSALIYE");
    x += &tag("ID", &note.number);
    x += &tag("CopyIndicator", "false");
    x += &tag("UUID", &uuid_of(&note.id));
    x += &tag("IssueDate", &day);
    x += &tag("IssueTime", &note.shipped_at);
    x += &tag("DespatchAdviceTypeCode", "SEVK");
    x += &format!(
        "<cac:DespatchSupplierParty><cac:Party>{}</cac:Party></cac:DespatchSupplierParty>",
        party_parts(&note.supplier)
    );
    x += &format!(
        "<cac:DeliveryCustomerParty><cac:Party>{}</cac:Party></cac:DeliveryCustomerParty>",
        party_parts(&note.customer)
    );
    x += "<cac:Shipment><cbc:ID>1</cbc:ID>";
    x += &stage(&note.carried);
    x += "<cac:Delivery>";
    x += &party_address("DeliveryAddress", &note.customer);
    if let Some(carrier) = note.carried.carrier_name.as_deref() {
        x += &format!(
            "<cac:CarrierParty>{}</cac:CarrierParty>",
            party_parts(&PartyOf {
                tax_number: note.carried.carrier_tax_number.as_deref(),
                name: carrier,
                country: "TR",
                ..PartyOf::default()
            })
        );
    }
    x += "<cac:Despatch>";
    x += &tag("ActualDespatchDate", &day);
    x += &tag("ActualDespatchTime", &note.shipped_at);
    x += "</cac:Despatch></cac:Delivery></cac:Shipment>";
    for line in &note.lines {
        x += "<cac:DespatchLine>";
        x += &tag("ID", &line.position.to_string());
        x += &format!(
            r#"<cbc:DeliveredQuantity unitCode="{}">{}</cbc:DeliveredQuantity>"#,
            unit_code(line.unit.as_deref()),
            line.qty
        );
        x += &format!(
            "<cac:OrderLineReference>{}</cac:OrderLineReference>",
            tag("LineID", &line.position.to_string())
        );
        x += &format!(
            "<cac:Item>{}</cac:Item></cac:DespatchLine>",
            tag("Name", &line.description)
        );
    }
    x += "</DespatchAdvice>";
    Ok(x)
}

/// The vehicle and its driver, when either is known.
fn stage(carried: &Carried) -> String {
    let mut inside = String::new();
    if let Some(plate) = carried.plate.as_deref() {
        // Written without spaces.
        let plate = plain_plate(plate);
        let foreign = carried
            .foreign_plate
            .unwrap_or_else(|| !crate::rules::plate_ok(&plate));
        let scheme = if foreign { "YABANCIPLAKA" } else { "PLAKA" };
        inside += &format!(
            r#"<cac:TransportMeans><cac:RoadTransport><cbc:LicensePlateID schemeID="{scheme}">{}</cbc:LicensePlateID></cac:RoadTransport></cac:TransportMeans>"#,
            esc(&plate)
        );
    }
    if let (Some(first), Some(family), Some(number)) = (
        carried.driver_first_name.as_deref(),
        carried.driver_family_name.as_deref(),
        carried.driver_number.as_deref(),
    ) {
        inside += "<cac:DriverPerson>";
        inside += &tag("FirstName", first);
        inside += &tag("FamilyName", family);
        inside += &tag("NationalityID", number);
        inside += "</cac:DriverPerson>";
    }
    if inside.is_empty() {
        return inside;
    }
    format!("<cac:ShipmentStage>{inside}</cac:ShipmentStage>")
}

/// A plate as the file writes it: capitals, no spaces.
fn plain_plate(plate: &str) -> String {
    plate
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

/// Profiles this file writes. `HKSIRSALIYE` is the produce-market profile the
/// same package names beside `TEMELIRSALIYE`.
const PROFILES: [&str; 2] = ["TEMELIRSALIYE", "HKSIRSALIYE"];

/// Types this file writes. `MATBUDAN` is a paper note copied in, beside `SEVK`.
const TYPES: [&str; 2] = ["SEVK", "MATBUDAN"];

/// What a check of a despatch advice answers. The same shape the invoice
/// check answers, plus the trailer plate when the file carries one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub customization: String,
    pub profile: String,
    pub type_code: String,
    pub number: String,
    pub uuid: String,
    pub day: String,
    pub plate: Option<String>,
}

/// The same checks the invoice file gets, for a despatch advice. A bad
/// customization, profile, type, number, day or line is refused, and so is
/// a file with no line, and one that breaks a rule of GIB's (`rules`), with
/// what is missing named. The table's own asserts keep the stored number.
pub fn check(xml: &str) -> Result<Checked> {
    if !xml.contains("<DespatchAdvice") {
        return Err(AppError::new("edocument.bad_despatch"));
    }
    let customization = required(xml, "CustomizationID")?;
    if !matches!(customization.as_str(), "TR1.2" | "TR1.2.1") {
        return Err(AppError::new("edocument.bad_despatch").on_field("customization"));
    }
    if required(xml, "UBLVersionID")? != "2.1" {
        return Err(AppError::new("edocument.bad_despatch").on_field("version"));
    }
    let profile = required(xml, "ProfileID")?;
    if !PROFILES.contains(&profile.as_str()) {
        return Err(AppError::new("edocument.bad_despatch").on_field("profile"));
    }
    let type_code = required(xml, "DespatchAdviceTypeCode")?;
    if !TYPES.contains(&type_code.as_str()) {
        return Err(AppError::new("edocument.bad_despatch").on_field("type"));
    }
    let number = required(xml, "ID")?;
    if !number_ok(&number) {
        return Err(AppError::new("edocument.bad_despatch").on_field("number"));
    }
    let uuid = required(xml, "UUID")?;
    if !uuid_ok(&uuid) {
        return Err(AppError::new("edocument.bad_despatch").on_field("uuid"));
    }
    if required(xml, "CopyIndicator")? != "false" {
        return Err(AppError::new("edocument.bad_despatch").on_field("copy"));
    }
    let day = required(xml, "IssueDate")?;
    if NaiveDate::parse_from_str(&day, "%Y-%m-%d").is_err() {
        return Err(AppError::new("edocument.bad_despatch").on_field("day"));
    }
    if !clock_ok(&required(xml, "IssueTime")?) {
        return Err(AppError::new("edocument.bad_despatch").on_field("time"));
    }
    if !party_names(xml, "DespatchSupplierParty") || !party_names(xml, "DeliveryCustomerParty") {
        return Err(AppError::new("edocument.bad_despatch").on_field("party"));
    }
    let moved = required(xml, "ActualDespatchDate")?;
    if NaiveDate::parse_from_str(&moved, "%Y-%m-%d").is_err() {
        return Err(AppError::new("edocument.bad_despatch").on_field("day"));
    }
    let plate = plate_of(xml)?;
    let lines = xml.matches("<cac:DespatchLine>").count();
    if lines == 0 || lines != xml.matches("</cac:DespatchLine>").count() {
        return Err(AppError::new("edocument.despatch_needs_lines").on_field("lines"));
    }
    for line in xml.split("<cac:DespatchLine>").skip(1) {
        line_ok(line)?;
    }
    crate::rules::keeps(xml)?;
    Ok(Checked {
        customization,
        profile,
        type_code,
        number,
        uuid,
        day,
        plate,
    })
}

/// The file for one delivery. It is written once and kept whole, so a second
/// download is the same bytes whatever has changed on the customer's card, the
/// seller's identity or the delivery since. What the file cannot go without is
/// asked for before the number is taken. A missing delivery is stock's own
/// refusal. One written before the file was kept is given as it can be
/// ([`given`]), and never refused for what is asked of a new one.
pub async fn file(ctx: &Ctx, ask: Ask) -> Result<DespatchFile> {
    let handle = ctx.handle();
    let source = xlarge_module_stock::published::despatch_source(handle, ask.id.trim()).await?;
    let before = kept(handle, &source.id).await?;
    if let Some(Kept {
        number,
        xml: Some(xml),
        ..
    }) = before
    {
        return Ok(handed(source.id, number, xml, Vec::new()));
    }
    if source.lines.is_empty() {
        return Err(AppError::new("edocument.despatch_needs_lines").on_field("lines"));
    }
    let plate = tidy_plate(ask.plate)?;
    let asked = Kept {
        number: String::new(),
        xml: None,
        foreign_plate: plate.as_ref().map(|_| ask.foreign_plate.unwrap_or(false)),
        plate,
        shipped_at: clock_of(ask.time)?,
        driver_first_name: tidy(ask.driver_first_name),
        driver_family_name: tidy(ask.driver_family_name),
        driver_number: tidy(ask.driver_number),
        carrier_name: tidy(ask.carrier_name),
        carrier_tax_number: match tidy(ask.carrier_tax_number) {
            None => None,
            given => xlarge_module_partners::published::tax_number_checked(given)?,
        },
    };
    let mut whole = asked.under(before.as_ref());
    if whole.shipped_at.is_none() {
        // `2026-10-02 12:00 Europe/Istanbul`: the hour where the workspace is.
        whole.shipped_at = source.written_at.and_then(|at| {
            let stamp = xlarge_platform::clock::stamp(at, ctx.timezone());
            Some(format!("{}:00", stamp.split(' ').nth(1)?))
        });
    }
    if whole.carrier_name.is_none() && whole.driver_number.is_none() {
        whole.carrier_name = tidy(source.carrier.clone());
    }
    if let Some(before) = &before {
        // A plate typed now is still asked about: it stays with the row.
        if before.plate.is_none() {
            whole.plate_as_said()?;
        }
        return given(ctx, &source, whole).await;
    }
    // The seller is invoice's to keep: without it there is nobody to name.
    if !ctx.workspace_has("invoice") {
        return Err(AppError::new("edocument.despatch_needs_seller").on_field("id"));
    }
    let partner = source.partner.as_deref().ok_or_else(|| {
        AppError::new("edocument.despatch_needs_customer")
            .with("partner", &source.partner_name)
            .on_field("id")
    })?;
    let (customer, country) =
        xlarge_module_invoice::published::file_parties(handle, partner).await?;
    whole.asked_for(&customer)?;
    let seller = xlarge_module_invoice::published::seller_identity(handle).await?;
    let letters = &seller.eirsaliye_letters;
    let letters = if letters.len() == 3 && letters.chars().all(|ch| ch.is_ascii_uppercase()) {
        letters.as_str()
    } else {
        "EIR"
    };
    let year = year_of(&source.shipped_on, ctx);
    let parties = Parties {
        customer: &customer,
        country: &country,
        seller: &seller,
    };
    // Written once with a number nobody took, so that whatever the checks
    // refuse is refused before one is.
    let number = format!("{letters}{year}{:09}", 0);
    let xml = written(&source, &parties, &whole, &number)?;
    check(&xml)?;
    crate::rules::keeps_on(&xml, ctx.today().date)?;
    let taken = keep(handle, &source.id, Some((letters, &year)), whole).await?;
    let xml = match taken.xml {
        Some(xml) => xml,
        None => {
            let xml = written(&source, &parties, &taken, &taken.number)?;
            check(&xml)?;
            keep_file(handle, &source.id, xml).await?
        }
    };
    Ok(handed(source.id, taken.number, xml, Vec::new()))
}

/// The file of an advice that has its number and no file kept: one issued
/// before the file was kept, and before most of what is asked for today was.
/// The goods have left, so nothing is asked and nothing refused: it is written
/// with what the row, the customer and the seller have. It is kept once it
/// lacks nothing. Until then what is filled in later still reaches it, as it
/// did when every download was written anew, and the answer says what it lacks.
async fn given(
    ctx: &Ctx,
    source: &xlarge_module_stock::published::DespatchSource,
    whole: Kept,
) -> Result<DespatchFile> {
    let handle = ctx.handle();
    let invoices = ctx.workspace_has("invoice");
    let known = match source.partner.as_deref() {
        Some(partner) if invoices => {
            xlarge_module_invoice::published::file_parties_as_they_are(handle, partner).await?
        }
        _ => None,
    };
    let (customer, country) = known.unwrap_or_else(|| {
        let customer = xlarge_module_partners::published::Fiscal {
            name: source.partner_name.clone(),
            ..Default::default()
        };
        (customer, "TR".into())
    });
    let seller = if invoices {
        xlarge_module_invoice::published::seller_identity(handle).await?
    } else {
        xlarge_module_invoice::published::Identity::default()
    };
    let taken = keep(handle, &source.id, None, whole).await?;
    if let Some(xml) = taken.xml {
        return Ok(handed(source.id.clone(), taken.number, xml, Vec::new()));
    }
    let parties = Parties {
        customer: &customer,
        country: &country,
        seller: &seller,
    };
    let xml = written(source, &parties, &taken, &taken.number)?;
    let (xml, missing) = match check(&xml) {
        Ok(_) => (keep_file(handle, &source.id, xml).await?, Vec::new()),
        Err(refusal) => {
            let missing = lacking(&xml, &parties, &taken, refusal);
            (xml, missing)
        }
    };
    Ok(handed(source.id.clone(), taken.number, xml, missing))
}

/// Everything this file lacks: what a new one is asked for, in the same words,
/// then any other rule it breaks. `refusal` is what the check stopped at.
fn lacking(xml: &str, parties: &Parties<'_>, kept: &Kept, refusal: AppError) -> Vec<Missing> {
    use crate::rules::said;
    let mut found = parties_lack(parties.seller, parties.customer);
    found.extend(kept.lacks(parties.customer));
    // Said above already, by the card or the form each is filled in on.
    let asked = [
        &said::TAX_NUMBER,
        &said::PARTY_NAME,
        &said::PERSON,
        &said::DESPATCH_DISTRICT,
        &said::DESPATCH_CITY,
        &said::DESPATCH_ZIP,
        &said::CARRIER_OR_DRIVER,
        &said::PLATE,
    ];
    for broken in crate::rules::broken(xml).unwrap_or_default() {
        if asked.contains(&broken.rule) {
            continue;
        }
        found.push(if *broken.rule == said::FOREIGN_PLATE_SHAPE {
            // Stored with the number, and a stored plate stays.
            AppError::new("edocument.despatch_plate_stays").with("about", &broken.about)
        } else {
            broken.refusal()
        });
    }
    if found.is_empty() {
        found.push(refusal);
    }
    each_once(found)
}

fn handed(id: String, number: String, xml: String, missing: Vec<Missing>) -> DespatchFile {
    DespatchFile {
        id,
        filename: format!("{number}.xml"),
        number,
        xml,
        state: state_of(&missing).into(),
        missing,
    }
}

/// Who the file names.
struct Parties<'a> {
    customer: &'a xlarge_module_partners::published::Fiscal,
    country: &'a str,
    seller: &'a xlarge_module_invoice::published::Identity,
}

/// The file's text under this number. Whether it lacks something is `check`'s
/// to say.
fn written(
    source: &xlarge_module_stock::published::DespatchSource,
    parties: &Parties<'_>,
    kept: &Kept,
    number: &str,
) -> Result<String> {
    let Parties {
        customer,
        country,
        seller,
    } = parties;
    let note = Note {
        id: source.id.clone(),
        number: number.to_string(),
        shipped_on: source.shipped_on.clone(),
        shipped_at: kept.shipped_at.clone().unwrap_or_else(|| "00:00:00".into()),
        customer: PartyOf {
            tax_number: customer.tax_number.as_deref(),
            gln: None,
            name: &customer.name,
            first_name: customer.first_name.as_deref(),
            family_name: customer.family_name.as_deref(),
            address: customer.address.as_deref(),
            district: customer.district.as_deref(),
            city: customer.city.as_deref(),
            zip: customer.zip.as_deref(),
            country,
            tax_office: None,
        },
        supplier: PartyOf {
            tax_number: seller.tax_number.as_deref(),
            gln: None,
            name: seller.legal_name.as_deref().unwrap_or(""),
            first_name: seller.first_name.as_deref(),
            family_name: seller.family_name.as_deref(),
            address: seller.address.as_deref(),
            district: seller.district.as_deref(),
            city: seller.city.as_deref(),
            zip: None,
            country: "TR",
            tax_office: seller.tax_office.as_deref(),
        },
        carried: Carried {
            plate: kept.plate.clone(),
            foreign_plate: kept.foreign_plate,
            driver_first_name: kept.driver_first_name.clone(),
            driver_family_name: kept.driver_family_name.clone(),
            driver_number: kept.driver_number.clone(),
            carrier_name: kept.carrier_name.clone(),
            carrier_tax_number: kept.carrier_tax_number.clone(),
        },
        lines: source
            .lines
            .iter()
            .map(|line| NoteLine {
                position: line.position,
                description: line.description.clone(),
                qty: line.qty,
                unit: line.unit.clone(),
            })
            .collect(),
    };
    document(&note)
}

fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// `9:30` or `09:30:00` as the file writes an hour.
fn clock_of(time: Option<String>) -> Result<Option<String>> {
    let Some(time) = tidy(time) else {
        return Ok(None);
    };
    chrono::NaiveTime::parse_from_str(&time, "%H:%M:%S")
        .or_else(|_| chrono::NaiveTime::parse_from_str(&time, "%H:%M"))
        .map(|time| Some(time.format("%H:%M:%S").to_string()))
        .map_err(|_| AppError::new("edocument.bad_time").on_field("time"))
}

fn tidy_plate(plate: Option<String>) -> Result<Option<String>> {
    let Some(plate) = plate else {
        return Ok(None);
    };
    let plate = plate.trim().to_string();
    if plate.is_empty() {
        return Ok(None);
    }
    if plate.chars().count() > 20 {
        return Err(AppError::new("edocument.bad_despatch").on_field("plate"));
    }
    if !plain_plate(&plate)
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(AppError::new("edocument.gib.plate_shape")
            .with("about", &plate)
            .on_field("plate"));
    }
    Ok(Some(plate))
}

/// What is stored with a delivery's file: its number, and what was typed.
#[derive(Debug, Default, Deserialize, SurrealValue)]
struct Kept {
    number: String,
    plate: Option<String>,
    foreign_plate: Option<bool>,
    /// The file as it was first written. Everything it prints is in it, so a
    /// later change to the customer's card does not reach it.
    xml: Option<String>,
    shipped_at: Option<String>,
    driver_first_name: Option<String>,
    driver_family_name: Option<String>,
    driver_number: Option<String>,
    carrier_name: Option<String>,
    carrier_tax_number: Option<String>,
}

impl Kept {
    /// What was typed now, under what is already stored: a stored value stays,
    /// and only a gap is filled.
    fn under(self, before: Option<&Kept>) -> Kept {
        let Some(before) = before else {
            return self;
        };
        let first = |stored: &Option<String>, typed: Option<String>| stored.clone().or(typed);
        Kept {
            number: before.number.clone(),
            xml: before.xml.clone(),
            // The answer is about the plate that is kept.
            foreign_plate: match before.plate {
                Some(_) => before.foreign_plate,
                None => self.foreign_plate,
            },
            plate: first(&before.plate, self.plate),
            shipped_at: first(&before.shipped_at, self.shipped_at),
            driver_first_name: first(&before.driver_first_name, self.driver_first_name),
            driver_family_name: first(&before.driver_family_name, self.driver_family_name),
            driver_number: first(&before.driver_number, self.driver_number),
            carrier_name: first(&before.carrier_name, self.carrier_name),
            carrier_tax_number: first(&before.carrier_tax_number, self.carrier_tax_number),
        }
    }

    /// A plate that is not shaped like a Turkish one is one the person says is
    /// foreign.
    fn plate_as_said(&self) -> Result<()> {
        if let (Some(plate), Some(false)) = (self.plate.as_deref(), self.foreign_plate)
            && !crate::rules::plate_ok(&plain_plate(plate))
        {
            return Err(AppError::new("edocument.plate_not_turkish")
                .with("about", plate)
                .on_field("plate"));
        }
        Ok(())
    }

    /// Refuse, naming what is missing, before a number is taken.
    fn asked_for(&self, customer: &xlarge_module_partners::published::Fiscal) -> Result<()> {
        self.lacks(customer).into_iter().next().map_or(Ok(()), Err)
    }

    /// Everything a new advice is refused for, in the order asked.
    fn lacks(&self, customer: &xlarge_module_partners::published::Fiscal) -> Vec<AppError> {
        let missing = |code: &str, field: &str| {
            AppError::new(code)
                .with("partner", &customer.name)
                .on_field(field)
        };
        let mut lacks = Vec::new();
        if !customer.zip.as_deref().is_some_and(crate::rules::zip_ok) {
            lacks.push(missing("edocument.despatch_needs_zip", "zip"));
        }
        let driver = [
            &self.driver_first_name,
            &self.driver_family_name,
            &self.driver_number,
        ];
        let named = driver.iter().filter(|part| part.is_some()).count();
        if named == 0 && self.carrier_name.is_none() {
            lacks.push(missing(
                "edocument.despatch_needs_carrier",
                "driverFirstName",
            ));
        }
        if named > 0 && named < driver.len() {
            lacks.push(missing("edocument.despatch_needs_driver", "driverNumber"));
        }
        if named > 0 && self.plate.is_none() {
            lacks.push(missing("edocument.despatch_needs_plate", "plate"));
        }
        lacks.extend(self.plate_as_said().err());
        if self.carrier_name.is_some() && self.carrier_tax_number.is_none() {
            lacks.push(missing(
                "edocument.despatch_needs_carrier_number",
                "carrierTaxNumber",
            ));
        }
        lacks
    }
}

async fn kept(handle: &Handle, id: &str) -> Result<Option<Kept>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT number, plate, foreign_plate, xml, shipped_at, driver_first_name, driver_family_name,
                    driver_number, carrier_name, carrier_tax_number
             FROM type::record('edocument_despatch', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Take the number once, from the series of these letters and this year, and
/// store what was typed with it, in one write. Of two first downloads at once
/// the one that came first is stored whole, and the other finds it there and
/// takes nothing. Without a series the row is an earlier one: it keeps its
/// number and has its gaps filled.
async fn keep(
    handle: &Handle,
    id: &str,
    series: Option<(&str, &str)>,
    whole: Kept,
) -> Result<Kept> {
    let values = serde_json::json!({
        "plate": whole.plate,
        "foreign_plate": whole.foreign_plate,
        "shipped_at": whole.shipped_at,
        "driver_first_name": whole.driver_first_name,
        "driver_family_name": whole.driver_family_name,
        "driver_number": whole.driver_number,
        "carrier_name": whole.carrier_name,
        "carrier_tax_number": whole.carrier_tax_number,
    });
    if let Some((letters, year)) = series {
        series::ensure_fixed(
            handle,
            series::NewSeries {
                key: SERIES.into(),
                prefix: String::new(),
                padding: 9,
                reset: series::Reset::Yearly,
                show_period: false,
            },
        )
        .await?;
        // Held while the number is taken, the same way an invoice number is: the
        // in-memory engine can lose an update when two writers meet on the series.
        let _turn = series::hold(handle).await;
        series::resume(handle, SERIES, year, async {
            handle
                .conn()
                .query("SELECT VALUE number FROM edocument_despatch")
                .await?
                .check()
        })
        .await?;
        // Named in capitals so the tenant-boundary scan can see this is the SQL
        // `series::taking` returns, not a caller's text.
        #[allow(non_snake_case)]
        let TAKE = series::taking(SERIES, year, "sequence")?;
        handle
            .guarded(format!(
                "IF !record::exists(type::record('edocument_despatch', $id)) {{
                     {TAKE}
                     LET $number = $letters + $year + $sequence;
                     CREATE type::record('edocument_despatch', $id) SET
                         number = $number,
                         foreign_plate = $kept.foreign_plate ?? NONE,
                         plate = $kept.plate ?? NONE,
                         shipped_at = $kept.shipped_at ?? NONE,
                         driver_first_name = $kept.driver_first_name ?? NONE,
                         driver_family_name = $kept.driver_family_name ?? NONE,
                         driver_number = $kept.driver_number ?? NONE,
                         carrier_name = $kept.carrier_name ?? NONE,
                         carrier_tax_number = $kept.carrier_tax_number ?? NONE,
                         written_at = time::now();
                 }};"
            ))
            .bind("id", id.to_string())
            .bind("letters", letters.to_string())
            .bind("year", year.to_string())
            .bind("kept", values)
            .run()
            .await?;
    } else {
        handle
            .guarded(
                "UPDATE type::record('edocument_despatch', $id) SET
                     foreign_plate = IF plate = NONE THEN $kept.foreign_plate ?? NONE
                         ELSE foreign_plate END,
                     plate = plate ?? $kept.plate ?? NONE,
                     shipped_at = shipped_at ?? $kept.shipped_at ?? NONE,
                     driver_first_name = driver_first_name ?? $kept.driver_first_name ?? NONE,
                     driver_family_name = driver_family_name ?? $kept.driver_family_name ?? NONE,
                     driver_number = driver_number ?? $kept.driver_number ?? NONE,
                     carrier_name = carrier_name ?? $kept.carrier_name ?? NONE,
                     carrier_tax_number = carrier_tax_number ?? $kept.carrier_tax_number ?? NONE,
                     written_at = written_at ?? time::now();",
            )
            .bind("id", id.to_string())
            .bind("kept", values)
            .run()
            .await?;
    }
    kept(handle, id)
        .await?
        .ok_or_else(|| AppError::new("edocument.bad_despatch").on_field("number"))
}

/// Keep the file, once: of two first downloads the one that came first stays.
async fn keep_file(handle: &Handle, id: &str, xml: String) -> Result<String> {
    handle
        .guarded("UPDATE type::record('edocument_despatch', $id) SET xml = xml ?? $xml;")
        .bind("id", id.to_string())
        .bind("xml", xml)
        .run()
        .await?;
    kept(handle, id)
        .await?
        .and_then(|kept| kept.xml)
        .ok_or_else(|| AppError::new("edocument.bad_despatch").on_field("number"))
}

fn year_of(shipped_on: &str, ctx: &Ctx) -> String {
    let year: String = shipped_on.chars().take(4).collect();
    if year.len() == 4 && year.chars().all(|ch| ch.is_ascii_digit()) {
        year
    } else {
        series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone())
    }
}

fn day_of(shipped_on: &str) -> String {
    let day: String = shipped_on.chars().take(10).collect();
    if day.len() == 10 && day.as_bytes().get(4) == Some(&b'-') {
        day
    } else {
        shipped_on.to_string()
    }
}

fn uuid_of(id: &str) -> String {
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

fn unit_code(unit: Option<&str>) -> &'static str {
    match unit.unwrap_or("").to_ascii_uppercase().as_str() {
        "KG" => "KGM",
        "L" => "LTR",
        "M" => "MTR",
        _ => "C62",
    }
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn required(xml: &str, tag: &str) -> Result<String> {
    text_of(xml, tag).ok_or_else(|| AppError::new("edocument.bad_despatch").on_field(tag))
}

/// The first exact `<cbc:tag>…</cbc:tag>`. A tag that carries an attribute
/// (`schemeID`, `unitCode`) is a different element and is not this one.
fn text_of(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<cbc:{tag}>");
    let close = format!("</cbc:{tag}>");
    let start = xml.find(&open)?;
    let rest = &xml[start + open.len()..];
    let end = rest.find(&close)?;
    let text = crate::xml::text(&rest[..end]);
    (!text.is_empty()).then_some(text)
}

fn number_ok(number: &str) -> bool {
    let bytes = number.as_bytes();
    bytes.len() == 16
        && bytes[..3].iter().all(|byte| byte.is_ascii_uppercase())
        && bytes[3..].iter().all(|byte| byte.is_ascii_digit())
}

fn uuid_ok(uuid: &str) -> bool {
    let parts: Vec<&str> = uuid.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(parts.iter())
            .all(|(len, part)| part.len() == *len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

fn clock_ok(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes
            .iter()
            .enumerate()
            .all(|(at, byte)| matches!(at, 2 | 5) || byte.is_ascii_digit())
}

fn party_names(xml: &str, tag: &str) -> bool {
    let start = format!("<cac:{tag}>");
    let end = format!("</cac:{tag}>");
    let Some(at) = xml.find(&start) else {
        return false;
    };
    let rest = &xml[at..];
    let Some(stop) = rest.find(&end) else {
        return false;
    };
    rest[..stop].contains("<cbc:Name>")
}

/// The plate, whose element says in an attribute whether it is foreign.
fn plate_text(xml: &str) -> Option<String> {
    let rest = &xml[xml.find("<cbc:LicensePlateID")?..];
    let rest = &rest[rest.find('>')? + 1..];
    let text = crate::xml::text(&rest[..rest.find("</")?]);
    (!text.is_empty()).then_some(text)
}

fn plate_of(xml: &str) -> Result<Option<String>> {
    if xml.contains("<cbc:LicensePlateID>") || xml.contains("<cbc:LicensePlateID ") {
        let plate = plate_text(xml)
            .ok_or_else(|| AppError::new("edocument.bad_despatch").on_field("plate"))?;
        if plate.chars().count() > 20 {
            return Err(AppError::new("edocument.bad_despatch").on_field("plate"));
        }
        return Ok(Some(plate));
    }
    Ok(None)
}

fn line_ok(line: &str) -> Result<()> {
    let refuse = || AppError::new("edocument.bad_despatch").on_field("lines");
    let Some(id) = text_of(line, "ID") else {
        return Err(refuse());
    };
    if id.parse::<i64>().is_err() {
        return Err(refuse());
    }
    let open = "<cbc:DeliveredQuantity";
    let Some(at) = line.find(open) else {
        return Err(refuse());
    };
    let rest = &line[at + open.len()..];
    let Some(gt) = rest.find('>') else {
        return Err(refuse());
    };
    let unit = attribute(&rest[..gt], "unitCode").ok_or_else(refuse)?;
    if unit.is_empty() {
        return Err(refuse());
    }
    let body = &rest[gt + 1..];
    let Some(stop) = body.find("</cbc:DeliveredQuantity>") else {
        return Err(refuse());
    };
    let qty = crate::check::decimal(&crate::xml::text(&body[..stop])).ok_or_else(refuse)?;
    if qty.is_sign_negative() {
        return Err(refuse());
    }
    let Some(name) = text_of(line, "Name") else {
        return Err(refuse());
    };
    if name.trim().is_empty() {
        return Err(refuse());
    }
    Ok(())
}

fn attribute(attrs: &str, name: &str) -> Option<String> {
    let key = format!("{name}=\"");
    let at = attrs.find(&key)?;
    let rest = &attrs[at + key.len()..];
    let end = rest.find('"')?;
    Some(crate::xml::value(rest[..end].trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note() -> Note<'static> {
        Note {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            number: "EIR2026000000001".into(),
            shipped_on: "2026-09-30".into(),
            shipped_at: "09:30:00".into(),
            customer: PartyOf {
                tax_number: Some("1111111114"),
                name: "Deniz Su",
                district: Some("Konak"),
                city: Some("Izmir"),
                zip: Some("35250"),
                country: "TR",
                ..PartyOf::default()
            },
            supplier: PartyOf {
                tax_number: Some("1234567890"),
                name: "Acme Laboratuvar",
                district: Some("Kadikoy"),
                city: Some("Istanbul"),
                country: "TR",
                ..PartyOf::default()
            },
            carried: Carried {
                plate: Some("34 ABC 34".into()),
                driver_first_name: Some("Mehmet".into()),
                driver_family_name: Some("Demir".into()),
                driver_number: Some("10000000146".into()),
                ..Carried::default()
            },
            lines: vec![NoteLine {
                position: 1,
                description: "Kit".into(),
                qty: Decimal::ONE,
                unit: None,
            }],
        }
    }

    #[test]
    fn a_despatch_file_checks_and_a_second_write_is_the_same() {
        let xml = document(&note()).expect("the file");
        let checked = check(&xml).expect("it checks");
        assert_eq!(checked.customization, "TR1.2");
        assert_eq!(checked.profile, "TEMELIRSALIYE");
        assert_eq!(checked.type_code, "SEVK");
        assert_eq!(checked.number, "EIR2026000000001");
        assert_eq!(checked.day, "2026-09-30");
        assert_eq!(checked.plate.as_deref(), Some("34ABC34"));
        assert!(xml.contains(r#"schemeID="VKN""#));
        assert!(
            xml.contains(r#"<cbc:LicensePlateID schemeID="PLAKA">34ABC34</cbc:LicensePlateID>"#)
        );
        assert!(xml.contains(r#"unitCode="C62""#));
        assert_eq!(document(&note()).unwrap(), xml);

        // A letter may be written as its number, in any of these.
        let numbered = xml
            .replace(">EIR2026", ">E&#73;R2026")
            .replace(">34ABC34<", "><![CDATA[34]]>AB&#x43;34<");
        assert_ne!(numbered, xml);
        assert_eq!(check(&numbered).expect("it checks"), checked);
        assert_eq!(
            text_of("<cbc:Name>&amp;lt;</cbc:Name>", "Name").unwrap(),
            "&lt;"
        );

        let refuse = |xml: &str, field: &str| {
            let err = check(xml).expect_err(field);
            assert_eq!(err.code, "edocument.bad_despatch");
            assert_eq!(err.field.as_deref(), Some(field));
        };
        refuse(&xml.replace("TR1.2", "TR1.0"), "customization");
        refuse(&xml.replace("TEMELIRSALIYE", "TEMELFATURA"), "profile");
        refuse(&xml.replace(">SEVK<", ">SATIS<"), "type");
        refuse(&xml.replace("EIR2026000000001", "EIR2026"), "number");
        refuse(&xml.replace(&checked.uuid, "not-a-uuid"), "uuid");
        refuse(&xml.replace("2026-09-30", "2026-13-40"), "day");
        refuse(
            &xml.replace(
                r#"<cbc:DeliveredQuantity unitCode="C62">1</cbc:DeliveredQuantity>"#,
                r#"<cbc:DeliveredQuantity unitCode="C62">-1</cbc:DeliveredQuantity>"#,
            ),
            "lines",
        );
        let head = xml.split("<cac:DespatchLine>").next().unwrap();
        assert_eq!(
            check(&format!("{head}</DespatchAdvice>")).unwrap_err().code,
            "edocument.despatch_needs_lines"
        );
    }
}
