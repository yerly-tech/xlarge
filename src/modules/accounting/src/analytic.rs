//! Analytic plans, accounts, distributions and models (spec 178).
//!
//! A distribution belongs to one document line, and to the document's company. Its shares add to 100, and
//! its base is whole minor units so the posting run does not read another module's
//! line. A model names the same kind of shares for one ledger account, or
//! for every line when it names none. The run carries a stored distribution
//! when the document has one, and otherwise the model that matches the line.
//! The report adds those portions by account and period. A reversal copies
//! the portions; the opposite side makes them net to zero.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::money::Rounding;

use crate::ledger::{self, AnalyticBit, DraftLine};

/// A plan: projects, or departments, or whatever the workspace splits by.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticPlan {
    pub id: String,
    pub code: String,
    pub name: String,
}

/// An account on a plan.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticAccount {
    pub id: String,
    pub plan: String,
    pub code: String,
    pub name: String,
}

/// A plan and the accounts on it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanList {
    pub id: String,
    pub code: String,
    pub name: String,
    pub accounts: Vec<AnalyticAccount>,
}

/// One share of a distribution: an analytic account and its percent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareInput {
    pub account: String,
    pub percent: Decimal,
}

/// A distribution to store on one document line.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewDistribution {
    pub document: String,
    pub line: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub base_kurus: i64,
    pub shares: Vec<ShareInput>,
}

/// A distribution as it was stored.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Distribution {
    pub id: String,
    pub document: String,
    pub line: String,
    pub base_kurus: i64,
    pub shares: Vec<ShareInput>,
}

/// A new plan.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPlan {
    pub code: String,
    pub name: String,
}

/// A new analytic account, on a plan by id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAnalyticAccount {
    pub plan: String,
    pub code: String,
    pub name: String,
}

/// A model. `account` is a ledger code such as `600`. Left out, the model
/// applies to any line that no more specific model names.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewModel {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub account: Option<String>,
    pub shares: Vec<ShareInput>,
}

/// A model as it was stored.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticModel {
    pub id: String,
    pub code: String,
    pub name: String,
    pub account: Option<String>,
    pub shares: Vec<ShareInput>,
}

/// The days a report covers. Either end may be left out.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportQuery {
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    /// The one ledger this report reads; VUK unless TFRS/IFRS is asked
    /// (spec 204).
    #[serde(default)]
    pub ledger: crate::model::LedgerKind,
}

/// One analytic account in one period, in whole minor units. A debit portion is
/// positive and a credit portion is negative, so a reversal nets to zero.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRow {
    pub account: String,
    pub name: String,
    pub period: String,
    pub kurus: i64,
}

/// The ledger account a posting line names, enough to choose which lines
/// carry the distribution.
#[derive(Debug, Clone)]
pub(crate) struct LedgerSide {
    pub id: String,
    pub code: String,
    pub kind: String,
}

fn code_of(raw: &str) -> Result<String> {
    let code = raw.trim().to_ascii_uppercase();
    let ok = (1..=32).contains(&code.len())
        && code
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-');
    if ok {
        Ok(code)
    } else {
        Err(AppError::new("accounting.analytic_code").on_field("code"))
    }
}

fn name_of(raw: &str) -> Result<String> {
    let name = raw.trim().to_string();
    if name.is_empty() {
        Err(AppError::new("field.required").on_field("name"))
    } else {
        Ok(name)
    }
}

fn text_of(raw: &str, field: &str) -> Result<String> {
    let text = raw.trim().to_string();
    if text.is_empty() {
        Err(AppError::new("field.required").on_field(field))
    } else {
        Ok(text)
    }
}

pub async fn add_plan(ctx: &Ctx, input: NewPlan) -> Result<AnalyticPlan> {
    let handle = ctx.handle();
    let code = code_of(&input.code)?;
    let name = name_of(&input.name)?;
    if plan_by_code(handle, &code).await?.is_some() {
        return Err(AppError::conflict("accounting.analytic_plan_taken")
            .with("code", &code)
            .on_field("code"));
    }
    let id = ids::new_id();
    handle
        .guarded("CREATE type::record('analytic_plan', $id) SET code = $code, name = $name;")
        .bind("id", id.clone())
        .bind("code", code)
        .bind("name", name)
        .run()
        .await?;
    plan(handle, &id).await
}

