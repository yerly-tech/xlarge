//! A combo: groups a sale chooses from (spec 178, A25).
//!
//! A group says "one drink of these" — `pick` products, one unless told
//! otherwise. Saving a combo replaces the groups the product had. A sale
//! asks [`chosen`] for the products, in group order, and spreads the combo's
//! price over those lines with [`spread`]: equal whole kuruş, the remainder
//! on the last line. This module does not write the sale.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::registry::{ActionDef, ActionKind};

/// Whole kuruş shared across `lines`, the remainder on the last.
///
/// `1000` across three lines is `333`, `333`, `334`. Nothing to share across,
/// or a price below zero, is refused. Zero is a free combo and splits as zeros.
pub fn spread(total_kurus: i64, lines: usize) -> Result<Vec<i64>> {
    if lines == 0 {
        return Err(AppError::new("products.combo_empty").on_field("choices"));
    }
    if total_kurus < 0 {
        return Err(AppError::new("products.combo_price").on_field("amount"));
    }
    let count = i64::try_from(lines).map_err(|_| AppError::new("products.combo_empty"))?;
    let share = total_kurus / count;
    let mut out = vec![share; lines];
    let last = lines - 1;
    out[last] = total_kurus - share * (count - 1);
    Ok(out)
}

/// A combo as a screen reads it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Combo {
    pub product: String,
    pub groups: Vec<ComboGroup>,
}

/// One group, in the order it was saved, and the products a person may pick.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComboGroup {
    pub id: String,
    pub name: String,
    pub pick: i64,
    pub products: Vec<String>,
}

/// A combo saved whole. An empty `groups` clears it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComboDraft {
    pub product: String,
    pub version: i64,
    #[serde(default)]
    pub groups: Vec<GroupDraft>,
}

/// One group being saved. `pick` left out means one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupDraft {
    pub name: String,
    #[serde(default)]
    pub pick: Option<i64>,
    pub products: Vec<String>,
}

/// Which combo to read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComboAsk {
    pub product: String,
}

/// What a sale picked from one group.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComboPick {
    pub group: String,
    pub products: Vec<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct IdRow {
    id: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct GroupRow {
    id: String,
    name: String,
    pick: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ChoiceRow {
    group: String,
    product: String,
    sequence: i64,
}

struct SavedGroup {
    id: String,
    name: String,
    pick: i64,
    sequence: i64,
    products: Vec<SavedChoice>,
}

struct SavedChoice {
    id: String,
    product: String,
    sequence: i64,
}

fn bare(value: &str, prefix: &str) -> String {
    value.trim().trim_start_matches(prefix).to_string()
}

fn group_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        Err(AppError::new("products.combo_name").on_field("name"))
    } else {
        Ok(name.to_string())
    }
}

async fn product_of(handle: &Handle, id: &str) -> Result<String> {
    let id = bare(id, "product:");
    if id.is_empty() {
        return Err(AppError::not_found("products.not_found").on_field("product"));
    }
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id FROM type::record('product', $id)")
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<IdRow> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .map(|row| row.id)
        .ok_or_else(|| AppError::not_found("products.not_found").on_field("product"))
}

/// The groups on a product, in the order they were saved. None yet is an
/// empty list, not a missing product: a product that is not here is refused.
pub async fn get(handle: &Handle, product: &str) -> Result<Combo> {
    let product = product_of(handle, product).await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, pick
             FROM product_combo_group WHERE product = type::record('product', $id)
             ORDER BY sequence, id",
        )
        .bind(("id", product.clone()))
        .await
        .map_err(AppError::from)?;
    let groups: Vec<GroupRow> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(group) AS group, record::id(product) AS product, sequence
             FROM product_combo_choice WHERE group.product = type::record('product', $id)
             ORDER BY sequence, id",
        )
        .bind(("id", product.clone()))
        .await
        .map_err(AppError::from)?;
    let choices: Vec<ChoiceRow> = response.take(0).map_err(AppError::from)?;
    let groups = groups
        .into_iter()
        .map(|group| {
            let mut products: Vec<(i64, String)> = choices
                .iter()
                .filter(|choice| choice.group == group.id)
                .map(|choice| (choice.sequence, choice.product.clone()))
                .collect();
            products.sort_by_key(|(sequence, _)| *sequence);
            ComboGroup {
                id: group.id,
                name: group.name,
                pick: group.pick,
                products: products.into_iter().map(|(_, id)| id).collect(),
            }
        })
        .collect();
    Ok(Combo { product, groups })
}

