//! Landed costs (spec 178, gap list C, task 15).
//!
//! Freight, customs and insurance arrive on their own invoice after the goods.
//! This module keeps that document, spreads its whole minor currency units amount over the
//! receipt lines it names — equally, by quantity, by weight or by the line's
//! own value — and adds each share to the product's running stock value once.
//! The last line takes the minor currency units that division left over, so the lines always
//! add up to the document to the minor currency units.
//!
//! The books are owed one entry for the document, posted inside the same
//! transaction that moves the value. Where none of a product is left, or less
//! than none, and none is on its way, the goods it was paid for are sold: its
//! share goes on to the cost of sales in the same transaction, and no value
//! stays on goods that are gone.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{read, tidy};
use xlarge_platform::{books, ids};

/// A landed cost document, as its screen reads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Landed {
    pub id: String,
    pub code: String,
    /// The company of the receipts this document spreads over.
    pub company: String,
    /// `freight`, `customs`, `insurance` or `other`.
    pub kind: String,
    /// `equal`, `qty`, `weight` or `value`.
    pub method: String,
    /// The whole document, in whole minor currency units.
    pub amount: i64,
    pub state: String,
    pub day: String,
    pub note: Option<String>,
    pub version: i64,
    pub lines: Vec<LandedLine>,
}

/// One receipt line the document spread over, and its share in whole minor currency units.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LandedLine {
    pub id: String,
    pub position: i64,
    /// The receipt move's id.
    pub move_id: String,
    pub product: String,
    pub qty: Decimal,
    pub weight_kg: Option<Decimal>,
    pub base_value: Decimal,
    pub amount: i64,
}

