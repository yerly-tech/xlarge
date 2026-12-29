//! What a caller may do with a tax rate.

use rust_decimal::Decimal;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{At, ById, Change, Filter, NewRecord, Record};

const FIELDS: &str =
    "record::id(id) AS id, code, name, rate, side, archived, declaration_tag, formula, version";

/// A declaration tag as it is kept: trimmed, at most 40 characters, or none.
/// An empty one clears the tag. It is a label, not a form box.
pub fn tidy_tag(given: &str) -> Result<Option<String>> {
    let tag = given.trim();
    if tag.is_empty() {
        return Ok(None);
    }
    if tag.chars().count() > 40 {
        return Err(AppError::new("tax.declaration_tag").on_field("declarationTag"));
    }
    Ok(Some(tag.to_string()))
}

/// The two sides a rate is for.
pub const SIDES: [&str; 2] = ["sale", "purchase"];

/// A name is what a document prints beside the code. Capped the way a code
/// is, and long enough for the names a screen already writes.
const NAME_MOST: usize = 120;

/// The name as it is kept, or the refusal that it is past the cap. An empty
/// name is the schema's refusal on create and `field.required` on update.
fn name_of(name: &str) -> Result<String> {
    let name = name.trim();
    if name.chars().count() > NAME_MOST {
        return Err(AppError::new("tax.name")
            .with("most", NAME_MOST)
            .on_field("name"));
    }
    Ok(name.to_string())
}

/// A side as it is kept, or the refusal that names it.
/// A second rate of a code the workspace already has is a field error, not
/// the index's own refusal.
fn duplicate_code(err: AppError) -> AppError {
    if err.code == "db.duplicate" && err.params.get("index").map(String::as_str) == Some("tax_code")
    {
        AppError::conflict("tax.code_taken").on_field("code")
    } else {
        err
    }
}

fn side_of(given: &str) -> Result<String> {
    let side = given.trim().to_lowercase();
    if SIDES.contains(&side.as_str()) {
        Ok(side)
    } else {
        Err(AppError::new("tax.side_unknown")
            .with("side", given)
            .on_field("side"))
    }
}

pub async fn create(handle: &Handle, input: NewRecord) -> Result<Record> {
    let side = side_of(&input.side)?;
    if input.rate < Decimal::ZERO || input.rate > Decimal::ONE_HUNDRED {
        return Err(AppError::new("tax.rate_out_of_range").on_field("rate"));
    }
    let name = name_of(&input.name)?;
    let tag = tidy_tag(&input.declaration_tag.unwrap_or_default())?;
    let formula = crate::formula::accept(input.formula, input.rate)?;
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('tax', $id)
             SET code = $code, name = $name, rate = $rate, side = $side,
                 declaration_tag = IF $set_tag THEN $tag ELSE NONE END,
                 formula = IF $set_formula THEN $formula ELSE NONE END
             RETURN {FIELDS}"
        ))
        .bind(("id", ids::new_id()))
        .bind(("code", input.code.trim().to_uppercase()))
        .bind(("name", name))
        .bind(("rate", input.rate))
        .bind(("side", side))
        .bind(("set_tag", tag.is_some()))
        .bind(("tag", tag.unwrap_or_default()))
        .bind(("set_formula", formula.is_some()))
        .bind(("formula", formula.unwrap_or_default()))
        .await
        .map_err(|err| duplicate_code(AppError::from(err)))?;
    let row: Option<Record> = response
        .take(0)
        .map_err(|err| duplicate_code(AppError::from(err)))?;
    row.ok_or_else(|| AppError::internal("tax.not_created"))
}

/// One rate by id, or `tax.not_found`.
pub async fn get(handle: &Handle, id: &str) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('tax', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("tax.not_found"))
}

