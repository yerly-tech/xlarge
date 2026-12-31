use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{Location, LocationChange, NewLocation};
use crate::{PLACE_AND, PLACE_PAGE, WAREHOUSE_AND, is_every_companys};

/// One place. `parent` is the code of the place it is inside.
const LOCATION_FIELDS: &str = "record::id(id) AS id, code, code_key, name, kind, \
     issues_to_work, archived, version, \
     IF parent = NONE THEN NONE ELSE parent.code END AS parent, \
     array::join(array::filter([parent.parent.parent.parent.code, parent.parent.parent.code, \
     parent.parent.code, parent.code, code], |$v| $v != NONE), ' / ') AS path, \
     IF usage != NONE THEN usage \
     ELSE IF kind = 'supplier' THEN 'supplier' \
     ELSE IF kind = 'customer' THEN 'customer' \
     ELSE IF kind = 'production' THEN 'production' \
     ELSE IF kind = 'transit' THEN 'transit' \
     ELSE IF kind = 'inventory' OR kind = 'scrap' THEN 'inventory' \
     ELSE 'internal' END AS usage, \
     IF warehouse = NONE THEN NONE ELSE warehouse.code END AS warehouse";
/// The places list. `parent` is that place's id, so a row nests under it.
const LOCATION_LIST_FIELDS: &str = "record::id(id) AS id, code, code_key, name, kind, \
     issues_to_work, archived, version, \
     IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent, \
     array::join(array::filter([parent.parent.parent.parent.code, parent.parent.parent.code, \
     parent.parent.code, parent.code, code], |$v| $v != NONE), ' / ') AS path, \
     IF usage != NONE THEN usage \
     ELSE IF kind = 'supplier' THEN 'supplier' \
     ELSE IF kind = 'customer' THEN 'customer' \
     ELSE IF kind = 'production' THEN 'production' \
     ELSE IF kind = 'transit' THEN 'transit' \
     ELSE IF kind = 'inventory' OR kind = 'scrap' THEN 'inventory' \
     ELSE 'internal' END AS usage, \
     IF warehouse = NONE THEN NONE ELSE warehouse.code END AS warehouse";
// ─────────────────────────────── places ──────────────────────────────

/// The internal place a partner holds for one company (spec 117: a
/// subcontractor's), made the first time it is asked for: its code. What is
/// sent there is the sender's still, so each company has its own, in its own
/// warehouse. The first company's is `SUB-` and the partner's last six, another
/// company's has its warehouse's code before that.
pub async fn held_place(
    handle: &Handle,
    partner: &str,
    name: &str,
    company: &str,
) -> Result<String> {
    let partners = [partner.to_string()];
    if let Some(code) = held_by(handle, &partners, company).await?.remove(partner) {
        return Ok(code);
    }
    // The first company's is made on no warehouse, which reads as its own.
    let warehouse = if company == xlarge_platform::identity::DEFAULT_COMPANY {
        None
    } else {
        company_warehouse(handle, company).await?
    };
    let code = format!("SUB-{}", &partner[partner.len().saturating_sub(6)..]).to_uppercase();
    let made = handle
        .guarded(
            "LET $of = type::record('company', $company);
             IF array::len(SELECT VALUE id FROM stock_location WHERE holder = $partner
                    AND (warehouse.company ?? type::record('company', 'the')) = $of) = 0 {
                 LET $on = IF ($warehouse ?? NONE) = NONE THEN NONE
                           ELSE type::record('stock_warehouse', $warehouse) END;
                 CREATE stock_location SET name = $name, kind = 'internal', holder = $partner,
                     code = IF $on = NONE THEN $code ELSE $on.code + '-' + $code END,
                     warehouse = $on;
             };",
        )
        .bind("company", company)
        .bind("partner", partner)
        .bind("warehouse", warehouse)
        .bind("code", &code)
        .bind("name", name.chars().take(100).collect::<String>())
        .run()
        .await;
    // Two that send at once make one: the other finds it here.
    if let Some(code) = held_by(handle, &partners, company).await?.remove(partner) {
        return Ok(code);
    }
    made?;
    Err(AppError::internal("stock.no_subcontractor_place"))
}

