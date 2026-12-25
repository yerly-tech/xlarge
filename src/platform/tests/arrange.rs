//! Grouping a list the person may already read (spec 178).

use serde_json::{Value, json};
use xlarge_platform::arrange;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};

fn rows(_ctx: Ctx, _input: Value) -> ActionResult {
    Box::pin(async move {
        Ok(json!({
            "rows": [
                {"stageName": "new", "amount": "10.10"},
                {"stageName": "new", "amount": "0.20"},
                {"stageName": "won", "amount": "0.1"},
                {"stageName": "won", "amount": "0.2"},
                {"amount": "1.00"},
            ]
        }))
    })
}

fn paged(_ctx: Ctx, input: Value) -> ActionResult {
    Box::pin(async move {
        let n = input.get("cursor").and_then(Value::as_str).unwrap_or("0");
        let next = n.parse::<u64>().unwrap_or(0) + 1;
        Ok(json!({
            "rows": [{"bucket": "a", "amount": "1.00"}],
            "nextCursor": next.to_string(),
        }))
    })
}

fn scratch(_ctx: Ctx, _input: Value) -> ActionResult {
    Box::pin(async { Ok(json!({ "ok": true })) })
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry.add(arrange::definitions()).expect("views.group");
    registry
        .add([
            ActionDef {
                name: "activities.rows",
                permission: "activities.read",
                kind: ActionKind::Read,
                confirm: false,
                script_safe: false,
                summary: "Rows for a grouping test",
                personal: &[],
                handler: rows,
            },
            ActionDef {
                name: "activities.paged",
                permission: "activities.read",
                kind: ActionKind::Read,
                confirm: false,
                script_safe: false,
                summary: "A list that does not end",
                personal: &[],
                handler: paged,
            },
            ActionDef {
                name: "activities.scratch",
                permission: "activities.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "A write, which is not a list",
                personal: &[],
                handler: scratch,
            },
        ])
        .expect("no collision");
    registry
}

async fn ctx() -> Result<Ctx> {
    let db = Db::in_memory().await?;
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
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    Ctx::system(&db, &Store::in_memory(), "acme").await
}

#[test]
fn sums_are_whole_kurus_and_a_float_is_refused() {
    let rows = vec![
        json!({"stageName": "new", "amount": "10.10"}),
        json!({"stageName": "new", "amount": "0.20"}),
    ];
    let groups = arrange::fold(&rows, &["stageName".into()], &["amount".into()], 2).expect("fold");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["count"], 2);
    assert_eq!(groups[0]["sums"]["amount"], "1030");

    let halves = vec![
        json!({"k": "a", "amount": "0.1"}),
        json!({"k": "a", "amount": "0.2"}),
    ];
    let groups = arrange::fold(&halves, &["k".into()], &["amount".into()], 2).expect("halves");
    assert_eq!(groups[0]["sums"]["amount"], "30");

    let two = vec![
        json!({"a": "x", "b": "1"}),
        json!({"a": "x", "b": "2"}),
        json!({"a": "x", "b": "1"}),
    ];
    let groups = arrange::fold(&two, &["a".into(), "b".into()], &[], 2).expect("two");
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["values"], json!(["x", "1"]));
    assert_eq!(groups[0]["count"], 2);
    assert_eq!(groups[1]["count"], 1);
    assert!(groups[0]["sums"].as_object().expect("sums").is_empty());

    let blank = vec![json!({"stageName": null}), json!({})];
    let groups = arrange::fold(&blank, &["stageName".into()], &[], 2).expect("blank");
    assert_eq!(groups[0]["values"], json!([""]));
    assert_eq!(groups[0]["count"], 2);

    let floated = vec![json!({"stage": "a", "amount": 1.5})];
    let err = arrange::fold(&floated, &["stage".into()], &["amount".into()], 2).expect_err("float");
    assert_eq!(err.code, "views.bad_amount");

    let err = arrange::fields_ok(&["a".into(), "b".into(), "c".into()], 1, 2).expect_err("many");
    assert_eq!(err.code, "views.too_many");
    let err = arrange::fields_ok(&["a-b".into()], 1, 2).expect_err("name");
    assert_eq!(err.code, "views.bad_field");
}

