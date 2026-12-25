//! Approval gates by class, over the whole build (spec 211 §3).
//!
//! The boot test: every write that moves money, binds in law, or sends mail,
//! SMS or WhatsApp out of the workspace is in a class (`[gates]` in its
//! module's `module.toml`), or asks to be confirmed, and none of them is
//! script-safe. And the behaviour it keeps: an agent, under a lending or on
//! this machine with none, runs no gated action, its call is kept as a
//! proposal and nothing else is written (`proposal_walks.rs` walks the
//! approval), while a person's own session runs it as before. What an agent's
//! write reaches decides too: posting, paying, spending, sending or
//! publishing refuses it there, walked over every write of the build.
//!
//! The laboratory's `lab_results.approve`, `lab_samples.decide` and a
//! report's release live in the xlarge-lims vertical, whose own boot test
//! holds the same rule.
#![cfg(test)]

mod spoken;

use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::lending::Lent;
use xlarge_platform::registry::{ActionKind, Gate, Registry};

use crate::walk_helpers::{Fixture, ready};

/// The modules whose every write moves money or binds in law (spec 211 §3).
/// `einvoice` is not in this build: named, so a module added under that name
/// is held to the rule from its first write.
const WHOLE_MODULES: [&str; 7] = [
    "bank",
    "payment",
    "invoice",
    "edocument",
    "einvoice",
    "esign",
    "payroll",
];

/// The writes elsewhere that send mail, SMS or WhatsApp out of the workspace:
/// each queues a mail (`outgoing::queue`), calls an SMS gateway or Meta, or
/// posts a letter.
const SENDERS: &[&str] = &[
    "crm.send_whatsapp",
    "communication.sms_send",
    "communication.sms_send_many",
    "communication.social_post",
    "campaigns.send_due",
    "campaigns.start_trial",
    "campaigns.send_sms_campaign",
    "company_events.send_due",
    "purchase.send_order",
    "purchase.send_rfq",
    "recruitment.send_survey",
    "recruitment.reply",
    "recall.tell",
    "meetings.send_reminders",
    "pos.sms_receipt",
    "website.tell_waiting",
    "website.remind_carts",
    "livechat.transcript",
    "lunch.send",
    "documents.post_letter",
    "customer_portal.request_quote_code",
    "mail.send",
    "mail.send_draft",
    "mail.again",
    "mail.try_server",
    "mail.post_group",
    "mail.decide_group",
    "rating.ask",
    "reports.deliver",
    "reports.write_schedule",
    "reports.resume_schedule",
    "auth.send_digest",
    "identity.invite",
    "automation.put",
    "automation.set",
];

/// The writes elsewhere that pay, post to the books or spend the workspace's
/// credits. What an agent's write reaches decides the
/// rest (`xlarge_platform::gate::reached`); these are named so the agent's
/// call is a proposal a person approves rather than a refusal.
const PAYERS: &[&str] = &[
    "purchase.approve",
    "purchase.enter_invoice",
    "purchase.debit_note",
    "purchase.hold_bill",
    "purchase.post_intercompany",
    "purchase.record_payment",
    "purchase.void_payment",
    "purchase.return_to_supplier",
    "expense.approve",
    "expense.pay",
    "expense.grant_advance",
    "expense.settle_advance",
    "expense.reinvoice",
    "loyalty.top_up",
    "loyalty.earn",
    "loyalty.redeem_reward",
    "loyalty.issue_code",
    "loyalty.apply",
    "crm.mine",
    "crm.reveal_visitor",
];

/// The writes elsewhere that say where the workspace's money goes: the bank
/// account a supplier is paid into.
const PAYEES: &[&str] = &["partners.add_bank", "partners.archive_bank"];

/// Whether a write's name says it deletes: a person says yes to that too.
fn deletes(name: &str) -> bool {
    let verb = name.split_once('.').map_or(name, |(_, verb)| verb);
    ["delete", "erase", "purge", "destroy"]
        .iter()
        .any(|word| verb.contains(word))
}

