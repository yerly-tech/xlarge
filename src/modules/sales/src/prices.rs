//! Sales prices (spec 178, A27; spec 191, round 3).
//!
//! A rule names a customer, a customer group, a minimum quantity and a date
//! range, and a price: a fixed amount, or a percent of the list price or of
//! the unit cost. The result is whole minor units of the workspace's own
//! currency. A minimum margin, stored in hundredths, is a
//! floor under that price when the cost is known. A rule may also name a
//! price list. No price list means the default list.
//!
//! The most specific price wins. A rule written for this customer is first.
//! Then the price list the customer's partner level brings, which replaces
//! the default list and does not fall through when nothing on it matches.
//! Then the default list, for a customer with no level. Then the caller uses
//! the product's list price. Inside one list, the first rule in the user's
//! order wins: the sequence number, lowest first, and the same sequence
//! breaks the tie by id. A rule that only names a customer group is not the
//! customer's own rule.

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{ids, wire};

use crate::actions::{self, Item};
use crate::cost;

const FIELDS: &str = "record::id(id) AS id, sequence, \
     IF product = NONE THEN NONE ELSE record::id(product) END AS product, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner_tag = NONE THEN NONE ELSE record::id(partner_tag) END AS partner_tag, \
     IF price_list = NONE THEN NONE ELSE record::id(price_list) END AS price_list, \
     min_qty, valid_from, valid_to, basis, amount, min_margin_kurus, archived, version";

const BASIS: [&str; 3] = ["fixed", "list", "cost"];

/// What a sale asks the list. Money is already in minor units. No cost and no
/// list price are unknown, never zero.
#[derive(Clone)]
struct Ask<'a> {
    product: &'a str,
    partner: Option<&'a str>,
    tags: &'a [String],
    qty: Decimal,
    day: &'a str,
    list_kurus: Option<i64>,
    cost_kurus: Option<i64>,
    /// How many places the workspace's own currency has.
    places: u32,
}

/// One rule, as the choice reads it. Archived rules are not offered.
#[derive(Clone)]
struct Candidate {
    id: String,
    sequence: i64,
    product: Option<String>,
    partner: Option<String>,
    partner_tag: Option<String>,
    price_list: Option<String>,
    min_qty: Decimal,
    valid_from: Option<String>,
    valid_to: Option<String>,
    basis: String,
    amount: Decimal,
    min_margin_kurus: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Stored {
    id: String,
    sequence: i64,
    product: Option<String>,
    partner: Option<String>,
    partner_tag: Option<String>,
    price_list: Option<String>,
    min_qty: Decimal,
    valid_from: Option<String>,
    valid_to: Option<String>,
    basis: String,
    amount: Decimal,
    min_margin_kurus: Option<i64>,
    archived: bool,
    version: i64,
}

/// A price rule as the list shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceRule {
    pub id: String,
    pub sequence: i64,
    pub product: Option<String>,
    pub product_sku: Option<String>,
    pub partner: Option<String>,
    pub partner_name: Option<String>,
    pub partner_tag: Option<String>,
    pub partner_tag_name: Option<String>,
    /// None is the default price list.
    pub price_list: Option<String>,
    pub min_qty: Decimal,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub basis: String,
    pub amount: Decimal,
    pub min_margin_kurus: Option<i64>,
    pub archived: bool,
    pub version: i64,
}

/// A rule saved whole: create when `id` is empty, otherwise replace that rule.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PriceRuleChange {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(deserialize_with = "wire::whole")]
    pub sequence: i64,
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub partner: Option<String>,
    #[serde(default)]
    pub partner_tag: Option<String>,
    /// None keeps the rule on the default price list.
    #[serde(default)]
    pub price_list: Option<String>,
    #[serde(default)]
    pub min_qty: Option<Decimal>,
    #[serde(default)]
    pub valid_from: Option<String>,
    #[serde(default)]
    pub valid_to: Option<String>,
    pub basis: String,
    pub amount: Decimal,
    #[serde(default, deserialize_with = "wire::optional_whole")]
    pub min_margin_kurus: Option<i64>,
    #[serde(default)]
    pub archived: bool,
}

