//! A write the owner put behind a second person's yes is asked of the managers
//! of the company it lands in, not of the one the asker happens to work in.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::identity::{self, Role};
use xlarge_platform::registry::{ActionDef, WriteSource};

use crate::multi_company_walks::{approval_pair, ask, call};
use crate::walk_helpers::{Fixture, ready};

/// Whether this write reads the record it changes from its `id`: a number
/// where the id goes is refused on that very field, before anything is done.
async fn takes_an_id(ctx: &Ctx, def: &ActionDef) -> bool {
    match (def.handler)(ctx.clone(), json!({ "id": 7 })).await {
        Err(err) => err.code == "action.bad_input" && err.field.as_deref() == Some("id"),
        Ok(_) => false,
    }
}

/// Every write that can be gated says whose managers are asked: the company of
/// a record it names, or the current one. A write that changes the record its
/// `id` names has said it in `SUBJECTS`, where its kind is one the wall places
/// or one every company shares (`company_reads_walks.rs`). A new write that
/// says nothing is named here the day it is written.
#[tokio::test]
async fn every_gated_write_says_which_company_is_asked() {
    let server = ready().await;
    let owner = server.owner().await;
    let ctx = Ctx::open(&server.db, &server.files, "acme", &owner)
        .await
        .expect("a session");
    let registry = crate::modules::registry_with_scripts(true).expect("the registry");
    let (mut silent, mut followed, mut by_id) = (Vec::new(), 0, 0);
    for (_, action) in registry.gateable_writes() {
        match registry.write_source(action) {
            Some(WriteSource::Current) => {}
            Some(_) => followed += 1,
            None => {
                let def = registry.get(action).expect("a registered write");
                if registry.subject_of(action).is_some() && takes_an_id(&ctx, def).await {
                    by_id += 1;
                } else {
                    silent.push(action);
                }
            }
        }
    }
    assert!(
        silent.is_empty(),
        "{} gated writes do not say whose managers are asked. Add each to its module's \
         `COMPANIES`: in `records` with the field that names its parent, in `lookups` \
         when the module must read it, or in `current` when it hangs on no company's \
         record:\n{}",
        silent.len(),
        silent.join("\n")
    );
    assert!(
        followed > 100 && by_id > 300,
        "{followed} follow, {by_id} by id"
    );
}

/// A workspace of two companies: somebody of both, who works in the first,
/// and a manager of each.
struct TwoCompanies {
    server: Fixture,
    asker: String,
    first: String,
    south: String,
}

impl TwoCompanies {
    async fn with(modules: &[&str]) -> Self {
        let (server, asker, first) = approval_pair(false).await;
        for module in modules {
            xlarge_platform::entitlement::grant(
                &server.db,
                server.tenant.as_str(),
                module,
                None,
                None,
            )
            .await
            .expect("granted");
        }
        let south = server.joins_as("south@example.com", Role::Manager).await;
        let handle = server.db.tenant(&server.tenant).await.expect("tenant");
        let id = identity::get_user(&handle, "south@example.com")
            .await
            .expect("the manager of the second company")
            .id;
        identity::add_company_member(&handle, "south", &id)
            .await
            .expect("a member");
        Self {
            server,
            asker,
            first,
            south,
        }
    }

    async fn works_in(&self, company: &str) {
        let company = json!({ "company": company });
        call(&self.server, &self.asker, "shell.set_company", company).await;
    }

    async fn asks(&self, action: &str, input: Value) -> Value {
        call(&self.server, &self.asker, action, input).await
    }