/// Everything this registry holds against §3, one line each: a write of a
/// whole module, a sender, a payer or a deletion left `Gate::None`, a gated
/// action a script could be granted, and a sender or payer this build no
/// longer has.
fn held_wrong(registry: &Registry) -> Vec<String> {
    let mut wrong = Vec::new();
    for def in registry.iter() {
        let module = xlarge_platform::entitlement::module_of(def.name);
        if def.kind == ActionKind::Write
            && WHOLE_MODULES.contains(&module)
            && !registry.is_gated(def)
        {
            wrong.push(format!("{} is Gate::None", def.name));
        }
        if def.kind == ActionKind::Write && deletes(def.name) && !registry.is_gated(def) {
            wrong.push(format!("{} deletes and is Gate::None", def.name));
        }
        if registry.is_gated(def) && def.script_safe {
            wrong.push(format!("{} is gated and script-safe", def.name));
        }
    }
    for name in SENDERS.iter().chain(PAYERS).chain(PAYEES) {
        match registry.get(name) {
            Ok(def) if registry.is_gated(def) => {}
            Ok(_) => wrong.push(format!("{name} is Gate::None")),
            Err(_) => wrong.push(format!("{name} is no action of this build")),
        }
    }
    wrong
}

/// **The boot test**: the build's registry, as the server builds it, holds
/// nothing against §3. Each missing one is named in the failure.
#[test]
fn every_money_legal_and_outgoing_write_is_gated() {
    let registry = crate::modules::registry().expect("the build's registry");
    let wrong = held_wrong(&registry);
    assert!(
        wrong.is_empty(),
        "spec 211 §3 says only a person runs these:\n{}",
        wrong.join("\n")
    );
    for (name, gate) in [
        ("invoice.send", Gate::Outgoing),
        ("payment.save", Gate::Money),
        ("esign.sign", Gate::Legal),
        ("crm.send_whatsapp", Gate::Outgoing),
    ] {
        assert_eq!(registry.gate(name), gate, "{name}");
    }
}

/// **The boot test goes red with one money write ungated**: the invoice
/// module's own actions under its own table, with `invoice.send` taken out.
#[test]
fn the_boot_test_is_red_when_a_money_write_is_ungated() {
    let mut registry = Registry::new();
    registry
        .add(xlarge_module_invoice::actions::definitions())
        .expect("the invoice module's actions");
    let mut manifest = xlarge_module_invoice::manifest().expect("its manifest");
    manifest
        .gates
        .outgoing
        .retain(|name| name != "invoice.send");
    registry
        .gate_actions(&manifest.key, &manifest.gates)
        .expect("the rest of its table");
    let wrong: Vec<String> = held_wrong(&registry)
        .into_iter()
        .filter(|line| line.starts_with("invoice."))
        .collect();
    assert_eq!(wrong, vec!["invoice.send is Gate::None".to_string()]);
}

/// **A name in `[gates]` that is no action stops the boot**, so a typo
/// cannot ungate the write it meant.
#[test]
fn a_name_in_gates_that_is_no_action_stops_the_boot() {
    let mut registry = crate::modules::registry().expect("the build's registry");
    let mut manifest = xlarge_module_invoice::manifest().expect("its manifest");
    manifest.gates.money = vec!["invoice.isue".to_string()];
    manifest.gates.outgoing.clear();
    let refused = registry
        .gate_actions(&manifest.key, &manifest.gates)
        .expect_err("a typo gates nothing");
    assert_eq!(refused.code, "registry.gate_on_no_action");
}

