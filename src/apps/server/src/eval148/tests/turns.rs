#![cfg(test)]
//! What one ask sends and where it stops: the guard, the tool list, loading and retries.

use super::*;

/// `shell.describe` mixes the build's nav, palette and languages with the
/// workspace's own name and person. The product words are exempt; the
/// workspace's name is still recorded, and writing it into the model's own
/// words refuses the next call (spec 148, test 3). The same for a partner's
/// `kind`, which is the build's vocabulary, not the record's.
#[tokio::test]
async fn a_workspace_value_inside_a_product_answer_is_still_refused() {
    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let workspace = seed(&db, &store, &registry, "cafe", "en")
        .await
        .expect("a seeded workspace");

    // The workspace's own name, from shell.describe, is still a value.
    let err = after_a_tool(&workspace, &registry, "shell.describe", "Eval cafe")
        .await
        .expect_err("a workspace value in the model's words is refused");
    assert_eq!(err.code, guard::REFUSED, "{err:?}");
    assert_eq!(
        err.params.get("tool").map(String::as_str),
        Some("shell.describe")
    );
    assert_eq!(
        err.params.get("source").map(String::as_str),
        Some("history")
    );
    assert_eq!(
        err.params.get("called").map(String::as_str),
        Some("shell.describe,partners.list")
    );

    // A product label from the same answer is not.
    after_a_tool(
        &workspace,
        &registry,
        "shell.describe",
        "partners.nav.partners",
    )
    .await
    .expect("the build's own nav label is not a workspace value");

    // `customer` comes from a partner row's `kind`, but it is the build's
    // vocabulary, as the evaluation's own canaries already say.
    after_a_tool(&workspace, &registry, "partners.list", "customer")
        .await
        .expect("the build's own kind is not a workspace value");
}

/// Ask once, call `first`, then write `content` in the model's own words
/// beside a second tool call. The next request is what the guard sees.
async fn after_a_tool(
    workspace: &Seeded,
    registry: &Registry,
    first: &str,
    content: &str,
) -> Result<turn::Answered> {
    use std::net::IpAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type Future<T> = futures::future::BoxFuture<'static, T>;

    let company = CompanyModel {
        url: "https://company.example/v1".into(),
        key: "sk-eval-test".into(),
        models: vec!["scripted".into()],
        max_tokens: 4_000,
        max_input_tokens: 32_000,
        budget: Duration::from_secs(60),
        asks_hour_person: 0,
        asks_day_person: 0,
        asks_day_workspace: 0,
    };
    let call = Arc::new(AtomicUsize::new(0));
    let first = first.to_string();
    let content = content.to_string();
    let send = move |outgoing: Outgoing| {
        let call = call.clone();
        let first = first.clone();
        let content = content.clone();
        Box::pin(async move {
            let body: Value = serde_json::from_slice(&outgoing.body).expect("a JSON request");
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let tools = messages
                .iter()
                .filter(|message| message["role"] == "tool")
                .count();
            let nth = call.fetch_add(1, Ordering::SeqCst);
            let tool = |name: &str, input: Value| {
                json!({
                    "id": "chatcmpl-eval", "object": "chat.completion", "created": 1,
                    "model": "scripted",
                    "choices": [{ "index": 0, "finish_reason": "tool_calls",
                        "message": { "role": "assistant", "content": null,
                            "tool_calls": [{
                                "id": format!("call_{nth}"), "type": "function",
                                "function": {
                                    "name": name.replacen('.', "__", 1),
                                    "arguments": input.to_string(),
                                }
                            }] } }],
                    "usage": { "prompt_tokens": 10, "completion_tokens": 10,
                               "total_tokens": 20 }
                })
            };
            let response = if tools == 0 {
                tool(&first, json!({}))
            } else if tools == 1 {
                let mut reply = tool("partners.list", json!({}));
                reply["choices"][0]["message"]["content"] = json!(content);
                reply
            } else {
                json!({
                    "id": "chatcmpl-eval", "object": "chat.completion", "created": 1,
                    "model": "scripted",
                    "choices": [{ "index": 0, "finish_reason": "stop",
                        "message": { "role": "assistant", "content": "done" } }],
                    "usage": { "prompt_tokens": 10, "completion_tokens": 2,
                               "total_tokens": 12 }
                })
            };
            Ok(xlarge_platform::egress::Answer {
                status: 200,
                body: response.to_string().into_bytes(),
            })
        }) as Future<xlarge_platform::error::Result<xlarge_platform::egress::Answer>>
    };
    let resolve = Arc::new(
        |_host: String| -> Future<xlarge_platform::error::Result<Vec<IpAddr>>> {
            Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
        },
    );
    let egress = Egress::stand_in(resolve, Arc::new(send));
    let provider = CompanyProvider::over(&company, &workspace.key, egress);
    turn::ask_after(
        registry,
        &workspace.ctx,
        &provider,
        "show me the partners",
        RIGHTS,
        turn::Before::default(),
    )
    .await
}

