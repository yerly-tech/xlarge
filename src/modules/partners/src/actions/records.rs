//! Creating, reading, listing and archiving partners.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::names;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::phone::kept;
use xlarge_platform::wire::tidy;

use super::errors::{translate, why_no_row};
use super::series::next_code;
use super::tax::tax_number_for;
use super::{FIELDS, SEARCH_FILTER, SEARCH_FILTER_WITH_OWN_FIELDS};
use crate::depth;
use crate::model::{NewPartner, Partner};

/// Create a partner. The code comes from the tenant's sequence unless the
/// caller supplied one, so two requests arriving together cannot collide.
pub async fn create(handle: &Handle, input: NewPartner) -> Result<Partner> {
    create_under(handle, ids::new_id(), input).await
}

/// A caller resuming a claimed write can reserve the id before creating the
/// partner. The same validation, numbering and unique indexes apply.
pub async fn create_under(handle: &Handle, id: String, input: NewPartner) -> Result<Partner> {
    let name = input.name.trim().to_string();
    let country = depth::country_of(input.country.clone())?;
    let tax_number = tax_number_for(country.as_deref(), input.tax_number.clone())?;
    let street = depth::text_box(input.street.clone(), 200, "partners.bad_street", "street")?;
    let street_number = depth::text_box(
        input.street_number.clone(),
        40,
        "partners.bad_street_number",
        "streetNumber",
    )?;
    let unit = depth::text_box(input.unit.clone(), 20, "partners.bad_unit", "unit")?;
    let zip = depth::text_box(input.zip.clone(), 16, "partners.bad_zip", "zip")?;
    let province = depth::text_box(
        input.province.clone(),
        80,
        "partners.bad_province",
        "province",
    )?;
    let district = depth::text_box(
        input.district.clone(),
        80,
        "partners.bad_district",
        "district",
    )?;
    let first_name = depth::text_box(
        input.first_name.clone(),
        80,
        "partners.bad_person_name",
        "firstName",
    )?;
    let family_name = depth::text_box(
        input.family_name.clone(),
        80,
        "partners.bad_person_name",
        "familyName",
    )?;
    let gln = depth::gln_of(input.gln.clone())?;
    let leitweg_id = crate::endpoint::leitweg_of(input.leitweg_id.clone())?;
    let (endpoint_scheme, endpoint_id) =
        crate::endpoint::pair(input.endpoint_scheme.clone(), input.endpoint_id.clone())?;
    let parent = tidy(input.parent.clone());
    let relation = depth::place_for_create(input.relation.clone(), parent.as_deref())?;

    let code = match input.code {
        Some(code) if !code.trim().is_empty() => code.trim().to_string(),
        _ => next_code(handle).await?,
    };

    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('partner', $id) SET
                 code = $code, name = $name, kind = $kind,
                 tax_number = $tax_number, email = $email,
                 phone = $phone, address = $address, city = $city,
                 street = $street, street_number = $street_number, unit = $unit,
                 zip = $zip, country = $country, province = $province,
                 district = $district, first_name = $first_name,
                 family_name = $family_name, gln = $gln,
                 leitweg_id = $leitweg_id, endpoint_scheme = $endpoint_scheme,
                 endpoint_id = $endpoint_id,
                 latitude = $latitude, longitude = $longitude,
                 parent = IF ($parent ?? NONE) = NONE THEN NONE
                          ELSE type::record('partner', $parent) END,
                 relation = $relation
             RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("code", code))
        .bind(("name", name))
        .bind(("kind", input.kind.as_str().to_string()))
        // Tidied on the way in, exactly as `update` does a hundred lines below.
        // It did not used to be: a cleared box arrived as `""` and was stored,
        // a pasted `" 1234567890 "` kept its padding and a later lookup missed
        // it, and the column then had two ways to be empty — so "does this
        // partner have an e-mail" answered yes for a partner with none. The one
        // create path in the product that skipped this, with the module's own
        // comment stating the rule it was breaking.
        .bind(("tax_number", tax_number))
        .bind(("email", tidy(input.email)))
        .bind(("phone", kept(input.phone)?))
        .bind(("address", tidy(input.address)))
        .bind(("city", tidy(input.city)))
        .bind(("street", street))
        .bind(("street_number", street_number))
        .bind(("unit", unit))
        .bind(("zip", zip))
        .bind(("country", country))
        .bind(("province", province))
        .bind(("district", district))
        .bind(("first_name", first_name))
        .bind(("family_name", family_name))
        .bind(("gln", gln))
        .bind(("leitweg_id", leitweg_id))
        .bind(("endpoint_scheme", endpoint_scheme))
        .bind(("endpoint_id", endpoint_id))
        .bind(("latitude", input.latitude))
        .bind(("longitude", input.longitude))
        .bind(("parent", parent))
        .bind(("relation", relation))
        .await
        // A unique index refuses at execution, not at read time, so the
        // translation belongs on both edges.
        .map_err(translate)?;

    let row: Option<Partner> = response.take(0).map_err(translate)?;
    row.ok_or_else(|| AppError::internal("partners.not_created"))
}

