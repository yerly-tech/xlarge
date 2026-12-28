//! What a caller may do with a partner.
//!
//! Five actions, and every one of them is also an HTTP endpoint, a tool an
//! agent may call, and a button on a screen. They are written once here; the
//! registry publishes them. Nothing in this file knows which of those three a
//! given call came from, which is what keeps an agent exactly as powerful as
//! the person it acts for, and no more.

mod definitions;
mod errors;
mod records;
mod series;
mod tax;

pub use definitions::{SUBJECTS, definitions};
pub use records::{
    archive, create, create_under, get, list, named, restore, set_auto_post, suppliers,
};
pub use tax::{tax_number_checked, tax_number_for};

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::phone::kept;
use xlarge_platform::schema;
use xlarge_platform::wire::tidy;

use errors::{translate, why_no_row};
use tax::tax_after;

use crate::depth;
use crate::model::{Partner, PartnerEdit};

/// The two indexed fields the palette and the list search. A word, or the
/// start of one, is enough (spec 165): the index keeps every prefix, so a
/// fragment from the middle of a name no longer finds it.
pub const SEARCH_FILTER: &str = "(name @@ $query OR code @@ $query)";

/// The same, and a partner whose own field (spec 134) holds the word. That
/// last branch cannot use an index, so it is added only when the workspace's
/// own fields actually found a record; a workspace with none — every
/// workspace until one is defined — asks the indexed shape alone.
pub const SEARCH_FILTER_WITH_OWN_FIELDS: &str = "(name @@ $query OR code @@ $query \
     OR record::id(id) IN (IF type::is_array($own_found) { $own_found } ELSE { [$own_found] }))";

/// The fields a read returns. `record::id` turns the record link into the plain
/// identifier the wire carries.
pub(crate) const FIELDS: &str = "record::id(id) AS id, code, name, kind, tax_number, email, \
     phone, address, city, street, street_number, unit, zip, country, province, district, \
     first_name, family_name, gln, \
     leitweg_id, endpoint_scheme, endpoint_id, latitude, longitude, \
     IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent, relation, \
     IF preferred = NONE THEN false ELSE preferred END AS preferred, \
     auto_post ?? false AS auto_post, \
     { LET $partner = id; (SELECT VALUE record::id(tag) FROM partner_tag_link WHERE partner = $partner) } AS tags, \
     archived, version";

