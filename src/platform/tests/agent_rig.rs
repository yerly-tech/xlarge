//! The real providers, against a stand-in for the network (spec
//! 033): an OpenAI-compatible model in the building and Anthropic's API in a
//! cloud, each answered as the provider would, so the adapter's requests and
//! its reading of the answers are tested without a call leaving this machine.
//! A provider is called only at the address the workspace chose, or the one
//! the operator allowed; the key goes only there; and no log line holds the
//! words of either side.

use std::sync::{Arc, LazyLock, Mutex};

use xlarge_platform::agents::provider::Provider;
use xlarge_platform::agents::turn::{self, Outcome};
use xlarge_platform::agents::{self, LocalModel, Settings, Shape};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::egress::{self, Answer, Egress, Outgoing};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::lending;
use xlarge_platform::manifest::LendsDecl;
use xlarge_platform::registry::{ActionDef, ActionKind, Registry};
use xlarge_platform::second_step::Key;
use xlarge_platform::tenant::{self, NewTenant};

type Future<T> = futures::future::BoxFuture<'static, Result<T>>;

/// One call that reached the stand-in: where it went, the headers it carried,
/// and its body.
type Called = (String, Vec<(String, String)>, serde_json::Value);

/// Every call that reached the stand-in.
static CALLED: LazyLock<Mutex<Vec<Called>>> = LazyLock::new(|| Mutex::new(Vec::new()));

const ASKED: &str = "find quietly-asked-person-7k";
const SAID: &str = "quietly-said-words-4r";
/// The provider key, drawn for this run.
static KEY: LazyLock<String> =
    LazyLock::new(|| format!("sk-ant-{}", xlarge_platform::ids::new_id()));

/// What a provider answers: a tool call the first time, and once it has been
/// sent what the tool answered, words.
fn answered(outgoing: &Outgoing) -> Answer {
    let body: serde_json::Value = serde_json::from_slice(&outgoing.body).expect("JSON sent");
    CALLED.lock().expect("calls").push((
        outgoing.url.clone(),
        outgoing.headers.clone(),
        body.clone(),
    ));
    let text = body.to_string();
    let reply = if outgoing.url.ends_with("/chat/completions") {
        if text.contains("\"role\":\"tool\"") {
            serde_json::json!({
                "id": "chatcmpl-2", "object": "chat.completion", "created": 1, "model": "qwen",
                "choices": [{ "index": 0, "finish_reason": "stop",
                    "message": { "role": "assistant", "content": SAID } }],
                "usage": { "prompt_tokens": 40, "completion_tokens": 6, "total_tokens": 46 }
            })
        } else {
            serde_json::json!({
                "id": "chatcmpl-1", "object": "chat.completion", "created": 1, "model": "qwen",
                "choices": [{ "index": 0, "finish_reason": "tool_calls",
                    "message": { "role": "assistant", "content": null, "tool_calls": [{
                        "id": "call_one", "type": "function",
                        "function": { "name": "book__find", "arguments": "{\"words\":\"Mira\"}" }
                    }] } }],
                "usage": { "prompt_tokens": 30, "completion_tokens": 9, "total_tokens": 39 }
            })
        }
    } else if outgoing.url.ends_with("/v1/messages") {
        if text.contains("\"tool_result\"") {
            serde_json::json!({
                "id": "msg_2", "type": "message", "role": "assistant", "model": "claude",
                "content": [{ "type": "text", "text": SAID }],
                "stop_reason": "end_turn", "stop_sequence": null,
                "usage": { "input_tokens": 40, "output_tokens": 6 }
            })
        } else {
            serde_json::json!({
                "id": "msg_1", "type": "message", "role": "assistant", "model": "claude",
                "content": [{ "type": "tool_use", "id": "toolu_one", "name": "book__find",
                    "input": { "words": "Mira" } }],
                "stop_reason": "tool_use", "stop_sequence": null,
                "usage": { "input_tokens": 30, "output_tokens": 9 }
            })
        }
    } else {
        panic!("a provider was called somewhere else: {}", outgoing.url);
    };
    Answer {
        status: 200,
        body: reply.to_string().into_bytes(),
    }
}

