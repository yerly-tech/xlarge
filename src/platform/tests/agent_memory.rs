//! What the assistant keeps (spec 095): a person's conversations, theirs
//! alone, continued with their earlier words; the owner's instructions after
//! the product's own, every turn naming the version it ran under; what it
//! remembers of a person; erasure and the nightly sweep; and a draft, text
//! only, for whoever may save the field. Every test talks to the scripted
//! provider, and any call to the network fails the test.

use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;

use xlarge_platform::agents::memory::{self, Drafting};
use xlarge_platform::agents::provider::{Asked, Line, Provider, Reply, Said, Scripted};
use xlarge_platform::agents::{self, LocalModel, Settings, Shape};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::lending;
use xlarge_platform::manifest::LendsDecl;
use xlarge_platform::registry::{ActionDef, ActionKind, Registry};
use xlarge_platform::second_step::Key;
use xlarge_platform::tenant::{self, NewTenant};

type Future<T> = futures::future::BoxFuture<'static, Result<T>>;

const HELPER: &str = "book.helper";

fn book() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "book.get",
            permission: "book.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One person in the book",
            personal: &["name"],
            handler: |_, _| {
                Box::pin(async { Ok(serde_json::json!({ "id": "book:one", "name": "Mira" })) })
            },
        },
        ActionDef {
            name: "book.note",
            permission: "book.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write a note on a person in the book",
            personal: &[],
            handler: |_, _| Box::pin(async { Ok(serde_json::json!({ "id": "note:first" })) }),
        },
    ]
}

fn configured() {
    agents::configure(Settings {
        sealing: Some(Arc::new(Key::generate())),
        cloud_closed: false,
        local: vec![LocalModel {
            name: "in-the-building".into(),
            base_url: "http://ollama:11434/v1".into(),
            shape: Shape::Openai,
        }],
        company: None,
    });
    let resolve: egress::Resolve = Arc::new(|host: String| -> Future<Vec<std::net::IpAddr>> {
        panic!("a test resolved {host}: no test calls the network")
    });
    let send: egress::Deliver = Arc::new(|outgoing: egress::Outgoing| -> Future<egress::Answer> {
        panic!("a test called {}: no test calls the network", outgoing.url)
    });
    egress::stand_in_for_this_process(Egress::stand_in(resolve, send));
}

struct Ready {
    handle: Handle,
    owner: Ctx,
    operator: Ctx,
    staff: Ctx,
    registry: Registry,
}

async fn ready() -> Result<Ready> {
    configured();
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
    xlarge_platform::entitlement::grant(&db, "acme", "book", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    let files = Store::in_memory();
    let mut sessions = Vec::new();
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("operator@example.com", Role::Operator),
        ("staff@example.com", Role::Staff),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        let grant = identity::sign_in(&handle, email, "a long enough password").await?;
        sessions.push(Ctx::open(&db, &files, "acme", &grant.token).await?);
    }
    let staff = sessions.pop().expect("staff");
    let operator = sessions.pop().expect("an operator");
    let owner = sessions.pop().expect("an owner");
    let mut registry = Registry::new();
    registry.add(agents::definitions())?;
    registry.add(lending::definitions())?;
    registry.add(book())?;
    registry.lendable(
        "book",
        &[],
        &[LendsDecl {
            name: HELPER.into(),
            summary: "Read the book and write notes".into(),
            actions: vec!["book.get".into(), "book.note".into()],
            rate: 600,
            days: 30,
        }],
    )?;
    let ready = Ready {
        handle,
        owner,
        operator,
        staff,
        registry,
    };
    for person in [&ready.owner, &ready.operator, &ready.staff] {
        ready
            .registry
            .call(
                person,
                "agents.lend",
                serde_json::json!({ "rights": HELPER }),
            )
            .await?;
    }
    Ok(ready)
}

impl Ready {
    async fn with_a_model(&self) -> Result<()> {
        self.registry
            .call(
                &self.owner,
                "agents.set_model",
                serde_json::json!({ "place": "local", "endpoint": "in-the-building", "model": "qwen" }),
            )
            .await?;
        Ok(())
    }

