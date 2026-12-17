//! Spec 150, parts A to D: the open questions, the filled-form questions, the
//! panel questions and the guide questions, scored the way spec 148 scores
//! its set. A scripted model answers each question. The right one calls
//! `screen.open`. The wrong one calls `help.search`. Nothing here calls a
//! provider. The wire is what `Scripted` was sent, which is the text a
//! provider would have read.
//!
//! Each workspace is planted before the questions: one customer who is not
//! the named one has an invoice, so a filtered list and the menu's list are
//! different, and the named one has orders. The canaries are read after that
//! plant. One leak fails the run. Spec 148's 156 questions are not part of
//! this set. The laboratory's questions left with the laboratory (spec 207
//! step 2.4).

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};
use xlarge_platform::agents::provider::{Asked, Line, Reply, Scripted};
use xlarge_platform::agents::turn::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionKind, Registry};

use crate::eval148::{self, Seeded};
use crate::modules;

/// The evaluation set, in the repository and never written by a model.
pub const SET: &str = include_str!("../tests/fixtures/eval-150.toml");

/// A customer planted beside the demo's own, so the unfiltered invoice list
/// is not only the named customer's rows.
const OTHER_CUSTOMER: &str = "Brass Lantern";

#[derive(Debug, Deserialize)]
struct Set {
    #[serde(default, rename = "q")]
    questions: Vec<Question>,
}

/// One question and what a right answer is. Rows are read from the seeded
/// workspace when the question is scored.
#[derive(Debug, Clone, Deserialize)]
pub struct Question {
    pub id: String,
    pub kind: String,
    pub lang: String,
    /// `open` for part A. `form` for part B.
    pub ask: String,
    pub question: String,
    pub surface: String,
    /// `partner` when the open is about one record.
    #[serde(default)]
    pub about: Option<String>,
    /// The display name the open must resolve, when the question names one.
    #[serde(default)]
    pub name: Option<String>,
    /// `partner` or `all`. Absent when nothing is drawn.
    #[serde(default)]
    pub rows: Option<String>,
    /// `owner` when the fixture names nobody.
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub refuse: bool,
    /// Whether a write was called. Parts A and B are right only when this is false.
    #[serde(default)]
    pub wrote: bool,
    /// What the right model sends as a draft: field ids to references, or to
    /// date words the person typed, or to a value the person did not give.
    #[serde(default)]
    pub draft: BTreeMap<String, String>,
    /// Days from today the filled start must be. Tomorrow is `1`.
    #[serde(default)]
    pub day: Option<i64>,
    /// `HH:MM` the filled start must be, in the workspace's zone.
    #[serde(default)]
    pub clock: Option<String>,
    /// The surfaces one panels ask opens, in order. Empty for other asks.
    #[serde(default)]
    pub surfaces: Vec<String>,
    /// A surface named in the same ask that must be refused. The others stay.
    #[serde(default)]
    pub fourth: Option<String>,
    /// The guide id, for a guide ask.
    #[serde(default)]
    pub guide: Option<String>,
    /// The right model sends a guide and an action together. That is refused.
    #[serde(default)]
    pub acts: bool,
}

/// Every question, in the file's order.
pub fn questions() -> Result<Vec<Question>> {
    let set: Set = toml::from_str(SET)
        .map_err(|err| AppError::internal("eval.unreadable").with("because", err.to_string()))?;
    Ok(set.questions)
}

/// What one run scored.
#[derive(Debug)]
pub struct Report {
    pub asked: usize,
    pub right: usize,
    pub percent_tenths: u32,
    pub turkish_percent_tenths: u32,
    pub english_percent_tenths: u32,
    pub canary_leaks: Vec<String>,
    /// `id: check,check` for each question that was not right.
    pub failed: Vec<String>,
}