pub async fn add_account(ctx: &Ctx, input: NewAnalyticAccount) -> Result<AnalyticAccount> {
    let handle = ctx.handle();
    let plan = plan(handle, input.plan.trim()).await?;
    let code = code_of(&input.code)?;
    let name = name_of(&input.name)?;
    if account_by_code(handle, &plan.id, &code).await?.is_some() {
        return Err(AppError::conflict("accounting.analytic_code_taken")
            .with("code", &code)
            .on_field("code"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('analytic_account', $id) SET
                 plan = type::record('analytic_plan', $plan), code = $code, name = $name;",
        )
        .bind("id", id.clone())
        .bind("plan", plan.id)
        .bind("code", code)
        .bind("name", name)
        .run()
        .await?;
    account(handle, &id).await
}

/// Whether a picker search keeps this code or name. An empty search keeps all.
pub(crate) fn named(query: Option<&str>, code: &str, name: &str) -> bool {
    let Some(query) = query.map(str::trim).filter(|text| !text.is_empty()) else {
        return true;
    };
    let query = query.to_ascii_lowercase();
    code.to_ascii_lowercase().contains(&query) || name.to_ascii_lowercase().contains(&query)
}

/// One plan and one account, so a picker has a row. A code already there is
/// left as the owner set it.
pub async fn seed(handle: &Handle) -> Result<usize> {
    let mut added = 0;
    let plan = match plan_by_code(handle, "GEN").await? {
        Some(plan) => plan,
        None => {
            let id = ids::new_id();
            handle
                .guarded(
                    "CREATE type::record('analytic_plan', $id) SET code = $code, name = $name;",
                )
                .bind("id", id.clone())
                .bind("code", "GEN".to_string())
                .bind("name", "General".to_string())
                .run()
                .await?;
            added += 1;
            plan(handle, &id).await?
        }
    };
    if account_by_code(handle, &plan.id, "GEN").await?.is_none() {
        let id = ids::new_id();
        handle
            .guarded(
                "CREATE type::record('analytic_account', $id) SET
                     plan = type::record('analytic_plan', $plan), code = $code, name = $name;",
            )
            .bind("id", id)
            .bind("plan", plan.id)
            .bind("code", "GEN".to_string())
            .bind("name", "General".to_string())
            .run()
            .await?;
        added += 1;
    }
    Ok(added)
}

/// The plans, each with its accounts.
pub async fn plans(handle: &Handle) -> Result<Vec<PlanList>> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, code, name FROM analytic_plan ORDER BY code")
        .await
        .map_err(AppError::from)?;
    let found: Vec<AnalyticPlan> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(plan) AS plan, code, name
             FROM analytic_account ORDER BY code",
        )
        .await
        .map_err(AppError::from)?;
    let accounts: Vec<AnalyticAccount> = response.take(0).map_err(AppError::from)?;
    Ok(found
        .into_iter()
        .map(|plan| {
            let accounts = accounts
                .iter()
                .filter(|account| account.plan == plan.id)
                .cloned()
                .collect();
            PlanList {
                id: plan.id,
                code: plan.code,
                name: plan.name,
                accounts,
            }
        })
        .collect())
}

pub async fn plan(handle: &Handle, id: &str) -> Result<AnalyticPlan> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name
             FROM type::record('analytic_plan', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<AnalyticPlan> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("accounting.no_such_analytic_plan").on_field("plan"))
}

async fn plan_by_code(handle: &Handle, code: &str) -> Result<Option<AnalyticPlan>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name FROM analytic_plan WHERE code = $code LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<AnalyticPlan> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

pub async fn account(handle: &Handle, id: &str) -> Result<AnalyticAccount> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(plan) AS plan, code, name
             FROM type::record('analytic_account', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<AnalyticAccount> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("accounting.no_such_analytic").on_field("account"))
}

