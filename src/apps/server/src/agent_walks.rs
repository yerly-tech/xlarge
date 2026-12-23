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
            assert_eq!(step.input["id"], made.as_deref().expect("quote"));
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
    let _scope = tracing::subscriber::set_default(subscriber);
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