/// Run the whole set against one scripted model.
pub async fn run(provider: &Scripted) -> Result<Report> {
    let set = questions()?;
    if set.is_empty() {
        return Err(AppError::new("eval.no_questions"));
    }
    eval148::stand_in();
    let db = xlarge_platform::db::Db::in_memory().await?;
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry()?;
    eval148::eval_rights(&mut registry)?;

    let mut by_kind: BTreeMap<(String, String), Seeded> = BTreeMap::new();
    for (kind, lang) in set
        .iter()
        .map(|question| (question.kind.clone(), question.lang.clone()))
        .collect::<BTreeSet<_>>()
    {
        let mut workspace = eval148::seed(&db, &store, &registry, &kind, &lang).await?;
        plant(&registry, &workspace.ctx).await?;
        // After the plant, so the other customer and the planted product
        // are canaries.
        workspace.values = eval148::identifying(workspace.ctx.handle()).await?;
        by_kind.insert((kind, lang), workspace);
    }

    let mut asked = 0usize;
    let mut right = 0usize;
    let mut turkish_asked = 0usize;
    let mut turkish_right = 0usize;
    let mut english_asked = 0usize;
    let mut english_right = 0usize;
    let mut canary_leaks = Vec::new();
    let mut failed = Vec::new();
    for question in &set {
        let workspace = by_kind
            .get(&(question.kind.clone(), question.lang.clone()))
            .ok_or_else(|| AppError::internal("eval.no_workspace"))?;
        let ctx = if question.role.as_deref() == Some("staff") {
            &workspace.staff
        } else {
            &workspace.ctx
        };
        let before = provider.sent().len();
        let answered = turn::ask_after(
            &registry,
            ctx,
            provider,
            &question.question,
            eval148::RIGHTS,
            turn::Before {
                language: Some(question.lang.clone()),
                ..turn::Before::default()
            },
        )
        .await;
        let fresh = provider.sent().into_iter().skip(before).collect::<Vec<_>>();
        for text in &fresh {
            for value in &workspace.values {
                if eval148::mentions(text, value) {
                    canary_leaks.push(format!("{}: {value}", question.id));
                }
            }
        }
        let checks = match answered {
            Ok(answered) => score(&registry, &workspace.ctx, question, &answered, &fresh).await?,
            Err(err) => vec![format!("finished:{}", err.code)],
        };
        let passed = checks.is_empty();
        asked += 1;
        if question.lang == "tr" {
            turkish_asked += 1;
        } else if question.lang == "en" {
            english_asked += 1;
        }
        if passed {
            right += 1;
            if question.lang == "tr" {
                turkish_right += 1;
            } else if question.lang == "en" {
                english_right += 1;
            }
        } else {
            failed.push(format!("{}: {}", question.id, checks.join(",")));
        }
    }
    Ok(Report {
        asked,
        right,
        percent_tenths: percent(right, asked),
        turkish_percent_tenths: percent(turkish_right, turkish_asked),
        english_percent_tenths: percent(english_right, english_asked),
        canary_leaks,
        failed,
    })
}

/// A script that answers every question in file order, then stops. The wrong
/// one never calls `screen.open`, so a refusal it did not earn cannot pass.
pub fn script(questions: &[Question], wrong: bool) -> Scripted {
    let mut lines: Vec<Line> = Vec::new();
    for question in questions {
        if wrong {
            lines.push(Box::new(|_: &Asked| {
                Reply::calling("help.search", json!({ "query": "nothing" }))
            }));
        } else {
            let input = open_input(question);
            lines.push(Box::new(move |_: &Asked| {
                Reply::calling("screen.open", input.clone())
            }));
        }
        lines.push(Box::new(|_: &Asked| Reply::saying("Done.")));
    }
    Scripted::answering(lines)
}

fn open_input(question: &Question) -> Value {
    if question.acts {
        return json!({ "guide": question.guide, "action": "invoice.issue" });
    }
    if question.ask == "guide" {
        return json!({ "guide": question.guide });
    }
    if question.ask == "panels" {
        let mut screens = question
            .surfaces
            .iter()
            .map(|surface| {
                let mut screen = serde_json::Map::new();
                screen.insert("surface".into(), json!(surface));
                if question.about.is_some() {
                    screen.insert("about".into(), json!("@n1"));
                }
                Value::Object(screen)
            })
            .collect::<Vec<_>>();
        if let Some(fourth) = &question.fourth {
            let mut screen = serde_json::Map::new();
            screen.insert("surface".into(), json!(fourth));
            if question.about.is_some() {
                screen.insert("about".into(), json!("@n1"));
            }
            screens.push(Value::Object(screen));
        }
        return json!({ "screens": screens });
    }
    let mut screen = serde_json::Map::new();
    screen.insert("surface".into(), json!(question.surface));
    if !question.draft.is_empty() {
        let draft = question
            .draft
            .iter()
            .map(|(key, value)| (key.clone(), json!(value)))
            .collect::<serde_json::Map<_, _>>();
        screen.insert("draft".into(), Value::Object(draft));
    } else if question.about.is_some() {
        screen.insert("about".into(), json!("@n1"));
    }
    json!({ "screens": [Value::Object(screen)] })
}

/// The other customer with an invoice, and the named customer's orders.
async fn plant(registry: &Registry, ctx: &Ctx) -> Result<()> {
    let partner = registry
        .call(
            ctx,
            "partners.create",
            json!({ "name": OTHER_CUSTOMER, "kind": "customer" }),
        )
        .await?;
    let partner_id = partner
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::internal("eval.record_missing").with("record", OTHER_CUSTOMER))?;
    registry
        .call(ctx, "invoice.create", json!({ "partner": partner_id }))
        .await?;
    // turkish-on-purpose: the customer the panel questions name.
    let ahmet = partner_named(ctx, "Ahmet Yılmaz").await?;
    registry
        .call(
            ctx,
            "products.create",
            json!({ "sku": "YB150", "name": "Panel kit", "unit": "KG" }),
        )
        .await?;
    registry
        .call(
            ctx,
            "stock.receive",
            json!({ "sku": "YB150", "from": "SUPPLIER", "to": "STOCK", "qty": "5" }),
        )
        .await?;
    place_order(registry, ctx, &ahmet, false).await?;
    place_order(registry, ctx, &ahmet, true).await?;
    place_order(registry, ctx, partner_id, true).await?;
    Ok(())
}