/// A row of the list: a document, without its lines.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub code: String,
    /// The company of the receipts this document spreads over.
    pub company: String,
    pub kind: String,
    pub method: String,
    pub amount: i64,
    pub state: String,
    pub day: String,
    pub note: Option<String>,
    pub version: i64,
    /// The moment it was written, which the list pages by. Not on the wire.
    #[serde(skip_serializing)]
    pub at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLanded {
    pub code: String,
    pub kind: String,
    pub method: String,
    /// Whole minor currency units.
    pub amount: i64,
    /// The receipt lines it spreads over, by the move's id.
    pub moves: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

/// The move as the document validates it.
#[derive(Debug, Deserialize, SurrealValue)]
struct Named {
    company: String,
    product: String,
    qty: Decimal,
    value: Decimal,
    reason: String,
    kind: String,
    move_value: Option<Decimal>,
    weight_kg: Option<Decimal>,
}

/// Spread `amount` whole minor currency units over `weights`, proportionally, and put what
/// division could not split on the last line. Weights are never negative and
/// their sum is above nought.
pub fn allocate(amount: i64, weights: &[Decimal]) -> Result<Vec<i64>> {
    if amount <= 0 || weights.is_empty() {
        return Err(AppError::new("stock.landed_cost_amount").on_field("amount"));
    }
    let total: Decimal = weights.iter().copied().sum();
    if total <= Decimal::ZERO {
        return Err(AppError::new("stock.landed_cost_weights").on_field("moves"));
    }
    let whole = Decimal::from(amount);
    let mut shares = vec![0i64; weights.len()];
    let mut given = 0i64;
    for (place, weight) in weights.iter().enumerate().take(weights.len() - 1) {
        // Down to the whole minor currency units; the remainder is the last line's.
        let share = xlarge_platform::money::Rounding::Down
            .apply(whole * *weight / total, 0)
            .to_i64()
            .ok_or_else(|| AppError::new("formula.overflow"))?;
        shares[place] = share;
        given += share;
    }
    // The remainder is the last line's, to the minor currency units.
    shares[weights.len() - 1] = amount - given;
    Ok(shares)
}

/// Add a draft landed cost, over the receipt lines it names.
pub async fn add(handle: &Handle, by: &str, today: &str, input: NewLanded) -> Result<Landed> {
    let code = tidy(Some(input.code))
        .ok_or_else(|| AppError::new("stock.landed_cost_code").on_field("code"))?;
    if input.amount <= 0 {
        return Err(AppError::new("stock.landed_cost_amount").on_field("amount"));
    }
    if input.moves.is_empty() {
        return Err(AppError::new("stock.landed_cost_needs_lines").on_field("moves"));
    }
    let mut seen = BTreeMap::new();
    for move_id in &input.moves {
        if seen.insert(move_id.as_str(), true).is_some() {
            return Err(AppError::new("stock.landed_cost_line_twice").on_field("moves"));
        }
    }
    let mut named = Vec::new();
    for move_id in &input.moves {
        let (open, companies) = company::bound(handle);
        let mut response = handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT record::id(company ?? type::record('company', 'the')) AS company,
                        record::id(product) AS product, qty,
                        value ?? 0dec AS value, reason, location.kind AS kind,
                        {{ LET $m = $this.id;
                          (SELECT VALUE value FROM stock_move_cost
                           WHERE move = $m LIMIT 1)[0] }} AS move_value,
                        {{ LET $p = $this.product;
                          (SELECT VALUE weight_kg FROM stock_item
                           WHERE product = $p ORDER BY id LIMIT 1)[0] }} AS weight_kg
                 FROM type::record('stock_move', $move) WHERE {READ_IN};",
            ))
            .bind(("move", move_id.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?;
        let rows: Vec<Named> = response.take(0).map_err(AppError::from)?;
        let row = rows
            .into_iter()
            .next()
            .ok_or_else(|| AppError::not_found("stock.no_such_move").on_field("moves"))?;
        if row.kind != "internal" || row.qty <= Decimal::ZERO || row.reason != "receipt" {
            return Err(AppError::new("stock.landed_cost_not_a_receipt").on_field("moves"));
        }
        let base_value = row.move_value.unwrap_or(row.value);
        if base_value <= Decimal::ZERO {
            return Err(AppError::new("stock.landed_cost_needs_value").on_field("moves"));
        }
        if input.method == "weight" && row.weight_kg.unwrap_or_default() <= Decimal::ZERO {
            return Err(AppError::new("stock.landed_cost_needs_weight").on_field("moves"));
        }
        named.push(Named {
            company: row.company.clone(),
            weight_kg: row.weight_kg,
            product: row.product,
            qty: row.qty,
            value: base_value,
            reason: row.reason,
            kind: row.kind,
            move_value: row.move_value,
        });
    }
    let Some(company) = named.first().map(|row| row.company.clone()) else {
        return Err(AppError::new("stock.landed_cost_needs_lines").on_field("moves"));
    };
    if named.iter().any(|row| row.company != company) {
        return Err(AppError::new("stock.landed_other_company").on_field("moves"));
    }
    // The receipts decide the company. A person who cannot see a receipt
    // never reaches here: that move was already missing.
    let company = company::write_company(handle, Some(&company))?;
    let id = ids::new_id();
    let lines: Vec<(String, i64, String, String, String, Option<String>)> = named
        .iter()
        .enumerate()
        .map(|(place, row)| {
            (
                ids::new_id(),
                i64::try_from(place + 1).unwrap_or(1),
                input.moves[place].clone(),
                row.product.clone(),
                row.qty.to_string(),
                row.weight_kg.map(|weight| weight.to_string()),
            )
        })
        .collect();
    let rows: Vec<serde_json::Value> = lines
        .iter()
        .zip(named.iter())
        .map(|((line, position, mov, product, qty, weight), row)| {
            serde_json::json!({
                "id": line, "position": position, "move": mov, "product": product,
                "qty": qty, "weight": weight, "base": row.value.to_string(),
            })
        })
        .collect();
    handle
        .guarded(
            "CREATE type::record('stock_landed_cost', $id) SET
                 company = type::record('company', $company),
                 code = $code, kind = $kind, method = $method, amount = $amount,
                 state = 'draft', day = $day, note = $note ?? NONE,
                 by = type::record('app_user', $by);
             FOR $row IN $rows {
                 CREATE type::record('stock_landed_cost_line', $row.id) SET
                     landed = type::record('stock_landed_cost', $id),
                     position = <int>$row.position, move = type::record('stock_move', $row.move),
                     product = type::record('product', $row.product),
                     qty = type::decimal($row.qty),
                     weight_kg = IF ($row.weight ?? NONE) = NONE THEN NONE
                                 ELSE type::decimal($row.weight) END,
                     base_value = type::decimal($row.base), amount = 0;
             };",
        )
        .bind("id", id.clone())
        .bind("company", company)
        .bind("code", code)
        .bind("kind", input.kind)
        .bind("method", input.method)
        .bind("amount", input.amount)
        .bind("day", today.to_string())
        .bind("note", tidy(input.note))
        .bind("by", by.to_string())
        .bind("rows", rows)
        .run()
        .await?;
    document(handle, &id).await
}

/// Post a draft: write each share to its line and add it to the product's
/// running value, once, with one entry due to the books.
pub async fn post(ctx: &Ctx, input: At) -> Result<Landed> {
    let handle = ctx.handle();
    let now = document(handle, &input.id).await?;
    if now.state != "draft" {
        return Err(AppError::new("stock.landed_cost_already_posted").on_field("state"));
    }
    if now.version != input.version {
        return Err(AppError::new("stock.landed_cost_stale").on_field("version"));
    }
    let weights: Vec<Decimal> = now
        .lines
        .iter()
        .map(|line| match now.method.as_str() {
            "equal" => Decimal::ONE,
            "qty" => line.qty,
            "weight" => line.weight_kg.unwrap_or_default(),
            _ => line.base_value,
        })
        .collect();
    let places =
        xlarge_platform::money::base_places(ctx, xlarge_module_sales::published::places_of).await?;
    let shares = allocate(now.amount, &weights)?;
    // The lines as they will read, and what each adds to its goods' value.
    let lines: Vec<serde_json::Value> = now
        .lines
        .iter()
        .zip(shares.iter())
        .map(|(line, share)| {
            serde_json::json!({
                "id": line.id, "amount": share, "product": line.product,
                "delta": Decimal::new(*share, places).to_string(),
            })
        })
        .collect();
    let total = Decimal::new(now.amount, places);
    let books_day = ctx.today().to_string();
    let books = books::statement();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $of = type::record('company', $books_company);
             FOR $line IN $lines {{
                 LET $product = type::record('product', $line.product);
                 -- The goods' own row: a size has one of its own.
                 LET $variant = (SELECT VALUE move.variant
                     FROM type::record('stock_landed_cost_line', $line.id))[0];
                 LET $cost_key = record::id($variant ?? $product)
                     + (IF $books_company = 'the' THEN '' ELSE ':' + $books_company END);
                 LET $held = (SELECT VALUE qty FROM type::record('stock_cost', $cost_key)
                     WHERE {READ_IN})[0] ?? 0dec;
                 LET $waiting = IF $held > 0dec THEN 0dec ELSE
                     <decimal>math::sum((SELECT VALUE qty FROM stock_move
                         WHERE product = $product AND variant = $variant AND owner = NONE
                           AND location.kind = 'transit'
                           AND (company ?? type::record('company', 'the')) = $of)) END;
                 -- None left, or less, and none on its way: the goods it was
                 -- paid for are sold, so it goes on to cost of sales.
                 LET $gone = $held <= 0dec AND $held + $waiting <= 0dec;
                 UPDATE type::record('stock_landed_cost_line', $line.id)
                     SET amount = <int>$line.amount,
                         left_already = IF $gone THEN <int>$line.amount ELSE 0 END;
                 IF !$gone {{
                     UPDATE type::record('stock_cost', $cost_key)
                         SET value = value + type::decimal($line.delta) WHERE {READ_IN};
                 }};
             }};
             UPDATE type::record('stock_landed_cost', $id) SET
                 state = 'posted', day = $books_day, places = $places,
                 posted_at = time::now(), version = version + 1
             WHERE {READ_IN};
             LET $books_document = 'stock_landed_cost:' + $id;
             LET $books_reference = $code;
             LET $books_amount = type::decimal($amount);
             {books};
             LET $minor = [1dec,10dec,100dec,1000dec,10000dec][$places];
             LET $books_lines = SELECT record::id(product) AS product,
                     product.sku AS sku, product.name AS name, '0' AS qty,
                     <string> (<decimal>left_already / $minor) AS cost
                 FROM stock_landed_cost_line
                 WHERE landed = type::record('stock_landed_cost', $id) AND left_already > 0;
             IF array::len($books_lines) > 0 {{
                 LET $books_document = 'stock_landed_cost:' + $id + ':left';
                 LET $books_kind = $sold_kind;
                 LET $books_amount = math::sum($books_lines.map(|$line| type::decimal($line.cost)));
                 {books};
             }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", input.id.clone())
        .bind("lines", lines)
        .bind("code", now.code.clone())
        .bind("places", i64::from(places))
        .bind("amount", total.to_string())
        .bind("books_day", books_day)
        .bind("books_kind", books::kind::RECEIPT_STOCK)
        .bind("sold_kind", books::kind::DELIVERY_COST)
        .bind("books_reference", now.code.clone())
        .bind("books_company", now.company.clone())
        .bind("books_partner", Option::<String>::None)
        .run()
        .await?;
    document(handle, &input.id).await
}

pub async fn document(handle: &Handle, id: &str) -> Result<Landed> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    kind, method, amount, state, day, note, version,
                    time::format(at, '%+') AS at
             FROM type::record('stock_landed_cost', $id) WHERE {READ_IN};
             SELECT record::id(id) AS id, position, record::id(move) AS move_id,
                    record::id(product) AS product, qty, weight_kg, base_value, amount
             FROM stock_landed_cost_line
             WHERE landed = type::record('stock_landed_cost', $id)
             ORDER BY position;",
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let lines: Vec<LandedLine> = response.take(1).map_err(AppError::from)?;
    let row = found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("stock.no_such_landed_cost").on_field("id"))?;
    Ok(Landed {
        id: row.id,
        code: row.code,
        company: row.company,
        kind: row.kind,
        method: row.method,
        amount: row.amount,
        state: row.state,
        day: row.day,
        note: row.note,
        version: row.version,
        lines,
    })
}

