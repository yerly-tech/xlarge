use std::collections::BTreeSet;

use surrealdb::types::SurrealValue;

use super::catalog::{Becomes, Catalog, Personal};
use super::sweep::{day_of, months_kept, years_for};

// ─────────────────────────────── the work ───────────────────────────────

/// What a request is raised under: the subject that chooses who decides.
pub const SUBJECT: &str = "erasure.request";
/// The work an approved request runs, inside the decision's own transaction.
pub const RUN: &str = "erasure.run";
/// What the run says it did, for the sweep that follows it.
pub const DONE: &str = "erasure.done";
/// How many records one request may carry. The monthly job's first run on a
/// workspace with ten years behind it could find thousands; it asks for this
/// many, and the next run asks for the rest once these are decided.
pub const MOST_PER_REQUEST: usize = 200;
/// A retention period when the workspace has not set one: the commercial
/// code's ten years of keeping (spec 030, question 2).
pub const DEFAULT_YEARS: i64 = 10;

/// Why a record is erased.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    /// The person asked.
    Asked,
    /// The time the workspace keeps it for has gone by.
    Retention,
}

/// One record a request erases, as the request carries it: the table, the id,
/// and the fields that go, named for the log.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, SurrealValue)]
pub struct Target {
    pub table: String,
    pub id: String,
    pub fields: Vec<String>,
}

const MISSING_TABLE: &str = r#"THROW '{"code":"erasure.missing_table"}'"#;