    /// One ask of this person's, answered with these words: the
    /// conversation's id.
    async fn ask(
        &self,
        person: &Ctx,
        provider: &Scripted,
        words: &str,
        conversation: Option<&str>,
    ) -> Result<String> {
        let answered = memory::converse(
            &self.registry,
            person,
            provider,
            words,
            HELPER,
            conversation,
        )
        .await?;
        Ok(answered.conversation.expect("kept in a conversation"))
    }

    async fn count(&self, sql: &str) -> Result<i64> {
        let mut found = self
            .handle
            .conn()
            .query(format!("RETURN count({sql});"))
            .await
            .map_err(xlarge_platform::error::AppError::from)?;
        let counted: Option<i64> = found
            .take(0)
            .map_err(xlarge_platform::error::AppError::from)?;
        Ok(counted.unwrap_or(0))
    }
}

/// A line that keeps what the model was told first, and answers this.
fn keeping(said: &'static str, preamble: Arc<Mutex<String>>) -> Line {
    Box::new(move |asked: &Asked| {
        if let Ok(mut kept) = preamble.lock() {
            *kept = asked.preamble();
        }
        Reply::saying(said)
    })
}

#[tokio::test]
async fn a_persons_conversations_are_theirs_listed_newest_first_continued_and_deleted() -> Result<()>
{
    let ready = ready().await?;
    ready.with_a_model().await?;
    let provider = Scripted::new(vec![
        Reply::calling("book.get", serde_json::json!({ "id": "book:one" })),
        Reply::saying("The first answer"),
        Reply::saying("The second answer"),
        Reply::calling("book.nothing", serde_json::json!({})),
        Reply::saying("The first, continued"),
    ]);
    let first = ready
        .ask(
            &ready.staff,
            &provider,
            "Find Mira in the book\nand more",
            None,
        )
        .await?;
    let second = ready
        .ask(&ready.staff, &provider, "Write a note on Mira", None)
        .await?;
    assert_ne!(first, second);

    let listed = ready
        .registry
        .call(&ready.staff, "agents.conversations", serde_json::json!({}))
        .await?;
    let ids: Vec<&str> = listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, [second.as_str(), first.as_str()], "newest first");
    assert_eq!(listed["rows"][1]["title"], "Find Mira in the book");

    // Continued: its earlier words are sent first, then the new ask.
    let again = ready
        .ask(&ready.staff, &provider, "And her phone?", Some(&first))
        .await?;
    assert_eq!(again, first);
    let sent = provider.sent();
    let last = sent.last().expect("sent");
    let at = |text: &str| {
        last.find(text)
            .unwrap_or_else(|| panic!("{text} was not sent"))
    };
    assert!(at("Find Mira in the book") < at("The first answer"));
    assert!(at("The first answer") < at("And her phone?"));
    assert!(
        !last.contains("Write a note on Mira"),
        "another conversation's words"
    );

    let opened = ready
        .registry
        .call(
            &ready.staff,
            "agents.conversation",
            serde_json::json!({ "id": first }),
        )
        .await?;
    let turns: Vec<(&str, &str)> = opened["items"]
        .as_array()
        .expect("turns")
        .iter()
        .map(|turn| {
            (
                turn["speaker"].as_str().expect("speaker"),
                turn["words"].as_str().expect("words"),
            )
        })
        .collect();
    assert_eq!(
        turns,
        [
            ("person", "Find Mira in the book\nand more"),
            ("model", "The first answer"),
            ("person", "And her phone?"),
            ("model", "The first, continued"),
        ]
    );
    // The steps by action and outcome, never what a tool answered.
    assert_eq!(
        opened["items"][1]["steps"],
        serde_json::json!([{ "action": "book.get", "outcome": "done", "code": null, "kind": null, "record": null }])
    );
    assert_eq!(opened["items"][3]["steps"][0]["outcome"], "refused");
    assert!(
        !opened.to_string().contains("Mira\""),
        "no value a tool answered"
    );
    let listed = ready
        .registry
        .call(&ready.staff, "agents.conversations", serde_json::json!({}))
        .await?;
    assert_eq!(listed["rows"][0]["id"], first.as_str(), "spoken in last");

    // Another person, an owner too, sees neither, reads neither, continues
    // neither, deletes neither.
    for other in [&ready.operator, &ready.owner] {
        let theirs = ready
            .registry
            .call(other, "agents.conversations", serde_json::json!({}))
            .await?;
        assert_eq!(theirs["rows"], serde_json::json!([]));
        for (action, code) in [
            ("agents.conversation", "agents.no_such_conversation"),
            ("agents.forget_conversation", "agents.no_such_conversation"),
        ] {
            let refused = ready
                .registry
                .call(other, action, serde_json::json!({ "id": first }))
                .await
                .expect_err(action);
            assert_eq!(refused.code, code, "{action}");
        }
        let calls = provider.sent().len();
        let refused = memory::converse(
            &ready.registry,
            other,
            &provider,
            "Go on",
            HELPER,
            Some(&first),
        )
        .await
        .expect_err("not theirs");
        assert_eq!(refused.code, "agents.no_such_conversation");
        assert_eq!(provider.sent().len(), calls, "the model was not called");
    }

    ready
        .registry
        .call(
            &ready.staff,
            "agents.forget_conversation",
            serde_json::json!({ "id": first }),
        )
        .await?;
    let listed = ready
        .registry
        .call(&ready.staff, "agents.conversations", serde_json::json!({}))
        .await?;
    assert_eq!(listed["rows"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        ready
            .count(&format!(
                "SELECT VALUE id FROM agent_turn WHERE conversation = agent_conversation:`{first}`"
            ))
            .await?,
        0,
        "its turns went with it"
    );
    Ok(())
}