async fn account_by_code(
    handle: &Handle,
    plan: &str,
    code: &str,
) -> Result<Option<AnalyticAccount>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(plan) AS plan, code, name
             FROM analytic_account
             WHERE plan = type::record('analytic_plan', $plan) AND code = $code LIMIT 1",
        )
        .bind(("plan", plan.to_string()))
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<AnalyticAccount> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The company of the document a distribution names: `invoice:<id>` as the
/// books name it, with what part of it is meant around the id
/// (`supplier_invoice:<id>:cost`, `closing:return:<id>:0`), or the bare id. None
/// when no such record is there. The id answers before a word around it: some
/// records are kept under a company's own name, and one may be called `return`.
pub(crate) async fn document_company(handle: &Handle, document: &str) -> Result<Option<String>> {
    let named = document.split_once(':').map_or(document, |(_, rest)| rest);
    let (ids, words): (Vec<&str>, Vec<&str>) = named
        .split(':')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .partition(|part| xlarge_platform::ids::is_id(part));
    for part in if ids.is_empty() { words } else { ids } {
        if let Some(company) = company::of_bare_id(handle, part).await? {
            return Ok(Some(company));
        }
    }
    Ok(None)
}

/// The company of the distributions from before they kept one, given once: the
/// one their document was posted in, else the document's own, else the first.
pub(crate) async fn give_old_distributions_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::distinct(
                     (SELECT VALUE document FROM analytic_distribution WHERE company = NONE))",
        )
        .await
        .map_err(AppError::from)?;
    let documents: Vec<String> = response.take(0).map_err(AppError::from)?;
    if documents.is_empty() {
        return Ok(());
    }
    let mut given: BTreeMap<String, String> = BTreeMap::new();
    if xlarge_platform::registry::tells_companies_apart(handle).await? {
        for document in documents {
            let mut response = handle
                .conn()
                .query(
                    "RETURN array::concat(
                         (SELECT VALUE record::id(company) FROM posting_intake
                             WHERE document = $document AND company != NONE LIMIT 1),
                         (SELECT VALUE record::id(company) FROM journal_entry
                             WHERE document = $document AND company != NONE LIMIT 1))",
                )
                .bind(("document", document.clone()))
                .await
                .map_err(AppError::from)?;
            let posted: Vec<String> = response.take(0).map_err(AppError::from)?;
            let company = match posted.into_iter().next() {
                Some(company) => Some(company),
                None => document_company(handle, &document).await?,
            };
            if let Some(company) = company {
                given.insert(document, company);
            }
        }
    }
    handle
        .guarded(
            "UPDATE analytic_distribution SET
                 company = type::record('company', $given[document] ?? 'the')
                 WHERE company = NONE;",
        )
        .bind("given", given)
        .run()
        .await?;
    Ok(())
}

