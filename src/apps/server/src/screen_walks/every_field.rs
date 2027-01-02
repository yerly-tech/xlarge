// file-size: one walk fills in every field of every form; its body is a single function that cannot be cut without changing it.
//! Every field of every form reaches the record it saves.
#![cfg(test)]

use super::list_actions::{Records, check_searches};
use crate::walk_helpers::*;

#[test]
fn every_field_of_every_form_reaches_the_record_it_saves_and_list_actions_search_those_records() {
    // `#[tokio::test]` pins this walk's future on the test thread's stack.
    // Drafting a course grew that future past the stack (spec 168), so the
    // future is on the heap and the thread has room to poll it.
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("Failed building the Runtime")
                .block_on(Box::pin(walk_every_field_of_every_form()));
        })
        .expect("a thread")
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
}

async fn walk_every_field_of_every_form() {
    // A field names a key of what the form sends. One written in snake case
    // reached an action that reads camel case, and what was typed into it
    // was dropped with a 200. So every form is filled in completely, and
    // every value is looked for in what came back.
    let server = ready().await;
    let owner = server.owner().await;
    static IYS: std::sync::LazyLock<xlarge_module_campaigns::iys::Fake> =
        std::sync::LazyLock::new(xlarge_module_campaigns::iys::Fake::new);
    let _ = xlarge_module_campaigns::iys::wire(&*IYS);
    // An example written as a code is shown as its words, and the words
    // are what a person would type after it.
    let english = modules::dictionary("en").expect("English");

    // A world the forms can be filled against.
    //
    // Most forms make a row out of nothing. A few act on what is already
    // there — giving stock out needs stock — and exempting those would
    // leave exactly the field names most likely to drift untested, which is
    // the opposite of the point. So the world is made first, through the
    // same door, and then every form is filled like any other.
    for (action, context) in [
        (
            // A card names a department, and departments has no form of
            // its own to have made one by then.
            "departments.create",
            serde_json::json!({ "code": "QA", "name": "Quality" }),
        ),
        (
            // Maintenance names an instrument and a person, and moving work
            // on needs a piece of work to move.
            "equipment.create",
            // With a meter, so a plan's form may be due by it too.
            serde_json::json!({ "code": "0-EQ", "name": "Balance", "meterUnit": "hours" }),
        ),
        (
            "employees.create",
            serde_json::json!({ "name": "A technician" }),
        ),
        (
            // Setting a figure's month picks the figure (spec 079).
            "accounting.add_kpi",
            serde_json::json!({ "name": "Samples a day", "unit": "samples", "direction": "up" }),
        ),
        (
            "equipment.create_request",
            serde_json::json!({ "equipment": "0-EQ", "title": "Check the balance" }),
        ),
        (
            "products.create",
            // The code starts with a digit so that this product is the
            // first row `products.list` offers, whatever else the forms
            // above it have created by then: a picker is filled with the
            // first row, and the stock received below is this product's.
            serde_json::json!({ "sku": "0-MOVES", "name": "Something to move", "unit": "KG" }),
        ),
    ] {
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{action}: {answer}");
    }
    // The product is kept in batches, because the form that gives stock out
    // asks for one and every field is filled. The batch is the one its
    // placeholder names, so what the test types is what a person is shown.
    // Kept in batches is a stock field on the product that no screen sets
    // yet, so it is set here the way the schema allows.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    handle
        .conn()
        .query("UPDATE product SET stock_lot_tracked = true, version += 1 WHERE sku = '0-MOVES'")
        .await
        .expect("a query")
        .check()
        .expect("kept in batches");
    // A period budget with one line, so the budget line form's picker over
    // `accounting.budgets` has a row to offer; no screen makes a budget
    // before that form is sent.
    let mut cash = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM account WHERE code = '100' LIMIT 1")
        .await
        .expect("a query")
        .check()
        .expect("cash");
    let cash: Option<String> = cash.take(0).expect("cash");
    let cash = cash.expect("the seeded cash account");
    let (status, budget) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "accounting.add_budget",
                                "context": { "name": "Walk budget", "firstDay": "2026-01-01",
                                             "lastDay": "2026-12-31", "action": "warn" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "accounting.add_budget: {budget}");
    let (status, line) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "accounting.add_budget_line",
                                "context": { "budget": budget["id"], "account": cash,
                                             "amount": "1000" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "accounting.add_budget_line: {line}");
    for (action, context) in [
        (
            "stock.find_or_create_lot",
            serde_json::json!({ "sku": "0-MOVES", "code": "L-2026-001" }),
        ),
        (
            "stock.receive",
            serde_json::json!({
                "sku": "0-MOVES", "lot": "L-2026-001", "from": "SUPPLIER", "to": "STOCK",
                "qty": "1000"
            }),
        ),
    ] {
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{action}: {answer}");
    }
    // A size of 0-MOVES, so the receipt form's variant picker has a row that
    // is not the product's own default. The code sorts before every seeded
    // SKU, so it is the first row the picker offers, and a receipt that names
    // it stores that id (spec 187). A receipt that leaves the box empty stays
    // on the default, which the warehouse already counts.
    let (status, listed) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "products.list",
                "context": { "limit": 20 }
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "products.list: {listed}");
    let product = listed["rows"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["sku"] == "0-MOVES"))
        .expect("0-MOVES");
    let (status, size) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "products.add_attribute",
                "context": { "name": "Walk size", "values": ["M"] }
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "products.add_attribute: {size}");
    let (status, set) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "products.set_attributes",
                "context": {
                    "id": product["id"],
                    "version": product["version"],
                    "attributes": [size["id"]]
                }
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "products.set_attributes: {set}");
    let (status, variant) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "products.add_variant",
                "context": {
                    "product": product["id"],
                    "code": "0-M1",
                    "values": [size["values"][0]["id"]]
                }
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "products.add_variant: {variant}");
    // Somebody else's request, for the owner to decide on the decide form.
    xlarge_platform::approval::ensure_default_policy(&handle, "stock.adjustment", &["manager"])
        .await
        .expect("a policy");
    let manager = server.joins(Role::Manager).await;
    let (status, answer) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "stock.ask_to_adjust", "context": {
                "sku": "0-MOVES", "lot": "L-2026-001", "from": "COUNT", "to": "STOCK", "qty": "2"
            } }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 200, "stock.ask_to_adjust: {answer}");

    // A box that asks for a file is filled with a real one, through the
    // same door a person's browser uses. The header is built from what the
    // first form the import offers actually reads, so that `imports.start`
    // recognises the file rather than refusing it for having no column it
    // knows — the rows inside it may be anything, because checking a file
    // answers with a job and its counts either way.
    let (status, targets) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.targets", "context": {} }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{targets}");
    let columns: Vec<String> = targets["rows"][0]["columns"]
        .as_array()
        .expect("the first form the import offers")
        .iter()
        .filter_map(|column| column["field"].as_str().map(str::to_string))
        .collect();
    assert!(!columns.is_empty(), "a target with no columns: {targets}");
    let csv = format!(
        "{}\n{}\n",
        columns.join(","),
        columns.iter().map(|_| "x").collect::<Vec<_>>().join(",")
    );
    let pasted = format!(
        "{}\n{}",
        columns.join("\t"),
        columns.iter().map(|_| "y").collect::<Vec<_>>().join("\t")
    );
    let (status, uploaded) = server
        .send_json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/files")
                .header("authorization", format!("Bearer {owner}"))
                .header("content-type", "text/csv")
                .header("x-file-name", "rows.csv")
                .header("x-file-retention", "scratch")
                .body(Body::from(csv))
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{uploaded}");
    let file = uploaded["id"].as_str().expect("an attachment").to_string();

    // And a picture, for the boxes that ask for one. Two uploads rather
    // than one, because a `file` box says what it takes: handing the
    // letterhead form a spreadsheet is rightly refused, and a test that
    // sent the same bytes everywhere proved the boxes were interchangeable
    // when they are not.
    //
    // A file of its own per box, too. The spreadsheet above is uploaded
    // with `scratch` retention and the import that reads it deletes it
    // when its job ends, so a second form asking for a file later in this
    // loop was handed the id of something that no longer existed.
    let picture = async |name: &str| {
        let (status, uploaded) = server
            .send_json(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/files")
                    .header("authorization", format!("Bearer {owner}"))
                    .header("content-type", "image/png")
                    .header("x-file-name", name)
                    .body(Body::from(ONE_PIXEL_PNG.to_vec()))
                    .expect("a request"),
            )
            .await;
        assert_eq!(status, 200, "{uploaded}");
        uploaded["id"].as_str().expect("an attachment").to_string()
    };
    let mut pictures = Vec::new();
    // One for every picture box: two of them the personnel card's photo, on
    // the staff card and one's own (spec 118).
    for n in 0..6 {
        pictures.push(picture(&format!("logo-{n}.png")).await);
    }

    // A customer, for the screens that are about one, and the seller an
    // invoice to them names.
    server.sells().await;
    let (status, partner) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "partners.create",
                                "context": { "name": "A customer", "taxNumber": "2222222224" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{partner}");
    // A line of theirs without VAT says why: 351, a sale that is no exemption.
    let (status, position) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "invoice.save_fiscal_position",
                                "context": { "name": "Without VAT", "exemptionCode": "351" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{position}");
    let (status, fiscal) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "invoice.set_partner_fiscal",
                                "context": { "id": partner["id"], "version": 0,
                                             "fiscalPosition": position["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{fiscal}");
    // A customer group, so the price-rule form's picker has one to choose.
    // No screen creates a tag before that form is sent.
    let (status, tag) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "partners.add_tag",
                                "context": { "name": "Shops" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{tag}");
    // A card, for the screen on which one is corrected, leaves and comes
    // back (spec 009).
    let (status, card) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "employees.create",
                                "context": { "name": "A card for the forms" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{card}");
    let card = card["id"].as_str().expect("a card").to_string();
    // A loyalty card, for the screen that tops it up and shows its history
    // (spec 178, A54).
    let (status, programs) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "loyalty.programs",
                                "context": { "limit": 1 } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{programs}");
    let program = programs["rows"][0]["id"]
        .as_str()
        .expect("the seeded loyalty program")
        .to_string();
    let (status, loyalty_card) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "loyalty.issue_card",
                                "context": { "code": "FORMS-1", "program": program,
                                             "kind": "points", "points": 1000,
                                             "balanceKurus": "100" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{loyalty_card}");
    let loyalty_card = loyalty_card["id"]
        .as_str()
        .expect("a loyalty card")
        .to_string();
    // A department, for its own screen and for the head `employees` names
    // on it (spec 009).
    let (status, department) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "departments.create",
                                "context": { "code": "FORMS",
                                             "name": "A department for the forms" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{department}");
    let department = department["id"].as_str().expect("a department").to_string();
    // A fault on the balance, for the screen on which it is put with
    // work, and resolved (spec 034).
    let (status, fault) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "equipment.report_fault",
                                "context": { "title": "A fault for the forms",
                                             "equipment": "0-EQ" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{fault}");
    let fault = fault["id"].as_str().expect("a fault").to_string();
    // An instrument with a meter, for the screen on which a reading is
    // recorded and the last one struck out (spec 034).
    let (status, metered) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "equipment.create",
                                "context": { "code": "Z-METER", "name": "A pump",
                                             "meterUnit": "hours" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{metered}");
    let metered = metered["id"].as_str().expect("an instrument").to_string();

    // The owner is on the staff: a card linked to their account, for the
    // screens that are one's own (personnel's, spec 118).
    let (status, people) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "identity.list",
                                "context": { "limit": 200 } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "identity.list: {people}");
    let account = people["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|person| person["email"] == "owner@example.com")
        .expect("the owner's account")["id"]
        .clone();
    let (status, own_card) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "employees.create",
                                "context": { "name": "owner@example.com" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "employees.create: {own_card}");
    let (status, linked) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "employees.link_user",
                                "context": { "id": own_card["id"], "version": own_card["version"],
                                             "user": account } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "employees.link_user: {linked}");

    // An instrument that is in calibration whatever day this runs on —
    // calibrated yesterday, due in three hundred days — for the pickers
    // that offer only instruments usable today. `Z-` so that it sorts after
    // `0-EQ`, which the calibration forms enrol and read from their own
    // examples.
    let today = chrono::Utc::now().date_naive();
    for (action, context) in [
        (
            "equipment.create",
            serde_json::json!({ "code": "Z-CAL", "name": "A pH meter" }),
        ),
        (
            "calibration.enrol",
            serde_json::json!({ "equipment": "Z-CAL", "intervalDays": 365 }),
        ),
        (
            "calibration.record",
            serde_json::json!({ "equipment": "Z-CAL",
                                "calibratedOn": (today - chrono::Days::new(1)).to_string(),
                                "dueOn": (today + chrono::Days::new(300)).to_string(),
                                "outcome": "pass" }),
        ),
    ] {
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{action}: {answer}");
    }

    // A job given to the owner and begun (spec 110), so its screen offers the
    // close to ask for, and then the sending back.
    let (status, work_order) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "work_orders.create",
                                "context": { "title": "Inspect the hoods", "kind": "inspection",
                                             "person": "owner@example.com" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{work_order}");
    let (status, work_order) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "work_orders.start",
                                "context": { "id": work_order["id"],
                                             "version": work_order["version"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{work_order}");
    let work_order = work_order["id"].as_str().expect("a job").to_string();

    // A team, and an event for everybody (spec 111), for their screens and
    // the pickers that offer them.
    let (status, team) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "teams.create",
                                "context": { "name": "Night shift",
                                             "lead": "owner@example.com" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{team}");
    let team = team["id"].as_str().expect("a team").to_string();
    let (status, company_event) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "company_events.create",
                                "context": { "title": "Safety briefing",
                                             "startsAt": "2030-11-02T09:00" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{company_event}");
    let company_event = company_event["id"].as_str().expect("an event").to_string();

    // A shift, a handover from it, and a leave request of the owner's, for
    // attendance's screens and pickers (spec 112).
    for (action, context) in [
        (
            "attendance.add_shift",
            serde_json::json!({ "name": "Day", "starts": "08:00", "ends": "16:00" }),
        ),
        (
            "attendance.hand_over",
            serde_json::json!({ "shift": "Day", "note": "Oven 2 runs hot" }),
        ),
    ] {
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{action}: {answer}");
    }
    let (status, leave_request) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "attendance.ask_leave",
                                "context": { "kind": "annual", "from": "2030-06-03",
                                             "to": "2030-06-05" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{leave_request}");
    let leave_request = leave_request["id"].as_str().expect("a request").to_string();

    // An expense claim of the owner's with one expense, for its screens and
    // the line's (spec 113).
    let (status, expense_claim) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "expense.create",
                                "context": { "title": "Ankara visit", "period": "2030-06" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{expense_claim}");
    let expense_claim = expense_claim["id"].as_str().expect("a claim").to_string();
    let (status, receipt) = server
        .send_json(an_upload(&owner, "receipt.pdf", None))
        .await;
    assert_eq!(status, 200, "{receipt}");
    let (status, with_a_line) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "expense.add_line",
                                "context": { "id": expense_claim, "day": "2030-06-03",
                                             "category": "travel", "gross": "120",
                                             "vatCode": "KDV20A", "file": receipt["id"] } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{with_a_line}");
    let expense_line = with_a_line["items"][0]["id"]
        .as_str()
        .expect("a line")
        .to_string();

    // A fixed asset and a vehicle, for their screens (spec 114).
    let (status, fixed_asset) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "assets.create",
                                "context": { "code": "WALK-1", "name": "Fume hood",
                                             "category": "machinery", "acquiredOn": "2030-01-10",
                                             "cost": "12000", "lifeMonths": 60 } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{fixed_asset}");
    let fixed_asset = fixed_asset["id"].as_str().expect("an asset").to_string();
    let (status, vehicle) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "vehicles.create",
                                "context": { "plate": "34 WLK 1", "make": "Fiat",
                                             "model": "Doblo", "year": 2022 } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{vehicle}");
    let vehicle = vehicle["id"].as_str().expect("a vehicle").to_string();

    // An incident and a risk, for their screens (spec 115).
    let (status, ohs_incident) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "ohs.report",
                                "context": { "kind": "near_miss", "occurredAt": "2026-01-14T10:30",
                                             "what": "A pallet slipped" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{ohs_incident}");
    let ohs_incident = ohs_incident["id"]
        .as_str()
        .expect("an incident")
        .to_string();
    let (status, ohs_risk) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "ohs.add_risk",
                                "context": { "hazard": "A wet ramp", "place": "Loading bays",
                                             "likelihoodBefore": 4, "severityBefore": 4,
                                             "likelihoodAfter": 2, "severityAfter": 2 } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{ohs_risk}");
    let ohs_risk = ohs_risk["id"].as_str().expect("a risk").to_string();

    // What each screen that is about one record is about. A map rather
    // than one id for all of them: a payment is about a payment and a
    // return is about a return, and a test that fed the wrong one would be
    // green only because the action refused it.
    // A day's rate is typed for a currency the workspace offers and does
    // not keep its books in: the dollar, sown switched on (spec 013).
    let dollar = {
        let handle = server.db.tenant(&server.tenant).await.expect("a handle");
        xlarge_module_currency::published::by_code(&handle, "USD")
            .await
            .expect("the currencies")
            .expect("the dollar")
            .id
    };
    // A draft quote for the first customer, whose screen takes lines.
    let quote = {
        let (status, customers) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "partners.list", "context": {} }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{customers}");
        let customer = customers["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["kind"] != "supplier")
            .expect("a customer")["id"]
            .clone();
        let (status, quote) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "sales.create_quote",
                                    "context": { "partner": customer } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{quote}");
        quote["id"].as_str().expect("a quote").to_string()
    };
    // A draft sales order for the same customer (spec 015).
    let order = {
        let (status, quote) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "sales.quote",
                                    "context": { "id": quote } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{quote}");
        let (status, order) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "sales.create_order",
                                    "context": { "partner": quote["partner"] } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{order}");
        order["id"].as_str().expect("an order").to_string()
    };
    // An open stocktake of the warehouse and a draft transfer out of it
    // (spec 017), with a second shelf inside the warehouse to go to.
    let (stocktake, transfer) = {
        let mut answers = Vec::new();
        for (action, context) in [
            (
                "stock.add_location",
                serde_json::json!({ "code": "STOCK-B", "name": "Shelf B",
                                    "kind": "internal", "parent": "STOCK" }),
            ),
            ("stock.open_count", serde_json::json!({ "place": "STOCK" })),
            (
                "stock.new_transfer",
                serde_json::json!({ "from": "STOCK", "to": "STOCK-B" }),
            ),
        ] {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answers.push(answer["id"].as_str().unwrap_or_default().to_string());
        }
        (answers[1].clone(), answers[2].clone())
    };
    // An open pick list, so the phone screen has one to scan. The scan
    // itself answers the whole list and is walked in
    // `stock/tests/picking_batch.rs` (spec 178).
    let pick_batch = {
        let handle = server.db.tenant(&server.tenant).await.expect("a handle");
        let picking = xlarge_module_stock::routes::open_picking(
            &handle,
            "WALK-PICK",
            "pick",
            "STOCK",
            "CUSTOMER",
            "0-MOVES",
            rust_decimal::Decimal::from(2),
        )
        .await
        .expect("a picking");
        let who = identity::get_user(&handle, "owner@example.com")
            .await
            .expect("the owner")
            .id;
        let (status, batch) = server
            .post(
                serde_json::json!({
                    "surfaceId": "",
                    "action": "stock.open_pick_batch",
                    "context": {
                        "kind": "batch",
                        "pickings": [picking.id],
                        "responsible": who,
                    }
                }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{batch}");
        batch["id"].as_str().expect("a pick list").to_string()
    };
    // A supplier, an approved purchase order with a line still to come,
    // and an approved material request (spec 019). The workspace's own
    // approval tier is put away first, so the order is approved as it is
    // sent: the forms here are about what they send, and approval has
    // its own tests.
    let (purchase_order, purchase_line, material_request, purchase_blanket) = {
        let handle = server.db.tenant(&server.tenant).await.expect("a handle");
        handle
            .conn()
            .query("DELETE approval_policy WHERE subject = 'purchase.order'")
            .await
            .and_then(|response| response.check())
            .expect("the tier put away");
        let call = async |action: &str, context: serde_json::Value| {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        };
        let supplier = call(
            "partners.create",
            serde_json::json!({ "name": "Reagent Co", "kind": "supplier" }),
        )
        .await;
        let products = call("products.list", serde_json::json!({})).await;
        let sku = products["rows"][0]["sku"]
            .as_str()
            .expect("a product")
            .to_string();
        let po = call(
            "purchase.create_order",
            serde_json::json!({ "partner": supplier["id"] }),
        )
        .await;
        let line = call(
            "purchase.add_line",
            serde_json::json!({ "id": po["id"], "product": sku, "qty": "100",
                                "unitPrice": "5", "vatCode": "KDV20A" }),
        )
        .await;
        let now = call("purchase.order", serde_json::json!({ "id": po["id"] })).await;
        call(
            "purchase.submit",
            serde_json::json!({ "id": po["id"], "version": now["version"] }),
        )
        .await;
        // Another order, some of it received, so a return to the
        // supplier has a receipt to pick (spec 025).
        let received = call(
            "purchase.create_order",
            serde_json::json!({ "partner": supplier["id"] }),
        )
        .await;
        let received_line = call(
            "purchase.add_line",
            serde_json::json!({ "id": received["id"], "product": sku, "qty": "20",
                                "unitPrice": "5", "vatCode": "KDV20A" }),
        )
        .await;
        call(
            "purchase.submit",
            serde_json::json!({ "id": received["id"], "version": received["version"] }),
        )
        .await;
        call(
            "purchase.receive",
            serde_json::json!({ "id": received_line["id"], "qty": "10", "place": "STOCK",
                                "lot": "WORLD-1", "expiresOn": "2099-12-31" }),
        )
        .await;
        let request = call(
            "purchase.raise_request",
            serde_json::json!({ "product": sku, "qty": "2" }),
        )
        .await;
        handle
            .conn()
            .query(
                "UPDATE type::record('material_request', $id) SET state = 'approved', version += 1",
            )
            .bind(("id", request["id"].as_str().expect("a request").to_string()))
            .await
            .and_then(|response| response.check())
            .expect("the request approved");
        let blanket = call(
            "purchase.add_blanket",
            serde_json::json!({
                "partner": supplier["id"],
                "fromOn": "2020-01-01",
                "toOn": "2099-12-31",
            }),
        )
        .await;
        (
            po["id"].as_str().expect("an order").to_string(),
            line["id"].as_str().expect("a line").to_string(),
            request["id"].as_str().expect("a request").to_string(),
            blanket["id"].as_str().expect("a blanket order").to_string(),
        )
    };
    // A confirmed sales order nobody has invoiced, for the "invoice a
    // sales order" picker, and a draft invoice in dollars with a line, so
    // its issue form keeps the Central Bank rate it sends (spec 020).
    let draft_invoice = {
        let call = async |action: &str, context: serde_json::Value| {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        };
        let partners = call("partners.list", serde_json::json!({})).await;
        let customer = partners["rows"]
            .as_array()
            .expect("partners")
            .iter()
            .find(|row| row["kind"] != "supplier")
            .expect("a customer")["id"]
            .clone();
        let products = call("products.list", serde_json::json!({})).await;
        let sku = products["rows"][0]["sku"].clone();
        let order = call(
            "sales.create_order",
            serde_json::json!({ "partner": customer }),
        )
        .await;
        call(
            "sales.add_order_line",
            serde_json::json!({ "id": order["id"], "product": sku, "qty": "1",
                                "unitPrice": "10", "vatCode": "KDV20" }),
        )
        .await;
        let now = call("sales.order", serde_json::json!({ "id": order["id"] })).await;
        call(
            "sales.confirm_order",
            serde_json::json!({ "id": order["id"], "version": now["version"] }),
        )
        .await;
        // Ship the confirmed order so the e-despatch picker can search
        // for a real delivery number. The order is still unbilled.
        call(
            "stock.ship_order",
            serde_json::json!({ "order": order["id"] }),
        )
        .await;
        let invoice = call(
            "invoice.create",
            serde_json::json!({ "partner": customer, "currency": "USD" }),
        )
        .await;
        call(
            "invoice.add_line",
            serde_json::json!({ "id": invoice["id"], "description": "Analysis", "qty": "1",
                                "unitPrice": "10", "vatCode": "KDV20" }),
        )
        .await;
        invoice["id"].as_str().expect("an invoice").to_string()
    };
    // An issued invoice in lira with a payment and a return standing
    // against it, for the screens of a payment and of a return (spec 026).
    let (payment, invoice_return, bank_account, bank_line, bank_suggestion, cheque) = {
        let call = async |action: &str, context: serde_json::Value| {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        };
        let partners = call("partners.list", serde_json::json!({})).await;
        let customer = partners["rows"]
            .as_array()
            .expect("partners")
            .iter()
            .find(|row| row["kind"] != "supplier")
            .expect("a customer")["id"]
            .clone();
        let invoice = call("invoice.create", serde_json::json!({ "partner": customer })).await;
        call(
            "invoice.add_line",
            serde_json::json!({ "id": invoice["id"], "description": "Analysis", "qty": "5",
                                "unitPrice": "100", "vatCode": "KDV20" }),
        )
        .await;
        let now = call(
            "invoice.invoice",
            serde_json::json!({ "id": invoice["id"] }),
        )
        .await;
        call(
            "invoice.issue",
            serde_json::json!({ "id": invoice["id"], "version": now["version"] }),
        )
        .await;
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let payment = call(
            "invoice.record_payment",
            serde_json::json!({ "id": invoice["id"], "paidOn": today, "amount": "50",
                                "method": "cash" }),
        )
        .await;
        let back = call(
            "invoice.start_return",
            serde_json::json!({ "id": invoice["id"], "documentKind": "return_form",
                                "documentOn": today }),
        )
        .await;
        // A bank account, a statement line that pays what is still open
        // on the invoice, and a cheque received (spec 028).
        let bank_account = call(
            "bank.add_account",
            serde_json::json!({ "name": "Main", "bank": "Ziraat",
                                "iban": "TR420001000000000000000001", "ledgerAccount": "102" }),
        )
        .await;
        let open = call(
            "invoice.invoice",
            serde_json::json!({ "id": invoice["id"] }),
        )
        .await;
        let line = call(
            "bank.add_line",
            serde_json::json!({ "account": "Main", "bankId": "B-1", "day": today,
                                "amount": open["open"], "counterparty": "A customer" }),
        )
        .await;
        let cheque = call(
            "bank.add_cheque",
            serde_json::json!({ "kind": "received", "partner": customer, "bank": "Ziraat",
                                "number": "0001", "amount": "100", "dueOn": "2099-01-01" }),
        )
        .await;
        let line = line["id"].as_str().expect("a line").to_string();
        (
            payment["id"].as_str().expect("a payment").to_string(),
            back["id"].as_str().expect("a return").to_string(),
            bank_account["id"]
                .as_str()
                .expect("a bank account")
                .to_string(),
            line.clone(),
            format!("{line}#{}", invoice["id"].as_str().expect("an invoice")),
            cheque["id"].as_str().expect("a cheque").to_string(),
        )
    };
    // Money PayTR took twice, for the form that marks one as dealt with. PayTR
    // is not called in this walk, so the row is written as its notice leaves it.
    server
        .db
        .tenant(&server.tenant)
        .await
        .expect("a handle")
        .conn()
        .query(
            "CREATE credit_purchase:package SET credits = 100, amount_kurus = 1200, currency = 'TRY',
                 state = 'paid', transaction = 'refundable';
             CREATE payment_transaction:refundable SET provider = 'transfer', document_kind = 'credit',
                 document_id = 'package', state = 'done', amount_kurus = 1200, currency = 'TRY', link = 'paid-package';
             CREATE payment_transaction:twice SET provider = 'paytr', document_kind = 'cart',
                 document_id = 'cart-1', amount_kurus = 1200, currency = 'TRY', link = 'taken-twice';
             CREATE type::record('payment_try', '01TAKENTWICE') SET payment = payment_transaction:twice,
                 state = 'paid', unplaced = 'payment.paytr_paid_twice'",
        )
        .await
        .expect("the database")
        .check()
        .expect("a payment to look at");
    // A folder, a document with an earlier version kept, a signature
    // asked for it and a contract, for the documents screens (spec 021).
    let (folder, document, revision, signature, contract) = {
        let call = async |action: &str, context: serde_json::Value| {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        };
        let folder = call(
            "documents.add_folder",
            serde_json::json!({ "name": "Quality" }),
        )
        .await;
        let document = call(
            "documents.register",
            serde_json::json!({ "title": "Sample receipt", "reference": "Binder 1" }),
        )
        .await;
        let published = call(
            "documents.publish",
            serde_json::json!({ "id": document["id"], "version": document["version"],
                                "reference": "Binder 2" }),
        )
        .await;
        let signature = call(
            "documents.request_signature",
            serde_json::json!({ "id": document["id"], "signerName": "A signer",
                                "signerEmail": "signer@example.com" }),
        )
        .await;
        let partners = call("partners.list", serde_json::json!({})).await;
        let contract = call(
            "documents.new_contract",
            serde_json::json!({ "title": "Analysis agreement",
                                "renewal": "automatic", "endsOn": "2026-12-31",
                                "partner": partners["rows"][0]["id"],
                                "startsOn": "2026-01-01" }),
        )
        .await;
        let text = |value: &serde_json::Value| value.as_str().expect("an id").to_string();
        (
            text(&folder["id"]),
            text(&document["id"]),
            text(&published["revisions"][0]["id"]),
            text(&signature["id"]),
            text(&contract["id"]),
        )
    };
    // A check point, a nonconformity under investigation, an open
    // incident and complaint, and a checklist with a run, for the
    // quality screens (spec 022).
    let (point, nonconformity, incident, complaint, template, checklist_run) = {
        let call = async |action: &str, context: serde_json::Value| {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        };
        let point = call(
            "quality.add_point",
            serde_json::json!({ "name": "pH of buffer", "minValue": "6.5", "maxValue": "7.5" }),
        )
        .await;
        let opened = call(
            "quality.open_nonconformity",
            serde_json::json!({ "title": "Warm sample" }),
        )
        .await;
        let investigating = call(
            "quality.investigate",
            serde_json::json!({ "id": opened["id"], "version": opened["version"] }),
        )
        .await;
        let incident = call(
            "quality.report_incident",
            serde_json::json!({ "title": "Door left open" }),
        )
        .await;
        let complaint = call(
            "quality.receive_complaint",
            serde_json::json!({ "customerName": "A customer", "title": "Late report" }),
        )
        .await;
        let template = call(
            "quality.add_template",
            serde_json::json!({ "name": "Weekly check" }),
        )
        .await;
        call(
            "quality.add_item",
            serde_json::json!({ "id": template["id"], "text": "Balance is level" }),
        )
        .await;
        let run = call(
            "quality.start_run",
            serde_json::json!({ "id": template["id"] }),
        )
        .await;
        let text = |value: &serde_json::Value| value.as_str().expect("an id").to_string();
        (
            text(&point["id"]),
            text(&investigating["id"]),
            text(&incident["id"]),
            text(&complaint["id"]),
            text(&template["id"]),
            text(&run["id"]),
        )
    };
    // A CAPA (on the incident, so the nonconformity keeps its version), an
    // audit under way with a finding, a draft review, a risk, an objective
    // and a survey, for the qms screens (specs 100 to 102, spec 207 step
    // 3.C).
    let (capa, qms_audit, qms_finding, qms_review, qms_risk, qms_objective, qms_survey) = {
        let call = async |action: &str, context: serde_json::Value| {
            let (status, answer) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        };
        let capa = call(
            "qms.open",
            serde_json::json!({ "kind": "incident", "id": incident }),
        )
        .await;
        let planned = call(
            "qms.plan_audit",
            serde_json::json!({ "title": "Yearly audit", "plannedOn": "2099-01-15" }),
        )
        .await;
        let started = call(
            "qms.start_audit",
            serde_json::json!({ "id": planned["id"], "version": planned["version"] }),
        )
        .await;
        let finding = call(
            "qms.add_finding",
            serde_json::json!({
                "id": started["id"], "version": started["version"], "title": "A gap"
            }),
        )
        .await;
        let review = call(
            "qms.draft_review",
            serde_json::json!({ "title": "First quarter", "heldOn": "2099-03-31" }),
        )
        .await;
        let risk = call(
            "qms.add_risk",
            serde_json::json!({
                "title": "The supplier is late", "kind": "risk", "likelihood": 2,
                "impact": 3, "reviewOn": "2099-01-01"
            }),
        )
        .await;
        let objective = call(
            "qms.add_objective",
            serde_json::json!({
                "title": "On time", "target": "Nine in ten", "measure": "Orders on time"
            }),
        )
        .await;
        let survey = call(
            "qms.add_survey",
            serde_json::json!({ "title": "Spring survey", "askedOn": "2099-04-01" }),
        )
        .await;
        let text = |value: &serde_json::Value| value.as_str().expect("an id").to_string();
        (
            text(&capa["id"]),
            text(&started["id"]),
            text(&finding["id"]),
            text(&review["id"]),
            text(&risk["id"]),
            text(&objective["id"]),
            text(&survey["id"]),
        )
    };
    // A key to revoke, and a webhook to open (spec 023).
    let webhook = {
        let (status, made) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "apikeys.add", "context": {
                    "name": "Spare key", "person": "owner@example.com"
                } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{made}");
        let (status, hook) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "webhooks.add", "context": {
                    "url": "https://hooks.example.com/world", "events": "invoice.issued"
                } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{hook}");
        // Authority lent, so the list of delegations has a row (spec 025).
        server.joins(Role::Manager).await;
        let (status, lent) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "approvals.lend", "context": {
                    "delegate": "manager@example.com", "startsOn": "2099-01-01",
                    "endsOn": "2099-01-02", "reason": "On leave"
                } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{lent}");
        // A request for quotation open for offers (spec 025).
        let (status, products) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "products.list",
                                    "context": { "limit": 1 } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{products}");
        let (status, asked) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "purchase.add_rfq", "context": {
                    "product": products["rows"][0]["sku"], "qty": "2"
                } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{asked}");
        let (status, opened) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "purchase.open_rfq", "context": {
                    "id": asked["id"], "version": asked["version"]
                } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{opened}");
        // A journal entry, and an account to open (spec 027).
        let (status, entry) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "accounting.add_simple_entry",
                    "context": { "description": "Opening cash", "debitAccount": "100",
                                 "creditAccount": "500", "amount": "10" } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{entry}");
        let (status, accounts) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "accounting.accounts",
                                    "context": { "limit": 1 } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{accounts}");
        (
            hook["id"].as_str().expect("an id").to_string(),
            asked["id"].as_str().expect("an id").to_string(),
            entry["id"].as_str().expect("an id").to_string(),
            accounts["rows"][0]["id"]
                .as_str()
                .expect("an id")
                .to_string(),
        )
    };
    let (webhook, rfq, journal_entry, ledger_account) = webhook;
    // A report somebody asked for, to answer (spec 038).
    let (status, report_request) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "reports.ask", "context": {
                "title": "Samples by customer", "need": "How many each sent"
            } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{report_request}");
    let report_request = report_request["id"].as_str().expect("an id").to_string();
    // A draft mail, which a module's work queues and a person corrects and
    // sends (spec 076).
    let system =
        xlarge_platform::context::Ctx::system(&server.db, &server.files, server.tenant.as_str())
            .await
            .expect("a context");
    let draft_mail = xlarge_platform::outgoing::queue(
        &system,
        xlarge_platform::outgoing::Outgoing {
            kind: "invoice.mail".into(),
            about: "invoice:draft@1".into(),
            address: "accounts@customer.example".into(),
            subject: "An invoice".into(),
            body: "It is ready.".into(),
            files: Vec::new(),
            draft: true,
            for_whom: None,
        },
    )
    .await
    .expect("queued")
    .expect("a new mail")
    .id;
    // A till, so a counter sale has one to start at (spec 088).
    let (status, till) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "pos.add_till", "context": {
                "name": "Back counter", "shelf": "STOCK"
            } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{till}");
    // Its open session (spec 178, A46): a sale is rung up in one.
    let (status, opened) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "pos.open_session", "context": {
                "till": till["id"], "openingCash": "0"
            } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{opened}");
    let pos_session = opened["id"].as_str().expect("a session").to_string();
    let pos_till = till["id"].as_str().expect("a till").to_string();
    // A draft at it, so its own screen has one to open (spec 088).
    let (status, pos_sale) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "pos.open_sale", "context": {
                "till": till["id"]
            } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{pos_sale}");
    let pos_sale = pos_sale["id"].as_str().expect("a sale").to_string();
    // The partner as a dealer too, so its dealer's screen has one to
    // open (spec 086).
    let (status, dealer) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "dealers.mark", "context": {
                "partner": partner["id"], "tier": "gold"
            } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{dealer}");
    let dealer = dealer["id"].as_str().expect("a dealer").to_string();
    // A project with a task and a line of hours, so its screens have one
    // each to open and the timesheet's picker a task to offer (spec 089).
    let ask = |action: &str, context: serde_json::Value| serde_json::json!({ "surfaceId": "", "action": action, "context": context });
    let (status, project) = server
        .post(
            ask("project.create", serde_json::json!({ "name": "Website" })),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{project}");
    let project = project["id"].as_str().expect("a project").to_string();
    let (status, task) = server
        .post(
            ask(
                "project.add_task",
                serde_json::json!({ "id": project, "name": "Home page" }),
            ),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{task}");
    let task = task["id"].as_str().expect("a task").to_string();
    let (status, hours) = server
        .post(
            ask(
                "project.log_hours",
                serde_json::json!({ "task": task, "hours": "2" }),
            ),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{hours}");
    let hours = hours["id"].as_str().expect("a line").to_string();
    // A service job for the partner, so its screen has one to open (spec 090).
    let (status, job) = server
        .post(
            ask(
                "service.plan",
                serde_json::json!({
                    "partner": partner["id"], "plannedAt": "2099-01-05T10:00",
                    "description": "Service the boiler"
                }),
            ),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{job}");
    let job = job["id"].as_str().expect("a job").to_string();
    // A lead, so its screen has one to open, and a stage's (spec 091).
    let (status, lead) = server
        .post(
            ask(
                "crm.create",
                serde_json::json!({ "title": "Lab equipment" }),
            ),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{lead}");
    let stage = lead["stage"].as_str().expect("its stage").to_string();
    let lead = lead["id"].as_str().expect("a lead").to_string();
    // A deal for that customer, so its screen has one to open (spec 174).
    let (status, deal) = server
        .post(
            ask(
                "crm.open_deal",
                serde_json::json!({ "title": "A visit", "partner": partner["id"] }),
            ),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{deal}");
    let deal = deal["id"].as_str().expect("a deal").to_string();
    // An activity plan, so its screen has one to open (spec 196).
    let (status, activity_plan) = server
        .post(
            ask(
                "crm.add_activity_plan",
                serde_json::json!({ "name": "Qualification" }),
            ),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{activity_plan}");
    let activity_plan = activity_plan["id"]
        .as_str()
        .expect("an activity plan")
        .to_string();
    // A work centre, a bill with a component and an operation, and an order
    // of it, so manufacturing's screens have one each (spec 092).
    let call = |action: &'static str, context: serde_json::Value| {
        let server = &server;
        let owner = owner.clone();
        async move {
            let (status, answer) = server.post(ask(action, context), Some(&owner)).await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        }
    };
    // Choices that act on an existing row need one on the screen.
    call(
        "employees.add_tag",
        serde_json::json!({"name":"Field team"}),
    )
    .await;
    call(
        "attendance.put_on",
        serde_json::json!({"person":"owner@example.com","day":"2030-06-04","shift":"Day"}),
    )
    .await;
    call(
        "crm.add_activity",
        serde_json::json!({"id":lead,"kind":"call","text":"Arrange a visit"}),
    )
    .await;
    call("crm.robot_todo", serde_json::json!({"deal":deal})).await;
    call(
        "website.add_redirect",
        serde_json::json!({"fromPath":"/previous","toPath":"/shop","code":"301"}),
    )
    .await;
    // Something the owner asked the assistant to remember, so the picker of
    // its screen has one (spec 095).
    call(
        "agents.remember",
        serde_json::json!({ "text": "Answer in Turkish" }),
    )
    .await;
    let mut made_product = String::new();
    for sku in ["MADE-1", "PART-1"] {
        let created = call(
            "products.create",
            serde_json::json!({ "sku": sku, "name": format!("{sku} goods"), "unit": "PCS" }),
        )
        .await;
        if sku == "MADE-1" {
            made_product = created["id"].as_str().expect("a product").to_string();
        }
    }
    let centre = call(
        "manufacturing.add_centre",
        serde_json::json!({ "code": "FILL", "name": "Filling", "rate": "120" }),
    )
    .await["id"]
        .as_str()
        .expect("a centre")
        .to_string();
    let bill = call(
        "manufacturing.add_bill",
        serde_json::json!({ "product": "MADE-1", "name": "Made one", "yields": "10" }),
    )
    .await;
    let bill = call(
        "manufacturing.add_part",
        serde_json::json!({ "id": bill["id"], "version": bill["version"], "product": "PART-1", "qty": "2" }),
    )
    .await;
    let bill = bill["id"].as_str().expect("a bill").to_string();
    let mfg_order = call(
        "manufacturing.make",
        serde_json::json!({ "bill": bill, "qty": "20" }),
    )
    .await["id"]
        .as_str()
        .expect("an order")
        .to_string();
    // A second order, in progress, for a run's picker on the floor (spec 116).
    let running = call(
        "manufacturing.make",
        serde_json::json!({ "bill": bill, "qty": "10" }),
    )
    .await;
    let running = call(
        "manufacturing.confirm",
        serde_json::json!({ "id": running["id"], "version": running["version"] }),
    )
    .await;
    call(
        "manufacturing.start",
        serde_json::json!({ "id": running["id"], "version": running["version"] }),
    )
    .await;
    // A subcontractor and an order to it of the bill, so the order's screen
    // has one to open; and a product below its reorder point, so planning
    // has one to suggest (spec 117).
    let coater = call(
        "partners.create",
        serde_json::json!({ "name": "Coater", "kind": "supplier" }),
    )
    .await;
    let coater = call(
        "subcontracting.register",
        serde_json::json!({ "partner": coater["id"] }),
    )
    .await;
    let sub_order = call(
        "subcontracting.create",
        serde_json::json!({ "subcontractor": coater["id"], "bill": bill, "qty": "10", "fee": "5" }),
    )
    .await["id"]
        .as_str()
        .expect("a subcontract order")
        .to_string();
    let glove = call(
        "products.create",
        serde_json::json!({ "sku": "GLOVE-1", "name": "Gloves", "unit": "PCS" }),
    )
    .await;
    call(
        "stock.set_product_stock",
        serde_json::json!({ "id": glove["id"], "reorderPoint": "10" }),
    )
    .await;
    // A job opening and an applicant for it, so their screens have one each
    // (spec 119).
    let job_opening = call(
        "recruitment.create_opening",
        serde_json::json!({ "title": "Laboratory technician", "sought": "2" }),
    )
    .await["id"]
        .as_str()
        .expect("an opening")
        .to_string();
    let applicant = call(
        "recruitment.add_applicant",
        serde_json::json!({ "opening": job_opening, "name": "Grace Hopper" }),
    )
    .await["id"]
        .as_str()
        .expect("an applicant")
        .to_string();
    // An article of the knowledge base and a ticket, so their screens and a
    // ticket's picker have one each (spec 121).
    let kb_article = call(
        "helpdesk.write_article",
        serde_json::json!({ "title": "Restarting the pump", "body": "Turn it off and on." }),
    )
    .await["id"]
        .as_str()
        .expect("an article")
        .to_string();
    let asking = call(
        "partners.create",
        serde_json::json!({ "name": "Asking customer", "kind": "customer" }),
    )
    .await;
    let help_ticket = call(
        "helpdesk.create",
        serde_json::json!({ "partner": asking["id"], "title": "The pump does not start" }),
    )
    .await["id"]
        .as_str()
        .expect("a ticket")
        .to_string();
    // A campaign, so its screen has one to open (spec 123).
    let campaign = call(
        "campaigns.create",
        serde_json::json!({ "title": "Autumn prices", "subject": "Our new prices",
                            "body": "Our new prices are out.", "purpose": "Product news",
                            "retentionUntil": "2030-01-01T00:00" }),
    )
    .await["id"]
        .as_str()
        .expect("a campaign")
        .to_string();
    // A meeting with an action item, and an objective with a key result, so
    // their screens have one each (spec 124).
    let meeting = call(
        "meetings.create",
        serde_json::json!({ "title": "Weekly review", "startsAt": "2030-01-10T09:30" }),
    )
    .await;
    let meeting_id = meeting["id"].as_str().expect("a meeting").to_string();
    let decided = call(
        "meetings.add_action",
        serde_json::json!({ "id": meeting_id, "person": "owner@example.com",
                            "dueOn": "2030-01-20", "text": "Send the plan" }),
    )
    .await;
    let meeting_action = decided["items"][0]["id"]
        .as_str()
        .expect("an action item")
        .to_string();
    let objective = call(
        "okr.create",
        serde_json::json!({ "title": "Turn samples round faster", "period": "2030-Q1" }),
    )
    .await;
    let objective_id = objective["id"].as_str().expect("an objective").to_string();
    let measured = call(
        "okr.add_key_result",
        serde_json::json!({ "id": objective_id, "title": "Reports within three days",
                            "target": "80" }),
    )
    .await;
    let key_result = measured["items"][0]["id"]
        .as_str()
        .expect("a key result")
        .to_string();
    // An appointment type with a booking, so their screens have one each
    // (spec 125).
    let appointment_type = call(
        "appointment.create_type",
        serde_json::json!({ "name": "Sample drop-off", "minutes": "30", "capacity": "2", "bookable": true,
                            "weekdays": "1-7", "opens": "09:00", "closes": "12:00" }),
    )
    .await["id"]
        .as_str()
        .expect("a type")
        .to_string();
    let visiting = call(
        "partners.create",
        serde_json::json!({ "name": "Visiting customer", "kind": "customer" }),
    )
    .await;
    let appointment = call(
        "appointment.create",
        serde_json::json!({ "kind": appointment_type, "partner": visiting["id"],
                            "startsAt": "2030-01-10T09:00" }),
    )
    .await["id"]
        .as_str()
        .expect("an appointment")
        .to_string();
    // An emergency plan, so its screen has one to open (spec 126).
    let emergency_plan = call(
        "emergency.create",
        serde_json::json!({ "hazard": "fire", "title": "Fire in the laboratory" }),
    )
    .await["id"]
        .as_str()
        .expect("a plan")
        .to_string();
    // A visit and a weighing ticket, so their screens have one each (spec
    // 127).
    let visit = call(
        "visitors.expect",
        serde_json::json!({ "name": "Eve Long", "company": "Delta Labs" }),
    )
    .await["id"]
        .as_str()
        .expect("a visit")
        .to_string();
    let weighing = call(
        "weighbridge.create",
        serde_json::json!({ "plate": "34 ABC 123", "firstKg": "14250" }),
    )
    .await["id"]
        .as_str()
        .expect("a ticket")
        .to_string();
    // An announcement, so its screens have one each (spec 128).
    let announcement = call(
        "communication.create",
        serde_json::json!({ "title": "The canteen closes early", "body": "On Friday." }),
    )
    .await["id"]
        .as_str()
        .expect("an announcement")
        .to_string();
    // A suggestion and a survey, a menu, a catering and a cleaning task, for
    // the screens about one (spec 129).
    let suggestion = call(
        "feedback.suggest",
        serde_json::json!({ "text": "A second coffee machine" }),
    )
    .await["id"]
        .as_str()
        .expect("a suggestion")
        .to_string();
    let survey = call(
        "feedback.create_survey",
        serde_json::json!({ "title": "Autumn", "questions": "scale: Ok?\ntext: Anything else?",
            "opensOn": "2026-01-01", "closesOn": "2099-12-31" }),
    )
    .await["id"]
        .as_str()
        .expect("a survey")
        .to_string();
    let menu_day = call(
        "workplace.create_menu",
        serde_json::json!({ "day": "2099-01-15", "soup": "Lentil soup" }),
    )
    .await["id"]
        .as_str()
        .expect("a menu")
        .to_string();
    let catered = call(
        "workplace.create_catering",
        serde_json::json!({ "day": "2026-10-14", "what": "Lunch", "headcount": 4 }),
    )
    .await["id"]
        .as_str()
        .expect("a catering")
        .to_string();
    let cleaning_area = call(
        "workplace.create_area",
        serde_json::json!({ "name": "Kitchen" }),
    )
    .await["id"]
        .as_str()
        .expect("an area")
        .to_string();
    // A payroll's rate, a pay card, a run worked out and its payslip (spec
    // 130), on the year's file, accepted.
    // A module note to open (spec 131).
    call(
        "module_notes.write",
        serde_json::json!({ "module": "stock", "text": "Count the cold room on Fridays" }),
    )
    .await;
    // An invoice's own words in English to open (spec 133).
    call(
        "branding.write_words",
        serde_json::json!({ "kind": "invoice", "language": "en",
                            "closing": "Payment within thirty days." }),
    )
    .await;
    call(
        "payroll.load_file",
        serde_json::json!({ "file": "tr-2026" }),
    )
    .await;
    call(
        "payroll.accept",
        serde_json::json!({ "from": "2026-01-01", "until": "2026-12-31" }),
    )
    .await;
    let payroll_rate = call("payroll.rates", serde_json::json!({ "year": "2026" })).await["rows"]
        [0]["id"]
        .as_str()
        .expect("a rate")
        .to_string();
    let employee = call("employees.list", serde_json::json!({})).await["rows"][0]["id"]
        .as_str()
        .expect("an employee")
        .to_string();
    let payroll_card = call(
        "payroll.add_card",
        serde_json::json!({ "employee": employee, "fromOn": "2026-01-01", "gross": "40000" }),
    )
    .await["id"]
        .as_str()
        .expect("a pay card")
        .to_string();
    let payroll_run = call(
        "payroll.create_run",
        serde_json::json!({ "month": "2026-03" }),
    )
    .await;
    let payroll_run_id = payroll_run["id"].as_str().expect("a run").to_string();
    let worked = call(
        "payroll.work_out",
        serde_json::json!({ "id": payroll_run_id, "version": payroll_run["version"] }),
    )
    .await;
    let payslip = worked["items"][0]["id"]
        .as_str()
        .expect("a payslip")
        .to_string();
    let cleaning_task = call(
        "workplace.create_task",
        serde_json::json!({ "area": cleaning_area, "title": "Clean the fridge" }),
    )
    .await["id"]
        .as_str()
        .expect("a task")
        .to_string();
    // A training and a badge, so the pickers of a record and an award have
    // one each (spec 120).
    call(
        "trainings.create",
        serde_json::json!({ "code": "WALK-1", "title": "Walking safely", "kind": "internal",
                            "validityMonths": "12" }),
    )
    .await;
    call(
        "trainings.add_badge",
        serde_json::json!({ "name": "Walker", "icon": "star" }),
    )
    .await;
    // A course, so the editor's pickers have one to search (spec 168).
    // Five questions and a publish, so the catalogue's picker has a published
    // course too. A draft alone is not on that list.
    let drafted = call(
        "trainings.course_draft",
        serde_json::json!({ "code": "WALK-C", "title": "Walking the course" }),
    )
    .await;
    let course = drafted["rows"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["code"] == "WALK-C"))
        .expect("the walked course");
    let course_id = course["id"].as_str().expect("a course").to_string();
    let course_version = course["version"].clone();
    for n in 1..=5 {
        call(
            "trainings.question_save",
            serde_json::json!({
                "course": course_id,
                "prompt": format!("Question {n}"),
                "choices": "Yes\nNo",
                "correct": "0",
            }),
        )
        .await;
    }
    call(
        "trainings.course_publish",
        serde_json::json!({ "id": course_id, "version": course_version }),
    )
    .await;
    // One competence row, so the correction picker has a label to search.
    // The form itself stays skipped: the walk would name a method and a
    // title together, and a record names one of them.
    call(
        "trainings.add_competence",
        serde_json::json!({
            "employee": employee,
            "title": "Walking evidence",
            "assessedOn": "2026-01-15",
        }),
    )
    .await;
    // A repair, so its screen has one to open (spec 094).
    call(
        "products.create",
        serde_json::json!({ "sku": "BROKEN-1", "name": "Broken pump", "unit": "PCS" }),
    )
    .await;
    let repair = call(
        "repair.open",
        serde_json::json!({ "product": "BROKEN-1", "description": "Leaks" }),
    )
    .await["id"]
        .as_str()
        .expect("a repair")
        .to_string();
    // A rule table and a field of the workspace's own, so their screens and
    // the tier's picker have one each (spec 134).
    let rule_table = call(
        "rules.add_table",
        serde_json::json!({ "key": "who_approves", "name": "Approver", "inputs": "amount" }),
    )
    .await["id"]
        .as_str()
        .expect("a rule table")
        .to_string();
    let own_field = call(
        "fields.define",
        serde_json::json!({
            "kind": "partner", "key": "sector", "label": "Sector", "type": "choice",
            "choices": "food, textile",
        }),
    )
    .await["id"]
        .as_str()
        .expect("a field")
        .to_string();
    let own_script = call(
        "scripts.create",
        serde_json::json!({
            "name": "Walk",
            "text": "1 + 1",
            "grants": "products.get",
        }),
    )
    .await["id"]
        .as_str()
        .expect("a script")
        .to_string();
    // A region, a scheme, a checklist and an authorisation, so inspection's
    // pickers have a row to search, and one inspection so its screen opens
    // (spec 158). The inspector is a card with an account: without one the
    // authorisation is refused.
    let region = call(
        "inspection.add_region",
        serde_json::json!({ "name": "Marmara" }),
    )
    .await;
    let scheme = call(
        "inspection.add_scheme",
        serde_json::json!({ "name": "Lifting" }),
    )
    .await;
    let checklist = call(
        "inspection.add_template",
        serde_json::json!({ "name": "Pressure" }),
    )
    .await;
    call(
        "inspection.add_item",
        serde_json::json!({ "template": checklist["id"], "text": "The hook", "required": true }),
    )
    .await;
    let inspector = call(
        "employees.create",
        serde_json::json!({ "name": "Aylin Kaya", "hiredAt": "2020-01-01" }),
    )
    .await;
    // A new account, so linking it does not take the last unlinked one the
    // employees picker still has to offer.
    server
        .joins_as("inspector@example.com", Role::Operator)
        .await;
    let people = call("identity.list", serde_json::json!({ "limit": 200 })).await;
    let account = people["rows"]
        .as_array()
        .expect("accounts")
        .iter()
        .find(|person| person["email"] == "inspector@example.com")
        .expect("the inspector's account")["id"]
        .as_str()
        .expect("an id")
        .to_string();
    call(
        "employees.link_user",
        serde_json::json!({
            "id": inspector["id"], "version": inspector["version"], "user": account.clone(),
        }),
    )
    .await;
    call(
        "personnel.update",
        serde_json::json!({ "id": inspector["id"], "version": 0, "birthDay": "1990-01-01" }),
    )
    .await;
    call(
        "personnel.catch_up_annual",
        serde_json::json!({ "person": account, "firstAnniversary": "2024-01-01" }),
    )
    .await;
    call(
        "inspection.authorise",
        serde_json::json!({
            "employee": inspector["id"], "scheme": scheme["id"], "regions": region["id"],
        }),
    )
    .await;
    let inspection = call(
        "inspection.plan",
        serde_json::json!({
            "partner": partner["id"], "item": "the crane in hall 2",
            "region": region["id"], "scheme": scheme["id"], "template": checklist["id"],
            "plannedOn": "2099-01-05",
        }),
    )
    .await["id"]
        .as_str()
        .expect("an inspection")
        .to_string();
    let checklist = checklist["id"].as_str().expect("a checklist").to_string();
    let started = call(
        "inspection.start",
        serde_json::json!({ "id": inspection, "version": 1 }),
    )
    .await;
    call(
        "inspection.tick",
        serde_json::json!({
            "id": inspection, "position": 1, "verdict": "in_order"
        }),
    )
    .await;
    let completed = call(
        "inspection.complete",
        serde_json::json!({ "id": inspection, "version": started["version"] }),
    )
    .await;
    let concluded = call(
        "inspection.conclude",
        serde_json::json!({
            "id": inspection, "version": completed["version"], "conclusion": "Fit for use."
        }),
    )
    .await;
    let issued = call(
        "inspection.issue",
        serde_json::json!({
            "id": inspection, "version": concluded["version"],
            "purpose": "Customer equipment safety", "retentionUntil": "2099-02-01T09:00:00Z"
        }),
    )
    .await;
    let retention_report = issued["reports"][0]["id"]
        .as_str()
        .expect("a report for the retention screen")
        .to_string();
    // A to-do of the owner's, so the activity screen has one to open.
    let activity = call(
        "activities.add_mine",
        serde_json::json!({
            "type": "todo",
            "summary": "Walk the list",
            "dueOn": "2099-08-01",
        }),
    )
    .await["id"]
        .as_str()
        .expect("an activity")
        .to_string();
    let plan = call(
        "activities.add_plan",
        serde_json::json!({ "name": "Follow up" }),
    )
    .await["id"]
        .as_str()
        .expect("a plan")
        .to_string();
    // A guest order, so its screen has one to open (spec 178, A52). The
    // menu prices the line, so the product has a list price first.
    let menu_product = call(
        "products.create",
        serde_json::json!({ "sku": "WALK-MENU", "name": "Menu paper", "unit": "PCS" }),
    )
    .await;
    call(
        "sales.set_price",
        serde_json::json!({
            "id": format!("product:{}", menu_product["id"].as_str().expect("a product")),
            "price": "100",
            "vat": "KDV20"
        }),
    )
    .await;
    let floors = call("pos.floors", serde_json::json!({})).await;
    let floor = match floors["rows"][0]["id"].as_str() {
        Some(id) => id.to_string(),
        None => call(
            "pos.add_floor",
            serde_json::json!({ "name": "Ground floor" }),
        )
        .await["id"]
            .as_str()
            .expect("a floor")
            .to_string(),
    };
    let table = call(
        "pos.add_table",
        serde_json::json!({ "floor": floor, "till": pos_till, "name": "Walk table" }),
    )
    .await;
    let token = table["qrToken"].as_str().expect("a QR token").to_string();
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let guest = xlarge_module_pos::published::guest_order(
        &handle,
        &token,
        xlarge_module_pos::model::GuestOrderInput {
            lines: vec![xlarge_module_pos::model::GuestLine {
                sku: "WALK-MENU".into(),
                qty: rust_decimal::Decimal::ONE,
                course: None,
            }],
            note: None,
        },
    )
    .await
    .expect("a guest order");
    let guest_order = guest.id;
    // The person form can replace a code only before the first sign-in.
    let pending = call(
        "identity.invite",
        serde_json::json!({ "email": "invited@example.com" }),
    )
    .await;
    let subject_of = |surface: &str| match surface {
        "rules.one" => rule_table.clone(),
        "identity.person" => pending["id"].as_str().expect("an invitation").to_string(),
        "identity.person-passkeys" => account.clone(),
        "fields.one" => own_field.clone(),
        "scripts.script" => own_script.clone(),
        "repair.order" => repair.clone(),
        "manufacturing.centre" | "manufacturing.floor" => centre.clone(),
        "manufacturing.bill" => bill.clone(),
        "manufacturing.order" => mfg_order.clone(),
        "subcontracting.order" => sub_order.clone(),
        "recruitment.opening" => job_opening.clone(),
        "helpdesk.ticket" => help_ticket.clone(),
        "campaigns.campaign" => campaign.clone(),
        "meetings.meeting" => meeting_id.clone(),
        "meetings.action" => meeting_action.clone(),
        "okr.objective" => objective_id.clone(),
        "okr.key_result" => key_result.clone(),
        "appointment.type" => appointment_type.clone(),
        "appointment.appointment" => appointment.clone(),
        "emergency.plan" => emergency_plan.clone(),
        "emergency.board" => "the".to_string(),
        "visitors.visit" => visit.clone(),
        "weighbridge.ticket" => weighing.clone(),
        "communication.announcement" | "communication.receipts" => announcement.clone(),
        "feedback.suggestion" => suggestion.clone(),
        "feedback.survey" => survey.clone(),
        "workplace.menu" => menu_day.clone(),
        "workplace.catering_record" => catered.clone(),
        "workplace.task" => cleaning_task.clone(),
        "payroll.run" => payroll_run_id.clone(),
        "payroll.payslip" => payslip.clone(),
        "payroll.card" => payroll_card.clone(),
        "payroll.rate" => payroll_rate.clone(),
        "personnel.annual_catch_up" | "personnel.annual_accrual" => {
            format!("{account}:2024-01-01")
        }
        "module_notes.note" => "stock".to_string(),
        "activities.one" => activity.clone(),
        "activities.plan" => plan.clone(),
        // Spec 133: a document's words, a series of the partners' codes.
        "branding.words_of" => "invoice:en".to_string(),
        "series.one" => "partners.code".to_string(),
        "helpdesk.article" => kb_article.clone(),
        "recruitment.applicant" => applicant.clone(),
        "crm.lead" => lead.clone(),
        "crm.stage" => stage.clone(),
        "crm.deal" => deal.clone(),
        "crm.activity_plan" => activity_plan.clone(),
        "service.job" => job.clone(),
        "inspection.one" => inspection.clone(),
        "inspection.template" => checklist.clone(),
        "inspection.retention_one" => retention_report.clone(),
        "dealers.dealer" => dealer.clone(),
        "project.project" => project.clone(),
        "project.task" => task.clone(),
        "project.line" => hours.clone(),
        "pos.sale" => pos_sale.clone(),
        "pos.session" => pos_session.clone(),
        "pos.guest_order" => guest_order.clone(),
        "reports.request" => report_request.clone(),
        "mail.one" => draft_mail.clone(),
        "webhooks.endpoint" => webhook.clone(),
        "purchase.rfq" => rfq.clone(),
        "accounting.entry" => journal_entry.clone(),
        "accounting.account" => ledger_account.clone(),
        "purchase.order" => purchase_order.clone(),
        "purchase.blanket" => purchase_blanket.clone(),
        "invoice.invoice" => draft_invoice.clone(),
        "documents.document" | "documents.file" => document.clone(),
        "documents.revision" | "documents.revision_file" => revision.clone(),
        "documents.folder" => folder.clone(),
        "documents.signature" => signature.clone(),
        "documents.contract" => contract.clone(),
        "quality.point" => point.clone(),
        "quality.nonconformity" => nonconformity.clone(),
        "quality.incident" => incident.clone(),
        "quality.complaint" => complaint.clone(),
        "quality.template" => template.clone(),
        "quality.run" => checklist_run.clone(),
        "qms.capa" => capa.clone(),
        "qms.audit" => qms_audit.clone(),
        "qms.finding" => qms_finding.clone(),
        "qms.review" => qms_review.clone(),
        "qms.risk" => qms_risk.clone(),
        "qms.objective" => qms_objective.clone(),
        "qms.survey" => qms_survey.clone(),
        "payment.return_payment" => "refundable".to_string(),
        "invoice.payment" => payment.clone(),
        "bank.account" | "bank.cheque_book" => bank_account.clone(),
        "bank.line" => bank_line.clone(),
        "bank.suggestion" => bank_suggestion.clone(),
        "bank.cheque" => cheque.clone(),
        "invoice.return" | "invoice.return_sheet" => invoice_return.clone(),
        "purchase.order_line" => purchase_line.clone(),
        "purchase.request" => material_request.clone(),
        "currency.currency" => dollar.clone(),
        "sales.quote" => quote.clone(),
        "sales.order" => order.clone(),
        "work_orders.order" => work_order.clone(),
        "teams.team" => team.clone(),
        "company_events.event" => company_event.clone(),
        "attendance.request" => leave_request.clone(),
        "expense.claim" => expense_claim.clone(),
        "expense.line" | "expense.receipt" => expense_line.clone(),
        "expense.category" => "travel".to_string(),
        "assets.asset" => fixed_asset.clone(),
        "assets.category" => "machinery".to_string(),
        "vehicles.vehicle" => vehicle.clone(),
        "ohs.incident" => ohs_incident.clone(),
        "ohs.risk" => ohs_risk.clone(),
        "employees.card" => card.clone(),
        "loyalty.card" => loyalty_card.clone(),
        // Its one form asks for the partner's erasure (spec 030), which
        // changes nothing until somebody else says yes.
        "partners.partner" => partner["id"].as_str().expect("a partner").to_string(),
        // The weight and volume form (spec 196). The customer's id is not a
        // product.
        "products.product" => made_product.clone(),
        "departments.department" => department.clone(),
        "equipment.fault" => fault.clone(),
        "equipment.item" => metered.clone(),
        "stock.count" => stocktake.clone(),
        "stock.transfer_document" => transfer.clone(),
        "stock.pick_phone" => pick_batch.clone(),
        // A screen no line above names is asked about the customer.
        _ => partner["id"].as_str().expect("a partner").to_string(),
    };

    // The world answers a second question first, before the forms below
    // use up what it holds (a decided request leaves the inbox): whether
    // every picker can be typed into. A picker is one page of its list,
    // and the renderer's search box asks the list's own action for what
    // somebody typed — so an action that ignored `query` would answer with
    // the same first page, and the box would look like it searched. Each
    // list is asked for a piece of what its picker shows, in the wrong
    // case, and for something no row holds.
    //
    // A picker whose rows are dictionary codes (`option_prefix`) shows the
    // translation, which no database has; it is a fixed list and the
    // renderer gives it no box.
    let mut searched = std::collections::BTreeSet::new();
    // Every list that fails, rather than the first: the answer to "which
    // pickers cannot be searched" is a list.
    let mut deaf: Vec<String> = Vec::new();
    // A vertical's own screens, what hangs in them, and a picker that reads
    // a vertical's module are the vertical's to walk (spec 207 step 2.4):
    // this workspace is of no kind and is not given them. Since step 2.5 the
    // build carries none of the laboratory's: a picker of one is left off.
    let mut verticals: std::collections::BTreeSet<String> = modules::manifests()
        .expect("the manifests")
        .into_iter()
        .filter(|manifest| crate::kinds::in_an_own_group(&manifest.group))
        .map(|manifest| manifest.key)
        .collect();
    verticals.extend(modules::not_carried_but_used());
    let a_vertical_s = |name: &str| {
        name.split_once('.')
            .is_some_and(|(module, _)| verticals.contains(module))
    };
    let the_vertical_s = |surface: &str, def: &xlarge_catalog::SurfaceDef| {
        a_vertical_s(surface) || def.fills_into().is_some_and(|(host, _)| a_vertical_s(host))
    };
    for (surface, text) in modules::surfaces() {
        // The subcontractor's portal is opened by their own link, not by a
        // member of staff; its picker is walked through that session in
        // `subcontracting/tests/rules.rs` (spec 178, C27).
        if surface == "subcontracting.portal" {
            continue;
        }
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("a surface");
        if the_vertical_s(surface, &def) {
            continue;
        }
        for component in &def.components {
            let props = &component.properties;
            if props.get("input").and_then(|v| v.as_str()) != Some("record")
                || props.get("option_prefix").is_some()
            {
                continue;
            }
            let from = props["from"].as_str().expect("a source").to_string();
            if a_vertical_s(&from) {
                continue;
            }
            let shown = props["show"].as_str().expect("a shown field").to_string();
            if !searched.insert((from.clone(), shown.clone())) {
                continue;
            }
            // The file writes `employee_name`. The row, and the picker a
            // person sees, both carry `employeeName`: the catalog translates
            // `show` with the data. Search the key the row has.
            // A picker filled by one of the screen's reads about its record,
            // whose list cannot be asked about nothing, is asked about that
            // record, as the screen asks it (spec 096: the readings a booked
            // test may take).
            let mut about = None;
            let read_about = def
                .reads
                .iter()
                .find(|read| read.action == from)
                .and_then(|read| read.about.clone().or_else(|| def.about.clone()))
                .map(|field| (field, subject_of(surface)));
            if read_about.is_some() {
                let bare = serde_json::json!({ "surfaceId": "", "action": from,
                                               "context": { "limit": 1 } });
                let (status, _) = server.post(bare, Some(&owner)).await;
                if status == 400 {
                    about = read_about;
                }
            }
            let ask = |query: Option<&str>| {
                let mut context = serde_json::json!({ "limit": xlarge_platform::page::MAX_LIMIT });
                if let Some(query) = query {
                    context["query"] = serde_json::json!(query);
                }
                if let Some((field, subject)) = &about {
                    context[field.as_str()] = serde_json::json!(subject);
                }
                serde_json::json!({ "surfaceId": "", "action": from, "context": context })
            };
            let (status, all) = server.post(ask(None), Some(&owner)).await;
            assert_eq!(status, 200, "{surface}: {from}: {all}");
            let column = xlarge_catalog::surface::camel_case(&shown);
            let first = all["rows"][0][&column]
                .as_str()
                .unwrap_or_else(|| panic!("{surface}: {from} offers no row to search for"))
                .to_string();
            // The start of the first word, upper-cased: a search that only
            // matched in the case it was written in is not the search a
            // person expects. A prefix, because a word or the start of one
            // is what the indexed lists promise (spec 165).
            let piece: String = first.chars().take(4).collect::<String>().to_uppercase();
            let (status, found) = server.post(ask(Some(&piece)), Some(&owner)).await;
            assert_eq!(status, 200, "{surface}: {from}: {found}");
            if !found["rows"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row[&column] == first.as_str()))
            {
                deaf.push(format!(
                    "{surface}: {from} asked for `{piece}` did not offer `{first}`"
                ));
            }
            let (status, none) = server
                .post(ask(Some("no row holds this")), Some(&owner))
                .await;
            assert_eq!(status, 200, "{surface}: {from}: {none}");
            if none["rows"].as_array().map(Vec::len) != Some(0) {
                deaf.push(format!(
                    "{surface}: {from} offered rows for what no row holds"
                ));
            }
        }
    }
    assert!(
        deaf.is_empty(),
        "pickers that cannot be typed into:\n{}",
        deaf.join("\n")
    );
    assert!(
        searched.len() >= 10,
        "every list a picker reads: {searched:?}"
    );

    check_searches(&server, &owner, Records::BeforeForms).await;
    let mut forms = 0;
    // How many pickers on this form have already taken a row from one list.
    // Two pickers over one list — where stock comes from and where it goes
    // — would otherwise both be filled with its first row, and the form
    // would be refused for saying the same place twice. Cleared per form.
    let mut taken: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    // How many date-and-time boxes have been filled so far, across every
    // form: each is two hours after the last, so no two bookings meet.
    let mut moments = 0usize;
    for (surface, text) in modules::surfaces() {
        // The subcontractor's portal answers only the session its own link
        // opens; that session and its form are walked in
        // `subcontracting/tests/rules.rs` (spec 178, C27).
        if surface == "subcontracting.portal" {
            continue;
        }
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("a surface");
        if the_vertical_s(surface, &def) {
            continue;
        }
        // Every form on the screen, each sent on its own with the fields
        // inside it. Booking one test and booking a whole panel are two
        // boxes on one sample's screen, and this test used to send every
        // field on the screen to the first form's action — which checked
        // the first form against fields that were not its own, and never
        // sent the second at all.
        let every_form: Vec<(String, String)> = def
            .components
            .iter()
            .filter_map(|component| {
                component
                    .properties
                    .get("submit")
                    .and_then(|v| v.as_str())
                    .map(|submit| (component.id.clone(), submit.to_string()))
            })
            .collect();
        // Which form a component sits in, through however many layers.
        let form_of = |id: &str| -> Option<String> {
            let mut at = def.components.iter().find(|c| c.id == id)?;
            loop {
                if every_form.iter().any(|(form, _)| *form == at.id) {
                    return Some(at.id.clone());
                }
                let parent = at.parent.as_deref()?;
                at = def.components.iter().find(|c| c.id == parent)?;
            }
        };
        // A fill is sent from the screen it hangs in, about that screen's
        // subject, and its components arrive there under its own name
        // (ADR 0025): a department's head is named on the department.
        let (opened, prefix) = match def.fills_into() {
            Some((host, _)) => (
                host.to_string(),
                xlarge_catalog::surface::fill_id(surface, ""),
            ),
            None => (surface.to_string(), String::new()),
        };
        let about_one = def.about.is_some() || def.fills_into().is_some();
        for (form_id, submit) in &every_form {
            taken.clear();
            let submit = submit.as_str();
            // A form whose picker reads a vertical's module is the
            // vertical's: a workspace without the module is not drawn it
            // (sales' test panel, trainings' methods).
            let reads_a_vertical = def.components.iter().any(|component| {
                form_of(&component.id).as_deref() == Some(form_id.as_str())
                    && component
                        .properties
                        .get("from")
                        .and_then(|v| v.as_str())
                        .is_some_and(a_vertical_s)
            });
            if reads_a_vertical {
                continue;
            }
            // The door's own forms save no record: made-up credentials are
            // rightly refused, and what they send is tested at the door.
            if submit.starts_with("auth.") {
                continue;
            }
            // The import answers the dry-run report, not the attachment
            // ids. The screen's fields are that same dry run:
            // `erp_import/tests/preview.rs` (spec 164).
            if submit == "erp_import.preview" {
                continue;
            }
            // A request in words saves no record of its own: each of its
            // steps is an action of a module, tested where it is written
            // (`agent_walks.rs`), and it needs a model to answer.
            if submit == xlarge_platform::agents::ASK {
                continue;
            }
            // The model's two forms answer what the owner's screen is shown:
            // the model under `model`, beside whether a key is kept — and
            // never the key that was typed, which no answer carries. What
            // they save, field by field, is `platform/tests/agents.rs`.
            if submit == "agents.set_model" {
                continue;
            }
            // The single sign-on form connects only after the provider's
            // published configuration was read from the address typed,
            // and answers what the owner's screen is shown — never the
            // secret. What it saves, field by field, is
            // `platform/tests/sso.rs` and `sso_walks.rs` (spec 074).
            if submit == "identity.connect_single_sign_on" {
                continue;
            }
            // A delegation is until a date, until a time, or with no end, and
            // one exact permission is added or taken off a list. Neither is
            // stored under the name of the box, and the screen is about a
            // person, not the sample this walk opens. Both are
            // `people_walks.rs` (spec 149).
            if matches!(
                submit,
                "identity.delegate" | "identity.give" | "identity.take"
            ) {
                continue;
            }
            // The mail server's form answers what the owner's screen is
            // shown, the server under `server` beside whether a password
            // is kept — never the password. What it saves, field by field,
            // is `platform/tests/mail_server.rs` (spec 076).
            if submit == "mail.set_server" {
                continue;
            }
            // The directory's forms answer what the owner's screen is shown:
            // the address and how a person is found, under `server`, and the
            // groups — never the service password, and not an account an
            // owner linked by hand. What they save, field by field, is
            // `platform/tests/ldap.rs` (spec 178, B53).
            if matches!(
                submit,
                "identity.set_ldap"
                    | "identity.set_ldap_group"
                    | "identity.remove_ldap_group"
                    | "identity.link_ldap_account"
            ) {
                continue;
            }
            // WhatsApp's form answers the switch, the public address and
            // whether the secrets are kept — never the tokens. What it
            // saves, field by field, is `modules/crm/tests/whatsapp.rs`
            // (spec 175).
            if submit == "crm.set_whatsapp" {
                continue;
            }
            // SMS answers whether a key is kept, never the key. What it saves,
            // field by field, is `modules/communication/tests/sms.rs`
            // (spec 192).
            if submit == "communication.set_sms_settings" {
                continue;
            }
            // A signature asks the signer's password again and answers the
            // signature, never the password; and a core build wires no
            // report source, so there is no document here to sign
            // (`docs/core-requests.md`). A right names a role or a person,
            // never both, and this walk fills both boxes. What the two save,
            // field by field, is `modules/esign/tests/rules.rs` (spec 098).
            if matches!(submit, "esign.sign" | "esign.grant") {
                continue;
            }
            // A procedure's steps are typed as lines and kept as numbered
            // rows, and a step or a check is added to the procedure or the
            // execution it belongs to, which is what the form answers. What
            // each saves is `modules/procedures/tests/it.rs` (spec 107).
            if matches!(
                submit,
                "procedures.open" | "procedures.add_step" | "procedures.record"
            ) {
                continue;
            }
            // A study is its readings, typed as lines and kept as rows, and
            // one line is not a study: a gauge study needs every operator,
            // part and repeat, a factorial every combination. What each
            // saves is `modules/stats/tests/it.rs` (spec 109).
            if matches!(
                submit,
                "stats.open" | "stats.open_capability" | "stats.open_experiment"
            ) {
                continue;
            }
            // A CAPA's action, cause and effectiveness, an audit's answer, a
            // review's action, a risk's review, an objective's result and a
            // survey's answer are each a part added to the record the screen
            // is about, and the form answers that record, the part one row
            // of its list. Opening a CAPA from a finding answers the CAPA,
            // whose source kind is the finding's. What each saves is
            // `modules/qms/tests/` (specs 100 to 102).
            if matches!(
                submit,
                "qms.add_action"
                    | "qms.add_cause"
                    | "qms.record_effectiveness"
                    | "qms.answer"
                    | "qms.add_review_action"
                    | "qms.review_risk"
                    | "qms.record_result"
                    | "qms.answer_survey"
                    | "qms.open"
            ) {
                continue;
            }
            // The annual report asks the signer's password again, needs the
            // workspace's key and a right to sign a review, and answers the
            // frozen report, never the password. What it saves is
            // `modules/qms/tests/annual.rs` and the web walk
            // `tests/qms-report.spec.ts` (spec 102).
            if submit == "qms.make_annual_report" {
                continue;
            }
            // A recall answers what it froze and names the lot it was opened
            // for as its source, by code. What it saves is
            // `modules/recall/tests/` (spec 108).
            if submit == "recall.open" {
                continue;
            }
            // A social post leaves the server for a network, and this
            // workspace has no key: the action refuses before any call. What
            // the adapters send is `modules/communication/src/social.rs`
            // (spec 192, group D).
            if submit == "communication.social_post" {
                continue;
            }
            // Posting a letter or forwarding an order leaves the server for a
            // provider, and this workspace has no key: each refuses before any
            // call. What the adapters send is `modules/documents/src/post.rs`
            // (spec 192, group E).
            if submit == "documents.post_letter" || submit == "documents.print_order" {
                continue;
            }
            // Peppol leaves the server for an access point, and this workspace
            // has no key or certificate: each refuses before any call. What
            // the adapter sends is `modules/edocument/src/peppol.rs` (spec
            // 192, group G).
            if matches!(
                submit,
                "edocument.peppol_send"
                    | "edocument.peppol_receive"
                    | "edocument.peppol_respond"
                    | "edocument.peppol_responses"
            ) {
                continue;
            }
            // A statement file is CSV, CAMT.053 or MT940. The note the walk
            // would type is not a statement, and the answer is the lines
            // loaded, not the file. What a file loads is
            // `modules/bank/tests/statement.rs`.
            if submit == "bank.import_statement" {
                continue;
            }
            // A stored-card charge and a terminal payment leave the server for
            // a provider, and this workspace has no key: each refuses before
            // any call. What the adapters send is `modules/payment/src/cards.rs`
            // and `terminal.rs` (spec 192, group F).
            if matches!(
                submit,
                "payment.store_card"
                    | "payment.charge_card"
                    | "payment.delete_card"
                    | "payment.terminal_start"
                    | "payment.terminal_read"
                    | "payment.terminal_reverse"
            ) {
                continue;
            }
            // A provider's form answers the list, and whether a key is kept —
            // never the key. Demo turns on only while a trial is open, and
            // this workspace has no plan. What it saves, field by field, is
            // `modules/payment/tests/secrets.rs` (spec 185).
            if submit == "payment.save" {
                continue;
            }
            // A lead-data or reveal call leaves the server for a provider,
            // and a credit purchase opens a payment. This workspace has no
            // key and no package is being forced: each refuses before any
            // call. What the adapters send is `modules/crm/src/mine.rs`,
            // `reveal.rs` and `modules/payment/src/providers.rs` (spec 192).
            if matches!(
                submit,
                "crm.mine" | "crm.reveal_visitor" | "payment.buy_credits"
            ) {
                continue;
            }
            // A reply is not a field saved onto the lead. The sample lead
            // never wrote, so the server refuses with `crm.whatsapp_window`
            // and does not call Meta. A reply that does go keeps Meta's id,
            // not the words. Both are `modules/crm/tests/whatsapp.rs`
            // (spec 175).
            if submit == "crm.send_whatsapp" {
                continue;
            }
            // A portal screen's forms are a customer's, and the registry
            // refuses them to everybody else: a decision on a quote is
            // tested through a real portal session, with the code mailed
            // for it (customer_portal/tests/quotes.rs, spec 018).
            if submit == "customer_portal.decide_quote" {
                continue;
            }
            // Adding, changing and choosing an address are the customer's.
            // The registry refuses them to the owner. They are walked through
            // a real portal session in customer_portal/tests/account.rs
            // (spec 178, B14).
            if matches!(
                submit,
                "customer_portal.add_address"
                    | "customer_portal.edit_address"
                    | "customer_portal.prefer_address"
            ) {
                continue;
            }
            // A person's consent is about a program's request, which only a
            // program's own sign-in makes; it is walked end to end, the
            // program's side included, in `connector_walks.rs` (spec 036).
            if submit == "agents.connect" {
                continue;
            }
            // Forgetting answers that it forgot, not what was remembered;
            // whose it is and what is left are `platform/tests/agent_memory.rs`
            // (spec 095).
            if submit == "agents.forget_item" {
                continue;
            }
            // A job's forms that name a person or a record answer the whole
            // job, whose people are a list and whose records are named by
            // quality: `work_orders/tests/rules.rs` and `tests/work-orders.spec.ts`
            // (spec 110).
            if matches!(
                submit,
                "work_orders.create"
                    | "work_orders.give"
                    | "work_orders.take_off"
                    | "work_orders.link"
                    // Cancelled, the job takes no other form; cancelling is
                    // tried in `work_orders/tests/rules.rs`.
                    | "work_orders.cancel"
                    // A team's forms answer the whole team, its lead and its
                    // members a list; an event's are about everybody, a team
                    // or a department, and a cancelled one takes no other:
                    // `teams/tests/rules.rs`, `company_events/tests/rules.rs`
                    // and `tests/calendar.spec.ts` (spec 111).
                    | "teams.create"
                    | "teams.add_member"
                    | "teams.remove_member"
                    | "company_events.create"
                    | "company_events.cancel"
                    // The door checks one ticket code in. A made-up code is
                    // not a ticket, and a second scan says when the first
                    // one was: `company_events/tests/tickets.rs` (spec 188).
                    | "company_events.check_in"
                    // A session names a time, a room and speakers, and a
                    // quiz code is a course. The line this walk would type
                    // is none of those: `company_events/tests/sessions.rs`
                    // and `website/tests/event_tickets.rs` (spec 188).
                    | "company_events.add_session"
                    // A booth's price is whole minor currency units and a sponsor's logo is
                    // an address. The line this walk would type is neither:
                    // `company_events/tests/exhibit.rs` and
                    // `website/tests/event_tickets.rs` (spec 188).
                    | "company_events.add_booth"
                    | "company_events.add_booth_spot"
                    | "company_events.add_sponsor"
                    | "company_events.set_exhibitor"
                    // Event types copy default tickets onto a new event, and
                    // the board's stages are tried in
                    // `company_events/tests/types.rs` (spec 190).
                    | "company_events.create_type"
                    // A question is text, one choice or several, asked of
                    // each registration or each attendee. The line this walk
                    // would type is not one of those:
                    // `company_events/tests/questions.rs` (spec 190).
                    | "company_events.add_question"
                    // A badge names one confirmed registration and the
                    // company printed on it. A made-up id is not one:
                    // `company_events/tests/badges.rs` and
                    // `tests/events-badges.spec.ts` (spec 190).
                    | "company_events.set_company"
                    // Attendance's forms that answer more than their record —
                    // a request's counted days, a balance, the settings, the
                    // week's roster, the handovers, a person's lines — or that
                    // the owner may not make on their own handover:
                    // `attendance/tests/rules.rs` and `tests/attendance.spec.ts`
                    // (spec 112).
                    | "attendance.ask_leave"
                    | "attendance.set_balance"
                    | "attendance.set_settings"
                    | "attendance.put_on"
                    | "attendance.hand_over"
                    | "attendance.acknowledge"
                    | "attendance.correct"
                    // A shared device's own form checks a badge or a PIN that
                    // a manager registered and answers only that person's
                    // in-or-out; a generic fill cannot know either. It is
                    // walked in `attendance/tests/kiosk_and_presence.rs`
                    // (spec 178).
                    | "attendance.kiosk"
                    | "attendance.set_badge"
                    // A leave type and an allocation name what is already
                    // there, and the allocation carries a document; both are
                    // walked in `attendance/tests/leave_178.rs` (spec 178).
                    | "attendance.save_leave_type"
                    | "attendance.allocate"
                    // A claim's forms that answer the whole claim, its lines a
                    // list, or that wait for another person or a model: sent
                    // back and paid by somebody other than its person, a
                    // receipt read from a picture by the workspace's model —
                    // `expense/tests/rules.rs`, `expense_walks.rs` and
                    // `tests/expense.spec.ts` (spec 113).
                    | "expense.add_line"
                    | "expense.read_receipt"
                    | "expense.refuse"
                    | "expense.pay"
                    // A company card, a re-invoice, an advance and its
                    // settlement name rows that must exist; each is walked in
                    // `expense/tests/expense_178.rs` (spec 178).
                    | "expense.add_card"
                    | "expense.set_card"
                    | "expense.reinvoice"
                    | "expense.grant_advance"
                    | "expense.settle_advance"
                    // An asset's and a vehicle's forms that answer the whole
                    // record under its own names — whom it is with, its
                    // driver, its days, its logbook — or a month's count:
                    // `assets/tests/rules.rs`, `vehicles/tests/rules.rs`,
                    // `assets_walks.rs` and `tests/assets.spec.ts` (spec 114).
                    | "assets.hand_over"
                    | "assets.take_back"
                    | "assets.retire"
                    | "assets.depreciate"
                    | "vehicles.set_driver"
                    | "vehicles.clear_driver"
                    | "vehicles.retire"
                    | "vehicles.add_log"
                    // An incident's forms answer it with who was hurt and how
                    // hidden from whoever is not a health reader, or move it
                    // and its work orders; a health reader's change answers
                    // the list; a review answers the risk's reviews:
                    // `ohs/tests/rules.rs` and `ohs_walks.rs` (spec 115).
                    | "ohs.report"
                    | "ohs.investigate"
                    | "ohs.to_actions"
                    | "ohs.add_action"
                    | "ohs.reopen"
                    | "ohs.add_health_reader"
                    | "ohs.remove_health_reader"
                    | "ohs.review_risk"
            ) {
                continue;
            }
            // A form that opens a screen saves nothing: it reads the screen
            // again for what it holds — a period (spec 038) — which
            // `the_management_overview_is_each_module_s_figures_for_a_period`
            // walks.
            if submit.starts_with("screen:") {
                continue;
            }
            // A request is answered once: its refusal is the other way
            // the same request goes, tested with its reason, its notice
            // and its once-only rule in `platform/tests/report_requests.rs`.
            if submit == "reports.refuse" {
                continue;
            }
            // Sending a mail again is for one given up or held back, which a
            // draft is not; `platform/tests/outgoing.rs` holds an address
            // back and sends again (spec 076).
            if submit == "mail.again" {
                continue;
            }
            // A supplier's invoice bills what arrived on the order, and the
            // order this walk opens is one with its line still to come, as
            // its add-a-line form needs. The form's own JSON, its defaults,
            // the number entered once and the receipt billed once are
            // `purchase/tests/rules.rs` and `just rehearse supplier-invoice`
            // (spec 079).
            if submit == "purchase.enter_invoice" {
                continue;
            }
            // A waybill number is stored on a dropship order, and the order
            // this walk opens is not one. Storing the number, including after
            // the order is locked, is `purchase/tests/rules.rs` (spec 178, C18).
            if submit == "purchase.note_waybill" {
                continue;
            }
            // Joining a lead needs a second lead, and the lead this walk
            // opens is the only one. The older lead kept, the fields, the
            // notes, the activities, the file and the tags are
            // `crm/tests/rules.rs` (spec 178, A36).
            if submit == "crm.merge" {
                continue;
            }
            // A payment settles one supplier invoice, and the order this
            // walk opens has none yet. Recording one, and voiding it with a
            // reason, are `purchase/tests/rules.rs` and
            // `tests/purchase.spec.ts` (spec 142).
            if matches!(submit, "purchase.record_payment" | "purchase.void_payment") {
                continue;
            }
            // A further line is added only while the request is a draft, and
            // the request this walk opens is already open for offers. Adding
            // one, an offer that prices each line, and the order those prices
            // raise are `purchase/tests/rules.rs` (spec 178).
            if submit == "purchase.add_rfq_line" {
                continue;
            }
            // Sending a request names a supplier and queues a PDF. The
            // supplier this walk opens has no e-mail, so the form is not
            // submitted here. The PDF, the address and the once-only mark
            // are `purchase/tests/mailing.rs` (spec 178).
            if submit == "purchase.send_rfq" {
                continue;
            }
            // A scan answers the whole pick list: the barcode is consumed,
            // not kept as a field. Grouping, the combined list and a scan
            // are `stock/tests/picking_batch.rs` (spec 178).
            if submit == "stock.scan_pick" {
                continue;
            }
            // A shipping line needs a carrier and that product's list price,
            // and the order this walk opens has neither. The line, the
            // tracking number and the note are `stock/tests/carriers.rs`
            // (spec 178).
            if submit == "stock.charge_shipping" {
                continue;
            }
            // Asking another workspace into a group needs another
            // workspace on the server, which this one has not; asked,
            // agreed, refused and left in `group_walks.rs` and
            // `just rehearse group` (spec 083).
            if submit == "workspace.group_ask" {
                continue;
            }
            // Switching an app on, and choosing the one the free plan keeps,
            // are only offered while a trial is open or in its ninety readable
            // days. This workspace has no plan. Both are walked in
            // `trial_walks.rs` (spec 145).
            if matches!(submit, "workspace.switch_app" | "workspace.keep_app") {
                continue;
            }
            // A counter sale's forms act on one draft in turn — a line added,
            // a line taken off, the payment that completes it — and only a
            // completed sale is reversed; each is walked with its rules in
            // `pos/tests/rules.rs` and `tests/pos.spec.ts` (spec 088).
            if matches!(
                submit,
                "pos.add_line"
                    | "pos.remove_line"
                    | "pos.complete"
                    | "pos.reverse"
                    | "pos.discount"
                    // A receipt text goes out only for a completed sale. The
                    // sale this walk opens is still a draft. The message, the
                    // template and a sale that is not completed are
                    // `pos/tests/sms.rs` and `tests/pos-till-discount.spec.ts`
                    // (spec 196).
                    | "pos.sms_receipt"
            ) {
                continue;
            }
            // Opening and closing a session answer the session, and a second
            // session on the till this walk already opened is refused. A
            // loyalty code answers the sale, not the word that was typed.
            // Each is walked in `tests/pos-session.spec.ts`,
            // `tests/pos-z.spec.ts` and `tests/pos-loyalty.spec.ts` (spec 178).
            if matches!(
                submit,
                "pos.open_session" | "pos.close_session" | "loyalty.apply"
            ) {
                continue;
            }
            // Billing answers the order it made, not the day it billed up
            // to; from the hours to the order and back is `project_walks.rs`
            // (spec 089).
            if submit == "project.bill" {
                continue;
            }
            // A lead lost is no longer moved, so the walk loses none; losing,
            // with a reason or words of its own, and reopening are
            // `crm/tests/rules.rs` (spec 091). A deal lost keeps its reason
            // under `lost_reason` and its note under `lost_note`, and it is
            // no longer moved. Winning, losing and reopening are the same
            // file (spec 174).
            if matches!(submit, "crm.lose" | "crm.lose_deal") {
                continue;
            }
            // A stage added after another answers the place it took, not the
            // stage it went after; the order is `crm/tests/rules.rs`.
            if submit == "crm.add_stage" {
                continue;
            }
            // A bill is named by its product's code and answers the product's
            // id; a bill's forms change one bill in turn, its lines answered as
            // the whole bill; and completing an order wants it started and
            // its components on the shelf; each is walked with its rules in
            // `manufacturing/tests/rules.rs` and `manufacturing_walks.rs`
            // (spec 092).
            if matches!(
                submit,
                "manufacturing.add_bill"
                    | "manufacturing.add_part"
                    | "manufacturing.remove_part"
                    | "manufacturing.add_byproduct"
                    | "manufacturing.remove_byproduct"
                    | "manufacturing.add_step"
                    | "manufacturing.remove_step"
                    | "manufacturing.complete"
                    | "manufacturing.split"
                    | "manufacturing.merge"
                    | "manufacturing.start_step"
                    | "manufacturing.done_step"
                    | "manufacturing.skip_step"
                    // The shop floor's forms answer the centre's whole
                    // floor, and a run starts only for an order in progress:
                    // the module's rules and `tests/shop-floor.spec.ts`
                    // (spec 116).
                    | "manufacturing.start_run"
                    | "manufacturing.stop_run"
                    | "manufacturing.set_state"
                    | "manufacturing.add_reason"
                    | "manufacturing.archive_reason"
                    | "manufacturing.keep_equipment"
                    // Planning's forms answer what the suggestion was made
                    // into, or every product's plan: the module's rules and
                    // `tests/planning.spec.ts` (spec 117).
                    | "manufacturing.set_plan"
                    | "manufacturing.convert"
                    // A supplier is registered once, and the walk's one is
                    // already: `subcontracting/tests/rules.rs` and
                    // `subcontracting_walks.rs` (spec 117).
                    | "subcontracting.register"
                    // A school added or taken off answers the whole
                    // personnel card, its schools a list: the module's rules
                    // and `tests/personnel.spec.ts` (spec 118).
                    | "personnel.add_school"
                    | "personnel.remove_school"
                    // A stage added or changed answers every stage in its
                    // order: `recruitment/tests/rules.rs` and
                    // `tests/recruitment.spec.ts` (spec 119).
                    | "recruitment.add_stage"
                    | "recruitment.update_stage"
                    // The catalogue's and the badges' forms answer the whole
                    // list, and a record names a training or a title of its
                    // own, never both as the walk types them:
                    // `trainings/tests/rules.rs` and `tests/trainings.spec.ts`
                    // (spec 120).
                    | "trainings.create"
                    | "trainings.update"
                    | "trainings.add_badge"
                    | "trainings.add_record"
                    // The course editor's forms answer the whole list, the
                    // way the catalogue's do. Publishing and putting one away
                    // are walked in `trainings/tests/learning.rs` (spec 168).
                    | "trainings.course_draft"
                    | "trainings.course_save"
                    | "trainings.course_publish"
                    | "trainings.course_archive"
                    // A lesson answers the draft's lessons, not one course
                    // row. Saving and removing one are walked in
                    // `trainings/tests/learning.rs` (spec 168).
                    | "trainings.lesson_save"
                    | "trainings.lesson_remove"
                    // A question answers the draft's questions, and a sitting
                    // answers the attempt, not one course row. Both are walked
                    // in `trainings/tests/learning.rs` (spec 168).
                    | "trainings.question_save"
                    | "trainings.question_remove"
                    | "trainings.attempt_start"
                    | "trainings.attempt_finish"
                    // Assigning names a role or a card and a due day, which
                    // the walk types as words. Who is enrolled and who is
                    // late is walked in `trainings/tests/learning.rs`
                    // (spec 168).
                    | "trainings.assign"
                    // Recording evidence names a method or a title, never
                    // both, which is what the walk would type. The record,
                    // the correction and the proof that a pass does not
                    // authorise are walked in `trainings/tests/learning.rs`
                    // (spec 168).
                    | "trainings.add_competence"
                    // A ticket's messages are its thread, not its row; a
                    // move answers the state it reached and a linked
                    // article the ticket's articles: `helpdesk/tests/rules.rs`
                    // and `tests/helpdesk.spec.ts` (spec 121).
                    | "helpdesk.create"
                    | "helpdesk.reply"
                    | "helpdesk.move"
                    | "helpdesk.link_article"
                    | "helpdesk.portal_open"
                    | "helpdesk.portal_write"
                    // An article's tags are typed as one line and kept as a
                    // list.
                    | "helpdesk.write_article"
                    // A visitor is expected on a day, which the walk types as
                    // words; a ticket's weights are whole kilograms:
                    // `visitors/tests/rules.rs`, `weighbridge/tests/rules.rs`
                    // and their browser tests (spec 127).
                    | "visitors.expect"
                    // An announcement's days are days, which the walk types as
                    // words: `communication/tests/rules.rs` (spec 128).
                    | "communication.create"
                    // A menu's and a catering's day, and a survey's two, are
                    // days too: `workplace/tests/rules.rs`,
                    // `feedback/tests/rules.rs` and `tests/workplace.spec.ts`
                    // (spec 129).
                    | "workplace.create_menu"
                    | "workplace.create_catering"
                    | "feedback.create_survey"
                    // A task's done note is kept on the row of that time,
                    // listed under the task; one sent without a name answers
                    // only that it came, keeping nothing of it in the answer;
                    // a reviewer is typed as an address and kept as an
                    // account: `workplace/tests/rules.rs`,
                    // `feedback/tests/rules.rs` (spec 129).
                    | "workplace.done"
                    | "feedback.suggest_unnamed"
                    | "feedback.answer_unnamed"
                    | "feedback.set_reviewer"
                    // A suggestion moves one step at a time, so a walk that
                    // sends every form of one in turn finds it taken up or
                    // decided already: the same tests walk each move.
                    | "feedback.take_up"
                    | "feedback.accept"
                    | "feedback.decline"
                    // A pay card's and a rate's days, and a period accepted,
                    // are days; a file loaded answers what it wrote:
                    // `payroll/tests/rules.rs` and `tests/payroll.spec.ts`
                    // (spec 130).
                    | "payroll.add_card"
                    | "payroll.add_rate"
                    | "payroll.accept"
                    | "payroll.load_file"
                    | "weighbridge.create"
                    | "weighbridge.second"
                    | "weighbridge.delete"
                    // Who leads a plan is an account, shown by its address:
                    // `emergency/tests/rules.rs` and `tests/emergency.spec.ts`
                    // (spec 126).
                    | "emergency.create"
                    // A drill is held on a day already gone.
                    | "emergency.add_drill"
                    // The contact book answers the whole book.
                    | "emergency.add_contact"
                    // A figure's thresholds answer the whole board.
                    | "emergency.set_thresholds"
                    // A booking is a time on its type's grid, a type's hours
                    // are 09:00 and its days 1-5, and who takes it is an
                    // account shown by its address: `appointment/tests/rules.rs`
                    // and `tests/appointments.spec.ts` (spec 125).
                    | "appointment.create"
                    | "appointment.create_type"
                    | "appointment.assign"
                    // Who attends and who does an item are accounts, shown
                    // by their address; an item is a row of its own; a key
                    // result is a row of its objective, and a value is kept
                    // in its history: `meetings/tests/rules.rs`,
                    // `okr/tests/rules.rs`, `tests/meetings.spec.ts` and
                    // `tests/okr.spec.ts` (spec 124).
                    | "meetings.invite"
                    | "meetings.uninvite"
                    | "meetings.add_action"
                    // Held by the form before it, the meeting is no longer
                    // planned for its cancellation.
                    | "meetings.cancel"
                    | "okr.add_key_result"
                    | "okr.record_value"
                    // A consent to the pool is given on a day already gone
                    // (2026-10-14): `recruitment/tests/rules.rs`.
                    | "recruitment.pool_consent"
                    // A reply goes back to the address the applicant wrote
                    // from and answers the whole applicant, not the box.
                    // Walked in `recruitment/tests/alias_178.rs` (spec 178).
                    | "recruitment.reply"
                    // A campaign's recipients are rows of their own, a
                    // schedule is kept as the instant its local time names,
                    // a lead it brought is counted in its return, and the
                    // consents' forms answer the whole list:
                    // `campaigns/tests/rules.rs`, `campaign_walks.rs` and
                    // `tests/campaigns.spec.ts` (spec 123).
                    | "campaigns.add_recipients"
                    | "campaigns.schedule"
                    | "campaigns.attribute"
                    | "campaigns.record_consent"
                    | "campaigns.withdraw_consent"
                    // A repair's forms act on one order in turn and answer
                    // the whole order (spec 094): `repair/tests/rules.rs`
                    // and `repair_walks.rs`.
                    | "repair.open"
                    | "repair.add_part"
                    | "repair.add_labour"
                    | "repair.remove_line"
                    | "repair.cancel"
                    // A batch procedure's step, and a record opened, recorded
                    // and verified, answer the whole procedure or the whole
                    // record. The step's number is the server's, and whether
                    // it is outside its limits is too: `manufacturing/tests/rules.rs`
                    // (spec 144).
                    | "manufacturing.add_procedure_step"
                    | "manufacturing.open_batch"
                    | "manufacturing.record_batch_step"
                    | "manufacturing.verify_batch_step"
                    // A report's schedule keeps a week's day as its number
                    // and the screen's own period as none, and asks the
                    // door whether its screen may be sent:
                    // `report_schedule_walks.rs` and
                    // `tests/platform-screens.spec.ts` (spec 133).
                    | "reports.write_schedule"
                    // A script's run, subscribe and approve act on one
                    // approved version, not on the typed boxes (spec 135).
                    | "scripts.run"
                    | "scripts.subscribe"
                    | "scripts.approve"
                    | "scripts.edit"
            ) {
                continue;
            }
            // A service job's forms act on one job in turn — planned again,
            // a part from the van, labour, a line taken off, completed or
            // cancelled — and each answers the whole job rather than what it
            // was given; each is walked with its rules in
            // `service/tests/rules.rs` and `service_walks.rs` (spec 090).
            if matches!(
                submit,
                "service.reschedule"
                    | "service.add_part"
                    | "service.add_labour"
                    | "service.remove_line"
                    | "service.complete"
                    | "service.cancel"
            ) {
                continue;
            }
            // An inspection's forms act on one inspection in turn — planned,
            // given, started, ticked, photographed, completed, issued — and
            // each answers the whole inspection rather than what it was
            // given. Each is walked with its rules in
            // `inspection/tests/rules.rs` and `tests/inspection.spec.ts`
            // (spec 158).
            if matches!(
                submit,
                "inspection.plan"
                    | "inspection.assign"
                    | "inspection.update"
                    | "inspection.cancel"
                    | "inspection.amend"
                    | "inspection.add_region"
                    | "inspection.add_scheme"
                    | "inspection.add_template"
                    | "inspection.add_item"
                    | "inspection.authorise"
                    | "inspection.withdraw"
                    | "inspection.start"
                    | "inspection.tick"
                    | "inspection.add_photo"
                    | "inspection.remove_photo"
                    | "inspection.complete"
                    | "inspection.conclude"
                    | "inspection.issue"
            ) {
                continue;
            }
            // Paying answers the checkout or the transfer instructions, not
            // the three boxes. Those are kept on the payment and walked in
            // `pay_walks.rs`, `platform/tests/pay.rs` and the subscription
            // screen walk (spec 171).
            if matches!(
                submit,
                "workspace.buy" | "workspace.ask_quarter" | "workspace.ask_year"
            ) {
                continue;
            }
            // A contract names a working calendar the walk cannot invent, and
            // two of one person must not cover the same day. The rules are
            // walked in `employees/tests/contracts.rs` (spec 178).
            if submit == "employees.add_contract" {
                continue;
            }
            // A site chat's answer is written into its channel, and the
            // action answers the whole chat rather than the box. A tag is
            // the same: it needs a real conversation. Granting an expertise
            // names an account, and the box is free text, so this walk
            // cannot invent the id. All three are walked in
            // `livechat/tests/chat.rs` and `livechat/tests/parity.rs` (spec 178, spec 197).
            if submit == "livechat.reply"
                || submit == "livechat.tag_chat"
                || submit == "livechat.grant_expertise"
            {
                continue;
            }
            // A meeting planned from a deal answers the meeting, with the
            // organiser, the attendees and the workspace's own time, not the
            // four boxes. The port, the attendees and the deal's next meeting
            // are `crm_walks.rs` (spec 196).
            if submit == "crm.schedule_meeting" {
                continue;
            }
            // These answer the document, not the boxes. The clicks are
            // tests/acct-analytic.spec.ts and tests/acct-tax-engine.spec.ts
            // (spec 178).
            if matches!(
                submit,
                "accounting.set_distribution"
                    | "invoice.map_fiscal_tax"
                    | "edocument.download_despatch"
            ) {
                continue;
            }
            // Catch-up needs an anniversary of the employee the picker chose,
            // and its apply response is a run report rather than the sent fields.
            // The hire-aligned preview and apply are walked in
            // `tests/annual-leave.spec.ts` in all three languages (spec 205).
            if matches!(
                submit,
                "personnel.preview_annual_catch_up" | "personnel.catch_up_annual"
            ) {
                continue;
            }
            // The link is shown once, and the picker is empty until a
            // subcontractor is registered. The click is
            // `tests/ops-subcontracting.spec.ts` (spec 178).
            if submit == "subcontracting.issue_link" {
                continue;
            }
            // A matrix is a grid of quantities, not boxes this walk can fill.
            // The product, the empty cell left out, and the lines that come
            // back are `sales/tests/matrix.rs` and `purchase/tests/matrix.rs`
            // (spec 187).
            if matches!(submit, "sales.apply_matrix" | "purchase.apply_matrix") {
                continue;
            }
            // A supplier debit note needs a bill entered on a received order.
            // The sample this screen opens about is not one. The rules are
            // `purchase/tests/rules.rs` and `tests/purchase-debit.spec.ts`
            // (spec 196).
            if submit == "purchase.debit_note" {
                continue;
            }
            // Batch printing needs issued cheques waiting on the account, and
            // voiding needs a physical leaf. The real clicks and refusals are
            // bank/tests/rules.rs and tests/bank.spec.ts (spec 196).
            if matches!(submit, "bank.print_prenumbered" | "bank.void_cheque_leaf") {
                continue;
            }
            // A held entry and a held bill are dated after today, and each
            // answer is the draft, not the boxes: the accounts are stored as
            // records, and the supplier has to have opted in. The rules are
            // `accounting/tests/autopost.rs`, `purchase/tests/rules.rs`,
            // `tests/accounting-hold.spec.ts` and `tests/purchase-hold-bill.spec.ts`
            // (spec 196).
            if matches!(submit, "accounting.hold_entry" | "purchase.hold_bill") {
                continue;
            }
            // These two steps need the selection and exact preview tokens made
            // by the preceding step. The real seeded sale and purchase flows
            // are `tests/accounting-accrued.spec.ts` (spec 203).
            if matches!(
                submit,
                "accounting.preview_accrual" | "accounting.post_accrual"
            ) {
                continue;
            }
            // A passkey form needs a real authenticator ceremony or an active
            // credential to choose. The virtual-authenticator clicks, including
            // both revocations and recovery replacement, are tests/passkey.spec.ts
            // (spec 206).
            if matches!(
                submit,
                "auth.passkey_register"
                    | "auth.passkey_rename"
                    | "auth.passkey_revoke"
                    | "identity.passkey_revoke"
            ) {
                continue;
            }
            // A screen that is **about** one record is opened about one: the
            // sample screen carries the sample its form acts on, the way a
            // table row opens it.
            let mut opening = server.action(&format!("screen:{opened}"));
            if submit == "attendance.take_off" {
                opening["context"] = serde_json::json!({"day":"2030-06-05"});
            }
            if about_one {
                // Each shipping form belongs to a confirmed order of its own,
                // and each way to end a request to one that waits: taken back
                // by whoever asked, refused by whoever decides.
                let subject = match (surface, submit) {
                    (_, "stock.ship_order") => {
                        let carrier = form_id == "consignment";
                        crate::module_walks::forms::order_to_ship(&server, &owner, carrier).await
                    }
                    ("approvals.request", _) => {
                        let own = form_id == "withdraw";
                        crate::module_walks::forms::request_that_waits(&server, &owner, own).await
                    }
                    _ => serde_json::json!(subject_of(&opened)),
                };
                opening["context"] = serde_json::json!({ "id": subject });
            }
            let (status, messages) = server.post(opening.clone(), Some(&owner)).await;
            assert_eq!(status, 200, "{surface}: {messages}");
            // A screen that follows its record says what it saw, and says the
            // same drawn again with nothing changed: an answer that moved with
            // the request alone would tell every stream it missed something
            // (spec 140).
            if let Some(saw) = crate::walk_helpers::seen_on(&messages) {
                let (_, again) = server.post(opening.clone(), Some(&owner)).await;
                assert_eq!(
                    crate::walk_helpers::seen_on(&again).as_deref(),
                    Some(saw.as_str()),
                    "{opened}: what it saw changed with nothing written"
                );
            }
            let mut fields: Vec<(String, serde_json::Value)> =
                messages[1]["updateComponents"]["components"]
                    .as_array()
                    .expect("components")
                    .iter()
                    .filter(|component| {
                        let own = component["id"].as_str().and_then(|id| {
                            if prefix.is_empty() {
                                Some(id)
                            } else {
                                id.strip_prefix(prefix.as_str())
                            }
                        });
                        component["component"] == "Field"
                            && own.and_then(form_of).as_deref() == Some(form_id.as_str())
                    })
                    .map(|component| {
                        let props = component;
                        let name = props["field"].as_str().expect("a field name").to_string();
                        // A field whose rule this test cannot guess says what a
                        // good value looks like: a customs code is twelve
                        // digits, and "a value for customsCode" is rightly
                        // refused. `example` is the same string the renderer
                        // shows a person as a placeholder, so it cannot drift
                        // into being only a thing tests read.
                        let value = match (props["example"].as_str(), props["input"].as_str()) {
                            (Some(example), _) => match english[example].as_str() {
                                Some(words) => serde_json::json!(words),
                                None => serde_json::json!(example),
                            },
                            (None, Some("date")) if name == "movedOn" => {
                                serde_json::json!(crate::module_walks::forms::GOODS_DAY)
                            }
                            (None, Some("email")) => serde_json::json!("someone@example.com"),
                            // A day and a time still to come, each box of a
                            // form two hours after the one before, so a
                            // booking's end comes after its start. Sent with
                            // its offset, so what is saved reads the same.
                            (None, Some("datetime")) => {
                                moments += 1;
                                serde_json::json!(format!(
                                    "2099-01-{:02}T{:02}:00:00Z",
                                    1 + moments / 6,
                                    10 + 2 * (moments % 6)
                                ))
                            }
                            (None, Some("choice")) => {
                                let choices = match props["optionsAt"]["@path"].as_str() {
                                    Some(path) => messages[2]["updateDataModel"]["value"]
                                        .pointer(path)
                                        .expect("the screen supplies its choices"),
                                    None => &props["options"],
                                };
                                if name == "yearEnd" {
                                    // An ordinary entry is kept with no mark,
                                    // and its answer has none: only a mark
                                    // shows that the box reached the record.
                                    assert_eq!(choices[0], "ordinary", "{surface}: {choices}");
                                    choices[1].clone()
                                } else if let Some(key) = props["value"].as_str() {
                                    choices[0][key].clone()
                                } else {
                                    choices[0].clone()
                                }
                            }
                            // A box that is ticked or not sends a boolean, and
                            // the one this form starts with is the one sent.
                            (None, Some("flag")) => {
                                serde_json::json!(props["default"].as_bool().unwrap_or(true))
                            }
                            (None, Some("records")) => {
                                let key = props["from"].as_str().expect("list");
                                let stored = props["value"].as_str().expect("stored field");
                                let first =
                                    &messages[2]["updateDataModel"]["value"][key][0][stored];
                                assert!(first.is_string(), "{surface}: expected a choice");
                                serde_json::json!([first])
                            }
                            (None, Some("record")) => {
                                // The rows the server put there for the picker,
                                // under the whole action. Not `from.split('.')`:
                                // that was this test keeping a third copy of a
                                // rule the catalog owns, and when the catalog
                                // changed it this test failed for a reason that
                                // was not in the product.
                                let key = props["from"]
                                    .as_str()
                                    .expect("a picker says where its rows come from");
                                // The third message is the data model: one
                                // `value` holding everything the screen was
                                // given, keyed the way the catalog decided.
                                let rows = &messages[2]["updateDataModel"]["value"][key];
                                let shown =
                                    props["show"].as_str().expect("a picker says what to show");
                                let nth = taken.entry(key.to_string()).or_insert(0);
                                let chosen = *nth;
                                *nth += 1;
                                assert!(
                                    !rows[chosen].is_null(),
                                    "{surface}: the picker on `{name}` is the {} over `{key}`, \
                                 which offers {} row(s)",
                                    chosen + 1,
                                    rows.as_array().map_or(0, Vec::len)
                                );
                                // What a person would choose, sent the way the
                                // form sends it: the field `value` names, which
                                // is what the renderer stores. This sent `show`,
                                // and every picker had the two the same until a
                                // person was chosen by name and saved by id.
                                let stored = props["value"]
                                    .as_str()
                                    .expect("a picker says what it stores");
                                assert!(
                                    !rows[chosen][shown].is_null(),
                                    "{surface}: `{name}` shows nothing"
                                );
                                rows[chosen][stored].clone()
                            }
                            // Rows pasted into an import are what a
                            // spreadsheet puts on the clipboard: the same
                            // columns as the file above, with tabs, so
                            // they are read, and not the same bytes, so
                            // they are not the file already loaded.
                            (None, Some("note")) if submit == "imports.start" => {
                                serde_json::json!(pasted)
                            }
                            (None, Some("file")) => {
                                // What the box says it takes. A picture box
                                // and a spreadsheet box are not the same box.
                                let accepts = props["accept"].as_str().unwrap_or("");
                                if accepts.contains("image") {
                                    let next = pictures.pop().expect("a picture for every box");
                                    serde_json::json!(next)
                                } else {
                                    serde_json::json!(file)
                                }
                            }
                            _ => serde_json::json!(format!("a value for {name}")),
                        };
                        (name, value)
                    })
                    .collect();
            let form = def
                .components
                .iter()
                .find(|component| component.id == *form_id)
                .expect("the form being submitted");
            let model = &messages[2]["updateDataModel"]["value"];
            // The card offers the one way out that is this person's.
            if surface == "approvals.request" {
                for other in def.components.iter().filter(|c| c.component_type == "Form") {
                    let when = other.properties["when"].as_str().expect("a condition");
                    assert_eq!(
                        model.pointer(when),
                        Some(&serde_json::json!(other.id == *form_id)),
                        "{surface}: {} on the card of `{form_id}`: {model}",
                        other.id
                    );
                }
            }
            let mut context = serde_json::Map::new();
            // Resolve the form's own context before the subject and typed fields,
            // as in the browser. The role form takes the account's email here.
            if let Some(given) = form.properties.get("context").and_then(|v| v.as_table()) {
                for (key, raw) in given {
                    let value = match raw.as_str() {
                        Some(path) if path.starts_with('/') => {
                            model.pointer(path).expect("a form context value").clone()
                        }
                        _ => serde_json::json!(raw),
                    };
                    context.insert(key.clone(), value);
                }
            }
            // A form on a screen about one record submits that record beside
            // what was typed, which is what the browser's own form does
            // (`renderer.tsx`): the sample screen's hand-over is one box and a
            // button, not a box and the sample's number typed again.
            if about_one {
                context.insert("id".into(), opening["context"]["id"].clone());
            }
            // A form that changes its record sends the version the screen
            // read, from where the screen says it holds it, as the
            // browser's does (spec 009).
            if let Some(path) = form
                .properties
                .get("version")
                .and_then(|path| path.as_str())
            {
                let read = model.pointer(path).cloned().unwrap_or_default();
                context.insert("version".into(), read);
            }
            if submit == "attendance.take_off" {
                assert_eq!(model["roster"]["monday"], "2030-06-03");
                context.insert("day".into(), opening["context"]["day"].clone());
            }
            // A serial stands for one unit and supplies its own batch.
            // Exercise it separately from the fractional batch receipt below.
            if submit == "stock.receive" {
                let mut unit: serde_json::Map<_, _> = fields.iter().cloned().collect();
                unit.remove("lot");
                unit.insert("qty".into(), serde_json::json!("1"));
                let serial = unit.get("serials").expect("serial numbers");
                let (status, moves) = server.post(
                    serde_json::json!({ "surfaceId": opened, "action": submit, "context": unit }),
                    Some(&owner),
                ).await;
                assert_eq!(status, 200, "{surface}: {moves}");
                assert_eq!(&moves[0]["lotCode"], serial);
                fields.retain(|(name, _)| name != "serials");
            }
            context.extend(fields.iter().cloned());
            // Setting up the forms can outlast the owner's recent sign-in.
            let fresh;
            let signer = if xlarge_platform::identity::needs_step_up(submit) {
                fresh = server.owner().await;
                &fresh
            } else {
                &owner
            };
            let (status, mut saved) = server
            .post(
                serde_json::json!({ "surfaceId": opened, "action": submit, "context": context }),
                Some(signer),
            )
            .await;
            assert_eq!(status, 200, "{surface}: {saved}");
            // A decision answers what became of the request. The reason is kept
            // on the step it was given for, and is looked for there.
            if submit == "approvals.decide" {
                assert_eq!(saved["outcome"], "rejected", "{surface}: {saved}");
                let mut response = handle
                    .conn()
                    .query("SELECT VALUE reason FROM ONLY type::record('approval_step', $step)")
                    .bind((
                        "step",
                        context["step"].as_str().expect("a step").to_string(),
                    ))
                    .await
                    .expect("a query");
                let reason: Option<String> = response.take(0).expect("the step's reason");
                saved["reason"] = serde_json::json!(reason);
            }
            if submit == "purchase.add_quote" {
                // The order form follows the offer and needs a winner.
                call("purchase.award", serde_json::json!({"id":saved["id"]})).await;
            }
            // The chosen activity returns its real id and the new version.
            // Removals return the remaining week or an acknowledgement.
            match submit {
                "payment.refund" => {
                    assert_eq!(saved["id"], context["id"]);
                    assert_eq!(context["amount"], "1");
                    assert_eq!(saved["refundedKurus"], 100);
                    assert_eq!(context["seenUsage"], "spent");
                    assert_eq!(context["choice"], "keep");
                    assert_eq!(saved["takenBack"], false);
                    assert_eq!(saved["state"], "partly_refunded");
                    forms += 1;
                    continue;
                }
                "crm.done_activity" => {
                    let (id, version) = context["id"]
                        .as_str()
                        .and_then(|choice| choice.rsplit_once(':'))
                        .expect("selected activity and version");
                    assert_eq!(saved["id"], id);
                    assert_eq!(
                        saved["version"],
                        version.parse::<i64>().expect("version") + 1
                    );
                    assert_eq!(saved["done"], true);
                }
                "attendance.take_off" => {
                    let assignment = &context["assignment"];
                    assert!(assignment.is_string());
                    assert!(
                        saved["items"]
                            .as_array()
                            .expect("remaining roster")
                            .iter()
                            .all(|row| row["id"] != *assignment)
                    );
                }
                "website.remove_redirect" => {
                    assert_eq!(saved["removed"], true);
                    let list = call("website.redirects", serde_json::json!({})).await;
                    assert!(
                        list["rows"]
                            .as_array()
                            .expect("redirects")
                            .iter()
                            .all(|row| row["fromPath"] != context["removePath"])
                    );
                }
                _ => {}
            }
            if matches!(
                submit,
                "crm.done_activity" | "attendance.take_off" | "website.remove_redirect"
            ) {
                forms += 1;
                continue;
            }
            // The day goods moved is the move's, whatever the answer calls it:
            // a receipt's lines leave it out, a delivery note says the day it
            // was shipped on. It is looked for on the last move written.
            if let Some(at) = fields.iter().position(|(name, _)| name == "movedOn") {
                let (_, day) = fields.remove(at);
                let mut response = handle
                    .conn()
                    .query(
                        "SELECT VALUE moved_on FROM stock_move ORDER BY at DESC, id DESC LIMIT 1",
                    )
                    .await
                    .expect("a query");
                let moved: Vec<String> = response.take(0).expect("the move's day");
                assert_eq!(
                    serde_json::json!(moved),
                    serde_json::json!([day]),
                    "{surface}"
                );
            }
            // Most forms answer with the one row they made, so each field is
            // looked for under its own name. A few answer with several — giving
            // stock out writes two ledger lines, one where it left and one
            // where it arrived — and there is no single row to compare against.
            // For those, every value a person typed has to appear **somewhere**
            // in what came back, which still catches the defect this test
            // exists for: a field name the action could not read is a value
            // that reaches nothing and appears nowhere.
            if saved.is_array() {
                let text = saved.to_string();
                for (name, value) in &fields {
                    let looked_for = value
                        .as_str()
                        .map_or_else(|| value.to_string(), std::string::ToString::to_string);
                    assert!(
                        text.contains(&looked_for),
                        "{surface}: what was typed into `{name}` ({looked_for}) is in none of \
                     the rows that came back: {text}"
                    );
                }
                forms += 1;
                continue;
            }
            let saved = if submit == "purchase.order_from_rfq" {
                &saved["lines"][0]
            } else {
                &saved
            };
            for (name, value) in fields {
                // A number box sends the text typed and the record answers a
                // number: the same value, compared as the text a person sees.
                let same = saved[&name] == value
                    || (saved[&name].is_number()
                        && value.as_str() == Some(saved[&name].to_string().as_str()));
                assert!(
                    same,
                    "{surface}: what was typed into `{name}` was not saved: {} against {value}",
                    saved[&name]
                );
            }
            forms += 1;
        }
    }
    assert!(forms >= 1, "the partner form, at least");
    // Populate the searchable tables whose records need more than a form.
    use serde_json::json;
    let tomorrow = today + chrono::Days::new(1);
    let lot = call("stock.list", json!({})).await;
    let candidate = call("recruitment.applicant", json!({ "id": applicant })).await;
    for (action, input) in [
        ("attendance.clock_in", json!({})),
        (
            "employees.add_contract",
            json!({ "employee": inspector["id"], "kind": "open", "startsOn": "2026-01-01", "wageKurus": "1000" }),
        ),
        (
            "equipment.book",
            json!({ "id": metered, "startsAt": format!("{tomorrow}T09:00"), "endsAt": format!("{tomorrow}T10:00"), "purpose": "Weighing" }),
        ),
        (
            "esign.grant",
            json!({ "documentKind": "report", "meaning": "reviewed", "user": account }),
        ),
        (
            "recruitment.pool_consent",
            json!({ "id": applicant, "version": candidate["version"], "givenOn": "2020-01-01", "how": "Written consent" }),
        ),
        ("recall.open", json!({ "lot": lot["rows"][0]["id"] })),
        (
            "campaigns.record_consent",
            json!({ "address": "reader@example.com", "givenOn": "2020-01-01", "how": "By letter" }),
        ),
        (
            "emergency.add_contact",
            json!({ "kind": "other", "name": "Reception", "phone": "1000" }),
        ),
    ] {
        call(action, input).await;
    }
    let draft = call(
        "procedures.open",
        json!({ "code": "FILL", "name": "Filling", "steps": "Fill | Weight" }),
    )
    .await;
    call("procedures.activate", json!({ "id": draft["id"] })).await;
    call("procedures.start", json!({ "id": draft["id"] })).await;
    let procedure = call(
        "manufacturing.add_procedure",
        json!({ "code": "P-FILL", "name": "Filling procedure" }),
    )
    .await;
    let step = call(
        "manufacturing.add_procedure_step",
        json!({ "id": procedure["id"], "version": procedure["version"],
                "instruction": "Check fill level" }),
    )
    .await;
    call(
        "manufacturing.release_procedure",
        json!({ "id": step["id"], "version": step["version"] }),
    )
    .await;
    call(
        "manufacturing.open_batch",
        json!({ "order": mfg_order, "procedure": "P-FILL" }),
    )
    .await;
    let trainee = own_card["id"].as_str().expect("the owner's staff card");
    call(
        "trainings.assign",
        json!({ "course": course_id, "target": format!("person:{trainee}"), "dueOn": "2099-01-01" }),
    )
    .await;
    // Two operators each measure two parts twice.
    call(
        "stats.open",
        json!({ "name": "Scale", "characteristic": "Weight",
                "grid": "A,1,1,1\nA,1,2,2\nA,2,1,5\nA,2,2,6\nB,1,1,2\nB,1,2,3\nB,2,1,6\nB,2,2,7" }),
    )
    .await;
    call(
        "stats.open_capability",
        json!({ "name": "Fill", "characteristic": "Weight", "lsl": "1", "usl": "20", "grid": "10\n11\n12" }),
    )
    .await;
    call(
        "stats.open_experiment",
        json!({ "name": "Mix", "factors": ["Heat", "Speed"], "grid": "1,-1,-1\n2,-1,1\n3,1,-1\n4,1,1" }),
    )
    .await;
    // A page visit and a conversation normally start on the public site.
    handle.conn().query(
        "CREATE site_visitor:reader SET token_hash = $digest;
            CREATE site_visitor_page SET visitor = site_visitor:reader, path = '/news';
            CREATE livechat_conversation SET token_hash = $digest, name = 'Reader', channel = channel:reader"
    )
    .bind(("digest", "0".repeat(64)))
    .await.expect("a query")
    .check().expect("a visitor and a conversation");
    // The two customer lists are only available through a portal link.
    let settings = call("appointment.settings", json!({})).await;
    call(
        "appointment.set_settings",
        json!({ "version": settings["version"], "portalOn": true }),
    )
    .await;
    let issued = call(
        "customer_portal.issue",
        json!({ "partner": visiting["id"] }),
    )
    .await;
    let (status, opened) = server
        .post(
            ask(
                "customer_portal.open",
                json!({ "link": issued["secretLink"] }),
            ),
            None,
        )
        .await;
    assert_eq!(status, 200);
    let customer = opened["token"].as_str().expect("a portal session");
    let records = Records::AfterForms {
        customer,
        department: &department,
        project: &project,
    };
    check_searches(&server, &owner, records).await;
}
