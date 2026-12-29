#![cfg(test)]
//! Every table an automation rule may name (spec 178) is walked here, so one
//! opened tomorrow is held to the company wall (spec 189) the day it is.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::manifest::{AutomationDecl, ModuleManifest};
use xlarge_platform::tenant::{self, NewTenant};

/// Each field's type, by its table: what the schemas of this build say.
fn types() -> BTreeMap<(String, String), String> {
    let mut found = BTreeMap::new();
    let platform = std::iter::once(identity::SCHEMA);
    for text in platform.chain(super::super::schema_texts()) {
        for line in text.lines() {
            let mut words = line.split_whitespace().skip_while(|word| *word != "FIELD");
            let mut words = words
                .by_ref()
                .skip(1)
                .filter(|word| !matches!(*word, "OVERWRITE" | "IF" | "NOT" | "EXISTS" | "TABLE"));
            let (Some(field), Some("ON"), Some(table)) = (words.next(), words.next(), words.next())
            else {
                continue;
            };
            if let Some(kind) = words.skip_while(|word| *word != "TYPE").nth(1) {
                found.insert(
                    (table.to_string(), field.to_string()),
                    kind.trim_end_matches(';').to_string(),
                );
            }
        }
    }
    found
}

/// The table a link points at, whether or not it may be empty.
fn linked(kind: &str) -> Option<&str> {
    let kind = kind
        .strip_prefix("option<")
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(kind);
    kind.strip_prefix("record<")?.strip_suffix('>')
}

fn opened() -> Vec<(ModuleManifest, AutomationDecl)> {
    std::iter::once(xlarge_platform::manifest().expect("the platform's manifest"))
        .chain(super::super::manifests().expect("the manifests"))
        .flat_map(|manifest| {
            let decls = manifest.automation.clone();
            decls.into_iter().map(move |decl| (manifest.clone(), decl))
        })
        .collect()
}

/// The tables a record's company is reached through, from the record's own to
/// the company: `invoice_payment`, `invoice`, `company`.
fn chain(types: &BTreeMap<(String, String), String>, table: &str, path: &str) -> Vec<String> {
    let mut tables = vec![table.to_string()];
    for field in path.split('.') {
        let at = tables.last().cloned().unwrap_or_default();
        let kind = types
            .get(&(at.clone(), field.to_string()))
            .unwrap_or_else(|| panic!("{table}: {at} has no field {field}"));
        let next = linked(kind).unwrap_or_else(|| panic!("{table}: {at}.{field} is a {kind}"));
        tables.push(next.to_string());
    }
    tables
}

/// What each declaration says is what the schema says.
#[test]
fn every_table_a_rule_may_name_says_truly_whose_its_records_are() {
    let types = types();
    let registry = super::registry().expect("a registry");
    let opened = opened();
    assert_eq!(opened.len(), registry.rule_tables().count());
    for (manifest, decl) in &opened {
        let table = decl.table.as_str();
        let links: Vec<&str> = types
            .iter()
            .filter(|((of, _), kind)| of == table && linked(kind) == Some("company"))
            .map(|((_, field), _)| field.as_str())
            .collect();
        assert!(
            types.keys().any(|(of, _)| of == table),
            "{table} is no table of this build"
        );
        if let Some(path) = &decl.company {
            assert_eq!(
                chain(&types, table, path).last().map(String::as_str),
                Some("company"),
                "{table}"
            );
            assert!(
                links.is_empty() || links == [path.as_str()],
                "{table} keeps its own company in {links:?}"
            );
        } else {
            assert!(links.is_empty(), "{table} has a company: {links:?}");
            assert!(
                !xlarge_platform::company::TAGGED.contains(&table),
                "{table} is one company's"
            );
        }
        assert!(
            !manifest
                .personal
                .iter()
                .any(|personal| personal.table == table && personal.special.is_some()),
            "{table} holds a special category of personal data"
        );
        // A rule's author must be able to hold what reading it asks for.
        let read = if decl.about {
            "activities.read".to_string()
        } else {
            format!("{}.read", manifest.key)
        };
        assert!(
            registry.iter().any(|def| def.permission == read),
            "{table}: nobody is ever asked for {read}"
        );
    }
}