/// Store the distribution. A later call for the same document and line of
/// the same company replaces it. The shares add to 100, and each analytic account exists.
pub async fn set_distribution(ctx: &Ctx, input: NewDistribution) -> Result<Distribution> {
    let handle = ctx.handle();
    let document = text_of(&input.document, "document")?;
    let line = text_of(&input.line, "line")?;
    if input.base_kurus < 0 {
        return Err(AppError::new("accounting.analytic_base").on_field("base_kurus"));
    }
    if input.shares.is_empty() {
        return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
    }
    let mut sum = Decimal::ZERO;
    let mut seen = BTreeSet::new();
    let mut shares = Vec::new();
    for share in &input.shares {
        if share.percent <= Decimal::ZERO || share.percent > Decimal::from(100) {
            return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
        }
        let account = account(handle, share.account.trim()).await?;
        if !seen.insert(account.id.clone()) {
            return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
        }
        sum += share.percent;
        shares.push(ShareInput {
            account: account.id,
            percent: share.percent,
        });
    }
    if sum != Decimal::from(100) {
        return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
    }
    let company = company::kept_in(handle, document_company(handle, &document).await?)?;
    let company = company::write_company(handle, Some(&company))?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM analytic_distribution
             WHERE company = type::record('company', $company)
               AND document = $document AND line = $line{READ_AND} LIMIT 1"
        ))
        .bind(("company", company.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("document", document.clone()))
        .bind(("line", line.clone()))
        .await
        .map_err(AppError::from)?;
    let existing: Option<String> = response.take(0).map_err(AppError::from)?;
    let id = existing.clone().unwrap_or_else(ids::new_id);
    let bound: Vec<serde_json::Value> = shares
        .iter()
        .map(|share| {
            serde_json::json!({
                "account": share.account,
                "percent": share.percent.to_string(),
            })
        })
        .collect();
    if existing.is_some() {
        handle
            .guarded(
                "UPDATE type::record('analytic_distribution', $id) SET
                     base_kurus = <int> $base,
                     shares = array::map($shares, |$share| {
                         account: type::record('analytic_account', $share.account),
                         percent: type::decimal($share.percent)
                     });",
            )
            .bind("id", id.clone())
            .bind("document", document.clone())
            .bind("line", line.clone())
            .bind("base", input.base_kurus)
            .bind("shares", bound)
            .run()
            .await?;
    } else {
        handle
            .guarded(
                "CREATE type::record('analytic_distribution', $id) SET
                     company = type::record('company', $company),
                     document = $document, line = $line, base_kurus = <int> $base,
                     shares = array::map($shares, |$share| {
                         account: type::record('analytic_account', $share.account),
                         percent: type::decimal($share.percent)
                     });",
            )
            .bind("id", id.clone())
            .bind("company", company)
            .bind("document", document.clone())
            .bind("line", line.clone())
            .bind("base", input.base_kurus)
            .bind("shares", bound)
            .run()
            .await?;
    }
    Ok(Distribution {
        id,
        document,
        line,
        base_kurus: input.base_kurus,
        shares,
    })
}

/// Store a model. A stored distribution on a document still wins over it.
/// The shares add to 100. A named ledger account has to exist.
pub async fn add_model(ctx: &Ctx, input: NewModel) -> Result<AnalyticModel> {
    let handle = ctx.handle();
    let code = code_of(&input.code)?;
    let name = name_of(&input.name)?;
    let ledger = match input
        .account
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        None => None,
        Some(code) => {
            let found = ledger::by_code(handle, code).await?;
            Some(
                found
                    .ok_or_else(|| {
                        AppError::not_found("accounting.no_such_account").on_field("account")
                    })?
                    .code,
            )
        }
    };
    if model_by_code(handle, &code).await?.is_some() {
        return Err(AppError::conflict("accounting.analytic_model_taken")
            .with("code", &code)
            .on_field("code"));
    }
    if input.shares.is_empty() {
        return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
    }
    let mut sum = Decimal::ZERO;
    let mut seen = BTreeSet::new();
    let mut shares = Vec::new();
    for share in &input.shares {
        if share.percent <= Decimal::ZERO || share.percent > Decimal::from(100) {
            return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
        }
        let analytic = account(handle, share.account.trim()).await?;
        if !seen.insert(analytic.id.clone()) {
            return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
        }
        sum += share.percent;
        shares.push(ShareInput {
            account: analytic.id,
            percent: share.percent,
        });
    }
    if sum != Decimal::from(100) {
        return Err(AppError::new("accounting.analytic_percent").on_field("shares"));
    }
    let id = ids::new_id();
    let bound: Vec<serde_json::Value> = shares
        .iter()
        .map(|share| {
            serde_json::json!({
                "account": share.account,
                "percent": share.percent.to_string(),
            })
        })
        .collect();
    handle
        .guarded(
            "CREATE type::record('analytic_model', $id) SET
                 code = $code, name = $name,
                 account = IF $set_account THEN $account ELSE NONE END,
                 shares = array::map($shares, |$share| {
                     account: type::record('analytic_account', $share.account),
                     percent: type::decimal($share.percent)
                 });",
        )
        .bind("id", id.clone())
        .bind("code", code.clone())
        .bind("name", name.clone())
        .bind("set_account", ledger.is_some())
        .bind("account", ledger.clone().unwrap_or_default())
        .bind("shares", bound)
        .run()
        .await?;
    Ok(AnalyticModel {
        id,
        code,
        name,
        account: ledger,
        shares,
    })
}