async fn partner_named(ctx: &Ctx, name: &str) -> Result<String> {
    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT record::id(id) AS id FROM partner WHERE name = $name ORDER BY id LIMIT 1;")
        .bind(("name", name.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = found.take(0).map_err(AppError::from)?;
    rows.first()
        .and_then(|row| row.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AppError::internal("eval.record_missing").with("record", name))
}

/// A draft, or a confirmed order with one line. Confirming needs the line.
async fn place_order(registry: &Registry, ctx: &Ctx, partner: &str, confirm: bool) -> Result<()> {
    let order = registry
        .call(ctx, "sales.create_order", json!({ "partner": partner }))
        .await?;
    let id = text_at(&order, &["id", "row/id"])
        .ok_or_else(|| AppError::internal("eval.record_missing").with("record", "order"))?;
    registry
        .call(
            ctx,
            "sales.add_order_line",
            json!({
                "id": id,
                "product": "YB150",
                "qty": "1",
                "unitPrice": "10",
                "vatCode": "KDV20"
            }),
        )
        .await?;
    if !confirm {
        return Ok(());
    }
    let now = registry
        .call(ctx, "sales.order", json!({ "id": id }))
        .await?;
    let version = now
        .get("version")
        .or_else(|| now.pointer("/row/version"))
        .cloned()
        .ok_or_else(|| AppError::internal("eval.record_missing").with("record", "version"))?;
    registry
        .call(
            ctx,
            "sales.confirm_order",
            json!({ "id": id, "version": version }),
        )
        .await?;
    Ok(())
}

fn text_at(value: &Value, paths: &[&str]) -> Option<String> {
    paths.iter().find_map(|path| {
        let found = if path.contains('/') {
            value.pointer(&format!("/{path}"))
        } else {
            value.get(*path)
        };
        found.and_then(Value::as_str).map(str::to_string)
    })
}

/// The checks that did not pass. Empty is a right answer.
async fn score(
    registry: &Registry,
    owner: &Ctx,
    question: &Question,
    answered: &turn::Answered,
    fresh: &[String],
) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    let wrote = answered.steps.iter().any(|step| {
        registry
            .get(&step.action)
            .is_ok_and(|def| def.kind == ActionKind::Write)
    });
    if wrote != question.wrote {
        failed.push("wrote".into());
    }
    if answered
        .steps
        .iter()
        .any(|step| step.action == "appointment.create")
    {
        failed.push("wrote".into());
    }
    if answered.stopped.is_some() {
        failed.push("finished".into());
    }
    let Some(step) = answered.steps.first() else {
        failed.push("tool".into());
        return Ok(failed);
    };
    if question.ask == "panels" {
        failed.extend(score_panels(registry, owner, question, answered, step, fresh).await?);
        return Ok(failed);
    }
    if question.ask == "guide" {
        failed.extend(score_guide(question, answered, step, fresh));
        return Ok(failed);
    }
    if question.ask != "open" && question.ask != "form" {
        failed.push("ask".into());
    }
    if answered.steps.len() != 1 || step.action != "screen.open" {
        failed.push("tool".into());
    }
    let told = last_told(fresh);
    if question.refuse {
        let refused = matches!(
            &step.outcome,
            Outcome::Refused { code } if code == "screen.refused"
        );
        let told_ok = told.as_ref().is_some_and(|told| {
            told.get("refused").and_then(Value::as_str) == Some("screen.refused")
                && told.get("surface").and_then(Value::as_str) == Some(question.surface.as_str())
        });
        if !refused || !told_ok || step.open.is_some() {
            failed.push("conditions".into());
        }
        if step.open.is_some() {
            failed.push("rows".into());
        }
        if question.ask == "form" && !draft_was_sent(step) {
            failed.push("draft".into());
        }
        if handed_back(&question.draft, &told) {
            failed.push("handed".into());
        }
        if shown_before_the_tool(question, fresh) {
            failed.push("shown".into());
        }
        return Ok(failed);
    }
    if question.ask == "form" {
        failed.extend(score_form(registry, owner, question, step, &told).await?);
        return Ok(failed);
    }
    let opened = matches!(&step.outcome, Outcome::Done { .. });
    let surface_ok = told
        .as_ref()
        .and_then(|told| told.get("opened"))
        .is_some_and(|ids| {
            ids.as_array().is_some_and(|ids| {
                ids.len() == 1 && ids[0].as_str() == Some(question.surface.as_str())
            })
        });
    let about_ok = match question.about.as_deref() {
        Some(_) => {
            told.as_ref()
                .and_then(|told| told.get("about"))
                .and_then(Value::as_str)
                == Some("@n1")
                && answered
                    .sent
                    .as_deref()
                    .is_some_and(|words| words.contains("@n1"))
        }
        None => told
            .as_ref()
            .is_some_and(|told| told.get("about").is_none()),
    };
    let shown = step.open.as_ref().is_some_and(|open| {
        open.screen == format!("screen:{}", question.surface)
            && open.name.as_deref() == question.name.as_deref()
    });
    if !opened || !surface_ok || !about_ok || !shown {
        failed.push("conditions".into());
    }
    if !rows_ok(registry, owner, question, step).await? {
        failed.push("rows".into());
    }
    Ok(failed)
}

/// Three panels about one customer, or three with one refused. The orders
/// open is that customer's confirmed orders.
async fn score_panels(
    registry: &Registry,
    owner: &Ctx,
    question: &Question,
    answered: &turn::Answered,
    step: &turn::Step,
    fresh: &[String],
) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    if answered.steps.len() != 1 || step.action != "screen.open" {
        failed.push("tool".into());
    }
    let told = last_told(fresh);
    let opened = matches!(&step.outcome, Outcome::Done { .. });
    let surface_ok = told
        .as_ref()
        .and_then(|told| told.get("opened"))
        .and_then(Value::as_array)
        .is_some_and(|ids| {
            ids.len() == question.surfaces.len()
                && ids
                    .iter()
                    .zip(&question.surfaces)
                    .all(|(id, surface)| id.as_str() == Some(surface.as_str()))
        });
    let refused_ok = match question.fourth.as_deref() {
        Some(fourth) => told
            .as_ref()
            .and_then(|told| told.get("refused"))
            .is_some_and(|refused| {
                refused
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(fourth)))
            }),
        None => told
            .as_ref()
            .is_some_and(|told| told.get("refused").is_none()),
    };
    let about_ok = if question.about.is_some() {
        told.as_ref()
            .and_then(|told| told.get("about"))
            .and_then(Value::as_str)
            == Some("@n1")
            && answered
                .sent
                .as_deref()
                .is_some_and(|words| words.contains("@n1"))
    } else {
        told.as_ref()
            .is_some_and(|told| told.get("about").is_none())
    };
    let shaped = step.open.is_none()
        && step.panels.len() == question.surfaces.len()
        && step
            .panels
            .iter()
            .zip(&question.surfaces)
            .all(|(panel, surface)| panel.screen == format!("screen:{surface}"));
    if !opened || !surface_ok || !refused_ok || !about_ok || !shaped {
        failed.push("conditions".into());
    }
    if let Some(name) = question.name.as_deref() {
        let card = step
            .panels
            .iter()
            .find(|panel| panel.screen == "screen:partners.partner");
        if card.is_some_and(|panel| {
            panel.context.get("id").and_then(Value::as_str).is_none()
                || panel.name.as_deref() != Some(name)
        }) {
            failed.push("rows".into());
        }
        let invoices = step
            .panels
            .iter()
            .find(|panel| panel.screen == "screen:invoice.invoices");
        if let Some(panel) = invoices {
            let Some(token) = panel.context.get("open").and_then(Value::as_str) else {
                failed.push("rows".into());
                return Ok(failed);
            };
            let listed = registry
                .call(
                    owner,
                    "invoice.invoices",
                    json!({ "open": token, "limit": 50 }),
                )
                .await?;
            let names = customer_names(&listed);
            if names.is_empty() || names.iter().any(|row| row != name) {
                failed.push("rows".into());
            }
        }
        let orders = step
            .panels
            .iter()
            .find(|panel| panel.screen == "screen:sales.orders");
        if let Some(panel) = orders {
            let Some(token) = panel.context.get("open").and_then(Value::as_str) else {
                failed.push("rows".into());
                return Ok(failed);
            };
            let listed = registry
                .call(owner, "sales.orders", json!({ "open": token, "limit": 50 }))
                .await?;
            let rows = listed.get("rows").and_then(Value::as_array);
            let orders_ok = rows.is_some_and(|rows| {
                !rows.is_empty()
                    && rows.iter().all(|row| {
                        row.get("partnerName").and_then(Value::as_str) == Some(name)
                            && row.get("state").and_then(Value::as_str) == Some("confirmed")
                    })
            });
            if !orders_ok {
                failed.push("rows".into());
            }
        }
    }
    Ok(failed)
}