/// Change a partner. The caller sends the version it read; if someone else
/// wrote in between, this fails rather than overwriting their work.
pub async fn update(handle: &Handle, id: &str, edit: PartnerEdit) -> Result<Partner> {
    // `&'static str`, not `String`, and the type is the point. These are
    // joined into the query body, so if one of them could be built from a
    // request this would be the place a caller's words reached the database —
    // and a batch carrying a caller's words can carry `USE DB` into another
    // workspace. A `String` is not a `&'static str`, so that line does not
    // compile. Every value here travels as a bound parameter below.
    // A country and a tax number are one fact. Changing either one checks the
    // number that will be left on the record, including a number already there
    // when only the country moves.
    let tax_number = tax_after(handle, id, &edit).await?;
    let mut assignments: Vec<&'static str> = vec!["version += 1", "updated_at = time::now()"];
    if edit.name.is_some() {
        assignments.push("name = $name");
    }
    if edit.kind.is_some() {
        assignments.push("kind = $kind");
    }
    if tax_number.is_some() {
        assignments.push("tax_number = $tax_number");
    }
    if edit.email.is_some() {
        assignments.push("email = $email");
    }
    if edit.phone.is_some() {
        assignments.push("phone = $phone");
    }
    if edit.address.is_some() {
        assignments.push("address = $address");
    }
    if edit.city.is_some() {
        assignments.push("city = $city");
    }
    if edit.street.is_some() {
        assignments.push("street = $street");
    }
    if edit.street_number.is_some() {
        assignments.push("street_number = $street_number");
    }
    if edit.unit.is_some() {
        assignments.push("unit = $unit");
    }
    if edit.zip.is_some() {
        assignments.push("zip = $zip");
    }
    if edit.country.is_some() {
        assignments.push("country = $country");
    }
    if edit.province.is_some() {
        assignments.push("province = $province");
    }
    if edit.district.is_some() {
        assignments.push("district = $district");
    }
    if edit.first_name.is_some() {
        assignments.push("first_name = $first_name");
    }
    if edit.family_name.is_some() {
        assignments.push("family_name = $family_name");
    }
    if edit.gln.is_some() {
        assignments.push("gln = $gln");
    }
    if edit.leitweg_id.is_some() {
        assignments.push("leitweg_id = $leitweg_id");
    }
    if edit.endpoint_scheme.is_some() || edit.endpoint_id.is_some() {
        assignments.push("endpoint_scheme = $endpoint_scheme");
        assignments.push("endpoint_id = $endpoint_id");
    }
    if edit.latitude.is_some() {
        assignments.push("latitude = $latitude");
    }
    if edit.longitude.is_some() {
        assignments.push("longitude = $longitude");
    }

    let mut query = handle
        .conn()
        .query(format!(
            "UPDATE type::record('partner', $id) SET {} WHERE version = $version RETURN {FIELDS}",
            assignments.join(", ")
        ))
        .bind(("id", id.to_string()))
        .bind(("version", edit.version));
    if let Some(name) = edit.name.clone() {
        query = query.bind(("name", name.trim().to_string()));
    }
    if let Some(kind) = edit.kind {
        query = query.bind(("kind", kind.as_str().to_string()));
    }
    // The inner `Option` is what reaches the database: `Some(None)` binds NONE
    // and clears the column, which is what the caller asked for by sending
    // null. A blank string is nobody writing anything rather than an address
    // that is empty, so it clears too — a column with two ways to be empty has
    // two answers to "is this set?".
    if let Some(tax_number) = tax_number {
        query = query.bind(("tax_number", tax_number));
    }
    if let Some(email) = edit.email.clone() {
        query = query.bind(("email", tidy(email)));
    }
    if let Some(phone) = edit.phone.clone() {
        query = query.bind(("phone", kept(phone)?));
    }
    if let Some(address) = edit.address.clone() {
        query = query.bind(("address", tidy(address)));
    }
    if let Some(city) = edit.city.clone() {
        query = query.bind(("city", tidy(city)));
    }
    if let Some(street) = edit.street.clone() {
        query = query.bind((
            "street",
            depth::text_box(street, 200, "partners.bad_street", "street")?,
        ));
    }
    if let Some(street_number) = edit.street_number.clone() {
        query = query.bind((
            "street_number",
            depth::text_box(
                street_number,
                40,
                "partners.bad_street_number",
                "streetNumber",
            )?,
        ));
    }
    if let Some(unit) = edit.unit.clone() {
        query = query.bind((
            "unit",
            depth::text_box(unit, 20, "partners.bad_unit", "unit")?,
        ));
    }
    if let Some(zip) = edit.zip.clone() {
        query = query.bind(("zip", depth::text_box(zip, 16, "partners.bad_zip", "zip")?));
    }
    if let Some(country) = edit.country.clone() {
        query = query.bind(("country", depth::country_of(country)?));
    }
    if let Some(province) = edit.province.clone() {
        query = query.bind((
            "province",
            depth::text_box(province, 80, "partners.bad_province", "province")?,
        ));
    }
    if let Some(district) = edit.district.clone() {
        query = query.bind((
            "district",
            depth::text_box(district, 80, "partners.bad_district", "district")?,
        ));
    }
    if let Some(first) = edit.first_name.clone() {
        query = query.bind((
            "first_name",
            depth::text_box(first, 80, "partners.bad_person_name", "firstName")?,
        ));
    }
    if let Some(family) = edit.family_name.clone() {
        query = query.bind((
            "family_name",
            depth::text_box(family, 80, "partners.bad_person_name", "familyName")?,
        ));
    }
    if let Some(gln) = edit.gln.clone() {
        query = query.bind(("gln", depth::gln_of(gln)?));
    }
    if let Some(leitweg_id) = edit.leitweg_id.clone() {
        query = query.bind(("leitweg_id", crate::endpoint::leitweg_of(leitweg_id)?));
    }
    if edit.endpoint_scheme.is_some() || edit.endpoint_id.is_some() {
        let current = get(handle, id).await?;
        let scheme = match edit.endpoint_scheme.clone() {
            Some(value) => value,
            None => current.endpoint_scheme,
        };
        let endpoint_id = match edit.endpoint_id.clone() {
            Some(value) => value,
            None => current.endpoint_id,
        };
        let (scheme, endpoint_id) = crate::endpoint::pair(scheme, endpoint_id)?;
        query = query
            .bind(("endpoint_scheme", scheme))
            .bind(("endpoint_id", endpoint_id));
    }
    if let Some(latitude) = edit.latitude {
        query = query.bind(("latitude", latitude));
    }
    if let Some(longitude) = edit.longitude {
        query = query.bind(("longitude", longitude));
    }

    let mut response = query.await.map_err(translate)?;
    let row: Option<Partner> = response.take(0).map_err(translate)?;
    match row {
        Some(partner) => Ok(partner),
        // Nothing changed. Either it is gone or someone else got there first,
        // and the caller deserves to know which.
        None => Err(why_no_row(handle, id).await),
    }
}

/// Schema is applied by the caller; this exists so a test can say what it needs
/// in one line.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = crate::manifest()?;
    schema::apply(
        handle,
        &manifest.key,
        manifest.schema_version,
        crate::SCHEMA,
    )
    .await
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "partners.add_bank",
            "partners.add_place",
            "partners.add_tag",
            "partners.create",
            "partners.fill_from_company",
            "partners.geocode",
        ],
    };
