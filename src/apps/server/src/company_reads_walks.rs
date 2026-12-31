//! Every read that takes its table from a declaration stays inside the
//! reader's companies (spec 189): each `[[reportable]]` source, each
//! `[[similar]]` source, and each table the assistant's name index reads.
//!
//! Where a row's company is comes from the workspace's own schema, not from
//! `company.rs`: a table's company field, or the link to the record it hangs
//! from. A new source is walked here the day its module declares it.
#![cfg(test)]

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use xlarge_platform::agents::{Level, guard};
use xlarge_platform::company::{self, TAGGED};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::help::{Embedder, ModelId, Nearness};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::similar;

use crate::walk_helpers::{Fixture, ready};
use crate::workspace_tables::WORKSPACE;

const PASSWORD: &str = "a long enough password";

/// Tables with a name whose link to a company's record describes them and does
/// not own them.
const SHARED: &[(&str, &str)] = &[(
    "course_certificate",
    "a course is every company's; its test method only says what it teaches",
)];

/// Links that say who a row is about, never whose it is.
const PEOPLE: &[&str] = &["app_user", "session"];

/// The other company's text is the nearest one there is, so a read that ranks
/// before it filters has no room left for the reader's own record.
struct Stand;

impl Stand {
    fn vector(text: &str) -> Vec<Nearness> {
        if text.contains("second") {
            vec![0.9, 0.4]
        } else {
            vec![1.0, 0.0]
        }
    }
}

impl Embedder for Stand {
    fn embed(&self, text: &str) -> Result<Vec<Nearness>> {
        Ok(Self::vector(text))
    }

    fn model(&self) -> ModelId {
        ModelId::new("company-reads", "1", 2)
    }

    fn embed_many(&self, texts: &[&str]) -> Result<Vec<Vec<Nearness>>> {
        Ok(texts.iter().map(|text| Self::vector(text)).collect())
    }
}

