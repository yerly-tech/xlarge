//! One table over everything that writes the counter sale's row, while this
//! server holds the counter sale back and on the day it is offered again.

use super::*;

/// What the till's row can be when the server starts to hold the till back.
const ROWS: [&str; 5] = ["none", "revoked", "ended", "limited", "read-only"];

/// The day the walks here start on.
const DAY: &str = "2026-12-01T09:00:00Z";

/// Somebody does something in the workspace: one of the product's actions, or
/// one of the things a server does by itself, which have no action.
async fn does(db: &Db, who: &str, what: &str, input: serde_json::Value) -> Result<()> {
    let store = xlarge_platform::files::Store::in_memory();
    let id = xlarge_platform::db::TenantId::parse("acme")?;
    let handle = db.tenant_as_server(&id).await?;
    let ctx = Ctx::system(db, &store, "acme").await?;
    match what {
        "a start" => drop(arrivals(db, &handle, "acme").await?),
        "a day passes" => crate::trial::pass(db, &store).await?,
        "a sign-up" => {
            let app = input["app"].as_str().expect("an app").to_string();
            begin_on_trial(db, &handle, "acme", None, &[app], "en").await?;
        }
        "a demo" => add_to_demo(&ctx, &owner_modules(db, &["loyalty".into()]).await?).await?,
        "an operator gives" => {
            entitlement::grant(db, "acme", "pos", None, None).await?;
        }
        "an operator takes" => entitlement::revoke(db, "acme", "pos").await?,
        action => {
            let ctx = match who {
                "console" => ctx.acting_for("console", "7")?,
                _ => ctx,
            };
            modules::registry()?.call(&ctx, action, input).await?;
        }
    }
    Ok(())
}

/// Take every module but the till away, and any plan and billing.
async fn emptied(db: &Db) -> Result<()> {
    db.platform()
        .await?
        .conn()
        .query(
            "DELETE entitlement WHERE tenant = 'acme' AND module != 'pos';
             DELETE workspace_plan:acme; DELETE workspace_billing:acme;",
        )
        .await?
        .check()?;
    Ok(())
}

async fn without_a_till(db: &Db) -> Result<()> {
    db.platform()
        .await?
        .conn()
        .query("DELETE entitlement WHERE tenant = 'acme' AND module = 'pos'")
        .await?
        .check()?;
    Ok(())
}