pub async fn list(handle: &Handle, page: Page) -> Result<Listing<Row>> {
    let mut binds = Vec::new();
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        Source {
            table: "stock_landed_cost",
            fields: "record::id(id) AS id, code, \
                     record::id(company ?? type::record('company', 'the')) AS company, \
                     kind, method, amount, state, day, note, version, \
                     time::format(at, '%+') AS at",
            order_by: "at",
            sort_key: SortKey::Time,
            newest_first: true,
            filter: &[READ_IN],
        },
        &page,
        binds,
        |row: &Row| Cursor::at(row.at.clone(), row.id.clone()),
    )
    .await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.landed_costs",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of landed cost documents",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&list(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "stock.landed_cost",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One landed cost document and the receipt lines it spreads over",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&document(ctx.handle(), &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "stock.add_landed_cost",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep freight, customs or insurance to spread over the receipt lines it names",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLanded = read(input)?;
                    let today = ctx.today().to_string();
                    let by = ctx.principal().user.clone();
                    out(&add(ctx.handle(), &by, &today, input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.post_landed_cost",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a landed cost to the stock value and post it once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    ctx.remember(&document(ctx.handle(), &input.id).await?);
                    out(&post(&ctx, input).await?)
                })
            },
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    #[test]
    fn whole_kurus_are_shared_and_the_remainder_is_the_last_line() {
        let shares = allocate(100, &[d("1"), d("1"), d("1")]).expect("shares");
        assert_eq!(shares, vec![33, 33, 34]);
        assert_eq!(shares.iter().sum::<i64>(), 100);
    }

    #[test]
    fn quantity_weight_and_value_are_different_weights() {
        let weights = [d("1"), d("3")];
        assert_eq!(allocate(100, &weights).expect("shares"), vec![25, 75]);
        assert_eq!(
            allocate(1, &[d("1"), d("1"), d("1")]).expect("shares"),
            vec![0, 0, 1]
        );
    }

    #[test]
    fn nothing_to_spread_by_is_refused() {
        assert_eq!(
            allocate(100, &[d("0"), d("0")])
                .expect_err("no weight")
                .code,
            "stock.landed_cost_weights"
        );
        assert_eq!(
            allocate(0, &[d("1")]).expect_err("nothing").code,
            "stock.landed_cost_amount"
        );
    }
}
