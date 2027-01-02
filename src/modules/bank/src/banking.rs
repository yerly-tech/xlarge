//! Bank accounts, statement lines and their matching (spec 028).
//!
//! A line with the bank's own id is kept once per account (docs/invariants.md
//! 472); one without is told apart by its day, amount, description and the
//! bank's running balance, only where there is one — two real payments of one
//! amount on one day both stay, and a file loaded twice is the platform
//! import's to catch, by its digest (2026-10-03). A match records
//! the payment on the invoice, which the posting run carries to the ledger;
//! undoing it voids that payment; the journal is never edited (460, 465–468).

use std::sync::atomic::{AtomicBool, Ordering};

use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::money::Rounding;
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::model::{
    Account, AccountChange, At, BulkMatching, ChequeSettingsChange, Line, LineFilter, Matching,
    NewAccount, NewLine, Suggestion, Summary,
};

tokio::task_local! {
    /// Test-only: the next `confirm` fails once. Scoped to the task, so two
    /// bulk-match tests running side by side arm their own world's failure and
    /// never share one (bank/tests/rules.rs). Production never arms it, so a
    /// confirm there never sees it.
    static FAIL_NEXT_CONFIRM: AtomicBool;
}

/// Run `fut` with the next confirm failing once, so a bulk match can show it
/// kept going. Off again when `fut` returns; production never calls this.
pub async fn with_fail_next_confirm<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    FAIL_NEXT_CONFIRM.scope(AtomicBool::new(true), fut).await
}

const ACCOUNT_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     name, bank, iban, currency, ledger_account, \
     prenumbered_cheques ?? false AS prenumbered_cheques, \
     next_cheque_number ?? 1 AS next_cheque_number, \
     cheque_date_top ?? 10 AS cheque_date_top, cheque_date_left ?? 140 AS cheque_date_left, \
     cheque_payee_top ?? 30 AS cheque_payee_top, cheque_payee_left ?? 20 AS cheque_payee_left, \
     cheque_amount_top ?? 30 AS cheque_amount_top, cheque_amount_left ?? 140 AS cheque_amount_left, \
     cheque_words_top ?? 50 AS cheque_words_top, cheque_words_left ?? 20 AS cheque_words_left, \
     cheque_memo_top ?? 70 AS cheque_memo_top, cheque_memo_left ?? 20 AS cheque_memo_left, \
     cheque_print_stub ?? false AS cheque_print_stub, archived, version";

const LINE_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, account.iban AS account, \
     account.name AS account_name, account.currency AS currency, bank_id, day, amount, direction, \
     description, counterparty, balance, state, invoice, payment, fn::who(decided_by) AS decided_by, version, \
     state = 'open' AS open, state = 'ignored' AS ignored";

pub(crate) fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// An IBAN without its spaces, in capitals — or refused: its form, 26
/// characters for a Turkish one, and its mod-97 check digits (ISO 13616).
pub fn iban_of(typed: &str) -> Result<String> {
    let refused = || AppError::new("bank.bad_iban").on_field("iban");
    let iban: String = typed
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let shaped = iban.len() >= 15
        && iban.len() <= 34
        && iban[..2].chars().all(|c| c.is_ascii_alphabetic())
        && iban[2..4].chars().all(|c| c.is_ascii_digit())
        && iban[4..].chars().all(|c| c.is_ascii_alphanumeric());
    if !shaped || (iban.starts_with("TR") && iban.len() != 26) {
        return Err(refused());
    }
    // The first four characters to the end, letters as numbers from ten, and
    // the whole taken modulo 97 a digit at a time: one is a right IBAN.
    let rearranged = format!("{}{}", &iban[4..], &iban[..4]);
    let mut rest: u32 = 0;
    for c in rearranged.chars() {
        let value = c.to_digit(36).ok_or_else(refused)?;
        let digits = if value >= 10 { 100 } else { 10 };
        rest = (rest * digits + value) % 97;
    }
    if rest != 1 {
        return Err(refused());
    }
    Ok(iban)
}