/// The code of the place each of these partners holds for one company. One
/// that holds none there is not in the answer.
pub(crate) async fn held_by(
    handle: &Handle,
    partners: &[String],
    company: &str,
) -> Result<std::collections::BTreeMap<String, String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE [holder, code] FROM stock_location WHERE holder IN $partners
                 AND (warehouse.company ?? type::record('company', 'the'))
                     = type::record('company', $company)",
        )
        .bind(("partners", partners.to_vec()))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<(String, String)> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().collect())
}

/// The usage a route reads, taken from the kind the ledger already uses.
/// `view` is chosen by a warehouse, not by this door.
fn usage_of(kind: &str) -> &'static str {
    match kind {
        "supplier" => "supplier",
        "customer" => "customer",
        "production" => "production",
        "transit" => "transit",
        "inventory" | "scrap" => "inventory",
        _ => "internal",
    }
}

/// Add a place stock can be.
///
/// A place of kind `customer` or `production` issues to work whatever the
/// caller said, and the database refuses the row that says otherwise: the
/// expiry rule is keyed off that flag, so a caller who could leave it out — it
/// is absent from the request the same way it is absent from a form that does
/// not know it exists — could make a customer place an expired batch was
/// allowed to leave for. The floor is computed here so that the ordinary call
/// works; the rule underneath it is the schema's, where a second writer cannot
/// go round it.
///
/// A new place belongs to a company (spec 189). Inside
/// another place it joins that place's warehouse, and the person must be in
/// that warehouse's company. An internal shelf with no parent joins a
/// warehouse of the company the person is working in: `ANA` for the first
/// company when it is there, else the first by code. A company with no
/// warehouse has nowhere to put one (`stock.company_has_no_warehouse`); the
/// first company is the exception, so that seeding before Ana depo exists
/// still works and the upgrade fill attaches the shelf to it. A place outside
/// the stock (a supplier, a customer, transit) made in the first company stays
/// on no warehouse, which reads as its own; made in another it joins that
/// company's warehouse as a shelf does, or its maker would not see it.
pub async fn add_location(handle: &Handle, input: NewLocation) -> Result<Location> {
    let parent = match tidy(input.parent.clone()) {
        Some(code) => Some(own_by_code(handle, &code, "parent").await?),
        None => None,
    };
    let internal = usage_of(&input.kind) == "internal";
    let warehouse = match &parent {
        Some(parent) => {
            let company = crate::transfers::shelf_company(handle, parent, "parent").await?;
            company::write_company(handle, Some(&company))?;
            match place_warehouse(handle, parent).await? {
                Some(warehouse) => Some(warehouse),
                None if internal => company_warehouse(handle, &company).await?,
                None => None,
            }
        }
        None => {
            let company = company::write_company(handle, None)?;
            if internal || company != xlarge_platform::identity::DEFAULT_COMPANY {
                company_warehouse(handle, &company).await?
            } else {
                None
            }
        }
    };
    create_location(handle, input, parent, warehouse).await
}

/// Add a place on the warehouse given, by id, unchecked: a warehouse's own
/// places, made by the code that opens it.
pub(crate) async fn add_location_in(
    handle: &Handle,
    input: NewLocation,
    warehouse: &str,
) -> Result<Location> {
    let parent = match tidy(input.parent.clone()) {
        Some(code) => Some(location_by_code(handle, &code, "parent").await?),
        None => None,
    };
    create_location(handle, input, parent, Some(warehouse.to_string())).await
}

/// The warehouse a place is on, by id. Read on the editor connection: a
/// company session would not see another company's warehouse.
pub(crate) async fn place_warehouse(handle: &Handle, place: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE IF warehouse = NONE THEN NONE ELSE record::id(warehouse) END
             FROM type::record('stock_location', $place)",
        )
        .bind(("place", place.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next().flatten())
}

/// The warehouse a company's new shelf goes on, by id: `ANA` when it is the
/// company's, else its first by code. The first company with none yet gets
/// none, which reads as its own; any other is `stock.company_has_no_warehouse`.
async fn company_warehouse(handle: &Handle, company: &str) -> Result<Option<String>> {
    // Read on the editor connection, for a company the person is in.
    let company = company::write_company(handle, Some(company))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE [code, record::id(id)] FROM stock_warehouse
             WHERE (company ?? type::record('company', 'the')) = type::record('company', $company)",
        )
        .bind(("company", company.clone()))
        .await
        .map_err(AppError::from)?;
    let mut found: Vec<(String, String)> = response
        .take::<Vec<Vec<String>>>(0)
        .map_err(AppError::from)?
        .into_iter()
        .filter_map(|pair| match pair.as_slice() {
            [code, id] => Some((code.clone(), id.clone())),
            _ => None,
        })
        .collect();
    found.sort_by_key(|(code, _)| (code != "ANA", code.clone()));
    match found.into_iter().next() {
        Some((_, id)) => Ok(Some(id)),
        None if company == xlarge_platform::identity::DEFAULT_COMPANY => Ok(None),
        None => Err(AppError::new("stock.company_has_no_warehouse").with("company", company)),
    }
}