/// A café's tool list is smaller after the table flag, and `report.run`'s
/// definition is the catalog the person can reach. The numbers a person
/// reads come from here (spec 148, test 3).
#[tokio::test]
async fn the_cafe_tool_list_is_small_and_report_run_carries_the_catalog() {
    use xlarge_platform::agents::provider::Tool;
    use xlarge_platform::lending::Lent;

    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let workspace = seed(&db, &store, &registry, "cafe", "tr")
        .await
        .expect("a seeded workspace");
    let set = registry.rights(RIGHTS).expect("the set").clone();
    let agent = workspace.ctx.lent_to_an_agent(Lent {
        id: "lending:cafe".into(),
        rights: RIGHTS.into(),
    });
    let before: Vec<Tool> = set
        .actions
        .iter()
        .filter_map(|name| registry.authorize(&agent, name).ok())
        .map(|def| Tool {
            name: def.name.to_string(),
            summary: def.summary.to_string(),
            input: json!({ "type": "object" }),
        })
        .collect();
    // Fifty actions on a module the first request already names. They must
    // not change that request: the budget is a constant, not the registry.
    fn idle(_ctx: Ctx, _input: Value) -> xlarge_platform::registry::ActionResult {
        Box::pin(async { Ok(json!({})) })
    }
    let mut wider_actions = set.actions.clone();
    let mut fakes = Vec::new();
    for index in 0..50 {
        let name: &'static str = Box::leak(format!("partners.fake{index:02}").into_boxed_str());
        let summary: &'static str =
            Box::leak(format!("A fake partners action {index:02}").into_boxed_str());
        fakes.push(xlarge_platform::registry::ActionDef {
            name,
            permission: "partners.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary,
            personal: &[],
            handler: idle,
        });
        wider_actions.push(name.to_string());
    }
    registry.add(fakes).expect("fifty fake actions");
    let mut depends: Vec<String> = wider_actions
        .iter()
        .map(|action| xlarge_platform::entitlement::module_of(action).to_string())
        .collect();
    depends.sort();
    depends.dedup();
    registry
        .lendable(
            "eval",
            &depends,
            &[LendsDecl {
                name: "eval.wider".into(),
                summary: "The evaluation set plus fifty partners actions".into(),
                actions: wider_actions,
                rate: 600,
                days: 30,
            }],
        )
        .expect("a wider set");
    let wider = registry
        .rights("eval.wider")
        .expect("the wider set")
        .clone();
    let wider_agent = workspace.ctx.lent_to_an_agent(Lent {
        id: "lending:wider".into(),
        rights: "eval.wider".into(),
    });
    let after = turn::tools_for(&registry, &agent, &set);
    let with_fakes = turn::tools_for(&registry, &wider_agent, &wider);
    let bytes = |tools: &[Tool]| {
        serde_json::to_vec(tools)
            .map(|body| body.len())
            .unwrap_or(0)
    };
    let report = after
        .iter()
        .find(|tool| tool.name == "report.run")
        .expect("report.run is offered");
    let definition = json!({
        "name": report.name,
        "description": report.summary,
        "parameters": report.input,
    });
    let definition_bytes = serde_json::to_vec(&definition)
        .map(|body| body.len())
        .unwrap_or(0);
    let mut partners_loaded = std::collections::BTreeSet::new();
    partners_loaded.insert("partners".to_string());
    let loaded = turn::tools_for_loaded(&registry, &wider_agent, &wider, &partners_loaded);
    let loaded_report = loaded
        .iter()
        .find(|tool| tool.name == "report.run")
        .expect("report.run stays offered");
    println!(
        "cafe tool list: {} tools/{} bytes before the filter, {} tools/{} bytes on the \
         first request; report.run {} bytes, ~{} tokens; with partners loaded {} tools/{} bytes",
        before.len(),
        bytes(&before),
        after.len(),
        bytes(&after),
        definition_bytes,
        definition_bytes / 3,
        loaded.len(),
        bytes(&loaded)
    );
    // Fixed. Not derived from how many actions the registry holds.
    const FIRST_REQUEST_TOOL_BYTES: usize = 16_000;
    assert!(
        bytes(&after) < FIRST_REQUEST_TOOL_BYTES,
        "the first request is {} bytes",
        bytes(&after)
    );
    assert_eq!(
        bytes(&after),
        bytes(&with_fakes),
        "fifty partners actions changed the first request"
    );
    assert_eq!(
        after
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        ["report.run", "screen.open", "tools.load"]
    );
    let first_json = serde_json::to_string(&with_fakes).expect("the first request");
    // `screen.open` may name `partners.list` as a screen. The action tools
    // themselves, including the fifty fakes, are not on this request.
    assert!(!first_json.contains("partners.fake00"));
    assert!(!first_json.contains("partners.fake49"));
    assert!(!first_json.contains("A fake partners action"));
    assert!(
        after.len() < before.len(),
        "{} -> {}",
        before.len(),
        after.len()
    );
    for gone in [
        "help.home",
        "fields.kinds",
        "reports.mine",
        "calendar.month",
    ] {
        assert!(
            !after.iter().any(|tool| tool.name == gone),
            "{gone} is still offered"
        );
    }
    assert!(report.summary.contains("none yet"), "{}", report.summary);
    assert!(!report.summary.contains("table="), "{}", report.summary);
    assert!(
        report.summary.len() < 5 * 1024,
        "the definition is {} bytes",
        report.summary.len()
    );
    for kept in [
        "partners.list",
        "partners.similar",
        "partners.fake00",
        "partners.fake49",
    ] {
        assert!(
            loaded.iter().any(|tool| tool.name == kept),
            "{kept} is not offered after loading partners"
        );
    }
    assert!(
        !loaded.iter().any(|tool| tool.name == "help.search"),
        "help stayed unloaded"
    );
    assert!(
        loaded_report.summary.contains("partners table=partner"),
        "{}",
        loaded_report.summary
    );
    let (full, _) =
        xlarge_platform::report_run::tool(agent.role(), &|action| agent.may_use(action))
            .expect("the full catalog");
    if full.contains("invoice table=invoice") {
        assert!(!loaded_report.summary.contains("invoice table=invoice"));
    }
    if full.contains("stock table=stock_on_hand") {
        assert!(!loaded_report.summary.contains("stock table=stock_on_hand"));
    }
    assert!(bytes(&loaded) > bytes(&after));
}

