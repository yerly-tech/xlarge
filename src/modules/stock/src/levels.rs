//! What is on hand, per product (spec 016): how much the internal shelves
//! hold, how much of it is held for orders, how much an order could still hold
//! today, and whether it has fallen to the product's reorder point. Counted
//! from the ledger's balances and the reservations every time it is read.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, DEFAULT_COMPANY};
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::{ORDER_AND, SHELF_AND};

/// One product's level.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Level {
    /// The product's id.
    pub id: String,
    pub sku: String,
    pub name: String,
    pub on_hand: Decimal,
    pub held: Decimal,
    /// What an order could hold today, by the rule a hold itself reads: a
    /// batch past its last day or its removal day is on hand and not free.
    pub free: Decimal,
    /// On its way between two shelves (spec 017): on no shelf, so not free.
    pub in_transit: Decimal,
    pub reorder_point: Option<Decimal>,
    /// At or below its reorder point.
    pub low: bool,
    /// `recount` where a shelf was counted before a late sale arrived, `short`
    /// where one is below zero, else `low`, `enough`, or `none`
    /// when it has no reorder point: a word a screen can show.
    pub state: String,
    /// The version of what stock keeps for it, for a change on its card.
    pub version: i64,
    /// Its chemical identity (spec 016): the CAS registry number, the GHS
    /// hazard statements, how it is kept, and its default shelf life in days.
    pub cas: Option<String>,
    pub hazards: Vec<String>,
    /// The statements as one line, which the card shows and is edited as.
    pub hazards_text: String,
    pub storage: Option<String>,
    pub shelf_life_days: Option<i64>,
    /// Days before the expiry day: when to use it, when to take it off the
    /// shelf, and when to warn (spec 178). Nought is the expiry day itself.
    pub use_days: Option<i64>,
    pub removal_days: Option<i64>,
    pub alert_days: Option<i64>,
    /// How much one unit weighs, in kilograms (gap list C, task 15).
    pub weight_kg: Option<Decimal>,
    /// What each company's own shelves hold of `on_hand`, for those that have
    /// had it on one.
    #[serde(skip)]
    pub(crate) by_company: BTreeMap<String, Decimal>,
    /// The day it fell to its reorder point, for each company it is short in.
    #[serde(skip)]
    low_since: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Shelved {
    product: String,
    sku: String,
    name: String,
    // None is the place between two depots, which is every company's: it says
    // which products to ask the moves about, and nothing else.
    company: Option<String>,
    // A size is held for and sold as itself, and a batch by its last day. Only
    // read where what is free is asked for.
    variant: Option<String>,
    expires_on: Option<String>,
    qty: Decimal,
    // What its emptiest shelf holds: below zero where a till sold goods
    // nobody has entered yet.
    lowest: Decimal,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Summed {
    product: String,
    sku: String,
    name: String,
    qty: Decimal,
}

/// What orders of one company hold of one size.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Held {
    product: String,
    sku: String,
    name: String,
    company: String,
    variant: Option<String>,
    qty: Decimal,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Kept {
    product: String,
    sku: String,
    name: String,
    reorder_point: Option<Decimal>,
    version: i64,
    cas: Option<String>,
    hazards: Option<Vec<String>>,
    storage: Option<String>,
    shelf_life_days: Option<i64>,
    use_days: Option<i64>,
    removal_days: Option<i64>,
    alert_days: Option<i64>,
    weight_kg: Option<Decimal>,
    low_since: Option<String>,
    low_since_in: Option<BTreeMap<String, String>>,
}

/// What is on its way of these products. The place between two depots is every
/// company's, so its moves are counted, each being of the company that sent
/// the goods, and not the place's balance.
async fn on_their_way(handle: &Handle, products: Vec<String>) -> Result<Vec<Summed>> {
    if products.is_empty() {
        return Ok(Vec::new());
    }
    let (open, companies) = company::bound(handle);
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $these = $products.map(|$id| type::record('product', $id));
             SELECT record::id(product) AS product, product.sku AS sku, product.name AS name,
                    math::sum(qty) AS qty
                 FROM stock_move
                 WHERE product IN $these
                   AND location.kind = 'transit' {READ_AND}
                 GROUP BY product, sku, name {timeout}"
        ))
        .bind(("products", products))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(1).map_err(AppError::from)
}

