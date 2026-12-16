//! `<module>.similar` (spec 148, part E): the records nearest another record
//! by what it says it is, drawn by the product and never read by a model.
//!
//! A module declares one similar source beside its `[[reportable]]`: the table
//! and the two fields that name a record to a person and describe it to the
//! eye. A vector is made from those two fields only, stored with the model
//! that made it — its name, revision and dimension — and compared only with
//! vectors from the same one. A changed model marks every row for a background
//! pass; until a row is made again, a search by meaning skips it, while every
//! other way of finding the record still finds it.
//!
//! The tool is blind like every other: the model is told that it was done, an
//! `@r` reference and how many records the person was shown. The records go to
//! the person's screen as the same report surface `report.run` draws.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::company;
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::help::{Embedder, ModelId, Nearness};
use crate::manifest::ModuleManifest;
use crate::registry::{ActionDef, ActionKind, HookDef, When};

/// One module as the catalog reads it.
pub struct SourceSchema<'a> {
    pub manifest: &'a ModuleManifest,
    pub schema: Vec<&'a str>,
}

/// The similar sources of one build, by module.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    sources: BTreeMap<String, Source>,
}

/// What a module declares about the records it lets a person compare.
#[derive(Debug, Clone)]
pub struct Source {
    pub module: String,
    pub table: String,
    /// The field a person knows the record by.
    pub display: String,
    /// The field that says what it is, where the module has one.
    pub description: Option<String>,
}

impl Source {
    fn text(&self, display: &Value, description: &Value) -> String {
        let mut text = display.as_str().unwrap_or_default().to_string();
        if let Some(description) = description.as_str().filter(|text| !text.is_empty()) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(description);
        }
        text
    }

    fn fields(&self) -> String {
        let mut fields = format!(
            "record::id(id) AS id, {display} AS {display}",
            display = self.display
        );
        if let Some(description) = &self.description {
            fields.push_str(&format!(", {description} AS {description}"));
        }
        fields
    }

    /// The plain id the wire and a stored row use: `alpha` for a partner,
    /// whether a caller sent `alpha` or `partner:alpha`.
    fn bare(&self, id: &str) -> String {
        id.strip_prefix(&format!("{}:", self.table))
            .unwrap_or(id)
            .to_string()
    }
}

impl Catalog {
    /// Read every `[[similar]]` of a build against the schema it applies.
    pub fn read(sources: &[SourceSchema<'_>]) -> std::result::Result<Self, Vec<String>> {
        let mut tables: BTreeMap<String, String> = BTreeMap::new();
        let mut fields: BTreeMap<(String, String), ()> = BTreeMap::new();
        for source in sources {
            for text in &source.schema {
                let (defined, declared) = crate::erasure::defined(text);
                for table in defined {
                    tables
                        .entry(table)
                        .or_insert_with(|| source.manifest.key.clone());
                }
                for (table, field, _) in declared {
                    fields.insert((table, field), ());
                }
            }
        }

        let mut wrong = Vec::new();
        let mut catalog = Catalog::default();
        for source in sources {
            let module = &source.manifest.key;
            let Some(decl) = source.manifest.similar.first() else {
                continue;
            };
            let at = format!("{module}: [[similar]] {}", decl.table);
            if source.manifest.similar.len() > 1 {
                wrong.push(format!(
                    "{module} declares more than one [[similar]]; one module, one `.similar` tool"
                ));
                continue;
            }
            if tables.get(&decl.table) != Some(module) {
                wrong.push(format!(
                    "{at}: {module} does not define `{}`, so it cannot compare its records",
                    decl.table
                ));
                continue;
            }
            for field in [Some(&decl.display), decl.description.as_ref()]
                .into_iter()
                .flatten()
            {
                if !fields.contains_key(&(decl.table.clone(), field.clone())) {
                    wrong.push(format!(
                        "{at}: `{field}` is not a field of `{}` in the schema",
                        decl.table
                    ));
                }
            }
            catalog.sources.insert(
                module.clone(),
                Source {
                    module: module.clone(),
                    table: decl.table.clone(),
                    display: decl.display.clone(),
                    description: decl.description.clone(),
                },
            );
        }
        if wrong.is_empty() {
            Ok(catalog)
        } else {
            Err(wrong)
        }
    }

    pub fn get(&self, module: &str) -> Option<&Source> {
        self.sources.get(module)
    }

    pub fn all(&self) -> impl Iterator<Item = &Source> {
        self.sources.values()
    }
}

/// What the build hands the platform: its similar sources.
#[derive(Clone, Copy)]
pub struct Build {
    pub catalog: fn() -> Result<&'static Catalog>,
}

static BUILD: std::sync::OnceLock<Build> = std::sync::OnceLock::new();

fn catalog() -> Result<&'static Catalog> {
    let build = BUILD
        .get()
        .ok_or_else(|| AppError::internal("report.not_built"))?;
    (build.catalog)()
}