struct Draft {
    sequence: i64,
    product: Option<String>,
    partner: Option<String>,
    partner_tag: Option<String>,
    price_list: Option<String>,
    min_qty: Decimal,
    valid_from: Option<String>,
    valid_to: Option<String>,
    basis: String,
    amount: Decimal,
    min_margin_kurus: Option<i64>,
    archived: bool,
}

fn bare(value: &str, prefix: &str) -> String {
    value.trim().trim_start_matches(prefix).to_string()
}

/// Whole minor units back to the major units of a currency with `places`.
pub fn major_of(minor: i64, places: u32) -> Decimal {
    Decimal::new(minor, places)
}

fn percent_of(base_kurus: i64, percent: Decimal) -> Result<i64> {
    let raw = Decimal::from(base_kurus) * percent / Decimal::from(100);
    let rounded = raw.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    rounded
        .to_i64()
        .ok_or_else(|| AppError::new("formula.overflow"))
}

fn matches(rule: &Candidate, ask: &Ask<'_>) -> bool {
    if rule.product.as_deref().is_some_and(|id| id != ask.product) {
        return false;
    }
    if rule
        .partner
        .as_deref()
        .is_some_and(|id| ask.partner != Some(id))
    {
        return false;
    }
    if rule
        .partner_tag
        .as_deref()
        .is_some_and(|tag| !ask.tags.iter().any(|have| have == tag))
    {
        return false;
    }
    if ask.qty < rule.min_qty {
        return false;
    }
    if rule
        .valid_from
        .as_deref()
        .is_some_and(|from| ask.day < from)
    {
        return false;
    }
    if rule.valid_to.as_deref().is_some_and(|to| ask.day > to) {
        return false;
    }
    true
}