/// One rate by its code, whatever case it was asked for in.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<Record>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM tax WHERE code = $code LIMIT 1"
        ))
        .bind(("code", code.trim().to_uppercase()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// Change a rate's name or its declaration tag, at the version the caller
/// read. Its code, per cent and side stay what they were made as: the schema
/// says so (`READONLY`). A tag left out stays; an empty one clears it.
pub async fn update(handle: &Handle, change: Change) -> Result<Record> {
    let name = match change.name {
        Some(name) if name.trim().is_empty() => {
            return Err(AppError::new("field.required").on_field("name"));
        }
        Some(name) => Some(name_of(&name)?),
        None => None,
    };
    let tag = match change.declaration_tag {
        Some(given) => Some(tidy_tag(&given.unwrap_or_default())?),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('tax', $id)
             SET name = $name ?? name,
                 declaration_tag = IF $touch_tag THEN IF $set_tag THEN $tag ELSE NONE END
                                   ELSE declaration_tag END,
                 version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("name", name))
        .bind(("touch_tag", tag.is_some()))
        .bind(("set_tag", tag.as_ref().is_some_and(Option::is_some)))
        .bind((
            "tag",
            tag.as_ref().and_then(|tag| tag.clone()).unwrap_or_default(),
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    match rows.into_iter().next() {
        Some(row) => Ok(row),
        None => {
            get(handle, &change.id).await?;
            Err(stale(&change.id))
        }
    }
}

/// Put one away: it is not offered for a new line, and every document that
/// used it still names it. There is no delete.
pub async fn archive(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, true).await
}

/// The way back.
pub async fn restore(handle: &Handle, id: &str, version: i64) -> Result<Record> {
    set_archived(handle, id, version, false).await
}

async fn set_archived(handle: &Handle, id: &str, version: i64, archived: bool) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('tax', $id)
             SET archived = $archived, version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("archived", archived))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    match rows.into_iter().next() {
        Some(row) => Ok(row),
        None => {
            get(handle, id).await?;
            Err(stale(id))
        }
    }
}

fn stale(id: &str) -> AppError {
    AppError::conflict("tax.stale")
        .with("id", id)
        .on_field("version")
}

/// A page of rates, by code: the ones in use unless asked for the ones put
/// away too, and only one side's when a picker asks for it.
pub async fn list(handle: &Handle, page: Page, filter: Filter) -> Result<Listing<Record>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if !filter.include_archived {
        conditions.push("archived = false");
    }
    if let Some(side) = filter
        .side
        .as_deref()
        .filter(|side| !side.trim().is_empty())
    {
        conditions.push("side = $side");
        binds.push(("side", serde_json::Value::String(side_of(side)?)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "tax",
            fields: FIELDS,
            order_by: "code",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Record| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

/// The rates a workspace starts with: Turkish VAT at 20, 10, 1 and 0 per cent,
/// for selling and for buying — four and four, the set the previous system
/// sowed (docs/invariants.md 209). Safe to run again: a code already there is
/// left as it is, and counted as there.
pub async fn seed(handle: &Handle) -> Result<usize> {
    // turkish-on-purpose: KDV is the Turkish VAT's own name, printed on every
    // Turkish document, and "alış" says a rate is for buying where the code
    // alone ends in A.
    const DEFAULTS: [(&str, &str, &str, &str); 8] = [
        ("KDV20", "KDV %20", "20", "sale"),
        ("KDV10", "KDV %10", "10", "sale"),
        ("KDV1", "KDV %1", "1", "sale"),
        ("KDV0", "KDV %0", "0", "sale"),
        ("KDV20A", "KDV %20 (alış)", "20", "purchase"),
        ("KDV10A", "KDV %10 (alış)", "10", "purchase"),
        ("KDV1A", "KDV %1 (alış)", "1", "purchase"),
        ("KDV0A", "KDV %0 (alış)", "0", "purchase"),
    ];
    let mut added = 0;
    for (code, name, rate, side) in DEFAULTS {
        if by_code(handle, code).await?.is_some() {
            continue;
        }
        let rate = Decimal::from_str_exact(rate)
            .map_err(|_| AppError::internal("tax.seed_rate_invalid").with("code", code))?;
        create(
            handle,
            NewRecord {
                code: code.to_string(),
                name: name.to_string(),
                rate,
                side: side.to_string(),
                declaration_tag: None,
                formula: None,
            },
        )
        .await?;
        added += 1;
    }
    Ok(added)
}

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "tax.create",
        kind: "tax",
        id: "id",
    },
    SubjectDef {
        action: "tax.update",
        kind: "tax",
        id: "id",
    },
    SubjectDef {
        action: "tax.archive",
        kind: "tax",
        id: "id",
    },
    SubjectDef {
        action: "tax.restore",
        kind: "tax",
        id: "id",
    },
];

fn out(record: Record) -> Result<serde_json::Value> {
    serde_json::to_value(record).map_err(|_| AppError::internal("action.bad_output"))
}

/// What this module publishes. The registry turns each of these into an HTTP
/// endpoint, an entry in the API document, a tool an agent may call, and the
/// action name a button carries.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "tax.create",
            permission: "tax.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a tax rate, for selling or for buying",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRecord = xlarge_platform::wire::read(input)?;
                    out(create(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "tax.list",
            permission: "tax.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of tax rates, those in use unless asked otherwise",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    let listing = list(ctx.handle(), page, filter).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            // What a sales document's VAT picker offers: the rates for
            // selling, in use. A picker cannot pass a filter, so it has a list
            // of its own.
            name: "tax.for_sale",
            permission: "tax.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the tax rates in use for selling",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let filter = Filter {
                        include_archived: false,
                        side: Some("sale".into()),
                    };
                    let listing = list(ctx.handle(), page, filter).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            // What a purchase order's VAT picker offers (spec 019): the rates
            // for buying, in use.
            name: "tax.for_purchase",
            permission: "tax.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the tax rates in use for buying",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let filter = Filter {
                        include_archived: false,
                        side: Some("purchase".into()),
                    };
                    let listing = list(ctx.handle(), page, filter).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "tax.get",
            permission: "tax.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One tax rate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "tax.update",
            permission: "tax.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a tax rate's name, at the version you read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: Change = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &change.id).await?);
                    out(update(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "tax.archive",
            permission: "tax.admin",
            kind: ActionKind::Write,
            // It is no longer offered for a new line, so a person is asked
            // first and an agent has to surface the question.
            confirm: true,
            script_safe: false,
            summary: "Put a tax rate away: no new line takes it, and old documents keep it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    out(archive(ctx.handle(), &at.id, at.version).await?)
                })
            },
        },
        ActionDef {
            name: "tax.restore",
            permission: "tax.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Offer a tax rate that was put away again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    out(restore(ctx.handle(), &at.id, at.version).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["tax.create"],
    };