fn configured() {
    agents::configure(Settings {
        sealing: Some(Arc::new(Key::generate())),
        cloud_closed: false,
        local: vec![LocalModel {
            name: "in-the-building".into(),
            base_url: "http://ollama.internal:11434/v1".into(),
            shape: Shape::Openai,
        }],
        company: None,
    });
    let resolve: egress::Resolve = Arc::new(|_host: String| -> Future<Vec<std::net::IpAddr>> {
        Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
    });
    let send: egress::Deliver = Arc::new(|outgoing: Outgoing| -> Future<Answer> {
        Box::pin(async move { Ok(answered(&outgoing)) })
    });
    egress::stand_in_for_this_process(Egress::stand_in(resolve, send));
    // Every line this process logs, from every test in it: a scoped
    // subscriber misses the lines of a callsite another thread reached first.
    // Everything, at TRACE, but what the server never logs
    // (`agents::NEVER_LOGGED`), as the server's own filter has it.
    use tracing_subscriber::layer::SubscriberExt;
    let mut targets =
        tracing_subscriber::filter::Targets::new().with_default(tracing::Level::TRACE);
    for target in agents::NEVER_LOGGED {
        targets = targets.with_target(target, tracing_subscriber::filter::LevelFilter::OFF);
    }
    let _ = tracing::subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(|| Lines(LOGGED.clone())),
            )
            .with(targets),
    );
}

/// Everything this process logged.
static LOGGED: LazyLock<Arc<Mutex<Vec<u8>>>> = LazyLock::new(|| Arc::new(Mutex::new(Vec::new())));

fn book() -> Vec<ActionDef> {
    vec![ActionDef {
        name: "book.find",
        permission: "book.read",
        kind: ActionKind::Read,
        confirm: false,
        script_safe: true,
        summary: "The people in the book whose name has these words",
        personal: &[],
        handler: |_, _| {
            Box::pin(async { Ok(serde_json::json!({ "items": [{ "id": "book:one" }] })) })
        },
    }]
}

async fn ready() -> Result<(Ctx, Registry)> {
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
    let mut registry = Registry::new();
    registry.add(agents::definitions())?;
    registry.add(lending::definitions())?;
    registry.add(book())?;
    registry.lendable(
        "book",
        &[],
        &[LendsDecl {
            name: "book.helper".into(),
            summary: "Find people in the book".into(),
            actions: vec!["book.find".into()],
            rate: 60,
            days: 30,
        }],
    )?;
    registry
        .call(
            &owner,
            "agents.lend",
            serde_json::json!({ "rights": "book.helper" }),
        )
        .await?;
    Ok((owner, registry))
}

fn calls_to(prefix: &str) -> Vec<Called> {
    CALLED
        .lock()
        .expect("calls")
        .iter()
        .filter(|(url, _, _)| url.starts_with(prefix))
        .cloned()
        .collect()
}