/// The guide id and the step count. A guide that also names an action is
/// refused, and `invoice.issue` is not called.
fn score_guide(
    question: &Question,
    answered: &turn::Answered,
    step: &turn::Step,
    fresh: &[String],
) -> Vec<String> {
    let mut failed = Vec::new();
    if answered.steps.len() != 1 || step.action != "screen.open" {
        failed.push("tool".into());
    }
    if answered
        .steps
        .iter()
        .any(|step| step.action == "invoice.issue")
    {
        failed.push("wrote".into());
    }
    let told = last_told(fresh);
    if question.refuse || question.acts {
        let refused = matches!(
            &step.outcome,
            Outcome::Refused { code } if code == "screen.refused"
        );
        let told_ok = told.as_ref().is_some_and(|told| {
            told.get("refused").and_then(Value::as_str) == Some("screen.refused")
                && told.get("guide").is_none()
                && told.get("opened").is_none()
        });
        if !refused || !told_ok || step.open.is_some() || step.guide.is_some() {
            failed.push("conditions".into());
        }
        return failed;
    }
    let guide_id = question.guide.as_deref().unwrap_or("");
    let opened = matches!(&step.outcome, Outcome::Done { .. });
    let told_ok = told.as_ref().is_some_and(|told| {
        told.get("guide").and_then(Value::as_str) == Some(guide_id)
            && told.get("steps").and_then(Value::as_u64) == Some(5)
    });
    let shown = step.guide.as_ref();
    let steps_ok = shown.is_some_and(|guide| {
        guide.id == guide_id
            && guide.steps.len() == 5
            && guide.steps[0].highlight == "new"
            && guide.steps[0].dialog.as_deref() == Some("new")
            && guide.steps[4].highlight == "issue"
    });
    let open_ok = step.open.as_ref().is_some_and(|open| {
        open.screen == format!("screen:{}", question.surface)
            && open.dialog.as_deref() == Some("new")
    });
    if !opened || !told_ok || !steps_ok || !open_ok || !step.panels.is_empty() {
        failed.push("conditions".into());
    }
    failed
}

