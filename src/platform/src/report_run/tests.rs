use super::*;
use std::collections::BTreeSet;

use crate::manifest::ModuleManifest;
use crate::reportable::SourceSchema;

fn manifest() -> ModuleManifest {
    ModuleManifest::parse(
        r#"
key = "partners"
name = "Partners"
group = "master_data"
edition = "community"
schema_version = 1

[[personal]]
table = "partner"
fields = ["name", "tax_number"]

[[read_policies]]
name = "partners.tax_number"
actions = ["partners.list"]
fields = ["taxNumber"]
hidden_from = ["staff"]

[[reportable]]
name = "partners"
table = "partner"
date = "created_at"

[[reportable.fields]]
name = "name"
kind = "text"
filter = true
group = true
sort = true
show = true

[[reportable.fields]]
name = "tax_number"
kind = "text"
filter = true
sort = true
show = true

[[reportable.fields]]
name = "city"
kind = "text"
filter = true
group = true
sort = true
show = true

[[reportable.fields]]
name = "kind"
kind = "enum"
filter = true
group = true
sort = true
show = true

[[reportable.fields]]
name = "created_at"
kind = "datetime"
filter = true
sort = true
show = true
"#,
    )
    .expect("a manifest")
}

fn catalog() -> Catalog {
    let one = manifest();
    Catalog::read(&[SourceSchema {
        manifest: &one,
        schema: vec![
            r#"
DEFINE TABLE OVERWRITE partner SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON partner TYPE string;
DEFINE FIELD OVERWRITE tax_number ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE city ON partner TYPE string;
DEFINE FIELD OVERWRITE kind ON partner TYPE string DEFAULT 'customer';
DEFINE FIELD OVERWRITE created_at ON partner TYPE datetime DEFAULT time::now();
"#,
        ],
    }])
    .expect("the declarations hold")
}

fn today() -> LocalDay {
    LocalDay {
        date: NaiveDate::from_ymd_opt(2026, 10, 24).expect("a day"),
        timezone: "UTC".into(),
    }
}

fn plan(role: Role, input: Value) -> Result<Plan> {
    catalog().plan(role, &|_| true, &today(), input)
}

#[test]
fn every_operator_a_report_may_use_is_built_from_declared_names() {
    for (op, value) in [
        ("eq", serde_json::json!("Acme")),
        ("ne", serde_json::json!("Acme")),
        ("lt", serde_json::json!("B")),
        ("le", serde_json::json!("B")),
        ("gt", serde_json::json!("A")),
        ("ge", serde_json::json!("A")),
        ("between", serde_json::json!(["A", "B"])),
        ("in", serde_json::json!(["A", "B"])),
        ("contains", serde_json::json!("cm")),
    ] {
        let plan = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "filters": [{ "field": "name", "op": op, "value": value }],
                "columns": ["name"],
            }),
        )
        .unwrap_or_else(|err| panic!("{op}: {err:?}"));
        let query = plan.statement();
        assert!(query.body.contains("FROM partner"), "{op}: {}", query.body);
        assert!(!query.body.contains("Acme"), "{op}: {}", query.body);
    }
    let empty = plan(
        Role::Owner,
        serde_json::json!({
            "source": "partners",
            "filters": [{ "field": "name", "op": "is_empty" }],
            "columns": ["name"],
        }),
    )
    .expect("is_empty");
    assert!(empty.statement().body.contains("name = NONE"));
}

#[test]
fn a_period_becomes_two_bound_days_on_the_declared_field() {
    let plan = plan(
        Role::Owner,
        serde_json::json!({
            "source": "partners",
            "period": "last_month",
            "columns": ["name"],
        }),
    )
    .expect("a period");
    let query = plan.statement();
    assert!(
        query.body.contains("created_at >= <datetime> $period_from"),
        "{}",
        query.body
    );
    assert!(
        query
            .binds
            .iter()
            .any(|(name, value)| name.starts_with("period_from")
                && value == &serde_json::json!("2026-09-01T00:00:00+00:00")),
        "{:?}",
        query.binds
    );
}

#[test]
fn a_grouped_report_can_be_ranked_by_its_measure() {
    let top = plan(
        Role::Owner,
        serde_json::json!({
            "source": "partners",
            "group_by": "kind",
            "measures": [{ "fn": "count" }],
            "limit": 5,
        }),
    )
    .expect("a top-N");
    // No sort named: a grouped measure is highest first.
    assert!(
        top.statement().body.contains("ORDER BY count DESC"),
        "{}",
        top.statement().body
    );

    for (sort, order) in [
        (serde_json::json!("count"), "ORDER BY count ASC"),
        (
            serde_json::json!({ "field": "count", "desc": true }),
            "ORDER BY count DESC",
        ),
    ] {
        let ranked = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "group_by": "kind",
                "measures": [{ "fn": "count" }],
                "sort": sort,
                "limit": 5,
            }),
        )
        .expect("a named measure");
        assert!(
            ranked.statement().body.contains(order),
            "{sort}: {}",
            ranked.statement().body
        );
    }

    let err = plan(
        Role::Owner,
        serde_json::json!({
            "source": "partners",
            "group_by": "kind",
            "measures": [{ "fn": "count" }],
            "sort": "nobody",
        }),
    )
    .expect_err("an unknown sort");
    assert_eq!(err.field.as_deref(), Some("nobody"), "{err:?}");
}