/// Display fields declared in `module.toml` (`[[similar]] display`), by table.
/// `sample` is `code` and `kb_article` is `title`. Empty until [`know`]: a
/// process with no build still indexes a field named `name`.
pub fn display_fields() -> BTreeMap<String, String> {
    let Ok(catalog) = catalog() else {
        return BTreeMap::new();
    };
    catalog
        .sources
        .values()
        .map(|source| (source.table.clone(), source.display.clone()))
        .collect()
}

/// What turns text into the vectors this module stores. Said once, at boot, by
/// the same server that gives the help its embedder.
static EMBEDDER: std::sync::OnceLock<std::sync::Arc<dyn Embedder>> = std::sync::OnceLock::new();

pub fn understand(embedder: std::sync::Arc<dyn Embedder>) {
    let _ = EMBEDDER.set(embedder);
}

fn embedder() -> Option<&'static std::sync::Arc<dyn Embedder>> {
    EMBEDDER.get()
}

/// Whether this server has a model to embed with, so the background pass knows
/// whether it has anything to do.
pub fn has_embedder() -> bool {
    EMBEDDER.get().is_some()
}

/// Whether this action answers a result set the model may hand on as `@r`.
pub fn is_set(action: &str) -> bool {
    matches!(
        action,
        "partners.similar" | "products.similar" | "helpdesk.similar" | "lab_samples.similar"
    )
}

/// The four tools of part E: partners, products, articles and samples.
///
/// The catalog is said once, here, and each module adds its own tool from
/// [`definition`] beside its other actions, so a module's manifest and its
/// `actions::definitions()` still name the same things.
pub fn know(build: Build) {
    let _ = BUILD.set(build);
}

/// One module's `.similar` tool, or none for a module that has no such source.
pub fn definition(module: &'static str) -> Option<ActionDef> {
    let (name, permission, summary) = match module {
        "partners" => (
            "partners.similar",
            "partners.read",
            "Find the partners nearest one partner or a result set by what they say they are",
        ),
        "products" => (
            "products.similar",
            "products.read",
            "Find the products nearest one product or a result set by name and code",
        ),
        "helpdesk" => (
            "helpdesk.similar",
            "helpdesk.read",
            "Find the knowledge-base articles nearest one article or a result set",
        ),
        "lab_samples" => (
            "lab_samples.similar",
            "lab_samples.read",
            "Find the samples nearest one sample or a result set by what they are",
        ),
        _ => return None,
    };
    Some(ActionDef {
        name,
        permission,
        kind: ActionKind::Read,
        confirm: false,
        script_safe: false,
        summary,
        personal: &[],
        handler: match module {
            "partners" => |ctx, input| Box::pin(run(ctx, "partners", input)),
            "products" => |ctx, input| Box::pin(run(ctx, "products", input)),
            "helpdesk" => |ctx, input| Box::pin(run(ctx, "helpdesk", input)),
            _ => |ctx, input| Box::pin(run(ctx, "lab_samples", input)),
        },
    })
}

