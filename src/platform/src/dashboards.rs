//! A dashboard one person builds from cards (spec 178).
//!
//! A card is a number, a chart, a list, or a formula. A list card reads a
//! list the person may already read: the rows come from that list's own
//! action, so its permission still applies and nothing here is a query. A
//! formula card asks `BALANCE`, `DEBIT` or `CREDIT` through the account
//! figures port and then the pure engine (ADR 0020, ADR 0050). The ready
//! dashboards are not rows: the server names them, because this crate knows
//! no module by name.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::registry::{self, ActionDef, ActionKind};

const FIELDS: &str = "record::id(id) AS id, user, name, spec, version";

/// How many cards one dashboard may hold.
const MOST_CARDS: usize = 12;

/// How many columns a list card may name, and how many rows it shows.
const MOST_COLUMNS: usize = 8;
const LIST_ROWS: usize = 8;

/// A card the build ships. The server owns the slice; this crate only draws it.
#[derive(Clone, Copy)]
pub struct Card {
    pub kind: &'static str,
    pub title: &'static str,
    pub action: &'static str,
    pub measure: &'static str,
    pub by: &'static str,
    pub columns: &'static [&'static str],
    pub format: &'static str,
}

/// One ready dashboard. `key` is the id after `ready:`.
#[derive(Clone, Copy)]
pub struct Ready {
    pub key: &'static str,
    pub name: &'static str,
    pub cards: &'static [Card],
}

static READY: OnceLock<&'static [Ready]> = OnceLock::new();

fn ready() -> &'static [Ready] {
    READY.get().copied().unwrap_or(&[])
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue, Default)]
#[serde(rename_all = "camelCase")]
pub struct Spec {
    #[serde(default)]
    pub cards: Vec<Kept>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub kind: String,
    pub title: String,
    pub action: String,
    pub measure: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub format: String,
    /// Set on a formula card. Empty on every other kind.
    #[serde(default)]
    pub formula: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct Saved {
    id: String,
    user: String,
    name: String,
    spec: Spec,
    version: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Show {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saving {
    name: String,
    cards: Vec<Kept>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct At {
    id: String,
    version: i64,
}

struct Drawn<'a> {
    kind: &'a str,
    title: &'a str,
    action: &'a str,
    measure: &'a str,
    by: &'a str,
    columns: &'a [String],
    format: String,
    formula: &'a str,
}

pub fn definitions(given: &'static [Ready]) -> Vec<ActionDef> {
    let _ = READY.set(given);
    vec![
        ActionDef {
            name: "dashboards.list",
            permission: "dashboards.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "This person's dashboards, and the ones the product ships",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { list(&ctx, input).await }),
        },
        ActionDef {
            name: "dashboards.show",
            permission: "dashboards.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One dashboard, its cards drawn from lists this person may read",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { show(&ctx, input).await }),
        },
        ActionDef {
            name: "dashboards.save",
            permission: "dashboards.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep a dashboard of cards for this person",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { save(&ctx, input).await }),
        },
        ActionDef {
            name: "dashboards.drop",
            permission: "dashboards.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Remove a dashboard this person saved",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { drop_one(&ctx, input).await }),
        },
    ]
}

fn out(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

async fn list(ctx: &Ctx, input: Value) -> Result<Value> {
    let page: crate::page::Page = crate::wire::read(input)?;
    let mut rows = Vec::new();
    for board in ready() {
        rows.push(serde_json::json!({
            "id": format!("ready:{}", board.key),
            "name": board.name,
            "ready": true,
            "version": 1,
        }));
    }
    let saved: Vec<Saved> = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM saved_dashboard WHERE user = $user ORDER BY name"
        ))
        .bind(("user", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    for one in saved {
        rows.push(serde_json::json!({
            "id": one.id,
            "name": one.name,
            "ready": false,
            "version": one.version,
        }));
    }
    if let Some(word) = page.searched() {
        let folded = crate::import::fold(word);
        rows.retain(|row| {
            row.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| crate::import::fold(name).contains(folded.as_str()))
        });
    }
    out(&crate::page::Listing::of_all(rows, &page))
}