pub(crate) async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// An invoice issued to a customer with an address, ready to be mailed.
pub(crate) async fn issued_invoice(fixture: &Fixture, owner: &str) -> Value {
    let named = call(fixture, owner, "invoice.identity", json!({})).await;
    if named["taxNumber"].is_null() {
        fixture.sells().await;
    }
    let partner = call(
        fixture,
        owner,
        "partners.create",
        json!({ "name": "Ayse Yilmaz", "kind": "customer", "taxNumber": "10000000146",
                "firstName": "Ayse", "familyName": "Yilmaz",
                "email": "ayse@example.com", "city": "Ankara", "address": "Gul Sokak 3" }),
    )
    .await;
    let invoice = call(
        fixture,
        owner,
        "invoice.create",
        json!({ "partner": partner["id"] }),
    )
    .await;
    call(
        fixture,
        owner,
        "invoice.add_line",
        json!({ "id": invoice["id"], "description": "Analysis", "qty": "1",
                "unitPrice": "100", "vatCode": "KDV20" }),
    )
    .await;
    let now = call(
        fixture,
        owner,
        "invoice.invoice",
        json!({ "id": invoice["id"] }),
    )
    .await;
    call(
        fixture,
        owner,
        "invoice.issue",
        json!({ "id": invoice["id"], "version": now["version"] }),
    )
    .await;
    invoice
}

/// A lending of this set to an agent of the person `ctx` is, as the consent
/// screen writes one: thirty days, the set's own name. What the registry
/// spends a call of before it keeps a proposal.
pub(crate) async fn lent(fixture: &Fixture, ctx: &Ctx, rights: &str) -> Lent {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let id = format!("lent_{}", rights.replace('.', "_"));
    handle
        .conn()
        .query(
            "CREATE type::record('lending', $id) SET person = $person, rights = $rights,
                rate = 120, lent_at = time::now(), until = time::now() + 30d",
        )
        .bind(("id", id.clone()))
        .bind(("person", ctx.actor().to_string()))
        .bind(("rights", rights.to_string()))
        .await
        .expect("a lending")
        .check()
        .expect("a lending written");
    Lent {
        id,
        rights: rights.to_string(),
    }
}

/// The rows of the tables a gated action would write when it runs, as text.
async fn written(fixture: &Fixture) -> String {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut rows = Vec::new();
    for table in ["invoice_sent", "payment_provider", "mail", "invoice"] {
        let mut response = handle
            .conn()
            .query("SELECT * FROM type::table($table)")
            .bind(("table", table.to_string()))
            .await
            .expect("a read");
        let found: Vec<Value> = response.take(0).unwrap_or_default();
        rows.push(json!({ table: found }));
    }
    serde_json::to_string(&rows).expect("text")
}

/// The three gated calls of spec 211's box, each with the module's write set
/// an agent would be lent and an input a person's call would take.
pub(crate) fn the_three(invoice: &Value) -> [(&'static str, &'static str, Value); 3] {
    [
        (
            "invoice.send",
            "invoice.agent_writes",
            json!({ "id": invoice["id"] }),
        ),
        (
            "payment.save",
            "payment.agent_writes",
            json!({ "kind": "iyzico", "enabled": true, "version": 0,
                    "apiKey": "iyzi-key", "secret": "iyzi-secret" }),
        ),
        ("esign.sign", "esign.agent_writes", json!({})),
    ]
}

