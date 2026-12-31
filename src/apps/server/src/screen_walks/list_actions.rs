//! Every list action hands out a page and a way to the next.
#![cfg(test)]

use crate::walk_helpers::*;

#[tokio::test]
async fn every_list_action_hands_out_a_page_and_a_way_to_the_next() {
    // "Every list action pages" was true of one list in six. The others
    // read their whole table whatever they were asked for.
    use xlarge_platform::{jobs, notify};
    let server = ready().await;
    let owner = server.owner().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");

    // Two of everything.
    server.joins(Role::Staff).await;
    // Mail is queued by a module's work, never by a screen (spec 076).
    let system =
        xlarge_platform::context::Ctx::system(&server.db, &server.files, server.tenant.as_str())
            .await
            .expect("a context");
    for n in 0..2 {
        xlarge_platform::outgoing::queue(
            &system,
            xlarge_platform::outgoing::Outgoing {
                kind: "invoice.mail".into(),
                about: format!("invoice:{n}@1"),
                address: "accounts@customer.example".into(),
                subject: "An invoice".into(),
                body: "It is ready.".into(),
                files: Vec::new(),
                draft: false,
                for_whom: None,
            },
        )
        .await
        .expect("queued");
    }
    for name in ["one.pdf", "two.pdf"] {
        let (status, answer) = server.send_json(an_upload(&owner, name, None)).await;
        assert_eq!(status, 200, "{answer}");
    }
    // Two import jobs, each a checked file of one partner.
    for (name, partner) in [("one.csv", "Imported one"), ("two.csv", "Imported two")] {
        let (status, file) = server
            .send_json(a_sheet(&owner, name, &format!("name\n{partner}\n")))
            .await;
        assert_eq!(status, 200, "{file}");
        let (status, started) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "imports.start",
                    "context": { "file": file["id"], "action": "partners.create" } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{started}");
    }
    for key in ["first", "second"] {
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "alerts.put_rule", "context": {
                    "key": key, "name": key, "code": "partners.nav.partners",
                    "query": "SELECT record::id(id) AS id FROM partner"
                } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        jobs::ensure(
            &handle,
            jobs::NewJob {
                key: key.into(),
                action: "alerts.evaluate".into(),
                input: None,
                schedule: jobs::Schedule::Manual,
                every_seconds: None,
                at_hour: None,
                at_minute: None,
            },
            "UTC",
        )
        .await
        .expect("a job");
        notify::raise(
            &handle,
            notify::Message {
                to: notify::To::Role(Role::Owner),
                code: "partners.nav.partners",
                params: None,
                level: notify::Level::Info,
                link: None,
                rule: None,
                about: None,
                sender: None,
                company: None,
            },
        )
        .await
        .expect("a notification");
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "partners.create", "context": { "name": key } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let partner = answer["id"].as_str().expect("a partner").to_string();
        // And the three module lists this test never covered. `uom` needs
        // no fixture: its nine default units are sown when it is granted.
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "departments.create",
                                    "context": { "code": key, "name": key } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "departments.create: {answer}");
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "products.create",
                                    "context": { "sku": key, "name": key, "unit": "KG" } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "products.create: {answer}");
        // And a batch of it, because `stock.list` lists batches.
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "stock.find_or_create_lot",
                                    "context": { "sku": key, "code": key } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "stock.find_or_create_lot: {answer}");
        // A card for `employees.list` and the directory, and an account
        // with no card for the unlinked-accounts report.
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "employees.create",
                                    "context": { "name": key } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "employees.create: {answer}");
        let employee = answer["id"].as_str().expect("an employee").to_string();
        let card_version = answer["version"].clone();
        // A card with no sign-in is not authorised, and this account is not
        // the owner's. The invited `{key}` account stays unlinked for the
        // unlinked-accounts report.
        let analyst = format!("analyst-{key}@example.com");
        server.joins_as(&analyst, Role::Staff).await;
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
            .expect("accounts")
            .iter()
            .find(|person| person["email"] == analyst)
            .expect("the analyst's account")["id"]
            .clone();
        let (status, linked) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "employees.link_user",
                                    "context": { "id": employee, "version": card_version,
                                                 "user": account } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "employees.link_user: {linked}");
        // An approval tier for `approvals.policies` (spec 009), beside the
        // one stock sows: a hundred for the first, two for the second.
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "approvals.add_policy",
                                    "context": { "subject": "stock.adjustment",
                                                 "fromAmount": if key == "first" { "100" } else { "200" },
                                                 "firstStep": "owner" } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "approvals.add_policy: {answer}");
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "identity.invite",
                                    "context": { "email": format!("{key}@example.com"), "role": "staff" } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "identity.invite: {answer}");
        // An instrument, a piece of work on it and a plan for it.
        for (action, context) in [
            (
                "equipment.create",
                serde_json::json!({ "code": format!("EQ-{key}"), "name": key }),
            ),
            (
                "equipment.create_request",
                serde_json::json!({ "equipment": format!("EQ-{key}"), "title": key }),
            ),
            (
                "equipment.create_plan",
                serde_json::json!({ "equipment": format!("EQ-{key}"), "title": key,
                                    "intervalDays": 30, "nextDueOn": "2030-01-01" }),
            ),
            (
                "calibration.enrol",
                serde_json::json!({ "equipment": format!("EQ-{key}"), "intervalDays": 365 }),
            ),
            // A job, so the work orders have two to page through (spec 110).
            (
                "work_orders.create",
                serde_json::json!({ "title": key, "kind": "general" }),
            ),
            // A team and an event, for theirs (spec 111).
            ("teams.create", serde_json::json!({ "name": key })),
            (
                "company_events.create",
                serde_json::json!({ "title": key, "startsAt": "2030-11-02T09:00" }),
            ),
            (
                "company_events.create_type",
                serde_json::json!({ "name": format!("Type {key}"), "seatLimit": 20 }),
            ),
            // An expense claim, for one's own (spec 113).
            ("expense.create", serde_json::json!({ "title": key })),
            // An asset and a vehicle, for theirs (spec 114).
            (
                "assets.create",
                serde_json::json!({ "code": format!("AS-{key}"), "name": key, "category": "other",
                                    "acquiredOn": "2030-01-10", "cost": "1000", "lifeMonths": 12 }),
            ),
            (
                "vehicles.create",
                serde_json::json!({ "plate": format!("06 {key}"), "make": "Fiat",
                                    "model": key, "year": 2022 }),
            ),
            // A job opening, for theirs (spec 119).
            (
                "recruitment.create_opening",
                serde_json::json!({ "title": key, "sought": 1 }),
            ),
            // An incident, for the register (spec 115).
            (
                "ohs.report",
                serde_json::json!({ "kind": "near_miss", "occurredAt": "2026-01-14T10:30",
                                    "what": key }),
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
        // A staff card with a certificate, so the trainings and
        // certificates have two to page through (spec 120).
        let (status, card) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "employees.create",
                                    "context": { "name": format!("Trained {key}") } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "employees.create: {card}");
        let (status, record) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "trainings.add_record",
                                    "context": { "employee": card["id"], "title": key,
                                                 "completedOn": "2026-01-01" } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "trainings.add_record: {record}");
        // A subcontractor with an order of a bill of its own, so the
        // subcontract orders have two to page through (spec 117).
        let call = |action: &'static str, context: serde_json::Value| {
            let server = &server;
            let owner = owner.clone();
            async move {
                let (status, answer) = server
                    .post(
                        serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                        Some(&owner),
                    )
                    .await;
                assert_eq!(status, 200, "{action}: {answer}");
                answer
            }
        };
        // Two inspections, so the list has a second page (spec 158).
        let region = call(
            "inspection.add_region",
            serde_json::json!({ "name": format!("Region {key}") }),
        )
        .await;
        let scheme = call(
            "inspection.add_scheme",
            serde_json::json!({ "name": format!("Scheme {key}") }),
        )
        .await;
        let template = call(
            "inspection.add_template",
            serde_json::json!({ "name": format!("List {key}") }),
        )
        .await;
        call(
            "inspection.plan",
            serde_json::json!({
                "partner": partner, "item": format!("Item {key}"),
                "region": region["id"], "scheme": scheme["id"], "template": template["id"],
                "plannedOn": "2099-06-01",
            }),
        )
        .await;
        let coater = call(
            "partners.create",
            serde_json::json!({ "name": format!("Coater {key}"), "kind": "supplier" }),
        )
        .await;
        let coater = call(
            "subcontracting.register",
            serde_json::json!({ "partner": coater["id"] }),
        )
        .await;
        call(
            "products.create",
            serde_json::json!({ "sku": format!("COATED-{key}"), "name": key, "unit": "PCS" }),
        )
        .await;
        let bill = call(
            "manufacturing.add_bill",
            serde_json::json!({ "product": format!("COATED-{key}"), "name": key, "yields": "1" }),
        )
        .await;
        call(
            "subcontracting.create",
            serde_json::json!({ "subcontractor": coater["id"], "bill": bill["id"],
                                "qty": "10", "fee": "5" }),
        )
        .await;
        call(
            "campaigns.create",
            serde_json::json!({ "title": format!("Campaign {key}"), "subject": key, "body": key,
                                "purpose": "Product news", "retentionUntil": "2030-01-01T00:00" }),
        )
        .await;
        // Two short links, so the list has a second page (spec 178).
        call(
            "links.create",
            serde_json::json!({
                "url": format!("https://example.com/{key}"),
                "title": format!("Link {key}"),
            }),
        )
        .await;
        call(
            "meetings.create",
            serde_json::json!({ "title": format!("Meeting {key}"), "startsAt": "2030-02-01T10:00" }),
        )
        .await;
        call(
            "okr.create",
            serde_json::json!({ "title": format!("Objective {key}"), "period": "2030" }),
        )
        .await;
        let kind = call(
            "appointment.create_type",
            serde_json::json!({ "name": format!("Visit {key}"), "minutes": "30",
                                "weekdays": "1-7", "opens": "09:00", "closes": "10:00" }),
        )
        .await;
        let who = call(
            "partners.create",
            serde_json::json!({ "name": format!("Visitor {key}"), "kind": "customer" }),
        )
        .await;
        call(
            "appointment.create",
            serde_json::json!({ "kind": kind["id"], "partner": who["id"],
                                "startsAt": "2030-03-01T09:00" }),
        )
        .await;
        call(
            "emergency.create",
            serde_json::json!({ "hazard": "flood", "title": format!("Flood {key}") }),
        )
        .await;
        call(
            "weighbridge.create",
            serde_json::json!({ "plate": format!("34 {key}"), "firstKg": "1000" }),
        )
        .await;
        call(
            "visitors.expect",
            serde_json::json!({ "name": format!("Visitor {key}") }),
        )
        .await;
        call(
            "communication.create",
            serde_json::json!({ "title": format!("Notice {key}"), "body": key }),
        )
        .await;
        call(
            "edocument.receive",
            serde_json::json!({
                "file": format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<Invoice xmlns:cac=\"urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2\" xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\">\
<cbc:CustomizationID>TR1.2</cbc:CustomizationID>\
<cbc:ProfileID>TEMELFATURA</cbc:ProfileID>\
<cbc:ID>EDO-{key}</cbc:ID>\
<cbc:UUID>uuid-{key}</cbc:UUID>\
<cbc:IssueDate>2026-01-02</cbc:IssueDate>\
<cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode>\
<cac:AccountingSupplierParty><cac:Party><cac:PartyName><cbc:Name>North {key}</cbc:Name></cac:PartyName></cac:Party></cac:AccountingSupplierParty>\
<cac:TaxTotal><cbc:TaxAmount currencyID=\"TRY\">1.80</cbc:TaxAmount></cac:TaxTotal>\
<cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID=\"TRY\">10.00</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal>\
<cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity unitCode=\"C62\">1</cbc:InvoicedQuantity>\
<cbc:LineExtensionAmount currencyID=\"TRY\">10.00</cbc:LineExtensionAmount>\
<cac:Item><cbc:Name>Paper</cbc:Name></cac:Item></cac:InvoiceLine></Invoice>"
                )
            }),
        )
        .await;
        call(
            "website.create",
            serde_json::json!({ "slug": key, "title": format!("Page {key}") }),
        )
        .await;
        // A module note on each of two modules the workspace has (spec 131).
        call(
            "module_notes.write",
            serde_json::json!({ "module": if key == "first" { "partners" } else { "products" },
                                "text": format!("Note {key}") }),
        )
        .await;
    }

    // Two signatures, written the way the schema allows: a core build wires
    // no report source, so nothing here can be signed through the door
    // (`docs/core-requests.md`). The list pages what is there.
    for key in ["first", "second"] {
        handle
            .conn()
            .query(
                "CREATE signature SET document_kind = 'report', document_id = $key,
                     digest = $hex, sig = 'c2lnbmVk',
                     signer = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0],
                     signer_name = 'Owner', meaning = 'reviewed', at = time::now(),
                     chain = $hex, kind = 'ordinary'",
            )
            .bind(("key", key.to_string()))
            .bind(("hex", "0".repeat(64)))
            .await
            .expect("a query")
            .check()
            .expect("a signature");
    }

    let key_of = |row: &serde_json::Value| {
        row.get("id")
            .or_else(|| row.get("key"))
            .map(ToString::to_string)
            .expect("a key")
    };
    // Derived, not typed out. This was a hand-written list of six while
    // nine actions paged, so `products.list`, `departments.list` and
    // `uom.list` — every module opened after the test was written — were
    // simply absent. The same failure `opening_a_module_costs_two_lines`
    // was rewritten to stop: a list somebody has to remember to add to.
    //
    // Every action whose name ends in `.list`, plus the ones named for what
    // they hold rather than for the verb. A vertical's own lists page where
    // the vertical is walked (spec 207 step 2.4): this workspace is of no
    // kind and is not given them.
    let verticals: std::collections::BTreeSet<String> = modules::manifests()
        .expect("the manifests")
        .into_iter()
        .filter(|manifest| crate::kinds::in_an_own_group(&manifest.group))
        .map(|manifest| manifest.key)
        .collect();
    let paging: Vec<&'static str> = modules::registry()
        .expect("the registry")
        .names()
        .copied()
        .filter(|name| {
            !name
                .split_once('.')
                .is_some_and(|(module, _)| verticals.contains(module))
        })
        .filter(|name| {
            name.ends_with(".list")
                || matches!(
                    *name,
                    "alerts.rules"
                        | "employees.directory"
                        | "employees.positions"
                        | "employees.unlinked_accounts"
                        | "equipment.requests"
                        | "equipment.plans"
                        | "approvals.policies"
                        | "appointment.types"
                        | "emergency.plans"
                )
        })
        .collect();
    assert!(
        paging.len() >= 8,
        "only {} paging actions found; this test would prove very little: {paging:?}",
        paging.len()
    );
    for action in paging {
        let ask = |context: serde_json::Value| {
            server.post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(&owner),
            )
        };
        // A visitor's list is today's unless it is asked for all, and the
        // visits above were expected on the day the test began: a run that
        // crosses midnight would otherwise page an empty list.
        let all = serde_json::Value::String("all".into());
        let show = |context: serde_json::Value| {
            let mut context = context;
            if action == "visitors.list" {
                context["show"] = all.clone();
            }
            context
        };
        let (status, first) = ask(show(serde_json::json!({ "limit": 1 }))).await;
        assert_eq!(status, 200, "{action}: {first}");
        assert_eq!(
            first["rows"].as_array().map(Vec::len),
            Some(1),
            "{action} ignored the page: {first}"
        );
        let cursor = first["nextCursor"]
            .as_str()
            .unwrap_or_else(|| panic!("{action} said there was no more: {first}"));

        let (_, second) = ask(show(serde_json::json!({ "limit": 1, "cursor": cursor }))).await;
        assert_eq!(
            second["rows"].as_array().map(Vec::len),
            Some(1),
            "{action}: {second}"
        );
        assert_ne!(
            key_of(&first["rows"][0]),
            key_of(&second["rows"][0]),
            "{action} gave the same row twice"
        );
    }

    check_searches(&server, &owner, Records::Paging).await;

    // The palette asks every list in the menu that has a search box. A list
    // that ignores what was typed offers its first rows to whoever looked for
    // something else, as the calibration list did.
    let mut cursor = serde_json::Value::Null;
    loop {
        let (status, answer) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "shell.search",
                    "context": { "query": "zz no such words", "cursor": cursor } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["rows"],
            serde_json::json!([]),
            "these lists ignore their search box"
        );
        cursor = answer["nextCursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
}