pub async fn account(handle: &Handle, id: &str) -> Result<Account> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ACCOUNT_FIELDS} FROM type::record('bank_account', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Account> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("bank.no_such_account").on_field("account"))
}

/// The account a statement row names: by its id, its IBAN, or its name when
/// one account has it — a spreadsheet says which account the way a person
/// would.
pub async fn account_named(handle: &Handle, said: &str) -> Result<Account> {
    if let Ok(found) = account(handle, said).await {
        return Ok(found);
    }
    let iban: String = said
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ACCOUNT_FIELDS} FROM bank_account
             WHERE (iban = $iban OR fn::fold_key(name) = fn::fold_key($name)) AND {READ_IN}
             LIMIT 2"
        ))
        .bind(("iban", iban))
        .bind(("name", said.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Account> = response.take(0).map_err(AppError::from)?;
    match <[Account; 1]>::try_from(found) {
        Ok([one]) => Ok(one),
        Err(_) => Err(AppError::not_found("bank.no_such_account").on_field("account")),
    }
}

pub async fn accounts(handle: &Handle, page: Page) -> Result<Listing<Account>> {
    let mut conditions: Vec<&'static str> = vec!["archived = false", READ_IN];
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(name) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(bank) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(iban) CONTAINS fn::fold_key($query))",
        );
    }
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "bank_account",
            fields: ACCOUNT_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Account| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub async fn add_account(ctx: &Ctx, input: NewAccount) -> Result<Account> {
    let handle = ctx.handle();
    let name =
        tidy(Some(input.name)).ok_or_else(|| AppError::new("field.required").on_field("name"))?;
    let bank =
        tidy(Some(input.bank)).ok_or_else(|| AppError::new("field.required").on_field("bank"))?;
    let iban = iban_of(&input.iban)?;
    // The lira unless given (474).
    let currency = tidy(input.currency)
        .unwrap_or_else(|| "TRY".into())
        .to_ascii_uppercase();
    let ledger = input.ledger_account.trim().to_ascii_uppercase();
    if !xlarge_module_accounting::published::account_in_use(handle, &ledger).await? {
        return Err(AppError::not_found("bank.no_such_ledger_account")
            .with("code", &ledger)
            .on_field("ledgerAccount"));
    }
    let id = ids::new_id();
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "CREATE type::record('bank_account', $id) SET
                 company = type::record('company', $company),
                 name = $name, bank = $bank,
                 iban = $iban, currency = $currency, ledger_account = $ledger;",
        )
        .bind("id", id.clone())
        .bind("company", company)
        .bind("name", name)
        .bind("bank", bank)
        .bind("iban", iban)
        .bind("currency", currency)
        .bind("ledger", ledger)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::conflict("bank.iban_taken").on_field("iban")
            } else {
                err
            }
        })?;
    account(handle, &id).await
}