/// The hooks that keep a vector up to date as a record is made or changed.
/// A failure to index never fails the write: the background pass will find it.
pub fn hooks() -> Vec<HookDef> {
    vec![
        hook("partners.similar_create", "partners.create", "partners"),
        hook("partners.similar_update", "partners.update", "partners"),
        hook("products.similar_create", "products.create", "products"),
        hook("products.similar_update", "products.update", "products"),
        hook(
            "helpdesk.similar_write",
            "helpdesk.write_article",
            "helpdesk",
        ),
        hook("helpdesk.similar_publish", "helpdesk.publish", "helpdesk"),
        hook(
            "lab_samples.similar_receive",
            "lab_samples.receive",
            "lab_samples",
        ),
        hook(
            "lab_samples.similar_portion",
            "lab_samples.take_portion",
            "lab_samples",
        ),
    ]
}

fn hook(name: &'static str, action: &'static str, module: &'static str) -> HookDef {
    HookDef {
        name,
        action,
        when: When::After,
        summary: "Keep the record's search-by-meaning vector up to date",
        handler: match module {
            "partners" => |ctx, _, answer| Box::pin(index_answer(ctx, "partners", answer)),
            "products" => |ctx, _, answer| Box::pin(index_answer(ctx, "products", answer)),
            "helpdesk" => |ctx, _, answer| Box::pin(index_answer(ctx, "helpdesk", answer)),
            _ => |ctx, _, answer| Box::pin(index_answer(ctx, "lab_samples", answer)),
        },
    }
}