async fn create_location(
    handle: &Handle,
    input: NewLocation,
    parent: Option<String>,
    warehouse: Option<String>,
) -> Result<Location> {
    let issues_to_work =
        input.issues_to_work || matches!(input.kind.as_str(), "customer" | "production");
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE stock_location SET
                 code = $code, name = $name, kind = $kind, usage = $usage, issues_to_work = $issues,
                 parent = IF $parent = NONE THEN NONE ELSE type::record('stock_location', $parent) END,
                 warehouse = IF $warehouse = NONE THEN NONE
                             ELSE type::record('stock_warehouse', $warehouse) END
             RETURN {LOCATION_FIELDS}"
        ))
        .bind(("parent", parent))
        .bind(("warehouse", warehouse))
        .bind(("code", input.code.trim().to_string()))
        .bind(("name", input.name.trim().to_string()))
        .bind(("kind", input.kind.clone()))
        .bind(("usage", usage_of(&input.kind).to_string()))
        .bind(("issues", issues_to_work))
        .await
        .map_err(AppError::from)?;
    // A code the workspace already has, said on the box it was typed in. It
    // was `db.duplicate` with no field, which a form shows nowhere — and every
    // workspace now starts with six places, so the likeliest code somebody
    // types, STOCK, is the one most certainly taken.
    let row: Option<Location> = response.take(0).map_err(|err| {
        let mapped = AppError::from(err);
        if mapped.code == "db.duplicate"
            && mapped.params.get("index").map(String::as_str) == Some("stock_location_code")
        {
            AppError::conflict("stock.location_code_taken")
                .on_field("code")
                .with("code", input.code.trim())
        } else {
            mapped
        }
    })?;
    row.ok_or_else(|| AppError::internal("stock.location_not_created"))
}

/// One place, by id, when it is one this request sees (`PLACE_AND`).
pub async fn location(handle: &Handle, id: &str) -> Result<Location> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LOCATION_FIELDS} FROM type::record('stock_location', $id)
             WHERE true{PLACE_AND}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Location> = response.take(0).map_err(AppError::from)?;
    let mut row = row.ok_or_else(|| AppError::not_found("stock.no_such_location"))?;
    without_its_warehouse(handle, std::slice::from_mut(&mut row)).await?;
    Ok(row)
}

