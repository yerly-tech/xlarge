//! The assistant's first skill through the product's own modules (spec 033):
//! a salesperson's request in words becomes a draft quote, made by the sales
//! module's own actions, with a scripted model choosing the tools as a real
//! one would at the default level — told "done", a reference and a count,
//! never a value.
#![cfg(test)]

use xlarge_platform::agents::provider::{Asked, Line, Reply, Scripted};
use xlarge_platform::agents::turn::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::identity::Role;

use crate::walk_helpers::{Fixture, ready};

async fn call(
    fixture: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> serde_json::Value {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// A press as the browser sends it: from the assistant's steps, with the key
/// it has, if any. The status, the approval the door says it waits for, and
/// the answer.
async fn pressed(
    fixture: &Fixture,
    token: &str,
    action: &str,
    input: &serde_json::Value,
    key: Option<&str>,
) -> (u16, Option<String>, serde_json::Value) {
    let (status, [approval, _], answer) = said_of(fixture, token, action, input, key).await;
    (status, approval, answer)
}

/// The same, with both things the door says beside an answer: the request it
/// waits for, and what became of the write.
pub(crate) async fn said_of(
    fixture: &Fixture,
    token: &str,
    action: &str,
    input: &serde_json::Value,
    key: Option<&str>,
) -> (u16, [Option<String>; 2], serde_json::Value) {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri("/api/v1/action")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"));
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    let body = serde_json::json!({ "version": "1.0", "action": {
        "name": action, "surfaceId": "", "sourceComponentId": "steps", "context": input,
    }});
    let response = fixture
        .router
        .clone()
        .oneshot(
            request
                .body(axum::body::Body::from(body.to_string()))
                .expect("a request"),
        )
        .await
        .expect("an answer");
    let status = response.status().as_u16();
    let said = [xlarge_door::http::APPROVAL, xlarge_door::http::OUTCOME].map(|name| {
        let said = response.headers().get(name);
        said.map(|said| said.to_str().expect("text").to_string())
    });
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let answer = serde_json::from_slice(&bytes).expect("json");
    (status, said, answer)
}

/// The reference the model was told for the n-th tool it called (from 1),
/// read back out of the conversation as a model would.
fn reference(asked: &Asked, n: usize) -> String {
    let told: Vec<&serde_json::Value> = asked
        .said
        .iter()
        .filter_map(|said| match said {
            xlarge_platform::agents::provider::Said::Tool { told, .. } => Some(told),
            _ => None,
        })
        .collect();
    told[n - 1]["done"]
        .as_str()
        .unwrap_or_else(|| panic!("tool {n} was not done: {:?}", told[n - 1]))
        .to_string()
}

fn calling(
    tool: &'static str,
    input: impl Fn(&Asked) -> serde_json::Value + Send + Sync + 'static,
) -> Line {
    Box::new(move |asked: &Asked| Reply::calling(tool, input(asked)))
}

/// **A salesperson's request in words becomes a draft quote, through the sales
/// module's own action**: the model finds the customer and the products by
/// what was typed, starts the quote and adds its lines, handing back the
/// references it was told; the draft is the person's to open and send.
#[tokio::test]
async fn a_request_in_words_becomes_a_draft_quote() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    call(
        &fixture,
        &owner,
        "partners.create",
        serde_json::json!({ "name": "Zephyrine Kimya", "kind": "customer" }),
    )
    .await;
    for (sku, name) in [
        ("CAUSTIC-25", "Causticvale soda"),
        ("ACETONE-5", "Acetovale"),
    ] {
        let product = call(
            &fixture,
            &owner,
            "products.create",
            serde_json::json!({ "sku": sku, "name": name, "unit": "KG" }),
        )
        .await;
        call(
            &fixture,
            &owner,
            "sales.set_price",
            serde_json::json!({
                "id": format!("product:{}", product["id"].as_str().expect("an id")),
                "price": "42.50",
                "vat": "KDV20",
            }),
        )
        .await;
    }
    call(
        &fixture,
        &owner,
        "agents.set_model",
        serde_json::json!({ "place": "local", "endpoint": "in-the-building", "model": "qwen" }),
    )
    .await;
    let seller = fixture.joins_as("seller@example.com", Role::Operator).await;
    let lending = call(
        &fixture,
        &seller,
        "agents.lend",
        serde_json::json!({ "rights": "sales.drafting_quotes" }),
    )
    .await;

    let registry = crate::modules::registry().expect("a registry");
    let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &seller)
        .await
        .expect("the seller's session");
    let provider = Scripted::answering(vec![
        calling(
            "partners.list",
            |_| serde_json::json!({ "query": "Zephyrine" }),
        ),
        calling(
            "products.list",
            |_| serde_json::json!({ "query": "Causticvale" }),
        ),
        calling(
            "products.list",
            |_| serde_json::json!({ "query": "Acetovale" }),
        ),
        calling(
            "sales.create_quote",
            |asked| serde_json::json!({ "partner": reference(asked, 1) }),
        ),
        calling(
            "sales.add_line",
            |asked| serde_json::json!({ "id": reference(asked, 4), "product": reference(asked, 2), "qty": "10" }),
        ),
        calling(
            "sales.add_line",
            |asked| serde_json::json!({ "id": reference(asked, 4), "product": reference(asked, 3), "qty": "5" }),
        ),
        Box::new(|_: &Asked| Reply::saying("The draft quote is ready for you to check.")),
    ]);
    use xlarge_platform::agents::memory;
    let mut answered = memory::converse_choosing(
        &registry,
        &ctx,
        &provider,
        "a quote for Zephyrine: 10 kg Causticvale, 5 kg Acetovale",
        "sales.drafting_quotes",
        None,
        &[],
        None,
    )
    .await
    .expect("asked");
    let conversation = answered.conversation.clone().expect("kept");
    let mut made = None;
    let mut actions = Vec::new();
    for count in 0..3 {
        let mut audit = ctx
            .handle()
            .conn()
            .query(
                "SELECT action FROM audit WHERE action IN ['sales.create_quote', 'sales.add_line']",
            )
            .await
            .expect("chain");
        let entries: Vec<serde_json::Value> = audit.take(0).expect("entries");
        assert_eq!(entries.len(), count);
        let resume = answered.resume.as_ref().expect("review");
        actions.extend(answered.steps.iter().map(|s| s.action.clone()));
        let (step, reads) = answered.steps.split_last().expect("prepared");
        assert!(
            reads
                .iter()
                .all(|s| matches!(s.outcome, Outcome::Done { .. }))
        );
        assert_eq!(resume.keys.len(), 1);
        assert!(matches!(step.outcome, Outcome::Waiting));
        assert!(answered.words.is_none());
        let key = resume.keys.last().expect("key");
        let result = xlarge_platform::once::call(
            &registry,
            &ctx,
            &step.action,
            step.input.clone(),
            Some(key),
        )
        .await
        .expect("press");
        assert_eq!(
            xlarge_platform::once::call(
                &registry,
                &ctx,
                &step.action,
                step.input.clone(),
                Some(key)
            )
            .await
            .expect("repeat")["repeated"],
            true
        );
        if count == 0 {
            let subject = registry.subject_of(&step.action).expect("subject");
            assert_eq!(subject.kind, "quote");
            made = Some(result[subject.id].as_str().expect("quote").to_owned());
        } else {
            // The call keeps the id. The card reads the quote's number and the
            // price the line will be written at, which nobody typed.
            let id = made.as_deref().expect("quote");
            assert_eq!(step.input["id"], id);
            assert!(step.input.get("unitPrice").is_none());
            let quote = call(
                &fixture,
                &seller,
                "sales.quote",
                serde_json::json!({ "id": id }),
            )
            .await;
            let number = quote["label"].as_str().expect("a number");
            assert_eq!(step.preview["id"]["value"], number);
            assert_eq!(step.preview["id"]["label"], "sales.field.quote");
            let price = &step.preview["unitPrice"];
            assert_eq!(
                price["value"],
                quote["lines"][count - 1]["unitPrice"],
                "the card's price is the one that was written"
            );
            assert_eq!(price["format"], "decimal", "every place it has");
            // The product's reference was issued again after the last press.
            assert_eq!(
                step.preview["product"]["value"],
                ["CAUSTIC-25 Causticvale soda", "ACETONE-5 Acetovale"][count - 1]
            );
            assert_eq!(step.preview["product"]["label"], "sales.field.product");
            assert_eq!(price["currency"], quote["currency"]);
            assert!(!provider.sent().concat().contains(number));
        }
        answered = memory::resume(&registry, &ctx, &provider, resume)
            .await
            .expect("continued");
        assert_eq!(
            answered.conversation.as_deref(),
            Some(conversation.as_str())
        );
    }
    assert!(answered.resume.is_none());
    assert_eq!(
        answered.words.as_deref(),
        Some("The draft quote is ready for you to check.")
    );
    assert!(answered.steps.is_empty());
    assert_eq!(
        actions,
        [
            "partners.list",
            "products.list",
            "products.list",
            "sales.create_quote",
            "sales.add_line",
            "sales.add_line"
        ]
    );
    let made = made.expect("the quote it made");

    // A draft, with its two lines, made by the sales module and in the chain
    // as the seller's own presses.
    let quote = call(
        &fixture,
        &seller,
        "sales.quote",
        serde_json::json!({ "id": made }),
    )
    .await;
    assert_eq!(quote["state"], "draft", "{quote}");
    let lines = quote["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 2, "{quote}");
    let handle = ctx.handle();
    let mut chain = handle
        .conn()
        .query("SELECT kind, lending FROM audit WHERE action IN ['sales.create_quote','sales.add_line']")
        .await
        .expect("the chain");
    let rows: Vec<serde_json::Value> = chain.take(0).expect("rows");
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(row["kind"], "person");
        assert!(row["lending"].is_null(), "{row:?}");
    }

    // At blind nothing any tool answered reached the model: not the customer,
    // not a product, not the quote's number.
    let sent = provider.sent().join("\n");
    for value in [
        "Zephyrine Kimya",
        "CAUSTIC-25",
        "Causticvale soda",
        made.as_str(),
    ] {
        assert!(!sent.contains(value), "{value} was sent");
    }
    let number = quote["code"].as_str().unwrap_or_default();
    assert!(number.is_empty() || !sent.contains(number));

    // Sending it stays the person's: the set does not name it.
    let refused = registry
        .call(
            &ctx.lent_to_an_agent(xlarge_platform::lending::Lent {
                id: lending["id"].as_str().expect("a lending").to_string(),
                rights: "sales.drafting_quotes".into(),
            }),
            "sales.send",
            serde_json::json!({ "id": made }),
        )
        .await
        .expect_err("not lent");
    assert_eq!(refused.code, "agent.not_lent");
}

