//! Advances and their settlement (spec 178). The company gives a person money
//! before they spend it; an approved claim is settled against an open advance,
//! and the advance says how much of it is left. A claim settles against one
//! advance once.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::categories;
use crate::claims;
use crate::model::{Advance, AdvanceFilter, NewAdvance, Settling};

/// `email` and `name` are filled afterwards. The company session cannot read
/// `app_user` (spec 177).
const FIELDS: &str = "record::id(id) AS id, code, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     record::id(person) AS person, '' AS email, NONE AS name, currency, amount, remaining, \
     given_on, from_account, state, note, created_at, version";

/// The company session cannot read `app_user`. The id came back; the address
/// is read here, on the editor connection.
async fn names(handle: &Handle, row: &mut Advance) {
    if let Ok(user) = xlarge_platform::identity::get_by_id(handle, &row.person).await {
        row.email = user.email;
        row.name = Some(user.name).filter(|name| !name.is_empty());
    } else {
        row.email = row.person.clone();
    }
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

pub async fn row(handle: &Handle, id: &str) -> Result<Advance> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('expense_advance', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind((
            "id",
            id.trim().trim_start_matches("expense_advance:").to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    let one: Option<Advance> = found.take(0).map_err(AppError::from)?;
    let mut one =
        one.ok_or_else(|| AppError::not_found("expense.no_such_advance").with("id", id))?;
    names(handle, &mut one).await;
    Ok(one)
}

/// The company of the advance a settlement names, by its id or its number.
/// None in a workspace with one company.
pub async fn company_named(handle: &Handle, input: serde_json::Value) -> Result<Option<String>> {
    if !xlarge_platform::registry::tells_companies_apart(handle).await? {
        return Ok(None);
    }
    let named: String = xlarge_platform::wire::read(input["advance"].clone())?;
    Ok(Some(row_named(handle, &named).await?.company))
}

/// An advance by its id or its number.
pub async fn row_named(handle: &Handle, named: &str) -> Result<Advance> {
    match row(handle, named).await {
        Ok(found) => Ok(found),
        Err(_) => {
            let (open, companies) = company::bound(handle);
            let mut found = handle
                .company_read()
                .conn()
                .query(format!(
                    "SELECT {FIELDS} FROM expense_advance WHERE code = $code AND {READ_IN} ORDER BY id LIMIT 1"
                ))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies))
                .bind(("code", named.trim().to_string()))
                .await
                .map_err(AppError::from)?;
            let one: Option<Advance> = found.take(0).map_err(AppError::from)?;
            let mut one = one
                .ok_or_else(|| AppError::not_found("expense.no_such_advance").with("id", named))?;
            names(handle, &mut one).await;
            Ok(one)
        }
    }
}

pub async fn list(ctx: &Ctx, filter: AdvanceFilter) -> Result<Listing<Advance>> {
    let person = match tidy(filter.person) {
        Some(person) if person.contains('@') => Some(
            xlarge_platform::identity::get_user(ctx.handle(), &person)
                .await
                .map(|user| user.id)
                .map_err(|_| {
                    AppError::not_found("expense.no_such_person")
                        .with("person", person)
                        .on_field("person")
                })?,
        ),
        Some(person) => Some(
            xlarge_platform::identity::get_by_id(ctx.handle(), &person)
                .await
                .map(|user| user.id)
                .map_err(|_| {
                    AppError::not_found("expense.no_such_person")
                        .with("person", person)
                        .on_field("person")
                })?,
        ),
        None => None,
    };
    let everybody = claims::is_admin(ctx);
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: None,
    };
    let mut conditions = vec![
        "($everybody OR person = type::record('app_user', $me))",
        READ_IN,
    ];
    let mut binds = vec![
        ("everybody", serde_json::json!(everybody)),
        ("me", serde_json::json!(ctx.actor())),
    ];
    if let Some(person) = person {
        conditions.push("person = type::record('app_user', $person)");
        binds.push(("person", serde_json::json!(person)));
    }
    company::extend_binds(ctx.handle(), &mut binds);
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "expense_advance",
            fields: FIELDS,
            order_by: "given_on",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Advance| Cursor::at(row.given_on.clone(), row.id.clone()),
    )
    .await?;
    let mut rows = listing.rows;
    for row in &mut rows {
        names(ctx.handle(), row).await;
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

/// Money given before it is spent, numbered and kept open until it is settled.
pub async fn grant(ctx: &Ctx, input: NewAdvance) -> Result<Advance> {
    let handle = ctx.handle();
    if !claims::is_admin(ctx) {
        return Err(AppError::forbidden("expense.not_yours"));
    }
    if input.amount <= Decimal::ZERO {
        return Err(AppError::new("expense.amount_positive").on_field("amount"));
    }
    let person = if input.person.contains('@') {
        xlarge_platform::identity::get_user(handle, input.person.trim())
            .await
            .map(|user| user.id)
            .map_err(|_| {
                AppError::not_found("expense.no_such_person")
                    .with("person", &input.person)
                    .on_field("person")
            })?
    } else {
        xlarge_platform::identity::get_by_id(handle, input.person.trim())
            .await
            .map(|user| user.id)
            .map_err(|_| {
                AppError::not_found("expense.no_such_person")
                    .with("person", &input.person)
                    .on_field("person")
            })?
    };
    let day = match tidy(input.day) {
        Some(day) => chrono::NaiveDate::parse_from_str(day.trim(), "%Y-%m-%d")
            .map(|_| day.trim().to_string())
            .map_err(|_| AppError::new("expense.bad_day").on_field("day"))?,
        None => today(ctx),
    };
    let account = tidy(input.account)
        .unwrap_or_else(|| "100".to_string())
        .to_ascii_uppercase();
    categories::an_account(&account, "account")?;
    let currency = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let id = ids::new_id();
    let code = format!("ADV-{}-{}", &day[..4], id[..8].to_ascii_uppercase());
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('expense_advance', $id) SET code = $code,
                 company = type::record('company', $company),
                 person = type::record('app_user', $person), currency = $currency,
                 amount = <decimal>$amount, remaining = <decimal>$amount,
                 given_on = $day, from_account = $account, note = $note ?? NONE;",
        )
        .bind("id", &id)
        .bind("company", company)
        .bind("code", code)
        .bind("person", person)
        .bind("currency", currency)
        .bind("amount", input.amount.to_string())
        .bind("day", day)
        .bind("account", account)
        .bind("note", tidy(input.note))
        .run()
        .await?;
    row(handle, &id).await
}