/// Give each place outside the stock from before schema version 55 the company
/// that uses it: a warehouse of the one other company whose moves, transfers in
/// steps, routes or kinds of work name it, and the first company's where several
/// do, or none. Until then such a place was made on no warehouse, or was given
/// the first company's by an upgrade, whoever made it. The places every company
/// uses stay where they are.
///
/// Asked before the new schema is applied, so an upgrade that stops half way
/// asks again; a place already given is no longer the first company's.
pub(crate) async fn give_old_outside_places_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "LET $outside = (SELECT VALUE code FROM stock_location
                 WHERE kind != 'internal'
                   AND code NOT IN ['SUPPLIER', 'CUSTOMER', 'PRODUCTION', 'COUNT', 'SCRAP', 'TRANSIT']
                   AND (warehouse.company ?? type::record('company', 'the'))
                       = type::record('company', 'the'));
             IF array::len($outside) = 0 { RETURN [] } ELSE { RETURN array::distinct(array::concat(
                 (SELECT VALUE [location.code, record::id(company ?? type::record('company', 'the'))]
                      FROM stock_move WHERE location.code IN $outside),
                 (SELECT VALUE [source, record::id(company ?? type::record('company', 'the'))]
                      FROM stock_picking WHERE source IN $outside),
                 (SELECT VALUE [destination, record::id(company ?? type::record('company', 'the'))]
                      FROM stock_picking WHERE destination IN $outside),
                 (SELECT VALUE [source,
                      record::id(route.warehouse.company ?? type::record('company', 'the'))]
                      FROM stock_rule WHERE source IN $outside),
                 (SELECT VALUE [destination,
                      record::id(route.warehouse.company ?? type::record('company', 'the'))]
                      FROM stock_rule WHERE destination IN $outside),
                 (SELECT VALUE [source.code,
                      record::id(warehouse.company ?? type::record('company', 'the'))]
                      FROM stock_operation_type WHERE source.code IN $outside),
                 (SELECT VALUE [destination.code,
                      record::id(warehouse.company ?? type::record('company', 'the'))]
                      FROM stock_operation_type WHERE destination.code IN $outside))) };",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let uses: Vec<Vec<String>> = response.take(1).map_err(AppError::from)?;
    let mut used_by = std::collections::BTreeMap::<String, Vec<String>>::new();
    for pair in uses {
        if let [code, company] = pair.as_slice() {
            used_by
                .entry(code.clone())
                .or_default()
                .push(company.clone());
        }
    }
    let mut given = std::collections::BTreeMap::new();
    for (code, companies) in used_by {
        let [company] = companies.as_slice() else {
            continue;
        };
        if company == xlarge_platform::identity::DEFAULT_COMPANY {
            continue;
        }
        match company_warehouse(handle, company).await {
            Ok(Some(warehouse)) => {
                given.insert(code, warehouse);
            }
            Ok(None) => {}
            // With no warehouse it has no shelf to use the place from.
            Err(err) if err.code == "stock.company_has_no_warehouse" => {}
            Err(err) => return Err(err),
        }
    }
    if given.is_empty() {
        return Ok(());
    }
    // The flag beside it is what the event on these kinds asks of any write.
    handle
        .guarded(
            "UPDATE stock_location SET
                 warehouse = type::record('stock_warehouse', $given[code]),
                 issues_to_work = IF kind IN ['customer', 'production'] THEN true
                                  ELSE issues_to_work ?? false END,
                 version = version + 1
             WHERE code IN object::keys($given);",
        )
        .bind("given", serde_json::json!(given))
        .run()
        .await?;
    Ok(())
}

/// A place every company uses, told without the warehouse it stands on and
/// what it is inside where those are another company's.
async fn without_its_warehouse(handle: &Handle, rows: &mut [Location]) -> Result<()> {
    if company::bound(handle).0 {
        return Ok(());
    }
    let mut mine = std::collections::BTreeMap::new();
    for row in rows {
        let Some(code) = row
            .warehouse
            .clone()
            .filter(|_| is_every_companys(&row.code, &row.kind))
        else {
            continue;
        };
        let own = match mine.get(&code) {
            Some(own) => *own,
            None => {
                let own = crate::warehouses::by_code(handle, &code).await?.is_some();
                mine.insert(code, own);
                own
            }
        };
        if !own {
            row.warehouse = None;
            row.parent = None;
            row.path.clone_from(&row.code);
        }
    }
    Ok(())
}

/// Rename a place or put it inside another (spec 016), at the version read.
///
/// The place and its new parent are the person's, and of one company
/// (spec 189): a shelf does not cross into another
/// company's warehouse by being moved under one of its shelves.
pub async fn update_location(handle: &Handle, change: LocationChange) -> Result<Location> {
    let own = changed_company(handle, &change.id).await?;
    let parent = match &change.parent {
        Some(Some(code)) if !code.trim().is_empty() => {
            Some(Some(own_by_code(handle, code, "parent").await?))
        }
        Some(_) => Some(None),
        None => None,
    };
    if let Some(Some(new_parent)) = &parent {
        let theirs = own_company(handle, new_parent, "parent").await?;
        if own != theirs {
            return Err(AppError::conflict("stock.parent_other_company").on_field("parent"));
        }
    }
    let name = match change.name.as_deref().map(str::trim) {
        Some("") => return Err(AppError::new("field.required").on_field("name")),
        other => other.map(str::to_string),
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('stock_location', $id) SET
                 name = $name ?? name,
                 parent = IF $set_parent THEN
                     (IF $parent = NONE THEN NONE ELSE type::record('stock_location', $parent) END)
                     ELSE parent END,
                 version = version + 1
             WHERE version = $version{WAREHOUSE_AND}
             RETURN VALUE record::id(id)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("name", name))
        .bind(("set_parent", parent.is_some()))
        .bind(("parent", parent.flatten()))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    if changed.is_empty() {
        return Err(AppError::conflict("stock.stale").on_field("version"));
    }
    location(handle, &change.id).await
}