async fn show(ctx: &Ctx, input: Value) -> Result<Value> {
    let asked: Show = crate::wire::read(input)?;
    if let Some(key) = asked.id.strip_prefix("ready:") {
        let Some(board) = ready().iter().find(|board| board.key == key) else {
            return Err(AppError::not_found("dashboards.no_such"));
        };
        let owned: Vec<Kept> = board
            .cards
            .iter()
            .map(|card| Kept {
                kind: card.kind.to_string(),
                title: card.title.to_string(),
                action: card.action.to_string(),
                measure: card.measure.to_string(),
                by: card.by.to_string(),
                columns: card
                    .columns
                    .iter()
                    .map(|column| (*column).to_string())
                    .collect(),
                format: card.format.to_string(),
                formula: String::new(),
            })
            .collect();
        return drawn(ctx, &asked.id, board.name, true, 1, &owned).await;
    }
    let found = one(ctx, &asked.id).await?;
    if found.user != ctx.principal().user {
        return Err(AppError::forbidden("dashboards.not_yours"));
    }
    drawn(
        ctx,
        &found.id,
        &found.name,
        false,
        found.version,
        &found.spec.cards,
    )
    .await
}

async fn drawn(
    ctx: &Ctx,
    id: &str,
    name: &str,
    ready_board: bool,
    version: i64,
    cards: &[Kept],
) -> Result<Value> {
    let registry = registry::calling().ok_or_else(|| AppError::internal("views.not_a_list"))?;
    let mut drawn_cards = Vec::with_capacity(cards.len());
    for card in cards {
        let columns = card.columns.clone();
        let one = Drawn {
            kind: &card.kind,
            title: &card.title,
            action: &card.action,
            measure: &card.measure,
            by: &card.by,
            columns: &columns,
            format: figure(&card.format, &card.measure),
            formula: &card.formula,
        };
        drawn_cards.push(draw_card(ctx, &registry, &one).await?);
    }
    Ok(serde_json::json!({
        "id": id,
        "name": name,
        "ready": ready_board,
        "version": version,
        "cards": drawn_cards,
    }))
}

async fn save(ctx: &Ctx, input: Value) -> Result<Value> {
    let asked: Saving = crate::wire::read(input)?;
    let name = name_ok(&asked.name)?;
    let cards = cards_ok(&asked.cards)?;
    let registry = registry::calling().ok_or_else(|| AppError::internal("views.not_a_list"))?;
    for card in &cards {
        if card.kind == "formula" {
            continue;
        }
        // A card the person may not read is refused before the list runs.
        list_ok(&registry, &card.action)?;
        registry.authorize(ctx, &card.action)?;
    }
    if taken(ctx, &name).await? {
        return Err(AppError::new("dashboards.taken").on_field("name"));
    }
    let spec = Spec { cards };
    let id = crate::ids::new_id();
    let saved: Option<Saved> = ctx
        .handle()
        .conn()
        .query(format!(
            "CREATE type::record('saved_dashboard', $id) SET
                 user = $user, name = $name, spec = $spec, version = 1
             RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("user", ctx.principal().user.clone()))
        .bind(("name", name))
        .bind(("spec", spec))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let saved = saved.ok_or_else(|| AppError::internal("dashboards.not_made"))?;
    out(&saved)
}

async fn drop_one(ctx: &Ctx, input: Value) -> Result<Value> {
    let asked: At = crate::wire::read(input)?;
    if asked.id.starts_with("ready:") {
        return Err(AppError::forbidden("dashboards.ready_kept"));
    }
    let found = one(ctx, &asked.id).await?;
    if found.user != ctx.principal().user {
        return Err(AppError::forbidden("dashboards.not_yours"));
    }
    if found.version != asked.version {
        // `db.conflict` is rewritten to `db.busy` on the way out of a write.
        // A version the person read is this module's own stale.
        return Err(AppError::conflict("dashboards.stale").on_field("version"));
    }
    ctx.handle()
        .conn()
        .query(
            "LET $gone = (DELETE type::record('saved_dashboard', $id)
                 WHERE user = $user AND version = $version RETURN BEFORE);
             IF array::len($gone) = 0 { THROW '{\"code\":\"dashboards.no_such\"}' };",
        )
        .bind(("id", asked.id))
        .bind(("user", ctx.principal().user.clone()))
        .bind(("version", asked.version))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    out(&found)
}