/// Every product with something on a shelf, held, or a reorder point, by SKU;
/// one product's when `product` is given. `today` is the workspace's own day.
pub async fn levels(handle: &Handle, product: Option<&str>, today: &str) -> Result<Vec<Level>> {
    read_levels(handle, product, Read::Free(today)).await
}

/// The same products, for a caller that reads what is on hand and not what is
/// free of it: a product only on its way is one of them.
pub(crate) async fn on_hand_levels(handle: &Handle, product: Option<&str>) -> Result<Vec<Level>> {
    read_levels(handle, product, Read::OnHand).await
}

/// Reordering only depends on our internal shelves. The public list also
/// includes products solely held for an order or in transit.
pub(crate) async fn shelf_levels(handle: &Handle, product: Option<&str>) -> Result<Vec<Level>> {
    read_levels(handle, product, Read::Shelves).await
}

/// How much of a level is read.
#[derive(Clone, Copy)]
enum Read<'a> {
    /// The shelves and what is kept of the product.
    Shelves,
    /// With what is held and on its way.
    OnHand,
    /// With what is free on this day too.
    Free(&'a str),
}

fn level_queries(one: bool, full: bool) -> String {
    let timeout = xlarge_platform::db::read_timeout_clause();
    // An optional filter expressed as an OR hides the product indexes.
    let filter = if one { "product = $one" } else { "true" };
    let item_filter = if one {
        "WHERE id = type::record('stock_item', $product)"
    } else {
        ""
    };
    let internal = "location.kind = 'internal' AND owner = NONE";
    let company = "record::id(location.warehouse.company ?? type::record('company', 'the'))";
    let (places, of) = if full {
        (
            format!("(({internal}{SHELF_AND}) OR (location.kind = 'transit' AND qty != 0dec))"),
            format!("IF location.kind = 'transit' THEN NONE ELSE {company} END"),
        )
    } else {
        (format!("{internal}{SHELF_AND}"), company.to_string())
    };
    let (apart, by) = if full {
        (
            "IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                IF lot = NONE THEN NONE ELSE lot.expires_on END AS expires_on,",
            ", variant, expires_on",
        )
    } else {
        ("", "")
    };
    let mut queries = format!(
        "LET $one = IF $product = NONE THEN NONE ELSE type::record('product', $product) END;
         SELECT record::id(product) AS product, product.sku AS sku, product.name AS name,
                {of} AS company, {apart} math::sum(qty) AS qty, math::min(qty) AS lowest
             FROM stock_on_hand
             WHERE {filter} AND {places}
             GROUP BY product, sku, name, company {by} {timeout};
         SELECT record::id(product) AS product, product.sku AS sku, product.name AS name,
                reorder_point, version, cas, hazards, storage, shelf_life_days,
                use_days, removal_days, alert_days, weight_kg, low_since, low_since_in
             FROM stock_item {item_filter} {timeout};"
    );
    if full {
        queries.push_str(&format!(
            "SELECT record::id(product) AS product, product.sku AS sku, product.name AS name,
                    record::id(sales_order.company ?? type::record('company', 'the')) AS company,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                    math::sum(qty) AS qty
                 FROM stock_reservation
                 WHERE {filter}{ORDER_AND}
                 GROUP BY product, sku, name, company, variant {timeout};"
        ));
    }
    queries
}

