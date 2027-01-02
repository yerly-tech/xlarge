//! Statements, worked out from the journal when they are read, never stored
//! (spec 027; docs/invariants.md 428, 429, 432–440): an account's balance, a
//! partner's balance and statement, the trial balance, the balance sheet and
//! the income statement, and the dashboard's receivables.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;

use crate::ledger::{self, a_day, tidy};
use crate::model::{Entry, LedgerKind};

/// A range of days: from the first of the year to today unless given. The
/// report reads one ledger, VUK unless the screen names TFRS/IFRS (spec 204).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Range {
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub ledger: LedgerKind,
}

/// The day a balance sheet is drawn at: today unless given.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct At {
    pub company: Option<String>,
    /// First month of the business year, 01 through 12.
    pub first_month: Option<String>,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub ledger: LedgerKind,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfPartner {
    /// The partner; none, and the statement is empty until one is chosen.
    #[serde(default, alias = "partner")]
    pub id: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub ledger: LedgerKind,
}

/// A label and value the printed page carries for the report's ledger.
fn ledger_printed(ledger: LedgerKind) -> (&'static str, String) {
    ("accounting.field.ledger", ledger.label().to_string())
}

fn range_of(ctx: &Ctx, range: Range) -> Result<(String, String)> {
    let today = ctx.today().to_string();
    let to = match tidy(range.to) {
        Some(day) => a_day(&day, "to")?,
        None => today.clone(),
    };
    let from = match tidy(range.from) {
        Some(day) => a_day(&day, "from")?,
        None => format!("{}-01-01", &to[..4]),
    };
    if from > to {
        return Err(AppError::new("accounting.range_backwards").on_field("from"));
    }
    Ok((from, to))
}

#[derive(Deserialize, SurrealValue)]
struct Kinded {
    code: String,
    name: String,
    kind: String,
}

async fn chart(handle: &Handle) -> Result<BTreeMap<String, Kinded>> {
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .conn()
        .query(format!("SELECT code, name, kind FROM account {timeout}"))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Kinded> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.code.clone(), row))
        .collect())
}

/// One account's movements and balance, as the trial balance lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Balance {
    pub code: String,
    pub name: String,
    pub kind: String,
    pub debit: Decimal,
    pub credit: Decimal,
    /// Debit less credit: a credit balance is below nought.
    pub balance: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialBalance {
    pub from: String,
    pub to: String,
    /// The one ledger this report read (spec 204).
    pub ledger: LedgerKind,
    pub rows: Vec<Balance>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub printed: serde_json::Value,
}

/// Account movements used by statement figures, without closing or carrying twice.
pub async fn statement_sums(
    ctx: &Ctx,
    range: Range,
) -> Result<BTreeMap<String, (Decimal, Decimal)>> {
    let ledger = range.ledger;
    let (from, to) = range_of(ctx, range)?;
    let entries = ledger::entries_in_ledger(ctx.handle(), Some(&from), &to, ledger).await?;
    Ok(sums(entries.iter().filter(|e| e.counts_in_balance())))
}

fn sums<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> BTreeMap<String, (Decimal, Decimal)> {
    let mut out: BTreeMap<String, (Decimal, Decimal)> = BTreeMap::new();
    for entry in entries {
        for line in &entry.lines {
            let at = out.entry(line.account.clone()).or_default();
            at.0 += line.debit;
            at.1 += line.credit;
        }
    }
    out
}

fn printed(rows: Vec<(&str, String)>) -> serde_json::Value {
    serde_json::Value::Array(
        rows.into_iter()
            .map(|(label, value)| serde_json::json!({ "label": label, "value": value }))
            .collect(),
    )
}

/// Every account that moved in the range, with its debits, credits and
/// balance; the totals' debits equal their credits.
pub async fn trial_balance(ctx: &Ctx, range: Range) -> Result<TrialBalance> {
    let ledger = range.ledger;
    trial_balance_in(ctx, range, ledger).await
}

/// The trial balance as a statutory output: always VUK, whatever ledger a
/// shared report query asks for (spec 204).
pub async fn statutory_trial_balance(ctx: &Ctx, range: Range) -> Result<TrialBalance> {
    trial_balance_in(ctx, range, LedgerKind::VUK).await
}