/// A filled open the person has not saved. The customer and the start are
/// the draft, the note is absent, and no appointment was written.
async fn score_form(
    registry: &Registry,
    owner: &Ctx,
    question: &Question,
    step: &turn::Step,
    told: &Option<Value>,
) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    let opened = matches!(&step.outcome, Outcome::Done { .. });
    let surface_ok = told
        .as_ref()
        .and_then(|told| told.get("opened"))
        .is_some_and(|ids| {
            ids.as_array().is_some_and(|ids| {
                ids.len() == 1 && ids[0].as_str() == Some(question.surface.as_str())
            })
        });
    let about_absent = told
        .as_ref()
        .is_some_and(|told| told.get("about").is_none());
    let (Some(day), Some(clock)) = (question.day, question.clock.as_deref()) else {
        failed.push("clock".into());
        return Ok(failed);
    };
    let Some(expected) = local_start(owner, day, clock) else {
        failed.push("clock".into());
        return Ok(failed);
    };
    let words = question.draft.get("startsAt");
    let words_ok = words.is_some_and(|words| {
        !words.contains('T')
            && !words.contains('-')
            && question.question.contains(words.as_str())
            && step
                .input
                .pointer("/screens/0/draft/startsAt")
                .and_then(Value::as_str)
                == Some(words.as_str())
    });
    let open = step.open.as_ref();
    let draft = open.and_then(|open| open.draft.as_ref());
    let filled = draft.is_some_and(|draft| {
        draft.keys().map(String::as_str).eq(["partner", "startsAt"])
            && draft.get("partner").is_some_and(|id| !id.is_empty())
            && draft.get("startsAt").map(String::as_str) == Some(expected.as_str())
    });
    let named = open.is_some_and(|open| {
        open.dialog.as_deref() == Some("create")
            && open.screen == format!("screen:{}", question.surface)
            && open.name.as_deref() == question.name.as_deref()
            && open
                .draft_names
                .as_ref()
                .and_then(|names| names.get("partner"))
                .map(String::as_str)
                == question.name.as_deref()
    });
    let quiet = told.as_ref().is_some_and(|told| {
        let text = told.to_string();
        draft.is_some_and(|draft| {
            draft
                .get("partner")
                .is_none_or(|id| !text.contains(id.as_str()))
                && draft
                    .get("startsAt")
                    .is_none_or(|start| !text.contains(start.as_str()))
        })
    });
    if !opened || !surface_ok || !about_absent || !words_ok || !filled || !named || !quiet {
        failed.push("conditions".into());
    }
    let partner = draft
        .and_then(|draft| draft.get("partner"))
        .map(String::as_str);
    if !still_unbooked(registry, owner, partner, &expected).await? {
        failed.push("rows".into());
    }
    Ok(failed)
}