const DEFAULTS: [(&str, &str, &str, bool); 6] = [
    ("STOCK", "Warehouse", "internal", false),
    ("SUPPLIER", "Suppliers", "supplier", false),
    ("CUSTOMER", "Customers", "customer", true),
    ("PRODUCTION", "Production", "production", true),
    ("COUNT", "Stocktake", "inventory", false),
    ("SCRAP", "Scrap", "scrap", false),
];

/// The places a workspace is sown with, transit among them: code and kind.
#[cfg(test)]
pub(crate) fn sown_places() -> impl Iterator<Item = (&'static str, &'static str)> {
    DEFAULTS
        .iter()
        .map(|(code, _, kind, _)| (*code, *kind))
        .chain([(crate::transfers::TRANSIT, "transit")])
}

/// The six places every warehouse needs, made once.
///
/// Idempotent by code, which is the whole of the rule: a workspace that is
/// seeded twice has six locations and not twelve. The unique index on the
/// folded code is what holds it, and the check below is a shortcut that saves a
/// write nobody wants — remove it and the answer does not change, which is the
/// point. Two callers seeding at once are refused by the index rather than by
/// agreeing with each other.
///
/// The set is the previous system's own, translated: stock, supplier, customer,
/// production, counting and scrap. The production place and the customer place
/// issue to work, which is the bar an expired lot is held to: it goes neither
/// into a process nor out of the door to somebody who will use it. Decided
/// on 2026-09-19; until then only production was held, and a
/// batch past its day could be sold.
pub async fn seed_locations(handle: &Handle) -> Result<usize> {
    let mut added = 0;
    for (code, name, kind, issues_to_work) in DEFAULTS {
        if location_by_code(handle, code, "code").await.is_ok() {
            continue;
        }
        match add_location(
            handle,
            NewLocation {
                code: code.to_string(),
                name: name.to_string(),
                kind: kind.to_string(),
                issues_to_work,
                parent: None,
            },
        )
        .await
        {
            Ok(_) => added += 1,
            // Somebody else seeded it between the read and the write. That is
            // the same answer as finding it, not a failure.
            Err(refusal) if refusal.code == "stock.location_code_taken" => {}
            Err(refusal) => return Err(refusal),
        }
    }
    Ok(added)
}

/// What a workspace starts with: the six places, a stocktake difference
/// decided by a manager unless the workspace says otherwise (without a policy
/// the gated subject is blocked, and nobody could correct a count at all), and
/// the bell ringing once for each batch past its day that is still on an
/// internal shelf.
///
/// The places were a function nothing called: every workspace started with no
/// warehouse, and the first stock screen anybody opened offered nowhere to put
/// anything.
pub async fn seed(handle: &Handle) -> Result<usize> {
    let places = seed_locations(handle).await?;
    crate::warehouses::ensure_default(handle).await?;
    xlarge_platform::approval::ensure_default_policy(handle, "stock.adjustment", &["manager"])
        .await?;
    xlarge_platform::notify::put_rule(handle, expired_rule()).await?;
    Ok(places + 2)
}

/// The batches on shelves whose day is as `when` says, a row for each company
/// that has one on a shelf, which that company's managers are told by. The
/// first company's row is the batch's own id and another's adds its company
/// (`company::series_key`), so each is told once.
// Drive both alerts from distinct lots on shelves. In an IN subquery
// 4.1.5 reads every shelf again for each lot past its date.
fn shelved_batches(day: &str, when: &str) -> String {
    format!(
        "SELECT IF company = 'the' THEN record::id(lot) \
                ELSE string::concat(record::id(lot), '.', company) END AS id, \
                company AS company_id, lot.code AS code, lot.expires_on AS {day} \
                FROM array::distinct((SELECT lot, record::id(location.warehouse.company \
                        ?? type::record('company', 'the')) AS company FROM stock_on_hand \
                    WHERE lot != NONE AND qty > 0dec AND location.kind = 'internal')) \
                WHERE lot.expires_on != NONE AND {when}"
    )
}