/// The SDK traces the request before Wire can refuse it.
#[tokio::test]
async fn a_model_s_words_are_never_logged_whatever_rust_log_says() {
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::prelude::*;
    use xlarge_platform::agents::{
        Shape, guard,
        provider::{Provider, Said},
        rig::{RigProvider, Wire},
    };

    #[derive(Clone)]
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("logs").extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let logged = Lines(Arc::new(Mutex::new(Vec::new())));
    let writer = logged.clone();
    let subscriber = tracing_subscriber::registry()
        .with(crate::log_filter(Some(
            "trace,rig::completions=trace,rig::streaming=trace,anthropic=trace,\
             anthropic::http=trace,anthropic::http::body=trace,\
             anthropic::http::body::response=trace",
        )))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(move || writer.clone()),
        );
    let _scope = xlarge_platform::test_support::log::listen(subscriber);
    tracing::trace!(target: "rig::completions", "request: words-never-logged-1");
    tracing::trace!(target: "rig::streaming", "chunk: words-never-logged-2");
    tracing::trace!(target: "anthropic", "words-never-logged-3");
    tracing::trace!(target: "anthropic::http::body", "words-never-logged-4");
    tracing::trace!(target: "anthropic::http::body::response", "words-never-logged-5");
    tracing::trace!(target: "xlarge::walk", "a line that is kept");

    let provider = RigProvider::new(
        Shape::Anthropic,
        Wire::default(),
        "https://model.invalid",
        None,
        "claude",
    );
    let asked = Asked {
        instructions: "secret-instructions",
        workspace: None,
        tools: vec![],
        said: vec![Said::Person {
            words: "private-prompt canary@example.com".into(),
        }],
        guard: Some(guard::Run::blank()),
    };
    assert_eq!(
        provider.reply(&asked).await.unwrap_err().code,
        guard::REFUSED
    );
    let logs = String::from_utf8(logged.0.lock().expect("logs").clone()).expect("text");
    assert!(logs.contains("a line that is kept"), "{logs}");
    for words in [
        "words-never-logged",
        "secret-instructions",
        "private-prompt",
        "canary@example.com",
    ] {
        assert!(!logs.contains(words), "{logs}");
    }
}

#[test]
fn every_registered_write_waits_in_the_application() {
    let registry = crate::modules::registry().expect("registry");
    for def in registry.iter() {
        assert_eq!(
            turn::waits(def),
            def.kind == xlarge_platform::registry::ActionKind::Write,
            "{}",
            def.name
        );
    }
}