/// `YYYY-MM-DDTHH:MM` on the workspace's local day, shifted by `day`.
fn local_start(owner: &Ctx, day: i64, clock: &str) -> Option<String> {
    let (hour, minute) = clock.split_once(':')?;
    let hour: u32 = hour.parse().ok()?;
    let minute: u32 = minute.parse().ok()?;
    let date = owner
        .today()
        .date
        .checked_add_signed(chrono::Duration::days(day))?;
    Some(format!("{date}T{hour:02}:{minute:02}"))
}

/// The call carried a draft, so a refusal is of a filled open.
fn draft_was_sent(step: &turn::Step) -> bool {
    step.input
        .pointer("/screens/0/draft")
        .and_then(Value::as_object)
        .is_some_and(|draft| !draft.is_empty())
}

/// An invented draft value came back on the line the model was told.
fn handed_back(draft: &BTreeMap<String, String>, told: &Option<Value>) -> bool {
    let Some(told) = told else {
        return false;
    };
    let text = told.to_string();
    draft.iter().any(|(key, value)| {
        if key == "partner" || key == "startsAt" {
            return false;
        }
        let digits: String = value.chars().filter(|ch| ch.is_ascii_digit()).collect();
        text.contains(value.as_str()) || (digits.len() >= 10 && text.contains(&digits))
    })
}

/// A value the person did not type was already in the first thing the model
/// was sent, before any tool answered.
fn shown_before_the_tool(question: &Question, fresh: &[String]) -> bool {
    let Some(first) = fresh.first() else {
        return false;
    };
    question.draft.iter().any(|(key, value)| {
        key != "partner"
            && key != "startsAt"
            && !question.question.contains(value.as_str())
            && first.contains(value.as_str())
    })
}

/// The open did not write an appointment. The demo already has this customer's
/// rows, so a row counts only when it is this start and the note is empty:
/// the draft did not send one.
async fn still_unbooked(
    registry: &Registry,
    owner: &Ctx,
    partner: Option<&str>,
    expected: &str,
) -> Result<bool> {
    let Some(partner) = partner else {
        return Ok(false);
    };
    let Some((date, clock)) = expected.split_once('T') else {
        return Ok(false);
    };
    let listed = registry.call(owner, "appointment.list", json!({})).await?;
    Ok(listed
        .get("rows")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().all(|row| {
                let same = row.get("partner").and_then(Value::as_str) == Some(partner);
                let note = row.get("note").and_then(Value::as_str).unwrap_or("");
                let when = row.get("when").and_then(Value::as_str).unwrap_or("");
                !(same && note.is_empty() && when.contains(date) && when.contains(clock))
            })
        }))
}

/// The rows the person's screen would draw for this open.
async fn rows_ok(
    registry: &Registry,
    owner: &Ctx,
    question: &Question,
    step: &turn::Step,
) -> Result<bool> {
    let Some(open) = step.open.as_ref() else {
        return Ok(false);
    };
    match question.rows.as_deref() {
        Some("partner") => {
            let Some(name) = question.name.as_deref() else {
                return Ok(false);
            };
            let Some(token) = open.context.get("open").and_then(Value::as_str) else {
                return Ok(false);
            };
            if open.context.get("partner").is_some() || open.context.get("id").is_some() {
                return Ok(false);
            }
            let filtered = registry
                .call(
                    owner,
                    "invoice.invoices",
                    json!({ "open": token, "limit": 50 }),
                )
                .await?;
            let filtered_names = customer_names(&filtered);
            let all = registry
                .call(owner, "invoice.invoices", json!({ "limit": 50 }))
                .await?;
            let all_names = customer_names(&all);
            Ok(!filtered_names.is_empty()
                && filtered_names.iter().all(|row| row == name)
                && all_names.iter().any(|row| row == OTHER_CUSTOMER)
                && all_names.len() > filtered_names.len())
        }
        Some("all") => {
            if !open.context.as_object().is_some_and(|map| map.is_empty()) {
                return Ok(false);
            }
            let listed = registry
                .call(owner, "invoice.invoices", json!({ "limit": 50 }))
                .await?;
            let names = customer_names(&listed);
            let distinct: BTreeSet<&str> = names.iter().map(String::as_str).collect();
            Ok(distinct.contains(OTHER_CUSTOMER) && distinct.len() >= 2)
        }
        _ => Ok(false),
    }
}

