//! The workspace's own fiscal identity, and what invoice keeps on a partner
//! (spec 020).
//!
//! One row, `invoice_identity:own`: the legal name, tax number (its check
//! digits checked as a partner's are), tax office and address an invoice
//! prints for its seller, and the three letters each profile's series begins
//! with. A fourth series, three letters starting at EIR, numbers a delivery
//! note's own file and the e-despatch advice. Stock writes the note's file
//! (spec 163), in this product's names. Edocument writes the UBL-TR 1.2
//! advice spec 184 names, and checks it. The workspace switch ships off. On
//! a partner, invoice keeps whether it receives e-invoices — which routes
//! its invoices to e-Fatura, set by hand and checked against the tax
//! authority's list of registered users until the enterprise sending module
//! asks that list (P5) — whether it is marked as an e-despatch user, set
//! the same way, its tax office, and its country. This build sends nothing:
//! a published upload path is not here. The note's own file is not an
//! authority e-despatch.
//! Every change is an audited action, so who changed a box and when is in
//! the chain (2026-10-02).

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::invoices::tidy;
use crate::model::{Identity, IdentityChange, PartnerFiscal, PartnerFiscalChange};

const FIELDS: &str = "legal_name, tax_number, tax_office, address, city, district, \
     first_name, family_name, efatura_letters, \
     earsiv_letters, export_letters, eirsaliye_letters ?? 'EIR' AS eirsaliye_letters, \
     e_despatch ?? false AS e_despatch, version";

/// The identity, or the empty one a workspace starts with.
pub async fn get(handle: &Handle) -> Result<Identity> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM invoice_identity:own"))
        .await
        .map_err(AppError::from)?;
    let found: Option<Identity> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(Identity {
        legal_name: None,
        tax_number: None,
        tax_office: None,
        address: None,
        city: None,
        district: None,
        first_name: None,
        family_name: None,
        efatura_letters: "EFT".into(),
        earsiv_letters: "EAR".into(),
        export_letters: "EXP".into(),
        eirsaliye_letters: "EIR".into(),
        e_despatch: false,
        version: 0,
    }))
}

/// Who an issued document names beside its customer, as it was that day.
#[derive(Debug, Clone)]
pub(crate) struct Kept {
    pub seller: Identity,
    pub seller_gln: Option<String>,
    pub customer_gln: Option<String>,
}

/// What this invoice kept of its parties when it was issued. None on a draft
/// and on an invoice issued before they were kept.
pub(crate) async fn kept_on(handle: &Handle, invoice: &str) -> Result<Option<Kept>> {
    #[derive(serde::Deserialize, surrealdb::types::SurrealValue)]
    struct Row {
        seller_party: Option<serde_json::Value>,
        seller_gln: Option<String>,
        customer_gln: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT seller_party, seller_gln, customer_gln
             FROM ONLY type::record('invoice', $id)",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Row> = response.take(0).map_err(AppError::from)?;
    let Some(row) = row else { return Ok(None) };
    let Some(seller) = row.seller_party else {
        return Ok(None);
    };
    Ok(Some(Kept {
        seller: serde_json::from_value(seller)
            .map_err(|_| AppError::internal("invoice.bad_identity"))?,
        seller_gln: row.seller_gln,
        customer_gln: row.customer_gln,
    }))
}

/// The parties of a document that has none kept, as they are now: the
/// customer's GLN, and that of a partner who carries the seller's tax number.
pub(crate) async fn now_of(handle: &Handle, partner: &str, seller: &Identity) -> Result<Kept> {
    let tax = seller
        .tax_number
        .as_deref()
        .map(str::trim)
        .filter(|number| !number.is_empty());
    let seller_gln = match tax {
        Some(tax) => xlarge_module_partners::published::gln_for_tax_number(handle, tax).await?,
        None => None,
    };
    Ok(Kept {
        seller: seller.clone(),
        seller_gln,
        customer_gln: xlarge_module_partners::published::gln_of(handle, partner).await?,
    })
}

/// The seller an issued invoice names: the one it kept, or today's.
pub async fn of_invoice(handle: &Handle, invoice: &str) -> Result<Identity> {
    match kept_on(handle, invoice).await? {
        Some(kept) => Ok(kept.seller),
        None => get(handle).await,
    }
}

fn letters(given: Option<String>) -> Result<Option<String>> {
    match given.map(|text| text.trim().to_ascii_uppercase()) {
        None => Ok(None),
        Some(text) if text.len() == 3 && text.chars().all(|c| c.is_ascii_alphanumeric()) => {
            Ok(Some(text))
        }
        Some(_) => Err(AppError::new("invoice.not_three_letters")),
    }
}

/// Change the identity at the version read; a field nobody mentioned keeps
/// what it had.
pub async fn set(ctx: &Ctx, change: IdentityChange) -> Result<Identity> {
    let handle = ctx.handle();
    let before = get(handle).await?;
    if change
        .version
        .is_some_and(|version| version != before.version)
    {
        return Err(AppError::conflict("invoice.stale").on_field("version"));
    }
    let tax_number = match change.tax_number.clone() {
        Some(given) => Some(xlarge_module_partners::published::tax_number_checked(
            given,
        )?),
        None => None,
    };
    let efatura =
        letters(change.efatura_letters.clone()).map_err(|err| err.on_field("efaturaLetters"))?;
    let earsiv =
        letters(change.earsiv_letters.clone()).map_err(|err| err.on_field("earsivLetters"))?;
    let export =
        letters(change.export_letters.clone()).map_err(|err| err.on_field("exportLetters"))?;
    let eirsaliye = letters(change.eirsaliye_letters.clone())
        .map_err(|err| err.on_field("eirsaliyeLetters"))?;
    handle
        .guarded(
            "UPSERT invoice_identity:own SET
                 legal_name = IF $set_name THEN $name ?? NONE ELSE legal_name END,
                 tax_number = IF $set_tax THEN $tax ?? NONE ELSE tax_number END,
                 tax_office = IF $set_office THEN $office ?? NONE ELSE tax_office END,
                 address = IF $set_address THEN $address ?? NONE ELSE address END,
                 city = IF $set_city THEN $city ?? NONE ELSE city END,
                 district = IF $set_district THEN $district ?? NONE ELSE district END,
                 first_name = IF $set_first THEN $first ?? NONE ELSE first_name END,
                 family_name = IF $set_family THEN $family ?? NONE ELSE family_name END,
                 efatura_letters = $efatura ?? efatura_letters ?? 'EFT',
                 earsiv_letters = $earsiv ?? earsiv_letters ?? 'EAR',
                 export_letters = $export ?? export_letters ?? 'EXP',
                 eirsaliye_letters = $eirsaliye ?? eirsaliye_letters ?? 'EIR',
                 e_despatch = $e_despatch ?? e_despatch ?? false,
                 version = (version ?? 0) + 1;",
        )
        .bind("set_name", change.legal_name.is_some())
        .bind("name", tidy(change.legal_name.flatten()))
        .bind("set_tax", tax_number.is_some())
        .bind("tax", tax_number.flatten())
        .bind("set_office", change.tax_office.is_some())
        .bind("office", tidy(change.tax_office.flatten()))
        .bind("set_address", change.address.is_some())
        .bind("address", tidy(change.address.flatten()))
        .bind("set_city", change.city.is_some())
        .bind("city", tidy(change.city.flatten()))
        .bind("set_district", change.district.is_some())
        .bind("district", tidy(change.district.flatten()))
        .bind("set_first", change.first_name.is_some())
        .bind("first", tidy(change.first_name.flatten()))
        .bind("set_family", change.family_name.is_some())
        .bind("family", tidy(change.family_name.flatten()))
        .bind("efatura", efatura)
        .bind("earsiv", earsiv)
        .bind("export", export)
        .bind("eirsaliye", eirsaliye)
        .bind("e_despatch", change.e_despatch)
        .run()
        .await?;
    get(handle).await
}

/// What invoice keeps on one partner: its own row under the partner's id, or
/// what a partner without one is — an e-Archive customer at home, version
/// nought.
pub async fn partner_fiscal(handle: &Handle, partner: &str) -> Result<PartnerFiscal> {
    let id = partner.trim().to_string();
    if xlarge_module_partners::published::kind_of(handle, &id)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("invoice.no_such_partner").on_field("id"));
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, e_invoice, e_despatch ?? false AS e_despatch,
                    e_profile ?? 'temel' AS e_profile, tax_office, country,
                    IF fiscal_position = NONE THEN NONE ELSE record::id(fiscal_position) END
                        AS fiscal_position,
                    version
             FROM type::record('invoice_partner', $id)",
        )
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Option<PartnerFiscal> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(PartnerFiscal {
        id,
        e_invoice: false,
        e_despatch: false,
        e_profile: "temel".into(),
        tax_office: None,
        country: "TR".into(),
        fiscal_position: None,
        version: 0,
    }))
}

