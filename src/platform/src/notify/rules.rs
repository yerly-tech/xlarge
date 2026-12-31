use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;

use super::{Level, Message, To, raise};
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::Role;
use crate::schema::VERSION_TABLE;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub key: String,
    pub name: String,
    pub query: String,
    pub code: String,
    pub level: String,
    pub role: Option<String>,
    pub link: Option<String>,
    pub enabled: bool,
    /// The person who wrote it. None is a workspace rule: the reader is given
    /// every company. A person is named, and the reader carries only the
    /// companies that person belongs to (spec 189).
    #[serde(default)]
    pub author: Option<String>,
}

const RULE_FIELDS: &str = "key, name, query, code, level, role, link, enabled, author";

/// What somebody writes when they want to be told about something.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRule {
    pub key: String,
    pub name: String,
    /// A read that returns rows. Each row becomes one notification, and its
    /// fields become the parameters of the message. An `id` field in the row
    /// is what makes the alert about that record rather than about the world,
    /// and a `to` field, an account's id, sends it to that one person instead
    /// of the rule's role.
    pub query: String,
    pub code: String,
    #[serde(default)]
    pub level: Option<Level>,
    #[serde(default)]
    pub role: Option<Role>,
    #[serde(default)]
    pub link: Option<String>,
}

/// Write a workspace rule, or change the one with this key.
///
/// No author: the alert reader is given every company when this runs. A
/// module ships its sweep this way. A person writes through [`put_owned_rule`].
pub async fn put_rule(handle: &Handle, input: NewRule) -> Result<Rule> {
    write_rule(handle, input, None).await
}

/// Write a rule that belongs to `author` (spec 189).
///
/// The alert reader carries that person's companies and no others, so a
/// question that would count another company's invoices counts none of them.
pub async fn put_owned_rule(handle: &Handle, input: NewRule, author: &str) -> Result<Rule> {
    write_rule(handle, input, Some(author)).await
}

/// The owner and a manager may write a rule that sees every company. A
/// manager is the group manager: the role that stands over the whole
/// workspace. The door's permission is still the owner's alone.
pub fn workspace_rule_allowed(role: crate::identity::Role) -> bool {
    matches!(
        role,
        crate::identity::Role::Owner | crate::identity::Role::Manager
    )
}

