//! What a caller may do with a unit of measure.

use rust_decimal::Decimal;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};

use crate::model::{ById, Conversion, Converted, NewRecord, Record, UnitEdit};

const FIELDS: &str = "record::id(id) AS id, code, name, symbol, category, factor, version";

/// How long a unit's name may be. The same number is the schema's `ASSERT`.
pub const NAME_MOST: usize = 80;

/// A name as it is kept. Empty is left for the schema on create, and for
/// `field.required` on update; past eighty characters is refused here, where
/// the sentence can name the field, and again by the database.
fn limited_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.chars().count() > NAME_MOST {
        return Err(AppError::new("uom.name_too_long").on_field("name"));
    }
    Ok(name.to_string())
}

/// A symbol as it is kept: trimmed, and nothing at all for an empty one.
fn symbol_of(given: Option<String>) -> Option<String> {
    given
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub async fn create(handle: &Handle, input: NewRecord) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "CREATE type::record('uom', $id)
             SET code = $code, name = $name, category = $category, factor = $factor,
                 symbol = $symbol
             RETURN {FIELDS}"
        ))
        .bind(("id", ids::new_id()))
        .bind(("code", input.code.trim().to_uppercase()))
        .bind(("name", limited_name(&input.name)?))
        .bind(("category", input.category.trim().to_lowercase()))
        .bind(("factor", input.factor))
        .bind(("symbol", symbol_of(input.symbol)))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("uom.not_created"))
}

/// One unit by its id.
pub async fn get(handle: &Handle, id: &str) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('uom', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Record> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("uom.not_found").with("id", id))
}

/// Change a unit's name or its symbol, at the version the caller read.
///
/// Its code, what it measures and its factor stay what they were made as:
/// quantities and methods were written against them (the schema says so for
/// the kind, `READONLY`). A symbol is only how the unit is written, so a
/// report printed after the change prints the new one for a test booked after
/// it; a test booked before keeps the text it was booked with.
pub async fn update(handle: &Handle, input: UnitEdit) -> Result<Record> {
    let name = match input.name {
        Some(name) if name.trim().is_empty() => {
            return Err(AppError::new("field.required").on_field("name"));
        }
        Some(name) => Some(limited_name(&name)?),
        None => None,
    };
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('uom', $id) SET
                 name = $name ?? name,
                 symbol = IF $clear THEN NONE ELSE $symbol ?? symbol END,
                 version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", input.id.clone()))
        .bind(("version", input.version))
        .bind(("name", name))
        .bind((
            "clear",
            matches!(&input.symbol, Some(None))
                || matches!(&input.symbol, Some(Some(text)) if text.trim().is_empty()),
        ))
        .bind((
            "symbol",
            input
                .symbol
                .flatten()
                .and_then(|text| symbol_of(Some(text))),
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    match rows.into_iter().next() {
        Some(row) => Ok(row),
        // No row at that version: gone, or somebody else changed it first.
        None => {
            get(handle, &input.id).await?;
            Err(AppError::conflict("uom.stale").on_field("version"))
        }
    }
}

/// Every list pages. The type says so, which is what stops a screen from
/// fetching a whole table the way the legacy panel did.
pub async fn list(handle: &Handle, page: Page) -> Result<Listing<Record>> {
    // Through the platform's pager rather than a query of this module's own.
    // Sorted by `code`, which is what a person reading the list expects —
    // and the cursor follows the sort key, not the id, so a page boundary in the
    // middle of a run of equal values neither repeats a row nor loses one.
    //
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by code or by name, in whatever case either was typed.
    let mut filter: Vec<&str> = Vec::new();
    if page.searched().is_some() {
        filter.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "uom",
            fields: FIELDS,
            order_by: "code",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        page.query_binds(),
        |row: &Record| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

/// One unit by its code, whatever case it was asked for in.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Record> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM uom WHERE code = $code LIMIT 1"
        ))
        .bind(("code", code.trim().to_uppercase()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Record> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| {
        AppError::not_found("uom.not_found")
            .with("code", code)
            .on_field("unit")
    })
}

/// A quantity in one unit, expressed in another.
///
/// The whole of the conversion. Two units of one category convert through their
/// factors and nothing else, so this is arithmetic over two rows — never a
/// stored number, which would go stale the day somebody corrects a factor
/// (docs/invariants.md 205).
///
/// This is the door for a person or an agent. Another module converts through
/// `published::convert`, the same arithmetic this calls — a module never reads
/// another module's tables (contract rule 10), and stock turning two tonnes
/// into two thousand kilograms asks products, which asks this.
pub async fn convert(handle: &Handle, input: Conversion) -> Result<Converted> {
    let from = by_code(handle, &input.from).await?;
    let to = by_code(handle, &input.to).await?;
    // The arithmetic is the published function's, so this door and every
    // module that converts through `published::convert` answer the same.
    let amount = crate::published::convert(input.amount, &reference(&from), &reference(&to))?;
    Ok(Converted {
        amount,
        unit: to.code,
        category: to.category,
    })
}

fn reference(unit: &Record) -> crate::published::UnitRef {
    crate::published::UnitRef {
        id: unit.id.clone(),
        code: unit.code.clone(),
        category: unit.category.clone(),
        factor: unit.factor,
    }
}

/// The units a workspace starts with, so that nobody has to invent kilograms.
///
/// Nine, the same nine the previous system seeded (docs/invariants.md 206).
/// Exactly one base per category, which the schema insists on: the first draft
/// of this list had `PCS` and `BOX` both at factor 1 in `count`, and the index
/// refused it. Rightly — a box is not one piece, and how many it is depends on
/// the workspace, so a box is a unit somebody adds rather than one that arrives.
/// Running it twice adds nothing. A code already stored is left as it is,
/// before the write. A write the database still refuses as a duplicate — this
/// category already has its one base, or the same code landed between the
/// check and the write — skips only that code and goes on with the rest.
/// `create` does not treat a duplicate as success; this loop does, and only
/// for that one code. A seed that stops at the first collision never finishes,
/// and the next grant tries the same collision again.
pub async fn seed(handle: &Handle) -> Result<usize> {
    const DEFAULTS: [(&str, &str, &str, &str); 9] = [
        ("PCS", "Piece", "count", "1"),
        ("KG", "Kilogram", "mass", "1"),
        ("G", "Gram", "mass", "0.001"),
        ("TON", "Tonne", "mass", "1000"),
        ("L", "Litre", "volume", "1"),
        ("ML", "Millilitre", "volume", "0.001"),
        ("M", "Metre", "length", "1"),
        ("CM", "Centimetre", "length", "0.01"),
        ("H", "Hour", "time", "1"),
    ];
    let mut added = 0;
    for (code, name, category, factor) in DEFAULTS {
        let factor = Decimal::from_str_exact(factor).map_err(|_| {
            // A constant in this file, so this cannot happen without somebody
            // having edited it into a number that is not one.
            AppError::internal("uom.seed_factor_invalid").with("code", code)
        })?;
        let already = by_code(handle, code).await.is_ok();
        if already {
            continue;
        }
        match create(
            handle,
            NewRecord {
                code: code.to_string(),
                name: name.to_string(),
                category: category.to_string(),
                factor,
                symbol: symbol_for(code).map(str::to_string),
            },
        )
        .await
        {
            Ok(_) => added += 1,
            // The one base is already taken, or the code appeared after the
            // check. Either way only this code is skipped.
            Err(err) if err.code == "db.duplicate" => {}
            Err(err) => return Err(err),
        }
    }
    Ok(added)
}

/// How the units everybody knows are written, by their code (spec 010).
///
/// Only what is written differently from the code: `KG` is written kg, `NTU`
/// is written NTU and needs nothing.
const SYMBOLS: [(&str, &str); 12] = [
    ("PCS", "pcs"),
    ("KG", "kg"),
    ("G", "g"),
    ("TON", "t"),
    ("ML", "mL"),
    ("M", "m"),
    ("CM", "cm"),
    ("H", "h"),
    ("PH", "pH"),
    ("MG/L", "mg/L"),
    ("US/CM", "\u{b5}S/cm"),
    ("PCT", "%"),
];

/// The symbol a known unit is written with, if it is written differently from
/// its code.
pub fn symbol_for(code: &str) -> Option<&'static str> {
    SYMBOLS
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, symbol)| *symbol)
}