/// Change what invoice keeps on a partner, at the version read.
pub async fn set_partner_fiscal(ctx: &Ctx, change: PartnerFiscalChange) -> Result<PartnerFiscal> {
    let handle = ctx.handle();
    let before = partner_fiscal(handle, &change.id).await?;
    if before.version != change.version {
        return Err(AppError::conflict("invoice.stale").on_field("version"));
    }
    let country = match change
        .country
        .as_deref()
        .map(|text| text.trim().to_ascii_uppercase())
    {
        None => None,
        Some(code) if code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase()) => Some(code),
        Some(_) => return Err(AppError::new("invoice.not_a_country").on_field("country")),
    };
    let e_profile = match tidy(change.e_profile.clone()) {
        None => None,
        Some(profile) if matches!(profile.as_str(), "temel" | "ticari" | "kamu") => Some(profile),
        Some(_) => {
            return Err(AppError::new("invoice.not_an_e_profile").on_field("eProfile"));
        }
    };
    let position = match &change.fiscal_position {
        None => None,
        Some(value) => Some(
            match value.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
                None => None,
                Some(id) => Some(crate::fiscal::known(handle, id).await?),
            },
        ),
    };
    handle
        .guarded(
            "UPSERT type::record('invoice_partner', $id) SET
                 partner = type::record('partner', $id),
                 e_invoice = $e_invoice ?? e_invoice ?? false,
                 e_despatch = $e_despatch ?? e_despatch ?? false,
                 e_profile = $e_profile ?? e_profile ?? 'temel',
                 tax_office = IF $set_office THEN $office ?? NONE ELSE tax_office END,
                 country = $country ?? country ?? 'TR',
                 fiscal_position = IF $set_position THEN
                     IF ($position ?? NONE) = NONE THEN NONE
                     ELSE type::record('fiscal_position', $position) END
                     ELSE fiscal_position END,
                 version = (version ?? 0) + 1;",
        )
        .bind("id", before.id.clone())
        .bind("e_invoice", change.e_invoice)
        .bind("e_despatch", change.e_despatch)
        .bind("e_profile", e_profile)
        .bind("set_office", change.tax_office.is_some())
        .bind("office", tidy(change.tax_office.flatten()))
        .bind("country", country)
        .bind("set_position", position.is_some())
        .bind("position", position.flatten())
        .run()
        .await?;
    partner_fiscal(handle, &before.id).await
}