/// A model in the building, OpenAI-compatible: called at the operator's
/// address and under it, its tool call read as the action it names, and the
/// tool's answer sent back as the answer to that call.
#[tokio::test]
async fn a_local_model_is_asked_at_the_operator_s_address() -> Result<()> {
    let (owner, registry) = ready().await?;
    registry
        .call(
            &owner,
            "agents.set_model",
            serde_json::json!({ "place": "local", "endpoint": "in-the-building", "model": "qwen" }),
        )
        .await?;
    let provider: Box<dyn Provider> = agents::provider_for(owner.handle()).await?;
    let answered = turn::ask(&registry, &owner, provider.as_ref(), ASKED, "book.helper").await?;
    assert_eq!(answered.words.as_deref(), Some(SAID));
    assert_eq!(answered.steps.len(), 1);
    assert_eq!(answered.steps[0].action, "book.find");
    assert!(matches!(answered.steps[0].outcome, Outcome::Done { .. }));

    let calls = calls_to("http://ollama.internal:11434/v1/");
    assert_eq!(calls.len(), 2, "two turns, at the operator's address");
    for (url, _, _) in &calls {
        assert_eq!(url, "http://ollama.internal:11434/v1/chat/completions");
    }
    let (_, _, first) = &calls[0];
    assert_eq!(first["model"], "qwen");
    // The first request is the fixed set. `book.find` is not on it; the
    // script calls it anyway, which still runs (spec 193: an unloaded action
    // is not refused).
    let names: Vec<&str> = first["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert_eq!(names, ["screen__open", "tools__load"]);
    let (_, _, second) = &calls[1];
    let tool_message = second["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .find(|message| message["role"] == "tool")
        .expect("the tool's answer sent back");
    assert_eq!(tool_message["tool_call_id"], "call_one");
    assert!(
        tool_message["content"].to_string().contains("records"),
        "blind: told it was done and how many records: {tool_message}"
    );
    assert!(
        !second.to_string().contains("book:one"),
        "no value at blind"
    );
    Ok(())
}

/// A cloud provider (Anthropic's API) is called only at the address the
/// owner chose, with the workspace's key there and nowhere else; and no log
/// line holds the person's words, the model's or the key.
#[tokio::test]
async fn a_cloud_provider_is_called_only_where_the_owner_chose_and_logs_no_words() -> Result<()> {
    let (owner, registry) = ready().await?;
    registry
        .call(
            &owner,
            "agents.set_model",
            serde_json::json!({
                "place": "cloud", "shape": "anthropic", "model": "claude",
                "endpoint": "https://models.example.com", "apiKey": KEY.as_str(),
            }),
        )
        .await?;
    let provider = agents::provider_for(owner.handle()).await?;
    let answered = turn::ask(&registry, &owner, provider.as_ref(), ASKED, "book.helper").await?;
    assert_eq!(answered.words.as_deref(), Some(SAID));
    assert_eq!(answered.steps[0].action, "book.find");

    let calls = calls_to("https://models.example.com");
    assert_eq!(calls.len(), 2);
    for (url, headers, _) in &calls {
        assert_eq!(url, "https://models.example.com/v1/messages");
        assert!(
            headers
                .iter()
                .any(|(name, value)| name == "x-api-key" && value == KEY.as_str()),
            "the key, to the provider: {headers:?}"
        );
    }
    let (_, _, second) = &calls[1];
    assert!(
        second.to_string().contains("toolu_one"),
        "the answer names its call"
    );

    let logs = String::from_utf8(LOGGED.lock().expect("logs").clone()).expect("text");
    assert!(logs.contains("a model was called"), "{logs}");
    for words in [ASKED, SAID, KEY.as_str(), "Mira"] {
        let lines: Vec<&str> = logs.lines().filter(|line| line.contains(words)).collect();
        assert!(lines.is_empty(), "{words} in the log: {lines:#?}");
    }
    Ok(())
}

async fn save_cloud(
    registry: &Registry,
    owner: &Ctx,
    endpoint: &str,
    key: Option<&str>,
    version: Option<i64>,
) -> Result<serde_json::Value> {
    let mut input = serde_json::json!({
        "place": "cloud", "shape": "anthropic", "model": "claude",
        "endpoint": endpoint, "version": version,
    });
    if let Some(key) = key {
        input["apiKey"] = key.into();
    }
    registry.call(owner, "agents.set_model", input).await
}

async fn request(handle: &xlarge_platform::db::Handle) -> Result<()> {
    use agents::provider::{Asked, Said};

    agents::provider_for(handle)
        .await?
        .reply(&Asked {
            instructions: "Find a person",
            workspace: None,
            tools: vec![],
            said: vec![Said::Person {
                words: ASKED.into(),
            }],
            guard: None,
        })
        .await?;
    Ok(())
}

fn check_keys(endpoint: &str, key: &str) {
    let calls = calls_to(endpoint);
    assert!(!calls.is_empty(), "no request to {endpoint}");
    for (_, headers, _) in calls {
        let mut keys = headers.iter().filter(|(name, _)| name == "x-api-key");
        assert!(
            keys.next().is_some_and(|(_, value)| value == key),
            "wrong key at {endpoint}"
        );
        assert!(keys.next().is_none());
    }
}

#[tokio::test]
async fn cloud_key_is_cleared_when_only_the_endpoint_changes() -> Result<()> {
    let (owner, registry) = ready().await?;
    let new = "https://changed.example.com";
    save_cloud(
        &registry,
        &owner,
        "https://first.example.com",
        Some(&KEY),
        None,
    )
    .await?;
    save_cloud(&registry, &owner, new, None, Some(1)).await?;

    let result = request(owner.handle()).await;
    assert!(calls_to(new).is_empty());
    assert_eq!(result.unwrap_err().code, "agents.needs_a_key");
    let shown = registry
        .call(&owner, "agents.model", serde_json::json!({}))
        .await?;
    assert_eq!(shown["model"]["endpoint"], new);
    assert_eq!(shown["keySet"], false);
    assert!(shown["keySetAt"].is_null());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cloud_key_and_endpoint_stay_together_during_concurrent_saves() -> Result<()> {
    let (owner, registry) = ready().await?;
    let a = "https://race-a.example.com";
    let b = "https://race-b.example.com";
    let other = xlarge_platform::ids::new_id();
    save_cloud(&registry, &owner, a, Some(&KEY), None).await?;
    let handle = owner.handle().clone();
    let start = Arc::new(tokio::sync::Barrier::new(2));
    let writer_start = start.clone();
    let replacement = other.clone();
    let writer = tokio::spawn(async move {
        writer_start.wait().await;
        for version in 1..=31 {
            let (endpoint, key) = if version % 2 == 1 {
                (b, replacement.as_str())
            } else {
                (a, KEY.as_str())
            };
            save_cloud(&registry, &owner, endpoint, Some(key), Some(version)).await?;
        }
        Ok::<_, xlarge_platform::error::AppError>(())
    });
    start.wait().await;
    while !writer.is_finished() {
        request(&handle).await?;
    }
    writer.await.expect("settings task")?;
    request(&handle).await?;
    check_keys(a, &KEY);
    check_keys(b, &other);
    Ok(())
}

#[tokio::test]
async fn cloud_key_still_works_for_the_stored_endpoint() -> Result<()> {
    let (owner, registry) = ready().await?;
    let endpoint = "https://existing.example.com";
    let saved = save_cloud(&registry, &owner, endpoint, Some(&KEY), None).await?;
    request(owner.handle()).await?;
    let shown = save_cloud(&registry, &owner, &format!("{endpoint}/"), None, Some(1)).await?;
    assert_eq!(shown["keySet"], true);
    assert_eq!(shown["keySetAt"], saved["keySetAt"]);
    request(owner.handle()).await?;
    check_keys(endpoint, &KEY);
    Ok(())
}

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

#[tokio::test]
async fn local_anthropic_sends_a_picture_without_credentials() -> Result<()> {
    use agents::rig::{RigProvider, Wire};

    let base = "http://model.internal:8001/gateway";
    let resolve: egress::Resolve =
        Arc::new(|_| Box::pin(async { Ok(vec![std::net::Ipv4Addr::LOCALHOST.into()]) }));
    let send: egress::Deliver = Arc::new(|request| {
        Box::pin(async move {
            assert_eq!(request.time_limit, egress::MODEL_TIME_LIMIT);
            assert_eq!(
                request.url,
                "http://model.internal:8001/gateway/v1/messages"
            );
            assert!(
                !request
                    .headers
                    .iter()
                    .any(|(name, _)| matches!(name.as_str(), "authorization" | "x-api-key"))
            );
            let body: serde_json::Value = serde_json::from_slice(&request.body).expect("JSON");
            assert_eq!(body["max_tokens"], 2048);
            assert_ne!(body["stream"], true);
            assert_eq!(
                body["messages"][0]["content"][1],
                serde_json::json!({
                    "type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "YWJj"}
                })
            );
            Ok(Answer {
                status: 200,
                body: serde_json::json!({
                    "id": "msg_pic", "type": "message", "role": "assistant", "model": "claude",
                    "content": [{"type": "text", "text": "read"}],
                    "stop_reason": "end_turn", "stop_sequence": null,
                    "usage": { "input_tokens": 10, "output_tokens": 1 }
                })
                .to_string()
                .into_bytes(),
            })
        })
    });
    let wire = Wire::inside(Egress::stand_in(resolve, send), base);
    let provider = RigProvider::new(Shape::Anthropic, wire, base, None, "claude");
    let answer = agents::look_at(&provider, "Read receipts", "Read", "image/png", b"abc").await?;
    assert_eq!(answer, "read");
    let oversized = vec![0; agents::MOST_PICTURE_BYTES + 1];
    let err = agents::look_at(&provider, "Read receipts", "Read", "image/png", &oversized)
        .await
        .unwrap_err();
    assert_eq!(err.code, "agents.picture_too_large");
    Ok(())
}

#[tokio::test]
async fn the_picture_limit_counts_decoded_bytes_before_any_provider_call() {
    use agents::provider::{Reply, Scripted};

    let provider = Scripted::new(vec![Reply {
        words: Some("read".into()),
        ..Reply::default()
    }]);
    let bytes = vec![0; agents::MOST_PICTURE_BYTES + 1];
    // Both lengths have the same padded base64 length.
    let read = |bytes| agents::look_at(&provider, "Read receipts", "Read", "image/png", bytes);
    assert_eq!(
        read(&bytes).await.unwrap_err().code,
        "agents.picture_too_large"
    );
    assert!(provider.sent().is_empty());
    assert_eq!(
        read(&bytes[..agents::MOST_PICTURE_BYTES]).await.unwrap(),
        "read"
    );
    let sent: serde_json::Value = serde_json::from_str(&provider.sent()[0]).unwrap();
    assert_eq!(
        sent["said"][0],
        serde_json::json!({
            "from": "looking", "words": "Read", "media_type": "image/png", "bytes": agents::MOST_PICTURE_BYTES
        })
    );
}

#[tokio::test]
async fn openai_on_the_pinned_client_does_not_negotiate_compression() {
    use agents::provider::{Asked, Said};
    use agents::rig::{RigProvider, Wire};
    use tokio::io::{AsyncBufReadExt, BufReader};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let provider = RigProvider::new(
        Shape::Openai,
        Wire::inside(Egress::real(), &base),
        &base,
        None,
        "qwen",
    );
    let asked = Asked {
        instructions: "Answer briefly",
        workspace: None,
        tools: vec![],
        said: vec![Said::Person {
            words: "Hello".into(),
        }],
        guard: None,
    };
    // A stand-in sees the request before reqwest adds its default headers.
    let receive = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
        }
        headers.to_ascii_lowercase()
    };
    let headers = tokio::select! {
        headers = receive => headers,
        _ = provider.reply(&asked) => panic!("provider finished before sending the request"),
    };
    assert!(headers.starts_with("post /v1/chat/completions http/1.1\r\n"));
    assert!(headers.contains("\r\ncontent-type: application/json\r\n"));
    assert!(headers.contains("\r\nauthorization: bearer local\r\n"));
    assert!(!headers.contains("\r\naccept-encoding:"));
}

#[path = "../../http_settings.rs"]
mod http_settings;

#[tokio::test]
async fn anthropic_http_settings_and_a_malformed_success() {
    use agents::rig::{RigProvider, Wire};

    let headers = http_settings::check(async |base| {
        let provider = RigProvider::new(
            Shape::Anthropic,
            Wire::inside(Egress::real(), &base),
            &base,
            None,
            "claude",
        );
        let err = agents::look_at(&provider, "Read receipts", "Read", "image/png", b"abc")
            .await
            .unwrap_err();
        if base.starts_with("http://") {
            assert_eq!(err.code, "agents.provider_failed");
            assert_eq!(err.params["kind"], "response");
        }
    })
    .await;
    if let Some(headers) = headers {
        assert!(headers.starts_with("post /v1/messages http/1.1\r\n"));
        assert!(!headers.contains("\r\nx-stainless-"), "{headers}");
        assert!(
            headers.contains("\r\nanthropic-version: 2023-06-01\r\n"),
            "{headers}"
        );
    }
}