/// A date rule over each of them mails the home company's record, never the
/// other's; and the action that owns each field understands what a rule sends.
#[tokio::test]
async fn every_table_a_rule_may_name_stops_at_its_authors_companies() {
    let types = types();
    let registry = super::registry().expect("a registry");
    let db = Db::in_memory()
        .await
        .expect("a database")
        .with_clock(Clock::fixed("2026-10-14T05:00:00Z").expect("a clock"));
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("a workspace");
    let handle = db
        .tenant(&TenantId::parse("acme").expect("a key"))
        .await
        .expect("a handle");
    identity::migrate(&handle).await.expect("the schema");
    let run = async |query: String| {
        handle
            .conn()
            .query(query.clone())
            .await
            .and_then(|response| response.check())
            .unwrap_or_else(|err| panic!("{query}: {err}"));
    };
    run(
        "CREATE company:subsidiary SET name = 'Subsidiary', tax_number = '1234567890',
             tax_office = 'Kadikoy', address = 'Istanbul'"
            .into(),
    )
    .await;
    let maya = identity::create_user(
        &handle,
        NewUser {
            email: "maya@example.com".into(),
            name: "Maya".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("a manager");
    identity::add_company_member(&handle, "the", &maya.id)
        .await
        .expect("a member");
    let opened = opened();
    // Every module, not the opened ones alone: one is live only with all it needs.
    for manifest in crate::modules::manifests().expect("the build") {
        if manifest.key != "platform" {
            entitlement::grant(&db, "acme", &manifest.key, None, None)
                .await
                .expect("a grant");
        }
    }
    // The rows need only their link to a company, so the tables hold anything.
    let mut tables: Vec<String> = Vec::new();
    for (_, decl) in &opened {
        let Some(path) = &decl.company else { continue };
        let mut through = chain(&types, &decl.table, path);
        through.pop();
        tables.extend(through);
    }
    tables.sort();
    tables.dedup();
    for table in &tables {
        run(format!("DEFINE TABLE {table} SCHEMALESS")).await;
    }
    let store = Store::in_memory();
    let grant = identity::sign_in(&handle, "maya@example.com", "a long enough password")
        .await
        .expect("a session");
    let manager = Ctx::open(&db, &store, "acme", &grant.token)
        .await
        .expect("the manager");
    let system = Ctx::system(&db, &store, "acme").await.expect("the machine");

    let mut wanted = Vec::new();
    for (_, decl) in &opened {
        let table = &decl.table;
        if let Some(path) = &decl.company {
            let through = chain(&types, table, path);
            let fields: Vec<&str> = path.split('.').collect();
            for (id, company) in [("home", "the"), ("other", "subsidiary")] {
                for (at, field) in fields.iter().enumerate() {
                    let (from, to) = (&through[at], &through[at + 1]);
                    let key = if to == "company" { company } else { id };
                    run(format!(
                        "UPSERT {from}:{id} SET {field} = {to}:{key}, version = 1"
                    ))
                    .await;
                }
                run(format!(
                    "UPDATE {table}:{id} SET walked_on = '2026-10-14', named = '{table} {id}'"
                ))
                .await;
            }
            registry
                .call(
                    &manager,
                    "automation.put",
                    json!({ "name": table, "model": table, "when": "date", "field": "walked_on",
                            "actions": [{ "kind": "mail", "address": "ada@example.com",
                                          "subject": "{named}", "body": "{named}" }] }),
                )
                .await
                .unwrap_or_else(|err| panic!("{table}: {err:?}"));
            wanted.push(format!("{table} home"));
        }
        let open = registry.rule_table(table).expect("an open table");
        for (field, action) in open.writers() {
            let mut input = json!({ "id": "nobody", "version": 1 });
            input[camel(field)] = Value::String("x".into());
            if let Err(err) = registry.call(&manager, action, input).await {
                assert_ne!(err.code, "action.bad_input", "{table}.{field}: {err:?}");
            }
        }
    }
    registry
        .call(&system, "automation.due", json!({}))
        .await
        .expect("a pass");
    let mut response = handle
        .conn()
        .query("SELECT VALUE subject FROM mail WHERE kind = 'automation'")
        .await
        .expect("the mail");
    let mut sent: Vec<String> = response.take(0).expect("subjects");
    sent.sort();
    wanted.sort();
    assert_eq!(sent, wanted);
}

/// A field as the wire spells it: `due_on` is `dueOn`.
fn camel(field: &str) -> String {
    let mut parts = field.split('_');
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let mut letters = part.chars();
        out.extend(letters.next().map(|first| first.to_ascii_uppercase()));
        out.push_str(letters.as_str());
    }
    out
}

/// What the audit of 2026-12-04 found a manager's rule could reach.
#[test]
fn no_private_record_and_no_owners_setting_is_open_to_rules() {
    let registry = super::registry().expect("a registry");
    for table in super::super::schema_texts()
        .into_iter()
        .chain([identity::SCHEMA])
        .flat_map(str::lines)
        .filter_map(|line| line.trim_start().strip_prefix("DEFINE TABLE "))
        .filter_map(|rest| {
            rest.split_whitespace()
                .find(|word| !matches!(*word, "OVERWRITE" | "IF" | "NOT" | "EXISTS"))
        })
    {
        let private = [
            "agent",
            "ai_",
            "app_user",
            "approval",
            "connector",
            "ldap",
            "lending",
            "mail",
            "ohs_",
            "payroll",
            "personnel",
            "proposal",
            "session",
            "sso",
            "talk",
        ]
        .iter()
        .any(|start| table.starts_with(start));
        assert!(
            !private || registry.rule_table(table).is_none(),
            "{table} is open to rules"
        );
    }
}