/// Replace the groups on a product. The product's version must be the one read.
pub async fn set(handle: &Handle, draft: ComboDraft) -> Result<Combo> {
    let product = product_of(handle, &draft.product).await?;
    let mut saved = Vec::with_capacity(draft.groups.len());
    for (at, group) in draft.groups.iter().enumerate() {
        let name = group_name(&group.name)?;
        let mut products = Vec::with_capacity(group.products.len());
        for (nth, choice) in group.products.iter().enumerate() {
            let choice = product_of(handle, choice)
                .await
                .map_err(|err| err.on_field("products").with("product", choice.trim()))?;
            if choice == product
                || products
                    .iter()
                    .any(|kept: &SavedChoice| kept.product == choice)
            {
                return Err(AppError::new("products.combo_choice").on_field("products"));
            }
            products.push(SavedChoice {
                id: ids::new_id(),
                product: choice,
                sequence: i64::try_from(nth).unwrap_or(i64::MAX),
            });
        }
        if products.is_empty() {
            return Err(AppError::new("products.combo_empty").on_field("products"));
        }
        let pick = group.pick.unwrap_or(1);
        let held = i64::try_from(products.len()).unwrap_or(0);
        if pick < 1 || pick > held {
            return Err(AppError::new("products.combo_pick").on_field("pick"));
        }
        saved.push(SavedGroup {
            id: ids::new_id(),
            name,
            pick,
            sequence: i64::try_from(at).unwrap_or(i64::MAX),
            products,
        });
    }
    let payload: Vec<serde_json::Value> = saved
        .iter()
        .map(|group| {
            serde_json::json!({
                "id": group.id,
                "name": group.name,
                "pick": group.pick,
                "sequence": group.sequence,
                "products": group.products.iter().map(|choice| serde_json::json!({
                    "id": choice.id,
                    "product": choice.product,
                    "sequence": choice.sequence,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    // The version and the groups move in one transaction. A refusal — a stale
    // version, or a row the schema will not keep — leaves both as they were.
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('product', $id) SET version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"products.stale\",\"field\":\"version\"}' };
             LET $old = (SELECT VALUE id FROM product_combo_group
                         WHERE product = type::record('product', $id));
             DELETE product_combo_choice WHERE group IN $old;
             DELETE product_combo_group WHERE product = type::record('product', $id);
             FOR $group IN $groups {
                 CREATE type::record('product_combo_group', $group.id) SET
                     product = type::record('product', $id),
                     name = $group.name,
                     pick = <int> $group.pick,
                     sequence = <int> $group.sequence;
                 FOR $choice IN $group.products {
                     CREATE type::record('product_combo_choice', $choice.id) SET
                         group = type::record('product_combo_group', $group.id),
                         product = type::record('product', $choice.product),
                         sequence = <int> $choice.sequence;
                 };
             };",
        )
        .bind("id", product.clone())
        .bind("version", draft.version)
        .bind("groups", payload)
        .run()
        .await?;
    get(handle, &product).await
}

/// The products a sale picked, in group order, then the order they were named.
/// Every group is answered, and each answer is `pick` products from that group.
pub async fn chosen(handle: &Handle, product: &str, picks: &[ComboPick]) -> Result<Vec<String>> {
    let combo = get(handle, product).await?;
    if combo.groups.is_empty() {
        return Err(AppError::not_found("products.no_such_combo").on_field("product"));
    }
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for group in &combo.groups {
        let pick = picks
            .iter()
            .find(|pick| bare(&pick.group, "product_combo_group:") == group.id);
        let Some(pick) = pick else {
            return Err(AppError::new("products.combo_pick").on_field("choices"));
        };
        if seen.iter().any(|id: &String| id == &group.id) {
            return Err(AppError::new("products.combo_group").on_field("group"));
        }
        seen.push(group.id.clone());
        let mut named = Vec::new();
        for product in &pick.products {
            let product = product_of(handle, product).await?;
            if !group.products.iter().any(|choice| choice == &product)
                || named.iter().any(|kept: &String| kept == &product)
            {
                return Err(AppError::new("products.combo_choice").on_field("products"));
            }
            named.push(product);
        }
        let count = i64::try_from(named.len()).unwrap_or(0);
        if count != group.pick {
            return Err(AppError::new("products.combo_pick").on_field("products"));
        }
        out.extend(named);
    }
    if picks.len() != combo.groups.len() {
        return Err(AppError::new("products.combo_group").on_field("group"));
    }
    Ok(out)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "products.combo",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The groups of a combo",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let ask: ComboAsk = xlarge_platform::wire::read(input)?;
                    let combo = get(ctx.handle(), &ask.product).await?;
                    serde_json::to_value(combo).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.set_combo",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Save a combo's groups, replacing the ones it had",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let draft: ComboDraft = xlarge_platform::wire::read(input)?;
                    ctx.remember(&crate::actions::get(ctx.handle(), &draft.product).await?);
                    let combo = set(ctx.handle(), draft).await?;
                    serde_json::to_value(combo).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::spread;

    #[test]
    fn the_remainder_lands_on_the_last_line() {
        assert_eq!(spread(1000, 3).expect("three lines"), vec![333, 333, 334]);
        assert_eq!(spread(1, 3).expect("a kuruş"), vec![0, 0, 1]);
        assert_eq!(spread(0, 2).expect("free"), vec![0, 0]);
        assert_eq!(spread(10, 1).expect("one line"), vec![10]);
        assert_eq!(
            spread(-1, 1).expect_err("below zero").code,
            "products.combo_price"
        );
        assert_eq!(
            spread(10, 0).expect_err("no lines").code,
            "products.combo_empty"
        );
    }
}