    /// The write is asked by somebody working in the first company, about a
    /// record of the second: the second company's manager is asked, the
    /// first's neither sees the request nor decides it, and it runs once.
    async fn decided_in_south(&self, action: &str, input: Value) {
        let handle = self.server.db.tenant(&self.server.tenant).await;
        xlarge_platform::approval::ensure_default_policy(
            &handle.expect("tenant"),
            &format!("action:{action}"),
            &["manager"],
        )
        .await
        .expect("a policy");
        let waiting = self.asks(action, input).await;
        assert_eq!(waiting["waiting"], true, "{action}: {waiting}");
        let inbox = call(&self.server, &self.first, "approvals.inbox", json!({})).await;
        assert_eq!(inbox["rows"], json!([]), "{action}");
        let inbox = call(&self.server, &self.south, "approvals.inbox", json!({})).await;
        let step = json!({ "step": inbox["rows"][0]["id"], "decision": "approved" });
        let (status, refused) =
            ask(&self.server, &self.first, "approvals.decide", step.clone()).await;
        assert_eq!(status, 403, "{action}: {refused}");
        assert_eq!(refused["code"], "approvals.of_another_company", "{action}");
        let decided = call(&self.server, &self.south, "approvals.decide", step.clone()).await;
        assert_eq!(decided["request"], waiting["request"], "{action}");
        assert_eq!(decided["ran"], "done", "{action}: {decided}");
        let (status, again) = ask(&self.server, &self.south, "approvals.decide", step).await;
        assert_ne!(status, 200, "{action}: {again}");
    }

    /// The company of every row the statement finds.
    async fn companies(&self, statement: &str) -> Vec<String> {
        let handle = self.server.db.tenant(&self.server.tenant).await;
        handle
            .expect("tenant")
            .conn()
            .query(statement)
            .await
            .expect("a read")
            .take(0)
            .expect("rows")
    }
}

#[tokio::test]
async fn gated_hours_and_milestones_are_asked_of_the_projects_company() {
    let two = TwoCompanies::with(&["project"]).await;
    two.works_in("south").await;
    let project = two
        .asks("project.create", json!({ "name": "South works" }))
        .await;
    let task = json!({ "id": project["id"], "name": "Install" });
    let task = two.asks("project.add_task", task).await;
    two.works_in("the").await;

    // A form opened on the task sends it as `id`.
    for (hours, named) in [("2", "task"), ("3", "id")] {
        let mut input = json!({ "hours": hours, "text": "Install" });
        input[named] = task["id"].clone();
        two.decided_in_south("project.log_hours", input).await;
    }
    let milestone = json!({ "project": project["id"], "name": "Handover" });
    two.decided_in_south("project.add_milestone", milestone)
        .await;
    for (table, rows) in [("project_hours", 2), ("project_milestone", 1)] {
        let statement = format!("SELECT VALUE record::id(company) FROM {table}");
        assert_eq!(two.companies(&statement).await, vec!["south"; rows]);
    }
}

/// Neither table has a company of its own: a programme is reached through
/// the instrument, and a reading through the programme.
#[tokio::test]
async fn gated_calibration_is_asked_of_the_instruments_company() {
    let two = TwoCompanies::with(&["equipment", "calibration"]).await;
    two.works_in("south").await;
    let balance = json!({ "code": "CAP-1", "name": "A balance" });
    two.asks("equipment.create", balance).await;
    two.works_in("the").await;

    let programme = json!({ "equipment": "CAP-1", "intervalDays": 365 });
    two.decided_in_south("calibration.enrol", programme).await;
    let reading = json!({ "equipment": "CAP-1", "calibratedOn": "2026-01-15", "outcome": "pass" });
    two.decided_in_south("calibration.record", reading).await;
    assert_eq!(
        two.companies(
            "SELECT VALUE record::id(calibration.equipment.company) FROM calibration_record"
        )
        .await,
        ["south"]
    );

    // A record that is not there is refused before anybody is asked.
    let change = json!({ "id": "nowhere", "version": 1, "intervalDays": 30 });
    xlarge_platform::approval::ensure_default_policy(
        &two.server
            .db
            .tenant(&two.server.tenant)
            .await
            .expect("tenant"),
        "action:calibration.update",
        &["manager"],
    )
    .await
    .expect("a policy");
    let (status, refused) = ask(&two.server, &two.asker, "calibration.update", change).await;
    assert_eq!(status, 404, "{refused}");
    assert_eq!(refused["code"], "approvals.no_such_record");
}

