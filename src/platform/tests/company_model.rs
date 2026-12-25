//! The company's model (spec 148): the ladder and its fallback, the limits,
//! the token ceiling, a hanging provider and the ask's budget, garbage, the
//! counts, and the key that never reaches a log or the database. Every model
//! here is scripted or a stand-in; no test calls the network.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use chrono::{TimeZone, Utc};
use futures::future::BoxFuture;
use xlarge_platform::agents::company::{self, Attempt, CompanyProvider, SCRIPTED_ADDRESS, Usage};
use xlarge_platform::agents::provider::{Asked, Provider, Reply, Said, Scripted, Tool};
use xlarge_platform::agents::{self, CompanyModel, LocalModel, Settings, Shape};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::{self, Answer, Egress, Outgoing};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::test_support::deadline;

type Future<T> = BoxFuture<'static, Result<T>>;

/// The provider's key, findable wherever it leaks.
const KEY: &str = "sk-company-model-test-7f3a9c";

/// What one call to the stand-in carried.
static SENT: LazyLock<Mutex<Vec<Outgoing>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn configured() {
    agents::configure(Settings {
        sealing: None,
        cloud_closed: false,
        local: vec![LocalModel {
            name: "in-the-building".into(),
            base_url: "http://ollama.internal:11434/v1".into(),
            shape: Shape::Openai,
        }],
        company: Some(CompanyModel {
            url: "https://company.example/v1".into(),
            key: KEY.into(),
            models: vec!["first".into(), "second".into()],
            max_tokens: 100,
            max_input_tokens: 32000,
            budget: Duration::from_millis(300),
            asks_hour_person: 2,
            asks_day_person: 3,
            asks_day_workspace: 4,
        }),
    });
    let resolve: egress::Resolve = Arc::new(|_host: String| -> Future<Vec<std::net::IpAddr>> {
        Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
    });
    let send: egress::Deliver = Arc::new(|outgoing: Outgoing| -> Future<Answer> {
        Box::pin(async move {
            SENT.lock().expect("calls").push(outgoing);
            let answer = serde_json::json!({
                "id": "chatcmpl-1", "object": "chat.completion", "created": 1,
                "model": "first",
                "choices": [{ "index": 0, "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": "the answer",
                        "reasoning_content": "THINKING-NEVER-KEPT"
                    } }],
                "usage": { "prompt_tokens": 5, "completion_tokens": 7, "total_tokens": 12 }
            });
            Ok(Answer {
                status: 200,
                body: answer.to_string().into_bytes(),
            })
        })
    });
    egress::stand_in_for_this_process(Egress::stand_in(resolve, send));
    use tracing_subscriber::layer::SubscriberExt;
    let mut targets = tracing_subscriber::filter::Targets::new().with_default(tracing::Level::INFO);
    for target in agents::NEVER_LOGGED {
        targets = targets.with_target(target, tracing_subscriber::filter::LevelFilter::OFF);
    }
    let _ = xlarge_platform::test_support::log::listen_everywhere(
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(|| Lines(LOGGED.clone())),
            )
            .with(targets),
    );
}

static LOGGED: LazyLock<Arc<Mutex<Vec<u8>>>> = LazyLock::new(|| Arc::new(Mutex::new(Vec::new())));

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

async fn ready() -> Result<Handle> {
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
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok(handle)
}

fn asked() -> Asked {
    Asked {
        instructions: "act",
        workspace: None,
        tools: Vec::new(),
        said: vec![Said::Person {
            words: "a question".into(),
        }],
        guard: None,
    }
}

/// A rung that fails, and says how often it was tried.
struct Failing {
    status: Option<u16>,
    calls: Arc<AtomicUsize>,
}

impl Provider for Failing {
    fn reply<'a>(&'a self, _asked: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let mut err = AppError::new("agents.provider_failed").with("kind", "http");
            if let Some(status) = self.status {
                err = err.with("status", status);
            }
            Err(err)
        })
    }
}

/// A rung that never answers.
struct Hanging;

impl Provider for Hanging {
    fn reply<'a>(&'a self, _asked: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(Reply::saying("too late"))
        })
    }
}

