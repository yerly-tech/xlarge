//! What a multi-step assistant turn costs today, the code-mode baseline of
//! spec 227. Test only: the product turn, request builder and scripted model,
//! with a demo workspace of the size spec 227 names.
//!
//! Three chains are measured against one seeded workspace:
//! 1. overdue receivables this month, their total, and a CRM task for each row
//!    (report.run, invoice.receivables, partners.list, crm.create);
//! 2. stock below minimum and a purchase draft for each row
//!    (stock.replenishment, purchase.create_order);
//! 3. this month s invoices grouped by customer, top ten (report.run).
//!
//! Every request records the bytes of the product prompt, the tool definitions
//! and each tool result carried in the context. The whole request is measured
//! too, so the table shows what the three named parts leave out. Tokens are
//! bytes divided by three, as spec 193 did.
//!
//! The chains run at full, where a tool answer is carried, and at blind, the
//! company model level, where an answer is a reference and a count.

#![cfg(test)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{Datelike, Duration, NaiveDate};
use serde_json::{Value, json};

use xlarge_platform::agents::memory;
use xlarge_platform::agents::provider::{Asked, Line, Reply, Said, Scripted};
use xlarge_platform::agents::turn::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::AppError;
use xlarge_platform::error::Result;
use xlarge_platform::manifest::LendsDecl;
use xlarge_platform::registry::{ActionKind, Registry};

const RIGHTS: &str = "measure.assistant";

#[derive(Debug, Clone)]
struct Sent {
    prompt: usize,
    tools: usize,
    results: Vec<(String, usize)>,
    results_total: usize,
    total: usize,
}

impl Sent {
    fn of(asked: &Asked) -> Self {
        let mut names: HashMap<String, String> = HashMap::new();
        for said in &asked.said {
            if let Said::Model { calls, .. } = said {
                for call in calls {
                    names.insert(call.id.clone(), call.tool.clone());
                }
            }
        }
        let mut results = Vec::new();
        for said in &asked.said {
            if let Said::Tool { call, told } = said {
                let bytes = serde_json::to_vec(told).map(|body| body.len()).unwrap_or(0);
                let name = names
                    .get(call)
                    .cloned()
                    .unwrap_or_else(|| "tool".to_string());
                results.push((name, bytes));
            }
        }
        let results_total = results.iter().map(|(_, bytes)| *bytes).sum();
        Self {
            prompt: asked.preamble().len(),
            tools: serde_json::to_vec(&asked.tools)
                .map(|body| body.len())
                .unwrap_or(0),
            results,
            results_total,
            total: serde_json::to_vec(asked)
                .map(|body| body.len())
                .unwrap_or(0),
        }
    }
}

#[derive(Debug, Default, Clone)]
struct Totals {
    requests: usize,
    prompt: usize,
    tools: usize,
    results: usize,
    total: usize,
    largest: Option<(String, usize, usize)>,
}

impl Totals {
    fn add(&mut self, request: usize, sent: &Sent) {
        self.requests += 1;
        self.prompt += sent.prompt;
        self.tools += sent.tools;
        self.results += sent.results_total;
        self.total += sent.total;
        for (name, bytes) in &sent.results {
            let bigger = self
                .largest
                .as_ref()
                .is_none_or(|(_, largest, _)| *bytes > *largest);
            if bigger {
                self.largest = Some((name.clone(), *bytes, request));
            }
        }
    }

    fn tokens(&self) -> usize {
        self.total / 3
    }

    fn share(&self, part: usize) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (part as f64) * 100.0 / (self.total as f64)
        }
    }

    fn other(&self) -> usize {
        self.total
            .saturating_sub(self.prompt + self.tools + self.results)
    }
}

struct Run {
    totals: Totals,
    requests: Vec<Sent>,
    answered: turn::Answered,
}