fn expired_rule() -> xlarge_platform::notify::NewRule {
    use xlarge_platform::notify;
    notify::NewRule {
        key: "stock.lot_expired".into(),
        name: "Expired batch still on a shelf".into(),
        query: shelved_batches("expiredOn", "lot.expires_on < $today"),
        code: "stock.alert.lot_expired".into(),
        level: Some(notify::Level::Warning),
        role: Some(xlarge_platform::identity::Role::Manager),
        link: Some("screen:stock.list".into()),
    }
}

/// The warnings this module keeps declared on every start (spec 016): a batch
/// on a shelf within its product's alert window (default `batches::SOON_DAYS`).
/// Read the item by product ID, as written by `levels::set_item`, because
/// alert rules cannot use `$parent`. Existing rules keep their enabled state.
pub async fn declare_rules(handle: &Handle) -> Result<()> {
    use xlarge_platform::notify;

    const OLD_NAME: &str = "A batch on a shelf expires within thirty days";
    const OLD_QUERY: &str = "SELECT record::id(id) AS id, code, expires_on AS expiresOn FROM stock_lot \
                       WHERE expires_on != NONE AND expires_on >= $today \
                       AND expires_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 30d, '%Y-%m-%d') \
                       AND id IN (SELECT VALUE lot FROM stock_on_hand \
                                  WHERE qty > 0dec AND location.kind = 'internal')";
    const EXPIRED: &str = "SELECT record::id(id) AS id, code, expires_on AS expiredOn FROM stock_lot \
                    WHERE expires_on != NONE AND expires_on < $today \
                    AND id IN (SELECT VALUE lot FROM stock_on_hand \
                               WHERE qty > 0dec AND location.kind = 'internal')";
    const EXPIRING: &str = "SELECT record::id(id) AS id, code, expires_on AS expiresOn FROM stock_lot \
                WHERE expires_on != NONE AND expires_on >= $today \
                AND expires_on <= time::format(<datetime> ($today + 'T00:00:00Z') + \
                    duration::from_days(type::record('stock_item', record::id(product)).alert_days ?? 30), '%Y-%m-%d') \
                AND id IN (SELECT VALUE lot FROM stock_on_hand \
                           WHERE qty > 0dec AND location.kind = 'internal')";
    // Before a row named its company.
    const EXPIRED_ANYWHERE: &str = "SELECT record::id(id) AS id, code, expires_on AS expiredOn \
                FROM array::distinct((SELECT VALUE lot FROM stock_on_hand \
                    WHERE lot != NONE AND qty > 0dec AND location.kind = 'internal')) \
                WHERE expires_on != NONE AND expires_on < $today";
    const EXPIRING_ANYWHERE: &str = "SELECT record::id(id) AS id, code, expires_on AS expiresOn \
                FROM array::distinct((SELECT VALUE lot FROM stock_on_hand \
                    WHERE lot != NONE AND qty > 0dec AND location.kind = 'internal')) \
                WHERE expires_on != NONE AND expires_on >= $today \
                AND expires_on <= time::format(<datetime> ($today + 'T00:00:00Z') + \
                    duration::from_days(type::record('stock_item', record::id(product)).alert_days ?? 30), '%Y-%m-%d')";
    let expired = expired_rule();
    for old in [EXPIRED, EXPIRED_ANYWHERE] {
        notify::replace_shipped_rule(handle, &expired.name, old, &expired).await?;
    }
    let rule = notify::NewRule {
        key: "stock.lot_expiring".into(),
        name: "A batch on a shelf expires within the product's alert window".into(),
        query: shelved_batches(
            "expiresOn",
            "lot.expires_on >= $today \
                AND lot.expires_on <= time::format(<datetime> ($today + 'T00:00:00Z') + \
                    duration::from_days(type::record('stock_item', record::id(lot.product)).alert_days ?? 30), '%Y-%m-%d')",
        ),
        code: "stock.alert.lot_expiring".into(),
        level: Some(notify::Level::Warning),
        role: Some(xlarge_platform::identity::Role::Manager),
        link: Some("screen:stock.on_hand".into()),
    };
    if !notify::ensure_rule(handle, rule.clone()).await? {
        notify::replace_shipped_rule(handle, OLD_NAME, OLD_QUERY, &rule).await?;
        for old in [EXPIRING, EXPIRING_ANYWHERE] {
            notify::replace_shipped_rule(handle, &rule.name, old, &rule).await?;
        }
    }
    Ok(())
}