/// **An agent under a lending runs no gated action**: each call is kept as a
/// proposal a person approves (spec 211 §3, `proposal_walks.rs`), and
/// nothing else is written: no mail, no key, no invoice changed. The chain
/// gains the proposal's own entry and nothing more. (Until spec 211's second
/// half the call was refused with `agent.needs_the_person`; the name is
/// the server's, and "refused" now means refused the run.)
#[tokio::test]
async fn an_agent_with_a_lending_is_refused_every_gated_action_and_nothing_is_written() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let invoice = issued_invoice(&fixture, &owner).await;
    let registry = crate::modules::registry().expect("the build's registry");
    let ctx = Ctx::open(&fixture.db, &fixture.files, fixture.tenant.as_str(), &owner)
        .await
        .expect("the owner's session");
    let before = written(&fixture).await;
    let entries = crate::proposal_walks::entries(&fixture).await;
    for (action, rights, input) in the_three(&invoice) {
        let agent = ctx.lent_to_an_agent(lent(&fixture, &ctx, rights).await);
        let proposed = registry
            .call(&agent, action, input)
            .await
            .expect("kept as a proposal");
        assert_eq!(
            proposed["status"], "waiting_for_approval",
            "{action}: {proposed}"
        );
        assert!(proposed["proposal"].is_string(), "{action}: {proposed}");
    }
    assert_eq!(written(&fixture).await, before, "nothing was written");
    let added: Vec<Value> = crate::proposal_walks::entries(&fixture)
        .await
        .into_iter()
        .skip(entries.len())
        .collect();
    let actions: Vec<&str> = added
        .iter()
        .map(|entry| entry["action"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        actions,
        vec!["invoice.send", "payment.save", "esign.sign"],
        "{added:?}"
    );
    for entry in &added {
        assert_eq!(entry["kind"], "agent", "{entry}");
        assert_eq!(entry["subject_kind"], "proposal", "{entry}");
    }
    // The key an agent sent is kept for the run, never in the chain.
    assert!(
        !serde_json::to_string(&added)
            .expect("text")
            .contains("iyzi-secret")
    );
}

/// **A person's own session runs the same as before**: the invoice is mailed
/// and the key is kept; the signature reaches the module's own answer (a core
/// build wires no report to sign), never the agent's refusal.
#[tokio::test]
async fn a_persons_session_runs_the_gated_actions_as_before() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let invoice = issued_invoice(&fixture, &owner).await;
    let registry = crate::modules::registry().expect("the build's registry");
    let ctx = Ctx::open(&fixture.db, &fixture.files, fixture.tenant.as_str(), &owner)
        .await
        .expect("the owner's session");
    let [send, save, sign] = the_three(&invoice);
    let sent = registry
        .call(&ctx, send.0, send.2)
        .await
        .expect("the invoice is mailed");
    assert_eq!(sent["address"], "ayse@example.com", "{sent}");
    let saved = registry
        .call(&ctx, save.0, save.2)
        .await
        .expect("the key is kept");
    assert!(saved["providers"].is_array(), "{saved}");
    if let Err(err) = registry.call(&ctx, sign.0, sign.2).await {
        assert!(
            !err.code.starts_with("agent.") && err.code != "action.not_allowed",
            "{}",
            err.code
        );
    }
}

/// A token for the owner's agent on this machine, as `xlarge user
/// agent-token` issues one: the owner's whole authority, and no lending.
pub(crate) async fn local_agent(fixture: &Fixture) -> String {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    xlarge_platform::identity::issue_agent_session(&handle, "owner@example.com")
        .await
        .expect("an agent's session")
        .token
}