async fn run(registry: &Registry, ctx: &Ctx, words: &str, replies: Vec<Reply>) -> Result<Run> {
    let recorder: Arc<Mutex<Vec<Sent>>> = Arc::default();
    let mut lines: Vec<Line> = Vec::new();
    for reply in replies {
        let recorder = recorder.clone();
        lines.push(Box::new(move |asked: &Asked| {
            if let Ok(mut sent) = recorder.lock() {
                sent.push(Sent::of(asked));
            }
            reply.clone()
        }));
    }
    let provider = Scripted::answering(lines);
    let mut answered = memory::converse_choosing(
        registry,
        ctx,
        &provider,
        words,
        RIGHTS,
        None,
        &[],
        Some("en"),
    )
    .await?;
    // Measure the whole request, including what is sent after each press.
    let mut steps = Vec::new();
    while let Some(review) = answered.resume.take() {
        let mut keys = review.keys.iter();
        for step in &mut answered.steps {
            if matches!(step.outcome, Outcome::Waiting) {
                let key = keys.next().expect("one key per prepared change");
                let answer = xlarge_platform::once::call(
                    registry,
                    ctx,
                    &step.action,
                    step.input.clone(),
                    Some(key),
                )
                .await?;
                step.outcome = Outcome::Done { answer };
            }
        }
        assert!(keys.next().is_none());
        steps.append(&mut answered.steps);
        answered = memory::resume(registry, ctx, &provider, &review).await?;
    }
    steps.append(&mut answered.steps);
    answered.steps = steps;
    let requests = recorder.lock().map(|sent| sent.clone()).unwrap_or_default();
    let mut totals = Totals::default();
    for (index, sent) in requests.iter().enumerate() {
        totals.add(index + 1, sent);
    }
    Ok(Run {
        totals,
        requests,
        answered,
    })
}

async fn value_id(handle: &xlarge_platform::db::Handle, query: &str) -> Result<String> {
    let mut found = handle
        .conn()
        .query(query)
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    ids.first()
        .cloned()
        .ok_or_else(|| xlarge_platform::error::AppError::internal("measure.no_id"))
}

