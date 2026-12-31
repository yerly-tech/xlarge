//! The cheque portfolio (spec 028): a cheque received or issued, its first
//! state the server's, from its kind (docs/invariants.md 469), moving only
//! along its ways and only from the state the person saw (461); the count and
//! total of each state worked out (464); one due in the coming week told to
//! the owner and the accountant, once. A prenumbered book belongs to its bank
//! account; each physical leaf is printed once or kept void (spec 196).

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::money::Rounding;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, notify, series};

use crate::banking::tidy;
use crate::model::{
    Account, Cheque, ChequeLeaf, ChequeMove, ChequeTotal, LineFilter, NewCheque, PrintPrenumbered,
    VoidLeaf,
};

const FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, kind, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     bank, number, amount, currency, due_on, state, note, version, \
     IF account = NONE THEN NONE ELSE record::id(account) END AS account";

/// Where a cheque of a kind starts.
pub fn first_state(kind: &str) -> Option<&'static str> {
    match kind {
        "received" => Some("portfolio"),
        "issued" => Some("issued"),
        _ => None,
    }
}

// The schema event is the only transition table. Use its literal map on
// the single-cheque read too, without a second list of states in Rust.
fn cheque_ways() -> &'static str {
    let (_, event) = crate::SCHEMA
        .split_once("EVENT OVERWRITE cheque_moves_along_its_ways ")
        .expect("cheque movement event");
    let (_, ways) = event.split_once("LET $ways =").expect("cheque transitions");
    let (map, _) = ways.split_once(';').expect("end of cheque transitions");
    map
}

pub(crate) async fn destinations(handle: &Handle, state: &str) -> Result<Vec<String>> {
    let mut answer = handle
        .conn()
        .query(format!(
            "LET $ways = {}; RETURN $ways[$state] ?? [];",
            cheque_ways()
        ))
        .bind(("state", state.to_string()))
        .await
        .map_err(AppError::from)?;
    answer.take(1).map_err(AppError::from)
}

pub async fn get(handle: &Handle, id: &str) -> Result<Cheque> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('cheque', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Cheque> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("bank.no_such_cheque").on_field("id"))
}

/// A page of cheques, the soonest due first: those still to settle unless
/// asked.
pub async fn list(handle: &Handle, page: Page, filter: LineFilter) -> Result<Listing<Cheque>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.state).as_deref() {
        Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
        None => conditions.push("state IN ['portfolio', 'deposited', 'issued']"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(bank) CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "cheque",
            fields: FIELDS,
            order_by: "due_on",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Cheque| Cursor::at(row.due_on.clone(), row.id.clone()),
    )
    .await
}