pub async fn change_account(ctx: &Ctx, change: AccountChange) -> Result<Account> {
    let handle = ctx.handle();
    let was = account(handle, &change.id).await?;
    let name =
        tidy(Some(change.name)).ok_or_else(|| AppError::new("field.required").on_field("name"))?;
    let bank =
        tidy(Some(change.bank)).ok_or_else(|| AppError::new("field.required").on_field("bank"))?;
    let ledger = change.ledger_account.trim().to_ascii_uppercase();
    if !xlarge_module_accounting::published::account_in_use(handle, &ledger).await? {
        return Err(AppError::not_found("bank.no_such_ledger_account")
            .with("code", &ledger)
            .on_field("ledgerAccount"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('bank_account', $id) SET
                 name = $name, bank = $bank, ledger_account = $ledger,
                 archived = $archived, version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"bank.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", was.id.clone())
        .bind("name", name)
        .bind("bank", bank)
        .bind("ledger", ledger)
        .bind("archived", change.archived)
        .bind("version", change.version)
        .run()
        .await?;
    account(handle, &was.id).await
}

pub async fn change_cheque_settings(ctx: &Ctx, change: ChequeSettingsChange) -> Result<Account> {
    let handle = ctx.handle();
    let was = account(handle, &change.id).await?;
    if change.next_cheque_number < 1 {
        return Err(AppError::new("bank.bad_cheque_number").on_field("nextChequeNumber"));
    }
    if change.next_cheque_number < was.next_cheque_number {
        return Err(AppError::conflict("bank.cheque_number_used").on_field("nextChequeNumber"));
    }
    for (value, field) in [
        (change.cheque_date_top, "chequeDateTop"),
        (change.cheque_date_left, "chequeDateLeft"),
        (change.cheque_payee_top, "chequePayeeTop"),
        (change.cheque_payee_left, "chequePayeeLeft"),
        (change.cheque_amount_top, "chequeAmountTop"),
        (change.cheque_amount_left, "chequeAmountLeft"),
        (change.cheque_words_top, "chequeWordsTop"),
        (change.cheque_words_left, "chequeWordsLeft"),
        (change.cheque_memo_top, "chequeMemoTop"),
        (change.cheque_memo_left, "chequeMemoLeft"),
    ] {
        if value < 0 {
            return Err(AppError::new("bank.bad_cheque_offset").on_field(field));
        }
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('bank_account', $id) SET
                 prenumbered_cheques = $prenumbered, next_cheque_number = $next,
                 cheque_date_top = $date_top, cheque_date_left = $date_left,
                 cheque_payee_top = $payee_top, cheque_payee_left = $payee_left,
                 cheque_amount_top = $amount_top, cheque_amount_left = $amount_left,
                 cheque_words_top = $words_top, cheque_words_left = $words_left,
                 cheque_memo_top = $memo_top, cheque_memo_left = $memo_left,
                 cheque_print_stub = $print_stub, version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"bank.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", was.id.clone())
        .bind("prenumbered", change.prenumbered_cheques)
        .bind("next", change.next_cheque_number)
        .bind("date_top", change.cheque_date_top)
        .bind("date_left", change.cheque_date_left)
        .bind("payee_top", change.cheque_payee_top)
        .bind("payee_left", change.cheque_payee_left)
        .bind("amount_top", change.cheque_amount_top)
        .bind("amount_left", change.cheque_amount_left)
        .bind("words_top", change.cheque_words_top)
        .bind("words_left", change.cheque_words_left)
        .bind("memo_top", change.cheque_memo_top)
        .bind("memo_left", change.cheque_memo_left)
        .bind("print_stub", change.cheque_print_stub)
        .bind("version", change.version)
        .run()
        .await?;
    account(handle, &was.id).await
}

pub async fn line(handle: &Handle, id: &str) -> Result<Line> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM type::record('bank_line', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Line> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("bank.no_such_line").on_field("id"))
}

/// A page of lines, the latest day first: the open ones unless asked.
pub async fn lines(handle: &Handle, page: Page, filter: LineFilter) -> Result<Listing<Line>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.state).as_deref() {
        Some("all") => {}
        Some(state) => {
            conditions.push("state = $state");
            binds.push(("state", serde_json::json!(state)));
        }
        None => conditions.push("state = 'open'"),
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(description) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(counterparty ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "bank_line",
            fields: LINE_FIELDS,
            order_by: "day",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Line| Cursor::at(row.day.clone(), row.id.clone()),
    )
    .await
}