/// Whatever merely covers the till goes on without it: the row stays as it
/// is, and stock comes only where it is asked for itself.
#[tokio::test]
async fn nothing_that_covers_a_till_held_back_writes_its_row() -> Result<()> {
    if !holding_the_till("held::nothing_that_covers_a_till_held_back_writes_its_row") {
        return Ok(());
    }
    let id = |id: &str| serde_json::json!({ "id": id });
    let billed = |app: &str| serde_json::json!({ "apps": [app], "role": "owner" });
    let free = |app: &str| serde_json::json!({ "plan": "ucretsiz", "keptApp": app });
    let nothing = serde_json::json!({});
    // Who, what, and with what; what it brings, and whether it wants stock.
    let steps = [
        (
            "owner",
            "workspace.switch_on",
            id("loyalty"),
            "loyalty",
            false,
        ),
        ("owner", "a demo", nothing.clone(), "loyalty", false),
        (
            "owner",
            "workspace.apply",
            id("kind.cafe"),
            "purchase",
            true,
        ),
        ("server", "a start", nothing.clone(), "purchase", true),
        (
            "owner",
            "workspace.apply",
            id("bundle.erp"),
            "invoice",
            true,
        ),
        (
            "owner",
            "workspace.everything_on",
            nothing.clone(),
            "repair",
            true,
        ),
        ("console", "workspace.give", id("loyalty"), "loyalty", false),
        (
            "server",
            "a sign-up",
            serde_json::json!({ "app": "pos" }),
            "loyalty",
            false,
        ),
        ("owner", "workspace.switch_app", id("pos"), "loyalty", false),
        ("server", "a day passes", nothing.clone(), "", false),
        ("owner", "workspace.keep_app", id("pos"), "loyalty", false),
        ("owner", "workspace.keep_app", id("sales"), "sales", false),
        ("server", "a day passes", nothing.clone(), "", false),
        (
            "console",
            "workspace.set_plan",
            free("pos"),
            "loyalty",
            false,
        ),
        (
            "console",
            "workspace.set_plan",
            free("sales"),
            "sales",
            false,
        ),
        (
            "console",
            "workspace.set_plan",
            serde_json::json!({ "plan": "standart" }),
            "repair",
            true,
        ),
        (
            "console",
            "workspace.set_billing",
            billed("pos"),
            "loyalty",
            false,
        ),
        (
            "console",
            "workspace.set_billing",
            billed("sales"),
            "sales",
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for row in ROWS {
        let db = an_empty_workspace().await?;
        db.set_clock(xlarge_platform::clock::Clock::fixed(DAY).expect("a day"));
        with_a_till(&db, row).await?;
        let before = the_till(&db, "acme").await?;
        for (who, what, input, brings, stock) in &steps {
            let step = format!("{row}: {what} {input}");
            // A day, and an app switched in a trial or kept after it, follow on
            // from the step before.
            match *what {
                "workspace.switch_app" | "workspace.keep_app" => (),
                "a day passes" => db.advance_days(91),
                _ => emptied(&db).await?,
            }
            let list = all_but(&["loyalty", "pos"])?;
            let hosted = (*what == "workspace.give").then_some(&list[..]);
            entitlement::keep_free(&db, hosted).await?;
            if let Err(err) = does(&db, who, what, input.clone()).await {
                wrong.push(format!("{step}: {err}"));
                continue;
            }
            let live = entitlement::live(&db, "acme").await?;
            if !brings.is_empty() && !live.contains(*brings) {
                wrong.push(format!("{step}: brought no {brings}"));
            }
            if live.contains("stock") != *stock {
                wrong.push(format!("{step}: stock is {}", live.contains("stock")));
            }
            let after = the_till(&db, "acme").await?;
            if after != before {
                wrong.push(format!("{step}: {after:?} was {before:?}"));
                without_a_till(&db).await?;
                with_a_till(&db, row).await?;
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// Somebody who names the till reads that this server does not offer it, and
/// nothing in the workspace changes.
#[tokio::test]
async fn whoever_names_a_till_held_back_reads_that_it_is_not_offered() -> Result<()> {
    if !holding_the_till("held::whoever_names_a_till_held_back_reads_that_it_is_not_offered") {
        return Ok(());
    }
    let till = serde_json::json!({ "id": "pos" });
    let beside = serde_json::json!({ "id": "loyalty", "also": ["pos"] });
    let mut wrong = Vec::new();
    for row in ROWS {
        let db = an_empty_workspace().await?;
        with_a_till(&db, row).await?;
        for hosted in ["", "free list", "plan"] {
            let list = all_but(&["loyalty", "pos"])?;
            entitlement::keep_free(&db, (hosted == "free list").then_some(&list[..])).await?;
            if hosted == "plan" {
                xlarge_platform::plan::grandfather_if_unset(&db, "acme").await?;
            }
            let before = terms(&db, "acme").await?;
            for (who, what, input) in [
                ("owner", "workspace.switch_on", till.clone()),
                ("owner", "workspace.switch_off", till.clone()),
                ("owner", "workspace.ask_for", till.clone()),
                (
                    "owner",
                    "install.ask",
                    serde_json::json!({ "module": "pos" }),
                ),
                ("console", "workspace.give", till.clone()),
                ("console", "workspace.give", beside.clone()),
                ("console", "workspace.take_back", till.clone()),
                ("operator", "an operator gives", till.clone()),
                ("operator", "an operator takes", till.clone()),
            ] {
                let step = format!("{row} {hosted}: {what} {input}");
                match does(&db, who, what, input).await {
                    Err(err) if err.code == NOT_OFFERED => (),
                    other => wrong.push(format!("{step}: {other:?}")),
                }
                if terms(&db, "acme").await? != before {
                    wrong.push(format!("{step}: changed the workspace"));
                    without_a_till(&db).await?;
                    with_a_till(&db, row).await?;
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// On the day the till is offered the plan that stands is settled for it, at
/// that start and at no other: what covers it brings it with what it needs, a
/// row that waited stands as it was, and a plan that covers it no longer does
/// with it what it does with every module it does not cover.
#[tokio::test]
async fn a_plan_is_settled_for_the_till_on_the_day_it_is_offered() -> Result<()> {
    if !holding_the_till("held::a_plan_is_settled_for_the_till_on_the_day_it_is_offered") {
        return Ok(());
    }
    let id = |id: &str| serde_json::json!({ "id": id });
    let app = |app: &str| serde_json::json!({ "app": app });
    let billed = |app: &str| serde_json::json!({ "apps": [app], "role": "owner" });
    let free = |app: &str| serde_json::json!({ "plan": "ucretsiz", "keptApp": app });
    let standard = serde_json::json!({ "plan": "standart" });
    let (bill, plan) = ("workspace.set_billing", "workspace.set_plan");
    // What was decided last while the till was held back, and what that means
    // for it: covered, not covered, or readable until the ninety days end.
    let stories = [
        (
            "pays for it",
            vec![(bill, billed("sales")), (bill, billed("pos"))],
            "covered",
        ),
        (
            "pays for another",
            vec![(bill, billed("pos")), (bill, billed("sales"))],
            "not",
        ),
        (
            "everything",
            vec![(bill, billed("sales")), (plan, standard)],
            "covered",
        ),
        (
            "keeps it free",
            vec![(plan, free("sales")), (plan, free("pos"))],
            "covered",
        ),
        (
            "keeps another",
            vec![(bill, billed("pos")), (plan, free("sales"))],
            "not",
        ),
        ("tries it", vec![("a sign-up", app("pos"))], "covered"),
        (
            "tries it later",
            vec![
                ("a sign-up", app("sales")),
                ("workspace.switch_app", id("pos")),
            ],
            "covered",
        ),
        ("tries another", vec![("a sign-up", app("sales"))], "not"),
        (
            "keeps another after the trial",
            vec![
                ("a sign-up", app("pos")),
                ("a day passes", id("")),
                ("workspace.keep_app", id("sales")),
            ],
            "readable",
        ),
        (
            "keeps it after the trial",
            vec![
                ("a sign-up", app("sales")),
                ("a day passes", id("")),
                ("workspace.keep_app", id("pos")),
            ],
            "covered",
        ),
        (
            "had it before plans",
            vec![("workspace.apply", id("kind.cafe")), ("plans", id(""))],
            "kept",
        ),
    ];
    let db = an_empty_workspace().await?;
    let start = || does(&db, "server", "a start", serde_json::json!({}));
    let mut wrong = Vec::new();
    for (story, steps, meaning) in &stories {
        // Decided under the hold, or before the first start that held it back.
        for before_the_hold in [false, true] {
            for row in ROWS {
                let told = format!("{story}, {row}, before the hold {before_the_hold}");
                db.set_clock(xlarge_platform::clock::Clock::fixed(DAY).expect("a day"));
                emptied(&db).await?;
                without_a_till(&db).await?;
                entitlement::hold_back("pos", !before_the_hold);
                if !before_the_hold {
                    with_a_till(&db, row).await?;
                }
                // A hosted workspace always has a plan; one it had nothing
                // before is the free one.
                if *meaning != "kept" {
                    let none = xlarge_platform::plan::Draft::of("ucretsiz", None, None, false);
                    xlarge_platform::plan::keep(&db, "acme", none).await?;
                }
                for (what, input) in steps {
                    match *what {
                        "plans" => {
                            // A boot marks the workspaces, and then starts them.
                            xlarge_platform::plan::grandfather_if_unset(&db, "acme").await?;
                            start().await?;
                        }
                        "a day passes" => {
                            db.advance_days(40);
                            does(&db, "server", what, input.clone()).await?;
                        }
                        _ => {
                            does(
                                &db,
                                if what.starts_with("workspace.set") {
                                    "console"
                                } else {
                                    "owner"
                                },
                                what,
                                input.clone(),
                            )
                            .await?
                        }
                    }
                }
                if before_the_hold {
                    without_a_till(&db).await?;
                    with_a_till(&db, row).await?;
                    entitlement::hold_back("pos", true);
                    start().await?;
                }
                let waited = the_till(&db, "acme").await?;
                entitlement::hold_back("pos", false);
                start().await?;
                let after = the_till(&db, "acme").await?;
                let read = |text: &Option<String>| -> serde_json::Value {
                    text.as_deref().map_or(serde_json::Value::Null, |text| {
                        serde_json::from_str(text).expect("a row")
                    })
                };
                let mut expected = read(&waited);
                let alive = ["limited", "read-only"].contains(&row);
                match *meaning {
                    "not" if alive => expected["enabled"] = false.into(),
                    "readable" if alive => expected["readOnly"] = true.into(),
                    _ => (),
                }
                let now = read(&after);
                if row == "none" && ["covered", "kept"].contains(meaning) {
                    if now["enabled"] != true || now["readOnly"] != false || !now["until"].is_null()
                    {
                        wrong.push(format!("{told}: was not brought: {now}"));
                    }
                } else if now != expected {
                    wrong.push(format!("{told}: {now} is not {expected}"));
                }
                let live = entitlement::live(&db, "acme").await?;
                if live.contains("pos") && *meaning != "readable" && !live.contains("stock") {
                    wrong.push(format!("{told}: a till without stock"));
                }
                // Later starts settle nothing again.
                without_a_till(&db).await?;
                let settled = terms(&db, "acme").await?;
                start().await?;
                if terms(&db, "acme").await? != settled {
                    wrong.push(format!("{told}: settled twice"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A restore writes the till's own row and nothing for it: stock, which only
/// the till needs, is neither granted nor reported as needed.
#[tokio::test]
async fn a_restore_writes_the_till_s_row_and_grants_nothing_for_it() -> Result<()> {
    if !holding_the_till("held::a_restore_writes_the_till_s_row_and_grants_nothing_for_it") {
        return Ok(());
    }
    let store = xlarge_platform::files::Store::in_memory();
    for row in ROWS {
        let db = Db::in_memory().await?;
        crate::provision_as(&db, acme("acme"), None, None).await?;
        db.platform()
            .await?
            .conn()
            .query(
                "DELETE entitlement WHERE tenant = 'acme' AND module NOT IN
                 ['partners', 'products', 'sales', 'loyalty', 'uom', 'tax', 'currency']",
            )
            .await?
            .check()?;
        with_a_till(&db, row).await?;
        let takeout = takeout_of(&db).await?;
        let to = xlarge_platform::tenant::Landing {
            key: "copy",
            name: "Copy",
            over_deleted: false,
        };
        let open = || Ok(std::io::Cursor::new(takeout.as_bytes()));
        let (_, report) = crate::restore_onto(&db, &store, to, open, "move").await?;
        assert!(report.required.is_empty(), "{row}: {:?}", report.required);
        let live = entitlement::live(&db, "copy").await?;
        assert!(
            !live.contains("stock") && live.contains("loyalty"),
            "{row}: {live:?}"
        );
        assert_eq!(live, entitlement::live(&db, "acme").await?, "{row}");
        let ended = |mut rows: Vec<serde_json::Value>| {
            // Off or run out is the same answer, and a takeout says it once.
            rows.iter_mut()
                .filter(|r| r[0] == "pos" && row == "ended")
                .for_each(|r| r[1] = false.into());
            rows
        };
        assert_eq!(
            terms(&db, "copy").await?,
            ended(terms(&db, "acme").await?),
            "{row}"
        );
    }
    Ok(())
}

/// A server that holds nothing back is as it was: a plan writes the till like
/// any module, whoever names it is answered, and a start settles no plan.
#[tokio::test]
async fn a_server_that_holds_nothing_back_knows_no_hold() -> Result<()> {
    let id = |id: &str| serde_json::json!({ "id": id });
    let billed = |app: &str| serde_json::json!({ "apps": [app], "role": "owner" });
    for row in ROWS {
        let db = an_empty_workspace().await?;
        with_a_till(&db, row).await?;
        // What the hosted service gives a workspace of before its plans.
        xlarge_platform::plan::grandfather_if_unset(&db, "acme").await?;
        does(&db, "console", "workspace.set_billing", billed("pos")).await?;
        let live = entitlement::live(&db, "acme").await?;
        assert!(
            live.contains("pos") && live.contains("stock"),
            "{row}: {live:?}"
        );
        assert!(
            entitlement::read_only(&db, "acme").await?.is_empty(),
            "{row}"
        );
        does(&db, "console", "workspace.set_billing", billed("sales")).await?;
        let live = entitlement::live(&db, "acme").await?;
        assert!(
            !live.contains("pos") && !live.contains("stock"),
            "{row}: {live:?}"
        );
        without_a_till(&db).await?;
        does(&db, "console", "workspace.set_billing", billed("pos")).await?;
        without_a_till(&db).await?;
        let before = terms(&db, "acme").await?;
        does(&db, "server", "a start", id("")).await?;
        assert_eq!(
            terms(&db, "acme").await?,
            before,
            "{row}: a start changed a plan"
        );
        emptied(&db).await?;
        does(&db, "owner", "workspace.switch_on", id("pos")).await?;
        does(&db, "owner", "workspace.switch_off", id("pos")).await?;
        does(&db, "operator", "an operator gives", id("pos")).await?;
        assert!(
            entitlement::live(&db, "acme").await?.contains("pos"),
            "{row}"
        );
        does(&db, "operator", "an operator takes", id("pos")).await?;
        assert!(
            !entitlement::live(&db, "acme").await?.contains("pos"),
            "{row}"
        );
    }
    Ok(())
}

/// Every list says that the till is not offered: one's own server, the hosted
/// one that would sell it, and the apps of a trial that began with it.
#[tokio::test]
async fn no_list_offers_a_till_held_back() -> Result<()> {
    if !holding_the_till("held::no_list_offers_a_till_held_back") {
        return Ok(());
    }
    let db = an_empty_workspace().await?;
    db.set_clock(xlarge_platform::clock::Clock::fixed(DAY).expect("a day"));
    for list in ["own", "hosted", "trial", "after the trial"] {
        match list {
            "hosted" => entitlement::keep_free(&db, Some(&all_but(&["loyalty", "pos"])?)).await?,
            "trial" => {
                entitlement::keep_free(&db, None).await?;
                does(
                    &db,
                    "server",
                    "a sign-up",
                    serde_json::json!({ "app": "pos" }),
                )
                .await?;
            }
            "after the trial" => {
                db.advance_days(40);
                does(&db, "server", "a day passes", serde_json::json!({})).await?;
            }
            _ => (),
        }
        let shown = called(&db, "acme", "workspace.modules", "").await?;
        for rows in ["modules", "apps"] {
            let found = shown[rows]
                .as_array()
                .expect("rows")
                .iter()
                .find(|row| row["id"] == "pos");
            assert_eq!(
                found.is_some(),
                rows == "modules" || list.contains("trial"),
                "{list}"
            );
            if let Some(till) = found {
                assert_eq!(till["state"], "not_offered", "{list} {rows}: {till}");
                for may in ["mayOn", "mayOff", "mayAsk"] {
                    assert_ne!(till[may], true, "{list} {rows}: {till}");
                }
            }
        }
    }
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = modules::dictionary(language)?;
        for code in ["workspace.state.not_offered", NOT_OFFERED] {
            assert!(words.get(code).is_some(), "{language} {code}");
        }
    }
    Ok(())
}