#[tokio::test]
async fn gated_quick_keys_are_asked_of_the_tills_company() {
    let two = TwoCompanies::with(&["pos"]).await;
    two.works_in("south").await;
    let till = json!({ "name": "South counter", "shelf": "STOCK" });
    let till = two.asks("pos.add_till", till).await;
    let paper = json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" });
    let paper = two.asks("products.create", paper).await;
    two.works_in("the").await;

    let key = json!({ "till": till["id"], "product": paper["id"] });
    two.decided_in_south("pos.add_quick_key", key).await;
    let keys: Vec<String> = two
        .companies("SELECT VALUE record::id(id) FROM pos_quick_key")
        .await;
    assert_eq!(keys.len(), 1);
    two.decided_in_south("pos.remove_quick_key", json!({ "id": keys[0] }))
        .await;
    assert!(
        two.companies("SELECT VALUE record::id(id) FROM pos_quick_key")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn gated_floor_and_batch_writes_are_asked_of_the_centres_company() {
    let two = TwoCompanies::with(&["manufacturing"]).await;
    two.works_in("south").await;
    let centre = json!({ "code": "FILL", "name": "Filling", "rate": "120" });
    let centre = two.asks("manufacturing.add_centre", centre).await;
    let procedure = json!({ "code": "MIX", "name": "Mixing" });
    let procedure = two.asks("manufacturing.add_procedure", procedure).await;
    two.works_in("the").await;

    let state = json!({ "id": centre["id"], "state": "running" });
    two.decided_in_south("manufacturing.set_state", state).await;
    let step = json!({ "id": procedure["id"], "version": procedure["version"],
                       "instruction": "Stir", "required": true });
    two.decided_in_south("manufacturing.add_procedure_step", step)
        .await;
    for statement in [
        "SELECT VALUE record::id(company) FROM mfg_state WHERE state = 'running'",
        "SELECT VALUE record::id(company) FROM mfg_batch_procedure_step",
    ] {
        assert_eq!(two.companies(statement).await, ["south"], "{statement}");
    }
}

#[tokio::test]
async fn gated_survey_of_an_opening_is_asked_of_the_openings_company() {
    let two = TwoCompanies::with(&["recruitment"]).await;
    two.works_in("south").await;
    let opening = json!({ "title": "Analyst", "sought": 1 });
    let opening = two.asks("recruitment.create_opening", opening).await;
    two.works_in("the").await;

    let survey = json!({
        "opening": opening["id"], "title": "A few questions", "passScore": 10,
        "questions": [{ "id": "q1", "text": "Can you start now?", "kind": "choice",
                        "options": ["yes", "no"], "points": 10, "correct": "yes" }]
    });
    two.decided_in_south("recruitment.set_survey", survey).await;
    assert_eq!(
        two.companies("SELECT VALUE record::id(company) FROM opening_survey")
            .await,
        ["south"]
    );
}

#[tokio::test]
async fn gated_invoice_of_an_order_is_asked_of_the_orders_company() {
    let two = TwoCompanies::with(&["sales", "invoice"]).await;
    two.works_in("south").await;
    let customer = json!({ "name": "Acme Ltd", "kind": "customer" });
    let customer = two.asks("partners.create", customer).await;
    let paper = json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" });
    two.asks("products.create", paper).await;
    let order = json!({ "partner": customer["id"] });
    let order = two.asks("sales.create_order", order).await;
    let line = json!({ "id": order["id"], "product": "PAPER", "qty": "1",
                       "unitPrice": "10", "vatCode": "KDV20" });
    two.asks("sales.add_order_line", line).await;
    let confirm = json!({ "id": order["id"], "version": order["version"] });
    two.asks("sales.confirm_order", confirm).await;
    two.works_in("the").await;

    let from = json!({ "salesOrder": order["id"] });
    two.decided_in_south("invoice.from_order", from).await;
    assert_eq!(
        two.companies("SELECT VALUE record::id(company) FROM invoice")
            .await,
        ["south"]
    );
}