pub async fn add(ctx: &Ctx, input: NewCheque) -> Result<Cheque> {
    let handle = ctx.handle();
    let kind = input.kind.trim().to_string();
    let state =
        first_state(&kind).ok_or_else(|| AppError::new("bank.no_such_kind").on_field("kind"))?;
    let currency = tidy(input.currency)
        .unwrap_or_else(|| "TRY".into())
        .to_ascii_uppercase();
    let places = crate::statement::places(handle, &currency).await?;
    let amount = Rounding::HalfUp.apply(input.amount, places);
    if amount <= Decimal::ZERO {
        return Err(AppError::new("bank.amount_is_nought").on_field("amount"));
    }
    let due_on = chrono::NaiveDate::parse_from_str(input.due_on.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("bank.bad_day").on_field("dueOn"))?
        .to_string();
    let partner = match tidy(input.partner) {
        Some(partner) => {
            if xlarge_module_partners::published::kind_of(handle, &partner)
                .await?
                .is_none()
            {
                return Err(AppError::not_found("bank.no_such_partner").on_field("partner"));
            }
            Some(partner)
        }
        None => None,
    };
    let bank =
        tidy(Some(input.bank)).ok_or_else(|| AppError::new("field.required").on_field("bank"))?;
    let named_account = tidy(input.account);
    let account_was_named = named_account.is_some();
    let account = linked_account(handle, named_account, &bank).await?;
    let given = tidy(Some(input.number));
    let id = ids::new_id();
    // A cheque linked to an account takes that account's company (spec 189).
    // The first company keeps the series key already printed.
    let company = company::write_company(handle, account.as_ref().map(|row| row.company.as_str()))?;
    let bank = if account_was_named {
        bank
    } else {
        account.as_ref().map(|row| row.bank.clone()).unwrap_or(bank)
    };
    let series_key = company::series_key("bank.cheque", &company);
    let body = "CREATE type::record('cheque', $id) SET
                 company = type::record('company', $company), kind = $kind,
                 partner = IF ($partner ?? NONE) = NONE THEN NONE
                           ELSE type::record('partner', $partner) END,
                 bank = $bank, account = IF ($account ?? NONE) = NONE THEN NONE
                           ELSE type::record('bank_account', $account) END,
                 number = $number, amount = type::decimal($amount),
                 currency = $currency, due_on = $due_on, state = $state,
                 note = $note ?? NONE, created_by = $by;";
    let from_series = kind == "issued" && given.is_none();
    let _one_at_a_time = if from_series {
        series::ensure(
            handle,
            series::NewSeries {
                key: series_key.clone(),
                prefix: "CHK".into(),
                padding: 4,
                reset: series::Reset::Yearly,
                show_period: true,
            },
        )
        .await?;
        Some(series::hold(handle).await)
    } else {
        None
    };
    let take = if from_series {
        let period = series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone());
        series::taking(&series_key, &period, "number")?
    } else {
        String::new()
    };
    let number = if from_series {
        None
    } else {
        Some(
            given
                .ok_or_else(|| AppError::new("bank.received_needs_a_number").on_field("number"))?,
        )
    };
    let mut written = handle
        .guarded(format!("{take} {body}"))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("kind", kind)
        .bind("partner", partner)
        .bind("bank", bank)
        .bind("account", account.as_ref().map(|row| row.id.clone()))
        .bind("amount", amount.to_string())
        .bind("currency", currency)
        .bind("due_on", due_on)
        .bind("state", state.to_string())
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone());
    if let Some(number) = number {
        written = written.bind("number", number);
    }
    written.run().await.map_err(|err| {
        if err.code == "db.duplicate" {
            AppError::conflict("bank.cheque_recorded").on_field("number")
        } else {
            err
        }
    })?;
    get(handle, &id).await
}

const LEAF_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     record::id(account) AS account, \
     IF cheque = NONE THEN NONE ELSE record::id(cheque) END AS cheque, \
     number, state, version";

async fn leaf_for_cheque(handle: &Handle, id: &str) -> Result<Option<ChequeLeaf>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LEAF_FIELDS} FROM cheque_leaf
             WHERE cheque = type::record('cheque', $id) AND {READ_IN} LIMIT 1"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn layout(account: Option<&Account>) -> serde_json::Value {
    serde_json::json!({
        "date": {
            "top": account.map_or(10, |row| row.cheque_date_top),
            "left": account.map_or(140, |row| row.cheque_date_left),
        },
        "payee": {
            "top": account.map_or(30, |row| row.cheque_payee_top),
            "left": account.map_or(20, |row| row.cheque_payee_left),
        },
        "amount": {
            "top": account.map_or(30, |row| row.cheque_amount_top),
            "left": account.map_or(140, |row| row.cheque_amount_left),
        },
        "words": {
            "top": account.map_or(50, |row| row.cheque_words_top),
            "left": account.map_or(20, |row| row.cheque_words_left),
        },
        "memo": {
            "top": account.map_or(70, |row| row.cheque_memo_top),
            "left": account.map_or(20, |row| row.cheque_memo_left),
        },
        "printStub": account.is_some_and(|row| row.cheque_print_stub),
    })
}