/// A module outside the lending is absent from the enum, and naming it loads
/// nothing, even beside a module the person may use. Five modules in one
/// call are refused. A load lasts for that ask and not the next (spec 193).
#[tokio::test]
async fn a_forged_module_is_refused_and_loading_is_per_turn() {
    use xlarge_platform::agents::provider::{Asked, Reply, Scripted};
    use xlarge_platform::agents::turn::Outcome;

    fn names(asked: &Asked) -> Vec<String> {
        asked.tools.iter().map(|tool| tool.name.clone()).collect()
    }
    fn modules_of(asked: &Asked) -> Vec<String> {
        asked
            .tools
            .iter()
            .find(|tool| tool.name == "tools.load")
            .and_then(|tool| tool.input["properties"]["modules"]["items"]["enum"].as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let partners_only: Vec<String> = registry
        .rights(RIGHTS)
        .expect("the set")
        .actions
        .iter()
        .filter(|action| xlarge_platform::entitlement::module_of(action) == "partners")
        .cloned()
        .collect();
    assert!(
        !partners_only.is_empty(),
        "the café lending names no partners action"
    );
    let depends = vec!["partners".to_string()];
    registry
        .lendable(
            "eval",
            &depends,
            &[LendsDecl {
                name: "eval.partners_only".into(),
                summary: "Partners, and nothing else".into(),
                actions: partners_only,
                rate: 600,
                days: 30,
            }],
        )
        .expect("a partners-only set");
    let workspace = seed(&db, &store, &registry, "cafe", "tr")
        .await
        .expect("a seeded workspace");
    registry
        .call(
            &workspace.ctx,
            "agents.lend",
            json!({ "rights": "eval.partners_only" }),
        )
        .await
        .expect("lent");

    let seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let seen_first = seen.clone();
    let provider = Scripted::answering(vec![
        Box::new(move |asked: &Asked| {
            let modules = modules_of(asked);
            assert_eq!(modules, vec!["partners".to_string()], "{modules:?}");
            seen_first.lock().expect("seen").push(names(asked));
            Reply::calling("tools.load", json!({ "modules": ["stock"] }))
        }),
        {
            let seen = seen.clone();
            Box::new(move |asked: &Asked| {
                seen.lock().expect("seen").push(names(asked));
                Reply::saying("done")
            })
        },
    ]);
    let answered = turn::ask_after(
        &registry,
        &workspace.ctx,
        &provider,
        "show stock",
        "eval.partners_only",
        turn::Before::default(),
    )
    .await
    .expect("an answer");
    match &answered.steps[0].outcome {
        Outcome::Refused { code } => assert_eq!(code, "agent.unknown_module"),
        other => panic!("{other:?}"),
    }
    {
        let seen_now = seen.lock().expect("seen");
        assert_eq!(seen_now.len(), 2, "{seen_now:?}");
        assert!(!seen_now[0].iter().any(|name| name == "partners.list"));
        assert_eq!(seen_now[0], seen_now[1], "a forged call loaded a module");
    }

    let seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let seen_first = seen.clone();
    let provider = Scripted::answering(vec![
        Box::new(move |asked: &Asked| {
            seen_first.lock().expect("seen").push(names(asked));
            Reply::calling("tools.load", json!({ "modules": ["partners", "stock"] }))
        }),
        {
            let seen = seen.clone();
            Box::new(move |asked: &Asked| {
                seen.lock().expect("seen").push(names(asked));
                Reply::saying("done")
            })
        },
    ]);
    let answered = turn::ask_after(
        &registry,
        &workspace.ctx,
        &provider,
        "show partners and stock",
        "eval.partners_only",
        turn::Before::default(),
    )
    .await
    .expect("an answer");
    match &answered.steps[0].outcome {
        Outcome::Refused { code } => assert_eq!(code, "agent.unknown_module"),
        other => panic!("{other:?}"),
    }
    {
        let seen_now = seen.lock().expect("seen");
        assert!(
            !seen_now[1].iter().any(|name| name == "partners.list"),
            "a mixed call loaded the allowed module: {:?}",
            seen_now[1]
        );
    }

    let agent = workspace
        .ctx
        .lent_to_an_agent(xlarge_platform::lending::Lent {
            id: "lending:cafe".into(),
            rights: RIGHTS.into(),
        });
    let full = turn::tools_for(&registry, &agent, registry.rights(RIGHTS).expect("the set"));
    let modules = full
        .iter()
        .find(|tool| tool.name == "tools.load")
        .and_then(|tool| tool.input["properties"]["modules"]["items"]["enum"].as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    assert!(modules.len() >= 5, "{modules:?}");
    let five = modules[..5].to_vec();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let five_for_call = five.clone();
    let seen_first = seen.clone();
    let provider = Scripted::answering(vec![
        Box::new(move |asked: &Asked| {
            seen_first.lock().expect("seen").push(names(asked));
            Reply::calling("tools.load", json!({ "modules": five_for_call.clone() }))
        }),
        {
            let seen = seen.clone();
            Box::new(move |asked: &Asked| {
                seen.lock().expect("seen").push(names(asked));
                Reply::saying("done")
            })
        },
    ]);
    let answered = turn::ask_after(
        &registry,
        &workspace.ctx,
        &provider,
        "load five",
        RIGHTS,
        turn::Before::default(),
    )
    .await
    .expect("an answer");
    match &answered.steps[0].outcome {
        Outcome::Refused { code } => assert_eq!(code, "agent.too_many_modules"),
        other => panic!("{other:?}"),
    }
    {
        let seen_now = seen.lock().expect("seen");
        assert!(
            !seen_now[1].iter().any(|name| name == "partners.list"),
            "{:?}",
            seen_now[1]
        );
    }

    let provider = Scripted::answering(vec![
        Box::new(|asked: &Asked| {
            let got = names(asked);
            assert!(!got.iter().any(|name| name == "partners.list"), "{got:?}");
            Reply::calling("tools.load", json!({ "modules": ["partners"] }))
        }),
        Box::new(|asked: &Asked| {
            let got = names(asked);
            assert!(got.iter().any(|name| name == "partners.list"), "{got:?}");
            let report = asked
                .tools
                .iter()
                .find(|tool| tool.name == "report.run")
                .expect("report.run");
            assert!(report.summary.contains("partners table=partner"));
            Reply::saying("done")
        }),
    ]);
    let answered = turn::ask_after(
        &registry,
        &workspace.ctx,
        &provider,
        "list partners",
        RIGHTS,
        turn::Before::default(),
    )
    .await
    .expect("the load");
    assert!(
        matches!(answered.steps[0].outcome, Outcome::Done { .. }),
        "{:?}",
        answered.steps[0].outcome
    );
    let provider = Scripted::answering(vec![Box::new(|asked: &Asked| {
        let got = names(asked);
        assert!(!got.iter().any(|name| name == "partners.list"), "{got:?}");
        assert!(got.iter().any(|name| name == "tools.load"));
        Reply::saying("done")
    })]);
    turn::ask_after(
        &registry,
        &workspace.ctx,
        &provider,
        "list partners again",
        RIGHTS,
        turn::Before::default(),
    )
    .await
    .expect("a fresh ask");
}

/// A real run's loop, reproduced: a model repeats a call that cannot succeed.
/// It is told the valid choices with the first refusal, the second ends the
/// ask, and the harness keeps the code of every call (spec 148, test 3).
#[tokio::test]
async fn a_call_that_cannot_succeed_is_told_what_is_valid_and_stopped_after_two_tries() {
    use xlarge_platform::agents::provider::{Reply, Scripted};

    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let workspace = seed(&db, &store, &registry, "cafe", "en")
        .await
        .expect("a seeded workspace");
    let provider = Scripted::new(
        (0..10)
            .map(|_| Reply::calling("report.run", json!({ "source": "quotes" })))
            .collect(),
    );
    let answered = turn::ask_after(
        &registry,
        &workspace.ctx,
        &provider,
        "how many quotes",
        RIGHTS,
        turn::Before::default(),
    )
    .await
    .expect("an answer");
    assert_eq!(answered.stopped.as_deref(), Some("agent.repeated_failure"));
    assert_eq!(provider.sent().len(), 2, "no third request");
    let traces = step_traces(&answered);
    assert_eq!(traces.len(), 2, "the same refusal ended the ask");
    let refused = &traces[0].outcome;
    assert!(
        traces
            .iter()
            .all(|step| step.tool == "report.run" && &step.outcome == refused),
        "{traces:?}"
    );
    // The second request carried the hint with the refusal.
    let told = answered
        .sent_record
        .as_ref()
        .and_then(|sent| sent.calls.first())
        .map(|call| call.told.clone())
        .expect("the first refusal");
    assert_eq!(told["refused"], refused.as_str());
    assert_eq!(told["field"], "source");
    let valid = told["valid"].as_str().unwrap_or_default();
    assert!(valid.contains("sales"), "{told}");
    assert!(valid.contains("partners"), "{told}");
}

/// A malformed draft fails on the person's press and ends the request.
#[tokio::test]
async fn a_failed_quote_press_stops_before_another_call() {
    use xlarge_platform::agents::provider::{Reply, Scripted};

    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry().expect("a registry");
    eval_rights(&mut registry).expect("the evaluation's rights");
    similar::understand(Arc::new(StandIn));
    let workspace = seed(&db, &store, &registry, "cafe", "tr")
        .await
        .expect("a seeded workspace");
    let provider = Scripted::new(
        (0..10)
            .map(|_| {
                Reply::calling(
                    "sales.create_quote",
                    json!({ "customer": "@n1", "items": 3 }),
                )
            })
            .collect(),
    );
    // turkish-on-purpose: the question is the person's own words, the thing being measured.
    let answered = evaluate_ask(
        &registry,
        &workspace.ctx,
        &provider,
        "Kafe Ada için 3 latte teklifi hazırla",
        "tr",
        "sales.create_quote",
    )
    .await
    .expect("an answer");
    assert_eq!(answered.stopped.as_deref(), Some("action.bad_input"));
    assert_eq!(provider.sent().len(), 1);
    let traces = step_traces(&answered);
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].outcome, "action.bad_input");
    let offered = answered
        .sent_record
        .as_ref()
        .map(|sent| sent.tools.clone())
        .unwrap_or_default();
    assert!(
        !offered.iter().any(|tool| tool == "sales.create_quote"),
        "the action is not on the request that refused it: {offered:?}"
    );
    for tool in ["report.run", "screen.open", "tools.load"] {
        assert!(offered.iter().any(|name| name == tool), "{offered:?}");
    }
}