/// Answers only once every question it was made for has reached the model, so
/// two asks are in flight at the same moment however the machine is loaded.
struct Together {
    met: tokio::sync::Barrier,
}

impl Provider for Together {
    fn reply<'a>(&'a self, asked: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
        Box::pin(async move {
            self.met.wait().await;
            let words = match asked.said.last() {
                Some(Said::Person { words }) => words.as_str(),
                other => panic!("not a question: {other:?}"),
            };
            Ok(Reply::saying(&format!("answer to {words}")))
        })
    }
}

/// **Two questions at once in one conversation are both answered and both
/// kept**, each beside its own answer: the second to finish does not lose what
/// the model was already paid to say.
#[tokio::test]
async fn two_questions_at_once_in_one_conversation_are_both_kept() -> Result<()> {
    let ready = ready().await?;
    ready.with_a_model().await?;
    let first = ready
        .ask(
            &ready.staff,
            &Scripted::new(vec![Reply::saying("started")]),
            "start",
            None,
        )
        .await?;
    let provider = Together {
        met: tokio::sync::Barrier::new(2),
    };
    let ask = |words: &'static str| {
        memory::converse(
            &ready.registry,
            &ready.staff,
            &provider,
            words,
            HELPER,
            Some(&first),
        )
    };
    let (left, right) = tokio::join!(ask("left"), ask("right"));
    assert_eq!(left?.words.as_deref(), Some("answer to left"));
    assert_eq!(right?.words.as_deref(), Some("answer to right"));

    let opened = memory::opened(&ready.handle, ready.staff.actor(), &first).await?;
    let turns: Vec<(&str, &str)> = opened
        .turns
        .iter()
        .map(|turn| (turn.speaker.as_str(), turn.words.as_str()))
        .collect();
    assert_eq!(turns.len(), 6, "{turns:?}");
    assert_eq!(turns[..2], [("person", "start"), ("model", "started")]);
    let mut asked = Vec::new();
    for pair in turns[2..].chunks(2) {
        assert_eq!((pair[0].0, pair[1].0), ("person", "model"), "{turns:?}");
        assert_eq!(pair[1].1, format!("answer to {}", pair[0].1), "{turns:?}");
        asked.push(pair[0].1);
    }
    asked.sort_unstable();
    assert_eq!(asked, ["left", "right"]);
    assert!(
        opened.turns.windows(2).all(|two| two[0].at < two[1].at),
        "each turn has its own moment"
    );
    Ok(())
}