async fn leaf_view(
    handle: &Handle,
    cheque: Option<&Cheque>,
    leaf: Option<&ChequeLeaf>,
    account: Option<&Account>,
    language: Option<&str>,
) -> Result<serde_json::Value> {
    let amount_words = match cheque {
        Some(cheque) => {
            let places = crate::statement::places(handle, &cheque.currency).await?;
            crate::words::amount_in_words_at_places(
                cheque.amount,
                &cheque.currency,
                language.unwrap_or("en"),
                places,
            )
        }
        None => String::new(),
    };
    let positions = layout(account);
    let print_stub = positions["printStub"] == serde_json::json!(true);
    Ok(serde_json::json!({
        "id": leaf.map(|row| row.id.clone()),
        "number": leaf.map(|row| row.number.clone())
            .or_else(|| cheque.map(|row| row.number.clone()))
            .unwrap_or_default(),
        "state": leaf.map(|row| row.state.clone()),
        "cheque": cheque.map(|row| row.id.clone()),
        "date": cheque.map(|row| row.due_on.clone()).unwrap_or_default(),
        "payee": cheque.and_then(|row| row.partner_name.clone()).unwrap_or_default(),
        "amount": cheque.map(|row| format!("{} {}", row.amount, row.currency)).unwrap_or_default(),
        "amountWords": amount_words,
        "memo": cheque.and_then(|row| row.note.clone()).unwrap_or_default(),
        "layout": positions,
        "stub": if print_stub {
            serde_json::json!({
                "number": leaf.map(|row| row.number.clone()).unwrap_or_default(),
                "date": cheque.map(|row| row.due_on.clone()).unwrap_or_default(),
                "payee": cheque.and_then(|row| row.partner_name.clone()).unwrap_or_default(),
                "amount": cheque.map(|row| format!("{} {}", row.amount, row.currency)).unwrap_or_default(),
                "memo": cheque.and_then(|row| row.note.clone()).unwrap_or_default(),
            })
        } else {
            serde_json::Value::Null
        },
    }))
}

/// The cheque as a printed leaf: its number, payee, amount and due day.
pub async fn sheet(handle: &Handle, id: &str, language: Option<&str>) -> Result<serde_json::Value> {
    let cheque = get(handle, id).await?;
    let leaf = leaf_for_cheque(handle, id).await?;
    let account_id = cheque
        .account
        .as_deref()
        .or(leaf.as_ref().map(|row| row.account.as_str()));
    let account = match account_id {
        Some(id) => Some(crate::banking::account(handle, id).await?),
        None => None,
    };
    let number = leaf
        .as_ref()
        .map(|row| row.number.clone())
        .unwrap_or_else(|| cheque.number.clone());
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let heading = vec![
        line("bank.field.number", number),
        line("bank.field.kind", cheque.kind.clone()),
        line("bank.field.bank", cheque.bank.clone()),
        line(
            "bank.field.partner",
            cheque.partner_name.clone().unwrap_or_default(),
        ),
        line("bank.field.due_on", cheque.due_on.clone()),
    ];
    let places = crate::statement::places(handle, &cheque.currency).await?;
    let closing = vec![
        line(
            "bank.field.amount",
            format!("{} {}", cheque.amount, cheque.currency),
        ),
        line(
            "bank.field.amount_words",
            crate::words::amount_in_words_at_places(
                cheque.amount,
                &cheque.currency,
                language.unwrap_or("en"),
                places,
            ),
        ),
    ];
    let printed =
        xlarge_platform::document_words::printed(handle, "bank", language, heading, closing)
            .await?;
    let view = leaf_view(
        handle,
        Some(&cheque),
        leaf.as_ref(),
        account.as_ref(),
        language,
    )
    .await?;
    Ok(serde_json::json!({ "rows": [cheque], "printed": printed, "leaves": [view] }))
}