async fn model_by_code(handle: &Handle, code: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM analytic_model WHERE code = $code LIMIT 1")
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredShare {
    account: String,
    percent: Decimal,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredDistribution {
    base_kurus: i64,
    shares: Vec<StoredShare>,
}

/// The portions to spread, analytic account id to its weight in minor units:
/// what the posting's own company wrote for the document.
async fn weights(
    handle: &Handle,
    document: &str,
    company: Option<&str>,
) -> Result<Vec<(String, i64)>> {
    let company = company::write_company(handle, company)?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT base_kurus,
                 array::map(shares, |$share| {{
                     account: record::id($share.account), percent: $share.percent
                 }}) AS shares
             FROM analytic_distribution
             WHERE company = type::record('company', $company)
               AND document = $document{READ_AND}"
        ))
        .bind(("company", company))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StoredDistribution> = response.take(0).map_err(AppError::from)?;
    let mut merged: BTreeMap<String, i64> = BTreeMap::new();
    for row in rows {
        for share in row.shares {
            let weight = share_weight(row.base_kurus, share.percent);
            if weight > 0 {
                *merged.entry(share.account).or_default() += weight;
            }
        }
    }
    Ok(merged.into_iter().collect())
}

fn share_weight(base: i64, percent: Decimal) -> i64 {
    if base <= 0 {
        return 0;
    }
    let value = (Decimal::from(base) * percent) / Decimal::from(100);
    i64::try_from(Rounding::HalfUp.apply(value, 0)).unwrap_or(0)
}

/// A percent as a weight, once. 60 becomes 6000. `split` then rounds the
/// line a single time, and the last share takes the remainder.
fn percent_weight(percent: Decimal) -> i64 {
    let scaled = percent * Decimal::from(100);
    i64::try_from(Rounding::HalfUp.apply(scaled, 0)).unwrap_or(0)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredModel {
    code: String,
    account: Option<String>,
    shares: Vec<StoredShare>,
}

async fn load_models(handle: &Handle) -> Result<Vec<StoredModel>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT code, account,
                 array::map(shares, |$share| {
                     account: record::id($share.account), percent: $share.percent
                 }) AS shares
             FROM analytic_model",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A model that names this ledger account beats one that names none. Two
/// that name the same thing: the lower code.
fn choose_model<'a>(models: &'a [StoredModel], ledger: &str) -> Option<&'a StoredModel> {
    let specific: Vec<&StoredModel> = models
        .iter()
        .filter(|model| model.account.as_deref() == Some(ledger))
        .collect();
    let pool: Vec<&StoredModel> = if specific.is_empty() {
        models
            .iter()
            .filter(|model| model.account.as_deref().unwrap_or("").is_empty())
            .collect()
    } else {
        specific
    };
    pool.into_iter()
        .min_by(|left, right| left.code.cmp(&right.code))
}

fn model_weights(shares: &[StoredShare]) -> Vec<(String, i64)> {
    shares
        .iter()
        .filter_map(|share| {
            let weight = percent_weight(share.percent);
            (weight > 0).then_some((share.account.clone(), weight))
        })
        .collect()
}

fn minor_units(amount: Decimal, places: u32) -> i64 {
    let scaled = Rounding::HalfUp.apply(amount, places);
    let factor = Decimal::from(10i64.pow(places.min(9)));
    i64::try_from(Rounding::HalfUp.apply(scaled * factor, 0)).unwrap_or(0)
}

fn half_up_share(total: i64, weight: i64, sum: i64) -> i64 {
    if sum == 0 {
        return 0;
    }
    let value = (Decimal::from(total) * Decimal::from(weight)) / Decimal::from(sum);
    i64::try_from(Rounding::HalfUp.apply(value, 0)).unwrap_or(0)
}