impl Catalog {
    /// The SurrealQL that erases one record, `$t` (`{ table, id }`), writing
    /// `$label` where text has to stay, and marks its ordinary files for the
    /// sweep. Built from the declarations alone: every name in it was checked
    /// against the schema when the catalog was read, and nothing a caller sent
    /// is spliced in.
    pub fn erase_one(&self) -> String {
        let sets = |personal: &Personal| {
            let mut sets: Vec<String> = personal
                .fields
                .iter()
                .map(|(field, becomes)| match becomes {
                    Becomes::Label => format!("{field} = $label"),
                    Becomes::Nothing => format!("{field} = NONE"),
                })
                .collect();
            if personal.versioned {
                sets.push("version += 1".into());
            }
            sets.join(", ")
        };
        // A restore may predate the target table. Still clear any copies
        // that the restored workspace holds. Live approval requires the
        // target before numbering the erasure (run_body).
        let mut out = String::new();
        for personal in self.erasable() {
            let table = &personal.table;
            out.push_str(&format!(
                "IF $t.table = '{table}' {{
    IF schema::table::exists('{table}') {{
        UPDATE type::record('{table}', $t.id) SET {};
    }};\n",
                sets(personal)
            ));
            // A row the law keeps stays as it is when its person goes.
            for with in self
                .going_with(table)
                .filter(|with| with.legal_years.is_none())
            {
                let link = &with.of.as_ref().expect("going with a link").field;
                out.push_str(&format!(
                    "    IF schema::table::exists('{related}') {{
        FOR $with IN (SELECT VALUE id FROM {related} WHERE {link} = type::record('{table}', $t.id)) {{
            UPDATE $with SET {};
        }};
    }} ELSE IF math::max([type::record('{versions}', '{module}').version ?? 0, type::record('{versions}', '{module}').definitions_version ?? 0]) >= {since} {{
        {MISSING_TABLE}
    }};\n",
                    sets(with),
                    versions = crate::schema::VERSION_TABLE,
                    module = with.module,
                    since = with.since_schema,
                    related = with.table,
                ));
            }
            out.push_str("};\n");
        }
        // A file kept by law stays (a laboratory report, ADR 0007); every
        // other file of the record is marked here, in the same transaction,
        // and its bytes go in the sweep that follows.
        out.push_str(
            "UPDATE attachment SET removed_at = time::now()\n    \
             WHERE about = $t.table + ':' + $t.id AND retention != 'regulated' \
             AND removed_at = NONE;\n",
        );
        // A mail for the person keeps no address or words of theirs (spec 030,
        // spec 076): the row stays, for the counts, with an empty body.
        out.push_str(&crate::outgoing::forget_person_sql(
            "$t.table + ':' + $t.id",
        ));
        // And every link handed out for them opens nothing from now on.
        out.push_str("DELETE shared_link WHERE for_whom = $t.table + ':' + $t.id;\n");
        out
    }

    /// Apply one numbered erasure and queue its cleanup in the same transaction
    /// as the caller's log write. Catalog names cannot contain a colon, so
    /// custom keys can travel in the existing fields list through sweep and
    /// store moves. An older copy contributes no keys of its own.
    pub(super) fn apply_one(&self, restored: bool) -> String {
        // Keep the original payload for live subscribers.
        let marker = if restored { ", restored: true" } else { "" };
        format!(
            "LET $label = 'Erased #' + <string> $n;
{erase}    LET $own = array::union(
        (SELECT VALUE 'custom:' + key FROM custom_field
            WHERE kind = $t.table AND personal = true),
        $t.fields.filter(|$field| string::starts_with($field, 'custom:')));
    IF array::len($own) > 0 {{
        UPDATE custom_value
            SET values = object::from_entries(
                    object::entries(values).filter(|$e| ('custom:' + $e[0]) NOT IN $own)),
                version = version + 1
            WHERE kind = $t.table AND record = $t.id
    }};
    CREATE type::record('_outbox', rand::ulid()) SET
        name = '{DONE}', payload = {{ entry: $entry{marker} }}, at = time::now(),
        attempts = 0, delivered = [], delivered_at = NONE, last_error = NONE,
        asked_by = $event_origin, approval_chain = $event_approvals, triggered_by = $event_trigger ?? NONE, unknown_origin = $event_origin_unknown, script_depth = $script_depth;
",
            erase = self.erase_one()
        )
    }

    /// The body an approved request runs: each record erased, numbered, logged
    /// with no value, and announced to the sweep — all in the decision's own
    /// transaction, so a server that stops leaves neither the yes nor the work.
    fn run_body(&self) -> String {
        format!(
            "FOR $t IN $input.targets {{
    IF !schema::table::exists($t.table) {{ {MISSING_TABLE} }};
    UPSERT erasure_counter:only SET last += 1;
    LET $n = (SELECT VALUE last FROM ONLY erasure_counter:only);
    LET $entry = rand::ulid();
{apply}    CREATE type::record('erasure_log', $entry) SET
        number = $n, kind = $t.table, record = $t.id,
        fields = array::concat($t.fields, $own),
        reason = $input.reason, request = $request_id,
        requested_by = $asker, decided_by = $decider, controller = $input.controller;
}};
",
            apply = self.apply_one(false)
        )
    }
}

/// The work an approved request runs, built once from this build's catalog.
///
/// The body is leaked into a `&'static str` because an effect's body is one
/// (`approval::EffectDef`), and it is built at most once per process: the
/// server holds what this returns for its life.
pub fn effect(catalog: &Catalog) -> crate::approval::EffectDef {
    crate::approval::EffectDef {
        action: RUN,
        subject: SUBJECT,
        summary: "Erase a person's fields, mark their files and log it, with no value",
        body: Box::leak(catalog.run_body().into_boxed_str()),
        stopped: "",
    }
}

/// What the server hands the erasure actions: its catalog, which only it can
/// read, since only it knows which modules are in the build.
#[derive(Clone, Copy)]
pub struct Build {
    pub catalog: fn() -> crate::error::Result<&'static Catalog>,
}

pub(super) static BUILD: std::sync::OnceLock<Build> = std::sync::OnceLock::new();

pub(super) fn catalog() -> crate::error::Result<&'static Catalog> {
    let build = BUILD
        .get()
        .ok_or_else(|| crate::error::AppError::internal("erasure.not_built"))?;
    (build.catalog)()
}

