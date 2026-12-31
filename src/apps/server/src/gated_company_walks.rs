//! A write the owner put behind a second person's yes is asked of the managers
//! of the company it lands in, not of the one the asker happens to work in.
#![cfg(test)]

use std::collections::BTreeSet;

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

/// Whether this write reads `name` as text. A number there is refused as badly
/// typed, and a word is not refused in the same way: a name the write does not
/// know answers both alike.
async fn reads(ctx: &Ctx, def: &ActionDef, name: &str) -> bool {
    let said = async |value: Value| match (def.handler)(ctx.clone(), json!({ name: value })).await {
        Err(err) => Some((err.code, err.field)),
        Ok(_) => None,
    };
    let number = said(json!(7)).await;
    number
        .as_ref()
        .is_some_and(|(code, _)| *code == "action.bad_input")
        && number != said(json!("x")).await
}

/// What a record of this kind is called where a write names it: `sales_order`
/// is `salesOrder` or `order`.
fn names_of(kind: &str) -> Vec<String> {
    let camel = |snake: &str| {
        let mut words = snake.split('_');
        let first = words.next().unwrap_or_default().to_owned();
        words.fold(first, |said, word| {
            let (head, rest) = word.split_at(1);
            format!("{said}{}{rest}", head.to_ascii_uppercase())
        })
    };
    let mut names = vec![camel(kind)];
    names.extend(kind.split_once('_').map(|(_, short)| camel(short)));
    names
}

/// Names a write reads and its module says nothing of, each looked at: the
/// record is one every company shares or the current company's own settings, or
/// the name is that of something else the write also takes. A record of one
/// company goes in its module's `COMPANIES`, not here.
const OF_NO_COMPANY: &[(&str, &str)] = &[
    ("accounting", "load_chart template, update_profile id"),
    ("activities", "add_line id, launch id"),
    ("appointment", "set_settings id"),
    ("attendance", "acknowledge id"),
    ("automation", "remove id, set id"),
    ("branding", "write_words id, write_words opening"),
    ("campaigns", "set_settings id"),
    ("communication", "create team, sms_report id"),
    ("company_events", "create team"),
    ("crm", "apply_activity_plan id, set_form id"),
    ("dealers", "set_tier id"),
    (
        "documents",
        "delete_contract id, register file, save_stock_image id",
    ),
    ("emergency", "set_thresholds id"),
    (
        "employees",
        "add_resume id, set_settings id, set_skill id, \
         take_off_position_skill id, take_off_resume id, take_off_skill id, \
         update_skill id",
    ),
    ("erp_import", "commit opening, preview opening"),
    ("esign", "revoke id"),
    ("fields", "change id, remove id"),
    ("filters", "publish id"),
    ("helpdesk", "set_settings id"),
    (
        "identity",
        "close_module id, open_module id, renew_invitation id, second_step_reset id",
    ),
    ("inspection", "add_item template, plan template"),
    ("install", "grant id, refuse id"),
    ("links", "create campaign"),
    ("livechat", "set_settings id"),
    ("loyalty", "earn card, issue_code code"),
    (
        "lunch",
        "remove_item id, update_item id, update_supplier id",
    ),
    (
        "mail",
        "decide_group id, post_group id, remove_group id, save_group id",
    ),
    ("manufacturing", "set_plan id, start_run id"),
    ("partners", "fill_from_company id, geocode id"),
    ("payment", "delete_card id, terminal_reverse id"),
    ("payroll", "delete_rate id, load_file file"),
    ("personnel", "catch_up_annual id, correct_annual id"),
    ("qms", "answer_survey id, record_result id"),
    ("quality", "add_item id"),
    ("recruitment", "set_settings id"),
    (
        "reports",
        "pause_schedule id, remove_schedule id, resume_schedule id, \
         write_schedule id",
    ),
    (
        "rules",
        "add_row id, change_row id, change_table id, remove_row id, \
         remove_table id",
    ),
    (
        "sales",
        "add_template_line id, save_partner_level id, save_price_list id, \
         set_price id, set_price_rule id",
    ),
    ("stock", "set_product_stock id"),
    ("teams", "create lead"),
    (
        "trainings",
        "add_competence file, add_record file, archive id, course_archive \
         id, course_save id, lesson_remove id, lesson_save file, \
         lesson_save id, question_remove id, question_save id, rename_badge \
         id, restore id, update id",
    ),
    ("vehicles", "archive_model id, archive_service_type id"),
    ("visitors", "set_settings id"),
    (
        "website",
        "choose_collect order, save_partner id, save_reference id",
    ),
    ("workplace", "create_menu day"),
    ("workspace", "group_withdraw id"),
];