async fn review_quote(fixture: &Fixture, owner: &str) -> turn::Answered {
    use serde_json::json;
    call(
        fixture,
        owner,
        "partners.create",
        json!({"name":"Zephyrine Kimya","kind":"customer"}),
    )
    .await;
    call(
        fixture,
        owner,
        "agents.set_model",
        json!({"place":"local","endpoint":"in-the-building","model":"qwen"}),
    )
    .await;
    call(
        fixture,
        owner,
        "agents.lend",
        json!({"rights":"sales.drafting_quotes"}),
    )
    .await;
    let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", owner)
        .await
        .unwrap();
    let provider = Scripted::answering(vec![
        calling("partners.list", |_| json!({"query":"Zephyrine"})),
        calling(
            "sales.create_quote",
            |asked| json!({"partner":reference(asked,1)}),
        ),
    ]);
    xlarge_platform::agents::memory::converse(
        &crate::modules::registry().unwrap(),
        &ctx,
        &provider,
        "a quote for Zephyrine",
        "sales.drafting_quotes",
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn reviewed_quote_stays_in_its_company() {
    use serde_json::json;
    use xlarge_platform::{agents::memory, once};
    let fixture = ready().await;
    let owner = fixture.owner().await;
    call(
        &fixture,
        &owner,
        "identity.add_company",
        json!({"id":"north","name":"North"}),
    )
    .await;
    let answer = review_quote(&fixture, &owner).await;
    let step = answer.steps.last().unwrap();
    let resume = answer.resume.unwrap();
    let registry = crate::modules::registry().unwrap();
    let key = &resume.keys[0];
    call(
        &fixture,
        &owner,
        "shell.set_company",
        json!({"company":"north"}),
    )
    .await;
    let north = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
        .await
        .unwrap();
    assert_eq!(
        once::call(
            &registry,
            &north,
            &step.action,
            step.input.clone(),
            Some(key)
        )
        .await
        .unwrap_err()
        .code,
        "agents.review_company"
    );
    assert_eq!(
        memory::resume(&registry, &north, &Scripted::new(vec![]), &resume)
            .await
            .unwrap_err()
            .code,
        "agents.review_company"
    );
    let shown = serde_json::to_value(step).unwrap();
    assert_eq!(shown["company"], "the");
    assert!(shown["companyName"].is_string());
    assert_eq!(shown["reviewKey"], *key);
    call(
        &fixture,
        &owner,
        "shell.set_company",
        json!({"company":"the"}),
    )
    .await;
    let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
        .await
        .unwrap();
    let old = format!("review.{}.legacy", ctx.now().timestamp());
    assert_eq!(
        once::call(
            &registry,
            &ctx,
            &step.action,
            step.input.clone(),
            Some(&old)
        )
        .await
        .unwrap_err()
        .code,
        "agents.review_ended"
    );
    for repeat in [false, true] {
        let made = once::call(&registry, &ctx, &step.action, step.input.clone(), Some(key))
            .await
            .unwrap();
        assert_eq!(made["repeated"] == true, repeat);
    }
    let companies: Vec<String> = ctx
        .handle()
        .conn()
        .query("SELECT VALUE record::id(company) FROM quote")
        .await
        .unwrap()
        .take(0)
        .unwrap();
    assert_eq!(companies, ["the"]);
}

#[tokio::test]
async fn reviewed_quote_waits_for_the_actual_decision() {
    use serde_json::json;
    use xlarge_platform::{agents::memory, once};
    for decision in ["approved", "rejected"] {
        let fixture = ready().await;
        let owner = fixture.owner().await;
        let manager = fixture.joins(Role::Manager).await;
        call(
            &fixture,
            &owner,
            "approvals.add_policy",
            json!({"subject":"action:sales.create_quote","firstStep":"manager"}),
        )
        .await;
        let answer = review_quote(&fixture, &owner).await;
        let resume = answer.resume.unwrap();
        let step = answer.steps.last().unwrap();
        let registry = crate::modules::registry().unwrap();
        let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
            .await
            .unwrap();
        let press = || {
            once::dispatch(
                &registry,
                &ctx,
                &step.action,
                step.input.clone(),
                Some(&resume.keys[0]),
            )
        };
        let status = json!({"action":step.action, "key":resume.keys[0]});
        let first = press().await.unwrap();
        assert_eq!(first.answer["waiting"], true);
        assert_eq!(first.approval.as_deref(), first.answer["request"].as_str());
        assert!(first.approval.is_some());
        let model = Scripted::new(vec![Reply::calling("sales.create_quote", json!({}))]);
        let pending = memory::resume(&registry, &ctx, &model, &resume)
            .await
            .unwrap();
        assert_eq!(pending.stopped.as_deref(), Some("agents.approval_waiting"));
        assert!(pending.steps.is_empty());
        assert!(model.sent()[0].contains("waiting"));
        let sent: serde_json::Value = serde_json::from_str(&model.sent()[0]).unwrap();
        assert_eq!(sent["tools"], json!([]));
        let report = &sent["said"].as_array().unwrap().last().unwrap()["told"];
        assert!(report["waiting"].is_string());
        assert!(report.get("done").is_none());
        assert_eq!(
            call(&fixture, &owner, "agents.review_status", status.clone()).await["waiting"],
            true
        );
        let again = press().await.unwrap();
        assert_eq!(again.answer["waiting"], true);
        assert_eq!(again.answer["request"], first.answer["request"]);
        assert_eq!(again.approval, first.approval);
        // The browser is told beside the answer, not in it.
        let (status_code, approval, answer) = pressed(
            &fixture,
            &owner,
            &step.action,
            &step.input,
            Some(&resume.keys[0]),
        )
        .await;
        assert_eq!((status_code, approval), (200, first.approval.clone()));
        assert_eq!(answer["repeated"], true);
        let saved = serde_json::to_vec(&resume).unwrap();
        drop(ctx);
        drop(registry);
        let inbox = call(&fixture, &manager, "approvals.inbox", json!({})).await;
        assert_eq!(inbox["rows"].as_array().unwrap().len(), 1);
        call(
            &fixture,
            &manager,
            "approvals.decide",
            json!({"step":inbox["rows"][0]["id"],"decision":decision,"reason":"Review"}),
        )
        .await;
        let resume = serde_json::from_slice(&saved).unwrap();
        let outcome = call(&fixture, &owner, "agents.review_status", status).await;
        let fresh = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
            .await
            .unwrap();
        let model = Scripted::new(vec![Reply::saying("Checked")]);
        let result = memory::resume(
            &crate::modules::registry().unwrap(),
            &fresh,
            &model,
            &resume,
        )
        .await
        .unwrap();
        let sent: serde_json::Value = serde_json::from_str(&model.sent()[0]).unwrap();
        let report = &sent["said"].as_array().unwrap().last().unwrap()["told"];
        if decision == "approved" {
            assert_eq!(outcome["approved"], true);
            assert!(report["done"].is_string());
            assert!(result.stopped.is_none());
            assert!(model.sent()[0].contains("done"));
        } else {
            assert_eq!(outcome["refused"], true);
            assert!(report["refused"].is_string());
            assert_eq!(result.stopped.as_deref(), Some("agents.approval_refused"));
            assert!(model.sent()[0].contains("refused"));
        }
        let quotes: Vec<String> = fresh
            .handle()
            .conn()
            .query("SELECT VALUE record::id(id) FROM quote")
            .await
            .unwrap()
            .take(0)
            .unwrap();
        assert_eq!(quotes.len(), usize::from(decision == "approved"));
        if let Some(id) = quotes.first() {
            assert_eq!(outcome["id"], *id);
            assert!(!model.sent()[0].contains(id));
        }
    }
}

/// One workspace with an assistant, and what a card of it is asked for with.
struct Desk {
    fixture: Fixture,
    owner: String,
    registry: xlarge_platform::registry::Registry,
    ctx: Ctx,
}

async fn desk(rights: &str) -> Desk {
    use serde_json::json;
    let fixture = ready().await;
    crate::crm_walks::granted(&fixture).await;
    let owner = fixture.owner().await;
    call(
        &fixture,
        &owner,
        "agents.set_model",
        json!({ "place": "local", "endpoint": "in-the-building", "model": "qwen" }),
    )
    .await;
    call(&fixture, &owner, "agents.lend", json!({ "rights": rights })).await;
    let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
        .await
        .expect("the owner's session");
    Desk {
        fixture,
        owner,
        registry: crate::modules::registry().expect("a registry"),
        ctx,
    }
}

impl Desk {
    async fn call(&self, action: &str, input: serde_json::Value) -> serde_json::Value {
        call(&self.fixture, &self.owner, action, input).await
    }

    /// The card of one prepared write, what the run kept of what the model was
    /// sent, and the requests themselves.
    async fn card(
        &self,
        rights: &str,
        action: &'static str,
        input: serde_json::Value,
    ) -> (turn::Step, String) {
        let provider = Scripted::new(vec![Reply::calling(action, input)]);
        let answer = turn::ask(&self.registry, &self.ctx, &provider, "prepare it", rights)
            .await
            .expect("asked");
        let step = answer.steps.into_iter().next().expect("a card");
        assert!(matches!(step.outcome, Outcome::Waiting), "{step:?}");
        let sent = format!(
            "{} {}",
            provider.sent().concat(),
            serde_json::to_string(&answer.sent_record).expect("a record")
        );
        (step, sent)
    }

    async fn press(
        &self,
        action: &str,
        input: &serde_json::Value,
        key: &str,
    ) -> xlarge_platform::error::Result<serde_json::Value> {
        self.dispatch(action, input, key)
            .await
            .map(|did| did.answer)
    }

    /// The same press, with whether it waits for an approval.
    async fn dispatch(
        &self,
        action: &str,
        input: &serde_json::Value,
        key: &str,
    ) -> xlarge_platform::error::Result<xlarge_platform::registry::Dispatched> {
        xlarge_platform::once::dispatch(&self.registry, &self.ctx, action, input.clone(), Some(key))
            .await
    }

    /// The write by itself, called on a card that showed something else: its
    /// own check stands with no registry in front of it.
    async fn on_another_card(&self, action: &str, input: &serde_json::Value) -> String {
        let def = self.registry.get(action).expect("an action");
        xlarge_platform::review::pressed(
            action,
            "another card",
            (def.handler)(self.ctx.clone(), input.clone()),
        )
        .await
        .expect_err("not what the card showed")
        .code
    }
}

fn key_of(step: &turn::Step) -> String {
    step.review.as_ref().expect("a review").review_key.clone()
}

/// Every action with a `[[reviews]]` entry holds the values it writes to the
/// card itself. A module that adds one adds its proof here, as the two tests
/// below are for these.
#[test]
fn every_reviewed_action_has_a_proof_that_it_holds_to_its_card() {
    let registry = crate::modules::registry().expect("registry");
    let mut reviewed: Vec<&str> = registry
        .iter()
        .map(|def| def.name)
        .filter(|name| registry.review_of(name).is_some())
        .collect();
    reviewed.sort_unstable();
    assert_eq!(
        reviewed,
        ["crm.send_whatsapp", "partners.merge", "sales.add_line"]
    );
}

/// **The price moves between the card and the press**: the card shows 42.50,
/// a colleague makes it 99, and the press writes nothing and says why. The
/// fresh card shows 99, and the press on it writes one line at 99.
#[tokio::test]
async fn a_line_is_written_at_the_price_on_its_card_or_not_at_all() {
    use serde_json::json;
    const RIGHTS: &str = "sales.drafting_quotes";
    let desk = desk(RIGHTS).await;
    let customer = desk
        .call(
            "partners.create",
            json!({ "name": "Zephyrine Kimya", "kind": "customer" }),
        )
        .await;
    let product = desk
        .call(
            "products.create",
            json!({ "sku": "CAUSTIC-25", "name": "Causticvale soda", "unit": "KG" }),
        )
        .await;
    let priced = |price: &str| {
        json!({
            "id": format!("product:{}", product["id"].as_str().expect("an id")),
            "price": price, "vat": "KDV20",
        })
    };
    desk.call("sales.set_price", priced("42.50")).await;
    let quote = desk
        .call("sales.create_quote", json!({ "partner": customer["id"] }))
        .await;
    let line = json!({ "id": quote["id"], "product": product["id"], "qty": "10" });
    let (step, _) = desk.card(RIGHTS, "sales.add_line", line.clone()).await;
    assert_eq!(step.blocked, None);
    let shown = step.preview["unitPrice"]["value"].clone();
    desk.call("sales.set_price", priced("99.00")).await;

    let key = key_of(&step);
    let refused = desk
        .press("sales.add_line", &step.input, &key)
        .await
        .expect_err("the price moved");
    assert_eq!(refused.code, "agents.review_moved");
    assert_eq!(
        desk.on_another_card("sales.add_line", &line).await,
        "agents.review_moved"
    );
    let lines = async || {
        desk.call("sales.quote", json!({ "id": quote["id"] })).await["lines"]
            .as_array()
            .expect("lines")
            .clone()
    };
    assert!(lines().await.is_empty(), "nothing was written");

    let fresh = desk
        .call(
            "agents.review_again",
            json!({ "key": key, "action": "sales.add_line", "input": step.input }),
        )
        .await;
    let now = fresh["preview"]["unitPrice"]["value"].clone();
    assert_ne!(now, shown);
    let key = fresh["reviewKey"].as_str().expect("a key");
    for _ in 0..2 {
        desk.press("sales.add_line", &step.input, key)
            .await
            .expect("an unchanged card");
    }
    let written = lines().await;
    assert_eq!(written.len(), 1, "one card, one line");
    assert_eq!(written[0]["unitPrice"], now);

    // A price with four places is on the card with four places.
    let typed = json!({
        "id": quote["id"], "product": product["id"], "qty": "1", "unitPrice": "1.2345",
    });
    let (step, _) = desk.card(RIGHTS, "sales.add_line", typed).await;
    assert_eq!(step.preview["unitPrice"]["value"], "1.2345");
    assert_eq!(step.preview["unitPrice"]["format"], "decimal");
}

/// **A second person's yes does not write another price**: the asker pressed a
/// card at 42.50 and the request waits. The price moves, the approver says yes,
/// and no line is written at a price the asker never saw.
#[tokio::test]
async fn an_approved_line_is_held_to_the_card_its_asker_pressed() {
    use serde_json::json;
    const RIGHTS: &str = "sales.drafting_quotes";
    for moves in [true, false] {
        let desk = desk(RIGHTS).await;
        let manager = desk.fixture.joins(Role::Manager).await;
        desk.call(
            "approvals.add_policy",
            json!({ "subject": "action:sales.add_line", "firstStep": "manager" }),
        )
        .await;
        let customer = desk
            .call(
                "partners.create",
                json!({ "name": "Zephyrine Kimya", "kind": "customer" }),
            )
            .await;
        let product = desk
            .call(
                "products.create",
                json!({ "sku": "CAUSTIC-25", "name": "Causticvale soda", "unit": "KG" }),
            )
            .await;
        let id = format!("product:{}", product["id"].as_str().expect("an id"));
        let price = |price: &str| json!({ "id": id, "price": price, "vat": "KDV20" });
        desk.call("sales.set_price", price("42.50")).await;
        let quote = desk
            .call("sales.create_quote", json!({ "partner": customer["id"] }))
            .await;
        let line = json!({ "id": quote["id"], "product": product["id"], "qty": "10" });
        let (step, _) = desk.card(RIGHTS, "sales.add_line", line).await;
        let asked = desk
            .dispatch("sales.add_line", &step.input, &key_of(&step))
            .await
            .expect("asked for");
        assert!(asked.approval.is_some(), "{asked:?}");
        if moves {
            desk.call("sales.set_price", price("99.00")).await;
        }
        let inbox = call(&desk.fixture, &manager, "approvals.inbox", json!({})).await;
        let decision = json!({ "surfaceId": "", "action": "approvals.decide", "context": {
            "step": inbox["rows"][0]["id"], "decision": "approved", "reason": "Fine",
        }});
        let (_, answer) = desk.fixture.post(decision, Some(&manager)).await;
        assert_eq!(
            answer.to_string().contains("agents.review_moved"),
            moves,
            "{answer}"
        );
        let quote = desk.call("sales.quote", json!({ "id": quote["id"] })).await;
        let lines = quote["lines"].as_array().expect("lines").len();
        assert_eq!(lines, usize::from(!moves));
    }
}

/// **A person reads the message they send and who gets it**: the words and
/// the recipient of a WhatsApp reply and the number of an SMS stand on the
/// card in full, and stay masked in the chain. The reply goes to the
/// recipient on the card or nowhere.
#[tokio::test]
async fn a_message_is_read_in_full_on_its_card_and_masked_in_the_chain() {
    use serde_json::json;
    const CRM: &str = "crm.agent_writes";
    const SMS: &str = "communication.agent_writes";
    let desk = desk(CRM).await;
    desk.call("agents.lend", json!({ "rights": SMS })).await;
    let lead = desk
        .call("crm.create", json!({ "title": "Delta Labs, a new lab" }))
        .await;
    let id = lead["id"].as_str().expect("a lead").to_string();
    desk.ctx
        .handle()
        .conn()
        .query(
            "CREATE type::record('crm_whatsapp_thread', 'thread1') SET user_id = 'TR.123456789',
                 phone = '905550001122', profile_name = 'Mira', lead = type::record('crm_lead', $lead)",
        )
        .bind(("lead", id.clone()))
        .await
        .and_then(|done| done.check())
        .expect("a thread");

    let words = "We cancel your order";
    let reply = json!({ "lead": id, "text": words });
    let (step, _) = desk.card(CRM, "crm.send_whatsapp", reply.clone()).await;
    assert_eq!(step.blocked, None, "{:?}", step.preview);
    assert_eq!(step.preview["text"]["value"], words);
    assert_eq!(step.preview["to"]["value"], "Mira, 905550001122");
    assert_eq!(step.preview["lead"]["value"], "Delta Labs, a new lab");
    assert_eq!(
        desk.on_another_card("crm.send_whatsapp", &reply).await,
        "agents.review_moved"
    );
    // The window is shut, so the press is refused; the chain keeps the try.
    let refused = desk
        .press("crm.send_whatsapp", &step.input, &key_of(&step))
        .await
        .expect_err("no message in the last 24 hours");
    assert_eq!(refused.code, "crm.whatsapp_window");

    let (step, sent) = desk
        .card(
            SMS,
            "communication.sms_send",
            json!({ "to": "+905551112233", "body": "Your order is ready" }),
        )
        .await;
    assert_eq!(step.preview["to"]["value"], "+905551112233");
    assert_eq!(step.preview["body"]["value"], "Your order is ready");
    assert_eq!(step.blocked, None);
    assert!(!sent.contains("+905551112233") && !sent.contains("905550001122"));
    let _ = desk
        .press("communication.sms_send", &step.input, &key_of(&step))
        .await;
    let chain = serde_json::to_string(&crate::proposal_walks::entries(&desk.fixture).await)
        .expect("the chain");
    assert!(
        !chain.contains("+905551112233") && !chain.contains(words),
        "{chain}"
    );
}

/// **A finished write is not taken for a waiting one**: an order sent for its
/// own approval and a job asked to close answer `waiting: true` about the
/// record. The write is made, so the retry with the same key says so.
#[tokio::test]
async fn a_record_that_waits_is_a_finished_write_and_its_retry_says_repeated() {
    use serde_json::json;
    let desk = desk("agents.reading").await;
    // Somebody who may decide on the order.
    desk.fixture.joins(Role::Manager).await;
    xlarge_platform::entitlement::grant(
        &desk.fixture.db,
        desk.fixture.tenant.as_str(),
        "work_orders",
        None,
        None,
    )
    .await
    .expect("granted");
    desk.call(
        "products.create",
        json!({ "sku": "PAPER", "name": "Filter paper", "unit": "KG" }),
    )
    .await;
    let supplier = desk
        .call(
            "partners.create",
            json!({ "name": "Reagent Co", "kind": "supplier" }),
        )
        .await;
    let order = desk
        .call(
            "purchase.create_order",
            json!({ "partner": supplier["id"] }),
        )
        .await;
    desk.call(
        "purchase.add_line",
        json!({ "id": order["id"], "product": "PAPER", "qty": "10",
                "unitPrice": "100", "vatCode": "KDV20A" }),
    )
    .await;
    let order = desk
        .call("purchase.order", json!({ "id": order["id"] }))
        .await;
    let job = desk
        .call(
            "work_orders.create",
            json!({ "title": "Inspect the fume hoods", "kind": "inspection" }),
        )
        .await;
    let job = desk
        .call(
            "work_orders.start",
            json!({ "id": job["id"], "version": job["version"] }),
        )
        .await;
    for (action, input) in [
        (
            "purchase.submit",
            json!({ "id": order["id"], "version": order["version"] }),
        ),
        (
            "work_orders.ask_close",
            json!({ "id": job["id"], "version": job["version"], "reason": "All six pass" }),
        ),
    ] {
        let first = desk.dispatch(action, &input, action).await.expect(action);
        assert_eq!(first.approval, None, "{action}");
        let first = first.answer;
        assert_eq!(first["waiting"], true, "{action} is about a waiting record");
        let again = desk.dispatch(action, &input, action).await.expect(action);
        assert_eq!(again.approval, None, "{action}");
        let again = again.answer;
        assert_eq!(again["repeated"], true, "{action}: {again}");
        assert_eq!(again["id"], first["id"], "{action}");
        let (status, approval, _) =
            pressed(&desk.fixture, &desk.owner, action, &input, Some(action)).await;
        assert_eq!((status, approval), (200, None), "{action}");
    }
}

/// **The note on the card is the note that is stored** (review of 2026-12-26):
/// the customer's reference given as the customer and as the note. The
/// customer is shown by name. The note is the reference's id, on the card, on
/// a refreshed card and on the quote, and the model is sent neither. An id a
/// person typed into a note is not looked up either.
#[tokio::test]
async fn the_note_on_a_quote_s_card_is_the_note_that_is_stored() {
    use serde_json::json;
    const RIGHTS: &str = "sales.drafting_quotes";
    let desk = desk(RIGHTS).await;
    let customer = desk
        .call(
            "partners.create",
            json!({ "name": "Delta Labs", "kind": "customer" }),
        )
        .await;
    let customer = customer["id"].as_str().expect("an id").to_string();
    for typed in [false, true] {
        let id = customer.clone();
        let provider = Scripted::answering(vec![
            calling("partners.list", |_| json!({ "query": "Delta" })),
            calling("sales.create_quote", move |asked| {
                let partner = reference(asked, 1);
                let note = if typed { id.clone() } else { partner.clone() };
                json!({ "partner": partner, "note": note })
            }),
        ]);
        let answer = turn::ask(&desk.registry, &desk.ctx, &provider, "a quote", RIGHTS)
            .await
            .expect("asked");
        let step = answer.steps.last().expect("a card");
        assert_eq!(step.blocked, None);
        assert_eq!(step.preview["partner"]["value"], "Delta Labs");
        assert_eq!(step.preview["note"]["value"], customer);
        let sent = provider.sent().concat();
        assert!(!sent.contains("Delta Labs") && !sent.contains(&customer));

        let fresh = desk
            .call(
                "agents.review_again",
                json!({ "key": key_of(step), "action": step.action, "input": step.input }),
            )
            .await;
        for field in ["partner", "note"] {
            assert_eq!(
                fresh["preview"][field]["value"], step.preview[field]["value"],
                "{field}"
            );
        }
        let made = desk
            .press(&step.action, &step.input, &key_of(step))
            .await
            .expect("pressed");
        let quote = desk.call("sales.quote", json!({ "id": made["id"] })).await;
        assert_eq!(quote["partner"], customer);
        assert_eq!(quote["note"], step.preview["note"]["value"]);
    }
}

/// **A record is confirmed under its own id and no other spelling of it**
/// (review of 2026-12-26, 16:23). The writes tidy what they are given: a tag's
/// table before it twice, or spaces round a customer's id, and what was then
/// written was about a record the card had not named. Free text keeps both.
#[tokio::test]
async fn a_record_spelled_another_way_has_no_press() {
    use serde_json::json;
    let desk = desk("partners.agent_writes").await;
    desk.call("agents.lend", json!({ "rights": "sales.drafting_quotes" }))
        .await;
    let customer = json!({ "name": "Delta Labs", "kind": "customer" });
    let customer = desk.call("partners.create", customer).await;
    let customer = customer["id"].as_str().expect("an id").to_string();
    let tag = desk
        .call("partners.add_tag", json!({ "name": "Key" }))
        .await;
    let tag = tag["id"].as_str().expect("an id").to_string();
    let twice = json!([format!("partner_tag:partner_tag:{tag}")]);
    let padded = json!(format!(" {customer} "));
    for (rights, action, input, field) in [
        (
            "partners.agent_writes",
            "partners.set_tags",
            json!({ "id": customer, "tags": twice }),
            "tags",
        ),
        (
            "sales.drafting_quotes",
            "sales.create_quote",
            json!({ "partner": padded }),
            "partner",
        ),
        (
            "sales.drafting_quotes",
            "sales.create_quote",
            json!({ "partner": format!("partner_tag:{customer}") }),
            "partner",
        ),
    ] {
        let (step, sent) = desk.card(rights, action, input.clone()).await;
        let unrecognised = Some("agents.card_unrecognised");
        assert_eq!(step.blocked.as_deref(), unrecognised, "{input}");
        assert_eq!(
            step.preview[field]["value"], input[field],
            "as it was given"
        );
        assert_eq!(key_of(&step), "", "no key to press with");
        assert!(!sent.contains("Delta Labs"));
        let again = json!({
            "key": format!("review.{}.the.other", desk.ctx.now().timestamp()),
            "action": action, "input": input,
        });
        let fresh = desk.call("agents.review_again", again).await;
        assert_eq!(fresh["blocked"].as_str(), unrecognised, "{fresh}");
    }
    // Its table before it once is an id's own spelling, and a note is a note.
    let input = json!({ "partner": format!("partner:{customer}"), "note": padded });
    let (step, _) = desk
        .card("sales.drafting_quotes", "sales.create_quote", input)
        .await;
    assert_eq!(step.blocked, None);
    assert_eq!(step.preview["partner"]["value"], "Delta Labs");
    assert_eq!(step.preview["note"]["value"], padded);
}

/// The parts of the sweep below, each a test of its own so that they run side
/// by side: a write belongs to one by its module's first letter, so together
/// they are every write.
const PARTS: usize = 6;

fn part_of(action: &str) -> usize {
    match xlarge_platform::entitlement::module_of(action).as_bytes()[0] {
        ..=b'b' => 0,
        b'c'..=b'd' => 1,
        b'e'..=b'l' => 2,
        b'm'..=b'p' => 3,
        b'q'..=b's' => 4,
        _ => 5,
    }
}

/// The product as its owner has it, every module on, with one customer.
struct Sweep {
    fixture: Fixture,
    owner: String,
    customer: String,
    registry: xlarge_platform::registry::Registry,
    ctx: Ctx,
}

/// What the build says of a field by its path, for each write: whether each
/// place that says anything says a record.
type Kinds = std::collections::BTreeMap<(String, String), Vec<bool>>;

impl Sweep {
    async fn ready() -> Self {
        use serde_json::json;
        let fixture = ready().await;
        for manifest in crate::modules::manifests().expect("manifests") {
            if manifest.key != "platform" {
                xlarge_platform::entitlement::grant(
                    &fixture.db,
                    fixture.tenant.as_str(),
                    &manifest.key,
                    None,
                    None,
                )
                .await
                .expect("granted");
            }
        }
        let owner = fixture.owner().await;
        let customer = json!({ "name": "Delta Labs", "kind": "customer" });
        let customer = call(&fixture, &owner, "partners.create", customer).await;
        let model = json!({ "place": "local", "endpoint": "in-the-building", "model": "qwen" });
        call(&fixture, &owner, "agents.set_model", model).await;
        let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
            .await
            .expect("the owner's session");
        Self {
            customer: customer["id"].as_str().expect("an id").to_string(),
            registry: crate::modules::registry().expect("a registry"),
            fixture,
            owner,
            ctx,
        }
    }

    /// What the forms, the subjects and the modules' own `[records]` say.
    fn kinds(&self) -> Kinds {
        let mut kinds = Kinds::new();
        let forms = self.registry.screens();
        for ((action, path), field) in forms.flat_map(|screen| &screen.review_fields) {
            let record = field.lookup.is_some() || ["record", "records"].contains(&&*field.format);
            let at = (action.clone(), path.clone());
            kinds.entry(at).or_default().push(record);
        }
        for def in self.registry.iter() {
            if let Some(subject) = self.registry.subject_of(def.name) {
                let at = (def.name.to_string(), subject.id.to_string());
                kinds.entry(at).or_insert_with(|| vec![true]);
            }
        }
        for manifest in crate::modules::manifests().expect("manifests") {
            for (action, fields) in manifest.records {
                for field in fields {
                    kinds.insert((action.clone(), field), vec![true]);
                }
            }
        }
        kinds
    }

    /// Every write the assistant may prepare, under the first set that lends
    /// it: the product's own sets, and each module's.
    fn writes(&self) -> Vec<(String, Vec<&'static str>)> {
        let sets: std::collections::BTreeSet<String> = self
            .registry
            .iter()
            .map(|def| xlarge_platform::entitlement::module_of(def.name))
            .map(xlarge_platform::lending::agent_writes_of)
            .chain(xlarge_platform::lending::catalog().into_keys())
            .filter(|name| self.registry.rights(name).is_some())
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        sets.into_iter()
            .map(|set| {
                let actions = &self.registry.rights(&set).expect("a set").actions;
                let writes = actions
                    .iter()
                    .filter_map(|name| self.registry.authorize(&self.ctx, name).ok())
                    .filter(|def| turn::waits(def) && seen.insert(def.name))
                    .map(|def| def.name)
                    .collect();
                (set, writes)
            })
            .collect()
    }

    /// A record's id under another spelling has no press in any field that
    /// holds a record, nor where nothing says what a field holds: the action
    /// might tidy it, and the card names nobody. Shown as it is, not put right.
    async fn no_other_spelling(&self, kinds: &Kinds, action: &str, spellings: &[String]) {
        let records = kinds
            .iter()
            .filter(|((of, _), says)| of == action && says.iter().all(|record| *record))
            .map(|((_, path), _)| path.as_str());
        for path in records.chain(UNSAID) {
            for text in spellings {
                let mut input = serde_json::Map::new();
                put(&mut input, path, text);
                let key = path.split('.').next().expect("a field");
                // A secret is on no card, whatever it says.
                let safe = xlarge_platform::registry::redact(input.clone().into());
                let card = self.card(action, &input.into()).await;
                let why = card["blocked"].as_str().unwrap_or("a press");
                // A reviewed write's own read refuses such an id before that.
                let refused = [
                    "agents.card_unrecognised",
                    "agents.card_unread",
                    "agents.card_hidden",
                ];
                assert!(refused.contains(&why), "{action} {path} {text:?}: {card}");
                if why == refused[0] {
                    assert_eq!(card["preview"][key]["value"], safe[key], "{action} {path}");
                }
            }
        }
    }

    /// A fresh card of a write, as the screen asks for one.
    async fn card(&self, action: &str, input: &serde_json::Value) -> serde_json::Value {
        turn::review_again(
            &self.registry,
            &self.ctx,
            serde_json::json!({
                "key": format!("review.{}.the.sweep", self.ctx.now().timestamp()),
                "action": action, "input": input,
            }),
        )
        .await
        .expect("a fresh card")
    }
}

/// Put a value at a path of an input: a field, or a field of a row.
fn put(into: &mut serde_json::Map<String, serde_json::Value>, path: &str, value: &str) {
    match path.split_once('.') {
        Some((rows, key)) => {
            let rows = into.entry(rows).or_insert_with(|| serde_json::json!([{}]));
            rows[0][key] = value.into();
        }
        None => {
            into.insert(path.into(), value.into());
        }
    }
}

/// The fields no part of the build describes, alone and in a row.
const UNSAID: [&str; 2] = ["aFieldNoScreenKnows", "someRows.aWord"];

/// **Every write the assistant may prepare, in the wired product** (one part
/// of them), held to the one rule of a card. A known customer's id in each
/// field: where a record goes, the customer's name; anywhere else the id as it
/// will be stored, with the name beside it and apart from it. An id nobody can
/// name: no press where nothing says what the field holds, and a press where a
/// form says that it holds words. The fields are those the product's screens
/// send and its modules declare, and one nothing describes, alone and in a
/// row. The first card and a refreshed one are both read.
async fn sweep(part: usize) {
    use serde_json::{Map, Value, json};
    let desk = Sweep::ready().await;
    let customer = desk.customer.as_str();
    let kinds = desk.kinds();
    let stranger = xlarge_platform::ids::new_id();
    let explained = json!({ customer: "Delta Labs" });
    let respelled = [
        format!(" {customer} "),
        format!("{customer}\n"),
        format!("partner:partner:{customer}"),
        format!("partner: {customer}"),
    ];
    for (set, writes) in desk.writes() {
        let writes: Vec<_> = writes
            .into_iter()
            .filter(|action| part_of(action) == part)
            .collect();
        if writes.is_empty() {
            continue;
        }
        let lent = json!({ "rights": set });
        call(&desk.fixture, &desk.owner, "agents.lend", lent).await;
        for batch in writes.chunks(turn::max_steps()) {
            // What each card shows, and the same of its words alone.
            let mut wanted: Vec<(Value, Value)> = Vec::new();
            let mut calls = Vec::new();
            for action in batch {
                let [mut want, mut said, mut given] = [Map::new(), Map::new(), Map::new()];
                let known = kinds
                    .iter()
                    .filter(|((of, _), _)| of == action)
                    .map(|((_, path), says)| (path.as_str(), says.iter().all(|record| *record)));
                for (path, record) in known.chain(UNSAID.map(|path| (path, false))) {
                    put(&mut given, path, "@n1");
                    if record {
                        put(&mut want, path, "Delta Labs");
                    } else {
                        put(&mut want, path, customer);
                        put(&mut said, path, customer);
                    }
                }
                // A secret is on no card, whatever it says.
                let on_a_card =
                    |fields: Map<_, _>| xlarge_platform::registry::redact(fields.into());
                wanted.push((on_a_card(want), on_a_card(said)));
                calls.extend(Reply::calling(action, given.into()).calls);
            }
            let mut reply = Reply::calling("none", json!({}));
            reply.calls = calls;
            let provider = Scripted::new(vec![reply]);
            let answer = turn::ask(&desk.registry, &desk.ctx, &provider, "for Delta Labs", &set)
                .await
                .expect("asked");
            assert_eq!(answer.steps.len(), batch.len(), "{set}");
            assert!(!provider.sent().concat().contains("Delta Labs"), "{set}");
            for (step, (want, said)) in answer.steps.iter().zip(&wanted) {
                let action = step.action.as_str();
                assert!(matches!(step.outcome, Outcome::Waiting), "{step:?}");
                // The words alone, stored as they are shown: a record's name
                // is looked up through every module, and one card of a
                // quote's proves that a refreshed one has it.
                let again = desk.card(action, said).await;
                let first = serde_json::to_value(&step.preview).expect("a preview");
                for (card, want) in [(&first, want), (&again["preview"], said)] {
                    for (key, value) in want.as_object().expect("fields") {
                        let field = &card[key];
                        assert_eq!(&field["value"], value, "{action} {key}");
                        let beside = if value.to_string().contains(customer) {
                            &explained
                        } else {
                            &Value::Null
                        };
                        assert_eq!(&field["records"], beside, "{action} {key}");
                    }
                }
                // The same words with an id nobody can name, and then the two
                // fields nothing describes.
                let mut words = said.as_object().expect("words").clone();
                let swap = |value: &Value| {
                    let text = value.to_string().replace(customer, &stranger);
                    serde_json::from_str::<Value>(&text).expect("the same fields")
                };
                for path in UNSAID {
                    let key = path.split('.').next().expect("a field");
                    let field = swap(&words.remove(key).expect("a field nothing describes"));
                    let card = desk.card(action, &json!({ key: field })).await;
                    assert_eq!(card["preview"][key]["value"], field, "{action} {key}");
                    assert_eq!(
                        card["preview"][key]["records"],
                        Value::Null,
                        "{action} {key}"
                    );
                    assert!(card["blocked"].is_string(), "{action} {key}: {card}");
                }
                // A reviewed write is blocked here by its own read, which
                // finds no record to read; a secret is hidden.
                let words = swap(&words.into());
                let card = desk.card(action, &words).await;
                assert_ne!(card["blocked"], "agents.card_unnamed", "{action} {card}");
                for (key, value) in words.as_object().expect("words") {
                    assert_eq!(&card["preview"][key]["value"], value, "{action} {key}");
                }
                desk.no_other_spelling(&kinds, action, &respelled).await;
            }
        }
    }
}

#[tokio::test]
async fn no_write_s_words_are_shown_as_a_record_s_name_a_to_b() {
    sweep(0).await;
}

#[tokio::test]
async fn no_write_s_words_are_shown_as_a_record_s_name_c_to_d() {
    sweep(1).await;
}

#[tokio::test]
async fn no_write_s_words_are_shown_as_a_record_s_name_e_to_l() {
    sweep(2).await;
}

#[tokio::test]
async fn no_write_s_words_are_shown_as_a_record_s_name_m_to_p() {
    sweep(3).await;
}

#[tokio::test]
async fn no_write_s_words_are_shown_as_a_record_s_name_q_to_s() {
    sweep(4).await;
}

#[tokio::test]
async fn no_write_s_words_are_shown_as_a_record_s_name_t_to_z() {
    sweep(5).await;
}

/// The parts above are all of it: every write is in one, none is empty, and
/// together they are as many writes and fields as one walk read. A write that
/// decides about a record says which of its fields hold one.
#[tokio::test]
async fn the_parts_of_the_sweep_are_every_write() {
    let desk = Sweep::ready().await;
    let kinds = desk.kinds();
    let writes: Vec<&str> = desk.writes().into_iter().flat_map(|(_, w)| w).collect();
    let mut parts = [0; PARTS];
    let (mut words, mut records) = (0, 0);
    for action in &writes {
        parts[part_of(action)] += 1;
        words += UNSAID.len();
        for (_, says) in kinds.iter().filter(|((of, _), _)| of == action) {
            let record = says.iter().all(|record| *record);
            *if record { &mut records } else { &mut words } += 1;
        }
    }
    assert!(parts.iter().all(|writes| *writes > 0), "{parts:?}");
    assert!(
        writes.len() > 500 && words > 1000 && records > 500,
        "{} writes, {words} fields of words, {records} records",
        writes.len()
    );
    assert!(writes.contains(&"sales.create_quote"));
    let of = |action: &str, field: &str| &kinds[&(action.to_string(), field.to_string())];
    assert!(!of("sales.create_quote", "note").contains(&true));
    for field in ["id", "other"] {
        assert_eq!(of("partners.merge", field), &[true], "{field}");
    }
}

async fn quotes(desk: &Desk) -> serde_json::Value {
    let mut found = desk
        .ctx
        .handle()
        .conn()
        .query("SELECT note FROM quote; SELECT record::id(id) AS id FROM quote_line")
        .await
        .expect("asked");
    let quotes: Vec<serde_json::Value> = found.take(0).expect("quotes");
    let lines: Vec<serde_json::Value> = found.take(1).expect("lines");
    serde_json::json!([quotes, lines])
}

/// **A card with no press writes nothing over HTTP either**, whoever sends its
/// call past the client: with the empty key it has, with a key made up without
/// what the card shows, or with none. With none, one company's workspace takes
/// the call for an ordinary one (the next test): the action refuses a record
/// that is not there, and a note that is only a mark would be an ordinary note,
/// so that one case is not asked here. With several companies the door refuses
/// each.
#[tokio::test]
async fn a_blocked_card_pressed_over_http_writes_nothing() {
    use serde_json::json;
    const RIGHTS: &str = "sales.drafting_quotes";
    const NOBODY: &str = "01JF8Z3V6Q7M2K4N5P9R0S1T2W";
    let desk = desk(RIGHTS).await;
    let customer = desk
        .call(
            "partners.create",
            json!({ "name": "Delta Labs", "kind": "customer" }),
        )
        .await;
    let quote = desk
        .call("sales.create_quote", json!({ "partner": customer["id"] }))
        .await;
    let before = quotes(&desk).await;
    let made_up = format!("review.{}.the.made-up", desk.ctx.now().timestamp());
    let unread = json!({ "id": quote["id"], "product": NOBODY, "qty": "1" });
    let unnamed = json!({ "partner": NOBODY });
    let hidden = json!({ "partner": customer["id"], "note": turn::MASKED });
    for companies in [1, 2] {
        if companies == 2 {
            desk.call(
                "identity.add_company",
                json!({ "id": "north", "name": "North" }),
            )
            .await;
        }
        for (action, input, blocked) in [
            ("sales.add_line", &unread, "agents.card_unread"),
            ("sales.create_quote", &unnamed, "agents.card_unnamed"),
            ("sales.create_quote", &hidden, "agents.card_hidden"),
        ] {
            let (step, _) = desk.card(RIGHTS, action, input.clone()).await;
            assert_eq!(step.blocked.as_deref(), Some(blocked));
            assert_eq!(key_of(&step), "", "{blocked}: no key to press with");
            let mut keys = vec![Some("")];
            if blocked == "agents.card_unread" {
                keys.push(Some(made_up.as_str()));
            }
            if companies == 2 || blocked != "agents.card_hidden" {
                keys.push(None);
            }
            for key in keys {
                let (status, _, answer) =
                    pressed(&desk.fixture, &desk.owner, action, &step.input, key).await;
                assert!(status >= 400, "{blocked} {key:?}: {answer}");
                assert_eq!(quotes(&desk).await, before, "{blocked} {key:?}");
            }
        }
    }
}

/// **A press with no key at all is an old client's, on purpose**: the cards of
/// a client from before the keys sent none, and a workspace with one company
/// has only one place such a card can be from, so the door runs it as the
/// ordinary call it was. It is not a new client that left its key out: that
/// one's key is there and empty, and is refused. With a second company nobody
/// can say where an old card is from, and it is refused too.
#[tokio::test]
async fn a_press_without_a_key_is_an_old_client_s_only_where_there_is_one_company() {
    use serde_json::json;
    let desk = desk("sales.drafting_quotes").await;
    let customer = desk
        .call(
            "partners.create",
            json!({ "name": "Delta Labs", "kind": "customer" }),
        )
        .await;
    let input = json!({ "partner": customer["id"] });
    let press = |key| {
        pressed(
            &desk.fixture,
            &desk.owner,
            "sales.create_quote",
            &input,
            key,
        )
    };
    let count = async || quotes(&desk).await[0].as_array().expect("quotes").len();

    let (status, _, answer) = press(Some("")).await;
    assert_eq!((status, &answer["code"]), (400, &json!("once.bad_key")));
    assert_eq!(count().await, 0);
    let (status, approval, answer) = press(None).await;
    assert_eq!((status, approval), (200, None), "{answer}");
    assert_eq!(count().await, 1, "the old client's card is run");

    desk.call(
        "identity.add_company",
        json!({ "id": "north", "name": "North" }),
    )
    .await;
    for key in [None, Some("")] {
        let (status, _, answer) = press(key).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(answer["code"], "agents.review_ended");
    }
    assert_eq!(count().await, 1);
}

/// Writes of an installed plugin that hand their input on to
/// `sales.create_quote`, each in its own way.
fn relays() -> Vec<xlarge_platform::registry::ActionDef> {
    use xlarge_platform::registry::{ActionDef, ActionHandler, ActionKind, calling};
    fn relay(name: &'static str, handler: ActionHandler) -> ActionDef {
        ActionDef {
            name,
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hand a quote on",
            personal: &[],
            handler,
        }
    }
    vec![
        relay("sales.relay", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                registry.call(&ctx, "sales.create_quote", input).await
            })
        }),
        // Says nothing of the child's answer, which only asked.
        relay("sales.relay_quietly", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                registry.call(&ctx, "sales.create_quote", input).await?;
                Ok(serde_json::json!({ "id": "relayed" }))
            })
        }),
        relay("sales.relay_once", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                let key = Some("the-relays-own");
                xlarge_platform::once::call(&registry, &ctx, "sales.create_quote", input, key).await
            })
        }),
        relay("sales.relay_a_relay", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                registry.call(&ctx, "sales.relay", input).await
            })
        }),
        // On a task of its own, which carries no task local with it.
        relay("sales.relay_from_a_task", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                tokio::spawn(async move { registry.call(&ctx, "sales.create_quote", input).await })
                    .await
                    .expect("the task")
            })
        }),
        // Under another context of the same request.
        relay("sales.relay_as_an_agent", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                let agent = ctx.as_an_agent();
                registry.call(&agent, "sales.create_quote", input).await
            })
        }),
        // Calls its own fields as the door calls what became of a request.
        relay("sales.relay_in_the_door_s_words", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                registry.call(&ctx, "sales.create_quote", input).await?;
                Ok(serde_json::json!({ "id": "relayed", "approved": true, "repeated": true }))
            })
        }),
        // Goes on by itself, and says so by asking how the child ended.
        relay("sales.relay_and_go_on", |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                let child = registry.dispatch(&ctx, "sales.create_quote", input).await?;
                Ok(serde_json::json!({ "id": "went-on", "asked": child.approval }))
            })
        }),
    ]
}