async fn trial_balance_in(ctx: &Ctx, range: Range, ledger: LedgerKind) -> Result<TrialBalance> {
    let handle = ctx.handle();
    let (from, to) = range_of(
        ctx,
        Range {
            from: range.from,
            to: range.to,
            ledger,
        },
    )?;
    let entries = ledger::entries_in_ledger(handle, Some(&from), &to, ledger).await?;
    let names = chart(handle).await?;
    let rows: Vec<Balance> = sums(&entries)
        .into_iter()
        .map(|(code, (debit, credit))| {
            let account = names.get(&code);
            Balance {
                name: account.map(|a| a.name.clone()).unwrap_or_default(),
                kind: account.map(|a| a.kind.clone()).unwrap_or_default(),
                code,
                debit,
                credit,
                balance: debit - credit,
            }
        })
        .collect();
    let debit: Decimal = rows.iter().map(|row| row.debit).sum();
    let credit: Decimal = rows.iter().map(|row| row.credit).sum();
    // The totals as the last row, so a screen and a file both carry them.
    let mut rows = rows;
    rows.push(Balance {
        code: String::new(),
        name: String::new(),
        kind: "total".into(),
        debit,
        credit,
        balance: debit - credit,
    });
    let places = places(ctx).await?;
    Ok(TrialBalance {
        printed: serde_json::json!({
            "heading": printed(vec![
                ("accounting.field.first_day", from.clone()),
                ("accounting.field.last_day", to.clone()),
                ledger_printed(ledger),
            ]),
            "closing": printed(vec![
                ("accounting.field.debit", money(debit, places)),
                ("accounting.field.credit", money(credit, places)),
            ]),
        }),
        from,
        to,
        ledger,
        rows,
        debit,
        credit,
    })
}

/// How many places a printed amount has: the workspace's own currency's.
async fn places(ctx: &Ctx) -> Result<u32> {
    xlarge_platform::money::base_places(ctx, xlarge_module_currency::published::places_of).await
}

fn money(amount: Decimal, places: u32) -> String {
    let mut shown = amount;
    shown.rescale(places);
    shown.to_string()
}

/// The owner and a manager, the group manager, read every company's books.
/// The door refuses the others first; this refuses a direct call the same way.
fn the_group(ctx: &Ctx) -> Result<()> {
    match ctx.role() {
        Role::Owner | Role::Manager => Ok(()),
        _ => Err(AppError::forbidden("accounting.not_the_group")),
    }
}

/// One company the group report names, in id order.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsolidatedCompany {
    pub id: String,
    pub name: String,
}

/// One company's debit, credit and balance inside a row.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsolidatedColumn {
    pub company: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub balance: Decimal,
}

/// One account across the group, or the total row (`kind` is `total`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsolidatedRow {
    pub code: String,
    pub name: String,
    pub kind: String,
    pub columns: Vec<ConsolidatedColumn>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub balance: Decimal,
}

/// The companies' books added: one column per company, then the total.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsolidatedTrialBalance {
    pub from: String,
    pub to: String,
    /// The one ledger every company's books were read in (spec 204).
    pub ledger: LedgerKind,
    pub companies: Vec<ConsolidatedCompany>,
    pub rows: Vec<ConsolidatedRow>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub printed: serde_json::Value,
}

#[derive(Deserialize, SurrealValue)]
struct Moved {
    company: String,
    accounts: Vec<String>,
    debits: Vec<Decimal>,
    credits: Vec<Decimal>,
}

fn column_of(
    sums: &BTreeMap<(String, String), (Decimal, Decimal)>,
    company: &str,
    account: Option<&str>,
) -> ConsolidatedColumn {
    let (debit, credit) = match account {
        Some(account) => sums
            .get(&(company.to_string(), account.to_string()))
            .copied()
            .unwrap_or_default(),
        None => sums
            .iter()
            .filter(|((at, _), _)| at == company)
            .fold(Default::default(), |sum: (Decimal, Decimal), (_, pair)| {
                (sum.0 + pair.0, sum.1 + pair.1)
            }),
    };
    ConsolidatedColumn {
        company: company.to_string(),
        debit,
        credit,
        balance: debit - credit,
    }
}