/// Every write that can be gated says whose managers are asked: the company of
/// a record it names, or the current one. A write that changes the record its
/// `id` names has said it in `SUBJECTS`, where its kind is one the wall places
/// or one every company shares (`company_reads_walks.rs`). A new write that
/// says nothing is named here the day it is written, and so is one that also
/// takes its record by a name its module does not say: the field its kind goes
/// by, or, where it may be sent without its `id` or says it is about no
/// company's record, any field the registry's writes name a record in.
///
/// What cannot be read from an action is that one field takes a number as well
/// as an id. Those are the lookups `a_request_waits_in_its_records_company_by_every_name`
/// asks by both.
#[tokio::test]
async fn every_gated_write_says_which_company_is_asked() {
    let server = ready().await;
    let owner = server.owner().await;
    let ctx = Ctx::open(&server.db, &server.files, "acme", &owner)
        .await
        .expect("a session");
    let registry = crate::modules::registry_with_scripts(true).expect("the registry");
    let (mut silent, mut followed, mut by_id) = (Vec::new(), 0, 0);
    let mut fields = BTreeSet::from(["id".to_owned()]);
    for (_, action) in registry.gateable_writes() {
        if let Some(WriteSource::Record { field, .. }) = registry.write_source(action) {
            fields.extend(field.split('|').map(str::to_owned));
        }
    }
    let mut unsaid = BTreeSet::new();
    for (_, action) in registry.gateable_writes() {
        // Its answer comes from a central bank, and it reads no input.
        if action == "currency.fetch_rates" {
            continue;
        }
        let def = registry.get(action).expect("a registered write");
        let subject = registry.subject_of(action).map(|subject| subject.kind);
        let source = registry.write_source(action);
        let (said, kind): (Vec<&str>, _) = match source {
            Some(WriteSource::Record { field, kind }) => (field.split('|').collect(), Some(*kind)),
            Some(WriteSource::Lookup(lookup)) => (lookup.fields.to_vec(), subject),
            Some(WriteSource::Current) => (Vec::new(), subject),
            None => (vec!["id"], subject),
        };
        match source {
            Some(WriteSource::Current) => {}
            Some(_) => followed += 1,
            None if subject.is_some() && takes_an_id(&ctx, def).await => by_id += 1,
            None => {
                silent.push(action);
                continue;
            }
        }
        let any = match source {
            Some(WriteSource::Current) => true,
            Some(_) => false,
            None => match (def.handler)(ctx.clone(), json!({})).await {
                Err(err) => err.code != "action.bad_input" || err.field.as_deref() != Some("id"),
                Ok(_) => true,
            },
        };
        let shared = kind.is_some_and(|kind| !xlarge_platform::company::places(kind));
        let mut names: BTreeSet<String> =
            kind.map(names_of).unwrap_or_default().into_iter().collect();
        names.insert("id".to_owned());
        if shared {
            names.clear();
        }
        if any {
            names.extend(
                fields
                    .iter()
                    .filter(|name| !shared || *name != "id")
                    .cloned(),
            );
        }
        for name in names {
            if !said.contains(&name.as_str()) && reads(&ctx, def, &name).await {
                unsaid.insert(format!("{action} {name}"));
            }
        }
    }
    let looked_at: BTreeSet<String> = OF_NO_COMPANY
        .iter()
        .flat_map(|(module, writes)| {
            writes
                .split(", ")
                .map(move |write| format!("{module}.{write}"))
        })
        .collect();
    let new: Vec<_> = unsaid.difference(&looked_at).cloned().collect();
    let gone: Vec<_> = looked_at.difference(&unsaid).cloned().collect();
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
        new.is_empty(),
        "{} gated writes also take a record by a name their module does not say, so the \
         request could wait in another company. Say it in `COMPANIES` (`task|id` in \
         `records`, or a field of the lookup), or in `OF_NO_COMPANY` when the record is no \
         company's:\n{}",
        new.len(),
        new.join("\n")
    );
    assert!(gone.is_empty(), "no longer read: {}", gone.join(", "));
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
    let depot = json!({ "code": "SOUTH", "name": "South depot" });
    two.asks("stock.add_warehouse", depot).await;
    let till = json!({ "name": "South counter", "shelf": "SOUTH-STOCK" });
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