/// The price of one matching rule, or nothing when it cannot be worked out.
///
/// A percent of a missing list price, a percent of an unknown cost, and a
/// minimum margin with an unknown cost are skipped. The next rule is tried.
/// Unknown is never read as zero.
fn price_of(rule: &Candidate, ask: &Ask<'_>) -> Result<Option<i64>> {
    if rule.min_margin_kurus.is_some() && ask.cost_kurus.is_none() {
        return Ok(None);
    }
    let computed = match rule.basis.as_str() {
        "fixed" => cost::kurus_of(rule.amount, ask.places)?,
        "list" => match ask.list_kurus {
            Some(list) => percent_of(list, rule.amount)?,
            None => return Ok(None),
        },
        "cost" => match ask.cost_kurus {
            Some(unit) => percent_of(unit, rule.amount)?,
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let Some(margin) = rule.min_margin_kurus else {
        return Ok(Some(computed));
    };
    let Some(unit) = ask.cost_kurus else {
        return Ok(None);
    };
    let margin = cost::kurus_of(Decimal::new(margin, 2), ask.places)?;
    let floor = unit
        .checked_add(margin)
        .ok_or_else(|| AppError::new("formula.overflow"))?;
    Ok(Some(computed.max(floor)))
}

/// The first rule in sequence order that matches and can be priced.
fn choose(rules: &[Candidate], ask: &Ask<'_>) -> Result<Option<i64>> {
    let mut ordered: Vec<&Candidate> = rules.iter().collect();
    ordered.sort_by(|left, right| {
        left.sequence
            .cmp(&right.sequence)
            .then_with(|| left.id.cmp(&right.id))
    });
    for rule in ordered {
        if !matches(rule, ask) {
            continue;
        }
        if let Some(price) = price_of(rule, ask)? {
            return Ok(Some(price));
        }
    }
    Ok(None)
}

/// The most specific price (spec 191, round 3).
///
/// A rule that names a customer is tried first, even when it also names a
/// list and even when an earlier general rule would have matched. Then, when
/// `level_list` is set, only rules with no customer on that list. No match
/// there does not fall through to the default list. With no level, only rules
/// with no customer and no list. Inside either set, sequence order still wins.
fn specific(rules: &[Candidate], ask: &Ask<'_>, level_list: Option<&str>) -> Result<Option<i64>> {
    let named: Vec<Candidate> = rules
        .iter()
        .filter(|rule| rule.partner.is_some())
        .cloned()
        .collect();
    if let Some(price) = choose(&named, ask)? {
        return Ok(Some(price));
    }
    let general: Vec<Candidate> = rules
        .iter()
        .filter(|rule| rule.partner.is_none())
        .filter(|rule| match level_list {
            Some(list) => rule.price_list.as_deref() == Some(list),
            None => rule.price_list.is_none(),
        })
        .cloned()
        .collect();
    choose(&general, ask)
}

fn candidate_of(row: &Stored) -> Candidate {
    Candidate {
        id: row.id.clone(),
        sequence: row.sequence,
        product: row.product.clone(),
        partner: row.partner.clone(),
        partner_tag: row.partner_tag.clone(),
        price_list: row.price_list.clone(),
        min_qty: row.min_qty,
        valid_from: row.valid_from.clone(),
        valid_to: row.valid_to.clone(),
        basis: row.basis.clone(),
        amount: row.amount,
        min_margin_kurus: row.min_margin_kurus,
    }
}

fn day_of(value: Option<String>, field: &str) -> Result<Option<String>> {
    let Some(text) = wire::tidy(value) else {
        return Ok(None);
    };
    let Ok(date) = chrono::NaiveDate::parse_from_str(&text, "%Y-%m-%d") else {
        return Err(AppError::new("sales.price_rule_day").on_field(field));
    };
    Ok(Some(date.to_string()))
}

fn amount_of(amount: Decimal) -> Result<Decimal> {
    if amount < Decimal::ZERO || amount > Decimal::from(1_000_000_000_000_i64) {
        return Err(AppError::new("sales.price_rule_amount").on_field("amount"));
    }
    Ok(amount)
}

async fn draft_of(ctx: &Ctx, input: &PriceRuleChange) -> Result<Draft> {
    let handle = ctx.handle();
    if input.sequence < 0 {
        return Err(AppError::new("sales.price_rule_sequence").on_field("sequence"));
    }
    let basis = input.basis.trim().to_string();
    if !BASIS.contains(&basis.as_str()) {
        return Err(AppError::new("sales.price_rule_basis").on_field("basis"));
    }
    let amount = amount_of(input.amount)?;
    let min_qty = match input.min_qty {
        Some(qty) if qty > Decimal::ZERO => qty,
        Some(_) => return Err(AppError::new("sales.price_rule_qty").on_field("min_qty")),
        None => Decimal::ONE,
    };
    if input.min_margin_kurus.is_some_and(|margin| margin < 0) {
        return Err(AppError::new("sales.price_rule_margin").on_field("min_margin_kurus"));
    }
    let valid_from = day_of(input.valid_from.clone(), "valid_from")?;
    let valid_to = day_of(input.valid_to.clone(), "valid_to")?;
    if valid_from
        .as_deref()
        .is_some_and(|from| valid_to.as_deref().is_some_and(|to| to < from))
    {
        return Err(AppError::new("sales.price_rule_range").on_field("valid_to"));
    }
    let product = match wire::tidy(input.product.clone()) {
        Some(named) => {
            let named = bare(&named, "product:");
            let found = match xlarge_module_products::published::by_sku(handle, &named).await? {
                Some(found) => Some(found),
                None => xlarge_module_products::published::by_id(handle, &named).await?,
            };
            let found = found.ok_or_else(|| {
                AppError::not_found("sales.no_such_product")
                    .with("product", &named)
                    .on_field("product")
            })?;
            Some(found.id)
        }
        None => None,
    };
    let partner = match wire::tidy(input.partner.clone()) {
        Some(named) => Some(actions::customer_named(handle, &bare(&named, "partner:")).await?),
        None => None,
    };
    let partner_tag = match wire::tidy(input.partner_tag.clone()) {
        Some(named) => Some(
            xlarge_module_partners::published::live_tag(handle, &named)
                .await
                .map_err(|err| err.on_field("partner_tag"))?,
        ),
        None => None,
    };
    let price_list = match wire::tidy(input.price_list.clone()) {
        Some(named) => {
            Some(crate::levels::require_list(handle, &bare(&named, "sale_price_list:")).await?)
        }
        None => None,
    };
    Ok(Draft {
        sequence: input.sequence,
        product,
        partner,
        partner_tag,
        price_list,
        min_qty,
        valid_from,
        valid_to,
        basis,
        amount,
        min_margin_kurus: input.min_margin_kurus,
        archived: input.archived,
    })
}

async fn by_id(handle: &Handle, id: &str) -> Result<Vec<Stored>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('sale_price_rule', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn enrich(handle: &Handle, row: Stored) -> Result<PriceRule> {
    let product_sku = match row.product.as_deref() {
        Some(id) => xlarge_module_products::published::by_id(handle, id)
            .await?
            .map(|found| found.sku),
        None => None,
    };
    let partner_name = match row.partner.as_deref() {
        Some(id) => xlarge_module_partners::published::by_id(handle, id)
            .await?
            .map(|found| found.name),
        None => None,
    };
    let names = xlarge_module_partners::published::tag_names(handle).await?;
    let partner_tag_name = row
        .partner_tag
        .as_ref()
        .and_then(|id| names.get(id).cloned());
    Ok(PriceRule {
        id: row.id,
        sequence: row.sequence,
        product: row.product,
        product_sku,
        partner: row.partner,
        partner_name,
        partner_tag: row.partner_tag,
        partner_tag_name,
        price_list: row.price_list,
        min_qty: row.min_qty,
        valid_from: row.valid_from,
        valid_to: row.valid_to,
        basis: row.basis,
        amount: row.amount,
        min_margin_kurus: row.min_margin_kurus,
        archived: row.archived,
        version: row.version,
    })
}

async fn one(handle: &Handle, id: &str) -> Result<PriceRule> {
    let found = by_id(handle, id).await?;
    let row = found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("sales.no_such_price_rule"))?;
    enrich(handle, row).await
}

/// The rules that can still match, in the user's order.
async fn live(handle: &Handle) -> Result<Vec<Candidate>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM sale_price_rule WHERE archived = false ORDER BY sequence, id"
        ))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Stored> = response.take(0).map_err(AppError::from)?;
    Ok(found.iter().map(candidate_of).collect())
}