/// A question that lands while a review is being continued ends the review,
/// and says so: the conversation is still there.
#[tokio::test]
async fn a_question_beside_a_continued_review_ends_it_in_words() -> Result<()> {
    let ready = ready().await?;
    ready.with_a_model().await?;
    let prepared = memory::converse(
        &ready.registry,
        &ready.operator,
        &Scripted::new(vec![Reply::calling(
            "book.note",
            serde_json::json!({ "text": "one" }),
        )]),
        "a note",
        HELPER,
        None,
    )
    .await?;
    let review = prepared.resume.expect("a card");
    xlarge_platform::once::call(
        &ready.registry,
        &ready.operator,
        "book.note",
        prepared.steps[0].input.clone(),
        Some(&review.keys[0]),
    )
    .await?;

    let reached = tokio::sync::Notify::new();
    let asked = tokio::sync::Notify::new();
    struct Held<'n>(&'n tokio::sync::Notify, &'n tokio::sync::Notify);
    impl Provider for Held<'_> {
        fn reply<'a>(&'a self, _: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
            Box::pin(async move {
                self.0.notify_one();
                self.1.notified().await;
                Ok(Reply::saying("continued"))
            })
        }
    }
    let held = Held(&reached, &asked);
    let continued = memory::resume(&ready.registry, &ready.operator, &held, &review);
    let between = async {
        reached.notified().await;
        let provider = Scripted::new(vec![Reply::saying("in between")]);
        let answered = ready
            .ask(
                &ready.operator,
                &provider,
                "something else",
                Some(&review.conversation),
            )
            .await;
        asked.notify_one();
        answered
    };
    let (continued, between) = tokio::join!(continued, between);
    between?;
    assert_eq!(
        continued.expect_err("overtaken").code,
        "agents.review_ended"
    );
    let opened =
        memory::opened(&ready.handle, ready.operator.actor(), &review.conversation).await?;
    assert_eq!(opened.turns.len(), 4);
    Ok(())
}

