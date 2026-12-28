use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{Location, LocationChange, NewLocation};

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

/// The internal place a partner holds (spec 117: a subcontractor's), made
/// the first time it is asked for: its code.
pub async fn held_place(handle: &Handle, partner: &str, name: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE code FROM stock_location WHERE holder = $partner ORDER BY id LIMIT 1")
        .bind(("partner", partner.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    if let Some(code) = found.into_iter().next() {
        return Ok(code);
    }
    let code = format!("SUB-{}", &partner[partner.len().saturating_sub(6)..]).to_uppercase();
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM stock_location WHERE holder = $partner) = 0 {
                 CREATE stock_location SET code = $code, name = $name, kind = 'internal',
                     holder = $partner;
             };",
        )
        .bind("partner", partner)
        .bind("code", &code)
        .bind("name", name.chars().take(100).collect::<String>())
        .run()
        .await?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE code FROM stock_location WHERE holder = $partner ORDER BY id LIMIT 1")
        .bind(("partner", partner.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("stock.no_subcontractor_place"))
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
/// the stock (a supplier, a customer, transit) stays on no warehouse.
pub async fn add_location(handle: &Handle, input: NewLocation) -> Result<Location> {
    let parent = match tidy(input.parent.clone()) {
        Some(code) => Some(location_by_code(handle, &code, "parent").await?),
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
        None if internal => {
            let company = company::write_company(handle, None)?;
            company_warehouse(handle, &company).await?
        }
        None => None,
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

/// One place, by id.
pub async fn location(handle: &Handle, id: &str) -> Result<Location> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LOCATION_FIELDS} FROM type::record('stock_location', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Location> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("stock.no_such_location"))
}

/// Rename a place or put it inside another (spec 016), at the version read.
///
/// The new parent is a place of the same company, and the person is in it
/// (spec 189): a shelf does not cross into another
/// company's warehouse by being moved under one of its shelves.
pub async fn update_location(handle: &Handle, change: LocationChange) -> Result<Location> {
    let parent = match &change.parent {
        Some(Some(code)) if !code.trim().is_empty() => {
            Some(Some(location_by_code(handle, code, "parent").await?))
        }
        Some(_) => Some(None),
        None => None,
    };
    if let Some(Some(new_parent)) = &parent {
        let own = crate::transfers::shelf_company(handle, &change.id, "id").await?;
        company::write_company(handle, Some(&own))?;
        let theirs = crate::transfers::shelf_company(handle, new_parent, "parent").await?;
        company::write_company(handle, Some(&theirs))?;
        if own != theirs {
            return Err(AppError::conflict("stock.parent_other_company").on_field("parent"));
        }
    }
    let name = match change.name.as_deref().map(str::trim) {
        Some("") => return Err(AppError::new("field.required").on_field("name")),
        other => other.map(str::to_string),
    };
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('stock_location', $id) SET
                 name = $name ?? name,
                 parent = IF $set_parent THEN
                     (IF $parent = NONE THEN NONE ELSE type::record('stock_location', $parent) END)
                     ELSE parent END,
                 version = version + 1
             WHERE version = $version
             RETURN VALUE record::id(id)",
        )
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

// Drive both alerts from distinct lots on shelves. In an IN subquery
// 4.1.5 reads every shelf again for each lot past its date.
fn expired_rule() -> xlarge_platform::notify::NewRule {
    use xlarge_platform::notify;
    notify::NewRule {
        key: "stock.lot_expired".into(),
        name: "Expired batch still on a shelf".into(),
        query: "SELECT record::id(id) AS id, code, expires_on AS expiredOn \
                FROM array::distinct((SELECT VALUE lot FROM stock_on_hand \
                    WHERE lot != NONE AND qty > 0dec AND location.kind = 'internal')) \
                WHERE expires_on != NONE AND expires_on < $today"
            .into(),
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
    let expired = expired_rule();
    notify::replace_shipped_rule(handle, &expired.name, EXPIRED, &expired).await?;
    let rule = notify::NewRule {
        key: "stock.lot_expiring".into(),
        name: "A batch on a shelf expires within the product's alert window".into(),
        query: "SELECT record::id(id) AS id, code, expires_on AS expiresOn \
                FROM array::distinct((SELECT VALUE lot FROM stock_on_hand \
                    WHERE lot != NONE AND qty > 0dec AND location.kind = 'internal')) \
                WHERE expires_on != NONE AND expires_on >= $today \
                AND expires_on <= time::format(<datetime> ($today + 'T00:00:00Z') + \
                    duration::from_days(type::record('stock_item', record::id(product)).alert_days ?? 30), '%Y-%m-%d')"
            .into(),
        code: "stock.alert.lot_expiring".into(),
        level: Some(notify::Level::Warning),
        role: Some(xlarge_platform::identity::Role::Manager),
        link: Some("screen:stock.on_hand".into()),
    };
    if !notify::ensure_rule(handle, rule.clone()).await? {
        notify::replace_shipped_rule(handle, OLD_NAME, OLD_QUERY, &rule).await?;
        notify::replace_shipped_rule(handle, &rule.name, EXPIRING, &rule).await?;
    }
    Ok(())
}

pub async fn locations(handle: &Handle, page: Page) -> Result<Listing<Location>> {
    places(handle, page, &[], LOCATION_LIST_FIELDS).await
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
    )
    .await
}

/// The internal places only: what a place may be inside (spec 016). A picker
/// cannot carry a fixed filter, so it asks this list.
pub async fn shelves(handle: &Handle, page: Page) -> Result<Listing<Location>> {
    places(handle, page, &["kind = 'internal'"], LOCATION_FIELDS).await
}

async fn places(
    handle: &Handle,
    page: Page,
    only: &'static [&'static str],
    fields: &'static str,
) -> Result<Listing<Location>> {
    let mut filter: Vec<&str> = only.to_vec();
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by code or by name, in whatever case either was typed.
    if page.searched().is_some() {
        filter.push(
            "(code_key CONTAINS fn::fold_key($query) \
              OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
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
        page.query_binds(),
        |row: &Location| Cursor::at(row.code_key.clone(), row.id.clone()),
    )
    .await
}

pub(crate) async fn location_by_code(
    handle: &Handle,
    code: &str,
    field: &'static str,
) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM stock_location
             WHERE code_key = fn::fold_key($code) LIMIT 1",
        )
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("stock.no_such_location").on_field(field))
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