/// Read even a disabled module's remaining data. An absent table contributes
/// no rows only if the workspace never reached the version that defined it.
/// Keep the check and the read in one statement. The answer comes back
/// already checked, so no caller can miss a read that failed.
/// The read must be built from trusted SQL. Pass record identifiers and
/// other input through `binds`.
pub async fn read_table(
    handle: &crate::db::Handle,
    table: &str,
    module: &str,
    since: u32,
    read: String,
    binds: Vec<(&'static str, serde_json::Value)>,
) -> crate::error::Result<surrealdb::IndexedResults> {
    use crate::error::AppError;
    use crate::schema::VERSION_TABLE;
    let mut query = handle
        .conn()
        .query(format!(
            "IF schema::table::exists($table) {{
             {read}
         }} ELSE IF math::max([type::record('{VERSION_TABLE}', $module).version ?? 0, type::record('{VERSION_TABLE}', $module).definitions_version ?? 0]) >= $since {{
             {MISSING_TABLE}
         }} ELSE {{ [] }}"
        ))
        .bind(("table", table.to_string()))
        .bind(("module", module.to_string()))
        .bind(("since", since));
    for bind in binds {
        query = query.bind(bind);
    }
    let answer = query.await.map_err(AppError::from)?;
    answer.check().map_err(AppError::from)
}

/// Which table an id is a row of, among those a request may name.
///
/// A screen opened about one record sends its id and nothing else, and every
/// id in this product is the server's own sortable one (ADR 0007), so an id
/// is a row of one table at most — except a row kept under its person's own
/// id (a personnel card, a health card: spec 118), which goes with that
/// person (`of`) and is never a person of its own. Among several, the one
/// that is a person is meant. A caller that knows may say which.
pub(super) async fn which<'c>(
    handle: &crate::db::Handle,
    catalog: &'c Catalog,
    id: &str,
    kind: Option<&str>,
) -> crate::error::Result<&'c Personal> {
    use crate::company::READ_AND;
    use crate::error::AppError;

    if let Some(kind) = kind
        && let Some(personal) = catalog.table(kind)
        && let Some(action) = &personal.erased_by
    {
        return Err(AppError::forbidden("erasure.erased_another_way")
            .with("kind", kind)
            .with("action", action));
    }
    let mut found = Vec::new();
    for personal in catalog.erasable() {
        if kind.is_some_and(|kind| kind != personal.table) {
            continue;
        }
        let (open, companies) = crate::company::bound(handle);
        let mut response = read_table(
            handle,
            &personal.table,
            &personal.module,
            personal.since_schema,
            format!(
                "IF $tagged {{
                     array::len((SELECT VALUE id FROM type::table($table)
                         WHERE id = type::record($table, $id) {READ_AND})) > 0
                 }} ELSE {{
                     record::exists(type::record($table, $id))
                 }}"
            ),
            vec![
                ("id", serde_json::json!(id)),
                (
                    "tagged",
                    serde_json::json!(crate::company::TAGGED.contains(&personal.table.as_str())),
                ),
                ("xl_open", serde_json::json!(open)),
                ("xl_companies", serde_json::json!(companies)),
            ],
        )
        .await?;
        let exists: Option<bool> = response.take(0).map_err(AppError::from)?;
        if exists == Some(true) {
            found.push(personal);
        }
    }
    let people: Vec<&Personal> = found
        .iter()
        .copied()
        .filter(|one| one.of.is_none())
        .collect();
    if found.len() > 1
        && let [person] = people.as_slice()
    {
        return Ok(person);
    }
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(AppError::not_found("erasure.no_such_record").on_field("id")),
        _ => Err(AppError::new("erasure.say_which").on_field("kind")),
    }
}