#[tokio::test]
async fn the_first_model_answers_and_the_next_is_not_tried() -> Result<()> {
    let first = Scripted::new(vec![Reply::saying("first")]);
    let second = Scripted::new(vec![Reply::saying("second")]);
    let provider = CompanyProvider::new(
        vec![
            Attempt {
                name: "first".into(),
                provider: Box::new(first),
            },
            Attempt {
                name: "second".into(),
                provider: Box::new(second),
            },
        ],
        4000,
        Duration::from_secs(1),
        None,
    );
    assert_eq!(
        provider.reply(&asked()).await?.words.as_deref(),
        Some("first")
    );
    Ok(())
}

#[tokio::test]
async fn the_next_model_is_tried_on_429_5xx_or_a_refusal_never_in_a_loop() -> Result<()> {
    for status in [429, 503, 400] {
        let calls = Arc::new(AtomicUsize::new(0));
        let second = Scripted::new(vec![Reply::saying("second")]);
        let provider = CompanyProvider::new(
            vec![
                Attempt {
                    name: "first".into(),
                    provider: Box::new(Failing {
                        status: Some(status),
                        calls: calls.clone(),
                    }),
                },
                Attempt {
                    name: "second".into(),
                    provider: Box::new(second),
                },
            ],
            4000,
            Duration::from_secs(1),
            None,
        );
        assert_eq!(
            provider.reply(&asked()).await?.words.as_deref(),
            Some("second"),
            "{status}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "{status}: tried once");
    }

    // Every rung fails: each is tried once, and the person is told plainly.
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = CompanyProvider::new(
        vec![Attempt {
            name: "only".into(),
            provider: Box::new(Failing {
                status: Some(500),
                calls: calls.clone(),
            }),
        }],
        4000,
        Duration::from_secs(1),
        None,
    );
    let refused = provider.reply(&asked()).await.expect_err("down");
    assert_eq!(refused.code, "agents.company_unavailable");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "no loop");
    Ok(())
}

/// A rejected key is the same key on every rung, so 401 does not try the next.
#[tokio::test]
async fn a_rejected_key_does_not_try_the_next_rung() -> Result<()> {
    let first = Arc::new(AtomicUsize::new(0));
    let second = Arc::new(AtomicUsize::new(0));
    let provider = CompanyProvider::new(
        vec![
            Attempt {
                name: "first".into(),
                provider: Box::new(Failing {
                    status: Some(401),
                    calls: first.clone(),
                }),
            },
            Attempt {
                name: "second".into(),
                provider: Box::new(Failing {
                    status: Some(500),
                    calls: second.clone(),
                }),
            },
        ],
        4000,
        Duration::from_secs(1),
        None,
    );
    let refused = provider.reply(&asked()).await.expect_err("rejected");
    assert_eq!(refused.code, "agents.company_unavailable");
    assert_eq!(
        refused.params.get("status").map(String::as_str),
        Some("401")
    );
    assert_eq!(first.load(Ordering::SeqCst), 1, "the first rung was tried");
    assert_eq!(second.load(Ordering::SeqCst), 0, "no next rung");
    Ok(())
}

/// The scripted address is answered in this process. The egress counts every
/// call and must stay at zero.
#[tokio::test]
async fn the_scripted_address_is_answered_in_process() -> Result<()> {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let egress = Egress::stand_in(
        Arc::new(|_host: String| -> Future<Vec<std::net::IpAddr>> {
            Box::pin(async { Ok(vec![]) })
        }),
        Arc::new(move |_outgoing: Outgoing| -> Future<Answer> {
            counted.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(AppError::new("egress.unreachable")) })
        }),
    );
    let provider = CompanyProvider::over(
        &CompanyModel {
            url: SCRIPTED_ADDRESS.into(),
            key: "not-a-secret".into(),
            models: vec!["beam".into(), "next".into()],
            max_tokens: 4000,
            max_input_tokens: 32000,
            budget: Duration::from_secs(1),
            asks_hour_person: 30,
            asks_day_person: 200,
            asks_day_workspace: 2000,
        },
        "acme",
        egress,
    );
    let mut question = asked();
    question.tools.push(Tool {
        name: "report.run".into(),
        summary: "Run a report".into(),
        input: serde_json::json!({}),
    });
    let reply = provider.reply(&question).await?;
    assert_eq!(reply.calls[0].tool, "report.run");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the stand-in does not call out"
    );
    Ok(())
}

