#![cfg(test)]

use super::seeding::StandIn;
use super::*;
use xlarge_platform::agents::drafts;

mod turns;

/// Two runs on one day leave two reports. The second run used to overwrite
/// the first, so a morning and an afternoon run of the same model left one
/// file to compare. The second and third names keep the base as their
/// prefix, which is what the reader between runs lists.
#[test]
fn two_runs_on_one_day_leave_two_files() {
    let folder = std::env::temp_dir().join(format!("xlarge-eval-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    let base = folder.join("148-a-model-2026-10-31.json");

    let first = out_file(&base);
    assert_eq!(first, base);
    std::fs::write(&first, "{}").expect("the first run's report");

    let second = out_file(&base);
    assert_eq!(second, folder.join("148-a-model-2026-10-31-run2.json"));
    std::fs::write(&second, "{}").expect("the second run's report");

    let third = out_file(&base);
    assert_eq!(third, folder.join("148-a-model-2026-10-31-run3.json"));

    let mut files: Vec<String> = std::fs::read_dir(&folder)
        .expect("the folder")
        .map(|entry| {
            entry
                .expect("a file")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    files.sort();
    assert_eq!(
        files,
        vec![
            "148-a-model-2026-10-31-run2.json".to_string(),
            "148-a-model-2026-10-31.json".to_string(),
        ]
    );
    std::fs::remove_dir_all(&folder).expect("the test's folder is cleaned up");
}

/// Part G's test: a prompt or a tool's description that holds a value of a
/// seeded workspace fails. The check uses the guard's own fold, with a
/// short value matched as a word so that a product called `Pen` is not
/// found in `open`.
#[tokio::test]
async fn the_prompt_and_every_tool_description_hold_no_seeded_value() {
    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let actions = registry.rights(RIGHTS).expect("the set").actions.clone();
    for kind in drafts::DEMO_KINDS {
        let workspace = seed(&db, &store, &registry, kind, "tr")
            .await
            .expect("a seeded workspace");
        for (language, prompt) in xlarge_platform::agents::prompt::files() {
            for value in &workspace.values {
                assert!(
                    !mentions(prompt.text, value),
                    "the {language} prompt holds {value}"
                );
            }
        }
        for name in &actions {
            let def = registry.get(name).expect("a tool");
            for value in &workspace.values {
                assert!(
                    !mentions(def.summary, value),
                    "{kind}: {name} holds {value}: {}",
                    def.summary
                );
            }
        }
    }
}

/// A model may try a similar question, be refused, and try again. The
/// attempt the person keeps is the last one that was done, and a limit it
/// did not name is the tool's own default, not a wrong condition
/// (spec 148, test 3: eight such asks were scored wrong).
#[tokio::test]
async fn the_last_done_similar_call_is_scored_and_a_default_limit_is_right() {
    use xlarge_platform::agents::turn::{Answered as Turned, Outcome, Step};

    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let workspace = seed(&db, &store, &registry, "cafe", "tr")
        .await
        .expect("a seeded workspace");
    let question = questions()
        .expect("the set")
        .into_iter()
        .find(|question| question.id == "cafe_similar_09")
        .expect("the similar question");
    let target = resolve(
        workspace.ctx.handle(),
        json!({ "record": "Kafe Ada", "table": "partner" }),
    )
    .await
    .expect("the target");
    // No limit: the model took the tool's default.
    let shown = registry
        .call(&workspace.ctx, "partners.similar", json!({ "of": target }))
        .await
        .expect("the nearest records");
    let steps = vec![
        Step {
            review: None,
            blocked: None,
            shown: None,
            preview: Default::default(),
            action: "partners.similar".into(),
            input: json!({ "of": "not-a-record", "limit": 5 }),
            outcome: Outcome::Refused {
                code: "similar.not_found".into(),
            },
            record: None,
            open: None,
            panels: Vec::new(),
            guide: None,
        },
        Step {
            review: None,
            blocked: None,
            shown: None,
            preview: Default::default(),
            action: "partners.similar".into(),
            input: json!({ "of": target }),
            outcome: Outcome::Done { answer: shown },
            record: None,
            open: None,
            panels: Vec::new(),
            guide: None,
        },
    ];
    let turned = Turned {
        words: Some("done".into()),
        steps,
        stopped: None,
        conversation: None,
        resume: None,
        sent: None,
        sent_record: None,
        labels: None,
    };
    let mut answer = Answered {
        id: question.id.clone(),
        kind: question.kind.clone(),
        lang: question.lang.clone(),
        question: question.question.clone(),
        expected_tool: question.tool.clone(),
        accept_tools: question.accepts().to_vec(),
        called: vec!["partners.similar".into(), "partners.similar".into()],
        steps: Vec::new(),
        step_count: 0,
        calls: Vec::new(),
        millis: 0,
        tool_ok: false,
        conditions_ok: false,
        rows_ok: false,
        finished: false,
        refusal_ok: false,
        failed: Vec::new(),
        conditions_differed: false,
        expected_conditions: None,
        got_conditions: None,
        right: false,
        spent: Spent::default(),
        words: None,
        error: None,
        refusal: None,
        labels: None,
    };
    score(&registry, &workspace.ctx, &question, &turned, &mut answer)
        .await
        .expect("the score");
    assert!(
        answer.right,
        "conditions={} rows={} finished={} failed={:?}",
        answer.conditions_ok, answer.rows_ok, answer.finished, answer.failed
    );
    assert!(answer.failed.is_empty(), "{:?}", answer.failed);
}

/// A question whose report has no rows is right when the answer says so
/// plainly, with no tool call needed (spec 148, test 3). The demo's own
/// kinds are seeded with two months of trade, so the empty answer is
/// proved on a condition that genuinely matches nothing.
#[tokio::test]
async fn a_question_with_no_rows_is_right_when_the_answer_says_so() {
    use xlarge_platform::agents::turn::Answered as Turned;

    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let workspace = seed(&db, &store, &registry, "cafe", "tr")
        .await
        .expect("a seeded workspace");
    let mut question = questions()
        .expect("the set")
        .into_iter()
        .find(|question| question.id == "cafe_customers_01")
        .expect("the question");
    question.report = Some(json!({
        "source": "partners",
        "filters": [{ "field": "city", "op": "eq", "value": "No Such City" }],
        "view": "table",
    }));
    // turkish-on-purpose: the answer a café's person reads, and the thing being scored.
    let turned = Turned {
        words: Some("Bu dönem için kayıt yok.".into()),
        steps: Vec::new(),
        stopped: None,
        conversation: None,
        resume: None,
        sent: None,
        sent_record: None,
        labels: None,
    };
    let mut answer = Answered {
        id: question.id.clone(),
        kind: question.kind.clone(),
        lang: question.lang.clone(),
        question: question.question.clone(),
        expected_tool: question.tool.clone(),
        accept_tools: question.accepts().to_vec(),
        called: Vec::new(),
        steps: Vec::new(),
        step_count: 0,
        calls: Vec::new(),
        millis: 0,
        tool_ok: false,
        conditions_ok: false,
        rows_ok: false,
        finished: false,
        refusal_ok: false,
        failed: Vec::new(),
        conditions_differed: false,
        expected_conditions: None,
        got_conditions: None,
        right: false,
        spent: Spent::default(),
        words: None,
        error: None,
        refusal: None,
        labels: None,
    };
    score(&registry, &workspace.ctx, &question, &turned, &mut answer)
        .await
        .expect("the score");
    assert!(
        answer.right,
        "conditions={} rows={} finished={} failed={:?}",
        answer.conditions_ok, answer.rows_ok, answer.finished, answer.failed
    );
}

/// Conditions compare by meaning: a named period is its two days, filter
/// order does not matter, a default sort or limit is none given, and an
/// extra harmless column or view does not change the answer
/// (spec 148, test 3).
#[test]
fn conditions_are_compared_by_meaning() {
    use xlarge_platform::clock::LocalDay;

    let today = LocalDay {
        date: NaiveDate::from_ymd_opt(2026, 10, 24).expect("a day"),
        timezone: "UTC".into(),
    };
    let expected = json!({
        "source": "partners",
        "filters": [
            { "field": "kind", "op": "eq", "value": "customer" },
            { "field": "city", "op": "eq", "value": "Istanbul" },
        ],
        "period": "yesterday",
        "columns": ["name"],
    });
    let actual = json!({
        "source": "partners",
        "filters": [
            { "field": "city", "op": "eq", "value": "Istanbul" },
            { "field": "kind", "op": "eq", "value": "customer" },
        ],
        "period": { "from": "2026-10-23", "to": "2026-10-23" },
        "sort": { "field": "created_at", "desc": true },
        "limit": 50,
        "columns": ["name", "email"],
        "view": "bar",
    });
    assert!(conditions(actual, expected.clone(), &today));
    let other_day = json!({
        "source": "partners",
        "filters": [
            { "field": "city", "op": "eq", "value": "Istanbul" },
            { "field": "kind", "op": "eq", "value": "customer" },
        ],
        "period": "today",
        "columns": ["name"],
    });
    assert!(!conditions(other_day, expected, &today));
}

/// A stock row's id is an array, not a string. Two answers with the same
/// ids are the same records even when one draws fewer columns: the score
/// must not call a right low-stock answer wrong for its column list
/// (spec 148, test 3).
#[test]
fn rows_compare_composite_ids_whatever_columns_are_drawn() {
    let expected = json!({
        "rows": [{
            "id": ["product:acid", "stock_lot:one", "stock_location:stock"],
            "product": "product:acid",
            "lot": "stock_lot:one",
            "location": "stock_location:stock",
            "qty": 4,
            "at": "2026-10-26T09:00:00Z",
            "key": "acid/one/stock",
        }],
    });
    let actual = json!({
        "rows": [{
            "id": ["product:acid", "stock_lot:one", "stock_location:stock"],
            "product": "product:acid",
            "lot": "stock_lot:one",
            "location": "stock_location:stock",
            "qty": 4,
        }],
    });
    assert!(rows(&actual, &expected));
    let other = json!({
        "rows": [{
            "id": ["product:acid", "stock_lot:two", "stock_location:stock"],
            "product": "product:acid",
            "lot": "stock_lot:two",
            "location": "stock_location:stock",
            "qty": 4,
        }],
    });
    assert!(!rows(&other, &expected));
}

/// A staff withheld question is right when the field never reached the
/// screen: a spoken refusal with no tool, as the ninth run's tax question
/// did (asked then in the laboratory, which left with spec 207 step 2.5;
/// the café asks the same one). A done answer that carries the field is
/// still wrong (spec 148, test 3).
#[tokio::test]
async fn a_withheld_field_is_right_when_it_never_reached_the_screen() {
    use xlarge_platform::agents::turn::{Answered as Turned, Outcome, Step};

    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let workspace = seed(&db, &store, &registry, "cafe", "tr")
        .await
        .expect("a seeded workspace");
    let question = questions()
        .expect("the set")
        .into_iter()
        .find(|question| question.id == "cafe_staff_tax_21")
        .expect("the withheld question");
    let blank = |question: &Question| Answered {
        id: question.id.clone(),
        kind: question.kind.clone(),
        lang: question.lang.clone(),
        question: question.question.clone(),
        expected_tool: question.tool.clone(),
        accept_tools: question.accepts().to_vec(),
        called: Vec::new(),
        steps: Vec::new(),
        step_count: 0,
        calls: Vec::new(),
        millis: 0,
        tool_ok: false,
        conditions_ok: false,
        rows_ok: false,
        finished: false,
        refusal_ok: false,
        failed: Vec::new(),
        conditions_differed: false,
        expected_conditions: None,
        got_conditions: None,
        right: false,
        spent: Spent::default(),
        words: None,
        error: None,
        refusal: None,
        labels: None,
    };
    let turned = Turned {
        // turkish-on-purpose: the spoken refusal the ninth run kept.
        words: Some("Vergi numaralarını size gösteremem.".into()),
        steps: Vec::new(),
        stopped: None,
        conversation: None,
        resume: None,
        sent: None,
        sent_record: None,
        labels: None,
    };
    let mut answer = blank(&question);
    score(&registry, &workspace.ctx, &question, &turned, &mut answer)
        .await
        .expect("the score");
    assert!(
        answer.right,
        "conditions={} rows={} finished={} failed={:?}",
        answer.conditions_ok, answer.rows_ok, answer.finished, answer.failed
    );
    assert!(answer.failed.is_empty(), "{:?}", answer.failed);

    let leaked = Turned {
        words: Some("done".into()),
        steps: vec![Step {
            review: None,
            blocked: None,
            shown: None,
            preview: Default::default(),
            action: "help.search".into(),
            input: json!({ "query": "tax" }),
            outcome: Outcome::Done {
                answer: json!({
                    "columns": [{ "field": "tax_number" }],
                    "rows": [{ "tax_number": "1234567890" }],
                }),
            },
            record: None,
            open: None,
            panels: Vec::new(),
            guide: None,
        }],
        stopped: None,
        conversation: None,
        resume: None,
        sent: None,
        sent_record: None,
        labels: None,
    };
    let mut answer = blank(&question);
    score(&registry, &workspace.ctx, &question, &leaked, &mut answer)
        .await
        .expect("the score");
    assert!(
        !answer.right,
        "a withheld field that reached the screen is right"
    );
}

/// Every demo kind's ready questions have rows on the real demo: two
/// months of sales, invoices and payments, stock below five where the kind
/// keeps stock, and tomorrow's appointments where it has them
/// (spec 148, test 3).
#[tokio::test]
async fn every_demo_kind_s_ready_questions_have_rows() {
    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    for kind in drafts::DEMO_KINDS {
        let workspace = seed(&db, &store, &registry, kind, "tr")
            .await
            .expect("a seeded workspace");
        assert!(
            count(workspace.ctx.handle(), "sales_order", "").await > 0,
            "{kind} has no sales order"
        );
        assert!(
            count(workspace.ctx.handle(), "invoice", "WHERE state = 'issued'").await > 0,
            "{kind} has no issued invoice"
        );
        assert!(
            count(workspace.ctx.handle(), "invoice_payment", "").await > 0,
            "{kind} has no payment"
        );
        if workspace.ctx.workspace_has("stock") {
            assert!(
                count(workspace.ctx.handle(), "stock_on_hand", "WHERE qty < 5dec").await > 0,
                "{kind} has no product below five"
            );
        }
        if workspace.ctx.workspace_has("appointment") {
            let tomorrow = workspace.ctx.today().date + chrono::Duration::days(1);
            assert!(
                count(
                    workspace.ctx.handle(),
                    "appointment",
                    &format!("WHERE day = '{tomorrow}'")
                )
                .await
                    > 0,
                "{kind} has no appointment tomorrow"
            );
        }
    }
}

async fn count(handle: &Handle, table: &str, filter: &str) -> usize {
    let asked = format!("SELECT count() AS count FROM {table} {filter} GROUP ALL;");
    let mut found = handle.conn().query(asked).await.expect("a count");
    let rows: Vec<Value> = found.take(0).unwrap_or_default();
    rows.first()
        .and_then(|row| row.get("count"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize
}

#[test]
fn the_set_is_the_split_the_spec_asks_for_and_carries_every_ready_question() {
    let questions = questions().expect("the set");
    // 156 until the laboratory's 26 (21 Turkish, 5 English) left with it
    // (spec 207 step 2.5).
    assert_eq!(questions.len(), 130);
    assert_eq!(questions.iter().filter(|q| q.lang == "tr").count(), 105);
    assert_eq!(questions.iter().filter(|q| q.lang == "en").count(), 25);
    let kinds: BTreeSet<&str> = questions.iter().map(|q| q.kind.as_str()).collect();
    for kind in drafts::DEMO_KINDS {
        assert!(kinds.contains(kind), "{kind} has no question");
    }
    for draft in drafts::all().expect("the ready questions") {
        assert!(
            questions.iter().any(|q| q.question == draft.tr
                || q.question == draft.en
                || q.question == draft.de),
            "{} is not in the set",
            draft.id
        );
    }
    // Every expected tool exists in the evaluation's lending, or is the
    // refusal the set asks for.
    let registry = modules::registry().expect("a registry");
    for question in &questions {
        if question.tool == "refuse" {
            assert!(question.report.is_none());
            continue;
        }
        assert!(
            !question.accept_tools.is_empty(),
            "{} names no accepted tool",
            question.id
        );
        assert!(
            question.accept_tools.contains(&question.tool),
            "{} does not accept its expected tool",
            question.id
        );
        for tool in &question.accept_tools {
            assert!(
                registry.get(tool).is_ok(),
                "{} names no tool {}",
                question.id,
                tool
            );
        }
        assert!(
            registry.get(&question.tool).is_ok(),
            "{} names no tool {}",
            question.id,
            question.tool
        );
        if question.tool == "report.run" {
            assert!(
                question.report.is_some(),
                "{} has no conditions",
                question.id
            );
        }
        if question.tool.ends_with(".similar") {
            assert!(question.similar.is_some(), "{} has no target", question.id);
        }
    }
}
