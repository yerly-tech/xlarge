//! The AIAG MSA manual's example, through the door (spec 109, decisions 1 and 2).
//!
//! Three appraisers, ten parts, three trials. The printed %GRR is 27.9 and
//! the printed ndc is 4. The sums of squares are Table A 4, four decimals.

use serde_json::{Value, json};
use xlarge_module_stats::actions;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    owner: Ctx,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_stats::migrate(&handle).await?;
    xlarge_module_stats::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok(World { handle, owner })
}

async fn ask(ctx: &Ctx, name: &str, input: Value) -> Result<Value> {
    let action = actions::definitions()
        .into_iter()
        .find(|action| action.name == name)
        .expect(name);
    (action.handler)(ctx.clone(), input).await
}

fn aiag_readings() -> Vec<Value> {
    let mut out = Vec::new();
    for line in include_str!("aiag.txt").lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut bits = line.split(',');
        let operator = bits.next().expect("operator");
        let trial: i64 = bits.next().expect("trial").parse().expect("trial");
        for (index, value) in bits.enumerate() {
            out.push(json!({
                "operator": operator,
                "part": (index + 1).to_string(),
                "trial": trial,
                "value": value,
            }));
        }
    }
    out
}

fn line<'a>(anova: &'a [Value], source: &str) -> &'a Value {
    anova
        .iter()
        .find(|line| line["source"] == source)
        .unwrap_or_else(|| panic!("{source}"))
}

#[tokio::test]
async fn the_aiag_example_prints_27_9_percent_and_ndc_4() -> Result<()> {
    let world = ready().await?;
    let opened = ask(
        &world.owner,
        "stats.open",
        json!({
            "name": "Caliper",
            "characteristic": "Length",
            "readings": aiag_readings(),
        }),
    )
    .await?;
    assert_eq!(opened["code"], "MSA-0001");
    assert_eq!(opened["name"], "Caliper");
    assert_eq!(opened["readings"].as_array().expect("readings").len(), 90);
    assert_eq!(opened["next"]["screen"], "screen:stats.msa");
    let gauge = &opened["gauge"];
    assert_eq!(gauge["pooled"], true);
    assert_eq!(gauge["percentGrr"], "27.9");
    assert_eq!(gauge["ndc"], 4);
    assert_eq!(gauge["band"], "conditional");
    let anova = gauge["anova"].as_array().expect("anova");
    assert_eq!(line(anova, "appraiser")["df"], 2);
    assert_eq!(line(anova, "appraiser")["ss"], "3.1673");
    assert_eq!(line(anova, "part")["df"], 9);
    assert_eq!(line(anova, "part")["ss"], "88.3619");
    assert_eq!(line(anova, "interaction")["ss"], "0.3590");
    assert_eq!(line(anova, "equipment")["ss"], "2.7589");
    assert_eq!(line(anova, "total")["df"], 89);
    assert_eq!(line(anova, "total")["ss"], "94.6471");
    let mut stored = world
        .handle
        .conn()
        .query("SELECT * FROM msa_study; SELECT * FROM msa_reading ORDER BY id LIMIT 1;")
        .await
        .map_err(AppError::from)?;
    let studies: Vec<Value> = stored.take(0).map_err(AppError::from)?;
    let readings: Vec<Value> = stored.take(1).map_err(AppError::from)?;
    let kept = |row: &Value| {
        row.get("percentGrr").is_some()
            || row.get("percent_grr").is_some()
            || row.get("ndc").is_some()
            || row.get("repeatability").is_some()
    };
    assert!(!studies.is_empty());
    assert!(studies.iter().chain(readings.iter()).all(|row| !kept(row)));

    let id = opened["id"].as_str().expect("id");
    let again = ask(&world.owner, "stats.study", json!({ "id": id })).await?;
    assert_eq!(again["gauge"]["percentGrr"], "27.9");
    assert_eq!(again["gauge"]["ndc"], 4);

    let listed = ask(&world.owner, "stats.studies", json!({})).await?;
    assert_eq!(listed["rows"][0]["code"], "MSA-0001");
    assert!(listed["rows"][0].get("percentGrr").is_none());
    Ok(())
}