pub async fn locations(handle: &Handle, page: Page) -> Result<Listing<Location>> {
    places(handle, page, &[], LOCATION_LIST_FIELDS, None).await
}

/// The places an ordinary move may touch: everywhere but where counting is done.
///
/// A counting place is reached by an approved stocktake difference and by
/// nothing else — the move guard refuses the rest
/// (`stock.counting_place_moves_only_by_approval`). A screen that offers it on
/// the issue form is offering a choice that is always refused, so the ordinary
/// forms ask for this list and the stocktake form asks for the whole one.
pub async fn move_locations(handle: &Handle, page: Page) -> Result<Listing<Location>> {
    places(
        handle,
        page,
        &["kind NOT IN ['inventory', 'transit']"],
        LOCATION_FIELDS,
        None,
    )
    .await
}

/// The internal places only: what a place may be inside (spec 016). A picker
/// cannot carry a fixed filter, so it asks this list.
pub async fn shelves(handle: &Handle, page: Page) -> Result<Listing<Location>> {
    shelves_for(handle, page, None).await
}

pub(super) async fn shelves_for(
    handle: &Handle,
    page: Page,
    count: Option<&str>,
) -> Result<Listing<Location>> {
    let root = match count {
        Some(id) => Some(crate::counts::root_shelf(handle, id).await?),
        None => None,
    };
    places(handle, page, &["kind = 'internal'"], LOCATION_FIELDS, root).await
}

async fn places(
    handle: &Handle,
    page: Page,
    only: &'static [&'static str],
    fields: &'static str,
    root: Option<String>,
) -> Result<Listing<Location>> {
    // The page names `$stock_open`, not `$xl_open`, so it stays on the editor
    // (`SHELF_PAGE` says why).
    let mut filter: Vec<&str> = only.to_vec();
    filter.push(PLACE_PAGE);
    let mut binds = page.query_binds();
    binds.extend(crate::page_company_binds(handle));
    if let Some(place) = root {
        filter.push(crate::counts::ON_SHELF);
        binds.push(("place", serde_json::json!(place)));
    }
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by code or by name, in whatever case either was typed.
    if page.searched().is_some() {
        filter.push(
            "(code_key CONTAINS fn::fold_key($query) \
              OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    let mut listed = xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_location",
            fields,
            order_by: "code_key",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Location| Cursor::at(row.code_key.clone(), row.id.clone()),
    )
    .await?;
    without_its_warehouse(handle, &mut listed.rows).await?;
    Ok(listed)
}

/// A place this request sees (`PLACE_AND`), by its code, as goods are moved
/// into or out of it: its id. Another company's is
/// `stock.no_such_location` on `field`, as one that is not there is.
pub(crate) async fn location_by_code(
    handle: &Handle,
    code: &str,
    field: &'static str,
) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM stock_location
             WHERE code_key = fn::fold_key($code){PLACE_AND} LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("stock.no_such_location").on_field(field))
}

/// The company of a place that is changed, counted or built on, which has to
/// be one of the person's. The places every company uses are the first
/// company's here. Another company's place is answered as one that is not
/// there.
pub(super) async fn own_company(handle: &Handle, place: &str, field: &str) -> Result<String> {
    let company = crate::transfers::shelf_company(handle, place, field).await?;
    let (open, mine) = company::bound(handle);
    if open || mine.contains(&company) {
        Ok(company)
    } else {
        Err(AppError::not_found("stock.no_such_location").on_field(field))
    }
}

/// [`own_company`] of a place that is changed. One of the six every company
/// uses is there for the person, so they are told whose it is to change.
pub(super) async fn changed_company(handle: &Handle, place: &str) -> Result<String> {
    match own_company(handle, place, "id").await {
        Err(err) if err.code == "stock.no_such_location" => {
            // Seen, and not the person's own: only one of the six is.
            match location(handle, place).await {
                Ok(_) => Err(AppError::conflict("stock.place_is_shared").on_field("id")),
                Err(_) => Err(err),
            }
        }
        answer => answer,
    }
}

/// [`location_by_code`] for a place [`own_company`] lets through.
pub(crate) async fn own_by_code(
    handle: &Handle,
    code: &str,
    field: &'static str,
) -> Result<String> {
    let place = location_by_code(handle, code, field).await?;
    own_company(handle, &place, field).await?;
    Ok(place)
}