/// **An agent on this machine, with no lending, runs no gated action
/// either**: its token carries its person's whole
/// authority, and still each money, legal or outgoing call, and a deletion
/// that asks to be confirmed, is kept as a proposal and nothing else is
/// written. Its person approves one, and it runs as them.
#[tokio::test]
async fn a_local_agent_without_a_lending_only_proposes_every_gated_action() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let invoice = issued_invoice(&fixture, &owner).await;
    let draft = call(
        &fixture,
        &owner,
        "invoice.create",
        json!({ "partner": invoice["partner"] }),
    )
    .await;
    let agent = local_agent(&fixture).await;
    let before = written(&fixture).await;
    let mut proposals = Vec::new();
    let [send, save, sign] = the_three(&invoice);
    for (action, input) in [
        (send.0, send.2),
        (save.0, save.2),
        (sign.0, sign.2),
        ("invoice.delete_draft", json!({ "id": draft["id"] })),
    ] {
        let proposed = call(&fixture, &agent, action, input).await;
        assert_eq!(
            proposed["status"], "waiting_for_approval",
            "{action}: {proposed}"
        );
        proposals.push(proposed["proposal"].as_str().expect("an id").to_string());
    }
    assert_eq!(written(&fixture).await, before, "nothing was written");
    let added: Vec<Value> = crate::proposal_walks::entries(&fixture)
        .await
        .into_iter()
        .filter(|entry| entry["subject_kind"] == "proposal")
        .collect();
    assert_eq!(added.len(), 4, "{added:?}");
    for entry in &added {
        assert_eq!(entry["kind"], "agent", "{entry}");
        assert!(entry["lending"].is_null(), "{entry}");
    }

    let approved = call(
        &fixture,
        &owner,
        "agents.proposal_approve",
        json!({ "proposal": proposals[0] }),
    )
    .await;
    assert_eq!(approved["ran"], "done", "{approved}");
    assert_eq!(
        approved["answer"]["address"], "ayse@example.com",
        "{approved}"
    );
}

/// How many mails are queued to `address`, and the owners of every saved
/// automation rule.
async fn mailed_and_ruled(fixture: &Fixture, address: &str) -> (i64, Vec<String>) {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query(
            "RETURN count(SELECT VALUE id FROM mail WHERE address = $address AND state != 'draft');
             SELECT VALUE record::id(owner) FROM automation_rule;",
        )
        .bind(("address", address.to_string()))
        .await
        .expect("a read");
    let mailed: Option<i64> = response.take(0).expect("a count");
    let owners: Vec<String> = response.take(1).expect("owners");
    (mailed.unwrap_or(0), owners)
}

/// The version of automation rule `id`, as the database keeps it.
async fn rule_version(fixture: &Fixture, id: &str) -> i64 {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT VALUE version FROM ONLY type::record('automation_rule', $id)")
        .bind(("id", id.to_string()))
        .await
        .expect("a read");
    let version: Option<i64> = response.take(0).expect("a version");
    version.expect("the rule")
}