#[tokio::test]
async fn a_missing_cell_is_refused_and_takes_no_number() -> Result<()> {
    let world = ready().await?;
    let mut readings = aiag_readings();
    readings.pop();
    let refused = ask(
        &world.owner,
        "stats.open",
        json!({
            "name": "Caliper",
            "characteristic": "Length",
            "readings": readings,
        }),
    )
    .await
    .expect_err("unbalanced");
    assert_eq!(refused.code, "stats.unbalanced");
    let mut count = world
        .handle
        .conn()
        .query("SELECT count() FROM msa_study GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = count.take(0).map_err(AppError::from)?;
    assert!(rows.is_empty() || rows[0]["count"] == 0);

    let mut series = world
        .handle
        .conn()
        .query("SELECT next FROM number_series WHERE key = 'stats.msa'")
        .await
        .map_err(AppError::from)?;
    let series: Vec<serde_json::Value> = series.take(0).map_err(AppError::from)?;
    assert_eq!(series[0]["next"], 0);
    Ok(())
}

/// NIST/SEMATECH handbook 6.1.6, through the door: mean 16, s = 2, Cpk 0.6667.
/// The index is not a column.
#[tokio::test]
async fn the_nist_capability_example_prints_cpk_0_6667() -> Result<()> {
    let world = ready().await?;
    let readings: Vec<Value> = [14, 14, 16, 18, 18]
        .into_iter()
        .map(|value| json!({ "value": value.to_string() }))
        .collect();
    let opened = ask(
        &world.owner,
        "stats.open_capability",
        json!({
            "name": "Shaft",
            "characteristic": "Diameter",
            "lsl": "8",
            "usl": "20",
            "readings": readings,
        }),
    )
    .await?;
    assert_eq!(opened["code"], "CAP-0001");
    assert_eq!(opened["cp"], "1.0000");
    assert_eq!(opened["cpk"], "0.6667");
    assert_eq!(opened["pp"], "1.0000");
    assert_eq!(opened["ppk"], "0.6667");
    let histogram = opened["histogram"].as_array().expect("histogram");
    let counted: i64 = histogram
        .iter()
        .map(|bar| bar["count"].as_i64().expect("count"))
        .sum();
    assert_eq!(counted, 5);
    assert_eq!(opened["next"]["screen"], "screen:stats.capability");

    let mut stored = world
        .handle
        .conn()
        .query("SELECT * FROM capability_study")
        .await
        .map_err(AppError::from)?;
    let studies: Vec<Value> = stored.take(0).map_err(AppError::from)?;
    assert!(studies[0].get("cpk").is_none());
    assert!(studies[0].get("cp").is_none());
    assert_eq!(studies[0]["lsl"], "8");
    Ok(())
}

fn effect<'a>(effects: &'a [Value], name: &str) -> &'a Value {
    effects
        .iter()
        .find(|effect| effect["name"] == name)
        .unwrap_or_else(|| panic!("{name}"))
}