/// Every printed or void leaf in one account's book, oldest first.
pub async fn leaves(
    handle: &Handle,
    account_id: &str,
    language: Option<&str>,
) -> Result<Vec<serde_json::Value>> {
    let account = crate::banking::account(handle, account_id).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LEAF_FIELDS} FROM cheque_leaf
             WHERE account = type::record('bank_account', $account) AND {READ_IN}
             ORDER BY created_at, id"
        ))
        .bind(("account", account.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ChequeLeaf> = response.take(0).map_err(AppError::from)?;
    let mut out = Vec::with_capacity(rows.len());
    for leaf in rows {
        let cheque = match &leaf.cheque {
            Some(id) => Some(get(handle, id).await?),
            None => None,
        };
        out.push(
            leaf_view(
                handle,
                cheque.as_ref(),
                Some(&leaf),
                Some(&account),
                language,
            )
            .await?,
        );
    }
    Ok(out)
}

fn first_number(text: Option<&str>) -> Result<(Option<i64>, usize)> {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok((None, 1));
    };
    if text.len() > 32 || !text.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::new("bank.bad_cheque_number").on_field("firstNumber"));
    }
    let number = text
        .parse::<i64>()
        .ok()
        .filter(|number| *number >= 1)
        .ok_or_else(|| AppError::new("bank.bad_cheque_number").on_field("firstNumber"))?;
    Ok((Some(number), text.len()))
}

async fn payments_to_print(ctx: &Ctx, account: &Account, ids: &[String]) -> Result<Vec<Cheque>> {
    let handle = ctx.handle();
    if ids.is_empty() {
        let (open, companies) = company::bound(handle);
        let mut response = handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT {FIELDS} FROM cheque
                 WHERE account = type::record('bank_account', $account)
                   AND kind = 'issued' AND {READ_IN} ORDER BY due_on, id"
            ))
            .bind(("account", account.id.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?;
        let rows: Vec<Cheque> = response.take(0).map_err(AppError::from)?;
        let mut open = Vec::new();
        for row in rows {
            if leaf_for_cheque(handle, &row.id).await?.is_none() {
                open.push(row);
            }
        }
        return Ok(open);
    }
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let id = id.trim();
        if rows.iter().any(|row: &Cheque| row.id == id) {
            return Err(AppError::new("bank.cheque_repeated").on_field("cheques"));
        }
        let row = get(handle, id).await?;
        if row.kind != "issued" || row.account.as_deref() != Some(account.id.as_str()) {
            return Err(AppError::new("bank.cheque_not_on_account").on_field("cheques"));
        }
        if leaf_for_cheque(handle, id).await?.is_some() {
            return Err(AppError::conflict("bank.cheque_already_printed").on_field("cheques"));
        }
        rows.push(row);
    }
    Ok(rows)
}