// The demo fixture, then 200 customers and 500 invoices (199 overdue), and five
// products below their reorder minimum. The demo s own overdue invoice is the
// two hundredth, so the report limit covers the whole overdue set.
async fn seed(registry: &Registry, ctx: &Ctx) -> Result<()> {
    crate::samples::sow(ctx, "general", "en").await?;
    let handle = ctx.handle();
    let today = ctx.today().date;
    let day_of_month = |index: usize| {
        let days = today.day().max(1);
        let day = 1 + u32::try_from(index).unwrap_or(0) % days;
        NaiveDate::from_ymd_opt(today.year(), today.month(), day).unwrap_or(today)
    };
    let day_text = |day: NaiveDate| day.format("%Y-%m-%d").to_string();

    let mut customers =
        String::from("LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];");
    for index in 0..200 {
        customers.push_str(&format!(
            r#"CREATE partner:bulk{index:04} SET code = "MB{index:04}", name = "Bulk Customer {index:03}", kind = "customer", city = "Istanbul", version = 1;"#
        ));
    }
    handle
        .conn()
        .query(customers)
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;

    let all: Vec<usize> = (0..500).collect();
    for chunk in all.chunks(50) {
        let mut invoices =
            String::from("LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];");
        for index in chunk {
            let partner = index % 200;
            let written = day_text(day_of_month(*index));
            let due = if *index < 199 {
                today - Duration::days(30)
            } else {
                today + Duration::days(30)
            };
            let due = day_text(due);
            let amount = 100 + index % 900;
            invoices.push_str(&format!(
                r#"CREATE invoice:bulk{index:04} SET number = "BUL2026{index:09}", profile = "efatura", state = "draft", kind = "sale", partner = partner:bulk{partner:04}, currency = "TRY", places = 2, base_currency = "TRY", issued_on = "{written}", written_on = "{written}", due_on = "{due}", payment_days = 30, customer_name = "Bulk Customer {partner:03}", customer_country = "TR", created_by = $owner;"#
            ));
            invoices.push_str(&format!(
                r#"CREATE invoice_line:bulk{index:04} SET invoice = invoice:bulk{index:04}, position = 1, description = "Service", qty = 1dec, unit_price = {amount}dec, discount = 0dec, vat_code = "KDV20", vat_rate = 20dec;"#
            ));
            invoices.push_str(&format!(
                r#"UPDATE invoice:bulk{index:04} SET state = "issued", version += 1;"#
            ));
        }
        handle
            .conn()
            .query(invoices)
            .await
            .map_err(xlarge_platform::error::AppError::from)?
            .check()
            .map_err(xlarge_platform::error::AppError::from)?;
    }

    let location = value_id(
        handle,
        "SELECT VALUE record::id(id) FROM stock_location WHERE kind = \"internal\" ORDER BY id LIMIT 1;",
    )
    .await?;
    for index in 1..=5 {
        let sku = format!("BUL-P{index:02}");
        registry
            .call(
                ctx,
                "products.create",
                json!({ "sku": sku, "name": format!("Bulk Product {index}"), "unit": "PCS" }),
            )
            .await?;
        let mut found = handle
            .conn()
            .query(
                r#"SELECT VALUE record::id(id) FROM product WHERE sku = $sku ORDER BY id LIMIT 1;"#,
            )
            .bind(("sku", sku.clone()))
            .await
            .map_err(xlarge_platform::error::AppError::from)?
            .check()
            .map_err(xlarge_platform::error::AppError::from)?;
        let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
        let product = ids
            .first()
            .cloned()
            .ok_or_else(|| xlarge_platform::error::AppError::internal("measure.no_product"))?;
        handle.conn().query(r#"CREATE stock_move SET product = type::record("product", $product), location = type::record("stock_location", $location), qty = 2dec, reason = "receipt", by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];"#).bind(("product", product)).bind(("location", location.clone())).await.map_err(xlarge_platform::error::AppError::from)?.check().map_err(xlarge_platform::error::AppError::from)?;
        registry
            .call(
                ctx,
                "stock.set_reorder_rule",
                json!({ "sku": sku, "minQty": "10", "maxQty": "50" }),
            )
            .await?;
    }
    Ok(())
}

fn measure_rights(registry: &mut Registry) -> Result<()> {
    let mut actions: Vec<String> = registry
        .iter()
        .filter(|def| def.kind == ActionKind::Read)
        .filter(|def| {
            !xlarge_platform::permission::is_public(def.permission)
                && !xlarge_platform::permission::is_for_a_guest(def.permission)
                && !def.permission.ends_with(".portal")
                && def.permission != "platform.admin"
        })
        .filter(|def| {
            !xlarge_platform::connector::NEVER_LENT
                .iter()
                .any(|prefix| def.name.starts_with(prefix))
        })
        .map(|def| def.name.to_string())
        .collect();
    for write in ["crm.create", "purchase.create_order"] {
        actions.push(write.into());
    }
    let mut depends: Vec<String> = actions
        .iter()
        .map(|action| xlarge_platform::entitlement::module_of(action).to_string())
        .collect();
    depends.extend(
        crate::modules::manifests()?
            .into_iter()
            .map(|manifest| manifest.key),
    );
    depends.sort();
    depends.dedup();
    registry.lendable(
        "measure",
        &depends,
        &[LendsDecl {
            name: RIGHTS.into(),
            summary: "Read what a person reads, and draft a lead and a purchase order".into(),
            actions,
            rate: 600,
            days: 30,
        }],
    )
}

async fn level(handle: &xlarge_platform::db::Handle, level: &str) -> Result<()> {
    handle.conn().query(
        r#"UPSERT type::record("agent_model", "the") SET place = "local", shape = "openai", endpoint = "in-the-building", model = "measured", level = $level, version = (version ?? 0) + 1;"#
    ).bind(("level", level.to_string())).await.map_err(xlarge_platform::error::AppError::from)?.check().map_err(xlarge_platform::error::AppError::from)?;
    Ok(())
}

fn report_overdue_total(today: &str) -> Value {
    json!({
        "source": "invoice",
        "view": "number",
        "period": "this_month",
        "filters": [
            { "field": "state", "op": "eq", "value": "issued" },
            { "field": "due_on", "op": "lt", "value": today },
        ],
        "measures": [{ "fn": "sum", "field": "total" }],
    })
}

fn report_invoices_by_customer() -> Value {
    json!({
        "source": "invoice",
        "view": "table",
        "period": "this_month",
        "filters": [{ "field": "state", "op": "eq", "value": "issued" }],
        "group_by": ["customer_name"],
        "measures": [{ "fn": "sum", "field": "total" }],
        "limit": 10,
    })
}

fn chain_receivables_and_tasks(today: &str) -> Vec<Reply> {
    let mut replies = vec![
        Reply::calling(
            "tools.load",
            json!({ "modules": ["invoice", "partners", "crm"] }),
        ),
        Reply::calling("report.run", report_overdue_total(today)),
        Reply::calling("invoice.receivables", json!({ "show": "open" })),
        Reply::calling("partners.list", json!({ "limit": 20 })),
    ];
    for index in 0..4 {
        replies.push(Reply::calling(
            "crm.create",
            json!({
                "title": format!("Collect overdue invoice from Bulk Customer {index:03}"),
                "partner": format!("bulk{index:04}"),
                "note": "Overdue receivables this month",
                "priority": "high",
            }),
        ));
    }
    replies.push(Reply::saying(
        "Done: the total is reported and four tasks are open.",
    ));
    replies
}

fn chain_stock_and_purchases(supplier: &str) -> Vec<Reply> {
    let mut replies = vec![
        Reply::calling("tools.load", json!({ "modules": ["stock", "purchase"] })),
        Reply::calling("stock.replenishment", json!({})),
    ];
    for index in 1..=5 {
        replies.push(Reply::calling(
            "purchase.create_order",
            json!({
                "partner": supplier,
                "currency": "TRY",
                "note": format!("Draft for BUL-P{index:02}"),
            }),
        ));
    }
    replies.push(Reply::saying("Done: five drafts are waiting."));
    replies
}

fn chain_invoices_by_customer() -> Vec<Reply> {
    vec![
        Reply::calling("tools.load", json!({ "modules": ["invoice"] })),
        Reply::calling("report.run", report_invoices_by_customer()),
        Reply::saying("Done: the top ten customers by invoiced total."),
    ]
}

fn print_chain(level: &str, name: &str, run: &Run) {
    let totals = &run.totals;
    let largest = totals
        .largest
        .as_ref()
        .map(|(action, bytes, request)| format!("{action} {bytes} B (request {request})"))
        .unwrap_or_else(|| "none".to_string());
    println!(
        "{level}\t{name}\trequests {}\tprompt {} B\ttools {} B\tresults {} B\tother {} B\ttotal {} B\t~{} tokens\tresults {:.1}% tools {:.1}% prompt {:.1}%\tlargest {largest}",
        totals.requests,
        totals.prompt,
        totals.tools,
        totals.results,
        totals.other(),
        totals.total,
        totals.tokens(),
        totals.share(totals.results),
        totals.share(totals.tools),
        totals.share(totals.prompt)
    );
    for (index, sent) in run.requests.iter().enumerate() {
        println!(
            "{level}\t{name}\trequest {}\tprompt {} B\ttools {} B\tresults {} B\ttotal {} B",
            index + 1,
            sent.prompt,
            sent.tools,
            sent.results_total,
            sent.total
        );
    }
}

fn expect_done(run: &Run, tool_calls: usize) {
    assert!(
        run.answered.stopped.is_none(),
        "chain stopped: {:?}",
        run.answered.stopped
    );
    assert_eq!(
        run.answered.steps.len(),
        tool_calls,
        "the chain made a different number of tool calls"
    );
    for step in &run.answered.steps {
        assert!(
            matches!(step.outcome, Outcome::Done { .. }),
            "{} was not done: {:?}",
            step.action,
            step.outcome
        );
    }
}

async fn count(handle: &xlarge_platform::db::Handle, table: &str) -> Result<u64> {
    let mut found = handle
        .conn()
        .query(format!("SELECT count() AS count FROM {table} GROUP ALL;"))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .first()
        .and_then(|row| row["count"].as_u64())
        .unwrap_or(0))
}