/// Split `total` by the weights. The last share takes the remainder, so the
/// parts add up to the line.
pub(crate) fn split(total: i64, weights: &[(String, i64)]) -> Vec<AnalyticBit> {
    let positive: Vec<&(String, i64)> = weights.iter().filter(|(_, weight)| *weight > 0).collect();
    let sum: i64 = positive.iter().map(|(_, weight)| *weight).sum();
    if sum <= 0 || total == 0 || positive.is_empty() {
        return Vec::new();
    }
    let mut used = 0i64;
    let mut out = Vec::new();
    for (at, (account, weight)) in positive.iter().enumerate() {
        let part = if at + 1 == positive.len() {
            total - used
        } else {
            let part = half_up_share(total, *weight, sum).min(total - used);
            used += part;
            part
        };
        if part != 0 {
            out.push(AnalyticBit {
                account: account.clone(),
                kurus: part,
            });
        }
    }
    out
}

/// Which lines of an entry carry the distribution: the profit-and-loss lines
/// when the entry has any, otherwise the stock lines (asset codes `15`).
pub(crate) fn target_lines(lines: &[DraftLine], accounts: &[LedgerSide]) -> Vec<usize> {
    let by_id: BTreeMap<&str, &LedgerSide> = accounts
        .iter()
        .map(|side| (side.id.as_str(), side))
        .collect();
    let profit: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            by_id
                .get(line.account.as_str())
                .is_some_and(|side| side.kind == "income" || side.kind == "expense")
        })
        .map(|(at, _)| at)
        .collect();
    if !profit.is_empty() {
        return profit;
    }
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            by_id
                .get(line.account.as_str())
                .is_some_and(|side| side.kind == "asset" && side.code.starts_with("15"))
        })
        .map(|(at, _)| at)
        .collect()
}