/// An approved claim settled against an open advance, in one transaction.
pub async fn settle(ctx: &Ctx, input: Settling) -> Result<Advance> {
    let handle = ctx.handle();
    if !claims::is_admin(ctx) {
        return Err(AppError::forbidden("expense.not_yours"));
    }
    let advance = row_named(handle, &input.advance).await?;
    let claim = claims::row_named(handle, &input.claim).await?;
    if advance.state != "open" {
        return Err(AppError::new("expense.advance_settled").on_field("advance"));
    }
    if !matches!(claim.state.as_str(), "approved" | "paid") {
        return Err(AppError::new("expense.not_approved").on_field("claim"));
    }
    if advance.person != claim.person {
        return Err(AppError::new("expense.another_persons_advance").on_field("advance"));
    }
    if advance.company != claim.company {
        return Err(AppError::new("expense.other_company").on_field("claim"));
    }
    let mut used = handle
        .conn()
        .query(
            "RETURN count(SELECT VALUE id FROM expense_advance_use
                 WHERE claim = type::record('expense_claim', $claim)) > 0;",
        )
        .bind(("claim", claim.id.to_string()))
        .await
        .map_err(AppError::from)?;
    let used: Option<bool> = used.take(0).map_err(AppError::from)?;
    if used.unwrap_or(false) {
        return Err(AppError::new("expense.settled_already").on_field("claim"));
    }
    let amount = claim.asked.unwrap_or_default();
    if amount <= Decimal::ZERO {
        return Err(AppError::new("expense.not_approved").on_field("claim"));
    }
    if amount > advance.remaining {
        return Err(AppError::new("expense.advance_short")
            .with("remaining", advance.remaining.to_string())
            .on_field("advance"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "IF count(SELECT VALUE id FROM expense_advance_use
                 WHERE claim = type::record('expense_claim', $claim)) > 0 {{
                 THROW '{{\"code\":\"expense.settled_already\",\"field\":\"claim\"}}'
             }};
             LET $left = <decimal>$remaining - <decimal>$amount;
             CREATE expense_advance_use SET
                 advance = type::record('expense_advance', $advance),
                 claim = type::record('expense_claim', $claim),
                 amount = <decimal>$amount, by = type::record('app_user', $me);
             LET $moved = (UPDATE type::record('expense_advance', $advance) SET
                 remaining = $left, state = IF $left = 0dec THEN 'settled' ELSE 'open' END,
                 version = version + 1 WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"expense.stale\",\"field\":\"version\"}}'
             }};",
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("advance", &advance.id)
        .bind("claim", &claim.id)
        .bind("remaining", advance.remaining.to_string())
        .bind("amount", amount.to_string())
        .bind("version", advance.version)
        .bind("me", ctx.actor())
        .run()
        .await?;
    row(handle, &advance.id).await
}