/// The first place of a kind outside the stock, by code, that this request
/// sees: where goods come from or go to when nobody names it. A request of
/// several companies takes one every company uses before one of a company's
/// own, which another company's goods do not enter.
pub(crate) async fn first_outside(handle: &Handle, kind: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT code, $several AND (warehouse.company ?? type::record('company', 'the'))
                     != type::record('company', 'the') AS own
             FROM stock_location
             WHERE kind = $kind AND archived = false{PLACE_AND} ORDER BY own, code LIMIT 1"
        ))
        .bind(("several", open || companies.len() != 1))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("kind", kind.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take((0, "code")).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The seed predates translated names. Match its original name too so a
/// warehouse keeper's edit wins, including on workspaces already in use.
fn translated(language: &str, code: &str, name: &str) -> Option<String> {
    let kind = if (code, name) == (crate::transfers::TRANSIT, "In transit") {
        "transit"
    } else {
        DEFAULTS
            .iter()
            .find(|(c, n, _, _)| (code, name) == (*c, *n))?
            .2
    };
    let key = if kind == "internal" {
        "stock.warehouse_name".to_owned()
    } else {
        format!("stock.location_kind.{kind}")
    };
    Some(xlarge_platform::i18n::say_from(
        crate::dictionary,
        language,
        &key,
        &[],
    ))
}

pub(super) fn display(language: &str, row: &mut Location) {
    if let Some(name) = translated(language, &row.code, &row.name) {
        row.name = name;
    }
}

pub(super) fn choices(language: &str, mut page: Listing<Location>) -> Result<serde_json::Value> {
    for row in &mut page.rows {
        display(language, row);
    }
    let mut answer =
        serde_json::to_value(&page).map_err(|_| AppError::internal("action.bad_output"))?;
    for (i, row) in page.rows.iter().enumerate() {
        answer["rows"][i]["label"] = if row.name == row.code {
            row.path.clone()
        } else {
            format!("{} · {}", row.path, row.name)
        }
        .into();
    }
    Ok(answer)
}

/// Resolve the seven seed names once per screen read. Leave the raw code
/// on the wire for writes and paper, adding a companion field for display.
pub async fn with_places(
    ctx: &xlarge_platform::context::Ctx,
    mut answer: serde_json::Value,
) -> Result<serde_json::Value> {
    let codes: Vec<_> = DEFAULTS
        .iter()
        .map(|d| d.0)
        .chain([crate::transfers::TRANSIT])
        .collect();
    let rows: Vec<serde_json::Value> = ctx
        .handle()
        .conn()
        .query("SELECT code, name FROM stock_location WHERE code IN $codes")
        .bind(("codes", codes))
        .await?
        .take(0)?;
    let mut names = std::collections::BTreeMap::new();
    for row in &rows {
        if let (Some(code), Some(name)) = (row["code"].as_str(), row["name"].as_str()) {
            names.insert(
                code,
                translated(ctx.language(), code, name).unwrap_or_else(|| name.to_owned()),
            );
        }
    }
    fn label(row: &mut serde_json::Value, names: &std::collections::BTreeMap<&str, String>) {
        for field in [
            "place", "parent", "shelf", "from", "to", "fromCode", "toCode",
        ] {
            if let Some(path) = row[field].as_str() {
                let shown = path
                    .split(" / ")
                    .map(|code| match names.get(code) {
                        Some(name) if name != code => format!("{code} · {name}"),
                        _ => code.to_owned(),
                    })
                    .collect::<Vec<_>>()
                    .join(" / ");
                row[format!("{field}Label")] = shown.into();
            }
        }
    }
    label(&mut answer, &names);
    for key in ["rows", "places", "moves", "lines", "picks"] {
        if let Some(rows) = answer.get_mut(key).and_then(|v| v.as_array_mut()) {
            for row in rows {
                label(row, &names);
            }
        }
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seed_has_words_and_a_rename_wins() {
        for (code, original, _, _) in DEFAULTS.into_iter().chain([(
            crate::transfers::TRANSIT,
            "In transit",
            "transit",
            false,
        )]) {
            for language in ["en", "tr", "de"] {
                let name = translated(language, code, original).expect("a seed");
                assert!(!name.starts_with("stock.") && !name.is_empty() && name != code);
                assert_eq!(translated(language, code, "East wing"), None);
                assert_eq!(translated(language, "EAST", original), None);
            }
        }
    }
}