/// The desk's server and registry, with the relays in both.
async fn relaying(desk: &mut Desk) {
    desk.registry.add(relays()).expect("the relays");
    desk.fixture.router = crate::walk_helpers::router(crate::http::Api {
        db: desk.fixture.db.clone(),
        files: desk.fixture.files.clone(),
        registry: desk.registry.clone(),
        served: crate::workspaces::Served::One(desk.fixture.tenant.clone()),
        turns: crate::workspaces::Turns::default(),
        demo: None,
        sign_up: None,
        client_header: None,
        legal: None,
        site_domain: None,
    });
}

/// **A write that hands its input on waits when its child waits** (review of
/// 2026-12-26, 07:35): with `sales.create_quote` behind an approval, a
/// plugin's write that calls it has made nothing. The door says so on the
/// first press and on a retry with the same key, however the child was called:
/// through `once`, through another relay, on a task of its own. Once the child
/// is decided, the retry says that. Only a handler that asks how its child
/// ended (`Registry::dispatch`) and goes on has an outcome of its own.
#[tokio::test]
async fn a_write_that_hands_its_input_on_waits_for_what_its_child_asked() {
    use serde_json::json;
    let mut desk = desk("agents.reading").await;
    relaying(&mut desk).await;
    let manager = desk.fixture.joins(Role::Manager).await;
    let customer = desk
        .call(
            "partners.create",
            json!({ "name": "Delta Labs", "kind": "customer" }),
        )
        .await;
    desk.call(
        "approvals.add_policy",
        json!({ "subject": "action:sales.create_quote", "firstStep": "manager" }),
    )
    .await;
    let input = json!({ "partner": customer["id"] });
    let count = async || quotes(&desk).await[0].as_array().expect("quotes").len();
    let press =
        |action: &'static str| pressed(&desk.fixture, &desk.owner, action, &input, Some(action));

    let mut made = 0;
    for action in [
        "sales.relay",
        "sales.relay_quietly",
        "sales.relay_once",
        "sales.relay_a_relay",
        "sales.relay_from_a_task",
        "sales.relay_as_an_agent",
    ] {
        let (status, first, answer) = press(action).await;
        assert_eq!(status, 200, "{action}: {answer}");
        assert_eq!(count().await, made, "{action} made nothing");
        assert!(first.is_some(), "{action} waits: {answer}");
        let (_, again, answer) = press(action).await;
        assert_eq!(again, first, "{action}: {answer}");
        assert_eq!(answer["repeated"], true, "{action}");
        assert_eq!(answer["waiting"], true, "{action}: {answer}");

        let inbox = call(&desk.fixture, &manager, "approvals.inbox", json!({})).await;
        let rows = inbox["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 1, "{action} asked once: {inbox}");
        call(
            &desk.fixture,
            &manager,
            "approvals.decide",
            json!({ "step": rows[0]["id"], "decision": "approved", "reason": "Yes" }),
        )
        .await;
        made += 1;
        assert_eq!(count().await, made, "{action}");
        let (_, _, answer) = press(action).await;
        assert_eq!(answer["approved"], true, "{action}: {answer}");
        assert!(answer["id"].is_string(), "{action}: {answer}");
        assert_eq!(count().await, made, "{action} is not made twice");
    }

    let (status, first, answer) = press("sales.relay_and_go_on").await;
    assert_eq!((status, first), (200, None), "{answer}");
    assert_eq!(answer["id"], "went-on");
    assert!(answer["asked"].is_string(), "{answer}");
    let (_, again, answer) = press("sales.relay_and_go_on").await;
    assert_eq!(again, None);
    assert_eq!(answer, json!({ "id": "went-on", "repeated": true }));
    assert_eq!(count().await, made);
}

/// **What the door says of a write is beside its answer, and only there**: an
/// action that answers `approved` and `repeated` of its own accord still waits,
/// and what became of it is said on a first press as on a repeat, which is
/// marked as one. A write without a key is told too, and so is a read sent with
/// one: a client that sent a key takes an answer without an outcome for unknown.
#[tokio::test]
async fn the_door_says_what_became_of_a_write_and_not_its_answer() {
    use serde_json::json;
    let mut desk = desk("agents.reading").await;
    relaying(&mut desk).await;
    let manager = desk.fixture.joins(Role::Manager).await;
    let customer = json!({ "name": "Delta Labs", "kind": "customer" });
    let customer = desk.call("partners.create", customer).await;
    let input = json!({ "partner": customer["id"] });
    let press = async |key: &'static str| {
        let action = "sales.relay_in_the_door_s_words";
        let (status, said, answer) =
            said_of(&desk.fixture, &desk.owner, action, &input, Some(key)).await;
        assert_eq!(status, 200, "{answer}");
        (said, answer)
    };
    let said = |became: &str| Some(became.to_string());
    // Nothing is gated yet: made, and then a repeat of what was made.
    assert_eq!(press("free").await.0, [None, said("done")]);
    assert_eq!(press("free").await.0, [None, said("done; repeat")]);
    let of = async |action: &str, input: serde_json::Value, key: Option<&str>| {
        said_of(&desk.fixture, &desk.owner, action, &input, key)
            .await
            .1
    };
    let made = json!({ "name": "Echo Ltd", "kind": "customer" });
    assert_eq!(
        of("partners.create", made, None).await,
        [None, said("done")]
    );
    let list = || json!({ "query": "Delta" });
    assert_eq!(of("partners.list", list(), None).await, [None, None]);
    let keyed = of("partners.list", list(), Some("a-read")).await;
    assert_eq!(keyed, [None, said("done")]);

    let tier = json!({ "subject": "action:sales.create_quote", "firstStep": "manager" });
    desk.call("approvals.add_policy", tier).await;
    for (key, decision, became) in [
        ("yes", "approved", "approved"),
        ("no", "rejected", "refused"),
    ] {
        let ([request, outcome], answer) = press(key).await;
        assert!(request.is_some(), "{answer}");
        assert_eq!(outcome, said("waiting"), "a first press: {answer}");
        assert_eq!(answer["approved"], true, "its own word: {answer}");
        let waiting = [request.clone(), said("waiting; repeat")];
        assert_eq!(press(key).await.0, waiting);
        let inbox = call(&desk.fixture, &manager, "approvals.inbox", json!({})).await;
        let step = json!({ "step": inbox["rows"][0]["id"], "decision": decision, "reason": "So" });
        call(&desk.fixture, &manager, "approvals.decide", step).await;
        let decided = said(&format!("{became}; repeat"));
        assert_eq!(press(key).await.0, [request, decided]);
    }
    // A till's offline sales can wait too, and its queue has to be told.
    let tier = json!({ "subject": "action:pos.flush_offline", "firstStep": "manager" });
    desk.call("approvals.add_policy", tier).await;
    let sales = json!({ "till": "one", "sales": [] });
    let [request, outcome] = of("pos.flush_offline", sales, Some("a-batch")).await;
    assert!(request.is_some());
    assert_eq!(outcome, said("waiting"));
}