async fn one(ctx: &Ctx, id: &str) -> Result<Saved> {
    let saved: Option<Saved> = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('saved_dashboard', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    saved.ok_or_else(|| AppError::not_found("dashboards.no_such"))
}

async fn taken(ctx: &Ctx, name: &str) -> Result<bool> {
    let ids: Vec<String> = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM saved_dashboard
             WHERE user = $user AND name = $name LIMIT 1",
        )
        .bind(("user", ctx.principal().user.clone()))
        .bind(("name", name.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(!ids.is_empty())
}

fn name_ok(name: &str) -> Result<String> {
    let name = name.trim();
    let length = name.chars().count();
    if (1..=80).contains(&length) {
        Ok(name.to_string())
    } else {
        Err(AppError::new("dashboards.bad_name").on_field("name"))
    }
}

fn cards_ok(cards: &[Kept]) -> Result<Vec<Kept>> {
    if cards.is_empty() {
        return Err(AppError::new("dashboards.bad_card").on_field("cards"));
    }
    if cards.len() > MOST_CARDS {
        return Err(AppError::new("views.too_many").on_field("cards"));
    }
    let mut kept = Vec::with_capacity(cards.len());
    for card in cards {
        if !matches!(card.kind.as_str(), "number" | "chart" | "list" | "formula") {
            return Err(AppError::new("dashboards.bad_card").on_field("kind"));
        }
        let title = card.title.trim();
        if !(1..=80).contains(&title.chars().count()) {
            return Err(AppError::new("dashboards.bad_card").on_field("title"));
        }
        if card.kind == "formula" {
            kept.push(formula_card(card, title)?);
            continue;
        }
        if !measure_ok(&card.measure) {
            return Err(AppError::new("views.bad_field").on_field("measure"));
        }
        if card.kind == "chart" && !crate::arrange::field_name(&card.by) {
            return Err(AppError::new("views.bad_field").on_field("by"));
        }
        if card.kind != "chart" && !card.by.is_empty() && !crate::arrange::field_name(&card.by) {
            return Err(AppError::new("views.bad_field").on_field("by"));
        }
        if card.columns.len() > MOST_COLUMNS {
            return Err(AppError::new("views.too_many").on_field("columns"));
        }
        if card
            .columns
            .iter()
            .any(|column| !crate::arrange::field_name(column))
        {
            return Err(AppError::new("views.bad_field").on_field("columns"));
        }
        let format = figure(&card.format, &card.measure);
        if card.format != format && !card.format.is_empty() {
            return Err(AppError::new("dashboards.bad_card").on_field("format"));
        }
        kept.push(Kept {
            kind: card.kind.clone(),
            title: title.to_string(),
            action: card.action.clone(),
            measure: card.measure.clone(),
            by: card.by.clone(),
            columns: card.columns.clone(),
            format,
            formula: String::new(),
        });
    }
    Ok(kept)
}

/// A formula card names no list. The text is checked here; whether the
/// account exists is asked when the card is drawn.
fn formula_card(card: &Kept, title: &str) -> Result<Kept> {
    let formula = card.formula.trim();
    if formula.is_empty() {
        return Err(AppError::new("dashboards.bad_card").on_field("formula"));
    }
    crate::account_figures::calls_of(formula)?;
    Ok(Kept {
        kind: "formula".to_string(),
        title: title.to_string(),
        action: String::new(),
        measure: "count".to_string(),
        by: String::new(),
        columns: Vec::new(),
        format: "money".to_string(),
        formula: formula.to_string(),
    })
}

fn figure(asked: &str, measure: &str) -> String {
    if asked == "money" || asked == "number" {
        return asked.to_string();
    }
    if measure.starts_with("sum:") {
        "money".to_string()
    } else {
        "number".to_string()
    }
}

fn measure_ok(measure: &str) -> bool {
    measure == "count"
        || measure
            .strip_prefix("sum:")
            .is_some_and(crate::arrange::field_name)
}

fn list_ok(registry: &registry::Registry, action: &str) -> Result<()> {
    if action.starts_with("dashboards.") || action.starts_with("views.") {
        return Err(AppError::new("views.not_a_list").with("action", action));
    }
    crate::arrange::list_action(registry, action)
}

fn withheld(err: &AppError) -> bool {
    err.code == "action.not_allowed" || err.code.starts_with("entitlement.")
}

async fn draw_card(ctx: &Ctx, registry: &registry::Registry, card: &Drawn<'_>) -> Result<Value> {
    if card.kind == "formula" {
        return draw_formula(ctx, card).await;
    }
    let refused = serde_json::json!({
        "kind": card.kind,
        "title": card.title,
        "format": card.format,
        "refused": true,
        "partial": false,
    });
    list_ok(registry, card.action)?;
    if let Err(err) = registry.authorize(ctx, card.action) {
        if withheld(&err) {
            return Ok(refused);
        }
        return Err(err);
    }
    let (rows, partial) =
        match crate::arrange::read_rows(ctx, registry, card.action, Value::Null).await {
            Ok(read) => read,
            Err(err) if withheld(&err) => return Ok(refused),
            Err(err) => return Err(err),
        };
    let places = crate::money::own_places(ctx).await?;
    let mut body = match card.kind {
        "number" => serde_json::json!({
            "value": total(&rows, card.measure, places)?,
        }),
        "chart" => serde_json::json!({
            "points": points(&rows, card.by, card.measure, places)?,
        }),
        "list" => serde_json::json!({
            "columns": card.columns,
            "rows": listed(&rows, card.columns),
        }),
        _ => return Err(AppError::new("dashboards.bad_card").on_field("kind")),
    };
    if let Some(object) = body.as_object_mut() {
        object.insert("kind".into(), Value::String(card.kind.to_string()));
        object.insert("title".into(), Value::String(card.title.to_string()));
        object.insert("format".into(), Value::String(card.format.clone()));
        object.insert("refused".into(), Value::Bool(false));
        object.insert(
            "partial".into(),
            Value::Bool(partial || (card.kind == "list" && rows.len() > LIST_ROWS)),
        );
    }
    Ok(body)
}

/// Whole minor units of the books' currency, or unknown when the books cannot answer. Unknown is not zero.
async fn draw_formula(ctx: &Ctx, card: &Drawn<'_>) -> Result<Value> {
    let unknown = serde_json::json!({
        "kind": card.kind,
        "title": card.title,
        "format": "money",
        "refused": false,
        "partial": false,
        "unknown": true,
    });
    match crate::account_figures::evaluate_tile(ctx, card.formula).await {
        Ok(value) => Ok(serde_json::json!({
            "kind": card.kind,
            "title": card.title,
            "format": "money",
            "refused": false,
            "partial": false,
            "unknown": false,
            "value": value,
        })),
        Err(err) if err.code.starts_with("figures.") => Ok(unknown),
        Err(err) => Err(err),
    }
}

fn total(rows: &[Value], measure: &str, places: u32) -> Result<i64> {
    if measure == "count" {
        return i64::try_from(rows.len()).map_err(|_| AppError::new("views.bad_amount"));
    }
    let Some(field) = measure.strip_prefix("sum:") else {
        return Err(AppError::new("views.bad_field").on_field("measure"));
    };
    let groups = crate::arrange::fold(rows, &[], &[field.to_string()], places)?;
    if groups.is_empty() {
        return Ok(0);
    }
    whole(&groups[0]["sums"][field])
}

fn points(rows: &[Value], by: &str, measure: &str, places: u32) -> Result<Vec<Value>> {
    let sum = measure.strip_prefix("sum:");
    let money: Vec<String> = sum.map(|field| vec![field.to_string()]).unwrap_or_default();
    let groups = crate::arrange::fold(rows, &[by.to_string()], &money, places)?;
    let mut points = Vec::with_capacity(groups.len());
    for group in groups {
        let label = group
            .get("values")
            .and_then(Value::as_array)
            .and_then(|values| values.first())
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let value = match sum {
            None => group
                .get("count")
                .and_then(Value::as_i64)
                .ok_or_else(|| AppError::new("views.bad_amount"))?,
            Some(field) => whole(&group["sums"][field])?,
        };
        points.push(serde_json::json!({ "label": label, "value": value }));
    }
    Ok(points)
}

fn whole(value: &Value) -> Result<i64> {
    value
        .as_str()
        .unwrap_or("0")
        .parse::<i64>()
        .map_err(|_| AppError::new("views.bad_amount"))
}

fn listed(rows: &[Value], columns: &[String]) -> Vec<Value> {
    rows.iter()
        .take(LIST_ROWS)
        .map(|row| {
            if columns.is_empty() {
                return row.clone();
            }
            let mut object = Map::new();
            for column in columns {
                if let Some(value) = row.get(column) {
                    object.insert(column.clone(), value.clone());
                }
            }
            Value::Object(object)
        })
        .collect()
}