pub(super) enum Records<'a> {
    Paging,
    BeforeForms,
    AfterForms {
        customer: &'a str,
        department: &'a str,
        project: &'a str,
    },
}

/// Ask each table's own read directly. The palette tolerates a failed
/// read so that the other lists can still answer.
pub(super) async fn check_searches(server: &Fixture, owner: &str, records: Records<'_>) {
    use serde_json::json;

    let mut faults = Vec::new();
    for (screen, text) in modules::surfaces() {
        let def = SurfaceDef::parse(text).expect("a screen");
        for table in &def.components {
            if table.properties.get("search").and_then(|v| v.as_bool()) != Some(true) {
                continue;
            }
            let path = table.properties["rows"].as_str().expect("a table path");
            let key = path.trim_start_matches('/');
            let read = def
                .query
                .iter()
                .chain(&def.reads)
                .find(|read| read.key() == key)
                .unwrap_or_else(|| panic!("{screen}: no read fills {path}"));
            let action = &read.action;
            // The paging walk has signed documents, inspections,
            // training records and published pages.
            // A decision takes a request out of the inbox. Every other
            // table, including a new one, is checked once the forms save.
            let here = match action.as_str() {
                "edocument.list" | "esign.list" | "inspection.list" | "trainings.records"
                | "website.list" => matches!(records, Records::Paging),
                "approvals.inbox" => matches!(records, Records::BeforeForms),
                _ => matches!(records, Records::AfterForms { .. }),
            };
            if !here {
                continue;
            }
            let token = match (&records, action.as_str()) {
                (
                    Records::AfterForms { customer, .. },
                    "customer_portal.samples" | "appointment.portal_slots",
                ) => *customer,
                _ => owner,
            };
            let mut input = json!({});
            if let Some(size) = read.page_size {
                input["limit"] = json!(size);
            }
            // The visit may have been entered just before midnight.
            if action == "visitors.list" {
                input["show"] = json!("all");
            }
            for (name, value) in read.with.iter().flatten() {
                input[name] = json!(value);
            }
            if let Some(field) = read.about.as_ref().or(def.about.as_ref()) {
                input[field] = match (&records, field.as_str()) {
                    (Records::AfterForms { department, .. }, "inDepartment") => json!(department),
                    (Records::AfterForms { project, .. }, "project") => json!(project),
                    _ => panic!("{screen}: needs {field}"),
                };
            }
            // Only a laboratory supplies customer samples. Stock pictures
            // need a provider and a nonempty search (documents/tests/stock.rs).
            let empty = matches!(
                action.as_str(),
                "customer_portal.samples" | "documents.stock_images"
            );
            let mut cases = vec![(input.clone(), empty)];
            input["query"] = json!("zzqxneverfound");
            cases.push((input.clone(), true));
            // The palette sends a smaller limit, even to an unpaged
            // list. An action that refuses it disappears from results.
            if def.query.as_ref().is_some_and(|query| query.key() == key) {
                input["limit"] = json!(xlarge_platform::page::PALETTE_LIMIT);
                cases.push((input, true));
            }
            for (input, expect_empty) in cases {
                let (status, answer) = server
                    .post(
                        json!({"surfaceId": "", "action": action, "context": input}),
                        Some(token),
                    )
                    .await;
                let Some(rows) = answer["rows"].as_array().filter(|_| status == 200) else {
                    faults.push(format!("{screen} {action} {input}: {status} {answer}"));
                    continue;
                };
                if rows.is_empty() != expect_empty {
                    faults.push(format!("{screen} {action} {input}: {} rows", rows.len()));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}