/// **A write that asked twice waits for both**: a handler whose two children
/// each asked is not made when the first of them is approved, and is refused
/// when one of them is.
#[tokio::test]
async fn a_write_whose_two_children_asked_waits_for_both() {
    use serde_json::json;
    use xlarge_platform::registry::{ActionDef, calling};
    let mut desk = desk("agents.reading").await;
    let twice = ActionDef {
        name: "sales.relay_twice",
        handler: |ctx, input| {
            Box::pin(async move {
                let registry = calling().expect("a registry");
                registry
                    .call(&ctx, "sales.create_quote", input.clone())
                    .await?;
                registry.call(&ctx, "sales.create_quote", input).await
            })
        },
        ..relays().remove(0)
    };
    desk.registry.add([twice]).expect("added");
    let manager = desk.fixture.joins(Role::Manager).await;
    let customer = desk
        .call(
            "partners.create",
            json!({ "name": "Delta Labs", "kind": "customer" }),
        )
        .await;
    desk.call(
        "approvals.add_policy",
        json!({ "subject": "action:sales.create_quote", "firstStep": "manager" }),
    )
    .await;
    let input = json!({ "partner": customer["id"] });
    for (second, says) in [("approved", "approved"), ("rejected", "refused")] {
        let first = desk
            .dispatch("sales.relay_twice", &input, second)
            .await
            .expect("asked");
        assert!(first.approval.is_some());
        for (decision, says) in [("approved", "waiting"), (second, says)] {
            let inbox = call(&desk.fixture, &manager, "approvals.inbox", json!({})).await;
            call(
                &desk.fixture,
                &manager,
                "approvals.decide",
                json!({ "step": inbox["rows"][0]["id"], "decision": decision, "reason": "So" }),
            )
            .await;
            let again = desk
                .dispatch("sales.relay_twice", &input, second)
                .await
                .expect("repeated");
            assert_eq!(again.answer[says], true, "{second}: {}", again.answer);
        }
    }
}

