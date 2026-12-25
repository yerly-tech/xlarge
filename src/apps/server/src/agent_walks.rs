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
            once::call(
                &registry,
                &ctx,
                &step.action,
                step.input.clone(),
                Some(&resume.keys[0]),
            )
        };
        let status = json!({"action":step.action, "key":resume.keys[0]});
        let first = press().await.unwrap();
        assert_eq!(first["waiting"], true);
        assert_eq!(first["$approval"], first["request"]);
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
        assert_eq!(again["waiting"], true);
        assert_eq!(again["request"], first["request"]);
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
        xlarge_platform::once::call(&self.registry, &self.ctx, action, input.clone(), Some(key))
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
    assert_eq!(reviewed, ["crm.send_whatsapp", "sales.add_line"]);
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
            .press("sales.add_line", &step.input, &key_of(&step))
            .await
            .expect("asked for");
        assert!(asked["$approval"].is_string(), "{asked}");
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
        let first = desk.press(action, &input, action).await.expect(action);
        assert_eq!(first["waiting"], true, "{action} is about a waiting record");
        assert!(first.get("$approval").is_none(), "{action}");
        let again = desk.press(action, &input, action).await.expect(action);
        assert_eq!(again["repeated"], true, "{action}: {again}");
        assert_eq!(again["id"], first["id"], "{action}");
        assert!(again.get("$approval").is_none(), "{action}");
    }
}