impl TwoCompanies {
    async fn handle(&self) -> xlarge_platform::db::Handle {
        let handle = self.server.db.tenant(&self.server.tenant).await;
        handle.expect("tenant")
    }

    async fn gate(&self, action: &str) {
        let subject = format!("action:{action}");
        xlarge_platform::approval::ensure_default_policy(
            &self.handle().await,
            &subject,
            &["manager"],
        )
        .await
        .expect("a policy");
    }

    /// The company whose managers were asked.
    async fn box_of(&self, waiting: &Value) -> Vec<String> {
        let request = waiting["request"].as_str().expect("a request");
        self.companies(&format!(
            "SELECT VALUE record::id(company) FROM approval_request:`{request}`"
        ))
        .await
    }

    /// The rows of a person's inbox, and the number on its badge.
    async fn waits_for(&self, token: &str) -> (usize, i64) {
        let inbox = call(&self.server, token, "approvals.inbox", json!({})).await;
        let badge = call(&self.server, token, "shell.metrics", json!({})).await;
        (
            inbox["rows"].as_array().expect("rows").len(),
            badge["waitingForMe"].as_i64().expect("a number"),
        )
    }
}

/// A record goes by more than its `id`: the field of its kind, a number, the
/// screen's own record. Whichever the write is sent, the same managers are
/// asked, and none of the first company's sees it.
#[tokio::test]
async fn a_request_waits_in_its_records_company_by_every_name() {
    let two = TwoCompanies::with(&[
        "sales",
        "invoice",
        "recruitment",
        "crm",
        "campaigns",
        "manufacturing",
        "expense",
        "documents",
        "bank",
        "accounting",
        "payment",
        "attendance",
        "website",
    ])
    .await;
    two.works_in("south").await;
    let id = async |action: &str, input: Value| two.asks(action, input).await["id"].clone();
    let customer = id(
        "partners.create",
        json!({ "name": "Acme Ltd", "kind": "customer" }),
    )
    .await;
    let paper = json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" });
    two.asks("products.create", paper).await;
    let invoice = id("invoice.create", json!({ "partner": customer })).await;
    let order = id("sales.create_order", json!({ "partner": customer })).await;
    let opening = json!({ "title": "Analyst", "sought": 1 });
    let opening = id("recruitment.create_opening", opening).await;
    let stage = "CREATE recruitment_stage:south_new SET company = company:south, kind = 'open',
                     name = 'New', position = 10";
    let handle = two.handle().await;
    handle
        .conn()
        .query(stage)
        .await
        .expect("the database")
        .check()
        .expect("a stage");
    let person = json!({ "opening": opening, "name": "Sam" });
    let applicant = id("recruitment.add_applicant", person).await;
    let stage = id("crm.add_stage", json!({ "name": "New" })).await;
    let lead = id("crm.create", json!({ "title": "A lead", "stage": stage })).await;
    let plan = id("crm.add_activity_plan", json!({ "name": "First week" })).await;
    let campaign = json!({ "title": "Spring", "subject": "Spring", "body": "Hello",
                           "purpose": "News", "retentionUntil": "2099-01-01T00:00" });
    let campaign = id("campaigns.create", campaign).await;
    let centre = json!({ "code": "FILL", "name": "Filling", "rate": "120" });
    let centre = id("manufacturing.add_centre", centre).await;
    let bill = json!({ "product": "PAPER", "name": "Paper" });
    let bill = id("manufacturing.add_bill", bill).await;
    let given = json!({ "person": "asker@example.com", "amount": "100" });
    let advance = two.asks("expense.grant_advance", given).await;
    let account = json!({ "name": "SouthMain", "bank": "Demo", "ledgerAccount": "102",
                          "iban": "TR330006100519786457841326" });
    two.asks("bank.add_account", account).await;
    let rows = "account,day,amount,description\nSouthMain,2026-09-30,100,EFT\n";
    let job = json!({ "action": "bank.add_line", "rows": rows });
    let job = id("imports.start", job).await;
    let file = two
        .companies("SELECT VALUE record::id(id) FROM attachment")
        .await;
    // PayTR is not called here: the row is as its notice leaves it.
    let paid = format!(
        "CREATE payment_transaction:twice SET provider = 'paytr', document_kind = 'invoice',
             document_id = {invoice}, amount_kurus = 1200, currency = 'TRY', link = 'paid-twice',
             company = company:south;
         CREATE payment_try:ORDER1 SET payment = payment_transaction:twice, state = 'paid',
             unplaced = 'payment.paytr_paid_twice';"
    );
    handle
        .conn()
        .query(paid)
        .await
        .expect("the database")
        .check()
        .expect("a payment to look at");
    two.works_in("the").await;

    let preview = json!({
        "selection": { "direction": "sale", "cutoff": "2026-01-31" },
        "preview": { "direction": "sale", "currency": "TRY", "baseCurrency": "TRY",
                     "basePlaces": 2, "totalMinor": 0,
                     // What the preview says of the company is not what is asked.
                     "orders": [{ "id": order, "code": "S1", "company": "the", "version": 1,
                                  "lines": [], "totalMinor": 0 }] }
    });
    let table = [
        ("invoice.credit_note", json!({ "id": invoice })),
        ("invoice.credit_note", json!({ "invoice": invoice })),
        (
            "invoice.credit_note",
            json!({ "id": invoice, "invoice": invoice }),
        ),
        ("invoice.debit_note", json!({ "invoice": invoice })),
        ("payment.dealt_with", json!({ "order": "ORDER1" })),
        ("payment.dealt_with", json!({ "order": "twice" })),
        ("payment.confirm", json!({ "id": "twice" })),
        (
            "payment.refund",
            json!({ "id": "twice", "amountKurus": 100 }),
        ),
        ("payment.open_paytr_link", json!({ "id": invoice })),
        (
            "attendance.save_calendar",
            json!({ "name": "Filling", "centre": centre, "spans": [] }),
        ),
        (
            "mail.set_alias",
            json!({ "local": "jobs", "target": "opening", "record": opening }),
        ),
        (
            "website.create_posting",
            json!({ "position": "Analyst", "slug": "analyst", "opening": opening }),
        ),
        ("imports.commit", json!({ "id": job })),
        ("imports.cancel", json!({ "id": job })),
        (
            "expense.settle_advance",
            json!({ "advance": advance["id"], "claim": "EXP-1" }),
        ),
        (
            "expense.settle_advance",
            json!({ "advance": advance["code"], "claim": "EXP-1" }),
        ),
        ("recruitment.add_applicant", json!({ "opening": opening })),
        ("recruitment.add_applicant", json!({ "id": opening })),
        (
            "recruitment.set_applicant_skill",
            json!({ "applicant": applicant }),
        ),
        (
            "recruitment.set_applicant_skill",
            json!({ "id": applicant }),
        ),
        (
            "crm.apply_activity_plan",
            json!({ "lead": lead, "plan": plan }),
        ),
        (
            "crm.apply_activity_plan",
            json!({ "lead": lead, "id": plan }),
        ),
        (
            "crm.send_whatsapp",
            json!({ "lead": lead, "text": "Hello" }),
        ),
        ("crm.send_whatsapp", json!({ "id": lead, "text": "Hello" })),
        ("campaigns.attribute", json!({ "id": campaign })),
        ("campaigns.attribute", json!({ "campaign": campaign })),
        ("manufacturing.make", json!({ "bill": bill, "qty": "1" })),
        ("manufacturing.make", json!({ "id": bill, "qty": "1" })),
        ("documents.post_letter", json!({ "file": file[0] })),
        (
            "documents.post_letter",
            json!({ "file": "x", "invoice": invoice }),
        ),
        (
            "documents.post_letter",
            json!({ "file": "x", "subject": format!("invoice:{}", invoice.as_str().expect("id")) }),
        ),
        // Words of a person's own, and a number no record goes by.
        (
            "documents.post_letter",
            json!({ "file": "x", "invoice": invoice, "subject": "Reminder: please pay" }),
        ),
        (
            "documents.post_letter",
            json!({ "file": file[0], "subject": "invoice:INV-2026-0001" }),
        ),
        (
            "documents.post_letter",
            json!({ "file": file[0], "invoice": "INV-1", "subject": "Reminder: please pay" }),
        ),
        (
            "accounting.post_accrual",
            json!({ "id": preview.to_string(), "journal": "general" }),
        ),
    ];
    let mut wrong = Vec::new();
    for (action, input) in table.clone() {
        two.gate(action).await;
        let (status, waiting) = ask(&two.server, &two.asker, action, input.clone()).await;
        if status != 200 || two.box_of(&waiting).await != ["south"] {
            wrong.push(format!("{action} {input}: {status} {waiting}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(two.waits_for(&two.first).await, (0, 0));
    let badge = two.waits_for(&two.south).await.1;
    assert_eq!(badge, table.len() as i64);

    // A number nothing goes by is refused in the action's own words.
    for (action, input, code) in [
        (
            "expense.settle_advance",
            json!({ "advance": "ADV-0", "claim": "EXP-1" }),
            "expense.no_such_advance",
        ),
        (
            "payment.dealt_with",
            json!({ "order": "none" }),
            "payment.nothing_to_deal_with",
        ),
        (
            "imports.cancel",
            json!({ "id": "none" }),
            "imports.not_found",
        ),
    ] {
        let (_, refused) = ask(&two.server, &two.asker, action, input).await;
        assert_eq!(refused["code"], code, "{action}: {refused}");
    }
}

/// The writes the first company's manager could once decide, decided where
/// they belong, and made once.
#[tokio::test]
async fn gated_writes_named_by_a_number_or_a_job_are_decided_in_its_company() {
    let two = TwoCompanies::with(&["bank", "accounting", "crm"]).await;
    two.works_in("south").await;
    let account = json!({ "name": "SouthMain", "bank": "Demo", "ledgerAccount": "102",
                          "iban": "TR330006100519786457841326" });
    two.asks("bank.add_account", account).await;
    let rows = "account,day,amount,description\nSouthMain,2026-09-30,100,EFT\n";
    let job = json!({ "action": "bank.add_line", "rows": rows });
    // Started by somebody of the second company alone: a job started by one of
    // both may load into either, and only somebody of both sees it.
    let given_up = call(&two.server, &two.south, "imports.start", job.clone()).await;
    two.asks("crm.add_stage", json!({ "name": "New" })).await;
    let lead = two.asks("crm.create", json!({ "title": "A lead" })).await;
    let plan = two
        .asks("crm.add_activity_plan", json!({ "name": "First week" }))
        .await;
    let step = json!({ "plan": plan["id"], "kind": "call", "summary": "Call" });
    two.asks("crm.add_plan_step", step).await;
    two.works_in("the").await;

    two.decided_in_south("imports.cancel", json!({ "id": given_up["id"] }))
        .await;
    let onto = json!({ "lead": lead["id"], "plan": plan["id"] });
    two.decided_in_south("crm.apply_activity_plan", onto).await;
    assert_eq!(
        two.companies("SELECT VALUE record::id(company_ref) FROM crm_activity")
            .await,
        ["south"]
    );
    // The lead's card names the activity and its version in one choice.
    let card = two.asks("crm.lead", json!({ "id": lead["id"] })).await;
    let choice = json!({ "id": card["unfinished"][0]["selection"] });
    two.decided_in_south("crm.done_activity", choice).await;
    let card = two.asks("crm.lead", json!({ "id": lead["id"] })).await;
    assert_eq!(card["unfinished"], json!([]), "{card}");

    // The rows of a file started in the first company are the account's.
    let job = two.asks("imports.start", job).await;
    two.gate("bank.add_line").await;
    two.asks("imports.commit", json!({ "id": job["id"] })).await;
    let asked = "SELECT VALUE record::id(company) FROM approval_request WHERE state = 'pending'";
    assert_eq!(two.companies(asked).await, ["south"]);
}

/// Six modules: the owner's managers see the request and its number and decide
/// it, the other's do not, and somebody of both does it from the company the
/// request is in. A script and the assistant that start the same write ask the same people.
#[tokio::test]
async fn gated_writes_of_six_modules_are_seen_and_decided_by_the_owner() {
    let two = TwoCompanies::with(&[
        "project",
        "pos",
        "equipment",
        "calibration",
        "crm",
        "accounting",
    ])
    .await;
    let both = two.server.joins_as("both@example.com", Role::Manager).await;
    let handle = two.handle().await;
    let person = identity::get_user(&handle, "both@example.com").await;
    let person = person.expect("a manager of both").id;
    for company in ["the", "south"] {
        identity::add_company_member(&handle, company, &person)
            .await
            .expect("a member");
    }
    let switch = async |to: &str| {
        call(
            &two.server,
            &both,
            "shell.set_company",
            json!({ "company": to }),
        )
        .await
    };
    two.works_in("south").await;
    let project = two
        .asks("project.create", json!({ "name": "South works" }))
        .await;
    let task = json!({ "id": project["id"], "name": "Install" });
    let task = two.asks("project.add_task", task).await;
    let balance = json!({ "code": "CAP-1", "name": "A balance" });
    let balance = two.asks("equipment.create", balance).await;
    let programme = json!({ "equipment": "CAP-1", "intervalDays": 365 });
    two.asks("calibration.enrol", programme).await;
    let depot = json!({ "code": "SOUTH", "name": "South depot" });
    two.asks("stock.add_warehouse", depot).await;
    let till = json!({ "name": "South counter", "shelf": "SOUTH-STOCK" });
    let till = two.asks("pos.add_till", till).await;
    let paper = json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" });
    let paper = two.asks("products.create", paper).await;
    two.asks("crm.add_stage", json!({ "name": "New" })).await;
    let lead = two.asks("crm.create", json!({ "title": "A lead" })).await;
    two.works_in("the").await;

    let hours = json!({ "task": task["id"], "hours": "2", "text": "Install" });
    let table = [
        ("project.log_hours", hours.clone(), "south"),
        (
            "pos.add_quick_key",
            json!({ "till": till["id"], "product": paper["id"] }),
            "south",
        ),
        (
            "calibration.record",
            json!({ "equipment": "CAP-1", "calibratedOn": "2026-01-15", "outcome": "pass" }),
            "south",
        ),
        (
            "equipment.create_request",
            json!({ "equipment": "CAP-1", "title": "Clean it" }),
            "south",
        ),
        (
            "crm.tag",
            json!({ "id": lead["id"], "name": "hot" }),
            "south",
        ),
        (
            "accounting.add_simple_entry",
            json!({ "description": "Cash", "debitAccount": "100", "creditAccount": "102",
                    "amount": "10" }),
            "the",
        ),
    ];
    for (action, input, owner) in table {
        two.gate(action).await;
        let waiting = two.asks(action, input).await;
        assert_eq!(two.box_of(&waiting).await, [owner], "{action}: {waiting}");
        let (mine, other, elsewhere) = match owner {
            "south" => (&two.south, &two.first, "the"),
            _ => (&two.first, &two.south, "south"),
        };
        assert_eq!(two.waits_for(mine).await, (1, 1), "{action}");
        assert_eq!(two.waits_for(other).await, (0, 0), "{action}");
        switch(elsewhere).await;
        assert_eq!(two.waits_for(&both).await, (0, 0), "{action}");
        switch(owner).await;
        assert_eq!(two.waits_for(&both).await, (1, 1), "{action}");
        let inbox = call(&two.server, &both, "approvals.inbox", json!({})).await;
        let step = json!({ "step": inbox["rows"][0]["id"], "decision": "approved" });
        let (status, _) = ask(&two.server, other, "approvals.decide", step.clone()).await;
        assert_eq!(status, 403, "{action}");
        let decided = call(&two.server, &both, "approvals.decide", step).await;
        assert_eq!(decided["ran"], "done", "{action}: {decided}");
    }

    // A record's company is written once, so nothing moves while it waits.
    let moved = "UPDATE equipment SET company = company:the";
    let moved = handle.conn().query(moved).await.expect("the database");
    drop(moved.check());
    let of = "SELECT VALUE record::id(company) FROM equipment";
    assert_eq!(two.companies(of).await, ["south"], "{balance}");

    let ctx = Ctx::open(
        &two.server.db,
        &two.server.files,
        two.server.tenant.as_str(),
        &two.asker,
    )
    .await
    .expect("a session");
    let registry = crate::modules::registry_with_scripts(true).expect("the registry");
    for (who, action, input) in [
        (
            ctx.as_script("robot", vec!["crm.tag".into()]),
            "crm.tag",
            json!({ "id": lead["id"], "name": "warm" }),
        ),
        (ctx.as_an_agent(), "project.log_hours", hours.clone()),
    ] {
        let asked = registry.call(&who, action, input).await;
        let asked = asked.expect("a write that waits");
        assert_eq!(two.box_of(&asked).await, ["south"], "{action}: {asked}");
    }

    // One filed in the first company before the write said whose it is: a yes
    // of the first company's changes nothing of the second's.
    let older = two.asks("project.log_hours", hours).await;
    let request = older["request"].as_str().expect("a request");
    xlarge_platform::approval::belongs_to(&handle, request, "the")
        .await
        .expect("filed as it used to be");
    let inbox = call(&two.server, &two.first, "approvals.inbox", json!({})).await;
    let step = json!({ "step": inbox["rows"][0]["id"], "decision": "approved" });
    let answer = call(&two.server, &two.first, "approvals.decide", step).await;
    assert_eq!(answer["ran"], "approvals.write_company_changed", "{answer}");
    let hours = two
        .companies("SELECT VALUE record::id(id) FROM project_hours")
        .await;
    assert_eq!(hours.len(), 1, "only the one its own company approved");
}

/// With one company there is nothing to tell apart: the same names wait, a
/// number nothing goes by included, and so in a workspace whose records say no
/// company.
#[tokio::test]
async fn one_company_asks_as_before() {
    let server = ready().await;
    server.owner().await;
    let tenant = server.tenant.as_str();
    for module in ["project", "expense", "payment", "accounting"] {
        xlarge_platform::entitlement::grant(&server.db, tenant, module, None, None)
            .await
            .expect("granted");
    }
    let asker = server.joins_as("asker@example.com", Role::Manager).await;
    let decider = server.joins_as("decider@example.com", Role::Manager).await;
    let handle = server.db.tenant(&server.tenant).await.expect("tenant");
    let given = json!({ "person": "asker@example.com", "amount": "100" });
    let advance = call(&server, &asker, "expense.grant_advance", given).await;
    let project = call(
        &server,
        &asker,
        "project.create",
        json!({ "name": "Works" }),
    )
    .await;
    let task = json!({ "id": project["id"], "name": "Install" });
    let task = call(&server, &asker, "project.add_task", task).await;
    for (action, input) in [
        (
            "expense.settle_advance",
            json!({ "advance": advance["code"], "claim": "EXP-1" }),
        ),
        (
            "expense.settle_advance",
            json!({ "advance": "ADV-0", "claim": "EXP-1" }),
        ),
        ("payment.dealt_with", json!({ "order": "none" })),
        ("imports.cancel", json!({ "id": "none" })),
        (
            "accounting.post_accrual",
            json!({ "id": "{}", "journal": "general" }),
        ),
        (
            "project.log_hours",
            json!({ "task": task["id"], "hours": "2", "text": "Install" }),
        ),
    ] {
        let subject = format!("action:{action}");
        xlarge_platform::approval::ensure_default_policy(&handle, &subject, &["manager"])
            .await
            .expect("a policy");
        let waiting = call(&server, &asker, action, input).await;
        assert_eq!(waiting["waiting"], true, "{action}: {waiting}");
    }
    let inbox = call(&server, &decider, "approvals.inbox", json!({})).await;
    assert_eq!(inbox["rows"].as_array().expect("rows").len(), 6, "{inbox}");
}
