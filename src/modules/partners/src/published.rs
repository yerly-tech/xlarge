//! What another module may ask of this one, without reading its table.
//!
//! Contract rule 10: a module reaches another module's tables only through what
//! that module publishes. This is the Rust half — a lookup that turns the code a
//! person types, or a spreadsheet carries, into the partner another module links
//! to — and `[publishes] fields` in `module.toml` is the other half.
//!
//! Absent is `None`, never a refusal: the caller knows which of its own fields
//! the code came from, and names its own refusal.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// What says whether a partner's drafts may be posted by themselves.
pub use crate::autopost::Card;

/// A partner, as much of it as another module needs to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct PartnerRef {
    pub id: String,
    pub code: String,
    pub name: String,
}

/// The partner a code names, whatever case it was typed in: `c-000001` is
/// `C-000001`, folded the way every other code in the product is.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<PartnerRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name FROM partner
             WHERE fn::fold_key(code) = fn::fold_key($code) ORDER BY id LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<PartnerRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Accepted kinds for both the document checks and the paged partner lists.
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Party {
    Customer,
    Supplier,
}

impl Party {
    pub fn kinds(self) -> [&'static str; 2] {
        use crate::model::Kind;
        let kind = match self {
            Self::Customer => Kind::Customer,
            Self::Supplier => Kind::Supplier,
        };
        [kind.as_str(), Kind::Both.as_str()]
    }
}

/// Whether the daily job may post this partner's future drafts (spec 196).
/// A partner written before the column, or one nobody opted in, is false.
pub async fn auto_post(handle: &Handle, id: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE auto_post ?? false FROM type::record('partner', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(false))
}

pub async fn kind_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE kind FROM type::record('partner', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

pub(crate) const HAS_EMAIL: &str = "string::trim(email ?? '') != ''";

/// A partner's e-mail address on file, for a module that writes to them: the
/// customer portal sends a decision's code there and to no other address
/// (spec 018).
pub async fn email_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE email FROM type::record('partner', $id) WHERE {HAS_EMAIL}"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found
        .into_iter()
        .flatten()
        .map(|email| email.trim().to_string())
        .find(|email| !email.is_empty()))
}

/// A tax number checked by its check digits (spec 020), for a module that
/// keeps one of its own: the workspace's, on an invoice's seller.
pub use crate::actions::tax_number_checked;
pub use crate::model::{NewPlace, Partner, PartnerEdit};

/// A partner as an invoice names it (spec 020): its name, tax number and
/// address, read by the module that keeps them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Fiscal {
    pub id: String,
    pub name: String,
    pub tax_number: Option<String>,
    pub address: Option<String>,
    pub city: Option<String>,
    /// The district of that city, and a person's names apart: what the tax
    /// authority's file asks for beside the rest.
    pub district: Option<String>,
    pub first_name: Option<String>,
    pub family_name: Option<String>,
    pub zip: Option<String>,
    pub email: Option<String>,
}

pub async fn fiscal_of(handle: &Handle, id: &str) -> Result<Option<Fiscal>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, tax_number, address, city, district,
                    first_name, family_name, zip, email
             FROM type::record('partner', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Fiscal> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// A partner's tax number, and the country it is of where the partner says one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, SurrealValue)]
pub struct TaxNumber {
    pub tax_number: String,
    pub country: Option<String>,
}

/// The tax number filled in on this partner's screen; of a partner joined to
/// another, on the screen of the one that was kept. None when there is none, no
/// such partner, or no partner table in this database yet.
pub async fn tax_number_of(handle: &Handle, id: &str) -> Result<Option<TaxNumber>> {
    if !tables_ready(handle).await? {
        return Ok(None);
    }
    let mut id = id.trim().to_string();
    // Joined to one that was joined in turn: each step is an older partner.
    let mut seen = std::collections::BTreeSet::new();
    while seen.insert(id.clone()) {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE record::id(merged_into) FROM type::record('partner', $id)
                 WHERE merged_into != NONE",
            )
            .bind(("id", id.clone()))
            .await
            .map_err(AppError::from)?;
        let kept: Option<String> = response.take(0).map_err(AppError::from)?;
        match kept {
            Some(kept) => id = kept,
            None => break,
        }
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT tax_number, country FROM type::record('partner', $id)
             WHERE tax_number != NONE",
        )
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn one_gln(found: Vec<Option<String>>) -> Option<String> {
    found
        .into_iter()
        .flatten()
        .map(|gln| gln.trim().to_string())
        .find(|gln| !gln.is_empty())
}

/// The GS1 GLN stored on a partner, or none. An invoice keeps a copy when it is
/// issued, for its UBL-TR file (spec 178).
pub async fn gln_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE gln FROM type::record('partner', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(one_gln(found))
}

/// One electronic address. A stored scheme wins. A GLN alone is scheme 0088.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElectronicAddress {
    pub scheme: String,
    pub id: String,
}