async fn read_levels(handle: &Handle, product: Option<&str>, read: Read<'_>) -> Result<Vec<Level>> {
    let full = !matches!(read, Read::Shelves);
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(level_queries(product.is_some(), full))
        .bind(("product", product.map(str::to_string)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let there: Vec<Shelved> = response.take(1).map_err(AppError::from)?;
    let kept: Vec<Kept> = response.take(2)?;
    let held: Vec<Held> = if full { response.take(3)? } else { Vec::new() };
    let travelling = there.iter().filter(|row| row.company.is_none());
    let travelling: BTreeSet<String> = travelling.map(|row| row.product.clone()).collect();
    let travelling = on_their_way(handle, travelling.into_iter().collect()).await?;
    let recount: BTreeSet<String> = if full {
        let lines = xlarge_platform::books::recounts(handle).await?;
        lines.into_iter().map(|line| line.product).collect()
    } else {
        BTreeSet::new()
    };
    let mut free = match read {
        Read::Free(today) => free_of_each(&there, &held, &kept, today),
        Read::Shelves | Read::OnHand => BTreeMap::new(),
    };
    let mut levels: BTreeMap<String, Level> = BTreeMap::new();
    let mut entry = |product: &str, sku: &str, name: &str| -> String {
        levels.entry(product.to_string()).or_insert_with(|| Level {
            id: product.to_string(),
            sku: sku.to_string(),
            name: name.to_string(),
            on_hand: Decimal::ZERO,
            held: Decimal::ZERO,
            free: Decimal::ZERO,
            in_transit: Decimal::ZERO,
            reorder_point: None,
            low: false,
            state: String::new(),
            version: 0,
            cas: None,
            hazards: Vec::new(),
            hazards_text: String::new(),
            storage: None,
            shelf_life_days: None,
            use_days: None,
            removal_days: None,
            alert_days: None,
            weight_kg: None,
            by_company: BTreeMap::new(),
            low_since: BTreeMap::new(),
        });
        product.to_string()
    };
    let mut on_hand: BTreeMap<String, BTreeMap<String, Decimal>> = BTreeMap::new();
    let mut short = BTreeSet::new();
    let mut holds: BTreeMap<String, Decimal> = BTreeMap::new();
    let mut points = BTreeMap::new();
    for row in there {
        if let Some(company) = row.company {
            let key = entry(&row.product, &row.sku, &row.name);
            if row.lowest < Decimal::ZERO {
                short.insert(key.clone());
            }
            *on_hand.entry(key).or_default().entry(company).or_default() += row.qty;
        }
    }
    for row in held {
        let key = entry(&row.product, &row.sku, &row.name);
        *holds.entry(key).or_default() += row.qty;
    }
    for row in kept {
        let key = entry(&row.product, &row.sku, &row.name);
        points.insert(key, row);
    }
    let mut on_the_way = BTreeMap::new();
    for row in travelling {
        on_the_way.insert(entry(&row.product, &row.sku, &row.name), row.qty);
    }
    let mut rows: Vec<Level> = levels
        .into_values()
        .map(|mut level| {
            level.by_company = on_hand.remove(&level.id).unwrap_or_default();
            level.on_hand = level.by_company.values().sum();
            level.held = holds.get(&level.id).copied().unwrap_or_default();
            level.free = free.remove(&level.id).unwrap_or_default();
            level.in_transit = on_the_way.get(&level.id).copied().unwrap_or_default();
            if let Some(kept) = points.get(&level.id) {
                level.reorder_point = kept.reorder_point;
                level.version = kept.version;
                level.cas = kept.cas.clone();
                level.hazards = kept.hazards.clone().unwrap_or_default();
                level.hazards_text = level.hazards.join(", ");
                level.storage = kept.storage.clone();
                level.shelf_life_days = kept.shelf_life_days;
                level.use_days = kept.use_days;
                level.removal_days = kept.removal_days;
                level.alert_days = kept.alert_days;
                level.weight_kg = kept.weight_kg;
                level.low_since = kept.low_since_in.clone().unwrap_or_default();
                if let Some(day) = &kept.low_since {
                    level.low_since.insert(DEFAULT_COMPANY.into(), day.clone());
                }
            }
            level.low = level
                .reorder_point
                .is_some_and(|point| level.on_hand <= point);
            level.state = match (level.reorder_point, level.low) {
                _ if recount.contains(&level.id) => "recount",
                _ if short.contains(&level.id) => "short",
                (None, _) => "none",
                (Some(_), true) => "low",
                (Some(_), false) => "enough",
            }
            .to_string();
            level
        })
        .filter(|level| {
            product.is_some()
                || !level.on_hand.is_zero()
                || short.contains(&level.id)
                || recount.contains(&level.id)
                || !level.held.is_zero()
                || !level.in_transit.is_zero()
                || level.reorder_point.is_some()
        })
        .collect();
    rows.sort_by(|a, b| a.sku.cmp(&b.sku));
    Ok(rows)
}

/// What an order could hold of each product on `today`, as
/// `delivery::reserve_order` works it out: the goods of one company and one size
/// that may still be shipped, less what that company's orders hold of them.
/// Nobody takes less than nothing, so goods held before their day passed are
/// not taken off another company's, or another size's.
fn free_of_each(
    there: &[Shelved],
    held: &[Held],
    kept: &[Kept],
    today: &str,
) -> BTreeMap<String, Decimal> {
    let removal_days: BTreeMap<&str, Option<i64>> = kept
        .iter()
        .map(|row| (row.product.as_str(), row.removal_days))
        .collect();
    let there = there.iter().filter_map(|row| {
        let product = row.product.as_str();
        Some(Lying {
            size: (product, row.company.as_deref()?, row.variant.as_deref()),
            expires_on: row.expires_on.as_deref(),
            removal_days: removal_days.get(product).copied().flatten(),
            qty: row.qty,
        })
    });
    let held = held.iter().map(|row| {
        let size = (
            row.product.as_str(),
            row.company.as_str(),
            row.variant.as_deref(),
        );
        (size, row.qty)
    });
    let mut free: BTreeMap<String, Decimal> = BTreeMap::new();
    for ((product, _, _), qty) in free_by_size(there, held, today) {
        *free.entry(product.to_string()).or_default() += qty;
    }
    free
}

/// A product, the company that has it, and its size: none is the default.
pub(crate) type Size<'a> = (&'a str, &'a str, Option<&'a str>);

/// Goods of one size on the shelves, with the same last day.
pub(crate) struct Lying<'a> {
    pub size: Size<'a>,
    pub expires_on: Option<&'a str>,
    pub removal_days: Option<i64>,
    pub qty: Decimal,
}