/// The ruled price for one product, in major units, or nothing when no rule
/// both matches and can be worked out. The caller then uses the catalog.
pub async fn for_sale(
    ctx: &Ctx,
    product: &str,
    partner: Option<&str>,
    qty: Decimal,
    list: Option<Decimal>,
) -> Result<Option<Decimal>> {
    let rules = live(ctx.handle()).await?;
    if rules.is_empty() {
        return Ok(None);
    }
    let partner = partner.map(str::trim).filter(|id| !id.is_empty());
    let tags = match partner {
        Some(id) => xlarge_module_partners::published::tags_of(ctx.handle(), id).await?,
        None => Vec::new(),
    };
    let places = xlarge_platform::money::base_places(ctx, actions::places_of).await?;
    let list_kurus = match list {
        Some(price) => Some(cost::kurus_of(price, places)?),
        None => None,
    };
    let cost_kurus = cost::ask(ctx.handle(), product, places).await?;
    let day = ctx.today().date.to_string();
    let ask = Ask {
        product,
        partner,
        tags: &tags,
        qty,
        day: &day,
        list_kurus,
        cost_kurus,
        places,
    };
    let level_list = match partner {
        Some(id) => crate::levels::list_of(ctx.handle(), id).await?,
        None => None,
    };
    Ok(specific(&rules, &ask, level_list.as_deref())?.map(|price| major_of(price, places)))
}