/// Write a rule, or change the one with this key. `author` none clears the
/// person, which is what makes a rewrite a workspace rule.
async fn write_rule(handle: &Handle, input: NewRule, author: Option<&str>) -> Result<Rule> {
    // One question, and nothing that writes or leaves the database. The schema
    // refuses a semicolon too, but the scanner is what refuses a sub-query that
    // deletes, and it answers with a code a person can act on.
    crate::surql::single_read(&input.query)?;
    crate::surql::reaches_no_secret(&input.query)?;
    let mut response = handle
        .conn()
        .query(format!(
            "UPSERT type::record('alert_rule', $key) SET
                 key = $key, name = $name, query = $query, code = $code,
                 level = $level, role = $role, link = $link, author = $author,
                 enabled = true
             RETURN {RULE_FIELDS}"
        ))
        .bind(("key", input.key.clone()))
        .bind(("name", input.name))
        .bind(("query", input.query))
        .bind(("code", input.code))
        .bind((
            "level",
            input.level.unwrap_or(Level::Warning).as_str().to_string(),
        ))
        .bind(("role", input.role.map(|role| role.as_str().to_string())))
        .bind(("link", input.link))
        .bind(("author", author.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let row: Option<Rule> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("notify.rule_not_written"))
}

/// A module's rule, declared: written when the workspace does not have it,
/// and left exactly as it is when it does — so a module can add a rule to
/// workspaces made before it, on every boot, without turning back on a rule
/// somebody turned off or undoing their change to it. Answers whether it
/// wrote one.
pub async fn ensure_rule(handle: &Handle, input: NewRule) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE key FROM type::record('alert_rule', $key)")
        .bind(("key", input.key.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    if found.is_some() {
        return Ok(false);
    }
    put_rule(handle, input).await?;
    Ok(true)
}

/// Upgrade a module's previous declaration without overwriting a person's
/// changes. Match and update in one statement so a concurrent edit wins.
pub async fn replace_shipped_rule(
    handle: &Handle,
    old_name: &str,
    old_query: &str,
    replacement: &NewRule,
) -> Result<()> {
    crate::surql::single_read(&replacement.query)?;
    crate::surql::reaches_no_secret(&replacement.query)?;
    handle
        .conn()
        .query(
            "UPDATE type::record('alert_rule', $key)
             SET name = $name, query = $query
             WHERE enabled AND author = NONE AND name = $old_name AND query = $old_query",
        )
        .bind(("key", replacement.key.clone()))
        .bind(("name", replacement.name.clone()))
        .bind(("query", replacement.query.clone()))
        .bind(("old_name", old_name.to_string()))
        .bind(("old_query", old_query.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// A module's rule whose rows name the company their record belongs to:
/// `named` is that part of its query. A workspace that has the declaration
/// from before the part was in it is given the new one; a person's own changes
/// stay.
pub async fn ensure_company_rule(handle: &Handle, input: NewRule, named: &str) -> Result<()> {
    if !ensure_rule(handle, input.clone()).await? {
        let before = input.query.replace(named, "");
        replace_shipped_rule(handle, &input.name, &before, &input).await?;
    }
    Ok(())
}

/// A page of the rules, by key.
pub async fn rules_page(
    handle: &Handle,
    page: &crate::page::Page,
) -> Result<crate::page::Listing<Rule>> {
    crate::page::read(
        handle,
        crate::page::Source {
            table: "alert_rule",
            fields: RULE_FIELDS,
            order_by: "key",
            sort_key: crate::page::SortKey::Key,
            newest_first: false,
            filter: &[],
        },
        page,
        vec![],
        |rule: &Rule| crate::page::Cursor::by_id(rule.key.clone()),
    )
    .await
}

pub async fn rules(handle: &Handle) -> Result<Vec<Rule>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {RULE_FIELDS} FROM alert_rule ORDER BY key ASC"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn set_rule_enabled(handle: &Handle, key: &str, enabled: bool) -> Result<()> {
    handle
        .conn()
        .query("UPDATE type::record('alert_rule', $key) SET enabled = $enabled")
        .bind(("key", key.to_string()))
        .bind(("enabled", enabled))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// What one run of the rules found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Raised {
    pub rules: usize,
    pub raised: usize,
    pub already_known: usize,
    pub broken: usize,
    /// Rules a module shipped into a workspace that may not use that module.
    /// Counted rather than silently passed over, so the pass says why it did
    /// less than the table would suggest.
    pub skipped: usize,
}

/// The modules this database carries, which is every module in the build: a
/// module's schema is applied at boot whether the workspace was granted it or
/// not (`apps/server/src/modules.rs`), and each one leaves a row saying which
/// version it applied.
///
/// Asked so that "did a module ship this rule?" is a fact about the build and
/// not a guess about a key with a dot in it. A workspace writes its own rules
/// through `alerts.put_rule` and may call one anything — `overdue`,
/// `daily.check` — and none of those may stop running because their first word
/// is not a module somebody bought.
async fn modules_of_this_build(handle: &Handle) -> Result<std::collections::BTreeSet<String>> {
    let mut response = handle
        .conn()
        .query(format!("SELECT VALUE module FROM {VERSION_TABLE}"))
        .await
        .map_err(AppError::from)?;
    let names: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(names.into_iter().collect())
}

/// Run every rule and raise what they find.
///
/// This is the whole alert engine. It is a job like any other, so it is
/// audited, it holds a lock, and it runs in the tenant's own time. The
/// scanner stays on: a query is looked at again here, and only then sent.
pub async fn evaluate(ctx: &Ctx) -> Result<Raised> {
    run_rules(ctx, true).await
}

/// Run the rules. `scan` is on for every pass the product runs. A test turns
/// it off after writing a hostile query straight into `alert_rule`, so the
/// empty answer is the table's permission and not the scanner's refusal.
///
/// The rules themselves are read on the workspace handle, and so is `raise`.
/// Only the rule's `SELECT` uses the alert reader (spec 177): `notification`
/// is closed to that reader, and a bell written as the reader would not land.
pub(super) async fn run_rules(ctx: &Ctx, scan: bool) -> Result<Raised> {
    let mut found = Raised::default();
    // Read at most once a pass, and only when a rule's key names something the
    // workspace may not use. Where every module is granted — every workspace,
    // most days — no extra question is asked at all.
    let mut of_this_build: Option<std::collections::BTreeSet<String>> = None;
    // Opened on the first query of the pass and kept: one alert session per
    // workspace, the one the pool already holds.
    let mut reader: Option<Handle> = None;
    for rule in rules(ctx.handle()).await? {
        if !rule.enabled {
            continue;
        }

        // A rule a module shipped runs only where that module was granted, the
        // way its hooks (`Registry::may_run`), its subscribers (`event::drain`)
        // and its jobs already do. Nothing bridged the two here: a trial that
        // lapsed on its own, or a module an operator revoked, left its rules
        // running on the scheduler's five-minute pass for ever — querying its
        // tables, and ringing a bell at every manager that points at a screen
        // the door then refuses. The only way to stop it was an owner finding
        // and switching off each rule by hand.
        //
        // The key's first word is the module, the way it is everywhere else
        // (`entitlement::module_of`) — but only when this build has a module of
        // that name. A workspace's own rule is nobody's module and goes on
        // running.
        if !ctx.may_use(&rule.key) {
            if of_this_build.is_none() {
                of_this_build = Some(modules_of_this_build(ctx.handle()).await?);
            }
            let module = crate::entitlement::module_of(&rule.key);
            if of_this_build.as_ref().is_some_and(|of| of.contains(module)) {
                tracing::debug!(
                    rule = rule.key,
                    module,
                    tenant = ctx.tenant().as_str(),
                    "a rule of a module this workspace does not have was not run"
                );
                found.skipped += 1;
                continue;
            }
        }
        found.rules += 1;

        // The query comes from a row a person wrote, so it is looked at again
        // here rather than trusted because it was looked at when it was saved:
        // a row can predate the check, or be written by somebody with the
        // database in front of them. A rule that is not one plain question is
        // counted broken and never sent to the driver, because a batch keeps
        // running after its first statement and `USE` walks out of the
        // workspace's database. A test that has already put a hostile query
        // in the table skips this on purpose; the reader is still who runs it.
        if scan
            && let Err(err) = crate::surql::single_read(&rule.query)
                .and_then(|()| crate::surql::reaches_no_secret(&rule.query))
        {
            tracing::error!(
                rule = rule.key,
                code = err.code,
                "an alert rule is not a single read; it was not run"
            );
            found.broken += 1;
            continue;
        }
        // Cut off by the database itself if it runs too long. Still one
        // SELECT, and this is the only statement that runs as the reader.
        let asked = bounded(&rule.query);
        if reader.is_none() {
            reader = Some(ctx.db().alert(ctx.tenant()).await?);
        }
        // The reader's record carries the companies this rule may see (spec
        // 189). Measured on surrealdb 3.3.5: `$auth.companies` re-reads the
        // stored row, so this write is what the next query's permission sees.
        // A person's rule gets that person's companies. A workspace rule, one
        // a module shipped and nobody owns, gets every company: the overdue
        // sweep is about the whole workspace.
        let companies = match rule.author.as_deref() {
            Some(author) => crate::identity::companies_of(ctx.handle(), author).await?,
            None => crate::identity::companies(ctx.handle()).await?,
        };
        carry_companies(ctx.handle(), &companies).await?;
        let asking = reader.as_ref().expect("the reader was just opened");
        // `$today` is the workspace's day, so a rule asks "past its date" the
        // way every rule here does — against a day, not the database's clock,
        // which knows neither the workspace's timezone nor a test's.
        let rows: std::result::Result<Vec<serde_json::Value>, _> = match asking
            .conn()
            .query(asked)
            .bind(("today", ctx.today().to_string()))
            .await
        {
            Ok(mut response) => response.take(0),
            Err(err) => {
                tracing::error!(
                    rule = rule.key,
                    kind = err.kind_str(),
                    code = %crate::error::map_database_error(&err).code,
                    "an alert rule could not be run"
                );
                found.broken += 1;
                continue;
            }
        };
        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => {
                tracing::error!(rule = rule.key, error = %err, "an alert rule answered oddly");
                found.broken += 1;
                continue;
            }
        };

        let level = rule.level.parse().unwrap_or(Level::Warning);
        let to = match rule.role.as_deref().map(str::parse::<Role>) {
            Some(Ok(role)) => To::Role(role),
            // No role, or one nobody recognises: the people who can act on
            // anything at all.
            _ => To::Role(Role::Manager),
        };

        for row in rows {
            // What the alert is about: the record, when the row names one, and
            // otherwise what the row says. Never nothing, because the index
            // that raises an alert once does not hold for an empty `about`,
            // and a rule counting overdue samples rang the bell every five
            // minutes, for ever, with the same count.
            let about = row
                .get("id")
                .and_then(|value| value.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let said = crate::audit::canonical(Some(&row));
                    format!("row:{}", hex::encode(Sha256::digest(said.as_bytes())))
                });
            // A row may name the one person it is for — an account's id in
            // `to` — and then it is theirs rather than the rule's role's: a
            // test given to somebody reminds that somebody.
            let to = row
                .get("to")
                .and_then(|value| value.as_str())
                .filter(|person| !person.is_empty())
                .map_or_else(|| to.clone(), |person| To::Person(person.to_string()));
            // A row may name the company its record belongs to, by id in
            // `company_id`: the rule's role is then told in that company.
            let company = row
                .get("company_id")
                .and_then(|value| value.as_str())
                .filter(|company| !company.is_empty())
                .map(str::to_string);
            let message = Message {
                to,
                code: &rule.code,
                params: Some(row.clone()),
                level,
                link: rule.link.clone(),
                rule: Some(rule.key.clone()),
                about: Some(about),
                sender: None,
                company,
            };
            match raise(ctx.handle(), message).await? {
                Some(_) => found.raised += 1,
                None => found.already_known += 1,
            }
        }
    }
    tracing::info!(
        rules = found.rules,
        raised = found.raised,
        skipped = found.skipped,
        "the alert rules were run"
    );
    Ok(found)
}

/// Put `companies` on the alert reader's record (spec 189).
///
/// The same shape as a person's `company_actor`: record links, which the
/// table rule compares with `IN $auth.companies`. An empty list is a real
/// write, and the next query then matches nothing.
async fn carry_companies(handle: &Handle, companies: &[String]) -> Result<()> {
    // A database with no sign-in has no alert reader: the sweep runs as the
    // server, which bypasses table permissions, and this write would name a
    // table that was never defined. Nothing to carry.
    let written = handle
        .conn()
        .query(
            "UPDATE type::record('alert_reader', 'reader') SET
                 companies = array::map($companies, |$company| type::record('company', $company))",
        )
        .bind(("companies", companies.to_vec()))
        .await
        .and_then(|response| response.check());
    match written {
        Ok(_) => Ok(()),
        Err(err)
            if err
                .to_string()
                .to_ascii_lowercase()
                .contains("does not exist") =>
        {
            Ok(())
        }
        Err(err) => Err(AppError::from(err)),
    }
}

/// A rule's query with the database's own deadline after it, on a line of its
/// own: a rule that ends in a `-- comment` would otherwise comment the
/// deadline out and run for as long as it likes, holding the scheduler every
/// workspace shares (the phase-3 audit).
pub fn bounded(query: &str) -> String {
    format!("{}\n{}", query.trim_end(), crate::db::read_timeout_clause())
}