/// The company's account an invoice may name. The BIC is there when it was set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayeeAccount {
    pub iban: String,
    pub bic: Option<String>,
}

/// The address stored on a partner, or the GLN as scheme 0088.
pub async fn electronic_address(handle: &Handle, id: &str) -> Result<Option<ElectronicAddress>> {
    let mut response = handle
        .conn()
        .query("SELECT endpoint_scheme, endpoint_id, gln FROM type::record('partner', $id)")
        .bind(("id", id.trim().trim_start_matches("partner:").to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<AddressRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().and_then(address_of))
}

/// The address of the partner who carries this tax number, or none.
pub async fn electronic_address_for_tax(
    handle: &Handle,
    tax: &str,
) -> Result<Option<ElectronicAddress>> {
    let tax = tax.trim();
    if tax.is_empty() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT endpoint_scheme, endpoint_id, gln FROM partner
             WHERE tax_number = $tax AND archived = false LIMIT 1",
        )
        .bind(("tax", tax.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<AddressRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().and_then(address_of))
}

/// The Leitweg-ID, or the electronic address when that address is scheme 0204.
pub async fn leitweg_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE leitweg_id FROM type::record('partner', $id)")
        .bind(("id", id.trim().trim_start_matches("partner:").to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    if let Some(id) = one_gln(found) {
        return Ok(Some(id));
    }
    Ok(electronic_address(handle, id)
        .await?
        .filter(|address| address.scheme == "0204")
        .map(|address| address.id))
}

/// The first live account of the partner who carries this tax number.
///
/// Not the seller's account: any `partners.write` holder adds a partner
/// account. Invoice asks this once, to copy what an invoice issued before
/// the seller account was frozen printed then.
pub async fn payee_for_tax(handle: &Handle, tax: &str) -> Result<Option<PayeeAccount>> {
    let tax = tax.trim();
    if tax.is_empty() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT iban, bic FROM partner_bank
             WHERE partner = (SELECT VALUE id FROM partner WHERE tax_number = $tax AND archived = false LIMIT 1)[0]
               AND archived = false
               AND iban != NONE
             ORDER BY iban
             LIMIT 1",
        )
        .bind(("tax", tax.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<PayeeRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().and_then(|row| {
        let iban = row
            .iban
            .map(|iban| iban.trim().to_string())
            .filter(|iban| !iban.is_empty())?;
        let bic = row
            .bic
            .map(|bic| bic.trim().to_string())
            .filter(|bic| !bic.is_empty());
        Some(PayeeAccount { iban, bic })
    }))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct AddressRow {
    endpoint_scheme: Option<String>,
    endpoint_id: Option<String>,
    gln: Option<String>,
}

fn address_of(row: AddressRow) -> Option<ElectronicAddress> {
    let scheme = row.endpoint_scheme.unwrap_or_default();
    let id = row.endpoint_id.unwrap_or_default();
    if !scheme.is_empty() && !id.is_empty() {
        return Some(ElectronicAddress { scheme, id });
    }
    let gln = row.gln.unwrap_or_default().trim().to_string();
    if gln.is_empty() {
        None
    } else {
        Some(ElectronicAddress {
            scheme: "0088".into(),
            id: gln,
        })
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PayeeRow {
    iban: Option<String>,
    bic: Option<String>,
}

/// A GLN of a partner who carries this tax number, or none. The seller's
/// number on the workspace identity is how an invoice file finds one.
pub async fn gln_for_tax_number(handle: &Handle, tax: &str) -> Result<Option<String>> {
    let tax = tax.trim();
    if tax.is_empty() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE gln FROM partner WHERE tax_number = $tax AND gln != NONE LIMIT 1")
        .bind(("tax", tax.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(one_gln(found))
}

/// A partner brought from a load that has already checked the row (spec 164).
/// The partner code still comes from this product's sequence. Answers its id.
pub struct Brought {
    pub name: String,
    pub kind: String,
    pub tax_number: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub address: Option<String>,
    pub city: Option<String>,
}

pub async fn bring(handle: &Handle, brought: Brought) -> Result<String> {
    let kind = match brought.kind.as_str() {
        "customer" => crate::model::Kind::Customer,
        "supplier" => crate::model::Kind::Supplier,
        "both" => crate::model::Kind::Both,
        _ => return Err(AppError::new("action.bad_input").on_field("kind")),
    };
    let made = crate::actions::create(
        handle,
        crate::model::NewPartner {
            code: None,
            name: brought.name,
            kind,
            tax_number: brought.tax_number,
            email: brought.email,
            phone: brought.phone,
            address: brought.address,
            city: brought.city,
            ..crate::model::NewPartner::default()
        },
    )
    .await?;
    Ok(made.id)
}

/// Whether the partner schema is new enough for this module's published writers.
///
/// A product can carry invoice and migrate it before this module. Writing the
/// company's partner then would invent a table this schema has not defined, so
/// the caller waits. `relation` arrived in schema 5; an older table is not ready.
pub async fn tables_ready(handle: &Handle) -> Result<bool> {
    Ok(
        xlarge_platform::schema::definitions_version(handle, "partners")
            .await?
            .is_some_and(|version| version >= 5),
    )
}

/// The partner that is a company (spec 189). `code` is the caller's, so the
/// customer series stays where it was. The kind is both: invoiced as a
/// customer, and the supplier on the other company's bill.
pub async fn for_company(handle: &Handle, name: &str, code: &str) -> Result<String> {
    let made = crate::actions::create(
        handle,
        crate::model::NewPartner {
            code: Some(code.to_string()),
            name: name.to_string(),
            kind: crate::model::Kind::Both,
            tax_number: None,
            email: None,
            phone: None,
            address: None,
            city: None,
            ..crate::model::NewPartner::default()
        },
    )
    .await?;
    Ok(made.id)
}

/// A customer made from what another module knew of them (spec 091): a won
/// lead's company or contact, its address and its phone. Answers its id.
pub async fn new_customer(
    handle: &Handle,
    name: &str,
    email: Option<String>,
    phone: Option<String>,
) -> Result<String> {
    let made = crate::actions::create(
        handle,
        crate::model::NewPartner {
            code: None,
            name: name.to_string(),
            kind: crate::model::Kind::Customer,
            tax_number: None,
            email,
            phone,
            ..crate::model::NewPartner::default()
        },
    )
    .await?;
    Ok(made.id)
}

/// Whether the partner is still in use. An archived partner, or none, is not.
pub async fn in_use(handle: &Handle, id: &str) -> Result<bool> {
    let id = id.trim();
    if id.is_empty() {
        return Ok(false);
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE archived FROM type::record('partner', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let archived: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(archived == Some(false))
}

/// A partner by its id (spec 117: a subcontractor registered by the screen's
/// picker, which sends the id).
pub async fn by_id(handle: &Handle, id: &str) -> Result<Option<PartnerRef>> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, code, name FROM type::record('partner', $id)")
        .bind(("id", id.trim().trim_start_matches("partner:").to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<PartnerRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// Digits of a telephone number. Spaces, dashes, brackets and one leading
/// plus are ignored. Seven to fifteen digits, the same shape the screen uses
/// for `wa.me`. Anything else is not a number.
pub fn digits(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let body = trimmed.strip_prefix('+').unwrap_or(trimmed);
    if body.is_empty()
        || !body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '(' | ')'))
    {
        return None;
    }
    let digits: String = body.chars().filter(|c| c.is_ascii_digit()).collect();
    if (7..=15).contains(&digits.len()) {
        Some(digits)
    } else {
        None
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PhoneRow {
    id: String,
    phone: Option<String>,
}

/// The customer, or a partner who is both, whose phone is these digits.
/// Several matches are `None`: the caller must not guess which one.
/// Archived partners and suppliers are not customers.
pub async fn customer_by_digits(handle: &Handle, wanted: &str) -> Result<Option<String>> {
    if wanted.is_empty() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, phone FROM partner
             WHERE archived = false AND kind IN ['customer', 'both'] AND phone != NONE",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<PhoneRow> = response.take(0).map_err(AppError::from)?;
    let mut found = Vec::new();
    for row in rows {
        if row.phone.as_deref().and_then(digits).as_deref() == Some(wanted) {
            found.push(row.id);
        }
    }
    if found.len() == 1 {
        Ok(found.pop())
    } else {
        Ok(None)
    }
}

/// A partner a campaign may write to (spec 123): in use, with an address.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub struct Reachable {
    pub id: String,
    pub name: String,
    pub email: String,
}

/// The partners in use of a kind and a city, where given, that have an
/// address to write to.
pub async fn reachable(
    handle: &Handle,
    kind: Option<&str>,
    city: Option<&str>,
) -> Result<Vec<Reachable>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, email FROM partner
                 WHERE archived = false AND email != NONE
                   AND (($kind ?? NONE) = NONE OR kind = $kind OR kind = 'both')
                   AND (($city ?? NONE) = NONE OR fn::fold_key(city ?? '') = fn::fold_key($city))
                 ORDER BY name LIMIT 5000",
        )
        .bind(("kind", kind.map(str::to_string)))
        .bind(("city", city.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn bare_partner(id: &str) -> &str {
    id.trim().trim_start_matches("partner:")
}

/// The tag ids a partner carries, bare ids. An empty partner is nobody, and
/// the answer is empty rather than a refusal: a walk-in till has no customer.
pub async fn tags_of(handle: &Handle, id: &str) -> Result<Vec<String>> {
    let id = bare_partner(id);
    if id.is_empty() {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(tag) FROM partner_tag_link
             WHERE partner = type::record('partner', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A tag that is still in use, by id. An archived tag is refused: a price
/// rule must not name a group nobody can be put in any more.
pub async fn live_tag(handle: &Handle, id: &str) -> Result<String> {
    let found = crate::depth::tag(handle, id).await?;
    if found.archived {
        return Err(AppError::new("partners.tag_archived").with("id", found.id));
    }
    Ok(found.id)
}

/// Every tag's name, by its bare id, including one that was archived. A list
/// of rules shows the name it was given; the rule's own module does not read
/// this table.
pub async fn tag_names(handle: &Handle) -> Result<BTreeMap<String, String>> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        name: String,
    }
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, name FROM partner_tag")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(|row| (row.id, row.name)).collect())
}

fn bare(id: &str) -> String {
    id.trim().trim_start_matches("partner:").to_string()
}

/// The company a contact or an address belongs to. None when the partner is
/// a company, or when there is no such partner: a caller that must not learn
/// which of the two it was can treat both as "not yours".
pub async fn parent_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    match crate::actions::get(handle, &bare(id)).await {
        Ok(partner) => Ok(partner.parent),
        Err(err) if err.code == "partners.not_found" => Ok(None),
        Err(err) => Err(err),
    }
}

/// The company, if any, whose e-mail is this one. Archived partners are not
/// a match. The portal makes no second customer for the same address
/// (spec 178, B14).
pub async fn id_for_email(handle: &Handle, email: &str) -> Result<Option<String>> {
    let email = email.trim().to_string();
    if email.is_empty() {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM partner
             WHERE archived = false AND email != NONE
               AND string::lowercase(email) = string::lowercase($email)
             ORDER BY id LIMIT 1",
        )
        .bind(("email", email))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Every partner in use whose e-mail is this one, case folded. A caller that
/// must choose among them says by what: an inbound letter's ticket takes one
/// its own company serves.
pub async fn ids_for_email(handle: &Handle, email: &str) -> Result<Vec<String>> {
    let email = email.trim().to_string();
    if email.is_empty() {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM partner
             WHERE archived = false AND email != NONE
               AND string::lowercase(email) = string::lowercase($email)",
        )
        .bind(("email", email))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The contacts and addresses under one company, in use.
pub async fn places_of(handle: &Handle, company: &str) -> Result<Vec<crate::model::Partner>> {
    crate::depth::places(handle, &bare(company)).await
}

/// A new contact or address under this company. The company is the caller's,
/// not a field the caller may point at somebody else.
pub async fn add_place(
    handle: &Handle,
    company: &str,
    place: crate::model::NewPlace,
) -> Result<crate::model::Partner> {
    let mut place = place;
    place.parent = bare(company);
    crate::depth::add_place(handle, place).await
}

/// Change one address. A row whose company is not `company` is not found.
/// A field left out stays as it was; an empty box clears it.
pub async fn edit_place(
    handle: &Handle,
    company: &str,
    id: &str,
    edit: crate::model::PartnerEdit,
) -> Result<crate::model::Partner> {
    let company = bare(company);
    let current = crate::actions::get(handle, &bare(id)).await?;
    if current.parent.as_deref() != Some(company.as_str()) {
        return Err(AppError::not_found("partners.not_found").on_field("id"));
    }
    crate::actions::update(handle, &current.id, edit).await
}

/// Make one address the company's default, and clear the mark on the others,
/// in one write. An address of another company is not found.
pub async fn prefer_place(
    handle: &Handle,
    company: &str,
    place: &str,
) -> Result<crate::model::Partner> {
    crate::depth::prefer_place(handle, &bare(company), &bare(place)).await
}

/// Where a partner's post goes, as much of it as another module needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Shipping {
    pub name: String,
    pub street: Option<String>,
    pub address: Option<String>,
    pub unit: Option<String>,
    pub city: Option<String>,
    pub zip: Option<String>,
    pub country: Option<String>,
    pub phone: Option<String>,
}

/// A partner's postal address, for a letter or a print order (spec 192).
pub async fn shipping_of(handle: &Handle, id: &str) -> Result<Option<Shipping>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT name, street, address, unit, city, zip, country, phone
             FROM type::record('partner', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Whether a partner already names this company, folded by name, or has this
/// e-mail address. The wallet's owner answers this so a lead-mining module
/// never reads the partner table itself.
pub async fn partner_named(handle: &Handle, name: &str, email: Option<&str>) -> Result<bool> {
    let name = name.trim().to_ascii_lowercase();
    let email = email
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let mut response = handle
        .conn()
        .query(
            "RETURN array::len(SELECT VALUE id FROM partner
             WHERE string::lowercase(string::trim(name)) = $name
                OR ($email != '' AND email != NONE AND string::lowercase(email) = $email)
             LIMIT 1);",
        )
        .bind(("name", name))
        .bind(("email", email))
        .await
        .map_err(AppError::from)?;
    let count: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(count.unwrap_or(0) > 0)
}

/// The credit wallet is this module's, and the services that spend from it
/// reach it here (spec 192, the `iap` row).
pub use crate::credits::{
    MINING, PACKAGES, Purchase, Shown, Wallet, attach_payment, charge, charge_in, purchase, shown,
    spend, wallet,
};

/// Credit minting belongs to the payment engine, not the general module API.
pub mod payment {
    pub use crate::credits::{
        REFUND_USAGE, open_purchase, purchases_waiting, return_purchase, settle_purchase,
        settle_purchase_checked, top_up,
    };
}