/// The rule itself, for the stock list and for what a customer is told
/// ([`crate::for_sale`]): what may be shipped of each size on `today`, less
/// what is held of it, and never less than nothing.
pub(crate) fn free_by_size<'a>(
    there: impl Iterator<Item = Lying<'a>>,
    held: impl Iterator<Item = (Size<'a>, Decimal)>,
    today: &str,
) -> BTreeMap<Size<'a>, Decimal> {
    let mut left: BTreeMap<Size<'a>, Decimal> = BTreeMap::new();
    for row in there {
        if crate::removal::may_ship(row.expires_on, row.removal_days, today) {
            *left.entry(row.size).or_default() += row.qty;
        }
    }
    for (size, qty) in held {
        *left.entry(size).or_default() -= qty;
    }
    for qty in left.values_mut() {
        *qty = (*qty).max(Decimal::ZERO);
    }
    left
}

/// One product's level, as stock's card on the product's screen shows it.
pub async fn of_product(handle: &Handle, product: &str, today: &str) -> Result<Level> {
    if let Some(level) = levels(handle, Some(product), today)
        .await?
        .into_iter()
        .next()
    {
        return Ok(level);
    }
    let found = xlarge_module_products::published::by_id(handle, product)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("id"))?;
    Ok(Level {
        id: found.id,
        sku: found.sku,
        name: found.name,
        on_hand: Decimal::ZERO,
        held: Decimal::ZERO,
        free: Decimal::ZERO,
        in_transit: Decimal::ZERO,
        reorder_point: None,
        low: false,
        state: "none".into(),
        version: 0,
        cas: None,
        hazards: Vec::new(),
        hazards_text: String::new(),
        storage: None,
        shelf_life_days: None,
        use_days: None,
        removal_days: None,
        alert_days: None,
        weight_kg: None,
        by_company: BTreeMap::new(),
        low_since: BTreeMap::new(),
    })
}

/// A product's reorder point set, or taken away with `null`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingItem {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub reorder_point: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub cas: Option<Option<String>>,
    /// The statements as typed, separated by commas or spaces: `H290, H314`.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub hazards: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub storage: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub shelf_life_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub use_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub removal_days: Option<Option<i64>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub alert_days: Option<Option<i64>>,
    /// How much one unit weighs, in kilograms (gap list C, task 15).
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub weight_kg: Option<Option<Decimal>>,
}

/// A CAS registry number with a right check digit: the last digit is the sum
/// of the others, each times its place counted from the right, modulo ten.
pub fn a_cas(text: &str) -> Result<String> {
    let text = text.trim();
    let refused = || AppError::new("stock.not_a_cas_number").on_field("cas");
    let parts: Vec<&str> = text.split('-').collect();
    let [first, second, check] = parts.as_slice() else {
        return Err(refused());
    };
    if !(2..=7).contains(&first.len())
        || second.len() != 2
        || check.len() != 1
        || !text.chars().all(|c| c.is_ascii_digit() || c == '-')
    {
        return Err(refused());
    }
    let digits: String = [*first, *second].concat();
    let sum: u32 = digits
        .chars()
        .rev()
        .zip(1u32..)
        .map(|(c, place)| c.to_digit(10).unwrap_or(0) * place)
        .sum();
    if Some(sum % 10) != check.chars().next().and_then(|c| c.to_digit(10)) {
        return Err(refused());
    }
    Ok(text.to_string())
}