/// A typed price wins. Otherwise a rule, and otherwise the catalog, and only
/// in the workspace's own currency. A panel and a line of words have no rule.
pub(crate) async fn unit_price(
    ctx: &Ctx,
    typed: Option<Decimal>,
    currency: &str,
    base: &str,
    item: Option<&Item>,
    partner: &str,
    qty: Decimal,
) -> Result<Decimal> {
    if let Some(price) = typed {
        return Ok(price);
    }
    let listed = item.and_then(|item| item.price);
    let extra = item.map(|item| item.price_extra).unwrap_or(0);
    let ruled = match item {
        Some(item) if !item.panel && currency == base => {
            for_sale(ctx, &item.id, Some(partner), qty, listed).await?
        }
        _ => None,
    };
    let price = ruled
        .or(listed.filter(|_| currency == base))
        .ok_or_else(|| AppError::new("sales.price_required").on_field("unit_price"))?;
    // Only the surcharge is money at this point. Unit prices can be sub-cent.
    if extra == 0 {
        return Ok(price);
    }
    let places = actions::places_of(ctx.handle(), base).await?;
    Ok(price + xlarge_platform::money::Rounding::HalfUp.apply(Decimal::new(extra, 2), places))
}

const WRITE: &str = "sequence = $sequence,
     product = IF ($product ?? NONE) = NONE THEN NONE ELSE type::record('product', $product) END,
     partner = IF ($partner ?? NONE) = NONE THEN NONE ELSE type::record('partner', $partner) END,
     partner_tag = IF ($partner_tag ?? NONE) = NONE THEN NONE
                   ELSE type::record('partner_tag', $partner_tag) END,
     price_list = IF ($price_list ?? NONE) = NONE THEN NONE
                  ELSE type::record('sale_price_list', $price_list) END,
     min_qty = $min_qty, valid_from = $valid_from, valid_to = $valid_to,
     basis = $basis, amount = $amount, min_margin_kurus = $min_margin,
     archived = $archived";

fn bind_draft<'a>(
    query: surrealdb::method::Query<'a, surrealdb::engine::any::Any>,
    draft: &'a Draft,
) -> surrealdb::method::Query<'a, surrealdb::engine::any::Any> {
    query
        .bind(("sequence", draft.sequence))
        .bind(("product", draft.product.clone()))
        .bind(("partner", draft.partner.clone()))
        .bind(("partner_tag", draft.partner_tag.clone()))
        .bind(("price_list", draft.price_list.clone()))
        .bind(("min_qty", draft.min_qty))
        .bind(("valid_from", draft.valid_from.clone()))
        .bind(("valid_to", draft.valid_to.clone()))
        .bind(("basis", draft.basis.clone()))
        .bind(("amount", draft.amount))
        .bind(("min_margin", draft.min_margin_kurus))
        .bind(("archived", draft.archived))
}

pub async fn list(ctx: &Ctx, page: Page) -> Result<Listing<PriceRule>> {
    let handle = ctx.handle();
    let listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "sale_price_rule",
            fields: FIELDS,
            order_by: "sequence",
            sort_key: xlarge_platform::page::SortKey::Number,
            newest_first: false,
            filter: &[],
        },
        &page,
        page.query_binds(),
        |row: &Stored| Cursor::at(row.sequence.to_string(), row.id.clone()),
    )
    .await?;
    let mut rows = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        rows.push(enrich(handle, row).await?);
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