/// Print a batch in the order given, or in due order when no ids are given.
/// An empty first number takes the account's current next number inside the
/// transaction, so concurrent automatic batches receive disjoint ranges.
pub async fn print_prenumbered(ctx: &Ctx, input: PrintPrenumbered) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let account = crate::banking::account(handle, &input.id).await?;
    if !account.prenumbered_cheques {
        return Err(AppError::new("bank.cheques_not_prenumbered").on_field("id"));
    }
    let (first, width) = first_number(input.first_number.as_deref())?;
    let rows = payments_to_print(ctx, &account, &input.cheques).await?;
    if rows.is_empty() {
        return Err(AppError::new("bank.no_cheques_to_print").on_field("cheques"));
    }
    let count = i64::try_from(rows.len())
        .map_err(|_| AppError::new("bank.bad_cheque_number").on_field("firstNumber"))?;
    first
        .unwrap_or(account.next_cheque_number)
        .checked_add(count - 1)
        .ok_or_else(|| AppError::new("bank.bad_cheque_number").on_field("firstNumber"))?;
    let leaf_ids: Vec<String> = rows.iter().map(|_| ids::new_id()).collect();
    let mut statements = String::new();
    for index in 0..rows.len() {
        statements.push_str(&format!(
            "LET $digits_{index} = <string>($start + {index});
             LET $number_{index} = IF $width > string::len($digits_{index})
                 THEN string::repeat('0', $width - string::len($digits_{index})) + $digits_{index}
                 ELSE $digits_{index} END;
             CREATE type::record('cheque_leaf', $leaf_{index}) SET
                 company = type::record('company', $company),
                 account = type::record('bank_account', $account),
                 cheque = type::record('cheque', $cheque_{index}),
                 number = $number_{index}, state = 'printed', created_by = $by;"
        ));
    }
    let body = format!(
        "LET $book = (SELECT next_cheque_number AS next,
                 prenumbered_cheques AS prenumbered
             FROM type::record('bank_account', $account) WHERE {READ_IN})[0];
         IF $book = NONE {{ THROW '{{\"code\":\"bank.no_such_account\",\"field\":\"id\"}}' }};
         IF $book.prenumbered != true {{ THROW '{{\"code\":\"bank.cheques_not_prenumbered\",\"field\":\"id\"}}' }};
         IF ($first ?? NONE) != NONE AND ($first ?? NONE) < $book.next {{ THROW '{{\"code\":\"bank.cheque_number_used\",\"field\":\"firstNumber\"}}' }};
         LET $start = ($first ?? NONE) ?? $book.next;
         LET $moved = (UPDATE type::record('bank_account', $account) SET
                 next_cheque_number = $start + {count}, version = version + 1
             WHERE {READ_IN} RETURN VALUE id);
         IF array::len($moved) = 0 {{ THROW '{{\"code\":\"bank.no_such_account\",\"field\":\"id\"}}' }};
         {statements}"
    );
    // The embedded engine can lose one of two updates to the counter row. Its
    // writers take this process's turn; a second server is retried by `guarded`.
    let _turn = series::hold(handle).await;
    let (open, companies) = company::bound(handle);
    let mut written = handle
        .guarded(body)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("account", account.id.clone())
        .bind("company", account.company.clone())
        .bind("first", first)
        .bind("width", width)
        .bind("by", ctx.principal().user.clone());
    for (index, row) in rows.iter().enumerate() {
        written = written
            .bind(format!("leaf_{index}"), leaf_ids[index].clone())
            .bind(format!("cheque_{index}"), row.id.clone());
    }
    written.run().await.map_err(|err| {
        if err.code == "db.duplicate" {
            AppError::conflict("bank.cheque_number_used").on_field("firstNumber")
        } else {
            err
        }
    })?;
    let mut printed = Vec::with_capacity(rows.len());
    for row in &rows {
        let leaf = leaf_for_cheque(handle, &row.id)
            .await?
            .ok_or_else(|| AppError::internal("bank.cheque_leaf_not_created"))?;
        printed.push(
            leaf_view(
                handle,
                Some(row),
                Some(&leaf),
                Some(&account),
                input.language.as_deref(),
            )
            .await?,
        );
    }
    Ok(serde_json::json!({ "rows": printed }))
}