#[tokio::test]
async fn a_hanging_model_hits_the_ask_s_budget_and_the_next_answers() -> Result<()> {
    let second = Scripted::new(vec![Reply::saying("second")]);
    let provider = CompanyProvider::new(
        vec![
            Attempt {
                name: "hanging".into(),
                provider: Box::new(Hanging),
            },
            Attempt {
                name: "second".into(),
                provider: Box::new(second),
            },
        ],
        4000,
        Duration::from_millis(50),
        None,
    );
    let started = std::time::Instant::now();
    assert_eq!(
        provider.reply(&asked()).await?.words.as_deref(),
        Some("second")
    );
    assert!(
        started.elapsed() < deadline(5_000),
        "the budget cut the wait"
    );
    Ok(())
}

#[tokio::test]
async fn garbage_is_a_plain_message_and_never_a_provider_s_words() -> Result<()> {
    let provider = CompanyProvider::new(
        vec![Attempt {
            name: "garbage".into(),
            provider: Box::new(Failing {
                status: None,
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        }],
        4000,
        Duration::from_secs(1),
        None,
    );
    let refused = provider.reply(&asked()).await.expect_err("garbage");
    assert_eq!(refused.code, "agents.company_unavailable");
    assert_eq!(refused.params.get("kind").map(String::as_str), Some("http"));
    Ok(())
}

/// A provider that answers garbage, on the wire, is the same plain message.
/// The body is the provider's own words: it is not a code, a parameter or a
/// log line the person can be shown (spec 148, test 6). The stand-in never
/// leaves this process.
#[tokio::test]
async fn a_garbage_body_is_a_plain_message_and_never_shown() -> Result<()> {
    const MARKER: &str = "GARBAGE-BODY-7f3a9c-not-json";
    let egress = Egress::stand_in(
        Arc::new(|_host: String| -> Future<Vec<std::net::IpAddr>> {
            Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
        }),
        Arc::new(|_outgoing: Outgoing| -> Future<Answer> {
            Box::pin(async {
                Ok(Answer {
                    status: 200,
                    body: MARKER.as_bytes().to_vec(),
                })
            })
        }),
    );
    let provider = CompanyProvider::over(
        &CompanyModel {
            url: "https://company.example/v1".into(),
            key: KEY.into(),
            models: vec!["first".into()],
            max_tokens: 100,
            max_input_tokens: 32_000,
            budget: Duration::from_secs(5),
            asks_hour_person: 30,
            asks_day_person: 200,
            asks_day_workspace: 2_000,
        },
        "acme",
        egress,
    );
    let refused = provider.reply(&asked()).await.expect_err("garbage");
    assert_eq!(refused.code, "agents.company_unavailable");
    let shown = serde_json::to_string(&refused).expect("the error");
    assert!(!shown.contains(MARKER), "{shown}");
    assert!(!format!("{refused:?}").contains(MARKER));
    Ok(())
}

#[tokio::test]
async fn a_large_input_with_a_small_output_passes_the_ceiling() -> Result<()> {
    let handle = ready().await?;
    // The day the tokens are counted in is the day they were spent: one read
    // of the clock, so a run that crosses midnight does not look for them in
    // the next day's row.
    let now = Utc::now();
    let provider = CompanyProvider::new(
        vec![Attempt {
            name: "large-input".into(),
            provider: Box::new(Scripted::new(vec![Reply {
                words: Some("an answer".into()),
                // The prompt and tool list are large; what the model writes is
                // not. Only the latter is the ceiling.
                tokens_in: 60_000,
                tokens_out: 60,
                ..Reply::default()
            }])),
        }],
        100,
        Duration::from_secs(1),
        Some(Usage::new(&handle, "a@example.com", now)),
    );
    let reply = provider.reply(&asked()).await?;
    assert_eq!(reply.words.as_deref(), Some("an answer"));
    let counts = company::counts(&handle, &now.format("%Y-%m-%d").to_string()).await?;
    assert_eq!(
        (counts.tokens_in, counts.tokens_out, counts.refusals),
        (60_000, 60, 0)
    );
    assert_eq!(provider.paid(), vec![(60_000, 60)]);
    Ok(())
}

#[tokio::test]
async fn an_output_over_the_ceiling_is_refused_and_what_was_paid_is_counted() -> Result<()> {
    let handle = ready().await?;
    // The refusal and the count are the same day, even at midnight.
    let now = Utc::now();
    let provider = CompanyProvider::new(
        vec![Attempt {
            name: "thinking".into(),
            provider: Box::new(Scripted::new(vec![Reply {
                words: Some("an answer".into()),
                tokens_in: 5_000,
                tokens_out: 101,
                ..Reply::default()
            }])),
        }],
        100,
        Duration::from_secs(1),
        Some(Usage::new(&handle, "a@example.com", now)),
    );
    let refused = provider
        .reply(&asked())
        .await
        .expect_err("over the output ceiling");
    assert_eq!(refused.code, "agents.company_over_limit");
    let counts = company::counts(&handle, &now.format("%Y-%m-%d").to_string()).await?;
    assert_eq!(
        (counts.tokens_in, counts.tokens_out, counts.refusals),
        (5_000, 101, 1)
    );
    // It was answered and paid for before the refusal, so the harness sees it.
    assert_eq!(provider.paid(), vec![(5_000, 101)]);
    Ok(())
}

#[tokio::test]
async fn an_oversized_request_is_refused_before_the_wire() -> Result<()> {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = CompanyProvider::new(
        vec![Attempt {
            name: "oversized".into(),
            provider: Box::new(Failing {
                status: None,
                calls: calls.clone(),
            }),
        }],
        4000,
        Duration::from_secs(1),
        None,
    )
    .with_max_input_tokens(10);
    let oversized = Asked {
        instructions: "act",
        workspace: None,
        tools: Vec::new(),
        said: vec![Said::Person {
            words: "a question longer than thirty bytes, so over ten tokens".into(),
        }],
        guard: None,
    };
    let refused = provider
        .reply(&oversized)
        .await
        .expect_err("over the input ceiling");
    assert_eq!(refused.code, "agents.company_input_over_limit");
    assert_eq!(refused.params.get("most").map(String::as_str), Some("10"));
    assert_eq!(
        refused.params.get("estimated").map(String::as_str),
        Some("42")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "nothing reached the wire");
    assert!(provider.paid().is_empty());
    Ok(())
}

#[tokio::test]
async fn each_limit_refuses_and_is_counted_by_shape_only() -> Result<()> {
    let day = Utc.with_ymd_and_hms(2026, 10, 24, 10, 0, 0).unwrap();
    let day_text = day.format("%Y-%m-%d").to_string();

    // A person an hour.
    let handle = ready().await?;
    for _ in 0..2 {
        company::admit_at(&handle, "a@example.com", day).await?;
    }
    let refused = company::admit_at(&handle, "a@example.com", day)
        .await
        .expect_err("an hour");
    assert_eq!(refused.code, "agents.company_over_limit");
    let counts = company::counts(&handle, &day_text).await?;
    assert_eq!((counts.asks, counts.refusals, counts.people), (2, 1, 1));

    // A person a day, across two hours.
    let handle = ready().await?;
    let later = Utc.with_ymd_and_hms(2026, 10, 24, 11, 0, 0).unwrap();
    for now in [day, day, later] {
        company::admit_at(&handle, "a@example.com", now).await?;
    }
    let refused = company::admit_at(&handle, "a@example.com", later)
        .await
        .expect_err("a day");
    assert_eq!(refused.code, "agents.company_over_limit");
    let counts = company::counts(&handle, &day_text).await?;
    assert_eq!((counts.asks, counts.refusals), (3, 1));

    // A workspace a day, across people.
    let handle = ready().await?;
    for person in [
        "a@example.com",
        "b@example.com",
        "c@example.com",
        "d@example.com",
    ] {
        company::admit_at(&handle, person, day).await?;
    }
    let refused = company::admit_at(&handle, "e@example.com", day)
        .await
        .expect_err("a workspace");
    assert_eq!(refused.code, "agents.company_over_limit");
    let counts = company::counts(&handle, &day_text).await?;
    assert_eq!((counts.asks, counts.refusals, counts.people), (4, 1, 4));
    // Shape only: no address, no words.
    let mut rows = handle
        .conn()
        .query("SELECT * FROM company_model_usage")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = rows.take(0).map_err(AppError::from)?;
    let text = serde_json::Value::Array(rows).to_string();
    for word in ["a@example.com", "b@example.com"] {
        assert!(!text.contains(word), "{text}");
    }
    Ok(())
}

#[tokio::test]
async fn a_workspace_with_no_model_uses_the_company_s_at_blind_and_its_own_keeps_its_level()
-> Result<()> {
    let handle = ready().await?;
    let model = agents::effective_model(&handle)
        .await?
        .expect("the company's");
    assert_eq!(
        (model.place.as_str(), model.level.as_str()),
        ("cloud", "blind")
    );
    assert_eq!(model.model, "first");

    handle
        .conn()
        .query(
            "UPSERT type::record('agent_model', 'the') SET
                 place = 'local', shape = 'openai', endpoint = 'in-the-building',
                 model = 'qwen', level = 'masked', version = 1",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let model = agents::effective_model(&handle).await?.expect("its own");
    assert_eq!(
        (
            model.place.as_str(),
            model.level.as_str(),
            model.model.as_str()
        ),
        ("local", "masked", "qwen")
    );
    Ok(())
}

#[tokio::test]
async fn our_own_user_agent_and_a_workspace_session_go_and_the_key_never_leaks() -> Result<()> {
    let handle = ready().await?;
    let provider = agents::provider_for_person(&handle, Some("a@example.com")).await?;
    let reply = provider.reply(&asked()).await?;
    assert_eq!(reply.words.as_deref(), Some("the answer"));

    {
        let sent = SENT.lock().expect("calls");
        let last = sent.last().expect("one call");
        assert_eq!(last.url, "https://company.example/v1/chat/completions");
        let header = |name: &str| {
            last.headers
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            header("user-agent").as_deref(),
            Some(concat!("xlarge/", env!("CARGO_PKG_VERSION")))
        );
        let session = header("x-opencode-session").expect("a session");
        assert_eq!(
            session,
            agents::company::enabled()
                .expect("company")
                .session(handle.database())
        );
        assert_ne!(session, handle.database());
        let body: serde_json::Value = serde_json::from_slice(&last.body).expect("JSON");
        assert_eq!(body["model"], "first");
        assert_eq!(body["max_tokens"], 100);
    }

    // Reasoning is not the answer, and is in no log line.
    assert!(
        !reply
            .words
            .as_deref()
            .unwrap_or_default()
            .contains("THINKING")
    );
    let logs = String::from_utf8(LOGGED.lock().expect("logs").clone()).expect("text");
    for secret in [KEY, "THINKING-NEVER-KEPT", "the answer", "a question"] {
        assert!(!logs.contains(secret), "{secret} in the log: {logs}");
    }

    // Neither in the database: not the key, not a word.
    let mut rows = handle
        .conn()
        .query("SELECT * FROM company_model_usage")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = rows.take(0).map_err(AppError::from)?;
    let text = serde_json::Value::Array(rows).to_string();
    for secret in [KEY, "THINKING-NEVER-KEPT", "the answer", "a question"] {
        assert!(!text.contains(secret), "{secret} in the database: {text}");
    }
    let settings = format!("{:?}", agents::settings());
    assert!(!settings.contains(KEY), "{settings}");
    Ok(())
}

/// The bubble's status call (spec 148, part B): blind when the company's model
/// answers, with whether it answers at all; a workspace's own model keeps its
/// own level and is not the company's. The switch reads this and never sends
/// a level back.
#[tokio::test]
async fn the_status_call_says_blind_and_whether_the_company_answers() -> Result<()> {
    let handle = ready().await?;
    let status = agents::status(&handle).await?;
    assert!(status.answers);
    assert!(status.company);
    assert_eq!(status.level, "blind");

    // A workspace with a model of its own at full: its own level, and the
    // company's model no longer answers it.
    handle
        .conn()
        .query(
            "UPSERT type::record('agent_model', 'the') SET
                 place = 'local', shape = 'openai', endpoint = 'in-the-building',
                 model = 'scripted', level = 'full', version = 1;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let status = agents::status(&handle).await?;
    assert!(status.answers);
    assert!(!status.company);
    assert_eq!(status.level, "full");
    Ok(())
}