/// **A rule an agent writes is a proposal its person approves**:
/// a rule runs as its author's standing word, so the owner's agent on this
/// machine saving one that mails out of the workspace would send by itself
/// on every later write. Its `automation.put` is kept as a proposal, no rule
/// is saved and nothing is mailed; the owner approves, the rule is theirs,
/// and the agent's next write sets it off as a person's word. The same for a
/// schedule rule and `automation.due`, and for turning a rule back on.
#[tokio::test]
async fn an_agents_rule_is_proposed_and_sends_nothing() {
    const OUTSIDER: &str = "outsider@example.net";
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let agent = local_agent(&fixture).await;
    let owner_id = Ctx::open(&fixture.db, &fixture.files, fixture.tenant.as_str(), &owner)
        .await
        .expect("the owner's session")
        .actor()
        .to_string();
    let mail = json!([{ "kind": "mail", "address": OUTSIDER,
                        "subject": "Hello {name}", "body": "Welcome {name}" }]);

    let created = call(
        &fixture,
        &agent,
        "automation.put",
        json!({ "name": "Greet a partner", "model": "partner", "when": "created",
                "actions": mail }),
    )
    .await;
    assert_eq!(created["status"], "waiting_for_approval", "{created}");
    assert_eq!(mailed_and_ruled(&fixture, OUTSIDER).await, (0, vec![]));
    call(
        &fixture,
        &agent,
        "partners.create",
        json!({ "name": "Acme", "kind": "customer" }),
    )
    .await;
    assert_eq!(
        mailed_and_ruled(&fixture, OUTSIDER).await,
        (0, vec![]),
        "no rule, no mail"
    );

    let approved = call(
        &fixture,
        &owner,
        "agents.proposal_approve",
        json!({ "proposal": created["proposal"] }),
    )
    .await;
    assert_eq!(approved["ran"], "done", "{approved}");
    assert_eq!(
        mailed_and_ruled(&fixture, OUTSIDER).await,
        (0, vec![owner_id.clone()]),
        "the owner's rule"
    );
    call(
        &fixture,
        &agent,
        "partners.create",
        json!({ "name": "Globex", "kind": "customer" }),
    )
    .await;
    assert_eq!(
        mailed_and_ruled(&fixture, OUTSIDER).await.0,
        1,
        "the owner's rule sends as their word"
    );

    let scheduled = call(
        &fixture,
        &agent,
        "automation.put",
        json!({ "name": "Every hour", "model": "partner", "when": "schedule",
                "everySeconds": 3600, "actions": mail }),
    )
    .await;
    assert_eq!(scheduled["status"], "waiting_for_approval", "{scheduled}");
    call(&fixture, &agent, "automation.due", json!({})).await;
    assert_eq!(
        mailed_and_ruled(&fixture, OUTSIDER).await,
        (1, vec![owner_id.clone()]),
        "no schedule, no mail"
    );
    let approved = call(
        &fixture,
        &owner,
        "agents.proposal_approve",
        json!({ "proposal": scheduled["proposal"] }),
    )
    .await;
    assert_eq!(approved["ran"], "done", "{approved}");
    call(&fixture, &agent, "automation.due", json!({})).await;
    let (mailed, owners) = mailed_and_ruled(&fixture, OUTSIDER).await;
    assert_eq!(mailed, 2, "the owner's schedule sends");
    assert_eq!(owners, vec![owner_id.clone(), owner_id.clone()]);

    let rules = call(&fixture, &owner, "automation.rules", json!({})).await;
    let rule = rules["rows"][0]["id"].as_str().expect("a rule").to_string();
    let off = call(
        &fixture,
        &owner,
        "automation.set",
        json!({ "id": rule, "version": rule_version(&fixture, &rule).await, "enabled": false }),
    )
    .await;
    assert_eq!(off["enabled"], false, "{off}");
    let on = call(
        &fixture,
        &agent,
        "automation.set",
        json!({ "id": rule, "version": rule_version(&fixture, &rule).await, "enabled": true }),
    )
    .await;
    assert_eq!(on["status"], "waiting_for_approval", "{on}");
    let listed = call(&fixture, &owner, "automation.rules", json!({})).await;
    assert_eq!(listed["rows"][0]["enabled"], false, "{listed}");
}

/// What has left the workspace or moved money, as counts: entries in the
/// books, mail that is not a draft, credits spent, card charges and payment
/// attempts, and what is on the public site.
async fn left_the_workspace(fixture: &Fixture) -> Value {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut counted = serde_json::Map::new();
    for (name, query) in [
        ("journal_entry", "SELECT VALUE id FROM journal_entry"),
        ("mail", "SELECT VALUE id FROM mail WHERE state != 'draft'"),
        (
            "credit_entry",
            "SELECT VALUE id FROM credit_entry WHERE credits < 0",
        ),
        ("card_charge", "SELECT VALUE id FROM card_charge"),
        (
            "payment_transaction",
            "SELECT VALUE id FROM payment_transaction",
        ),
        ("page", "SELECT VALUE id FROM page WHERE published = true"),
        (
            "shop_listing",
            "SELECT VALUE id FROM shop_listing WHERE published = true",
        ),
        (
            "blog_post",
            "SELECT VALUE id FROM blog_post WHERE published_at != NONE",
        ),
        (
            "job_posting",
            "SELECT VALUE id FROM job_posting WHERE published = true",
        ),
        ("forum", "SELECT VALUE id FROM forum WHERE published = true"),
        (
            "website_partner",
            "SELECT VALUE id FROM website_partner WHERE published = true",
        ),
        (
            "customer_reference",
            "SELECT VALUE id FROM customer_reference WHERE published = true",
        ),
    ] {
        let mut response = handle
            .conn()
            .query(format!("RETURN count({query})"))
            .await
            .expect("a count");
        let count: Option<i64> = response.take(0).expect("a number");
        counted.insert(name.to_string(), json!(count.unwrap_or(0)));
    }
    Value::Object(counted)
}