/// A line the bank gave: by hand, through the action API, or a row of a
/// spreadsheet loaded through the platform's import.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<Line> {
    let handle = ctx.handle();
    let found = account_named(handle, &input.account).await?;
    let day = chrono::NaiveDate::parse_from_str(input.day.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("bank.bad_day").on_field("day"))?
        .to_string();
    let (amount, direction) = match tidy(input.direction).as_deref() {
        Some("in") => (input.amount.abs(), "in"),
        Some("out") => (input.amount.abs(), "out"),
        Some(_) => return Err(AppError::new("bank.no_such_direction").on_field("direction")),
        None if input.amount < Decimal::ZERO => (-input.amount, "out"),
        None => (input.amount, "in"),
    };
    let places = crate::statement::places(handle, &found.currency).await?;
    let amount = Rounding::HalfUp.apply(amount, places);
    if amount.is_zero() {
        return Err(AppError::new("bank.amount_is_nought").on_field("amount"));
    }
    let balance = input
        .balance
        .map(|balance| Rounding::HalfUp.apply(balance, places));
    let description = tidy(input.description).unwrap_or_default();
    let bank_id = tidy(input.bank_id);
    // Told apart without the bank's id only where the bank's balance after it
    // says which line it is.
    let fingerprint = match (&bank_id, balance) {
        (None, Some(balance)) => Some(hex::encode(Sha256::digest(
            format!(
                "{}|{day}|{direction}|{}|{}|{}",
                found.id,
                amount.normalize(),
                description,
                balance.normalize()
            )
            .as_bytes(),
        ))),
        _ => None,
    };
    let id = ids::new_id();
    // The line takes the account's company, not the company the session is
    // working in (spec 189).
    let company = company::write_company(handle, Some(&found.company))?;
    let written = handle
        .guarded(
            "CREATE type::record('bank_line', $id) SET
                 company = type::record('company', $company),
                 account = type::record('bank_account', $account), bank_id = $bank_id ?? NONE,
                 day = $day, amount = type::decimal($amount), direction = $direction,
                 description = $description, counterparty = $counterparty ?? NONE,
                 balance = IF ($balance ?? NONE) = NONE THEN NONE ELSE type::decimal($balance) END,
                 fingerprint = $fingerprint ?? NONE;",
        )
        .bind("id", id.clone())
        .bind("company", company)
        .bind("account", found.id.clone())
        .bind("bank_id", bank_id)
        .bind("day", day)
        .bind("amount", amount.to_string())
        .bind("direction", direction.to_string())
        .bind("description", description)
        .bind("counterparty", tidy(input.counterparty))
        .bind("balance", balance.map(|balance| balance.to_string()))
        .bind("fingerprint", fingerprint)
        .run()
        .await;
    match written {
        Ok(_) => line(handle, &id).await,
        // Already recorded: the line as it was, nothing added (472).
        Err(err) if err.code == "db.duplicate" => Err(AppError::conflict("bank.line_recorded")),
        Err(err) => Err(err),
    }
}

/// The line an account has under one id, as far as a file can tell it.
#[derive(Debug, serde::Deserialize, surrealdb::types::SurrealValue)]
pub(crate) struct Recorded {
    pub day: String,
    pub direction: String,
    pub amount: Decimal,
    pub description: String,
}