#[tokio::test]
async fn a_group_reads_the_list_the_person_may_read() -> Result<()> {
    let ctx = ctx().await?;
    let registry = registry();
    let grouped = registry
        .call(
            &ctx,
            "views.group",
            json!({
                "action": "activities.rows",
                "by": ["stageName"],
                "money": ["amount"],
            }),
        )
        .await?;
    assert_eq!(grouped["partial"], false);
    let groups = grouped["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 3);
    let new = groups
        .iter()
        .find(|group| group["values"][0] == "new")
        .expect("new");
    assert_eq!(new["count"], 2);
    assert_eq!(new["sums"]["amount"], "1030");
    let won = groups
        .iter()
        .find(|group| group["values"][0] == "won")
        .expect("won");
    assert_eq!(won["sums"]["amount"], "30");
    let none = groups
        .iter()
        .find(|group| group["values"][0] == "")
        .expect("blank");
    assert_eq!(none["sums"]["amount"], "100");

    let part = registry
        .call(
            &ctx,
            "views.group",
            json!({
                "action": "activities.paged",
                "by": ["bucket"],
                "money": ["amount"],
            }),
        )
        .await?;
    assert_eq!(part["partial"], true);
    assert_eq!(part["groups"][0]["count"], 10);
    assert_eq!(part["groups"][0]["sums"]["amount"], "1000");

    let refused = registry
        .call(
            &ctx,
            "views.group",
            json!({ "action": "activities.scratch", "by": ["bucket"] }),
        )
        .await
        .expect_err("a write is not a list");
    assert_eq!(refused.code, "views.not_a_list");

    let refused = registry
        .call(
            &ctx,
            "views.group",
            json!({ "action": "views.group", "by": ["bucket"] }),
        )
        .await
        .expect_err("a group does not group itself");
    assert_eq!(refused.code, "views.not_a_list");

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let web = root.join("../apps/web/src");
    let mut client = std::fs::read_to_string(web.join("renderer.tsx")).expect("client");
    // The components split out of it (spec 213, 1D) are the same drawing layer.
    for part in std::fs::read_dir(web.join("components")).expect("components") {
        client += &std::fs::read_to_string(part.expect("component").path()).expect("component");
    }
    assert!(client.contains("ctx.ask(\"views.group\""));
    assert!(client.contains("ctx.ask(\"views.pivot\""));
    assert!(client.contains("ctx.ask(\"filters.save\""));
    assert!(client.contains("ctx.ask(\"filters.publish\""));
    let door = std::fs::read_to_string(root.join("../door/src/http/drawn.rs")).expect("door");
    assert!(door.contains("\"list_action\""));
    Ok(())
}

/// Yen, lira and dinars: a sum keeps every place its currency has.
#[test]
fn a_sum_is_counted_at_the_places_it_is_given() {
    let rows = vec![
        json!({"k": "a", "c": "x", "amount": "1.234"}),
        json!({"k": "a", "c": "x", "amount": "1.234"}),
    ];
    for (places, sum) in [(0, "2"), (2, "246"), (3, "2468")] {
        let groups = arrange::fold(&rows, &["k".into()], &["amount".into()], places).expect("fold");
        assert_eq!(groups[0]["sums"]["amount"], sum, "{places}");
        let pivot = arrange::pivot_of(&rows, "k", "c", "sum:amount", places).expect("pivot");
        assert_eq!(pivot["cells"][0][0], sum, "{places}");
    }
}

#[test]
fn a_pivot_is_rows_by_columns_and_one_measure_in_kurus() {
    let rows = vec![
        json!({"stageName": "new", "owner": "ada", "amount": "10.10"}),
        json!({"stageName": "new", "owner": "ada", "amount": "0.20"}),
        json!({"stageName": "won", "owner": "lee", "amount": "0.1"}),
        json!({"stageName": "won", "owner": "lee", "amount": "0.2"}),
        json!({"owner": "ada", "amount": "1.00"}),
    ];
    let counted = arrange::pivot_of(&rows, "stageName", "owner", "count", 2).expect("count");
    assert_eq!(counted["rows"], json!(["", "new", "won"]));
    assert_eq!(counted["columns"], json!(["ada", "lee"]));
    assert_eq!(
        counted["cells"],
        json!([["1", "0"], ["2", "0"], ["0", "2"]])
    );
    let csv = counted["csv"].as_str().expect("csv");
    assert!(csv.contains("ada"));
    assert!(csv.contains("new"));
    assert!(
        csv.lines()
            .any(|line| line.starts_with("new,") && line.contains('2'))
    );

    let summed = arrange::pivot_of(&rows, "stageName", "owner", "sum:amount", 2).expect("sum");
    assert_eq!(summed["cells"][1][0], "1030");
    assert_eq!(summed["cells"][2][1], "30");
    assert_eq!(summed["cells"][0][0], "100");
    assert!(summed["csv"].as_str().expect("csv").contains("1030"));

    let floated = vec![json!({"stage": "a", "owner": "ada", "amount": 1.5})];
    let err = arrange::pivot_of(&floated, "stage", "owner", "sum:amount", 2).expect_err("float");
    assert_eq!(err.code, "views.bad_amount");
    let err = arrange::pivot_of(&rows, "stageName", "owner", "average", 2).expect_err("measure");
    assert_eq!(err.code, "views.bad_field");
}

#[tokio::test]
async fn a_pivot_reads_the_same_list_and_refuses_what_is_not_one() -> Result<()> {
    let ctx = ctx().await?;
    let registry = registry();
    let table = registry
        .call(
            &ctx,
            "views.pivot",
            json!({
                "action": "activities.rows",
                "row": "stageName",
                "column": "owner",
                "measure": "sum:amount",
            }),
        )
        .await?;
    assert_eq!(table["partial"], false);
    assert_eq!(table["measure"], "sum:amount");
    assert!(table["csv"].as_str().expect("csv").contains("1030"));

    let refused = registry
        .call(
            &ctx,
            "views.pivot",
            json!({
                "action": "activities.scratch",
                "row": "stageName",
                "column": "owner",
                "measure": "count",
            }),
        )
        .await
        .expect_err("a write is not a list");
    assert_eq!(refused.code, "views.not_a_list");

    let refused = registry
        .call(
            &ctx,
            "views.pivot",
            json!({
                "action": "views.pivot",
                "row": "stageName",
                "column": "owner",
                "measure": "count",
            }),
        )
        .await
        .expect_err("a pivot does not pivot itself");
    assert_eq!(refused.code, "views.not_a_list");
    Ok(())
}

#[test]
fn a_pivot_csv_defuses_a_key_a_spreadsheet_would_run() {
    let rows = vec![json!({ "stageName": "=1+1", "owner": "@cmd", "amount": "1.00" })];
    let pivot = arrange::pivot_of(&rows, "stageName", "owner", "sum:amount", 2).expect("a pivot");
    let csv = pivot["csv"].as_str().expect("csv");
    assert!(csv.lines().any(|line| line.starts_with("'=1+1,")), "{csv}");
    assert!(csv.contains("'@cmd"), "{csv}");
}