/// One partner, by id.
pub async fn get(handle: &Handle, id: &str) -> Result<Partner> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('partner', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Partner> = response.take(0).map_err(translate)?;
    row.ok_or_else(|| AppError::not_found("partners.not_found"))
}

/// A page of partners, newest first. Archived ones are out of the way unless
/// asked for; the cursor is the last id seen, never an offset.
///
/// Newest first is a promise, not a preference: a person who has just added a
/// partner has to see it. With the oldest first, the two hundred and first
/// partner a tenant creates lands on page two and the person who typed it is
/// told nothing. Ordering by a sortable id means the newest is also the last
/// created, with no second column to keep in step.
pub async fn list(handle: &Handle, page: Page, include_archived: bool) -> Result<Listing<Partner>> {
    list_of(handle, page, include_archived, None, false, None).await
}

/// The rows of [`list`] that may be called `name`, from the index on
/// `name_key`. Never fewer than are: a name Unicode can spell in two ways is
/// answered whatever was asked, so the caller compares each.
pub async fn named(
    handle: &Handle,
    page: Page,
    include_archived: bool,
    name: &str,
) -> Result<Listing<Partner>> {
    list_of(handle, page, include_archived, None, false, Some(name)).await
}

/// The suppliers only, in use: what a purchase order's picker offers (spec
/// 019).
pub async fn suppliers(handle: &Handle, page: Page) -> Result<Listing<Partner>> {
    list_of(
        handle,
        page,
        false,
        Some(crate::published::Party::Supplier),
        false,
        None,
    )
    .await
}

pub(super) async fn list_of(
    handle: &Handle,
    page: Page,
    include_archived: bool,
    kind: Option<crate::published::Party>,
    email_required: bool,
    name: Option<&str>,
) -> Result<Listing<Partner>> {
    // Through the platform's pager rather than a query of this module's own.
    // Every module had its own, each one a different shape for the
    // tenant-boundary scan to understand and each one paging by id whatever it
    // sorted by. The conditions are literals here; the values in them travel
    // through `binds`.
    let mut filter: Vec<&str> = Vec::new();
    if !include_archived {
        filter.push("archived = false");
    }
    // A contact or an address is not a partner of its own on the list.
    filter.push("relation = 'company'");
    if kind.is_some() {
        filter.push("kind IN $kinds");
    }
    if email_required {
        filter.push(crate::published::HAS_EMAIL);
    }
    // By a word, or the start of one, through the full-text indexes on name
    // and code (spec 165). The analyzer folds case and the Turkish I, which
    // is what `fn::fold_key` did before it: the capital dotted I lower-cases
    // to an `i` and a combining dot above it, so somebody who typed `istanbul`
    // did not find a customer whose name began with that letter.
    // And by a field of the workspace's own that says it is searched (spec
    // 134): the platform answers which partners hold the word. That branch
    // is kept out of the query when it found nothing, because an `IN` beside
    // a full-text index makes the planner read the whole table.
    let mut binds = page.query_binds();
    if let Some(kind) = kind {
        binds.push(("kinds", serde_json::json!(kind.kinds())));
    }
    if let Some(name) = name {
        filter.push(names::NAMED);
        binds.extend(names::named_binds(name));
    }
    if page.searched().is_some() {
        let found = xlarge_platform::fields::found(handle, "partner", &page).await?;
        if found.is_empty() {
            filter.push(SEARCH_FILTER);
        } else {
            filter.push(SEARCH_FILTER_WITH_OWN_FIELDS);
            binds.push(("own_found", serde_json::json!(found)));
        }
    }

    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "partner",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Partner| Cursor::by_id(row.id.clone()),
    )
    .await
}
/// Archive a partner. Nothing is deleted: documents point at partners, and a
/// document with a hole in it is worse than a partner nobody uses.
pub async fn archive(handle: &Handle, id: &str, version: i64) -> Result<Partner> {
    set_archived(handle, id, version, true).await
}

/// The way back. An archive nobody can undo is a delete with extra steps, and
/// until this existed a partner archived by mistake could be reached by no path
/// in the product at all.
pub async fn restore(handle: &Handle, id: &str, version: i64) -> Result<Partner> {
    set_archived(handle, id, version, false).await
}

/// Turn the daily posting of this partner's future drafts on or off (spec 196).
/// A partner written before the column reads as off.
pub async fn set_auto_post(
    handle: &Handle,
    id: &str,
    version: i64,
    auto_post: bool,
) -> Result<Partner> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('partner', $id)
             SET auto_post = $auto_post, version += 1, updated_at = time::now()
             WHERE version = $version RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("auto_post", auto_post))
        .await
        .map_err(translate)?;
    let row: Option<Partner> = response.take(0).map_err(translate)?;
    match row {
        Some(partner) => Ok(partner),
        None => Err(why_no_row(handle, id).await),
    }
}

async fn set_archived(handle: &Handle, id: &str, version: i64, archived: bool) -> Result<Partner> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('partner', $id)
             SET archived = $archived, version += 1, updated_at = time::now()
             WHERE version = $version RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("archived", archived))
        .await
        .map_err(translate)?;
    let row: Option<Partner> = response.take(0).map_err(translate)?;
    match row {
        Some(partner) => Ok(partner),
        None => Err(why_no_row(handle, id).await),
    }
}