/// GHS hazard statements, as typed: `H290, H314 EUH066`. Each is H or EUH,
/// three digits and up to three letters (`H360FD`); upper-cased, in order,
/// once each.
pub fn hazards_named(text: &str) -> Result<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let word = word.trim().to_uppercase();
        if word.is_empty() {
            continue;
        }
        let rest = word
            .strip_prefix("EUH")
            .or_else(|| word.strip_prefix('H'))
            .unwrap_or("");
        let ok = rest.len() >= 3
            && rest.len() <= 6
            && rest[..3].chars().all(|c| c.is_ascii_digit())
            && rest[3..].chars().all(|c| c.is_ascii_alphabetic());
        if !ok {
            return Err(AppError::new("stock.not_a_hazard_statement")
                .with("statement", &word)
                .on_field("hazards"));
        }
        if !found.contains(&word) {
            found.push(word);
        }
    }
    Ok(found)
}

pub async fn set_item(handle: &Handle, input: SettingItem, today: &str) -> Result<Level> {
    if let Some(Some(point)) = input.reorder_point
        && point < Decimal::ZERO
    {
        return Err(AppError::new("stock.reorder_point_negative").on_field("reorderPoint"));
    }
    let cas = match &input.cas {
        Some(Some(text)) if !text.trim().is_empty() => Some(Some(a_cas(text)?)),
        Some(_) => Some(None),
        None => None,
    };
    let hazards = match &input.hazards {
        Some(Some(text)) => {
            let named = hazards_named(text)?;
            Some((!named.is_empty()).then_some(named))
        }
        Some(None) => Some(None),
        None => None,
    };
    let storage = input.storage.clone().map(|text| {
        text.map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    });
    if let Some(Some(days)) = input.shelf_life_days
        && !(1..=36_500).contains(&days)
    {
        return Err(AppError::new("stock.shelf_life_out_of_range").on_field("shelfLifeDays"));
    }
    for (days, field) in [
        (input.use_days, "useDays"),
        (input.removal_days, "removalDays"),
        (input.alert_days, "alertDays"),
    ] {
        if let Some(Some(days)) = days
            && !(0..=36_500).contains(&days)
        {
            return Err(AppError::new("stock.expiry_days_out_of_range").on_field(field));
        }
    }
    if let Some(Some(weight)) = input.weight_kg
        && weight < Decimal::ZERO
    {
        return Err(AppError::new("stock.weight_negative").on_field("weightKg"));
    }
    xlarge_module_products::published::by_id(handle, &input.id)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("id"))?;
    handle
        .guarded(
            "UPSERT type::record('stock_item', $product) SET
                 product = type::record('product', $product),
                 reorder_point = IF $set_point THEN
                     (IF ($point ?? NONE) = NONE THEN NONE ELSE type::decimal($point) END)
                     ELSE reorder_point END,
                 cas = IF $set_cas THEN $cas ELSE cas END,
                 hazards = IF $set_hazards THEN $hazards ELSE hazards END,
                 storage = IF $set_storage THEN $storage ELSE storage END,
                 shelf_life_days = IF $set_shelf THEN $shelf ELSE shelf_life_days END,
                 use_days = IF $set_use THEN $use_for ELSE use_days END,
                 removal_days = IF $set_removal THEN $removal ELSE removal_days END,
                 alert_days = IF $set_alert THEN $alert ELSE alert_days END,
                 weight_kg = IF $set_weight THEN
                     (IF ($weight ?? NONE) = NONE THEN NONE ELSE type::decimal($weight) END)
                     ELSE weight_kg END,
                 version = (version ?? 0) + 1;",
        )
        .bind("product", input.id.clone())
        .bind("set_point", input.reorder_point.is_some())
        .bind(
            "point",
            input.reorder_point.flatten().map(|point| point.to_string()),
        )
        .bind("set_cas", cas.is_some())
        .bind("cas", cas.flatten())
        .bind("set_hazards", hazards.is_some())
        .bind("hazards", hazards.flatten())
        .bind("set_storage", storage.is_some())
        .bind("storage", storage.flatten())
        .bind("set_shelf", input.shelf_life_days.is_some())
        .bind("shelf", input.shelf_life_days.flatten())
        .bind("set_use", input.use_days.is_some())
        .bind("use_for", input.use_days.flatten())
        .bind("set_removal", input.removal_days.is_some())
        .bind("removal", input.removal_days.flatten())
        .bind("set_alert", input.alert_days.is_some())
        .bind("alert", input.alert_days.flatten())
        .bind("set_weight", input.weight_kg.is_some())
        .bind(
            "weight",
            input.weight_kg.flatten().map(|weight| weight.to_string()),
        )
        .run()
        .await?;
    of_product(handle, &input.id, today).await
}