/// The schema a workspace really has: each table's definition and its fields
/// with the tables they link to.
struct Schema {
    tables: BTreeMap<String, String>,
    fields: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl Schema {
    async fn read(handle: &Handle) -> Self {
        let info = info(handle, "INFO FOR DB").await;
        let tables: BTreeMap<String, String> = info["tables"]
            .as_object()
            .expect("tables")
            .iter()
            .filter(|(table, _)| !table.starts_with('_'))
            .map(|(table, define)| {
                let define = define.as_str().expect("a definition").to_string();
                (table.clone(), define)
            })
            .collect();
        let mut fields = BTreeMap::new();
        for table in tables.keys() {
            let info = self::info(handle, &format!("INFO FOR TABLE {table}")).await;
            let links = info["fields"]
                .as_object()
                .expect("fields")
                .iter()
                .map(|(field, define)| (field.clone(), linked(define.as_str().unwrap_or(""))))
                .collect();
            fields.insert(table.clone(), links);
        }
        Self { tables, fields }
    }

    /// The field that says whose a row is, and the table it points to: the
    /// company itself, or a record that has one. None is a shared table.
    fn owner(&self, table: &str, hops: usize) -> Option<(String, String)> {
        if TAGGED.contains(&table) {
            let field = if table.starts_with("crm_") {
                "company_ref"
            } else {
                "company"
            };
            return Some((field.into(), "company".into()));
        }
        if SHARED.iter().any(|(shared, _)| *shared == table) {
            return None;
        }
        if let Some((link, parent)) = company::reached_through(table) {
            return Some((link.into(), parent.into()));
        }
        let links: Vec<(&String, &String)> = self
            .fields
            .get(table)?
            .iter()
            .flat_map(|(field, to)| to.iter().map(move |to| (field, to)))
            .filter(|(_, to)| !PEOPLE.contains(&to.as_str()) && to.as_str() != table)
            .collect();
        links
            .iter()
            .find(|(_, to)| to.as_str() == "company" || TAGGED.contains(&to.as_str()))
            .or_else(|| {
                links
                    .iter()
                    .find(|(_, to)| hops > 1 && self.owner(to, hops - 1).is_some())
            })
            .map(|(field, to)| (field.to_string(), to.to_string()))
    }

    /// The tables a row of this one needs to have a company: itself, then up.
    fn chain(&self, table: &str) -> Vec<(String, String, String)> {
        let mut chain = Vec::new();
        let mut at = table.to_string();
        while let Some((field, to)) = self.owner(&at, 2) {
            chain.push((at, field, to.clone()));
            if to == "company" {
                break;
            }
            at = to;
        }
        chain
    }
}

async fn info(handle: &Handle, statement: &str) -> Value {
    let mut response = handle.conn().query(statement).await.expect("the schema");
    let found: Option<Value> = response.take(0).expect("the schema");
    found.expect("the schema")
}

fn linked(define: &str) -> Vec<String> {
    define
        .split("record<")
        .skip(1)
        .filter_map(|rest| rest.split('>').next())
        .flat_map(|tables| tables.split('|'))
        .map(|table| table.trim().to_string())
        .collect()
}

/// One row of each of these tables in each company. The table keeps who may
/// read it, and loses its field rules: what a row must say to be valid is its
/// module's own test.
async fn one_row_in_each_company(
    fixture: &Fixture,
    schema: &Schema,
    tables: &BTreeSet<String>,
    display: &BTreeMap<String, String>,
) {
    let server = fixture
        .db
        .tenant_as_server(&fixture.tenant)
        .await
        .expect("the server's own handle");
    let mut rows: BTreeMap<String, (String, String)> = BTreeMap::new();
    for table in tables {
        for (table, field, to) in schema.chain(table) {
            rows.insert(table, (field, to));
        }
    }
    for (table, (field, to)) in &rows {
        let define = schema.tables[table].replace("SCHEMAFULL", "SCHEMALESS");
        let shown = display.get(table).map_or("name", String::as_str);
        let mut sql = format!("REMOVE TABLE {table}; {define};");
        // What stands outside the stock is every company's, a shelf is not.
        let kind = if table == "stock_location" {
            ", kind = 'internal'"
        } else {
            ""
        };
        for (id, company, words) in [
            ("first_the", "the", "first"),
            ("second_the", "the", "second"),
            ("first_north", "north", "first"),
        ] {
            let owner = if to == "company" { company } else { id };
            sql.push_str(&format!(
                "CREATE {table}:{id} SET {field} = {to}:{owner}, name = '{table} {id}',
                     {shown} = '{table} {id} {words}'{kind};"
            ));
        }
        server
            .conn()
            .query(sql)
            .await
            .and_then(|response| response.check())
            .unwrap_or_else(|err| panic!("{table}: {err}"));
    }
}

/// Somebody who is in this company and in no other.
pub(crate) async fn only_in(fixture: &Fixture, company: &str) -> Ctx {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let email = format!("{company}@example.com");
    let user = identity::create_user(
        &handle,
        NewUser {
            email: email.clone(),
            name: "Reader".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await
    .expect("a person");
    identity::add_company_member(&handle, company, &user.id)
        .await
        .expect("a member");
    let token = fixture.sign_in(&email, PASSWORD).await;
    let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &token)
        .await
        .expect("a session");
    assert_eq!(ctx.companies(), [company.to_string()]);
    ctx
}

async fn two_companies() -> (Fixture, Schema) {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let (status, answer) = fixture
        .post(
            json!({ "surfaceId": "", "action": "identity.add_company",
                    "context": { "id": "north", "name": "Northern Holding" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let handle = fixture
        .db
        .tenant_as_server(&fixture.tenant)
        .await
        .expect("the server's own handle");
    let schema = Schema::read(&handle).await;
    (fixture, schema)
}

fn ids(rows: &[Value]) -> BTreeSet<String> {
    rows.iter()
        .filter_map(|row| row["id"].as_str().map(str::to_string))
        .collect()
}

fn those(company: &str) -> BTreeSet<String> {
    ["first_the", "second_the", "first_north"]
        .into_iter()
        .filter(|id| id.ends_with(company))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn every_reportable_source_answers_the_readers_companies_only() {
    let (fixture, schema) = two_companies().await;
    let catalog = crate::modules::reportable().expect("the sources");
    let sources: Vec<_> = catalog
        .sources()
        .filter(|source| schema.owner(&source.table, 2).is_some())
        .collect();
    let named: BTreeSet<&str> = sources.iter().map(|source| source.name.as_str()).collect();
    for expected in ["invoice", "payments", "purchase", "sales", "stock"] {
        assert!(named.contains(expected), "{expected} is not in {named:?}");
    }
    let tables = sources.iter().map(|source| source.table.clone()).collect();
    one_row_in_each_company(&fixture, &schema, &tables, &BTreeMap::new()).await;

    let mut wrong = Vec::new();
    for company in ["the", "north"] {
        let ctx = only_in(&fixture, company).await;
        for source in &sources {
            let columns: Vec<&str> = source
                .shown(Role::Owner)
                .iter()
                .map(|field| field.name.as_str())
                .collect();
            let plan = catalog
                .plan(
                    Role::Owner,
                    &|_| true,
                    &ctx.today(),
                    json!({ "source": source.name, "columns": columns, "limit": 200 }),
                )
                .unwrap_or_else(|err| panic!("{}: {err:?}", source.name));
            let rows = plan
                .run(&ctx)
                .await
                .unwrap_or_else(|err| panic!("{}: {err:?}", source.name));
            if ids(&rows) != those(company) {
                wrong.push(format!("{} in {company}: {:?}", source.name, ids(&rows)));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn every_similar_source_compares_the_readers_companies_only() {
    let (fixture, schema) = two_companies().await;
    let catalog = crate::modules::similar().expect("the sources");
    let sources: Vec<_> = catalog
        .all()
        .filter(|source| schema.owner(&source.table, 2).is_some())
        .collect();
    assert!(
        sources.iter().any(|source| source.table == "kb_article"),
        "{sources:?}"
    );
    let tables = sources.iter().map(|source| source.table.clone()).collect();
    one_row_in_each_company(&fixture, &schema, &tables, &similar::display_fields()).await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    for source in &sources {
        let made = similar::reindex_source_with(&handle, source, &Stand, 32)
            .await
            .expect("the vectors");
        assert_eq!(made, 3, "{}", source.table);
    }

    let ctx = only_in(&fixture, "the").await;
    for source in &sources {
        let near = similar::nearest(&ctx, source, &Stand, &["first_the".into()], 1)
            .await
            .expect("the nearest record");
        assert_eq!(
            ids(&near),
            BTreeSet::from(["second_the".to_string()]),
            "{}: another company's record was shown, or took the place of the reader's",
            source.table
        );
        let refused = similar::nearest(&ctx, source, &Stand, &["first_north".into()], 1)
            .await
            .expect_err("another company's record is not one to compare");
        assert_eq!(refused.code, "similar.not_found", "{}", source.table);
    }
}

#[tokio::test]
async fn the_assistants_name_index_holds_the_readers_companies_only() {
    let (fixture, schema) = two_companies().await;
    let display = similar::display_fields();
    let tables: BTreeSet<String> = schema
        .fields
        .iter()
        .filter(|(table, fields)| {
            (fields.contains_key("name") || display.contains_key(*table))
                && schema.owner(table, 2).is_some()
                && !xlarge_platform::surql::PRIVATE.contains(&table.as_str())
        })
        .map(|(table, _)| table.clone())
        .collect();
    for expected in ["project", "crm_stage", "kb_article", "pos_table"] {
        assert!(tables.contains(expected), "{expected} is not in {tables:?}");
    }
    one_row_in_each_company(&fixture, &schema, &tables, &display).await;

    let mut wrong = Vec::new();
    for company in ["the", "north"] {
        let ctx = only_in(&fixture, company).await;
        let run = guard::Run::start(ctx.handle(), Level::Blind, true, ctx.now())
            .await
            .expect("the name index");
        for table in &tables {
            let known: BTreeSet<String> = run
                .known_names()
                .iter()
                .filter(|name| name.kind == *table)
                .map(|name| name.id.clone())
                .collect();
            if known != those(company) {
                wrong.push(format!("{table} in {company}: {known:?}"));
            }
        }
        let companies: BTreeSet<&str> = run
            .known_names()
            .iter()
            .filter(|name| name.kind == "company")
            .map(|name| name.id.as_str())
            .collect();
        if companies != BTreeSet::from([company]) {
            wrong.push(format!("company in {company}: {companies:?}"));
        }
        // A person's name is everybody's, and it is on a table no company
        // session may read.
        assert!(
            run.known_names().iter().any(|name| name.kind == "app_user"),
            "the people of the workspace are no longer known by name"
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every table of the build says whose its rows are, in one place and once: it
/// carries the company, it hangs from a record that does, or the whole
/// workspace shares it for a reason somebody wrote down. The schema is the one
/// a workspace really has, so a new table is asked the day it is added.
#[tokio::test]
async fn every_table_is_a_company_s_or_the_workspace_s_on_purpose() {
    let (_fixture, schema) = two_companies().await;
    let mut wrong = Vec::new();
    let mut shared = BTreeSet::new();
    for (why, tables) in WORKSPACE {
        assert!(!why.is_empty(), "a shared table needs a reason: {tables}");
        for table in tables.split_whitespace() {
            if !schema.tables.contains_key(table) {
                wrong.push(format!("{table}: shared, and no such table"));
            }
            if !shared.insert(table) {
                wrong.push(format!("{table}: shared twice"));
            }
        }
    }
    for table in schema.tables.keys() {
        let tagged = TAGGED.contains(&table.as_str());
        let through = company::reached_through(table);
        let said = [tagged, through.is_some(), shared.contains(table.as_str())];
        match said.iter().filter(|said| **said).count() {
            1 => {}
            0 => {
                let links: BTreeSet<&String> = schema.fields[table].values().flatten().collect();
                wrong.push(format!(
                    "{table}: nobody says whose it is; it links to {links:?}"
                ));
            }
            _ => wrong.push(format!("{table}: said to be more than one of these")),
        }
        let leads = |field: &str, to: &str| {
            schema.fields[table]
                .get(field)
                .is_some_and(|tables| tables.iter().any(|table| table == to))
        };
        if tagged {
            let (field, to) = schema.owner(table, 1).expect("a tagged table");
            if !leads(&field, &to) {
                wrong.push(format!("{table}: tagged, and {field} is not a {to}"));
            }
        }
        if let Some((link, parent)) = through {
            if !leads(link, parent) {
                wrong.push(format!("{table}: {link} does not lead to {parent}"));
            }
            if parent != "company" && !company::places(parent) {
                wrong.push(format!("{table}: {parent} has no company to give"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "say whose the rows are, in `TAGGED` or `REACHED_THROUGH` \
         (src/platform/src/company.rs) or in `WORKSPACE` (workspace_tables.rs):\n{}",
        wrong.join("\n")
    );
}

/// Kinds of record a write is about that every company shares on purpose,
/// though their table links to a company's record or is not the kind's name.
const SHARED_KINDS: &[(&str, &str)] = &[
    (
        "competence_record",
        "a person's competence is theirs in every company; its test method only names it",
    ),
    (
        "course_assignment",
        "a course is every company's; its test method only says what it teaches",
    ),
    (
        "course_offer",
        "a course is every company's; its test method only says what it teaches",
    ),
    (
        "course_revision",
        "a course is every company's; its test method only says what it teaches",
    ),
    (
        "workspace_billing",
        "the workspace's own bill, not a company's",
    ),
    (
        "workspace_menu",
        "the workspace's own menu, not a company's",
    ),
    (
        "workspace_module",
        "the workspace's own modules, not a company's",
    ),
    (
        "workspace_plan",
        "the workspace's own plan, not a company's",
    ),
    (
        "workspace_preset",
        "the workspace's own preset, not a company's",
    ),
];

/// Every kind of record a write says it is about (spec 008) is read only by
/// the people of its company, through `audit.history` and a record's talk.
/// The wall places it: its table carries the company,
/// or it hangs from a record that does. A kind the wall does not place, whose
/// table the schema says belongs to a company or that names no table, is
/// refused here, unless it is listed as shared on purpose.
#[tokio::test]
async fn every_subject_kind_is_read_in_its_company_or_shared_on_purpose() {
    let (fixture, schema) = two_companies().await;
    let registry = crate::modules::registry().expect("the registry");
    let kinds: BTreeSet<&str> = registry.subjects().map(|subject| subject.kind).collect();
    let mut unplaced = Vec::new();
    let mut placed = BTreeSet::new();
    for kind in kinds {
        if SHARED_KINDS.iter().any(|(shared, _)| *shared == kind) {
            continue;
        }
        let table = company::table_of(kind);
        if company::places(kind) {
            placed.insert(kind);
        } else if !schema.tables.contains_key(table) {
            unplaced.push(format!("{kind}: no table of that name"));
        } else if let Some((field, to)) = schema.owner(table, 2) {
            unplaced.push(format!("{kind}: {table}.{field} -> {to}"));
        }
    }
    assert!(
        unplaced.is_empty(),
        "kinds the company wall does not place:\n{}",
        unplaced.join("\n")
    );
    for expected in [
        "livechat",
        "stock_location",
        "stock_count",
        "stock_transfer",
    ] {
        assert!(placed.contains(expected), "{expected} is not in {placed:?}");
    }
    let tables = placed
        .iter()
        .map(|kind| company::table_of(kind).to_string())
        .collect();
    one_row_in_each_company(&fixture, &schema, &tables, &BTreeMap::new()).await;

    let ctx = only_in(&fixture, "the").await;
    let mut wrong = Vec::new();
    for kind in &placed {
        let own = company::may_read_record(ctx.handle(), kind, "first_the").await;
        let other = company::may_read_record(ctx.handle(), kind, "first_north").await;
        if !matches!((&own, &other), (Ok(true), Ok(false))) {
            wrong.push(format!("{kind}: its own {own:?}, the other's {other:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