pub async fn set(ctx: &Ctx, input: PriceRuleChange) -> Result<PriceRule> {
    let handle = ctx.handle();
    let draft = draft_of(ctx, &input).await?;
    let id = wire::tidy(input.id.clone());
    let id = match id {
        None => {
            let id = ids::new_id();
            bind_draft(
                handle
                    .conn()
                    .query(format!(
                        "CREATE type::record('sale_price_rule', $id) SET {WRITE}"
                    ))
                    .bind(("id", id.clone())),
                &draft,
            )
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
            id
        }
        Some(id) => {
            let version = input
                .version
                .ok_or_else(|| AppError::new("field.required").on_field("version"))?;
            let current = by_id(handle, &id).await?;
            if current.is_empty() {
                return Err(AppError::not_found("sales.no_such_price_rule").on_field("id"));
            }
            let mut response = bind_draft(
                handle
                    .conn()
                    .query(format!(
                        "UPDATE type::record('sale_price_rule', $id) SET {WRITE},
                             version = version + 1
                         WHERE version = $version
                         RETURN VALUE record::id(id)"
                    ))
                    .bind(("id", id.clone()))
                    .bind(("version", version)),
                &draft,
            )
            .await
            .map_err(AppError::from)?;
            let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
            actions::moved(&changed)?;
            id
        }
    };
    one(handle, &id).await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.price_rules",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Price rules, earliest in the user's order first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = wire::read(input)?;
                    actions::out(list(&ctx, page).await?)
                })
            },
        },
        ActionDef {
            name: "sales.set_price_rule",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save a price rule. A rule for this customer wins, then their level's list, then the default list",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PriceRuleChange = wire::read(input)?;
                    actions::out(set(&ctx, input).await?)
                })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    fn rule(id: &str, sequence: i64, basis: &str, amount: &str) -> Candidate {
        Candidate {
            id: id.into(),
            sequence,
            product: None,
            partner: None,
            partner_tag: None,
            price_list: None,
            min_qty: Decimal::ONE,
            valid_from: None,
            valid_to: None,
            basis: basis.into(),
            amount: d(amount),
            min_margin_kurus: None,
        }
    }

    fn ask<'a>(product: &'a str, tags: &'a [String]) -> Ask<'a> {
        Ask {
            product,
            partner: None,
            tags,
            qty: Decimal::ONE,
            day: "2026-09-30",
            list_kurus: Some(10_000),
            cost_kurus: Some(100),
            places: 2,
        }
    }

    fn priced(rules: &[Candidate], ask: &Ask<'_>) -> Option<i64> {
        choose(rules, ask).expect("the price fits")
    }

    fn offered(rules: &[Candidate], ask: &Ask<'_>, level_list: Option<&str>) -> Option<i64> {
        specific(rules, ask, level_list).expect("the price fits")
    }

    #[test]
    fn inside_one_list_the_earlier_rule_still_wins() {
        let general = rule("a", 1, "fixed", "10");
        let mut later = rule("b", 2, "fixed", "7");
        later.partner = Some("deniz".into());
        let mut ask = ask("visit", &[]);
        ask.partner = Some("deniz");
        assert_eq!(priced(&[later, general], &ask), Some(1_000));
    }

    #[test]
    fn a_customer_rule_beats_an_earlier_general_rule() {
        let general = rule("a", 1, "fixed", "10");
        let mut customer = rule("b", 2, "fixed", "7");
        customer.partner = Some("deniz".into());
        let mut ask = ask("visit", &[]);
        ask.partner = Some("deniz");
        assert_eq!(offered(&[customer, general], &ask, None), Some(700));
    }

    #[test]
    fn a_partner_level_replaces_the_default_list_and_does_not_fall_through() {
        let mut fallback = rule("default", 1, "fixed", "10");
        fallback.price_list = None;
        let mut level = rule("level", 5, "fixed", "7");
        level.price_list = Some("gold".into());
        let mut other = rule("other", 1, "fixed", "1");
        other.price_list = Some("gold".into());
        other.product = Some("other".into());
        let mut ask = ask("visit", &[]);
        ask.partner = Some("deniz");
        assert_eq!(
            offered(
                &[fallback.clone(), level.clone(), other.clone()],
                &ask,
                Some("gold")
            ),
            Some(700)
        );
        assert_eq!(
            offered(&[fallback.clone(), other.clone()], &ask, Some("gold")),
            None
        );
        assert_eq!(offered(&[fallback, level, other], &ask, None), Some(1_000));
    }

    #[test]
    fn a_customer_rule_beats_the_level_list_and_quantity_stays_in_sequence() {
        let mut customer = rule("named", 9, "fixed", "4");
        customer.partner = Some("deniz".into());
        customer.price_list = Some("gold".into());
        let mut bulk = rule("bulk", 1, "fixed", "2");
        bulk.price_list = Some("gold".into());
        bulk.min_qty = d("5");
        let mut each = rule("each", 2, "fixed", "7");
        each.price_list = Some("gold".into());
        let mut tagged = rule("tag", 1, "fixed", "1");
        tagged.partner_tag = Some("shops".into());
        let tags = vec!["shops".into()];
        let mut ask = ask("visit", &tags);
        ask.partner = Some("deniz");
        assert_eq!(
            offered(
                &[customer.clone(), bulk.clone(), each.clone(), tagged.clone()],
                &ask,
                Some("gold")
            ),
            Some(400)
        );
        let open = vec![bulk.clone(), each.clone(), tagged];
        assert_eq!(offered(&open, &ask, Some("gold")), Some(700));
        ask.qty = d("5");
        assert_eq!(offered(&[bulk, each], &ask, Some("gold")), Some(200));
    }

    #[test]
    fn the_same_sequence_breaks_the_tie_by_id() {
        let low = rule("a", 5, "fixed", "3");
        let high = rule("b", 5, "fixed", "4");
        assert_eq!(priced(&[high, low], &ask("visit", &[])), Some(300));
    }

    #[test]
    fn quantity_and_dates_are_inclusive_and_a_group_is_and_with_the_customer() {
        let mut qty = rule("qty", 1, "fixed", "2");
        qty.min_qty = d("5");
        let mut dated = rule("day", 2, "fixed", "3");
        dated.valid_from = Some("2026-09-30".into());
        dated.valid_to = Some("2026-09-30".into());
        let mut both = rule("both", 3, "fixed", "4");
        both.partner = Some("deniz".into());
        both.partner_tag = Some("shops".into());
        let tags = vec!["shops".into()];
        let mut ask = ask("visit", &tags);
        ask.partner = Some("deniz");
        ask.qty = d("4");
        assert_eq!(
            priced(&[qty.clone(), dated.clone(), both.clone()], &ask),
            Some(300)
        );
        ask.qty = d("5");
        ask.day = "2026-09-29";
        assert_eq!(
            priced(&[qty.clone(), dated.clone(), both.clone()], &ask),
            Some(200)
        );
        ask.day = "2026-10-01";
        ask.qty = Decimal::ONE;
        assert_eq!(priced(&[qty, dated, both], &ask), Some(400));
        let mut stranger = ask.clone();
        stranger.partner = Some("other");
        assert_eq!(
            priced(&[rule("open", 9, "fixed", "9")], &stranger),
            Some(900)
        );
        let mut closed = rule("closed", 1, "fixed", "1");
        closed.partner = Some("deniz".into());
        closed.partner_tag = Some("shops".into());
        let mut missing = ask.clone();
        missing.tags = &[];
        assert_eq!(priced(&[closed], &missing), None);
    }

    #[test]
    fn a_percent_rounds_half_up_to_a_whole_kurus_and_the_margin_is_a_floor() {
        let mut list = rule("list", 1, "list", "33.33");
        let mut ask = ask("visit", &[]);
        ask.list_kurus = Some(1_000);
        assert_eq!(priced(&[list.clone()], &ask), Some(333));
        list.amount = d("50");
        ask.list_kurus = Some(1);
        assert_eq!(priced(&[list], &ask), Some(1));
        let cost_rule = rule("cost", 1, "cost", "150");
        ask.cost_kurus = Some(1);
        assert_eq!(priced(&[cost_rule], &ask), Some(2));
        let mut floor = rule("floor", 1, "fixed", "1.50");
        floor.min_margin_kurus = Some(80);
        ask.cost_kurus = Some(100);
        assert_eq!(priced(&[floor.clone()], &ask), Some(180));
        floor.min_margin_kurus = None;
        assert_eq!(priced(&[floor], &ask), Some(150));
    }

    #[test]
    fn an_unknown_cost_skips_the_rule_and_is_never_zero() {
        let mut on_cost = rule("cost", 1, "cost", "100");
        let next = rule("next", 2, "fixed", "5");
        let mut ask = ask("visit", &[]);
        ask.cost_kurus = None;
        assert_eq!(priced(&[on_cost.clone(), next.clone()], &ask), Some(500));
        on_cost.basis = "fixed".into();
        on_cost.amount = d("1");
        on_cost.min_margin_kurus = Some(80);
        assert_eq!(priced(&[on_cost, next], &ask), Some(500));
        let mut percent = rule("list", 1, "list", "50");
        ask.list_kurus = None;
        ask.cost_kurus = Some(100);
        assert_eq!(
            priced(&[percent.clone(), rule("next", 2, "fixed", "5")], &ask),
            Some(500)
        );
        percent.product = Some("other".into());
        assert_eq!(priced(&[percent], &ask), None);
    }
}