pub(crate) async fn recorded(
    handle: &Handle,
    account: &str,
    bank_id: &str,
) -> Result<Option<Recorded>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT day, direction, amount, description FROM bank_line \
             WHERE account = type::record('bank_account', $account) AND bank_id = $bank_id \
             AND {READ_IN} LIMIT 1"
        ))
        .bind(("account", account.to_string()))
        .bind(("bank_id", bank_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// How many lines are which, worked out (462).
pub async fn summary(handle: &Handle) -> Result<Summary> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT state, count() AS n FROM bank_line WHERE {READ_IN} GROUP BY state"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mut out = Summary::default();
    for row in rows {
        let n = row["n"].as_i64().unwrap_or(0);
        match row["state"].as_str() {
            Some("open") => out.open = n,
            Some("matched") => out.matched = n,
            Some("ignored") => out.ignored = n,
            _ => {}
        }
    }
    Ok(out)
}

/// The words of a name, folded, without the company forms that say nothing.
fn words(name: &str) -> Vec<String> {
    const SAY_NOTHING: [&str; 8] = ["ltd", "sti", "as", "a", "s", "gmbh", "inc", "co"];
    name.split(|c: char| !c.is_alphanumeric())
        .map(xlarge_platform::import::fold)
        .filter(|word| !word.is_empty() && !SAY_NOTHING.contains(&word.as_str()))
        .collect()
}

/// How close a counterparty's name is to a customer's, from 0 to 50.
fn name_score(counterparty: Option<&str>, customer: &str) -> i64 {
    let theirs = words(customer);
    if theirs.is_empty() {
        return 0;
    }
    let said = words(counterparty.unwrap_or(""));
    let shared = theirs.iter().filter(|word| said.contains(word)).count();
    i64::try_from(shared * 50 / theirs.len()).unwrap_or(0)
}

/// The open invoices an open line may settle, worked out when asked (463).
/// Money in: a customer's invoice. Money out: a supplier's, where the
/// workspace has purchase (spec 142). The same amount and currency — another
/// currency is never suggested, and a line for less than what is open is not
/// a match — scored by how close the names are; none when no amount matches.
pub async fn suggestions(ctx: &Ctx, line_id: &str) -> Result<Vec<Suggestion>> {
    let found = line(ctx.handle(), line_id).await?;
    if found.state != "open" {
        return Ok(Vec::new());
    }
    let mut out: Vec<Suggestion> = Vec::new();
    if found.direction == "in" {
        for invoice in xlarge_module_invoice::published::open_receivables(ctx).await? {
            if invoice.currency != found.currency || invoice.open != found.amount {
                continue;
            }
            // A line pays an invoice of its own company only (spec 189).
            let company =
                xlarge_module_invoice::published::company_of(ctx.handle(), &invoice.id).await?;
            if company != found.company {
                continue;
            }
            out.push(Suggestion {
                id: format!("{}#{}", found.id, invoice.id),
                line: found.id.clone(),
                score: 50 + name_score(found.counterparty.as_deref(), &invoice.customer_name),
                invoice: invoice.id,
                number: invoice.number,
                customer_name: invoice.customer_name,
                currency: found.currency.clone(),
                open: invoice.open,
            });
        }
    } else if found.direction == "out" && ctx.workspace_has("purchase") {
        for invoice in xlarge_module_purchase::published::open_payables(ctx).await? {
            if invoice.currency != found.currency || invoice.open != found.amount {
                continue;
            }
            let company =
                xlarge_module_purchase::published::invoice_company(ctx.handle(), &invoice.id)
                    .await?;
            if company != found.company {
                continue;
            }
            out.push(Suggestion {
                id: format!("{}#{}", found.id, invoice.id),
                line: found.id.clone(),
                score: 50 + name_score(found.counterparty.as_deref(), &invoice.supplier_name),
                invoice: invoice.id,
                number: Some(invoice.number),
                customer_name: invoice.supplier_name,
                currency: found.currency.clone(),
                open: invoice.open,
            });
        }
    }
    out.sort_by(|a, b| b.score.cmp(&a.score).then(a.number.cmp(&b.number)));
    Ok(out)
}

fn stale(found: &Line, version: i64) -> Result<()> {
    if found.version != version {
        return Err(AppError::conflict("bank.stale").on_field("version"));
    }
    Ok(())
}

/// Whether `invoice` belongs to a company other than the line's.
///
/// An invoice this request cannot see is not another company: it is missing,
/// and the caller refuses it as a line that does not fit. Paying a company
/// this request can see, when it is not the line's, is `bank.other_company`.
async fn other_company(ctx: &Ctx, line: &Line, invoice: &str) -> Result<bool> {
    let company = if line.direction == "in" {
        match xlarge_module_invoice::published::company_of(ctx.handle(), invoice).await {
            Ok(company) => company,
            Err(err) if err.code == "invoice.no_such_invoice" => return Ok(false),
            Err(err) => return Err(err),
        }
    } else if line.direction == "out" && ctx.workspace_has("purchase") {
        match xlarge_module_purchase::published::invoice_company(ctx.handle(), invoice).await {
            Ok(company) => company,
            Err(err) if err.code == "purchase.no_such_invoice" => return Ok(false),
            Err(err) => return Err(err),
        }
    } else {
        return Ok(false);
    };
    Ok(company != line.company)
}

/// A match confirmed: the payment recorded on the invoice, once (465).
pub async fn confirm(ctx: &Ctx, input: Matching) -> Result<Line> {
    let handle = ctx.handle();
    let found = line(handle, &input.id).await?;
    stale(&found, input.version)?;
    if found.state != "open" {
        return Err(AppError::new("bank.line_not_open").on_field("state"));
    }
    if found.direction != "in" && found.direction != "out" {
        return Err(AppError::new("bank.only_money_in_pays_an_invoice").on_field("id"));
    }
    // Paying another company's invoice is an intercompany entry, never a
    // cross-company match (spec 189). Checked before the amount, so the
    // refusal names the company even when the amount would have fitted.
    if other_company(ctx, &found, input.invoice.trim()).await? {
        return Err(AppError::new("bank.other_company").on_field("invoice"));
    }
    let fits = suggestions(ctx, &found.id)
        .await?
        .into_iter()
        .any(|suggestion| suggestion.invoice == input.invoice.trim());
    if !fits {
        return Err(AppError::new("bank.invoice_does_not_fit").on_field("invoice"));
    }
    if FAIL_NEXT_CONFIRM
        .try_with(|fail| fail.swap(false, Ordering::SeqCst))
        .unwrap_or(false)
    {
        return Err(AppError::conflict("bank.stale").on_field("version"));
    }
    // Money in pays a customer's invoice. Money out pays a supplier's, the
    // same transfer, in this same transaction (spec 142).
    let reference = found.bank_id.clone().or(Some(found.description.clone()));
    struct Held {
        statement: String,
        bind: &'static str,
        values: serde_json::Value,
    }
    let (payment, recorded) = if found.direction == "in" {
        let (payment, written) = xlarge_module_invoice::published::transfer(
            ctx,
            input.invoice.trim(),
            &found.day,
            found.amount,
            reference,
        )
        .await?;
        (
            payment,
            Held {
                statement: written.statement.to_string(),
                bind: written.bind,
                values: written.values,
            },
        )
    } else {
        let (payment, written) = xlarge_module_purchase::published::transfer(
            ctx,
            input.invoice.trim(),
            &found.day,
            found.amount,
            reference,
        )
        .await?;
        (
            payment,
            Held {
                statement: written.statement,
                bind: written.bind,
                values: written.values,
            },
        )
    };
    // The line is taken by a statement that writes its own row at the version
    // the person saw and says whether it did, and the payment is recorded in
    // the same transaction. A second confirm, or the line set aside, at the
    // same moment writes the same row; the one run again is told the line
    // moved, and leaves no payment behind (465; spec 071).
    let (open, companies) = company::bound(handle);
    if let Err(error) = handle
        .guarded(format!(
            "LET $taken = (UPDATE type::record('bank_line', $id) SET state = 'matched',
                 invoice = $invoice, payment = $payment, decided_by = $by,
                 decided_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'open' AND {READ_IN} RETURN VALUE id);
             IF array::len($taken) = 0 {{ THROW '{LINE_MOVED}' }};
             {}",
            recorded.statement
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("invoice", input.invoice.trim().to_string())
        .bind("payment", payment)
        .bind("by", ctx.principal().user.clone())
        .bind("version", input.version)
        .bind(recorded.bind, recorded.values)
        .run()
        .await
    {
        // On 4.1 a single contested payment can use the retry budget.
        // Report a stale line only if the winning writer actually moved it.
        if error.code == "db.busy"
            && let Ok(current) = line(handle, &found.id).await
        {
            stale(&current, input.version)?;
        }
        return Err(error);
    }
    if found.direction == "in" {
        xlarge_module_invoice::published::refresh_paid_advance(ctx, input.invoice.trim()).await;
    }
    line(handle, &found.id).await
}

/// What a write to a line answers when the line moved after it was read: its
/// version is no longer the one the person saw.
const LINE_MOVED: &str = r#"{"code":"bank.stale","field":"version"}"#;

/// A match undone: its payment voided, which the posting run reverses — the
/// journal is never edited (466) — and the line open again (468). A payment
/// voided on its invoice already stays as it was voided, and the line alone is
/// opened.
pub async fn undo(ctx: &Ctx, at: At) -> Result<Line> {
    let handle = ctx.handle();
    let found = line(handle, &at.id).await?;
    stale(&found, at.version)?;
    if found.state != "matched" {
        return Err(AppError::new("bank.line_not_matched").on_field("state"));
    }
    let payment = found
        .payment
        .as_deref()
        .ok_or_else(|| AppError::internal("bank.match_names_its_payment"))?;
    let voiding = voided(ctx, &found, payment).await?;
    let live = voiding.is_some();
    if let Err(err) = open_again(ctx, &found, voiding).await {
        // Voided on the invoice since it was read here: a void is for good, so
        // the line is opened alone. Any other refusal stands.
        if err.outcome_is_unknown()
            || !live
            || !matches!(voided(ctx, &found, payment).await, Ok(None))
        {
            return Err(err);
        }
        open_again(ctx, &found, None).await?;
    }
    if found.direction == "in"
        && let Some(invoice) = &found.invoice
    {
        xlarge_module_invoice::published::refresh_paid_advance(ctx, invoice).await;
    }
    line(handle, &found.id).await
}

/// What another module's write needs to run inside this one's transaction.
struct Held {
    statement: String,
    bind: &'static str,
    values: serde_json::Value,
}

/// The write that voids a match's payment, or none when it is void already.
async fn voided(ctx: &Ctx, found: &Line, payment: &str) -> Result<Option<Held>> {
    let written = if found.direction == "out" {
        xlarge_module_purchase::published::transfer_voided(ctx, payment, "bank.match_undone")
            .await
            .map(|written| Held {
                statement: written.statement,
                bind: written.bind,
                values: written.values,
            })
    } else {
        xlarge_module_invoice::published::transfer_voided(ctx, payment, "bank.match_undone")
            .await
            .map(|written| Held {
                statement: written.statement.to_string(),
                bind: written.bind,
                values: written.values,
            })
    };
    match written {
        Ok(held) => Ok(Some(held)),
        Err(err)
            if matches!(
                err.code.as_str(),
                "invoice.already_voided" | "purchase.already_voided"
            ) =>
        {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Whether a matched line's payment was voided on its invoice, which the
/// line's screen says.
pub async fn payment_voided(ctx: &Ctx, found: &Line) -> Result<bool> {
    let Some(payment) = found.payment.as_deref() else {
        return Ok(false);
    };
    let live = if found.direction == "out" {
        xlarge_module_purchase::published::payment_is_live(ctx.handle(), payment).await?
    } else {
        xlarge_module_invoice::published::payment_is_live(ctx.handle(), payment).await?
    };
    Ok(!live)
}

/// The line opened and its payment voided in one transaction, so a payment is
/// never voided while its line still says matched (spec 071).
async fn open_again(ctx: &Ctx, found: &Line, voiding: Option<Held>) -> Result<()> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let voided = voiding.unwrap_or(Held {
        statement: String::new(),
        bind: "voided_payment",
        values: serde_json::Value::Null,
    });
    let result = handle
        .guarded(format!(
            "LET $opened = (UPDATE type::record('bank_line', $id) SET state = 'open',
                 invoice = NONE, payment = NONE, decided_by = $by, decided_at = time::now(),
                 version = version + 1
             WHERE version = $version AND state = 'matched' AND {READ_IN} RETURN VALUE id);
             IF array::len($opened) = 0 {{ THROW '{LINE_MOVED}' }};
             {}",
            voided.statement
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("by", ctx.principal().user.clone())
        .bind("version", found.version)
        .bind(voided.bind, voided.values)
        .run()
        .await;
    if let Err(err) = result {
        // Both the original undo and the line-only retry advance one version.
        if err.outcome_is_unknown()
            && let Ok(after) = line(handle, &found.id).await
            && after.version == found.version + 1
            && after.state == "open"
            && after.payment.is_none()
            && after.invoice.is_none()
        {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

/// A line ignored: nothing posted (467); opened again the same way.
pub async fn ignore(ctx: &Ctx, at: At, ignored: bool) -> Result<Line> {
    let handle = ctx.handle();
    let found = line(handle, &at.id).await?;
    stale(&found, at.version)?;
    let (from, to) = if ignored {
        ("open", "ignored")
    } else {
        ("ignored", "open")
    };
    if found.state != from {
        return Err(AppError::new("bank.line_cannot_move").on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('bank_line', $id) SET state = $to,
                 decided_by = $by, decided_at = time::now(), version = version + 1
             WHERE version = $version AND state = $from AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{LINE_MOVED}' }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", found.id.clone())
        .bind("from", from.to_string())
        .bind("to", to.to_string())
        .bind("by", ctx.principal().user.clone())
        .bind("version", at.version)
        .run()
        .await?;
    line(handle, &found.id).await
}

/// One line a bulk match could not confirm, with the code it refused.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchFailure {
    pub id: String,
    pub code: String,
}

/// What one bulk match did.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Matched {
    pub confirmed: usize,
    pub left: usize,
    pub failed: Vec<MatchFailure>,
}

/// Every open line matched to its best suggestion, when that scores at least
/// `min_score`; the others are left open (473). A confirm that fails is
/// recorded and the lines after it still run. Money out is included, and
/// settles a supplier invoice the same way (spec 142).
pub async fn match_all(ctx: &Ctx, input: BulkMatching) -> Result<Matched> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM bank_line
             WHERE state = 'open' AND {READ_IN} ORDER BY day, id"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let open: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut done = Matched::default();
    for id in open {
        let best = suggestions(ctx, &id).await?.into_iter().next();
        match best {
            Some(best) if best.score >= input.min_score => {
                let found = line(handle, &id).await?;
                match confirm(
                    ctx,
                    Matching {
                        id: found.id.clone(),
                        version: found.version,
                        invoice: best.invoice,
                    },
                )
                .await
                {
                    Ok(_) => done.confirmed += 1,
                    Err(err) => done.failed.push(MatchFailure {
                        id: found.id,
                        code: err.code,
                    }),
                }
            }
            _ => done.left += 1,
        }
    }
    Ok(done)
}

/// One suggestion by its id, `<line>#<invoice>`, with the line's version for
/// the screen that confirms it.
pub async fn proposed(ctx: &Ctx, id: &str) -> Result<crate::model::Proposed> {
    let (line_id, invoice) = id
        .split_once('#')
        .ok_or_else(|| AppError::not_found("bank.no_such_suggestion").on_field("id"))?;
    let found = line(ctx.handle(), line_id).await?;
    let suggestion = suggestions(ctx, line_id)
        .await?
        .into_iter()
        .find(|suggestion| suggestion.invoice == invoice)
        .ok_or_else(|| AppError::not_found("bank.no_such_suggestion").on_field("id"))?;
    Ok(crate::model::Proposed {
        id: suggestion.id,
        line: found.id,
        version: found.version,
        day: found.day,
        amount: found.amount,
        currency: found.currency,
        counterparty: found.counterparty,
        invoice: suggestion.invoice,
        number: suggestion.number,
        customer_name: suggestion.customer_name,
        score: suggestion.score,
    })
}