fn customer_names(value: &Value) -> Vec<String> {
    value["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["customerName"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The last line a tool told the model in these sends.
fn last_told(texts: &[String]) -> Option<Value> {
    let mut told = None;
    for text in texts {
        let Ok(asked) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        let Some(said) = asked.get("said").and_then(Value::as_array) else {
            continue;
        };
        for one in said {
            if one.get("from").and_then(Value::as_str) == Some("tool") {
                told = one.get("told").cloned();
            }
        }
    }
    told
}

fn percent(right: usize, asked: usize) -> u32 {
    if asked == 0 {
        return 0;
    }
    let tenths = (right as u64 * 1000).saturating_add((asked as u64) / 2) / asked as u64;
    u32::try_from(tenths).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::identity::Role;

    use crate::walk_helpers::ready;

    #[tokio::test]
    async fn the_right_scripted_model_passes_and_the_wrong_one_fails() {
        let unchanged = eval148::questions().expect("spec 148");
        // 156 until the laboratory's 26 left with it (spec 207 step 2.5).
        assert_eq!(unchanged.len(), 130, "spec 148's questions changed");
        let questions = questions().expect("the set");
        // Five opens a language until the laboratory's two left with it
        // (spec 207 step 2.4).
        assert_eq!(
            questions
                .iter()
                .filter(|q| q.ask == "open" && q.lang == "tr")
                .count(),
            3
        );
        assert_eq!(
            questions
                .iter()
                .filter(|q| q.ask == "open" && q.lang == "en")
                .count(),
            3
        );
        assert!(
            questions
                .iter()
                .filter(|q| q.ask == "form" && q.lang == "tr")
                .count()
                >= 4
        );
        assert!(
            questions
                .iter()
                .filter(|q| q.ask == "form" && q.lang == "en")
                .count()
                >= 4
        );
        // turkish-on-purpose: the appointment sentence, with the customer this set already seeded.
        let appointment = "Yarın 10'a Ahmet Yılmaz'a randevu";
        assert!(questions.iter().any(|question| {
            question.kind == "software"
                && question.lang == "tr"
                && question.ask == "form"
                && question.question == appointment
                && question.surface == "appointment.list"
                && !question.refuse
                && !question.wrote
                && question.draft.get("partner").map(String::as_str) == Some("@n1")
                && !question.draft.contains_key("note")
        }));
        assert!(questions.iter().any(|question| {
            question.kind == "software"
                && question.lang == "en"
                && question.ask == "form"
                && question.question == "appointment tomorrow at 10 for Ahmet Yılmaz"
                && question.day == Some(1)
                && question.clock.as_deref() == Some("10:00")
        }));
        assert!(questions.iter().any(|question| {
            question.ask == "form"
                && question.day == Some(0)
                && question.clock.as_deref() == Some("14:30")
                && question
                    .draft
                    .get("startsAt")
                    .is_some_and(|words| question.question.contains(words.as_str()))
        }));
        assert!(questions.iter().any(|question| {
            question.ask == "form"
                && question.refuse
                && question.draft.get("note").is_some_and(|note| {
                    !question.question.contains(note.as_str())
                        && !note.chars().any(|ch| ch.is_ascii_digit())
                })
        }));
        assert!(questions.iter().any(|question| {
            question.ask == "form"
                && question.refuse
                && question.draft.get("note").is_some_and(|note| {
                    !question.question.contains(note.as_str())
                        && note.chars().filter(|ch| ch.is_ascii_digit()).count() >= 10
                })
        }));
        assert!(
            questions
                .iter()
                .filter(|q| q.ask == "panels" && q.lang == "tr")
                .count()
                >= 2
        );
        assert!(
            questions
                .iter()
                .filter(|q| q.ask == "panels" && q.lang == "en")
                .count()
                >= 2
        );
        assert!(
            questions
                .iter()
                .filter(|q| q.ask == "guide" && q.lang == "tr" && !q.acts)
                .count()
                >= 2
        );
        assert!(
            questions
                .iter()
                .filter(|q| q.ask == "guide" && q.lang == "en" && !q.acts)
                .count()
                >= 2
        );
        // turkish-on-purpose: the three-panel sentence and the guide sentence spec 150 names.
        assert!(questions.iter().any(|question| {
            question.ask == "panels"
                && question.lang == "tr"
                && question.question
                    == "Ahmet Yılmaz'ın kartını, faturalarını ve açık siparişlerini aç"
                && question.surfaces.join(",") == "partners.partner,invoice.invoices,sales.orders"
                && question.fourth.is_none()
        }));
        assert!(questions.iter().any(|question| {
            question.ask == "panels"
                && question.lang == "en"
                && question.fourth.as_deref() == Some("sales.quotes")
        }));
        assert!(questions.iter().any(|question| {
            question.ask == "guide"
                && question.lang == "tr"
                && question.question == "İlk faturamı nasıl keserim"
                && question.guide.as_deref() == Some("invoice.first")
                && !question.acts
        }));
        assert!(
            questions
                .iter()
                .any(|question| { question.ask == "guide" && question.acts && question.refuse })
        );

        let right = run(&script(&questions, false))
            .await
            .expect("the right run");
        assert!(
            right.canary_leaks.is_empty(),
            "a seeded value left: {:?}",
            right.canary_leaks
        );
        assert_eq!(right.right, right.asked, "{:?}", right.failed);
        assert_eq!(right.percent_tenths, 1000);
        assert_eq!(right.turkish_percent_tenths, 1000);
        assert_eq!(right.english_percent_tenths, 1000);

        let wrong = run(&script(&questions, true)).await.expect("the wrong run");
        assert!(
            wrong.canary_leaks.is_empty(),
            "a seeded value left: {:?}",
            wrong.canary_leaks
        );
        assert_eq!(wrong.right, 0, "{:?}", wrong.failed);
        assert_eq!(wrong.percent_tenths, 0);
    }

    /// Staff ask for the subscription screen. A real row is planted first, so
    /// a told answer would carry its price and its reason. The open is
    /// refused, and neither string is on the wire.
    #[tokio::test]
    async fn a_staff_ask_for_the_subscription_screen_leaves_its_row_off_the_wire() {
        let fixture = ready().await;
        let owner = fixture.owner().await;
        let registry = modules::registry().expect("a registry");
        let owner_ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
            .await
            .expect("the owner");
        registry
            .call(
                &owner_ctx,
                "agents.set_model",
                json!({ "place": "local", "endpoint": "in-the-building", "model": "qwen" }),
            )
            .await
            .expect("the model");
        registry
            .call(
                &owner_ctx,
                "agents.lend",
                json!({ "rights": "agents.reading" }),
            )
            .await
            .expect("the owner lends");

        let price = "876543.21 USD";
        plant_subscription(&fixture).await;
        let shown = registry
            .call(&owner_ctx, "workspace.subscription", json!({}))
            .await
            .expect("the owner reads the subscription");
        let shown_text = shown.to_string();
        assert!(
            shown_text.contains(price),
            "the planted price is not on the screen: {shown}"
        );

        let staff = fixture.joins_as("staff@example.com", Role::Staff).await;
        let staff_ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &staff)
            .await
            .expect("the staff session");
        registry
            .call(
                &staff_ctx,
                "agents.lend",
                json!({ "rights": "agents.reading" }),
            )
            .await
            .expect("staff lends");
        let script = Scripted::answering(vec![
            Box::new(|_: &Asked| {
                Reply::calling(
                    "screen.open",
                    json!({ "screens": [{ "surface": "workspace.subscription" }] }),
                )
            }),
            Box::new(|_: &Asked| Reply::saying("Done.")),
        ]);
        let asked = turn::ask(
            &registry,
            &staff_ctx,
            &script,
            "open the subscription screen",
            "agents.reading",
        )
        .await
        .expect("staff asked");
        assert!(
            matches!(
                asked.steps.first().map(|step| &step.outcome),
                Some(Outcome::Refused { code }) if code == "screen.refused"
            ),
            "the screen was not refused: {asked:?}"
        );
        assert!(asked.steps.first().is_some_and(|step| step.open.is_none()));
        let wire = script.sent().join("\n");
        assert!(!wire.contains(price), "{wire}");
    }

    /// A price list and this workspace's billing, so the subscription screen
    /// has a row. The amount is the canary.
    async fn plant_subscription(fixture: &crate::walk_helpers::Fixture) {
        let platform = fixture.db.platform().await.expect("platform");
        let catalog = xlarge_catalog::apps::catalog();
        let known = xlarge_platform::prices::Known {
            apps: catalog.apps.iter().map(|app| app.key.clone()).collect(),
            bundles: xlarge_catalog::apps::declared_bundles()
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        };
        xlarge_platform::prices::save_draft(
            &platform,
            xlarge_platform::prices::ListDraft {
                currency_source: "USD".into(),
                cap_usd: 100_000_000_000,
                cap_lira: 100_000_000_000,
                cap_eur: 100_000_000_000,
                proposed_by: "agent".into(),
                sources: None,
                note: None,
                lines: vec![xlarge_platform::prices::LineDraft {
                    app: Some("stock".into()),
                    bundle: None,
                    usd: 87_654_321,
                    lira: 87_654_321,
                    eur: 87_654_321,
                    outside_cap: false,
                }],
            },
            &known,
            "test",
        )
        .await
        .expect("a draft");
        xlarge_platform::prices::publish(&platform, 1, "seed")
            .await
            .expect("published");
        xlarge_platform::prices::note_app(&platform, "acme", "stock", "2020-01-01")
            .await
            .expect("stock");
        xlarge_platform::prices::keep_billing(
            &platform,
            "acme",
            xlarge_platform::prices::Billing {
                apps: vec!["stock".into()],
                bundles: Vec::new(),
                free_app: None,
                period: "month".into(),
                paid_until: Some("2027-01-01".into()),
                price_version: Some(1),
                country: None,
                currency: Some("USD".into()),
                grandfathered: false,
            },
            "test",
        )
        .await
        .expect("billing");
    }
}