/// The records erased already, and those a request still waiting names, each
/// as `table:id`.
pub(super) async fn taken(
    handle: &crate::db::Handle,
) -> crate::error::Result<(BTreeSet<String>, BTreeSet<String>)> {
    use crate::error::AppError;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE kind + ':' + record FROM erasure_log;
             SELECT VALUE input.targets FROM approval_request
                 WHERE subject = $subject AND state = 'pending';",
        )
        .bind(("subject", SUBJECT))
        .await
        .map_err(AppError::from)?;
    let erased: Vec<String> = response.take(0).map_err(AppError::from)?;
    let waiting: Vec<Option<Vec<Target>>> = response.take(1).map_err(AppError::from)?;
    let asked = waiting
        .into_iter()
        .flatten()
        .flatten()
        .map(|target| format!("{}:{}", target.table, target.id))
        .collect();
    Ok((erased.into_iter().collect(), asked))
}

/// Refuses a record the law keeps (`legal_years`) whose years from its
/// `kept_from` have not passed, and one with no `kept_from` at all: it is
/// kept as a legal record, and the monthly job asks for it once it may go.
async fn kept_by_law(ctx: &crate::context::Ctx, table: &str, id: &str) -> crate::error::Result<()> {
    use crate::error::AppError;
    // A build with no catalog (a test of the primitive alone) keeps nothing.
    let Some(personal) = catalog().ok().and_then(|catalog| catalog.table(table)) else {
        return Ok(());
    };
    if personal.legal_years.is_none() {
        return Ok(());
    }
    let refused = || {
        AppError::conflict("erasure.kept_by_law")
            .with("kind", table)
            .on_field("id")
    };
    let Some(day) = &personal.kept_from else {
        return Err(refused());
    };
    let years = years_for(ctx.handle(), table).await?;
    let today = ctx.today().date;
    let cutoff = today
        .checked_sub_months(chrono::Months::new(months_kept(years)?))
        .unwrap_or(today)
        .format("%Y-%m-%d")
        .to_string();
    // The table and its day were checked against the schema when the catalog
    // was read, and are plain words; the id and the cutoff travel as values.
    let (table, field) = (&personal.table, day_of(day));
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT VALUE {field} FROM type::record('{table}', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let from: Option<Option<String>> = response.take(0).map_err(AppError::from)?;
    match from.flatten() {
        Some(from) if from < cutoff => Ok(()),
        _ => Err(refused()),
    }
}

/// Ask for these records to be erased. A second person decides, through the
/// approval primitive; the one who asked never does (`approval::decide`).
///
/// Refuses a record that is erased already or that a waiting request names,
/// so the inbox never holds the same person twice.
pub async fn ask(
    ctx: &crate::context::Ctx,
    targets: Vec<Target>,
    reason: Reason,
) -> crate::error::Result<String> {
    use crate::error::AppError;
    if targets.is_empty() {
        return Err(AppError::internal("erasure.nothing_to_ask"));
    }
    let (erased, asked) = taken(ctx.handle()).await?;
    for target in &targets {
        let key = format!("{}:{}", target.table, target.id);
        if erased.contains(&key) {
            return Err(AppError::conflict("erasure.already_erased")
                .with("kind", &target.table)
                .on_field("id"));
        }
        if asked.contains(&key) {
            return Err(AppError::conflict("erasure.already_asked")
                .with("kind", &target.table)
                .on_field("id"));
        }
        kept_by_law(ctx, &target.table, &target.id).await?;
    }
    // The company decides the erasure; XL is the tool it decides with (the
    // hosted service's processing agreement). The log says whose decision it
    // was by the workspace's name as it is today.
    let controller = crate::tenant::get_by_handle(ctx).await?.name;
    let about = match targets.as_slice() {
        [one] => Some(format!("{}:{}", one.table, one.id)),
        _ => None,
    };
    crate::approval::ask(
        ctx,
        crate::approval::Asking {
            subject: SUBJECT,
            transition: None,
            about: about.as_deref(),
            amount: None,
            action: RUN,
            input: serde_json::json!({
                "targets": targets,
                "reason": reason,
                "controller": controller,
            }),
        },
    )
    .await
}