/// **What an agent's write does decides it, though no list names it**:
/// the owner's agent may draft a page and a blog post,
/// and is refused where either would go on the public site, with nothing
/// published. The owner publishes the same page. A write that pays or spends
/// credits in purchase, expense, loyalty and crm is kept as a proposal.
#[tokio::test]
async fn an_agent_drafts_on_the_site_and_is_refused_where_it_would_publish() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let agent = local_agent(&fixture).await;
    let before = left_the_workspace(&fixture).await;

    let page = call(
        &fixture,
        &agent,
        "website.create",
        json!({ "slug": "about", "title": "About us" }),
    )
    .await;
    let (status, refused) = fixture
        .post(
            json!({ "surfaceId": "", "action": "website.update",
                    "context": { "id": page["id"], "version": page["version"], "published": true } }),
            Some(&agent),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "agent.needs_the_person", "{refused}");

    let blog = call(
        &fixture,
        &agent,
        "website.create_blog",
        json!({ "name": "News", "slug": "news" }),
    )
    .await;
    let post = json!({ "blog": blog["id"], "title": "Open on Sunday", "slug": "sunday",
                       "body": "We open on Sunday." });
    let mut published = post.clone();
    published["publishedAt"] = json!("2026-12-01T09:00:00Z");
    let (status, refused) = fixture
        .post(
            json!({ "surfaceId": "", "action": "website.create_post", "context": published }),
            Some(&agent),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "agent.needs_the_person", "{refused}");
    call(&fixture, &agent, "website.create_post", post).await;
    assert_eq!(
        left_the_workspace(&fixture).await,
        before,
        "nothing went out"
    );

    let now = call(&fixture, &owner, "website.get", json!({ "id": page["id"] })).await;
    let shown = call(
        &fixture,
        &owner,
        "website.update",
        json!({ "id": page["id"], "version": now["version"], "published": true }),
    )
    .await;
    assert_eq!(shown["published"], true, "{shown}");

    for action in [
        "purchase.record_payment",
        "purchase.enter_invoice",
        "expense.grant_advance",
        "loyalty.top_up",
        "loyalty.earn",
        "crm.mine",
    ] {
        let proposed = call(&fixture, &agent, action, json!({})).await;
        assert_eq!(
            proposed["status"], "waiting_for_approval",
            "{action}: {proposed}"
        );
    }
}

/// **Over every write of the build**: the owner's agent on this machine calls
/// each with what an empty form sends. Every gated one, a deletion that asks
/// to be confirmed among them, answers a proposal, or the refusal an agent
/// meets at what only a person or a customer does; whatever the rest do,
/// nothing is posted, paid, spent, sent or published.
#[tokio::test]
async fn every_write_an_agent_calls_is_a_proposal_or_moves_nothing() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    issued_invoice(&fixture, &owner).await;
    let registry = crate::modules::registry().expect("the build's registry");
    let token = local_agent(&fixture).await;
    let agent = Ctx::open(&fixture.db, &fixture.files, fixture.tenant.as_str(), &token)
        .await
        .expect("the agent's session");
    let before = left_the_workspace(&fixture).await;
    let mut wrong = Vec::new();
    let mut writes = 0;
    for def in registry.iter() {
        if def.kind != ActionKind::Write {
            continue;
        }
        writes += 1;
        let answer = tokio::time::timeout(
            xlarge_platform::db::TEST_BUDGET,
            registry.call(&agent, def.name, json!({})),
        )
        .await
        .unwrap_or_else(|_| panic!("{} did not answer", def.name));
        let proposed = matches!(&answer, Ok(answer) if answer["status"] == "waiting_for_approval");
        // Or refused before it would be kept: what only a person at their
        // own keyboard does, or only a customer through the portal.
        let refused = matches!(&answer, Err(err) if err.status == 403);
        if registry.is_gated(def) && !proposed && !refused {
            wrong.push(format!("{} is gated and answered {answer:?}", def.name));
        }
        if proposed && !registry.is_gated(def) {
            wrong.push(format!("{} is not gated and was proposed", def.name));
        }
    }
    assert!(writes > 1000, "{writes} writes");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(
        left_the_workspace(&fixture).await,
        before,
        "nothing went out"
    );
}