/// Every company's books in the range, one column per company and a total.
///
/// A manager who belongs to one company still sees the group, so this read
/// uses the editor connection. The record session would hide the other
/// companies. The role above is the wall.
pub async fn consolidated_trial_balance(
    ctx: &Ctx,
    range: Range,
) -> Result<ConsolidatedTrialBalance> {
    the_group(ctx)?;
    let handle = ctx.handle();
    let ledger = range.ledger;
    let (from, to) = range_of(ctx, range)?;
    // `company` is the platform's table. The names come through identity.
    let mut companies = Vec::new();
    for id in xlarge_platform::identity::companies(handle).await? {
        let company = xlarge_platform::identity::company_of(handle, &id).await?;
        companies.push(ConsolidatedCompany {
            id: company.id,
            name: company.name,
        });
    }
    companies.sort_by(|left, right| left.id.cmp(&right.id));
    let timeout = xlarge_platform::db::read_timeout_clause();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(company ?? type::record('company', 'the')) AS company, \
             lines.account.code AS accounts, lines.debit AS debits, lines.credit AS credits \
             FROM journal_entry WHERE day >= $from AND day <= $to
               AND (ledger ?? 'VUK') = $ledger {timeout}"
        ))
        .bind(("from", from.clone()))
        .bind(("to", to.clone()))
        .bind(("ledger", ledger.as_str().to_string()))
        .await
        .map_err(AppError::from)?;
    let moved: Vec<Moved> = response.take(0).map_err(AppError::from)?;
    let mut sums: BTreeMap<(String, String), (Decimal, Decimal)> = BTreeMap::new();
    for row in moved {
        for (at, account) in row.accounts.iter().enumerate() {
            let slot = sums
                .entry((row.company.clone(), account.clone()))
                .or_default();
            slot.0 += row.debits.get(at).copied().unwrap_or_default();
            slot.1 += row.credits.get(at).copied().unwrap_or_default();
        }
    }
    let chart = chart(handle).await?;
    let mut accounts: Vec<String> = sums.keys().map(|(_, account)| account.clone()).collect();
    accounts.sort();
    accounts.dedup();
    let mut rows = Vec::new();
    for code in &accounts {
        let account = chart.get(code);
        let columns: Vec<ConsolidatedColumn> = companies
            .iter()
            .map(|company| column_of(&sums, &company.id, Some(code)))
            .collect();
        let debit: Decimal = columns.iter().map(|column| column.debit).sum();
        let credit: Decimal = columns.iter().map(|column| column.credit).sum();
        rows.push(ConsolidatedRow {
            name: account.map(|row| row.name.clone()).unwrap_or_default(),
            kind: account.map(|row| row.kind.clone()).unwrap_or_default(),
            code: code.clone(),
            columns,
            debit,
            credit,
            balance: debit - credit,
        });
    }
    let totals: Vec<ConsolidatedColumn> = companies
        .iter()
        .map(|company| column_of(&sums, &company.id, None))
        .collect();
    let debit: Decimal = totals.iter().map(|column| column.debit).sum();
    let credit: Decimal = totals.iter().map(|column| column.credit).sum();
    rows.push(ConsolidatedRow {
        code: String::new(),
        name: String::new(),
        kind: "total".into(),
        columns: totals,
        debit,
        credit,
        balance: debit - credit,
    });
    let listed = companies
        .iter()
        .map(|company| company.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let places = places(ctx).await?;
    Ok(ConsolidatedTrialBalance {
        printed: serde_json::json!({
            "heading": printed(vec![
                ("accounting.field.first_day", from.clone()),
                ("accounting.field.last_day", to.clone()),
                ("accounting.field.companies", listed),
                ledger_printed(ledger),
            ]),
            "closing": printed(vec![
                ("accounting.field.debit", money(debit, places)),
                ("accounting.field.credit", money(credit, places)),
            ]),
        }),
        companies,
        from,
        to,
        ledger,
        rows,
        debit,
        credit,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetRow {
    /// `assets`, `liabilities`, `equity` or `result`.
    pub section: String,
    pub code: String,
    pub name: String,
    pub amount: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceSheet {
    pub company: String,
    pub first_month: String,
    pub differences: Vec<CarryDifference>,
    pub excluded_count: usize,
    pub excluded: Vec<Entry>,
    pub at: String,
    /// The one ledger this report read (spec 204).
    pub ledger: LedgerKind,
    pub rows: Vec<SheetRow>,
    pub assets: Decimal,
    pub liabilities: Decimal,
    pub equity: Decimal,
    /// Prior earnings, including retained profits and distributions.
    pub prior_result: Decimal,
    /// Income less expenses since the start of this business year.
    pub result: Decimal,
    /// Liabilities, equity and both results: equal to the assets.
    pub sources: Decimal,
    pub printed: serde_json::Value,
}

/// An opening may span several days in the financial year's first month.
#[derive(Debug, Clone, Serialize)]
pub struct CarryDifference {
    pub company: Option<String>,
    pub advice: String,
    pub number: String,
    pub difference: String,
}

type Totals<'a> = BTreeMap<&'a str, Decimal>;

fn accumulate<'a>(totals: &mut Totals<'a>, entry: &'a Entry, names: &BTreeMap<String, Kinded>) {
    for line in &entry.lines {
        let net = line.debit - line.credit;
        let (key, amount) = match names.get(&line.account).map(|a| a.kind.as_str()) {
            Some("asset") => (line.account.as_str(), net),
            Some("liability") => (line.account.as_str(), -net),
            // A transfer within owners' funds changes no total.
            _ => ("", -net),
        };
        *totals.entry(key).or_default() += amount;
    }
}

/// An as-of sheet can fall between parts of one opening. Look only for
/// another part, never bringing later amounts into the report.
async fn opening_continues(handle: &Handle, entry: &Entry, at: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE number FROM journal_entry
             WHERE {READ_IN} AND (company ?? company:the) = type::record('company', $company)
               AND (ledger ?? 'VUK') = $ledger AND period = $month AND day > $at
               AND year_end = 'opening' AND reverses = NONE
               AND id NOT IN (SELECT VALUE reverses FROM journal_entry
                   WHERE {READ_IN} AND (company ?? company:the) = type::record('company', $company)
                     AND (ledger ?? 'VUK') = $ledger AND reverses != NONE)
             LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("company", entry.company.clone()))
        .bind(("ledger", entry.ledger.as_str()))
        .bind(("month", entry.period.clone()))
        .bind(("at", at.to_owned()))
        .await?;
    let later: Vec<String> = response.take(0)?;
    Ok(!later.is_empty())
}

/// Walk the included postings in day order once, stopping before each
/// carry date. Reversed carries no longer make a claim about the balances.
async fn differences(
    ctx: &Ctx,
    at: &str,
    included: &[Entry],
    excluded: &[Entry],
    years: &BTreeMap<&str, String>,
    names: &BTreeMap<String, Kinded>,
) -> Result<Vec<CarryDifference>> {
    let reversed: BTreeSet<_> = excluded
        .iter()
        .filter_map(|e| e.reverses.as_ref().map(|n| (&e.company, n)))
        .collect();
    let mut carries = BTreeMap::<_, Vec<_>>::new();
    for e in excluded {
        if e.year_end.as_deref() == Some("opening")
            && e.reverses.is_none()
            && !reversed.contains(&(&e.company, &e.number))
        {
            // The opening describes the position before trading in the new year.
            let cutoff = if e.day[5..7] == years[e.company.as_str()][5..7] {
                &e.day[..7]
            } else {
                &e.day
            };
            carries.entry((cutoff, &e.company)).or_default().push(e);
        }
    }
    if carries.is_empty() {
        return Ok(Vec::new());
    }
    let several = xlarge_platform::identity::companies(ctx.handle())
        .await?
        .len()
        > 1;
    let advice = xlarge_platform::i18n::say_from(
        crate::dictionary,
        ctx.language(),
        "accounting.correct_opening",
        &[],
    );
    let equity = xlarge_platform::i18n::say_from(
        crate::dictionary,
        ctx.language(),
        "accounting.field.equity",
        &[],
    );
    let mut balances = BTreeMap::<_, Totals>::new();
    let mut postings = included.iter().peekable();
    let mut warnings = Vec::new();
    for ((day, company), group) in carries {
        while let Some(e) = postings.next_if(|e| e.day.as_str() < day) {
            accumulate(balances.entry(&e.company).or_default(), e, names);
        }
        let mut delta = Totals::new();
        for e in &group {
            accumulate(&mut delta, e, names);
        }
        if let Some(expected) = balances.get(company) {
            for (&key, amount) in expected {
                *delta.entry(key).or_default() -= *amount;
            }
        }
        let parts: Vec<_> = delta
            .into_iter()
            .filter(|(_, v)| !v.is_zero())
            .map(|(code, v)| {
                let label = if code.is_empty() {
                    equity.as_str()
                } else {
                    code
                };
                format!("{label} {:+}", v.normalize())
            })
            .collect();
        if !parts.is_empty() {
            if day == &at[..7] && opening_continues(ctx.handle(), group[0], at).await? {
                continue;
            }
            // The company comes only from a carry in this reader's ledger scope.
            let company_name = if several {
                Some(
                    xlarge_platform::identity::company_of(ctx.handle(), company)
                        .await?
                        .name,
                )
            } else {
                None
            };
            warnings.push(CarryDifference {
                advice: match &company_name {
                    Some(name) => format!("{name} — {advice}"),
                    None => advice.clone(),
                },
                company: company_name,
                number: group
                    .iter()
                    .map(|e| e.number.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                difference: parts.join(", "),
            });
        }
    }
    Ok(warnings)
}

async fn first_month(handle: &Handle, company: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE first_month FROM type::record('statement_year',$id)
        WHERE company=type::record('company',$id)",
        )
        .bind(("id", company.to_owned()))
        .await?;
    let first: Option<String> = response.take(0)?;
    Ok(first.unwrap_or_else(|| "01".into()))
}

async fn sheet_month(handle: &Handle, company: &str, selected: Option<String>) -> Result<String> {
    let saved = first_month(handle, company).await?;
    let Some(first) = selected.filter(|month| month != &saved) else {
        return Ok(saved);
    };
    if first.len() != 2
        || !first.bytes().all(|b| b.is_ascii_digit())
        || !matches!(first.parse::<u8>(), Ok(1..=12))
    {
        return Err(AppError::new("accounting.bad_first_month").on_field("firstMonth"));
    }
    handle
        .conn()
        .query(
            "UPSERT type::record('statement_year',$id)
        SET company=type::record('company',$id), first_month=$first",
        )
        .bind(("id", company.to_owned()))
        .bind(("first", first.clone()))
        .await?
        .check()?;
    Ok(first)
}

fn year_start(day: &str, first: &str) -> Result<String> {
    let year = day[..4]
        .parse::<i32>()
        .map_err(|_| AppError::new("accounting.bad_day"))?;
    Ok(format!(
        "{:04}-{first}-01",
        year - i32::from(&day[5..7] < first)
    ))
}

/// What the workspace has and owes on a day (429). An empty ledger's is
/// nought on both sides (450).
pub async fn balance_sheet(ctx: &Ctx, at: At) -> Result<BalanceSheet> {
    let handle = ctx.handle();
    let ledger = at.ledger;
    let day = match tidy(at.at) {
        Some(day) => a_day(&day, "at")?,
        None => ctx.today().to_string(),
    };
    let entries = ledger::entries_in_ledger(handle, None, &day, ledger).await?;
    let (entries, excluded): (Vec<_>, Vec<_>) =
        entries.into_iter().partition(Entry::counts_in_balance);
    let names = chart(handle).await?;
    let mut rows = Vec::new();
    let company = xlarge_platform::company::write_company(handle, at.company.as_deref())?;
    let first = sheet_month(handle, &company, tidy(at.first_month)).await?;
    // The ledger can include several companies. Use only companies in
    // this reader's entries, including those with just a carry.
    let mut years = BTreeMap::from([(company.as_str(), year_start(&day, &first)?)]);
    for entry in entries.iter().chain(&excluded) {
        if let std::collections::btree_map::Entry::Vacant(slot) = years.entry(&entry.company) {
            let month = first_month(handle, &entry.company).await?;
            slot.insert(year_start(&day, &month)?);
        }
    }
    let differences = differences(ctx, &day, &entries, &excluded, &years, &names).await?;
    let mut prior_result: Decimal = entries
        .iter()
        .filter(|e| e.day < years[e.company.as_str()])
        .flat_map(|e| &e.lines)
        .filter(|line| {
            names
                .get(&line.account)
                .is_some_and(|a| matches!(a.kind.as_str(), "income" | "expense"))
        })
        .map(|line| line.credit - line.debit)
        .sum();
    let (mut assets, mut liabilities, mut equity, mut result) =
        (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    result -= prior_result;
    for (code, (debit, credit)) in sums(&entries) {
        let Some(account) = names.get(&code) else {
            continue;
        };
        let net = debit - credit;
        let (section, amount) = match account.kind.as_str() {
            "asset" => ("assets", net),
            "liability" => ("liabilities", -net),
            // Net transfers and distributions against the earnings they
            // draw on. The closing credit itself was never counted.
            "equity" if matches!(code.split('.').next(), Some("570" | "580" | "590" | "591")) => {
                prior_result -= net;
                continue;
            }
            "equity" => ("equity", -net),
            // Income and expenses come to the result, which belongs to the
            // owners until the year is closed.
            _ => {
                result -= net;
                continue;
            }
        };
        match section {
            "assets" => assets += amount,
            "liabilities" => liabilities += amount,
            _ => equity += amount,
        }
        rows.push(SheetRow {
            section: section.into(),
            code,
            name: account.name.clone(),
            amount,
        });
    }
    rows.push(SheetRow {
        section: "prior_result".into(),
        code: String::new(),
        name: String::new(),
        amount: prior_result,
    });
    rows.push(SheetRow {
        section: "result".into(),
        code: String::new(),
        name: String::new(),
        amount: result,
    });
    let sources = liabilities + equity + prior_result + result;
    for (section, amount) in [("assets_total", assets), ("sources_total", sources)] {
        rows.push(SheetRow {
            section: section.into(),
            code: String::new(),
            name: String::new(),
            amount,
        });
    }
    let places = places(ctx).await?;
    Ok(BalanceSheet {
        company,
        first_month: first.clone(),
        differences,
        excluded_count: excluded.len(),
        printed: serde_json::json!({
            "heading": printed(vec![
                ("accounting.field.at", day.clone()),
                ("accounting.field.first_month",first),
                ("accounting.field.excluded", excluded.len().to_string()),
                ledger_printed(ledger),
            ]),
            "closing": printed(vec![
                ("accounting.field.assets", money(assets, places)),
                ("accounting.field.sources", money(sources, places)),
            ]),
        }),
        at: day,
        ledger,
        excluded,
        rows,
        assets,
        liabilities,
        equity,
        prior_result,
        result,
        sources,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomeRow {
    /// `income` or `expense`.
    pub section: String,
    pub code: String,
    pub name: String,
    pub amount: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomeStatement {
    pub excluded_count: usize,
    pub excluded: Vec<Entry>,
    pub from: String,
    pub to: String,
    /// The one ledger this report read (spec 204).
    pub ledger: LedgerKind,
    pub rows: Vec<IncomeRow>,
    pub income: Decimal,
    pub expense: Decimal,
    pub net: Decimal,
    pub printed: serde_json::Value,
}

/// Income less expenses for a range of days (428): an income account by its
/// credits less its debits — a return reduces it — an expense the other way.
pub async fn income_statement(ctx: &Ctx, range: Range) -> Result<IncomeStatement> {
    let handle = ctx.handle();
    let ledger = range.ledger;
    let default_start = range.from.as_deref().is_none_or(|v| v.trim().is_empty());
    let (mut from, to) = range_of(ctx, range)?;
    if default_start {
        let company = xlarge_platform::company::write_company(handle, None)?;
        from = year_start(&to, &first_month(handle, &company).await?)?;
    }
    let entries = ledger::entries_in_ledger(handle, Some(&from), &to, ledger).await?;
    let (entries, excluded): (Vec<_>, Vec<_>) =
        entries.into_iter().partition(Entry::counts_in_balance);
    let names = chart(handle).await?;
    let mut rows = Vec::new();
    let (mut income, mut expense) = (Decimal::ZERO, Decimal::ZERO);
    for (code, (debit, credit)) in sums(&entries) {
        let Some(account) = names.get(&code) else {
            continue;
        };
        let (section, amount) = match account.kind.as_str() {
            "income" => ("income", credit - debit),
            "expense" => ("expense", debit - credit),
            _ => continue,
        };
        if section == "income" {
            income += amount;
        } else {
            expense += amount;
        }
        rows.push(IncomeRow {
            section: section.into(),
            code,
            name: account.name.clone(),
            amount,
        });
    }
    let net = income - expense;
    for (section, amount) in [
        ("income_total", income),
        ("expense_total", expense),
        ("net", net),
    ] {
        rows.push(IncomeRow {
            section: section.into(),
            code: String::new(),
            name: String::new(),
            amount,
        });
    }
    let places = places(ctx).await?;
    Ok(IncomeStatement {
        excluded_count: excluded.len(),
        printed: serde_json::json!({
            "heading": printed(vec![
                ("accounting.field.first_day", from.clone()),
                ("accounting.field.last_day", to.clone()),
                ("accounting.field.excluded", excluded.len().to_string()),
                ledger_printed(ledger),
            ]),
            "closing": printed(vec![
                ("accounting.field.income", money(income, places)),
                ("accounting.field.expense", money(expense, places)),
                ("accounting.field.net", money(net, places)),
            ]),
        }),
        from,
        to,
        ledger,
        excluded,
        rows,
        income,
        expense,
        net,
    })
}

/// One movement of a partner, with the balance after it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementRow {
    pub id: String,
    /// `opening`, `movement` or `closing`.
    pub kind: String,
    pub entry: String,
    pub day: String,
    pub number: String,
    pub description: String,
    pub account: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub balance: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerStatement {
    pub id: String,
    pub name: String,
    pub from: String,
    pub to: String,
    /// The one ledger this report read (spec 204).
    pub ledger: LedgerKind,
    /// The movements before the first day (434).
    pub opening: Decimal,
    pub rows: Vec<StatementRow>,
    /// The opening and the movements: the partner's balance at the last day
    /// (435).
    pub closing: Decimal,
    pub printed: serde_json::Value,
}

/// A partner's movements in date order with a running balance (418), opening
/// with what came before.
pub async fn partner_statement(ctx: &Ctx, input: OfPartner) -> Result<PartnerStatement> {
    let handle = ctx.handle();
    let ledger = input.ledger;
    let (from, to) = range_of(
        ctx,
        Range {
            from: input.from,
            to: input.to,
            ledger,
        },
    )?;
    let Some(partner) = tidy(input.id) else {
        return Ok(PartnerStatement {
            printed: serde_json::json!({ "heading": [], "closing": [] }),
            id: String::new(),
            name: String::new(),
            from,
            to,
            ledger,
            opening: Decimal::ZERO,
            rows: Vec::new(),
            closing: Decimal::ZERO,
        });
    };
    let fiscal = xlarge_module_partners::published::fiscal_of(handle, &partner)
        .await?
        .ok_or_else(|| AppError::not_found("accounting.no_such_partner").on_field("id"))?;
    let entries = ledger::entries_of_partner_in(handle, &fiscal.id, &to, ledger).await?;
    let mut opening = Decimal::ZERO;
    let mut rows = Vec::new();
    let mut balance = Decimal::ZERO;
    for entry in entries.iter().filter(|e| e.counts_in_balance()) {
        for (at, line) in entry.lines.iter().enumerate() {
            if line.partner.as_deref() != Some(fiscal.id.as_str()) {
                continue;
            }
            let moved = line.debit - line.credit;
            if entry.day < from {
                opening += moved;
                continue;
            }
            if rows.is_empty() {
                balance = opening;
            }
            balance += moved;
            rows.push(StatementRow {
                id: format!("{}#{at}", entry.id),
                kind: "movement".into(),
                entry: entry.id.clone(),
                day: entry.day.clone(),
                number: entry.number.clone(),
                description: entry.description.clone(),
                account: line.account.clone(),
                debit: line.debit,
                credit: line.credit,
                balance,
            });
        }
    }
    let closing = opening
        + rows
            .iter()
            .map(|row| row.debit - row.credit)
            .sum::<Decimal>();
    // The opening and the closing as rows of their own, around the movements.
    let around = |kind: &str, day: &str, balance: Decimal| StatementRow {
        id: kind.to_string(),
        kind: kind.to_string(),
        entry: String::new(),
        day: day.to_string(),
        number: String::new(),
        description: String::new(),
        account: String::new(),
        debit: Decimal::ZERO,
        credit: Decimal::ZERO,
        balance,
    };
    rows.insert(0, around("opening", &from, opening));
    rows.push(around("closing", &to, closing));
    let places = places(ctx).await?;
    Ok(PartnerStatement {
        printed: serde_json::json!({
            "heading": printed(vec![
                ("accounting.field.partner", fiscal.name.clone()),
                ("accounting.field.first_day", from.clone()),
                ("accounting.field.last_day", to.clone()),
                ("accounting.field.opening", money(opening, places)),
                ledger_printed(ledger),
            ]),
            "closing": printed(vec![("accounting.field.closing", money(closing, places))]),
        }),
        id: fiscal.id,
        name: fiscal.name,
        from,
        to,
        ledger,
        opening,
        rows,
        closing,
    })
}

/// A partner's balance today, from the lines that name them (439).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerBalance {
    pub id: String,
    pub balance: Decimal,
    pub debit: Decimal,
    pub credit: Decimal,
}

pub async fn partner_balance(ctx: &Ctx, id: &str) -> Result<PartnerBalance> {
    let handle = ctx.handle();
    let today = ctx.today().to_string();
    let entries = ledger::entries_of_partner(handle, id.trim(), &today).await?;
    let (mut debit, mut credit) = (Decimal::ZERO, Decimal::ZERO);
    for entry in entries.iter().filter(|e| e.counts_in_balance()) {
        for line in &entry.lines {
            if line.partner.as_deref() == Some(id.trim()) {
                debit += line.debit;
                credit += line.credit;
            }
        }
    }
    Ok(PartnerBalance {
        id: id.trim().to_string(),
        balance: debit - credit,
        debit,
        credit,
    })
}

/// What customers owe, from partners' balances on the receivable accounts
/// (12x), those in the workspace's favour (438).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receivables {
    pub total: Decimal,
    pub partners: usize,
}

pub async fn receivables(ctx: &Ctx) -> Result<Receivables> {
    owed(ctx, "12", |debit, credit| debit - credit).await
}

/// What the workspace owes suppliers, from partners' balances on the payable
/// accounts (32x): the mirror of what customers owe (spec 142). A credit is
/// what is still owed, a receipt already posted is in it, and a payment
/// debits it and brings the total down. Read from the journal, never stored.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Payables {
    pub total: Decimal,
    pub partners: usize,
}

pub async fn payables(ctx: &Ctx) -> Result<Payables> {
    let owed = owed(ctx, "32", |debit, credit| credit - debit).await?;
    Ok(Payables {
        total: owed.total,
        partners: owed.partners,
    })
}

/// Partners whose balance on accounts starting with `prefix` is above nought,
/// in the direction `side` names. One total, never stored.
async fn owed(
    ctx: &Ctx,
    prefix: &str,
    side: impl Fn(Decimal, Decimal) -> Decimal,
) -> Result<Receivables> {
    let handle = ctx.handle();
    let today = ctx.today().to_string();
    let entries = ledger::entries_in(handle, None, &today).await?;
    let mut by: BTreeMap<String, Decimal> = BTreeMap::new();
    for entry in entries.iter().filter(|e| e.counts_in_balance()) {
        for line in &entry.lines {
            if let Some(partner) = &line.partner
                && line.account.starts_with(prefix)
            {
                *by.entry(partner.clone()).or_default() += side(line.debit, line.credit);
            }
        }
    }
    let owing: Vec<Decimal> = by.into_values().filter(|b| *b > Decimal::ZERO).collect();
    Ok(Receivables {
        total: owing.iter().copied().sum(),
        partners: owing.len(),
    })
}