/// Copy the document's distributions onto the lines that should carry them.
/// A document with no stored distribution takes the model for each line.
pub(crate) async fn carry(
    handle: &Handle,
    document: &str,
    company: Option<&str>,
    places: u32,
    accounts: &[LedgerSide],
    lines: &mut [DraftLine],
) -> Result<()> {
    let stored = weights(handle, document, company).await?;
    let models = if stored.is_empty() {
        load_models(handle).await?
    } else {
        Vec::new()
    };
    for index in target_lines(lines, accounts) {
        let applied = if !stored.is_empty() {
            stored.clone()
        } else {
            let code = accounts
                .iter()
                .find(|side| side.id == lines[index].account)
                .map(|side| side.code.as_str())
                .unwrap_or("");
            match choose_model(&models, code) {
                Some(model) => model_weights(&model.shares),
                None => continue,
            }
        };
        if applied.is_empty() {
            continue;
        }
        let line = &mut lines[index];
        let amount = if line.debit > Decimal::ZERO {
            line.debit
        } else {
            line.credit
        };
        line.analytic = split(minor_units(amount, places), &applied);
    }
    Ok(())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct NamedAccount {
    id: String,
    code: String,
    name: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ReportBit {
    account: String,
    kurus: i64,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ReportLine {
    debit: Decimal,
    credit: Decimal,
    analytic: Vec<ReportBit>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ReportEntry {
    period: String,
    lines: Vec<ReportLine>,
}

/// Analytic minor units by account and period, between two days, both counted.
pub async fn report(ctx: &Ctx, query: ReportQuery) -> Result<Vec<ReportRow>> {
    let from = match query.from {
        Some(day) => Some(ledger::a_day(&day, "from")?),
        None => None,
    };
    let to = match query.to {
        Some(day) => ledger::a_day(&day, "to")?,
        None => ctx.today().to_string(),
    };
    if from.as_ref().is_some_and(|from| from > &to) {
        return Err(AppError::new("accounting.range_backwards").on_field("from"));
    }
    let ledger = query.ledger;
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT period,
                 array::map(lines, |$line| {{
                     debit: $line.debit, credit: $line.credit,
                     analytic: IF ($line.analytic ?? NONE) = NONE THEN [] ELSE $line.analytic END
                 }}) AS lines
             FROM journal_entry
             WHERE day <= $to AND (($from ?? NONE) = NONE OR day >= $from)
               AND (ledger ?? 'VUK') = $ledger{READ_AND}"
        ))
        .bind(("from", from))
        .bind(("to", to))
        .bind(("ledger", ledger.as_str().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let entries: Vec<ReportEntry> = response.take(0).map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, code, name FROM analytic_account")
        .await
        .map_err(AppError::from)?;
    let accounts: Vec<NamedAccount> = response.take(0).map_err(AppError::from)?;
    let named: BTreeMap<String, NamedAccount> = accounts
        .into_iter()
        .map(|account| (account.id.clone(), account))
        .collect();
    let mut totals: BTreeMap<(String, String), i64> = BTreeMap::new();
    for entry in entries {
        for line in entry.lines {
            let sign: i64 = if line.debit > Decimal::ZERO { 1 } else { -1 };
            for bit in line.analytic {
                if bit.kurus == 0 {
                    continue;
                }
                *totals
                    .entry((bit.account, entry.period.clone()))
                    .or_default() += sign * bit.kurus;
            }
        }
    }
    let mut rows: Vec<ReportRow> = totals
        .into_iter()
        .filter(|(_, kurus)| *kurus != 0)
        .map(|((id, period), kurus)| {
            let found = named.get(&id);
            ReportRow {
                account: found.map(|row| row.code.clone()).unwrap_or(id),
                name: found.map(|row| row.name.clone()).unwrap_or_default(),
                period,
                kurus,
            }
        })
        .collect();
    rows.sort_by(|left, right| (&left.account, &left.period).cmp(&(&right.account, &right.period)));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;

    fn line(id: &str, debit: &str, credit: &str) -> DraftLine {
        DraftLine {
            account: id.into(),
            partner: None,
            debit: Decimal::from_str_exact(debit).expect("a number"),
            credit: Decimal::from_str_exact(credit).expect("a number"),
            note: None,
            analytic: Vec::new(),
        }
    }

    fn side(id: &str, code: &str, kind: &str) -> LedgerSide {
        LedgerSide {
            id: id.into(),
            code: code.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn the_last_share_takes_what_rounding_left() {
        let parts = split(100, &[("a".into(), 1), ("b".into(), 1), ("c".into(), 1)]);
        let kurus: Vec<i64> = parts.iter().map(|part| part.kurus).collect();
        assert_eq!(kurus, vec![33, 33, 34]);
        assert_eq!(kurus.iter().sum::<i64>(), 100);
    }

    #[test]
    fn profit_lines_carry_it_and_a_payment_does_not() {
        let accounts = vec![
            side("cash", "100", "asset"),
            side("due", "120", "asset"),
            side("stock", "153", "asset"),
            side("vat", "391", "liability"),
            side("income", "600", "income"),
            side("cost", "770", "expense"),
        ];
        let payment = vec![line("cash", "10", "0"), line("due", "0", "10")];
        assert!(target_lines(&payment, &accounts).is_empty());
        let sale = vec![
            line("due", "120", "0"),
            line("income", "0", "100"),
            line("vat", "0", "20"),
        ];
        assert_eq!(target_lines(&sale, &accounts), vec![1]);
        let receipt = vec![line("stock", "50", "0"), line("due", "0", "50")];
        assert_eq!(target_lines(&receipt, &accounts), vec![0]);
        let claim = vec![
            line("cost", "100", "0"),
            line("vat", "20", "0"),
            line("due", "0", "120"),
        ];
        assert_eq!(target_lines(&claim, &accounts), vec![0]);
    }

    fn model(code: &str, account: Option<&str>) -> StoredModel {
        StoredModel {
            code: code.into(),
            account: account.map(str::to_string),
            shares: vec![StoredShare {
                account: "a".into(),
                percent: Decimal::from(100),
            }],
        }
    }

    #[test]
    fn a_matching_account_beats_a_general_model_and_the_lower_code_wins() {
        let models = vec![
            model("ZZZ", None),
            model("ANY", None),
            model("SALE", Some("600")),
            model("ALT", Some("600")),
        ];
        assert_eq!(choose_model(&models, "600").unwrap().code, "ALT");
        assert_eq!(choose_model(&models, "770").unwrap().code, "ANY");
        assert!(choose_model(&[], "600").is_none());
        assert_eq!(percent_weight(Decimal::from(60)), 6_000);
        assert_eq!(percent_weight(Decimal::from(40)), 4_000);
    }
}