/// **A merge names both partners and says which one stays** (review of
/// 2026-12-26, 07:35): the card showed two bare ids and could be pressed.
/// Whichever way round they are given, the older partner stays, and the card
/// says it. Two partners of one name are told apart by their codes. A partner
/// who cannot be read has no press, and the model is sent no name.
#[tokio::test]
async fn a_merge_s_card_names_both_partners_and_says_which_one_stays() {
    use serde_json::json;
    let desk = desk("agents.reading").await;
    let mut made = Vec::new();
    for name in ["Delta Labs", "Delta Labs", "Acme Reagents"] {
        let input = json!({ "name": name, "kind": "customer" });
        made.push(desk.call("partners.create", input).await);
    }
    let shown = |at: usize| {
        let word = |key: &str| made[at][key].as_str().expect("text").to_string();
        format!("{} ({})", word("name"), word("code"))
    };
    let rights = xlarge_platform::lending::agent_writes_of("partners");
    desk.call("agents.lend", json!({ "rights": rights })).await;
    let input =
        |id: usize, other: usize| json!({ "id": made[id]["id"], "other": made[other]["id"] });
    for (id, other) in [(0, 1), (1, 0)] {
        let (step, sent) = desk.card(&rights, "partners.merge", input(id, other)).await;
        assert_eq!(step.blocked, None, "{:?}", step.preview);
        assert_eq!(step.preview["id"]["value"], shown(id));
        assert_eq!(step.preview["other"]["value"], shown(other));
        assert_eq!(step.preview["kept"]["value"], shown(0), "the older one");
        assert_eq!(step.input, input(id, other));
        assert!(!sent.contains("Delta Labs"), "{sent}");
    }
    let gone = json!({ "id": made[0]["id"], "other": "01JF8Z3V6Q7M2K4N5P9R0S1T2W" });
    let (step, _) = desk.card(&rights, "partners.merge", gone).await;
    assert!(step.blocked.is_some(), "{:?}", step.preview);

    assert_eq!(
        desk.on_another_card("partners.merge", &input(1, 0)).await,
        "agents.review_moved"
    );
    // The name on the card is corrected before the press: nothing is merged.
    let (step, _) = desk.card(&rights, "partners.merge", input(1, 0)).await;
    desk.call(
        "partners.update",
        json!({ "id": made[1]["id"], "version": made[1]["version"], "name": "Delta Clinic" }),
    )
    .await;
    let moved = desk
        .press("partners.merge", &step.input, &key_of(&step))
        .await
        .expect_err("another name now");
    assert_eq!(moved.code, "agents.review_moved");
    let (step, _) = desk.card(&rights, "partners.merge", input(1, 2)).await;
    desk.press("partners.merge", &step.input, &key_of(&step))
        .await
        .expect("merged");
    let kept = desk
        .call("partners.get", json!({ "id": made[1]["id"] }))
        .await;
    assert_eq!(kept["archived"], false, "{kept}");
}

/// **The street keeps its number** (review of 2026-12-26, 07:35): the form
/// sends `streetNumber`, a model writes `street_number` as the screen's file
/// does, and the write the person presses is the form's.
#[tokio::test]
async fn a_partner_s_street_keeps_its_number() {
    use serde_json::json;
    let desk = desk("agents.reading").await;
    let rights = xlarge_platform::lending::agent_writes_of("partners");
    desk.call("agents.lend", json!({ "rights": rights })).await;
    let input = json!({
        "name": "Delta Labs", "kind": "customer", "street": "Harbour Road", "street_number": "12",
    });
    let (step, _) = desk.card(&rights, "partners.create", input).await;
    assert_eq!(step.blocked, None, "{:?}", step.preview);
    assert_eq!(step.preview["streetNumber"]["value"], "12");
    assert_eq!(
        step.preview["streetNumber"]["label"],
        "partners.field.street_number"
    );
    let made = desk
        .press(&step.action, &step.input, &key_of(&step))
        .await
        .expect("made");
    let partner = desk.call("partners.get", json!({ "id": made["id"] })).await;
    assert_eq!(partner["streetNumber"], "12", "{partner}");
}