async fn index_answer(ctx: Ctx, module: &'static str, answer: Option<Value>) -> Result<()> {
    let Some(embedder) = embedder() else {
        return Ok(());
    };
    let Some(id) = answer
        .as_ref()
        .and_then(|answer| answer.get("id"))
        .and_then(Value::as_str)
    else {
        return Ok(());
    };
    let source = match catalog().ok().and_then(|catalog| catalog.get(module)) {
        Some(source) => source,
        None => return Ok(()),
    };
    if let Err(err) = index_record_with(ctx.handle(), source, embedder.as_ref(), id).await {
        tracing::warn!(code = %err.code, module, "a record was not indexed for search by meaning");
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct Asked {
    of: Value,
    #[serde(default, deserialize_with = "crate::wire::optional_whole")]
    limit: Option<i64>,
}

/// The most records one person is shown.
const MOST: usize = 50;
const FEW: usize = 6;

async fn run(ctx: Ctx, module: &'static str, input: Value) -> Result<Value> {
    let asked: Asked = crate::wire::read(input)?;
    let source = catalog()?
        .get(module)
        .cloned()
        .ok_or_else(|| AppError::internal("report.not_built"))?;
    let ids = referred(&asked.of, &source.table)?;
    if ids.is_empty() {
        return Err(AppError::new("similar.not_found").on_field("of"));
    }
    let embedder = embedder().ok_or_else(|| AppError::new("similar.not_available"))?;
    let limit = asked
        .limit
        .and_then(|limit| usize::try_from(limit).ok())
        .filter(|limit| *limit > 0)
        .unwrap_or(FEW)
        .min(MOST);
    let rows = nearest(&ctx, &source, embedder.as_ref(), &ids, limit).await?;
    let columns = columns_of(&source);
    let rows: Vec<Value> = rows;
    serde_json::to_value(crate::report_run::Answer {
        surface: "report",
        source: source.module.clone(),
        title: format!("similar.title.{}", source.module),
        view: crate::report_run::View::Table,
        columns,
        count: rows.len(),
        rows,
        value: None,
        chips: Vec::new(),
        input: serde_json::json!({ "of": ids, "limit": limit }),
    })
    .map_err(|_| AppError::internal("action.bad_output"))
}

fn columns_of(source: &Source) -> Vec<crate::report_run::ShownColumn> {
    let mut columns = vec![column(source, &source.display)];
    if let Some(description) = &source.description {
        columns.push(column(source, description));
    }
    columns
}

fn column(source: &Source, field: &str) -> crate::report_run::ShownColumn {
    crate::report_run::ShownColumn {
        field: field.to_string(),
        label: format!("{}.field.{field}", source.module),
        numeric: false,
        kind: "text".into(),
        of: None,
    }
}

/// The ids an `of` stands for: one record by id, or a report's rows. A report
/// row carries its id; a value that is neither is refused. The wire's id is
/// plain (`alpha`); a caller that sends the record id (`partner:alpha`) is
/// understood as the same record.
fn referred(of: &Value, table: &str) -> Result<Vec<String>> {
    let prefix = format!("{table}:");
    let bare = |id: &str| id.strip_prefix(&prefix).unwrap_or(id).to_string();
    let one = |value: &Value| -> Option<String> {
        match value {
            Value::String(id) if !id.is_empty() => Some(bare(id)),
            Value::Object(map) => map
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(bare),
            _ => None,
        }
    };
    let ids: Vec<String> = match of {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        other => one(other).into_iter().collect(),
    };
    Ok(ids)
}

/// Store the model's identity and one vector for every record it made. The
/// table is the build's, not a person's: a workspace's request user may read
/// and write its rows, because that user is an editor, but only the server
/// defines it. The alert reader may read a vector and may not write one
/// (spec 177).
pub async fn migrate(handle: &Handle) -> Result<()> {
    ensure_store(handle).await
}

async fn ensure_store(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query(
            "DEFINE TABLE IF NOT EXISTS meaning_vector SCHEMAFULL PERMISSIONS FOR select FULL;
             DEFINE FIELD IF NOT EXISTS record ON meaning_vector TYPE record;
             DEFINE FIELD IF NOT EXISTS source ON meaning_vector TYPE string;
             DEFINE FIELD IF NOT EXISTS model ON meaning_vector TYPE string;
             DEFINE FIELD IF NOT EXISTS revision ON meaning_vector TYPE string;
             DEFINE FIELD IF NOT EXISTS dimension ON meaning_vector TYPE int;
             DEFINE FIELD IF NOT EXISTS text_hash ON meaning_vector TYPE string;
             DEFINE FIELD IF NOT EXISTS vector ON meaning_vector TYPE array<float>;
             DEFINE FIELD IF NOT EXISTS updated_at ON meaning_vector TYPE datetime
                 DEFAULT time::now() VALUE time::now();
             DEFINE INDEX IF NOT EXISTS meaning_vector_one ON meaning_vector
                 FIELDS source, record UNIQUE;",
        )
        .await?
        .check()?;
    Ok(())
}

/// The records of this source with these ids that are in the companies this
/// request sees (spec 189).
async fn readable(handle: &Handle, source: &Source, ids: &[String]) -> Result<Vec<Value>> {
    let fields = source.fields();
    let wall = company::wall(&source.table).unwrap_or_else(|| "true".into());
    let (open, companies) = company::bound(handle);
    let mut response = company::reading(handle, &source.table)
        .conn()
        .query(format!(
            "SELECT {fields} FROM {} WHERE record::id(id) IN $ids AND {wall}",
            source.table
        ))
        .bind(("ids", ids.to_vec()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?;
    response.take(0).map_err(AppError::from)
}

/// One record's text, as the person may read it, or none when it is not there.
async fn text_of(handle: &Handle, source: &Source, id: &str) -> Result<Option<String>> {
    let rows = readable(handle, source, &[source.bare(id)]).await?;
    Ok(rows.first().map(|row| {
        source.text(
            row.get(&source.display).unwrap_or(&Value::Null),
            source
                .description
                .as_ref()
                .and_then(|field| row.get(field))
                .unwrap_or(&Value::Null),
        )
    }))
}

fn text_hash(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

async fn stored(handle: &Handle, source: &Source, id: &str) -> Result<Option<Value>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT model, revision, dimension, text_hash FROM meaning_vector
             WHERE source = $source AND record::id(record) = $id ORDER BY id LIMIT 1",
        )
        .bind(("source", source.module.clone()))
        .bind(("id", source.bare(id)))
        .await?;
    let rows: Vec<Value> = response.take(0)?;
    Ok(rows.into_iter().next())
}

async fn put_vector(
    handle: &Handle,
    source: &Source,
    id: &str,
    model: &ModelId,
    vector: &[Nearness],
    hash: &str,
) -> Result<()> {
    let row = source.bare(id);
    // One statement. An UPSERT with no id of its own retries a unique-index
    // collision as an update of the row that holds `(source, record)`, so a
    // second indexer does not fail the create.
    handle
        .conn()
        .query(
            "UPSERT meaning_vector SET
                 record = type::record($table, $row), source = $source,
                 model = $model, revision = $revision, dimension = $dimension,
                 text_hash = $hash, vector = $vector
             WHERE source = $source AND record = type::record($table, $row)",
        )
        .bind(("table", source.table.clone()))
        .bind(("row", row))
        .bind(("source", source.module.clone()))
        .bind(("model", model.name.clone()))
        .bind(("revision", model.revision.clone()))
        .bind((
            "dimension",
            i64::try_from(model.dimension).unwrap_or(i64::MAX),
        ))
        .bind(("hash", hash.to_string()))
        .bind(("vector", vector.to_vec()))
        .await?
        .check()?;
    Ok(())
}

/// Index one record now, if its text changed or its model did.
pub async fn index_record_with(
    handle: &Handle,
    source: &Source,
    embedder: &dyn Embedder,
    id: &str,
) -> Result<bool> {
    let Some(text) = text_of(handle, source, id).await? else {
        return Ok(false);
    };
    let model = embedder.model();
    let hash = text_hash(&text);
    if let Some(row) = stored(handle, source, id).await? {
        let same = row["model"].as_str() == Some(model.name.as_str())
            && row["revision"].as_str() == Some(model.revision.as_str())
            && row["dimension"].as_u64() == Some(model.dimension as u64)
            && row["text_hash"].as_str() == Some(hash.as_str());
        if same {
            return Ok(false);
        }
    }
    let vectors = embedder.embed_many(&[&text])?;
    let vector = vectors
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("meaning.failed"))?;
    let model = ModelId::new(model.name, model.revision, vector.len());
    put_vector(handle, source, id, &model, &vector, &hash).await?;
    Ok(true)
}

/// Make every record of one source current, in batches, from the beginning.
/// Rows already made by this model, with this text, are left alone; a pass cut
/// short begins again and skips them, so it resumes where it was without a
/// cursor to keep.
pub async fn reindex_source_with(
    handle: &Handle,
    source: &Source,
    embedder: &dyn Embedder,
    batch: usize,
) -> Result<usize> {
    let model = embedder.model();
    let mut after = String::new();
    let mut made = 0;
    loop {
        let fields = source.fields();
        let mut response = handle
            .conn()
            .query(format!(
                "SELECT {fields} FROM {} WHERE record::id(id) > $after
                 ORDER BY id LIMIT $batch",
                source.table
            ))
            .bind(("after", after.clone()))
            .bind(("batch", i64::try_from(batch.max(1)).unwrap_or(1)))
            .await?;
        let records: Vec<Value> = response.take(0)?;
        if records.is_empty() {
            break;
        }
        let ids: Vec<String> = records
            .iter()
            .filter_map(|row| row["id"].as_str().map(str::to_string))
            .collect();
        let mut existing: HashMap<String, Value> = HashMap::new();
        let mut request = handle.conn().query(
            "SELECT record::id(record) AS id, model, revision, dimension, text_hash
             FROM meaning_vector WHERE source = $source AND record::id(record) IN $ids",
        );
        request = request
            .bind(("source", source.module.clone()))
            .bind(("ids", ids.clone()));
        let mut found = request.await?;
        let rows: Vec<Value> = found.take(0)?;
        for row in rows {
            if let Some(id) = row["id"].as_str() {
                existing.insert(id.to_string(), row);
            }
        }
        let mut texts = Vec::new();
        let mut wanted = Vec::new();
        for row in &records {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let text = source.text(
                row.get(&source.display).unwrap_or(&Value::Null),
                source
                    .description
                    .as_ref()
                    .and_then(|field| row.get(field))
                    .unwrap_or(&Value::Null),
            );
            let hash = text_hash(&text);
            let current = existing.get(id).is_some_and(|row| {
                row["model"].as_str() == Some(model.name.as_str())
                    && row["revision"].as_str() == Some(model.revision.as_str())
                    && row["dimension"].as_u64() == Some(model.dimension as u64)
                    && row["text_hash"].as_str() == Some(hash.as_str())
            });
            if !current {
                wanted.push((id.to_string(), hash));
                texts.push(text);
            }
        }
        if !texts.is_empty() {
            let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
            let vectors = embedder.embed_many(&refs)?;
            for ((id, hash), vector) in wanted.into_iter().zip(vectors) {
                let model = ModelId::new(model.name.clone(), model.revision.clone(), vector.len());
                put_vector(handle, source, &id, &model, &vector, &hash).await?;
                made += 1;
            }
        }
        after = ids.last().cloned().unwrap_or_default();
        if ids.len() < batch.max(1) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Ok(made)
}

/// Make every similar source of one workspace current: what a server does at
/// boot, and again on a slow beat.
pub async fn reindex(handle: &Handle) -> Result<usize> {
    let Some(embedder) = embedder() else {
        return Ok(0);
    };
    let catalog = catalog()?;
    let mut made = 0;
    for source in catalog.all() {
        match reindex_source_with(handle, source, embedder.as_ref(), 32).await {
            Ok(count) => made += count,
            // A workspace without this module has no table to read; there is
            // nothing to index, and the rest of its sources still are.
            Err(err) => tracing::debug!(
                code = %err.code,
                module = source.module,
                "a similar source was not indexed in this workspace"
            ),
        }
    }
    Ok(made)
}

/// The nearest records to the ones `ids` name, as rows the report surface can
/// draw. A row from another model, or one still waiting to be made again, is
/// skipped; every other way of finding it still finds it.
pub async fn nearest(
    ctx: &Ctx,
    source: &Source,
    embedder: &dyn Embedder,
    ids: &[String],
    limit: usize,
) -> Result<Vec<Value>> {
    let handle = ctx.handle();
    let mut wanted = Vec::new();
    let mut texts = Vec::new();
    for id in ids {
        let id = source.bare(id);
        match text_of(handle, source, &id).await? {
            Some(text) => {
                wanted.push(id);
                texts.push(text);
            }
            // A record the person may not read is not one they can compare.
            None => return Err(AppError::new("similar.not_found").on_field("of")),
        }
    }
    if wanted.is_empty() {
        return Err(AppError::new("similar.not_found").on_field("of"));
    }
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let asked = embedder.embed_many(&refs)?;
    let model = embedder.model();
    // Filtered before it is ranked: another company's records would take the
    // places of the reader's own.
    let wall = company::wall_at(&source.table, "record.").unwrap_or_else(|| "true".into());
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(record) AS id, vector FROM meaning_vector
             WHERE source = $source AND model = $model AND revision = $revision
               AND dimension = $dimension AND {wall}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("source", source.module.clone()))
        .bind(("model", model.name.clone()))
        .bind(("revision", model.revision.clone()))
        .bind((
            "dimension",
            i64::try_from(model.dimension).unwrap_or(i64::MAX),
        ))
        .await?;
    let stored: Vec<Value> = response.take(0)?;
    let mut nearest: HashMap<String, Nearness> = HashMap::new();
    for row in stored {
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        if wanted.iter().any(|wanted| wanted == id) {
            continue;
        }
        let Some(vector) = row["vector"].as_array() else {
            continue;
        };
        let vector: Vec<Nearness> = vector
            .iter()
            .filter_map(Value::as_f64)
            .map(|number| number as Nearness)
            .collect();
        if vector.len() != model.dimension {
            continue;
        }
        let near = asked
            .iter()
            .map(|asked| {
                asked
                    .iter()
                    .zip(&vector)
                    .map(|(a, b)| a * b)
                    .sum::<Nearness>()
            })
            .fold(Nearness::MIN, Nearness::max);
        nearest.insert(id.to_string(), near);
    }
    let mut ranked: Vec<(String, Nearness)> = nearest.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    ranked.truncate(limit);
    let ids: Vec<String> = ranked.iter().map(|(id, _)| id.clone()).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = readable(handle, source, &ids).await?;
    let mut by_id: HashMap<String, Value> = rows
        .into_iter()
        .filter_map(|row| row["id"].as_str().map(|id| (id.to_string(), row.clone())))
        .collect();
    Ok(ids.into_iter().filter_map(|id| by_id.remove(&id)).collect())
}