/// Tell the managers of every product at or below its reorder point: what the
/// daily job runs (spec 016). Each company that has the product, or buys, sells
/// or works with it, is counted for itself, and its own managers are told; a
/// product no company has is told to every manager. Once a fall (spec 117): the
/// day it fell is kept on its item for each company while it stays low there,
/// and the bell is about that day, so it rings once; risen above, that
/// company's day is cleared, and falling again rings again. Answers how many
/// are low.
pub async fn tell_low(handle: &Handle, today: &str) -> Result<usize> {
    let all = identity::companies(handle).await?;
    let (open, companies) = company::bound(handle);
    let sees = |company: &String| open || companies.contains(company);
    let seen = Seen {
        several: all.len() > 1,
        whole: all.iter().all(sees),
    };
    let mut low = 0;
    for level in shelf_levels(handle, None).await? {
        let Some(point) = level.reorder_point else {
            continue;
        };
        let short = short_in(handle, &level, point, seen).await?;
        // What this request does not see stays as it was kept.
        let mut since = level.low_since.clone();
        since.retain(|company, _| {
            !sees(company) || short.iter().any(|(named, _)| kept_as(*named) == company)
        });
        for (company, _) in &short {
            since
                .entry(kept_as(*company).to_string())
                .or_insert_with(|| today.to_string());
        }
        if since != level.low_since {
            keep_days(handle, &level.id, since.clone()).await?;
        }
        if short.is_empty() {
            continue;
        }
        low += 1;
        for (company, have) in short {
            let day = &since[kept_as(company)];
            let mut message = xlarge_platform::notify::Message::to(
                xlarge_platform::notify::To::Role(xlarge_platform::identity::Role::Manager),
                "stock.alert.below_reorder_point",
            )
            .with(serde_json::json!({
                "sku": level.sku,
                "have": have.to_string(),
                "point": point.to_string(),
            }))
            .pointing_at("stock.on_hand")
            .once_about(
                format!("stock.low@{day}"),
                company::series_key(&level.id, kept_as(company)),
            );
            message.company = company.map(str::to_string);
            xlarge_platform::notify::raise(handle, message).await?;
        }
    }
    Ok(low)
}

/// Whether the workspace has several companies, and whether the request sees
/// the whole of it.
#[derive(Clone, Copy)]
struct Seen {
    several: bool,
    whole: bool,
}

/// Whose day a shortage is kept as: one no company has yet is the first's.
fn kept_as(company: Option<&str>) -> &str {
    company.unwrap_or(DEFAULT_COMPANY)
}

/// The companies short of a product, with what each has; none by name for one
/// no company has. Of several companies, one with nothing on its shelves that
/// never bought, sold or worked with the product is not short of it: its shelf
/// row is an old one.
async fn short_in<'a>(
    handle: &Handle,
    level: &'a Level,
    point: Decimal,
    seen: Seen,
) -> Result<Vec<(Option<&'a str>, Decimal)>> {
    let mut short = Vec::new();
    let mut nobody_s = true;
    for (company, have) in &level.by_company {
        if seen.several && have.is_zero() && !deals_in(handle, &level.id, company).await? {
            continue;
        }
        nobody_s = false;
        if *have <= point {
            short.push((Some(company.as_str()), *have));
        }
    }
    if nobody_s && seen.whole && level.on_hand <= point {
        short.push((None, level.on_hand));
    }
    Ok(short)
}