/// Void a leaf without deleting it or moving the account's next number back.
pub async fn void_leaf(ctx: &Ctx, input: VoidLeaf) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let account = crate::banking::account(handle, &input.id).await?;
    let number = input.number.trim().to_string();
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::new("bank.bad_cheque_number").on_field("number"));
    }
    let (open, companies) = company::bound(handle);
    let found = {
        let mut response = handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT {LEAF_FIELDS} FROM cheque_leaf
                 WHERE account = type::record('bank_account', $account)
                   AND number = $number AND {READ_IN} ORDER BY id LIMIT 1"
            ))
            .bind(("account", account.id.clone()))
            .bind(("number", number.clone()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?;
        let row: Option<ChequeLeaf> = response.take(0).map_err(AppError::from)?;
        row.ok_or_else(|| AppError::not_found("bank.no_such_cheque_leaf").on_field("number"))?
    };
    if found.state != "void" {
        handle
            .guarded(format!(
                "LET $voided = (UPDATE type::record('cheque_leaf', $id) SET
                     state = 'void', voided_by = $by, voided_at = time::now(),
                     version = version + 1
                 WHERE state = 'printed' AND {READ_IN} RETURN VALUE id);
                 LET $state = (SELECT VALUE state FROM type::record('cheque_leaf', $id))[0];
                 IF $state != 'void' {{ THROW '{{\"code\":\"bank.stale\",\"field\":\"version\"}}' }};"
            ))
            .bind("xl_open", open)
            .bind("xl_companies", &companies)
            .bind("id", found.id.clone())
            .bind("by", ctx.principal().user.clone())
            .run()
            .await?;
    }
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LEAF_FIELDS} FROM type::record('cheque_leaf', $id) WHERE {READ_IN}"
        ))
        .bind(("id", found.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let leaf: Option<ChequeLeaf> = response.take(0).map_err(AppError::from)?;
    let leaf = leaf.ok_or_else(|| AppError::not_found("bank.no_such_cheque_leaf"))?;
    let cheque = match &leaf.cheque {
        Some(id) => Some(get(handle, id).await?),
        None => None,
    };
    leaf_view(
        handle,
        cheque.as_ref(),
        Some(&leaf),
        Some(&account),
        input.language.as_deref(),
    )
    .await
}

pub async fn move_to(ctx: &Ctx, input: ChequeMove) -> Result<Cheque> {
    let handle = ctx.handle();
    let found = get(handle, &input.id).await?;
    let seen = input
        .from
        .as_deref()
        .map(str::trim)
        .unwrap_or(found.state.as_str())
        .to_string();
    if found.version != input.version || found.state != seen {
        return Err(AppError::conflict("bank.stale").on_field("version"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('cheque', $id) SET state = $to,
                 version = version + 1
             WHERE version = $version AND state = $from AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"bank.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("to", input.to.trim().to_string())
        .bind("version", input.version)
        .bind("from", found.state.clone())
        .run()
        .await?;
    get(handle, &found.id).await
}

/// Each kind and state's count and total, worked out (464).
pub async fn totals(handle: &Handle) -> Result<Vec<ChequeTotal>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT kind, state, currency, <string> amount AS amount FROM cheque WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mut by: BTreeMap<(String, String, String), (i64, Decimal)> = BTreeMap::new();
    for row in rows {
        let key = (
            row["kind"].as_str().unwrap_or_default().to_string(),
            row["state"].as_str().unwrap_or_default().to_string(),
            row["currency"].as_str().unwrap_or_default().to_string(),
        );
        let amount: Decimal = row["amount"]
            .as_str()
            .and_then(|text| text.parse().ok())
            .unwrap_or_default();
        let at = by.entry(key).or_default();
        at.0 += 1;
        at.1 += amount;
    }
    Ok(by
        .into_iter()
        .map(|((kind, state, currency), (count, total))| ChequeTotal {
            id: format!("{kind}.{state}.{currency}"),
            kind,
            state,
            currency,
            count,
            total,
        })
        .collect())
}

/// Cheques due in the coming week and not yet settled, told to the owner and
/// the accountant of the cheque's company once each.
pub async fn due_notice(ctx: &Ctx) -> Result<usize> {
    let handle = ctx.handle();
    let today = ctx.today();
    let until = (today.date + chrono::Duration::days(7)).to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM cheque
             WHERE state IN ['portfolio', 'deposited', 'issued']
               AND due_on >= $today AND due_on <= $until AND {READ_IN}"
        ))
        .bind(("today", today.date.to_string()))
        .bind(("until", until))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let due: Vec<Cheque> = response.take(0).map_err(AppError::from)?;
    for cheque in &due {
        let company = xlarge_platform::identity::company_of(handle, &cheque.company).await?;
        let told = [Role::Owner, Role::Accountant];
        for role in notify::roles_to_tell(handle, &cheque.company, &told).await? {
            let mut message = notify::Message::to(notify::To::Role(role), "bank.alert.cheque_due")
                .with(serde_json::json!({
                    "number": cheque.number, "dueOn": cheque.due_on,
                    "amount": cheque.amount.to_string(), "currency": cheque.currency,
                    "company": company.name,
                }))
                .pointing_at("screen:bank.cheques")
                .in_company(cheque.company.clone());
            message.rule = Some("bank.cheque_due".into());
            message.about = Some(format!("{}:{}", cheque.id, role.as_str()));
            notify::raise(handle, message).await?;
        }
    }
    Ok(due.len())
}

pub(crate) async fn linked_account(
    handle: &Handle,
    named_account: Option<String>,
    bank: &str,
) -> Result<Option<Account>> {
    Ok(match named_account {
        Some(id) => Some(crate::banking::account(handle, &id).await?),
        None => match crate::banking::account(handle, bank).await {
            Ok(found) => Some(found),
            Err(err) if err.code == "bank.no_such_account" => None,
            Err(err) => return Err(err),
        },
    })
}