/// Give the units a workspace already had their symbols (spec 010): a
/// workspace made before units had symbols prints `US/CM` until somebody
/// writes the symbol, and nobody would. Only where a unit has none, so a
/// symbol somebody chose is never overwritten.
///
/// Each code is visited once, in the same transaction as the fill. The schema
/// version is stored before this runs, so a boot that dies in the middle is
/// still owed (`symbol_pass`) and the next one continues. A code already
/// visited is left alone: NONE there means somebody cleared the symbol, not
/// that the pass never reached it.
pub async fn give_symbols(handle: &Handle) -> Result<usize> {
    let mut given = 0;
    for (code, symbol) in SYMBOLS {
        if symbol_attempted(handle, code).await? {
            continue;
        }
        let mut done = handle
            .guarded(
                "UPDATE uom SET symbol = $symbol, version = version + 1
                 WHERE code = $code AND symbol = NONE
                 RETURN VALUE record::id(id);
                 CREATE uom_symbol_attempt SET code = $code;",
            )
            .bind("code", code)
            .bind("symbol", symbol)
            .run()
            .await?;
        let changed: Vec<String> = done.take(0)?;
        given += changed.len();
    }
    Ok(given)
}

async fn symbol_attempted(handle: &Handle, code: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE code FROM uom_symbol_attempt WHERE code = $code LIMIT 1")
        .bind(("code", code))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

/// `owed` while the symbol pass has not finished, `done` once it has, or
/// nothing when this workspace has not been asked yet.
pub async fn symbol_pass(handle: &Handle) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE state FROM uom_symbol_pass:symbols")
        .await
        .map_err(AppError::from)?;
    let state: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(state)
}

/// Record the symbol pass. The same row every time, so a second boot sees
/// the first boot's word.
pub async fn set_symbol_pass(handle: &Handle, state: &str) -> Result<()> {
    handle
        .conn()
        .query("UPSERT uom_symbol_pass:symbols SET state = $state")
        .bind(("state", state.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// What this module publishes. The registry turns each of these into an HTTP
/// endpoint, an entry in the API document, a tool an agent may call, and the
/// action name a button carries.
/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "uom.create",
        kind: "uom",
        id: "id",
    },
    SubjectDef {
        action: "uom.update",
        kind: "uom",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "uom.create",
            permission: "uom.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a unit of measure",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRecord =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let record = create(ctx.handle(), input).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "uom.get",
            permission: "uom.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One unit of measure",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    let record = get(ctx.handle(), &at.id).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "uom.update",
            permission: "uom.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a unit's name or the symbol it is written with",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let edit: UnitEdit = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &edit.id).await?);
                    let record = update(ctx.handle(), edit).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "uom.list",
            permission: "uom.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of units of measure",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    let listing = list(ctx.handle(), page).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "uom.convert",
            permission: "uom.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A quantity in one unit, expressed in another",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Conversion =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let answer = convert(ctx.handle(), input).await?;
                    serde_json::to_value(answer)
                        .map_err(|_| AppError::internal("action.bad_output"))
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
        current: &["uom.create"],
    };