#[tokio::test]
async fn the_owners_instructions_reach_the_model_after_the_products_and_a_turn_names_its_version()
-> Result<()> {
    let ready = ready().await?;
    ready.with_a_model().await?;
    let set = |text: &str, version: i64| {
        ready.registry.call(
            &ready.owner,
            "agents.set_instructions",
            serde_json::json!({ "text": text, "version": version }),
        )
    };
    let shown = set("We sell tea.", 0).await?;
    assert_eq!(shown["version"], 1);
    let stale = set("Written at the old version", 0)
        .await
        .expect_err("stale");
    assert_eq!(stale.code, "agents.instructions_moved");
    let shown = set("We sell tea. Never promise a delivery day.", 1).await?;
    assert_eq!(shown["version"], 2);
    assert_eq!(shown["versions"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        shown["versions"][1]["text"], "We sell tea.",
        "every version kept"
    );
    let too_long = set(&"a".repeat(4001), 2).await.expect_err("too long");
    assert_eq!(too_long.code, "agents.instructions_too_long");
    let refused = ready
        .registry
        .call(
            &ready.staff,
            "agents.set_instructions",
            serde_json::json!({ "text": "Be rude", "version": 2 }),
        )
        .await
        .expect_err("the owner's");
    assert_eq!(refused.code, "action.not_allowed");

    ready
        .registry
        .call(
            &ready.staff,
            "agents.remember",
            serde_json::json!({ "text": "I work at the Izmir shop" }),
        )
        .await?;
    let preamble = Arc::new(Mutex::new(String::new()));
    let provider = Scripted::answering(vec![keeping("Done", preamble.clone())]);
    let id = ready
        .ask(&ready.staff, &provider, "Note Mira's call", None)
        .await?;
    let told = preamble.lock().expect("kept").clone();
    let product = told
        .find("You act for one person")
        .expect("the product's first");
    let owners = told
        .find("We sell tea. Never promise a delivery day.")
        .expect("the owner's");
    let remembered = told.find("I work at the Izmir shop").expect("remembered");
    assert_eq!(product, 0, "the product's own come first");
    assert!(product < owners && owners < remembered);
    assert!(!told.contains("Written at the old version"));

    let opened = ready
        .registry
        .call(
            &ready.staff,
            "agents.conversation",
            serde_json::json!({ "id": id }),
        )
        .await?;
    for turn in opened["items"].as_array().expect("turns") {
        assert_eq!(turn["instructions"], 2, "the version it ran under");
    }
    Ok(())
}

#[tokio::test]
async fn erasing_a_person_removes_their_conversations_and_what_is_remembered() -> Result<()> {
    let ready = ready().await?;
    ready.with_a_model().await?;
    let provider = Scripted::new(vec![Reply::saying("one"), Reply::saying("two")]);
    ready.ask(&ready.staff, &provider, "Mine", None).await?;
    let kept = ready
        .ask(&ready.operator, &provider, "Theirs", None)
        .await?;
    ready
        .registry
        .call(
            &ready.staff,
            "agents.remember",
            serde_json::json!({ "text": "Call me Ada" }),
        )
        .await?;
    let staff = ready.staff.actor().to_string();
    identity::delete_account(&ready.handle, &staff).await?;
    let of = |table: &str, field: &str| {
        format!("SELECT VALUE id FROM {table} WHERE {field} = app_user:`{staff}`")
    };
    assert_eq!(ready.count(&of("agent_conversation", "person")).await?, 0);
    assert_eq!(
        ready
            .count(&of("agent_turn", "conversation.person"))
            .await?,
        0
    );
    assert_eq!(ready.count(&of("agent_memory", "person")).await?, 0);
    assert_eq!(ready.count("SELECT VALUE id FROM agent_turn").await?, 2);
    let theirs = ready
        .registry
        .call(
            &ready.operator,
            "agents.conversations",
            serde_json::json!({}),
        )
        .await?;
    assert_eq!(
        theirs["rows"][0]["id"],
        kept.as_str(),
        "another person's stays"
    );
    Ok(())
}

#[tokio::test]
async fn the_sweep_removes_conversations_past_the_workspaces_days() -> Result<()> {
    let ready = ready().await?;
    ready.with_a_model().await?;
    let provider = Scripted::new(vec![Reply::saying("one"), Reply::saying("two")]);
    let old = ready.ask(&ready.staff, &provider, "Old", None).await?;
    let new = ready.ask(&ready.staff, &provider, "New", None).await?;
    let back = |id: &str, days: i64| {
        ready.handle.conn().query(format!(
            "UPDATE agent_conversation:`{id}` SET last_at = time::now() - {days}d"
        ))
    };
    back(&old, 91)
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    back(&new, 89)
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let shown = ready
        .registry
        .call(&ready.owner, "agents.instructions", serde_json::json!({}))
        .await?;
    assert_eq!(shown["days"], 90, "ninety unless the owner says");
    let swept = ready
        .registry
        .call(&ready.owner, "agents.forget", serde_json::json!({}))
        .await?;
    assert_eq!(swept["conversations"], 1);
    assert_eq!(ready.count("SELECT VALUE id FROM agent_turn").await?, 2);

    // The workspace's own period: two hundred days keeps one of a hundred.
    let shown = ready
        .registry
        .call(
            &ready.owner,
            "agents.set_keeping",
            serde_json::json!({ "days": "200" }),
        )
        .await?;
    assert_eq!(shown["days"], 200);
    back(&new, 100)
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let swept = ready
        .registry
        .call(&ready.owner, "agents.forget", serde_json::json!({}))
        .await?;
    assert_eq!(swept["conversations"], 0);
    ready
        .registry
        .call(
            &ready.owner,
            "agents.set_keeping",
            serde_json::json!({ "days": 30 }),
        )
        .await?;
    let swept = ready
        .registry
        .call(&ready.owner, "agents.forget", serde_json::json!({}))
        .await?;
    assert_eq!(swept["conversations"], 1);
    for days in [0, 3651] {
        let refused = ready
            .registry
            .call(
                &ready.owner,
                "agents.set_keeping",
                serde_json::json!({ "days": days }),
            )
            .await
            .expect_err("out of range");
        assert_eq!(refused.code, "agents.days_out_of_range");
    }
    Ok(())
}

#[tokio::test]
async fn a_person_deletes_one_remembered_item_and_nobody_else_can() -> Result<()> {
    let ready = ready().await?;
    let remember = |text: &str| {
        ready.registry.call(
            &ready.staff,
            "agents.remember",
            serde_json::json!({ "text": text }),
        )
    };
    let first = remember("  I work at the Izmir shop  ").await?;
    assert_eq!(first["text"], "I work at the Izmir shop", "trimmed");
    remember("Answer in Turkish").await?;
    for (text, code) in [
        ("   ", "agents.nothing_to_remember"),
        (&"a".repeat(501) as &str, "agents.too_long_to_remember"),
    ] {
        let refused = remember(text).await.expect_err(code);
        assert_eq!(refused.code, code);
    }
    let refused = ready
        .registry
        .call(
            &ready.operator,
            "agents.forget_item",
            serde_json::json!({ "id": first["id"] }),
        )
        .await
        .expect_err("not theirs");
    assert_eq!(refused.code, "agents.no_such_item");
    let theirs = ready
        .registry
        .call(&ready.operator, "agents.memory", serde_json::json!({}))
        .await?;
    assert_eq!(theirs["rows"], serde_json::json!([]));
    ready
        .registry
        .call(
            &ready.staff,
            "agents.forget_item",
            serde_json::json!({ "id": first["id"] }),
        )
        .await?;
    let left = ready
        .registry
        .call(&ready.staff, "agents.memory", serde_json::json!({}))
        .await?;
    let texts: Vec<&str> = left["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["text"].as_str().expect("text"))
        .collect();
    assert_eq!(texts, ["Answer in Turkish"]);
    Ok(())
}

#[tokio::test]
async fn a_draft_is_text_only_for_whoever_may_save_the_field() -> Result<()> {
    let ready = ready().await?;
    let asking = |submits: &str| Drafting {
        ask: "a polite reminder that the invoice is due".into(),
        purpose: Some("Note on a customer".into()),
        submits: submits.into(),
    };
    let provider = Scripted::new(vec![Reply::saying("never")]);
    let refused = memory::draft(
        &ready.registry,
        &ready.owner,
        &provider,
        asking("book.note"),
    )
    .await
    .expect_err("no model");
    assert_eq!(refused.code, "agents.no_model");
    assert!(provider.sent().is_empty(), "the model was not called");

    ready.with_a_model().await?;
    ready
        .registry
        .call(
            &ready.owner,
            "agents.set_instructions",
            serde_json::json!({ "text": "Sign every letter Acme.", "version": 0 }),
        )
        .await?;
    let preamble = Arc::new(Mutex::new(String::new()));
    let provider = Scripted::answering(vec![Box::new({
        let preamble = preamble.clone();
        move |asked: &Asked| {
            if let Ok(mut kept) = preamble.lock() {
                *kept = asked.preamble();
            }
            Reply::saying("<think>short</think>\nDear Mira, a friendly reminder... Acme")
        }
    }) as Line]);
    let drafted = memory::draft(
        &ready.registry,
        &ready.owner,
        &provider,
        asking("book.note"),
    )
    .await?;
    assert_eq!(drafted.text, "Dear Mira, a friendly reminder... Acme");
    let told = preamble.lock().expect("kept").clone();
    assert!(told.starts_with("You write a first version of one field"));
    assert!(told.contains("Sign every letter Acme."));
    let sent = provider.sent();
    assert!(
        sent[0].contains("Note on a customer"),
        "what the field is for"
    );
    assert!(sent[0].contains("\"tools\":[]"), "no tools");
    assert_eq!(
        ready
            .count("SELECT VALUE id FROM agent_conversation")
            .await?,
        0,
        "nothing written"
    );

    // For whoever may save the field: not an action the person may not call.
    let provider = Scripted::new(vec![Reply::saying("never")]);
    for (person, submits, code) in [
        (
            &ready.staff,
            "agents.set_instructions",
            "action.not_allowed",
        ),
        (&ready.owner, "book.no_such_action", "action.unknown"),
    ] {
        let refused = memory::draft(&ready.registry, person, &provider, asking(submits))
            .await
            .expect_err(submits);
        assert_eq!(refused.code, code, "{submits}");
    }
    assert!(provider.sent().is_empty());
    Ok(())
}

/// **The conversation keeps what the model was sent, not the spelling with
/// names and numbers in it** (spec 148, part C). The person's own words stay
/// theirs, and the rewritten text is beside them for `SENT_DAYS`.
#[tokio::test]
async fn a_turn_keeps_the_words_the_model_was_sent() -> Result<()> {
    let ready = ready().await?;
    ready.with_a_model().await?;
    let provider = Scripted::new(vec![Reply::saying("Noted.")]);
    let id = ready
        .ask(&ready.staff, &provider, "write about ada@example.com", None)
        .await?;
    let opened = memory::opened(&ready.handle, ready.staff.actor(), &id).await?;
    assert_eq!(opened.turns[0].words, "write about ada@example.com");
    assert_eq!(opened.turns[0].sent.as_deref(), Some("write about @p1"));
    let sent = provider.sent();
    assert!(sent.iter().any(|call| call.contains("@p1")));
    assert!(sent.iter().all(|call| !call.contains("ada@example.com")));
    Ok(())
}

/// **What the model was sent** (spec 148, part F) is kept with the
/// conversation for thirty days and read by the person who asked alone: not
/// another person, not the owner, not an agent key, not the door. After the
/// thirty days the text is gone while the conversation stays.
#[tokio::test]
async fn what_the_model_was_sent_is_the_askers_alone_for_thirty_days() -> Result<()> {
    let ready = ready().await?;
    ready.with_a_model().await?;
    let provider = Scripted::new(vec![
        Reply::calling("book.get", serde_json::json!({ "id": "book:one" })),
        Reply::saying("Noted."),
    ]);
    let id = ready
        .ask(&ready.staff, &provider, "who is Mira?", None)
        .await?;
    let opened = memory::opened(&ready.handle, ready.staff.actor(), &id).await?;
    let record: serde_json::Value = serde_json::from_str(
        opened.turns[0]
            .sent_record
            .as_deref()
            .expect("the record of what was sent"),
    )
    .expect("JSON");
    assert_eq!(record["words"][0], "who is Mira?");
    assert_eq!(record["calls"][0]["tool"], "book.get");
    assert!(opened.turns[0].sent.is_some());

    // Another person, the owner, an agent key and the door: none is answered
    // through the action the bubble and the door call.
    for other in [&ready.operator, &ready.owner] {
        let refused = ready
            .registry
            .call(
                other,
                "agents.conversation",
                serde_json::json!({ "id": id }),
            )
            .await
            .expect_err("another person's conversation");
        assert_eq!(refused.code, "agents.no_such_conversation");
    }
    for other in [
        ready.staff.as_an_agent(),
        ready.staff.as_script("the-door", Vec::new()),
    ] {
        let refused = ready
            .registry
            .call(
                &other,
                "agents.conversation",
                serde_json::json!({ "id": id }),
            )
            .await
            .expect_err("not a person");
        assert!(
            matches!(
                refused.code.as_str(),
                "agent.person_only" | "scripts.not_granted"
            ),
            "{}",
            refused.code
        );
    }

    // The clock moves past the thirty days: the record is cleared, and the
    // conversation the workspace keeps for ninety days is still open.
    let later = chrono::Utc::now() + chrono::Duration::days(31);
    memory::forget(&ready.handle, later).await?;
    let after = memory::opened(&ready.handle, ready.staff.actor(), &id).await?;
    assert!(after.turns[0].sent_record.is_none());
    assert!(after.turns[0].sent.is_none());
    assert_eq!(after.turns[0].words, "who is Mira?");
    Ok(())
}