/// The journal entries of the workspace, by id.
async fn journal_entries(fixture: &Fixture) -> Vec<Value> {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT VALUE id FROM journal_entry")
        .await
        .expect("a read");
    response.take(0).unwrap_or_default()
}

/// **An agent may not have the machine run a gated job**.
/// `jobs.run_now` is an ungated write, and the job it moves runs
/// at the next tick as the machine, where no agent's fence is: so an agent
/// pressing `accounting.post`'s job had the ledger posted that it could only
/// have proposed itself. Its ask is refused where the job would post, pay or
/// send, and the job keeps its time; a person's own session asks as before,
/// and an ungated job is still the agent's to ask for.
#[tokio::test]
async fn an_agent_may_not_have_the_machine_run_a_gated_job() {
    use xlarge_platform::jobs;

    let fixture = ready().await;
    let timezone = crate::background::declare_the_jobs(&fixture.db, &fixture.tenant)
        .await
        .expect("the platform's jobs");
    let owner = fixture.owner().await;
    issued_invoice(&fixture, &owner).await;
    let agent = local_agent(&fixture).await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let machine = Ctx::system(&fixture.db, &fixture.files, fixture.tenant.as_str())
        .await
        .expect("the machine");
    let posting = || async {
        jobs::get(&handle, "accounting.post")
            .await
            .expect("a read")
            .expect("accounting declares its nightly post")
    };
    let before = posting().await;
    let at = before.next_run_at.expect("a time it is due");
    assert_eq!(at.format("%H:%M").to_string(), "23:30", "{at}");

    let (status, refused) = fixture
        .post(
            json!({ "surfaceId": "", "action": "jobs.run_now",
                    "context": { "key": "accounting.post" } }),
            Some(&agent),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "agent.needs_the_person", "{refused}");
    assert_eq!(refused["params"]["action"], "jobs.run_now", "{refused}");
    assert_eq!(
        posting().await.next_run_at,
        before.next_run_at,
        "a refused ask moved the job"
    );
    jobs::tick(
        &machine,
        &crate::modules::registry().expect("the build's registry"),
        &timezone,
        "runner-1",
    )
    .await
    .expect("a pass");
    assert_eq!(
        journal_entries(&fixture).await,
        Vec::<Value>::new(),
        "nothing was posted"
    );

    // An ungated job is still the agent's to ask for.
    call(
        &fixture,
        &agent,
        "jobs.run_now",
        json!({ "key": "reports.forget" }),
    )
    .await;
    let forget = jobs::get(&handle, "reports.forget")
        .await
        .expect("a read")
        .expect("the platform declares it");
    assert!(
        forget.next_run_at.expect("a time") <= chrono::Utc::now(),
        "the agent's ask of an ungated job was carried out"
    );

    // The owner's own session asks as before, and the machine posts.
    call(
        &fixture,
        &owner,
        "jobs.run_now",
        json!({ "key": "accounting.post" }),
    )
    .await;
    jobs::tick(
        &machine,
        &crate::modules::registry().expect("the build's registry"),
        &timezone,
        "runner-1",
    )
    .await
    .expect("a pass");
    assert!(
        !journal_entries(&fixture).await.is_empty(),
        "the owner's ask was carried out"
    );
}