/// DTU course 02411, sections 7.12 and 7.13, through the door. The slide
/// prints 1.00, 3.00, 2.25, 0.75, 1.75, 0.25, 0.50 and 0.50. The effects
/// are not columns. The run order is a permutation, kept on the row.
#[tokio::test]
async fn the_textbook_2_3_prints_the_effects() -> Result<()> {
    let world = ready().await?;
    let cells: [([i64; 3], [&str; 2]); 8] = [
        ([-1, -1, -1], ["-3", "-1"]),
        ([1, -1, -1], ["0", "1"]),
        ([-1, 1, -1], ["-1", "0"]),
        ([1, 1, -1], ["2", "3"]),
        ([-1, -1, 1], ["-1", "0"]),
        ([1, -1, 1], ["2", "1"]),
        ([-1, 1, 1], ["1", "1"]),
        ([1, 1, 1], ["6", "5"]),
    ];
    let mut runs = Vec::new();
    for (levels, responses) in cells {
        for response in responses {
            runs.push(json!({ "response": response, "levels": levels }));
        }
    }
    let opened = ask(
        &world.owner,
        "stats.open_experiment",
        json!({
            "name": "Coded",
            "factors": ["A", "B", "C"],
            "runs": runs,
        }),
    )
    .await?;
    assert_eq!(opened["code"], "EXP-0001");
    assert_eq!(opened["mean"], "1.0000");
    let effects = opened["effects"].as_array().expect("effects");
    assert_eq!(effect(effects, "A")["estimate"], "3.0000");
    assert_eq!(effect(effects, "B")["estimate"], "2.2500");
    assert_eq!(effect(effects, "AB")["estimate"], "0.7500");
    assert_eq!(effect(effects, "C")["estimate"], "1.7500");
    assert_eq!(effect(effects, "AC")["estimate"], "0.2500");
    assert_eq!(effect(effects, "BC")["estimate"], "0.5000");
    assert_eq!(effect(effects, "ABC")["estimate"], "0.5000");
    assert_eq!(opened["next"]["screen"], "screen:stats.experiment");
    let listed_runs = opened["runs"].as_array().expect("runs");
    assert_eq!(listed_runs.len(), 16);
    let mut orders: Vec<i64> = listed_runs
        .iter()
        .map(|run| run["order"].as_i64().expect("order"))
        .collect();
    orders.sort();
    assert_eq!(orders, (1..=16).collect::<Vec<_>>());

    let mut stored = world
        .handle
        .conn()
        .query("SELECT * FROM experiment")
        .await
        .map_err(AppError::from)?;
    let experiments: Vec<Value> = stored.take(0).map_err(AppError::from)?;
    assert!(experiments[0].get("mean").is_none());
    assert!(experiments[0].get("effects").is_none());
    assert!(experiments[0].get("effect").is_none());

    let id = opened["id"].as_str().expect("id");
    let again = ask(&world.owner, "stats.experiment", json!({ "id": id })).await?;
    assert_eq!(again["effects"], opened["effects"]);
    assert_eq!(again["runs"], opened["runs"]);

    let listed = ask(&world.owner, "stats.experiments", json!({})).await?;
    assert_eq!(listed["rows"][0]["code"], "EXP-0001");
    assert!(listed["rows"][0].get("mean").is_none());
    assert!(listed["rows"][0].get("effects").is_none());
    Ok(())
}

#[tokio::test]
async fn a_missing_combination_is_refused_and_takes_no_number() -> Result<()> {
    let world = ready().await?;
    let refused = ask(
        &world.owner,
        "stats.open_experiment",
        json!({
            "name": "Coded",
            "factors": ["A", "B"],
            "runs": [
                { "response": "1", "levels": [-1, -1] },
                { "response": "1", "levels": [1, -1] },
                { "response": "1", "levels": [-1, 1] },
            ],
        }),
    )
    .await
    .expect_err("unbalanced");
    assert_eq!(refused.code, "stats.experiment_unbalanced");
    let mut count = world
        .handle
        .conn()
        .query("SELECT count() FROM experiment GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = count.take(0).map_err(AppError::from)?;
    assert!(rows.is_empty() || rows[0]["count"] == 0);
    let mut series = world
        .handle
        .conn()
        .query("SELECT next FROM number_series WHERE key = 'stats.experiment'")
        .await
        .map_err(AppError::from)?;
    let series: Vec<serde_json::Value> = series.take(0).map_err(AppError::from)?;
    assert_eq!(series[0]["next"], 0);
    Ok(())
}