/// The request of 2026-11-30: three multi-step chains, measured on the
/// real request builder with the scripted model, over 200 customers and 500
/// invoices.
#[tokio::test]
async fn measure_today_s_input_tokens_for_three_assistant_chains() {
    let fixture = crate::walk_helpers::ready().await;
    let token = fixture.owner().await;
    let ctx = Ctx::open(&fixture.db, &fixture.files, fixture.tenant.as_str(), &token)
        .await
        .expect("the owner context");
    let mut registry = crate::modules::registry().expect("a registry");
    measure_rights(&mut registry).expect("the measurement rights");
    seed(&registry, &ctx).await.expect("the measurement data");
    registry
        .call(&ctx, "agents.lend", json!({ "rights": RIGHTS }))
        .await
        .expect("a lending");

    let handle = ctx.handle().clone();
    let partners = count(&handle, "partner").await.expect("a partner count");
    let invoices = count(&handle, "invoice").await.expect("an invoice count");
    assert!(partners >= 200, "only {partners} partners");
    assert!(invoices >= 500, "only {invoices} invoices");
    println!("seeded\tpartners {partners}\tinvoices {invoices}");

    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let supplier = value_id(
        &handle,
        r#"SELECT VALUE record::id(id) FROM partner WHERE kind = "supplier" ORDER BY id LIMIT 1;"#,
    )
    .await
    .expect("a supplier");

    for level_name in ["full", "blind"] {
        level(&handle, level_name).await.expect("a level");
        let receivables = run(
            &registry,
            &ctx,
            "overdue receivables this month, their total, and a CRM task for each",
            chain_receivables_and_tasks(&today),
        )
        .await
        .expect("the receivables chain");
        expect_done(&receivables, 8);
        print_chain(level_name, "receivables + crm", &receivables);

        let stock = run(
            &registry,
            &ctx,
            "stock below minimum and a purchase draft for each",
            chain_stock_and_purchases(&supplier),
        )
        .await
        .expect("the stock chain");
        expect_done(&stock, 7);
        print_chain(level_name, "stock + purchase", &stock);

        let invoices = run(
            &registry,
            &ctx,
            "this month s invoices grouped by customer, top 10",
            chain_invoices_by_customer(),
        )
        .await
        .expect("the invoice chain");
        expect_done(&invoices, 2);
        print_chain(level_name, "invoices by customer", &invoices);
    }
}