/// Whether goods of this product ever came to a company from outside or left
/// it: from a supplier, to a customer, into work or out of it.
async fn deals_in(handle: &Handle, product: &str, of: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "RETURN array::len(SELECT VALUE id FROM stock_move
                 WHERE product = type::record('product', $product)
                   AND (company ?? type::record('company', 'the'))
                       = type::record('company', $company)
                   AND location.kind IN ['supplier', 'customer', 'production']
                   AND owner = NONE {READ_AND} LIMIT 1) > 0"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("product", product.to_string()))
        .bind(("company", of.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<bool> = found.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// The days a product fell low, one for each company short of it: the first
/// company's in `low_since`, where a workspace's one day was kept before.
async fn keep_days(
    handle: &Handle,
    product: &str,
    mut since: BTreeMap<String, String>,
) -> Result<()> {
    let first = since.remove(DEFAULT_COMPANY);
    handle
        .guarded(
            "UPDATE type::record('stock_item', $product) SET low_since = $first ?? NONE,
                 low_since_in = $others ?? NONE;",
        )
        .bind("product", product)
        .bind("first", first)
        .bind("others", (!since.is_empty()).then_some(since))
        .run()
        .await?;
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ById {
    id: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.levels",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Per product: on hand, held for orders, free, and its reorder point. For low stock (qty below 5), ask report.run over the stock source with filter qty lt 5",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if input["tracking"] == true {
                        return xlarge_module_products::published::tracking_fields(ctx.handle())
                            .await;
                    }
                    let product = match input["sku"].as_str() {
                        Some(sku) => {
                            Some(crate::actions::product_named(ctx.handle(), sku).await?.id)
                        }
                        None => None,
                    };
                    let today = ctx.today().to_string();
                    out(&levels(ctx.handle(), product.as_deref(), &today).await?)
                })
            },
        },
        ActionDef {
            name: "stock.product_stock",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One product's level and what stock keeps for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    let today = ctx.today().to_string();
                    out(&of_product(ctx.handle(), &at.id, &today).await?)
                })
            },
        },
        ActionDef {
            name: "stock.tell_low",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Tell the managers of every product at or below its reorder point",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    // A comparison that fails is the job's error, after the
                    // managers were told what is low.
                    let rebuilt = crate::worth::checkpoint::check(&ctx).await;
                    let told = tell_low(ctx.handle(), &ctx.today().to_string()).await?;
                    out(&serde_json::json!({ "rebuilt": rebuilt?, "told": told }))
                })
            },
        },
        ActionDef {
            name: "stock.set_product_stock",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set what stock keeps for a product: its reorder point and chemical identity",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SettingItem = xlarge_platform::wire::read(input)?;
                    let today = ctx.today().to_string();
                    ctx.remember(&of_product(ctx.handle(), &input.id, &today).await?);
                    out(&set_item(ctx.handle(), input, &today).await?)
                })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::db::{Db, TenantId};

    async fn plans(handle: &Handle, one: bool, full: bool) -> Result<String> {
        let queries = level_queries(one, full);
        let mut statements = queries.split(';').filter(|s| !s.trim().is_empty());
        let mut sql = statements.next().unwrap().to_string();
        for select in statements {
            sql.push_str(&format!("; EXPLAIN {select}"));
        }
        let mut answer = handle
            .conn()
            .query(sql)
            .bind(("product", one.then_some("sample")))
            .bind(("xl_open", true))
            .bind(("xl_companies", Vec::<String>::new()))
            .await?
            .check()?;
        let mut plans = String::new();
        for i in 1..answer.num_statements() {
            let plan: Option<String> = answer.take(i)?;
            plans.push_str(&plan.unwrap());
        }
        Ok(plans)
    }

    #[tokio::test]
    async fn one_product_uses_its_indexes_and_the_list_reads_shelves_once() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        crate::migrate(&handle).await?;
        for full in [true, false] {
            let one = plans(&handle, true, full).await?;
            assert!(!one.contains("TableScan"), "{one}");
            assert!(one.contains("stock_on_hand_product"), "{one}");
            assert_eq!(one.contains("stock_reservation_product"), full, "{one}");
            let list = plans(&handle, false, full).await?;
            assert_eq!(list.matches("table: stock_on_hand,").count(), 1, "{list}");
            assert_eq!(list.contains("transit"), full, "{list}");
            assert_eq!(list.contains("stock_reservation"), full, "{list}");
        }
        Ok(())
    }
}