#[test]
fn every_undeclared_source_field_operator_and_function_is_refused_by_name() {
    for (input, field) in [
        (serde_json::json!({ "source": "nobody" }), "source"),
        (
            serde_json::json!({ "source": "partners", "columns": ["colour"] }),
            "colour",
        ),
        (
            serde_json::json!({
                "source": "partners",
                "filters": [{ "field": "name", "op": "like", "value": "A" }],
                "columns": ["name"],
            }),
            "op",
        ),
        (
            serde_json::json!({
                "source": "partners",
                "measures": [{ "fn": "median", "field": "name" }],
            }),
            "measures",
        ),
    ] {
        let err = plan(Role::Owner, input.clone()).expect_err(&input.to_string());
        assert_eq!(err.field.as_deref(), Some(field), "{input}: {err:?}");
    }
}

/// Every refusal names the bad part and the valid choices beside it: an
/// unknown field, that source's fields; an unknown operator, the ops that
/// field allows (spec 148, test 3). Never a value from a record.
#[test]
fn a_refusal_names_the_bad_part_and_the_valid_choices() {
    let err = plan(
        Role::Owner,
        serde_json::json!({ "source": "partners", "columns": ["colour"] }),
    )
    .expect_err("an unknown field");
    let valid = err.params.get("valid").expect("valid choices");
    assert!(valid.contains("name"), "{valid}");
    assert!(valid.contains("created_at"), "{valid}");

    let err = plan(
        Role::Owner,
        serde_json::json!({
            "source": "partners",
            "filters": [{ "field": "name", "op": "like", "value": "A" }],
            "columns": ["name"],
        }),
    )
    .expect_err("an unknown operator");
    let valid = err.params.get("valid").expect("valid choices");
    assert!(valid.contains("eq"), "{valid}");
    assert!(valid.contains("contains"), "{valid}");
    assert!(!valid.contains("like"), "{valid}");

    let err = plan(Role::Owner, serde_json::json!({ "source": "nobody" }))
        .expect_err("an unknown source");
    assert!(err.params["valid"].contains("partners"), "{err:?}");
}

/// The tool's definition is the build's catalog: a source per module the
/// person reaches, each field's type and what it allows, the periods and
/// views — and the schema says the same in its enums.
#[test]
fn the_tool_definition_carries_the_catalog_and_its_enums() {
    let (summary, schema) =
        tool_of(&catalog(), Role::Owner, &|_| true, None).expect("a definition");
    assert!(summary.contains("partners table=partner"), "{summary}");
    assert!(summary.contains("text fgsw:"), "{summary}");
    assert!(summary.contains("name"), "{summary}");
    assert!(summary.contains("Periods: today"), "{summary}");
    assert_eq!(
        schema["properties"]["source"]["enum"],
        serde_json::json!(["partners"])
    );
    assert!(
        schema["properties"]["filters"]["items"]["properties"]["op"]["enum"]
            .as_array()
            .is_some_and(|ops| ops.iter().any(|op| op == "contains"))
    );
    assert!(
        schema["properties"]["view"]["enum"]
            .as_array()
            .is_some_and(|views| views.iter().any(|view| view == "table"))
    );
}

/// Sources follow the modules loaded this turn (spec 193). None loaded
/// names no source. Loading `partners` names that source and no other.
#[test]
fn sources_follow_the_modules_loaded_this_turn() {
    let empty = BTreeSet::new();
    let (summary, schema) =
        tool_of(&catalog(), Role::Owner, &|_| true, Some(&empty)).expect("a definition");
    assert!(!summary.contains("partners table=partner"), "{summary}");
    assert!(summary.contains("none yet"), "{summary}");
    assert!(schema["properties"]["source"].get("enum").is_none());

    let mut partners = BTreeSet::new();
    partners.insert("partners".to_string());
    let (summary, schema) =
        tool_of(&catalog(), Role::Owner, &|_| true, Some(&partners)).expect("a definition");
    assert!(summary.contains("partners table=partner"), "{summary}");
    assert_eq!(
        schema["properties"]["source"]["enum"],
        serde_json::json!(["partners"])
    );
}

#[test]
fn a_personal_field_a_person_may_not_read_is_refused_and_a_sum_of_words_too() {
    let err = plan(
        Role::Staff,
        serde_json::json!({ "source": "partners", "columns": ["taxNumber"] }),
    )
    .expect_err("staff may not read a tax number here");
    assert_eq!(err.code, "report.personal_not_readable");

    let err = plan(
        Role::Owner,
        serde_json::json!({
            "source": "partners",
            "measures": [{ "fn": "sum", "field": "name" }],
        }),
    )
    .expect_err("a sum of words");
    assert_eq!(err.code, "report.measure_needs_number");
}

#[test]
fn the_limit_is_one_to_two_hundred() {
    for limit in [0, 201] {
        let err = plan(
            Role::Owner,
            serde_json::json!({ "source": "partners", "limit": limit }),
        )
        .expect_err("out of range");
        assert_eq!(err.code, "report.bad_limit");
    }
    let plan = plan(
        Role::Owner,
        serde_json::json!({ "source": "partners", "limit": "200" }),
    )
    .expect("the top of the range");
    assert_eq!(plan.limit, 200);
}

#[test]
fn a_person_who_does_not_reach_the_module_gets_no_rows() {
    let plan = catalog()
        .plan(
            Role::Staff,
            &|_| false,
            &today(),
            serde_json::json!({ "source": "partners", "columns": ["name"] }),
        )
        .expect("still a report");
    assert!(!plan.visible);
    assert!(
        plan.statement().body.contains("false"),
        "{}",
        plan.statement().body
    );
}
