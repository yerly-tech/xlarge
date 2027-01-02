//! What a buyer can do with just one app. No other core modules, even
//! the free ones, unless the app or one of its dependencies needs them.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use xlarge_catalog::apps::{App, catalog};
use xlarge_platform::{context::Ctx, identity::Role, jobs};

use crate::modules;
use crate::walk_helpers::{Fixture, ready_with_modules};

fn app(key: &str) -> &'static App {
    catalog()
        .apps
        .iter()
        .find(|a| a.key == key)
        .expect("a catalog app")
}

struct Shop {
    server: Fixture,
    token: String,
    key: String,
}

impl Shop {
    async fn open(key: &str) -> Self {
        let mut pending = vec![app(key)];
        let mut apps = BTreeSet::new();
        let mut wants = Vec::new();
        while let Some(next) = pending.pop() {
            if apps.insert(&next.key) {
                wants.extend_from_slice(&next.modules);
                pending.extend(next.needs.iter().map(|name| app(name)));
            }
        }
        let enabled = crate::workspace::given(&modules::manifests().expect("manifests"), &wants);
        for module in wants {
            assert!(enabled.contains(&module), "{key} needs {module}");
        }
        let server = ready_with_modules(None, Some(&enabled)).await;
        let token = server.owner().await;
        Self {
            server,
            token,
            key: key.into(),
        }
    }

    fn site(&self) -> axum::Router {
        let tenant = self.server.tenant.clone();
        crate::site::router(crate::http::Api {
            db: self.server.db.clone(),
            files: self.server.files.clone(),
            registry: modules::registry().expect("registry"),
            served: crate::workspaces::Served::One(tenant.clone()),
            turns: crate::workspaces::Turns::default(),
            demo: None,
            sign_up: None,
            client_header: None,
            legal: None,
            site_domain: None,
        })
        .layer(axum::Extension(tenant))
    }

    async fn post(&self, action: &str, context: Value) -> (u16, Value) {
        self.server
            .post(
                json!({"surfaceId":"","action":action,"context":context}),
                Some(&self.token),
            )
            .await
    }

    async fn do_it(&self, action: &str, context: Value) -> Value {
        let (status, answer) = self.post(action, context).await;
        assert_eq!(status, 200, "{} {action} {answer}", self.key);
        answer
    }

    async fn check(&self) -> Vec<String> {
        let server = &self.server;
        let ctx = Ctx::system(&server.db, &server.files, server.tenant.as_str())
            .await
            .expect("job context");
        let menu = self.do_it("shell.describe", json!({})).await;
        let mut screens: BTreeSet<_> = menu["nav"]
            .as_array()
            .expect("menu")
            .iter()
            .map(|item| item["screen"].as_str().expect("a menu screen").to_owned())
            .collect();
        for (name, source) in modules::surfaces() {
            if !name
                .split_once('.')
                .is_some_and(|(module, _)| ctx.workspace_has(module))
            {
                continue;
            }
            let def = xlarge_catalog::SurfaceDef::parse(source).expect("screen definition");
            if def.fills.is_none()
                && def.about.is_none()
                && def.reads.iter().all(|read| read.about.is_none())
            {
                screens.insert(format!("screen:{name}"));
            }
        }
        let mut errors = vec![];
        for screen in &screens {
            let (status, answer) = self.post(screen, json!({})).await;
            if status >= 500 || answer["code"] == "db.unexpected" {
                errors.push(format!("{} {screen} {status} {answer}", self.key));
            }
        }
        let registry = modules::registry().expect("registry");
        let mut count = 0;
        for job in jobs::list(ctx.handle()).await.expect("jobs") {
            if job
                .action
                .split_once('.')
                .is_some_and(|(module, _)| ctx.workspace_has(module))
            {
                count += 1;
                let input = job.input.unwrap_or_else(|| json!({}));
                if let Err(err) = registry.dispatch(&ctx, &job.action, input).await
                    && (err.status >= 500 || err.code == "db.unexpected")
                {
                    errors.push(format!("{} job {} {err}", self.key, job.key));
                }
            }
        }
        eprintln!("{} {} screens {count} jobs", self.key, screens.len());
        errors
    }

    async fn start(key: &str) -> Self {
        let shop = Self::open(key).await;
        let errors = shop.check().await;
        assert!(errors.is_empty(), "{}", errors.join("\n"));
        shop
    }

    async fn owner(&self) -> Ctx {
        Ctx::open(
            &self.server.db,
            &self.server.files,
            self.server.tenant.as_str(),
            &self.token,
        )
        .await
        .expect("owner")
    }

    // After the single-app walk, exercise a neighbouring module whose
    // records survive the end of its grant, in the same database.
    async fn enable(&self, key: &str) {
        let db = &self.server.db;
        let ctx = self.owner().await;
        let handle = db
            .tenant_as_server(&self.server.tenant)
            .await
            .expect("module installation");
        for module in
            crate::workspace::given(&modules::manifests().expect("manifests"), &[key.into()])
        {
            if !ctx.workspace_has(&module) {
                xlarge_platform::entitlement::grant(
                    db,
                    self.server.tenant.as_str(),
                    &module,
                    None,
                    None,
                )
                .await
                .expect("grant");
                modules::enable(&handle, &module).await.expect("install");
            }
        }
    }

    async fn revoke(&self, key: &str) {
        xlarge_platform::entitlement::revoke(&self.server.db, self.server.tenant.as_str(), key)
            .await
            .expect("revoke");
    }

    async fn customer(&self) -> Value {
        self.do_it("partners.create",json!({"name":"Shop","kind":"customer","taxNumber":"1111111114","city":"Ankara","address":"Main"})).await
    }

    async fn paper(&self) -> Value {
        self.do_it(
            "products.create",
            json!({"sku":"PAPER","unit":"PCS","name":"Paper"}),
        )
        .await
    }

    async fn receive(&self) {
        self.do_it(
            "stock.receive",
            json!({"sku":"PAPER","from":"SUPPLIER","to":"STOCK","qty":"5","value":"20"}),
        )
        .await;
    }

    async fn issue(&self, currency: &str) -> Value {
        self.server.sells().await;
        let partner = self.customer().await;
        let draft = self
            .do_it(
                "invoice.create",
                json!({"partner":partner["id"],"currency":currency}),
            )
            .await;
        self.do_it(
            "invoice.add_line",
            json!({
                "id": draft["id"],
                "description": "Service",
                "qty": "1",
                "unitPrice": "10",
                "vatCode": "KDV20"
            }),
        )
        .await;
        let current = self.do_it("invoice.invoice", by_id(&draft)).await;
        let mut input = at(&current);
        if currency == "EUR" {
            input["rate"] = json!("40");
        }
        let issued = self.do_it("invoice.issue", input).await;
        assert_eq!(issued["issued"], true);
        issued
    }
}

async fn visit(site: &axum::Router, path: &str) -> (u16, String) {
    use crate::walk_helpers::{Body, Request, ServiceExt};
    let response = site
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header("host", "acme.sites.test")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("site");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("page");
    (status, String::from_utf8(bytes.to_vec()).expect("html"))
}

fn by_id(row: &Value) -> Value {
    json!({"id":row["id"]})
}
fn at(row: &Value) -> Value {
    json!({"id":row["id"],"version":row["version"]})
}

#[tokio::test]
async fn sales() {
    let s = Shop::start("sales").await;
    let partner = s.customer().await;
    let product = s.paper().await;
    let customer = json!({"partner":partner["id"]});
    let quote = s.do_it("sales.create_quote", customer.clone()).await;
    let line = |row: &Value| json!({"id":row["id"],"product":"PAPER","qty":"2","unitPrice":"10","vatCode":"KDV20"});

    let prepay = s
        .do_it(
            "sales.create_quote",
            json!({"partner":partner["id"],"prepaymentPercent":30}),
        )
        .await;
    s.do_it(
        "sales.add_line",
        json!({
            "id": prepay["id"],
            "description": "Service",
            "qty": "1",
            "unitPrice": "10",
            "vatCode": "KDV20"
        }),
    )
    .await;
    let prepay = s.do_it("sales.quote", by_id(&prepay)).await;
    let (_, error) = s.post("sales.send", at(&prepay)).await;
    assert_eq!(error["code"], "sales.prepayment_unavailable");
    let draft = s.do_it("sales.quote", by_id(&prepay)).await;
    assert_eq!(draft["state"], "draft");
    assert_eq!(draft["sendable"], false);
    s.do_it("sales.add_line", line(&quote)).await;
    let quote = s.do_it("sales.quote", by_id(&quote)).await;
    assert_eq!(quote["lines"][0]["marginKnown"], false);
    s.do_it("sales.send", at(&quote)).await;
    s.do_it(
        "products.update",
        json!({"id":product["id"],"version":product["version"],"invoicePolicy":"delivered"}),
    )
    .await;
    let order = s.do_it("sales.create_order", customer).await;
    s.do_it("sales.add_order_line", line(&order)).await;
    let order = s.do_it("sales.confirm_order", at(&order)).await;
    let item = &order["lines"][0];
    assert_eq!(item["toInvoice"], "0");
    assert_eq!(item["unitPrice"], "10");
    assert_eq!(order["cancellable"], true);
    s.do_it("screen:sales.order", by_id(&order)).await;
    let ctx = s.owner().await;
    let balance = xlarge_platform::account_figures::evaluate_tile(
        &ctx,
        r#"BALANCE("100", "2026-01-01", "2026-12-31")"#,
    )
    .await;
    assert_eq!(balance.expect_err("no ledger").code, "figures.not_wired");
    assert!(
        xlarge_platform::mail_templates::of_kind(&ctx, "quote", None)
            .await
            .expect("templates")
            .is_empty()
    );
    assert!(
        xlarge_platform::mail_templates::fill(&ctx, "missing", "missing")
            .await
            .expect("template")
            .is_none()
    );
    let facts = xlarge_module_sales::accrued::orders(
        &ctx,
        &[order["id"].as_str().expect("order id").to_owned()],
        "2030-01-01",
    )
    .await;
    assert_eq!(
        facts.expect_err("invoice facts unavailable").code,
        "sales.accrual_facts_unavailable"
    );
    let mut edit = at(item);
    edit["vatCode"] = json!("KDV10");
    let changed = s.do_it("sales.update_order_line", edit).await;
    assert_eq!(changed["lines"][0]["vatCode"], "KDV10");
    let cancelled = s.do_it("sales.cancel_order", at(&changed)).await;
    assert_eq!(cancelled["cancelled"], true);
    let product = s.do_it("products.get", by_id(&product)).await;
    s.do_it(
        "products.update",
        json!({"id":product["id"],"version":product["version"],"kind":"service"}),
    )
    .await;
}

#[tokio::test]
async fn purchase() {
    let mut s = Shop::start("purchase").await;
    s.paper().await;
    let supplier = s
        .do_it("partners.create", json!({"name":"Mill","kind":"supplier"}))
        .await;
    let order = s
        .do_it("purchase.create_order", json!({"partner":supplier["id"]}))
        .await;
    let line = s
        .do_it(
            "purchase.add_line",
            json!({
                "id": order["id"],
                "product": "PAPER",
                "qty": "5",
                "unitPrice": "10",
                "vatCode": "KDV20A"
            }),
        )
        .await;
    let current = s.do_it("purchase.order", by_id(&order)).await;
    let manager = s.server.joins(Role::Manager).await;
    s.do_it("purchase.submit", at(&current)).await;
    let owner = std::mem::replace(&mut s.token, manager);
    let inbox = s.do_it("approvals.inbox", json!({})).await;
    for step in inbox["rows"].as_array().expect("inbox") {
        s.do_it(
            "approvals.decide",
            json!({"step":step["id"],"decision":"approved"}),
        )
        .await;
    }
    s.token = owner;
    s.do_it(
        "purchase.receive",
        json!({"id":line["id"],"qty":"5","place":"STOCK"}),
    )
    .await;
    s.enable("accounting").await;
    let ids = [order["id"].as_str().unwrap().to_owned()];
    let cutoff = s.owner().await.today().to_string();
    let before = crate::accrued::purchases(&s.owner().await, &ids, &cutoff)
        .await
        .unwrap();
    assert_eq!(before.total_minor, 5000);
    let chosen = s
        .do_it(
            "accounting.accrual_orders",
            json!({"direction":"purchase","cutoff":cutoff}),
        )
        .await;
    let selection = &chosen["next"]["about"];
    let list = s
        .do_it("accounting.accrual_orders", selection.clone())
        .await;
    assert_eq!(list["rows"][0]["id"], order["id"]);
    s.revoke("purchase").await;
    assert_eq!(s.do_it("accounting.autopost", json!({})).await["bills"], 0);
    assert_eq!(
        crate::accrued::purchases(&s.owner().await, &ids, &cutoff)
            .await
            .unwrap(),
        before
    );
    assert_eq!(
        s.do_it("accounting.accrual_orders", selection.clone())
            .await,
        list
    );
    assert_eq!(
        s.do_it("accounting.accrual_start", json!({})).await["hasPurchase"],
        true
    );
}

#[tokio::test]
async fn stock() {
    let s = Shop::start("stock").await;
    let p = s.paper().await;
    let ctx = s.owner().await;
    for kind in ["purchase", "manufacture", "dropship"] {
        let result = xlarge_module_stock::fulfil::ask(
            &ctx,
            kind,
            p["id"].as_str().expect("product"),
            rust_decimal::Decimal::ONE,
            "missing",
        )
        .await;
        assert!(result.expect("no supplier").is_none());
    }
    s.receive().await;
    let partner = s.customer().await;
    let order = s
        .do_it("sales.create_order", json!({"partner":partner["id"]}))
        .await;
    s.do_it(
        "sales.add_order_line",
        json!({"id":order["id"],"product":"PAPER","qty":"2","unitPrice":"10","vatCode":"KDV20"}),
    )
    .await;
    s.do_it("sales.confirm_order", at(&order)).await;
    let note = s
        .do_it("stock.ship_order", json!({"order":order["id"]}))
        .await;
    assert!(note["id"].is_string());
    s.do_it(
        "stock.set_supply",
        json!({"sku":"PAPER","supply":"purchase"}),
    )
    .await;
    let next = s
        .do_it("sales.create_order", json!({"partner":partner["id"]}))
        .await;
    s.do_it(
        "sales.add_order_line",
        json!({"id":next["id"],"product":"PAPER","qty":"5","unitPrice":"10","vatCode":"KDV20"}),
    )
    .await;
    s.do_it("sales.confirm_order", at(&next)).await;
    let requests = s.do_it("stock.procurements", json!({"state":"open"})).await;
    let request = s.do_it("stock.procurement", by_id(&requests[0])).await;
    assert_eq!(request["state"], "open");
    let (_, refusal) = s.post("stock.fulfil_procurement", by_id(&request)).await;
    assert_eq!(refusal["code"], "stock.procurement_not_taken", "{refusal}");
    assert_eq!(request["open"], false, "fulfilment is unavailable");
    s.enable("purchase").await;
    assert_eq!(
        s.do_it("stock.procurement", by_id(&request)).await["open"],
        true
    );
    s.revoke("purchase").await;
    assert_eq!(
        s.do_it("stock.procurement", by_id(&request)).await["open"],
        false
    );
    let (_, refusal) = s.post("stock.fulfil_procurement", by_id(&request)).await;
    assert_eq!(refusal["code"], "stock.procurement_not_taken");
    use xlarge_module_stock::fulfil::Fulfil;
    for (module, kind) in [("purchase", "dropship"), ("manufacturing", "manufacture")] {
        s.enable(module).await;
        assert!(crate::fulfil_port::HOST.available(&s.owner().await, kind));
        s.revoke(module).await;
        assert!(!crate::fulfil_port::HOST.available(&s.owner().await, kind));
    }
    let platform = s.server.db.platform().await.expect("platform");
    xlarge_platform::entitlement::mark_read_only(
        &platform,
        s.server.tenant.as_str(),
        &["stock".into()],
    )
    .await
    .expect("read only");
    let shipped = s.do_it("sales.order", by_id(&order)).await;
    assert_eq!(shipped["cancellable"], false);
    assert_eq!(shipped["lines"][0]["marginKnown"], true);
    s.revoke("stock").await;
    let kept = s.do_it("sales.order", by_id(&order)).await;
    assert_eq!(kept["lines"], shipped["lines"]);
    assert_eq!(kept["cancellable"], false);
    let (_, refusal) = s.post("sales.cancel_order", at(&shipped)).await;
    assert_eq!(refusal["code"], "stock.order_has_shipped");
}

#[tokio::test]
async fn invoice() {
    let s = Shop::start("invoice").await;
    let issued = s.issue("EUR").await;
    let ctx = s.owner().await;
    assert!(
        xlarge_module_invoice::purchases::sent_back(&ctx)
            .await
            .expect("returns")
            .is_empty()
    );
    assert!(
        xlarge_module_invoice::intercompany::on_cancelled(&ctx, "missing")
            .await
            .expect("no bill")
            .is_none()
    );
    let handle = s.server.db.tenant(&s.server.tenant).await.expect("handle");
    xlarge_platform::identity::add_company(
        &handle,
        ctx.principal().session.as_deref(),
        ctx.actor(),
        &["the".into()],
        Some("the"),
        "south",
        "South",
    )
    .await
    .expect("buyer");
    let id = xlarge_platform::identity::company_of(&handle, "south")
        .await
        .expect("buyer")
        .partner
        .expect("buyer partner");
    let partner = s.do_it("partners.get", json!({"id":id})).await;
    s.do_it(
        "partners.update",
        json!({
            "id": id,
            "version": partner["version"],
            "taxNumber": "2222222224",
            "city": "Ankara",
            "address": "Main"
        }),
    )
    .await;
    let draft = s.do_it("invoice.create", json!({"partner":id})).await;
    s.do_it(
        "invoice.add_line",
        json!({
            "id": draft["id"],
            "description": "Service",
            "qty": "1",
            "unitPrice": "10",
            "vatCode": "KDV20"
        }),
    )
    .await;
    let current = s.do_it("invoice.invoice", by_id(&draft)).await;
    let (_, error) = s.post("invoice.issue", at(&current)).await;
    assert_eq!(error["code"], "invoice.intercompany_unwired", "{error}");
    s.enable("purchase").await;
    s.revoke("purchase").await;
    let (_, refused) = s.post("invoice.issue", at(&current)).await;
    assert_eq!(refused["code"], "invoice.intercompany_unwired");
    assert_eq!(refused["params"]["module"], "purchase");
    s.do_it("screen:invoice.invoice", by_id(&issued)).await;
    let page = s.do_it("invoice.sheet", by_id(&issued)).await;
    assert!(page["qr"].is_null());
    s.do_it(
        "invoice.credit_note",
        json!({"id":issued["id"],"lines":[{"position":1,"net":"2"}]}),
    )
    .await;
    s.do_it(
        "invoice.product_margins",
        json!({"start":"2020-01-01","end":"2099-12-31"}),
    )
    .await;
}

async fn enable_transfer(s: &Shop) {
    s.do_it(
        "bank.add_account",
        json!({
            "name": "Main",
            "bank": "Bank",
            "iban": "TR420001000000000000000001",
            "ledgerAccount": "102"
        }),
    )
    .await;
    s.do_it(
        "payment.save",
        json!({
            "kind": "transfer",
            "enabled": true,
            "currency": "TRY",
            "iban": "TR420001000000000000000001",
            "version": 0
        }),
    )
    .await;
}

#[tokio::test]
async fn payment() {
    let s = Shop::start("payment").await;
    use xlarge_module_payment::port::Door;
    let ctx = s.owner().await;
    let code = crate::pay_port::ProcessDoor
        .cart_has_code(&ctx, "missing")
        .await;
    assert_eq!(code.expect_err("no shop").code, "payment.not_wired");
    let invoice = s.issue("TRY").await;
    enable_transfer(&s).await;
    let link = s
        .do_it(
            "payment.open_link",
            json!({"provider":"transfer","documentKind":"invoice","documentId":invoice["id"]}),
        )
        .await;
    let paid = s.do_it("payment.confirm", by_id(&link)).await;
    assert_eq!(paid["state"], "done");
}

#[tokio::test]
async fn pos() {
    let s = Shop::start("pos").await;
    let paper = s.paper().await;
    let id = format!("product:{}", paper["id"].as_str().expect("id"));
    s.do_it(
        "sales.set_price",
        json!({"id":id,"price":"10","vat":"KDV20"}),
    )
    .await;
    s.receive().await;
    let till = s
        .do_it("pos.add_till", json!({"name":"Counter","shelf":"STOCK"}))
        .await;
    s.do_it(
        "pos.open_session",
        json!({"till":till["id"],"openingCash":"0"}),
    )
    .await;
    let sale = s.do_it("pos.open_sale", json!({"till":till["id"]})).await;
    let sale = s
        .do_it(
            "pos.add_line",
            json!({"id":sale["id"],"version":sale["version"],"product":"PAPER","qty":"1"}),
        )
        .await;
    s.do_it(
        "pos.complete",
        json!({"id":sale["id"],"version":sale["version"],"cash":"12"}),
    )
    .await;
}

#[tokio::test]
async fn crm() {
    let s = Shop::start("crm").await;
    let campaign = s
        .do_it(
            "campaigns.create",
            json!({
                "title": "News",
                "subject": "Store",
                "body": "Shop",
                "cost": "100",
                "purpose": "Product news",
                "retentionUntil": "2030-01-01T00:00"
            }),
        )
        .await;
    let (_, answer) = s
        .post(
            "campaigns.attribute",
            json!({"id":campaign["id"],"kind":"order","ref":"missing"}),
        )
        .await;
    assert_eq!(answer["code"], "campaigns.no_such_record");
    let partner = s.customer().await;
    let lead = s
        .do_it(
            "crm.create",
            json!({"title":"Paper","company":"Mill","contact":"Ada"}),
        )
        .await;
    s.do_it("screen:crm.lead", by_id(&lead)).await;
    s.do_it(
        "campaigns.attribute",
        json!({"id":campaign["id"],"kind":"lead","ref":lead["id"]}),
    )
    .await;
    let deal = s
        .do_it(
            "crm.open_deal",
            json!({"title":"Paper order","partner":partner["id"],"amount":"100"}),
        )
        .await;
    s.do_it("crm.deals", json!({})).await;
    let card = s.do_it("screen:crm.deal", by_id(&deal)).await;
    let controls = card[1]["updateComponents"]["components"]
        .as_array()
        .expect("controls");
    if let Some(button) = controls
        .iter()
        .find(|control| control["id"] == "schedule_meeting")
    {
        let path = button["when"]["@path"]
            .as_str()
            .expect("meeting visibility");
        assert_eq!(
            card[2]["updateDataModel"]["value"].pointer(path),
            Some(&json!(false))
        );
    }
    s.do_it("crm.win_deal", at(&deal)).await;
    s.enable("sales").await;
    let order = s
        .do_it("sales.create_order", json!({"partner":partner["id"]}))
        .await;
    s.do_it(
        "sales.add_order_line",
        json!({
            "id": order["id"],
            "description": "Paper",
            "qty": "1",
            "unitPrice": "10",
            "vatCode": "KDV20"
        }),
    )
    .await;
    let link = json!({"id":campaign["id"],"kind":"order","ref":order["id"]});
    let linked = s.do_it("campaigns.attribute", link.clone()).await;
    assert_eq!(linked["value"], "10.00");
    assert_eq!(linked["brought"], 2);
    s.revoke("sales").await;
    s.revoke("crm").await;
    let current = s.do_it("campaigns.get", by_id(&campaign)).await;
    let (_, refusal) = s.post("campaigns.attribute", link).await;
    assert_eq!(current["value"], linked["value"]);
    assert_eq!(current["brought"], linked["brought"]);
    assert_eq!(refusal["code"], "campaigns.no_such_record");
}

#[tokio::test]
async fn helpdesk() {
    let s = Shop::start("helpdesk").await;
    let sms = crate::sms_port::send(
        s.owner().await,
        xlarge_platform::sms::Message {
            to: String::new(),
            body: "Ticket opened".into(),
        },
    )
    .await;
    assert_eq!(
        sms.expect_err("no gateway").code,
        "automation.sms_not_configured"
    );
    s.enable("communication").await;
    s.do_it("communication.sms_settings", json!({})).await;
    s.revoke("communication").await;
    let sms = crate::sms_port::send(
        s.owner().await,
        xlarge_platform::sms::Message {
            to: String::new(),
            body: "Ticket".into(),
        },
    )
    .await;
    assert_eq!(sms.unwrap_err().code, "automation.sms_not_configured");
    let partner = s.customer().await;
    let ticket = s
        .do_it(
            "helpdesk.create",
            json!({"partner":partner["id"],"title":"Broken seal","body":"It leaks"}),
        )
        .await;
    s.do_it(
        "helpdesk.reply",
        json!({"id":ticket["id"],"body":"We will replace it"}),
    )
    .await;
    s.do_it("screen:helpdesk.ticket", by_id(&ticket)).await;
}

#[tokio::test]
async fn service() {
    let s = Shop::start("service").await;
    let jobs = s
        .do_it("work_orders.of_card", json!({"id":"missing"}))
        .await;
    assert_eq!(jobs["items"], json!([]));
    let partner = s.customer().await;
    s.paper().await;
    let order = s
        .do_it(
            "repair.open",
            json!({"product":"PAPER","partner":partner["id"],"description":"Rebind"}),
        )
        .await;
    let confirmed = s.do_it("repair.confirm", at(&order)).await;
    let started = s.do_it("repair.start", at(&confirmed)).await;
    let labour = s
        .do_it(
            "repair.add_labour",
            json!({
                "id": order["id"],
                "version": started["version"],
                "description": "Binding",
                "hours": "1",
                "rate": "30",
                "vat": "KDV20"
            }),
        )
        .await;
    let done = s.do_it("repair.repair", at(&labour)).await;
    assert_eq!(done["state"], "repaired");
    s.do_it("screen:repair.order", by_id(&order)).await;
}

#[tokio::test]
async fn appointment() {
    let s = Shop::start("appointment").await;
    let partner = s.customer().await;
    let kind = s
        .do_it(
            "appointment.create_type",
            json!({
                "name": "Visit",
                "minutes": "30",
                "weekdays": "1-7",
                "opens": "09:00",
                "closes": "10:00"
            }),
        )
        .await;
    let visit = s
        .do_it(
            "appointment.create",
            json!({"kind":kind["id"],"partner":partner["id"],"startsAt":"2030-03-01T09:00"}),
        )
        .await;
    s.do_it("appointment.cancel", at(&visit)).await;
}

#[tokio::test]
async fn website() {
    let s = Shop::start("website").await;
    s.paper().await;
    let item = s
        .do_it(
            "website.create_listing",
            json!({"sku":"PAPER","slug":"paper","priceKurus":1000}),
        )
        .await;
    s.do_it(
        "website.update_listing",
        json!({"id":item["id"],"version":item["version"],"published":true}),
    )
    .await;
    let ctx = Ctx::stranger(&s.server.db, &s.server.files, s.server.tenant.as_str())
        .await
        .expect("visitor");
    let handle = ctx.handle();
    let site = s.site();
    for path in ["/shop", "/shop/paper", "/shop/cart"] {
        assert_eq!(visit(&site, path).await.0, 200, "{path}");
    }
    let listed = xlarge_module_website::shop::offering(handle, "paper")
        .await
        .expect("open shop")
        .expect("published");
    assert_eq!(listed.price_kurus, Some(1000));
    use xlarge_module_website::cart;
    let cart = cart::for_visitor(handle, &xlarge_platform::ids::new_id(), handle.now())
        .await
        .expect("visitor");
    cart::add(handle, &cart, &listed.id, 2, handle.now())
        .await
        .expect("add two");
    let view = cart::preview(&ctx, &cart, "TRY").await.expect("cart");
    assert_eq!(view.total_kurus, 2000);
    let html = cart::html("default", "en", &view, None, None);
    let refusal = cart::set_code(&ctx, &cart, "SAVE", 2, handle.now())
        .await
        .expect_err("no loyalty");
    // An earlier checkout may still have a payment reference.
    let owner = s.owner().await;
    owner
        .handle()
        .conn()
        .query("UPDATE type::record('shop_cart', $id) SET payment = 'earlier', version += 1")
        .bind(("id", cart))
        .await
        .expect("cart")
        .check()
        .expect("pending");
    let pending = cart::finish_paid(&owner).await;
    let late = cart::settle(&owner, &view.id).await;
    assert_eq!(
        late.expect_err("no payment").code,
        "website.cart.no_payment"
    );
    assert_eq!(pending.expect("await payment"), 0);
    assert_eq!(refusal.code, "website.coupon.unavailable");
    assert!(!html.contains(r#"name="coupon""#));
    assert!(!html.contains(r#"name="provider""#));
}

#[tokio::test]
async fn hr() {
    let s = Shop::start("hr").await;
    let person = s.do_it("employees.create", json!({"name":"Ada"})).await;
    s.do_it(
        "personnel.update",
        json!({"id":person["id"],"version":0,"notes":"Part time"}),
    )
    .await;
    s.do_it(
        "attendance.add_shift",
        json!({"name":"Day","starts":"08:00","ends":"16:00"}),
    )
    .await;
    s.do_it("teams.create", json!({"name":"Support"})).await;
    s.do_it(
        "recruitment.create_opening",
        json!({"title":"Technician","sought":1}),
    )
    .await;
    s.do_it(
        "trainings.create",
        json!({"code":"SAFE","title":"Workshop safety","kind":"internal","validityMonths":12}),
    )
    .await;
    s.do_it(
        "okr.create",
        json!({"title":"Faster delivery","period":"2030"}),
    )
    .await;
    s.do_it(
        "feedback.create_survey",
        json!({
            "title": "Autumn",
            "questions": "scale: How was induction?",
            "opensOn": "2026-01-01",
            "closesOn": "2099-12-31"
        }),
    )
    .await;
    s.do_it("payroll.create_run", json!({"month":"2026-03"}))
        .await;
}

#[tokio::test]
async fn accounting() {
    let s = Shop::start("accounting").await;
    let wizard = s.do_it("accounting.accrual_start", json!({})).await;
    assert_eq!(wizard["hasPurchase"], false);
    let posted = s.do_it("accounting.autopost", json!({})).await;
    assert_eq!(posted["bills"], 0);
    let partner = s.customer().await;
    let order = s
        .do_it("sales.create_order", json!({"partner":partner["id"]}))
        .await;
    s.do_it(
        "sales.add_order_line",
        json!({
            "id": order["id"],
            "description": "Service",
            "qty": "2",
            "unitPrice": "10",
            "vatCode": "KDV20"
        }),
    )
    .await;
    s.do_it("sales.confirm_order", at(&order)).await;
    for direction in ["purchase", "sale"] {
        let chosen = s
            .do_it("accounting.accrual_orders", json!({"direction":direction}))
            .await;
        let list = s
            .do_it("accounting.accrual_orders", chosen["next"]["about"].clone())
            .await;
        assert_eq!(list["rows"], json!([]));
    }
}

#[tokio::test]
async fn calendar() {
    let s = Shop::start("calendar").await;
    let ctx = s.owner().await;
    assert!(
        xlarge_module_company_events::quiz::sheet(&ctx, "none")
            .await
            .expect("no training")
            .is_none()
    );
    let event = s
        .do_it(
            "company_events.create",
            json!({
                "title": "Open day",
                "startsAt": "2030-01-01T09:00",
                "endsAt": "2030-01-01T17:00",
                "place": "Hall"
            }),
        )
        .await;
    let kind = s
        .do_it(
            "company_events.add_booth",
            json!({"id":event["id"],"name":"Stand","priceKurus":1000,"count":1}),
        )
        .await;
    let booth = s
        .do_it(
            "company_events.add_booth_spot",
            json!({"id":event["id"],"boothType":kind["id"],"name":"A"}),
        )
        .await;
    use xlarge_module_company_events::booths;
    let id = event["id"].as_str().expect("event");
    let booking = booths::claim(
        ctx.handle(),
        booth["id"].as_str().expect("booth"),
        "Shop",
        "shop@example.com",
    )
    .await
    .expect("hold");
    ctx.handle()
        .guarded("UPDATE type::record('event_booth_booking', $id) SET payment = 'earlier';")
        .bind("id", booking.id)
        .run()
        .await
        .expect("earlier payment");
    let freed = booths::release_before(&ctx, ctx.now() + chrono::Duration::hours(1))
        .await
        .expect("hold");
    assert_eq!(freed, 0, "payment needs checking before release");

    s.enable("website").await;
    for (name, price) in [("Guest", 0), ("Paid", 1500)] {
        s.do_it(
            "company_events.create_ticket",
            json!({"event": id, "name": name, "priceKurus": price, "seatLimit": 2}),
        )
        .await;
    }
    let site = s.site();
    let (status, html) = visit(&site, &format!("/events/{id}")).await;
    assert_eq!(status, 200);
    assert!(html.contains("Guest"));
    let another = s
        .do_it(
            "company_events.add_booth",
            json!({"id":id,"name":"Large","priceKurus":2000,"count":1}),
        )
        .await;
    s.do_it(
        "company_events.add_booth_spot",
        json!({"id":id,"boothType":another["id"],"name":"B"}),
    )
    .await;
    let path = format!("/events/{id}/booths");
    let (status, booth_html) = visit(&site, &path).await;
    assert_eq!(status, 200);
    assert_eq!(
        (
            booth_html.contains(r#"name="provider""#),
            html.contains(r#"name="provider""#)
        ),
        (false, false),
        "paid booths and tickets require Payment"
    );
    s.enable("payment").await;
    let (_, before) = visit(&site, &format!("/events/{id}")).await;
    assert!(!before.contains(r#"name="provider""#));
    enable_transfer(&s).await;
    let (_, booths) = visit(&site, &path).await;
    assert!(!booths.contains(r#"name="provider""#));
    assert!(booths.contains("This workspace cannot take a payment."));
    let (_, tickets) = visit(&site, &format!("/events/{id}")).await;
    assert!(!tickets.contains(r#"name="provider""#));
    assert!(tickets.contains("This workspace is not taking payment."));
    s.revoke("payment").await;
    for page in [&path[..], &format!("/events/{id}")] {
        let (status, html) = visit(&site, page).await;
        assert_eq!(status, 200);
        assert!(!html.contains(r#"name="provider""#));
    }
    let owner = s.owner().await;
    let free = xlarge_module_website::tickets::load(&owner, id)
        .await
        .unwrap()
        .unwrap()
        .offers
        .into_iter()
        .find(|kind| kind.price_kurus == 0)
        .unwrap();
    let pass = xlarge_module_website::tickets::sign_up(
        &owner,
        id,
        xlarge_module_website::tickets::SignUp {
            ticket: free.id,
            name: "Ada".into(),
            email: "ada@example.com".into(),
        },
    )
    .await
    .unwrap()
    .ticket_href
    .unwrap();
    assert_eq!(visit(&site, &pass).await.0, 200);
    s.revoke("company_events").await;
    assert_eq!(visit(&site, &pass).await.0, 200);
    for page in [
        &path[..],
        "/events",
        &format!("/events/{id}/exhibitors"),
        &format!("/events/{id}"),
    ] {
        assert_eq!(visit(&site, page).await.0, 404, "{page}");
    }
}

#[tokio::test]
async fn dealers() {
    let s = Shop::start("dealers").await;
    let ctx = s.owner().await;
    assert!(
        xlarge_module_dealers::leads::read(&ctx, "missing")
            .await
            .expect("lead")
            .is_none()
    );
    assert!(
        xlarge_module_dealers::leads::open_among(&ctx, &["missing".into()])
            .await
            .expect("leads")
            .is_empty()
    );
}

#[tokio::test]
async fn content() {
    let s = Shop::start("content").await;
    for (kind, body) in [
        ("quote", "{quote.code}"),
        ("partner", "{partner.name}"),
        ("invoice", "{invoice.number}"),
        ("order", "{order.code}"),
        ("person", "{person.name}"),
    ] {
        let text = s
            .do_it(
                "content_templates.write",
                json!({"title":kind,"kind":kind,"body":body,"language":"en"}),
            )
            .await;
        let answer = s
            .do_it(
                "content_templates.fill",
                json!({"text":text["id"],"about":"missing"}),
            )
            .await;
        assert_eq!(answer["text"], body);
    }
}

#[tokio::test]
async fn documents_without_sales() {
    // Documents is in the catalog core and has no app of its own.
    let enabled = crate::workspace::given(
        &modules::manifests().expect("manifests"),
        &["documents".to_owned()],
    );
    let server = ready_with_modules(None, Some(&enabled)).await;
    let token = server.owner().await;
    let s = Shop {
        server,
        token,
        key: "documents".into(),
    };
    let (_, answer) = s
        .post("documents.print_order", json!({"order":"missing"}))
        .await;
    assert_eq!(answer["code"], "documents.print_order_missing");
}

#[tokio::test]
async fn project() {
    let s = Shop::start("project").await;
    let (_, answer) = s
        .post("project.arm_sale_line", json!({"line":"missing"}))
        .await;
    assert_eq!(answer["code"], "project.no_sales");
}

#[tokio::test]
async fn manufacturing() {
    let s = Shop::start("manufacturing").await;
    let ctx = s.owner().await;
    let rate =
        xlarge_module_manufacturing::published::person_hour_cost(&ctx, "missing", "2026-01-01")
            .await;
    assert_eq!(rate.expect("unknown labour cost"), None);
    s.paper().await;
    s.do_it(
        "products.create",
        json!({"sku":"BOX","name":"Box","unit":"PCS"}),
    )
    .await;
    let centre = s
        .do_it(
            "manufacturing.add_centre",
            json!({"code":"PRESS","name":"Press","rate":"100","minutesADay":60}),
        )
        .await;
    let bill = s
        .do_it(
            "manufacturing.add_bill",
            json!({"product":"BOX","name":"Box","yields":"1"}),
        )
        .await;
    let bill = s
        .do_it(
            "manufacturing.add_part",
            json!({"id":bill["id"],"version":bill["version"],"product":"PAPER","qty":"1"}),
        )
        .await;
    s.do_it(
        "manufacturing.add_step",
        json!({
            "id": bill["id"],
            "version": bill["version"],
            "name": "Cut",
            "centre": "PRESS",
            "minutes": "10"
        }),
    )
    .await;
    let order = s
        .do_it(
            "manufacturing.make",
            json!({"bill":bill["id"],"qty":"1","plannedOn":ctx.today().to_string()}),
        )
        .await;
    s.do_it("manufacturing.confirm", at(&order)).await;
    assert_eq!(
        s.do_it("manufacturing.load", json!({})).await[0]["capacity"],
        60
    );
    s.enable("attendance").await;
    let spans = (1..=7)
        .map(|weekday| json!({"weekday":weekday,"hourFrom":"08:00","hourTo":"10:00"}))
        .collect::<Vec<_>>();
    s.do_it(
        "attendance.save_calendar",
        json!({"name":"Morning","centre":centre["id"],"spans":spans}),
    )
    .await;
    assert_eq!(
        s.do_it("manufacturing.load", json!({})).await[0]["capacity"],
        120
    );
    s.revoke("attendance").await;
    assert_eq!(
        s.do_it("manufacturing.load", json!({})).await[0]["capacity"],
        60
    );
}

#[tokio::test]
async fn other_apps() {
    let mut errors = Vec::new();
    for item in &catalog().apps {
        if item.edition == "community"
            && !matches!(
                item.key.as_str(),
                "sales"
                    | "purchase"
                    | "stock"
                    | "invoice"
                    | "payment"
                    | "pos"
                    | "crm"
                    | "service"
                    | "appointment"
                    | "helpdesk"
                    | "hr"
                    | "website"
                    | "accounting"
                    | "calendar"
                    | "dealers"
                    | "content"
                    | "project"
                    | "manufacturing"
            )
        {
            errors.extend(Shop::open(&item.key).await.check().await);
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[tokio::test]
async fn shipments_still_count_for_invoicing_and_accrual() {
    let s = Shop::open("accounting").await;
    s.enable("stock").await;
    s.server.sells().await;
    let p = s.paper().await;
    s.do_it(
        "products.update",
        json!({"id":p["id"],"version":p["version"],"invoicePolicy":"delivered"}),
    )
    .await;
    s.receive().await;
    let partner = s.customer().await;
    let order = s
        .do_it("sales.create_order", json!({"partner":partner["id"]}))
        .await;
    s.do_it(
        "sales.add_order_line",
        json!({"id":order["id"],"product":"PAPER","qty":"2","unitPrice":"10","vatCode":"KDV20"}),
    )
    .await;
    s.do_it("sales.confirm_order", at(&order)).await;
    s.do_it("stock.ship_order", json!({"order":order["id"]}))
        .await;
    let before = s.do_it("sales.order", by_id(&order)).await;
    assert_eq!(before["lines"][0]["toInvoice"], "2");
    let ids = [order["id"].as_str().unwrap().to_owned()];
    let ctx = s.owner().await;
    let day = ctx.today().to_string();
    let preview = crate::accrued::sales(&ctx, &ids, &day).await.unwrap();
    assert_eq!(preview.total_minor, 2000);
    s.revoke("stock").await;
    let after = s.do_it("sales.order", by_id(&order)).await;
    assert_eq!(
        after["lines"][0]["toInvoice"],
        before["lines"][0]["toInvoice"]
    );
    assert_eq!(
        crate::accrued::sales(&s.owner().await, &ids, &day)
            .await
            .unwrap(),
        preview
    );
    let draft = s
        .do_it("invoice.from_order", json!({"salesOrder":order["id"]}))
        .await;
    let invoice = s.do_it("invoice.invoice", by_id(&draft)).await;
    assert_eq!(invoice["lines"][0]["qty"], "2");
    s.do_it("invoice.issue", at(&invoice)).await;
    let issued = crate::accrued::sales(&s.owner().await, &ids, &day)
        .await
        .unwrap();
    assert_eq!(issued.total_minor, 0);
    s.revoke("invoice").await;
    assert_eq!(
        crate::accrued::sales(&s.owner().await, &ids, &day)
            .await
            .unwrap(),
        issued
    );
}

#[tokio::test]
async fn labour_cost_keeps_the_rate_for_its_day() {
    use xlarge_module_manufacturing::published::person_hour_cost;
    let s = Shop::open("hr").await;
    let staff = s.do_it("employees.create", json!({"name":"Ada"})).await;
    let id = staff["id"].as_str().unwrap();
    for (day, cost) in [("2026-01-01", 15050), ("2026-06-01", 18000)] {
        s.do_it(
            "employees.set_hour_cost",
            json!({"employee":id,"kurus":cost,"validFrom":day}),
        )
        .await;
    }
    let before = person_hour_cost(&s.owner().await, id, "2026-04-01")
        .await
        .unwrap();
    assert_eq!(before, Some(15050));
    s.revoke("employees").await;
    assert_eq!(
        person_hour_cost(&s.owner().await, id, "2026-04-01")
            .await
            .unwrap(),
        before
    );
}

#[tokio::test]
async fn prepayment_requires_payment_at_send_and_acceptance() {
    let s = Shop::open("payment").await;
    let partner = s.customer().await;
    let quote = s
        .do_it(
            "sales.create_quote",
            json!({"partner":partner["id"],"prepaymentPercent":30}),
        )
        .await;
    s.do_it("sales.add_line", json!({"id":quote["id"],"description":"Paper","qty":"1","unitPrice":"20","vatCode":"KDV20"})).await;
    let draft = s.do_it("sales.quote", by_id(&quote)).await;
    assert_eq!(draft["sendable"], true);
    s.revoke("payment").await;
    let (_, refusal) = s.post("sales.send", at(&draft)).await;
    assert_eq!(refusal["code"], "sales.prepayment_unavailable");
    assert_eq!(
        s.do_it("sales.quote", by_id(&draft)).await["state"],
        "draft"
    );
    s.enable("payment").await;
    let sent = s.do_it("sales.send", at(&draft)).await;
    s.revoke("payment").await;
    let (_, error) = s.post("sales.accept", at(&sent)).await;
    assert_eq!(error["code"], "sales.prepayment_unavailable");
    let unchanged = s.do_it("sales.quote", by_id(&sent)).await;
    assert_eq!(unchanged["state"], "sent");
    assert_eq!(unchanged["acceptable"], false);
    s.enable("payment").await;
    let pending = s.do_it("sales.accept", at(&sent)).await;
    assert_eq!(pending["paymentPending"], true);
    assert_eq!(pending["canRetryPayment"], true);
    s.revoke("payment").await;
    let kept = s.do_it("sales.quote", by_id(&sent)).await;
    assert_eq!(kept["paymentPending"], true);
    assert_eq!(kept["canRetryPayment"], false);
    let (_, refusal) = s.post("sales.accept", at(&kept)).await;
    assert_eq!(refusal["code"], "sales.prepayment_unavailable");
}

#[tokio::test]
async fn paid_cart_spends_the_kept_code_once_at_the_frozen_amount() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (server, owner) = selling().await;
    a_code(&server, &owner).await;
    provider(
        &server,
        &owner,
        json!({"kind":"iyzico","apiKey":"key","secret":"secret"}),
    )
    .await;
    let ctx = machine(&server).await;
    let front = shop_front(&ctx).await;
    let id = a_cart(&ctx, &front, Some("WELCOME10")).await;
    let pending = cart::pay(&ctx, &id, paying("iyzico")).await.unwrap();
    assert_eq!(pending.state, "pending");
    let frozen = cart::preview(&ctx, &id, "TRY").await.unwrap();
    assert!(frozen.discount_kurus > 0);
    xlarge_platform::entitlement::revoke(&server.db, "acme", "loyalty")
        .await
        .unwrap();
    ctx.handle()
        .conn()
        .query("UPDATE payment_transaction SET state = 'done', version += 1")
        .await
        .unwrap()
        .check()
        .unwrap();
    let off = machine(&server).await;
    assert_eq!(cart::finish_paid(&off).await.unwrap(), 1);
    assert_eq!(cart::finish_paid(&off).await.unwrap(), 0);
    let order = cart::settle(&off, &id).await.unwrap();
    assert_eq!(order.total_kurus, frozen.total_kurus);
    assert_eq!(order.discount_kurus, frozen.discount_kurus);
    assert_eq!(
        rows(&server, "SELECT amount_kurus FROM loyalty_history").await,
        vec![json!({"amount_kurus":frozen.discount_kurus})]
    );
    assert_eq!(
        rows(
            &server,
            "SELECT code FROM loyalty_code WHERE used_on != NONE"
        )
        .await
        .len(),
        1
    );
}

#[tokio::test]
async fn an_unpaid_cart_can_clear_an_unavailable_code() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (server, owner) = selling().await;
    a_code(&server, &owner).await;
    let ctx = machine(&server).await;
    let front = shop_front(&ctx).await;
    let id = a_cart(&ctx, &front, Some("WELCOME10")).await;
    provider(
        &server,
        &owner,
        json!({"kind":"iyzico","apiKey":"key","secret":"secret"}),
    )
    .await;
    let retry = a_cart(&ctx, &front, Some("WELCOME10")).await;
    cart::pay(&ctx, &retry, paying("iyzico")).await.unwrap();
    assert!(
        cart::preview(&ctx, &id, "TRY")
            .await
            .unwrap()
            .discount_kurus
            > 0
    );
    xlarge_platform::entitlement::revoke(&server.db, "acme", "loyalty")
        .await
        .unwrap();
    let off = machine(&server).await;
    assert!(
        cart::set_code(&off, &retry, "", 2, off.now())
            .await
            .is_err()
    );
    ctx.handle()
        .conn()
        .query("UPDATE payment_transaction SET state = 'failed', version += 1")
        .await
        .unwrap()
        .check()
        .unwrap();
    let failed = cart::preview(&off, &retry, "TRY").await.unwrap();
    assert_eq!(
        failed.coupon_notice.as_deref(),
        Some("website.coupon.unavailable")
    );
    cart::set_code(&off, &retry, "", 2, off.now())
        .await
        .unwrap();
    assert!(!cart::has_code(off.handle(), &retry).await.unwrap());
    assert!(
        cart::pay(&off, &retry, paying("demo"))
            .await
            .unwrap()
            .order
            .is_some()
    );
    let mut page = cart::preview(&off, &id, "TRY").await.unwrap();
    assert_eq!(page.discount_kurus, 0);
    assert_eq!(
        page.coupon_notice.as_deref(),
        Some("website.coupon.unavailable")
    );
    assert!(!page.can_redeem);
    assert!(cart::html("plain", "en", &page, None, None).contains(r#"name="coupon" value="""#));
    page.step = Some("review".into());
    assert!(cart::html("plain", "en", &page, None, None).contains(r#"name="coupon" value="""#));
    assert!(
        cart::set_code(&off, &id, "WELCOME10", 2, off.now())
            .await
            .is_err()
    );
    cart::set_code(&off, &id, "", 2, off.now()).await.unwrap();
    assert!(!cart::has_code(off.handle(), &id).await.unwrap());
    assert!(
        cart::pay(&off, &id, paying("demo"))
            .await
            .unwrap()
            .order
            .is_some()
    );
}

#[tokio::test]
async fn a_deal_keeps_its_meetings_but_cannot_schedule_another() {
    let s = Shop::open("crm").await;
    s.enable("meetings").await;
    let partner = s.customer().await;
    let deal = s
        .do_it(
            "crm.open_deal",
            json!({"title":"Paper","partner":partner["id"],"amount":"10"}),
        )
        .await;
    let input = json!({"deal":deal["id"],"title":"Visit","startsAt":"2030-03-10T09:30","endsAt":"2030-03-10T11:00"});
    s.do_it("crm.schedule_meeting", input.clone()).await;
    let before = s.do_it("crm.deal", by_id(&deal)).await;
    assert_eq!(before["meetings"][0]["title"], "Visit");
    s.revoke("meetings").await;
    let after = s.do_it("crm.deal", by_id(&deal)).await;
    assert_eq!(after["meetings"], before["meetings"]);
    assert_eq!(after["nextMeeting"], before["nextMeeting"]);
    assert_eq!(after["canSchedule"], false);
    assert_eq!(
        s.post("crm.schedule_meeting", input).await.1["code"],
        "crm.no_meetings"
    );
}

#[tokio::test]
async fn a_tile_keeps_the_posted_ledger_figure() {
    use xlarge_platform::account_figures::evaluate_tile;
    let s = Shop::open("accounting").await;
    s.issue("TRY").await;
    s.do_it("accounting.post", json!({})).await;
    let day = s.owner().await.today().to_string();
    let formula = format!(r#"DEBIT("120", "{day}", "{day}")"#);
    let before = evaluate_tile(&s.owner().await, &formula).await.unwrap();
    assert_eq!(before, 1200);
    s.revoke("accounting").await;
    assert_eq!(
        evaluate_tile(&s.owner().await, &formula).await.unwrap(),
        before
    );
}

#[tokio::test]
async fn template_fields_keep_their_source_records() {
    let s = Shop::open("content").await;
    s.enable("sales").await;
    s.enable("employees").await;
    let customer = s.customer().await;
    let order = s
        .do_it("sales.create_order", json!({"partner":customer["id"]}))
        .await;
    let quote = s
        .do_it("sales.create_quote", json!({"partner":customer["id"]}))
        .await;
    let staff = s.do_it("employees.create", json!({"name":"Ada"})).await;
    s.enable("invoice").await;
    s.server.sells().await;
    let draft = s
        .do_it("invoice.create", json!({"partner":customer["id"]}))
        .await;
    s.do_it("invoice.add_line",json!({"id":draft["id"],"description":"Service","qty":"1","unitPrice":"10","vatCode":"KDV20"})).await;
    let invoice = s.do_it("invoice.invoice", by_id(&draft)).await;
    let invoice = s.do_it("invoice.issue", at(&invoice)).await;
    let mut checks = vec![];
    for (kind, record, field) in [
        ("partner", customer, "name"),
        ("quote", quote, "code"),
        ("order", order, "code"),
        ("person", staff, "name"),
        ("invoice", invoice, "number"),
    ] {
        let body = format!("{{{kind}.{field}}}");
        let text = s
            .do_it(
                "content_templates.write",
                json!({"title":kind,"kind":kind,"body":body,"language":"en"}),
            )
            .await;
        let input = json!({"text":text["id"],"about":record["id"]});
        let before = s.do_it("content_templates.fill", input.clone()).await;
        assert_ne!(before["text"], body);
        checks.push((input, before));
    }
    for module in ["employees", "invoice", "sales", "partners"] {
        s.revoke(module).await;
    }
    for (input, before) in checks {
        assert_eq!(s.do_it("content_templates.fill", input).await, before);
    }
}

#[tokio::test]
async fn a_published_quiz_is_offered_only_with_training() {
    use xlarge_module_company_events::quiz;
    let s = Shop::open("calendar").await;
    s.enable("trainings").await;
    let courses = s
        .do_it(
            "trainings.course_draft",
            json!({"code":"PAPER","title":"Paper"}),
        )
        .await;
    let id = &courses["rows"][0]["id"];
    for n in 1..=5 {
        s.do_it(
            "trainings.question_save",
            json!({"course":id,"prompt":format!("Question {n}"),"choices":"Yes\nNo","correct":0}),
        )
        .await;
    }
    s.do_it("trainings.course_publish", json!({"id":id})).await;
    assert_eq!(
        quiz::sheet(&s.owner().await, "PAPER")
            .await
            .unwrap()
            .unwrap()
            .questions
            .len(),
        5
    );
    s.revoke("trainings").await;
    assert!(
        quiz::sheet(&s.owner().await, "PAPER")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_mail_template_is_only_offered_while_enabled() {
    use xlarge_platform::mail_templates;
    let s = Shop::open("sales").await;
    s.enable("content_templates").await;
    let partner = s.customer().await;
    let text = s.do_it("content_templates.write",json!({"title":"Hello","kind":"partner","body":"Hello {partner.name}","language":"en","subject":"Welcome"})).await;
    let id = text["id"].as_str().unwrap();
    let about = partner["id"].as_str().unwrap();
    let ctx = s.owner().await;
    assert!(
        mail_templates::of_kind(&ctx, "partner", None)
            .await
            .unwrap()
            .iter()
            .any(|row| row.id == id)
    );
    assert_eq!(
        mail_templates::fill(&ctx, id, about)
            .await
            .unwrap()
            .unwrap()
            .body,
        "Hello Shop"
    );
    s.revoke("content_templates").await;
    let off = s.owner().await;
    assert!(
        mail_templates::of_kind(&off, "partner", None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        mail_templates::fill(&off, id, about)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn existing_website_leads_still_count_when_crm_is_off() {
    use xlarge_module_dealers::leads;
    let s = Shop::open("crm").await;
    s.enable("dealers").await;
    let lead = s
        .do_it(
            "crm.create",
            json!({"title":"Visit","source":"website","email":"visitor@example.com"}),
        )
        .await;
    let ids = [lead["id"].as_str().unwrap().to_owned()];
    let before = leads::read(&s.owner().await, &ids[0]).await.unwrap();
    assert!(before.as_ref().unwrap().open);
    assert_eq!(
        leads::open_among(&s.owner().await, &ids).await.unwrap(),
        ids
    );
    s.revoke("crm").await;
    let off = s.owner().await;
    assert_eq!(leads::read(&off, &ids[0]).await.unwrap(), before);
    assert_eq!(leads::open_among(&off, &ids).await.unwrap(), ids);
    let refusal =
        xlarge_module_dealers::assign::by_place(&off, &ids[0], Some("TR".into()), None, None)
            .await
            .unwrap_err();
    assert_eq!(refusal.code, "dealers.no_lead");
}

#[tokio::test]
async fn completed_payments_still_make_orders_without_starting_new_payments() {
    use crate::module_walks::paid::*;
    use xlarge_module_payment::port::Door;
    use xlarge_module_website::cart;
    let (server, owner) = selling().await;
    provider(
        &server,
        &owner,
        json!({"kind":"iyzico","apiKey":"key","secret":"secret"}),
    )
    .await;
    let ctx = machine(&server).await;
    let front = shop_front(&ctx).await;
    let a = a_cart(&ctx, &front, None).await;
    let b = a_cart(&ctx, &front, None).await;
    let unpaid = a_cart(&ctx, &front, None).await;
    for id in [&a, &b] {
        assert_eq!(
            cart::pay(&ctx, id, paying("iyzico")).await.unwrap().state,
            "pending"
        );
    }
    assert!(
        !crate::pay_port::ProcessDoor
            .cart_has_code(&ctx, &unpaid)
            .await
            .unwrap()
    );
    ctx.handle()
        .conn()
        .query("UPDATE payment_transaction SET state = 'done', version += 1")
        .await
        .unwrap()
        .check()
        .unwrap();
    xlarge_platform::entitlement::revoke(&server.db, "acme", "payment")
        .await
        .unwrap();
    let off = machine(&server).await;
    let placed = cart::settle(&off, &a).await.unwrap();
    assert_eq!(cart::finish_paid(&off).await.unwrap(), 1);
    assert_eq!(
        cart::pay(&off, &a, paying("iyzico")).await.unwrap().order,
        Some(placed.id)
    );
    assert_eq!(
        cart::pay(&off, &unpaid, paying("demo"))
            .await
            .unwrap_err()
            .code,
        "website.cart.no_payment"
    );
    assert_eq!(
        rows(&server, "SELECT state FROM payment_transaction")
            .await
            .len(),
        2
    );
    xlarge_platform::entitlement::revoke(&server.db, "acme", "website")
        .await
        .unwrap();
    assert_eq!(
        crate::pay_port::ProcessDoor
            .cart_has_code(&machine(&server).await, &unpaid)
            .await
            .unwrap_err()
            .code,
        "payment.not_wired"
    );
}

async fn discount_shop() -> (Shop, Ctx, (String, String)) {
    use crate::module_walks::paid::*;
    let (server, token) = selling().await;
    a_code(&server, &token).await;
    provider(
        &server,
        &token,
        json!({"kind":"iyzico","apiKey":"key","secret":"secret"}),
    )
    .await;
    let ctx = machine(&server).await;
    let front = shop_front(&ctx).await;
    (
        Shop {
            server,
            token,
            key: "website".into(),
        },
        ctx,
        front,
    )
}

async fn paid_attempts(ctx: &Ctx) {
    ctx.handle()
        .conn()
        .query("UPDATE payment_transaction SET state = 'done', version += 1;")
        .await
        .expect("issue payment update")
        .check()
        .expect("mark the charge paid");
}

#[tokio::test]
async fn two_paid_carts_keep_one_discount_each_and_spend_one_code() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (s, ctx, front) = discount_shop().await;
    for _ in 0..2 {
        let id = a_cart(&ctx, &front, Some("WELCOME10")).await;
        cart::pay(&ctx, &id, paying("iyzico")).await.unwrap();
    }
    paid_attempts(&ctx).await;
    assert_eq!(cart::finish_paid(&ctx).await.unwrap(), 2);
    assert_eq!(cart::finish_paid(&ctx).await.unwrap(), 0);
    let orders = rows(
        &s.server,
        "SELECT record::id(id) AS id, coupon, total_kurus, discount_kurus, method_name, discount_unspent FROM shop_order",
    )
    .await;
    assert_eq!(orders.len(), 2);
    for order in &orders {
        assert_eq!(order["total_kurus"], 3750);
        assert_eq!(order["discount_kurus"], 250);
        assert_eq!(order["coupon"], "WELCOME10");
    }
    let spent = rows(
        &s.server,
        "SELECT document FROM loyalty_history WHERE kind = 'redeem'",
    )
    .await;
    let notes = rows(
        &s.server,
        "SELECT payload FROM _outbox WHERE name = 'website.discount_unspent'",
    )
    .await;
    assert_eq!((spent.len(), notes.len()), (1, 1));
    assert_eq!(notes[0]["payload"]["discountKurus"], 250);
    assert_ne!(spent[0]["document"], notes[0]["payload"]["order"]);
    let note = xlarge_platform::i18n::say_from(
        xlarge_module_website::dictionary,
        ctx.language(),
        "website.discount_unspent",
        &[],
    );
    assert_ne!(note, "website.discount_unspent");
    for order in orders {
        assert_eq!(order["method_name"], "Courier");
        assert_eq!(
            order["discount_unspent"].as_str(),
            (order["id"] == notes[0]["payload"]["order"]).then_some(note.as_str())
        );
        assert!(order["id"] == spent[0]["document"] || order["id"] == notes[0]["payload"]["order"]);
    }
    assert_eq!(
        rows(&s.server, "SELECT order_id FROM shop_coupon_lock")
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn paid_discount_survives_a_missing_code() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (s, ctx, front) = discount_shop().await;
    let id = a_cart(&ctx, &front, Some("WELCOME10")).await;
    cart::pay(&ctx, &id, paying("iyzico")).await.unwrap();
    ctx.handle()
        .conn()
        .query("DELETE loyalty_code;")
        .await
        .expect("delete the code")
        .check()
        .expect("code removed");
    paid_attempts(&ctx).await;
    let order = cart::settle(&ctx, &id).await.unwrap();
    assert_eq!((order.total_kurus, order.discount_kurus), (3750, 250));
    assert_eq!(
        rows(
            &s.server,
            "SELECT payload.order AS id FROM _outbox WHERE name = 'website.discount_unspent'"
        )
        .await,
        vec![json!({"id":order.id})]
    );
}

#[tokio::test]
async fn paid_gift_card_with_less_balance_keeps_the_discount() {
    finish_gift(true).await;
}

#[tokio::test]
async fn two_passes_finish_a_paid_gift_card_once() {
    finish_gift(false).await;
}

async fn finish_gift(less: bool) {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (s, ctx, front) = discount_shop().await;
    let program = s
        .do_it(
            "loyalty.add_program",
            json!({"code":"GIFT","name":"Gift","kind":"gift_card"}),
        )
        .await;
    s.do_it(
        "loyalty.issue_card",
        json!({"code":"GIFT-1","program":program["id"],"kind":"gift_card","balanceKurus":1500}),
    )
    .await;
    let id = a_cart(&ctx, &front, Some("GIFT-1")).await;
    cart::pay(&ctx, &id, paying("iyzico"))
        .await
        .expect("open the card page");
    if less {
        ctx.handle()
            .conn()
            .query("UPDATE loyalty_card SET balance_kurus = 100, version += 1;")
            .await
            .expect("change gift balance")
            .check()
            .expect("balance reduced");
    }
    paid_attempts(&ctx).await;
    let (left, right) = tokio::join!(cart::finish_paid(&ctx), cart::finish_paid(&ctx));
    left.expect("first pass");
    right.expect("second pass");
    let order = cart::settle(&ctx, &id)
        .await
        .expect("read the finished order");
    assert_eq!((order.total_kurus, order.discount_kurus), (2500, 1500));
    assert_eq!(
        rows(&s.server, "SELECT cart FROM shop_order").await.len(),
        1
    );
    assert_eq!(
        rows(
            &s.server,
            "SELECT document FROM loyalty_history WHERE kind = 'redeem'"
        )
        .await
        .len(),
        usize::from(!less)
    );
    assert_eq!(
        rows(
            &s.server,
            "SELECT name FROM _outbox WHERE name = 'website.discount_unspent'"
        )
        .await
        .len(),
        usize::from(less)
    );
    assert_eq!(
        rows(&s.server, "SELECT balance_kurus FROM loyalty_card").await,
        vec![json!({"balance_kurus":if less {100} else {0}})]
    );
}

#[tokio::test]
async fn failed_attempt_can_drop_a_spent_code_with_loyalty_on() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (_s, ctx, front) = discount_shop().await;
    let id = a_cart(&ctx, &front, Some("WELCOME10")).await;
    cart::pay(&ctx, &id, paying("iyzico")).await.unwrap();
    let other = a_cart(&ctx, &front, Some("WELCOME10")).await;
    cart::pay(&ctx, &other, paying("demo")).await.unwrap();
    assert!(cart::set_code(&ctx, &id, "", 2, ctx.now()).await.is_err());
    ctx.handle()
        .conn()
        .query("UPDATE payment_transaction SET state='failed', version += 1 WHERE state='pending'")
        .await
        .unwrap()
        .check()
        .unwrap();
    let preview = cart::preview(&ctx, &id, "TRY").await.unwrap();
    assert_eq!(
        preview.coupon_notice.as_deref(),
        Some("website.coupon.used")
    );
    assert!(
        cart::html("default", "en", &preview, None, None)
            .contains(r#"type="hidden" name="coupon" value="""#)
    );
    cart::set_code(&ctx, &id, "", 2, ctx.now()).await.unwrap();
    assert!(
        cart::pay(&ctx, &id, paying("demo"))
            .await
            .unwrap()
            .order
            .is_some()
    );
}

async fn operator_in(s: &Shop, modules: &[&str]) -> String {
    let email = "operator.floor@example.com";
    let token = s.server.joins_as(email, Role::Operator).await;
    s.do_it(
        "identity.set_modules",
        json!({"email":email,"modules":modules}),
    )
    .await;
    token
}

#[tokio::test]
async fn the_floor_opens_without_register_access() {
    let mut s = Shop::open("manufacturing").await;
    s.enable("equipment").await;
    let centre = s
        .do_it(
            "manufacturing.add_centre",
            json!({"code":"PRESS","name":"Press","rate":"100","minutesADay":60}),
        )
        .await;
    let press = s
        .do_it("equipment.create", json!({"code":"PR-1","name":"Press"}))
        .await;
    s.do_it("equipment.archive", at(&press)).await;
    let screen = s.do_it("screen:manufacturing.floor", by_id(&centre)).await;
    let press = &screen[2]["updateDataModel"]["value"]["equipment.list"][0];
    assert_eq!(press["code"], "PR-1");
    let label = press["name"].as_str().unwrap();
    assert!(
        label.starts_with("Press")
            && ["tr", "en", "de"].iter().any(|lang| label.contains(
                &xlarge_platform::i18n::say_from(
                    xlarge_module_equipment::dictionary,
                    lang,
                    "equipment.archived.true",
                    &[]
                )
            )),
        "{label}"
    );
    s.token = operator_in(&s, &["manufacturing"]).await;
    assert_eq!(s.post("equipment.list", json!({})).await.0, 403);
    let screen = s.do_it("screen:manufacturing.floor", by_id(&centre)).await;
    let field = screen[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "keep_code")
        .unwrap();
    assert_eq!(field["input"], "text");
    assert!(field.get("from").is_none());
    s.do_it(
        "manufacturing.keep_equipment",
        json!({"id":centre["id"],"equipment":"PR-1"}),
    )
    .await;
}

#[tokio::test]
async fn new_repair_needs_a_shelf_without_stock_access() {
    let mut s = Shop::open("service").await;
    s.paper().await;
    s.token = operator_in(&s, &["repair", "partners"]).await;
    assert_eq!(s.post("stock.shelves", json!({})).await.0, 403);
    let screen = s.do_it("screen:repair.orders", json!({})).await;
    let button = screen[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "open")
        .unwrap();
    let path = button["when"]["@path"].as_str().unwrap();
    assert_eq!(
        screen[2]["updateDataModel"]["value"].pointer(path),
        Some(&json!(true))
    );
    s.do_it(
        "repair.open",
        json!({"product":"PAPER","description":"Rebind"}),
    )
    .await;
}

#[tokio::test]
async fn supplier_only_partners_are_offered_for_sales_and_repairs() {
    let s = Shop::open("pos").await;
    s.enable("repair").await;
    let partner = s
        .do_it("partners.create", json!({"name":"Mill","kind":"supplier"}))
        .await;
    for name in ["screen:pos.sale_form", "screen:repair.orders"] {
        let screen = s.do_it(name, json!({})).await;
        assert!(
            screen[2]["updateDataModel"]["value"]["partners.list"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == partner["id"]),
            "{name}"
        );
    }
}

#[tokio::test]
async fn refused_lists_leave_the_table_without_the_form() {
    let mut s = Shop::open("service").await;
    s.enable("sales").await;
    s.token = operator_in(&s, &["repair", "sales", "stock"]).await;
    assert_eq!(s.post("partners.list", json!({})).await.0, 403);
    for (name, form) in [("repair.orders", "open"), ("sales.price_rules", "create")] {
        let screen = s.do_it(&format!("screen:{name}"), json!({})).await;
        let fields = screen[1]["updateComponents"]["components"]
            .as_array()
            .unwrap();
        assert!(
            fields
                .iter()
                .any(|c| c["id"] == "table" || c["id"] == "rules"),
            "{name}"
        );
        assert!(
            !fields
                .iter()
                .any(|c| c["id"] == form || c["parent"] == form),
            "{name}"
        );
    }
    for name in ["sales.quote_form", "stock.receive", "stock.adjust_form"] {
        assert_eq!(
            s.post(&format!("screen:{name}"), json!({})).await.0,
            403,
            "{name}"
        );
    }
}

#[tokio::test]
async fn opening_payment_commits_the_quote_with_the_attempt() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (_s, ctx, front) = discount_shop().await;
    let id = a_cart(&ctx, &front, Some("WELCOME10")).await;
    assert!(
        xlarge_platform::db::stopped_after(
            |sql| sql.contains("CREATE type::record('payment_transaction'"),
            cart::pay(&ctx, &id, paying("iyzico"))
        )
        .await
        .is_none()
    );
    paid_attempts(&ctx).await;
    assert_eq!(cart::finish_paid(&ctx).await.unwrap(), 1);
    assert_eq!(cart::settle(&ctx, &id).await.unwrap().total_kurus, 3750);
}

async fn cart_page(shop: &Shop, cookie: &str, session: Option<&str>, post: Option<&str>) -> String {
    use crate::walk_helpers::{Body, Request, ServiceExt};
    let mut request = Request::builder()
        .uri("/shop/cart")
        .header("host", "acme.sites.test")
        .header("cookie", format!("xl_cart={cookie}"));
    if let Some(session) = session {
        request = request.header("authorization", format!("Bearer {session}"));
    }
    if post.is_some() {
        request = request
            .method("POST")
            .header("content-type", "application/x-www-form-urlencoded");
    }
    let response = shop
        .site()
        .oneshot(
            request
                .body(Body::from(post.unwrap_or_default().to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .unwrap();
    String::from_utf8(body.to_vec()).unwrap()
}

async fn cart_cookie(ctx: &Ctx, id: &str) -> String {
    ctx.handle()
        .conn()
        .query("SELECT VALUE visitor FROM ONLY type::record('shop_cart', $id)")
        .bind(("id", id.to_owned()))
        .await
        .unwrap()
        .check()
        .unwrap()
        .take::<Option<String>>(0)
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn returning_customer_sees_the_order_beside_a_new_cart() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (shop, ctx, front) = discount_shop().await;
    let id = a_cart(&ctx, &front, None).await;
    let cookie = cart_cookie(&ctx, &id).await;
    let (token, _) = xlarge_platform::identity::open_portal_session(ctx.handle(), "partner:ada")
        .await
        .unwrap();
    cart::merge(ctx.handle(), &cookie, "partner:ada", ctx.now())
        .await
        .unwrap();
    cart::pay(&ctx, &id, paying("iyzico")).await.unwrap();
    paid_attempts(&ctx).await;
    assert_eq!(cart::finish_paid(&ctx).await.unwrap(), 1);
    let placed = cart::settle(&ctx, &id).await.unwrap();
    let html = cart_page(&shop, &cookie, Some(&token), None).await;
    assert!(html.contains(&placed.id));
    assert_ne!(
        cart::for_customer(ctx.handle(), "partner:ada", ctx.now())
            .await
            .unwrap(),
        id
    );
    assert!(
        !cart_page(&shop, &cookie, None, None)
            .await
            .contains(&placed.id)
    );
}

#[tokio::test]
async fn pay_posts_the_saved_or_empty_coupon_box_again() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    for (saved, posted) in [
        (Some("WELCOME10"), "WELCOME10"),
        (Some("WELCOME10"), ""),
        (None, ""),
    ] {
        let (shop, ctx, front) = discount_shop().await;
        let id = a_cart(&ctx, &front, saved).await;
        let cookie = cart_cookie(&ctx, &id).await;
        cart::pay(&ctx, &id, paying("iyzico")).await.unwrap();
        paid_attempts(&ctx).await;
        let html = cart_page(
            &shop,
            &cookie,
            None,
            Some(&format!("provider=demo&coupon={posted}")),
        )
        .await;
        let orders = rows(
            &shop.server,
            "SELECT record::id(id) AS id, coupon FROM shop_order",
        )
        .await;
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0]["coupon"].as_str(), saved);
        assert!(html.contains(orders[0]["id"].as_str().unwrap()));
    }
}

#[tokio::test]
async fn shop_card_without_buyer_details_leaves_the_cart_free() {
    use crate::module_walks::paid::*;
    use xlarge_module_website::cart;
    let (shop, ctx, front) = discount_shop().await;
    let id = a_cart(&ctx, &front, None).await;
    let cookie = cart_cookie(&ctx, &id).await;
    cart_page(
        &shop,
        &cookie,
        None,
        Some("provider=iyzico&distance=yes&preliminary=yes"),
    )
    .await;
    assert!(
        rows(&shop.server, "SELECT state FROM payment_transaction")
            .await
            .is_empty()
    );
    cart::add(ctx.handle(), &id, &front.0, 1, ctx.now())
        .await
        .unwrap();
}

#[tokio::test]
async fn refused_lists_leave_a_typed_product_code_for_a_price_rule() {
    let mut shop = Shop::open("sales").await;
    shop.paper().await;
    shop.token = operator_in(&shop, &["sales", "partners"]).await;
    assert_eq!(shop.post("products.list", json!({})).await.0, 403);
    let page = shop.do_it("screen:sales.price_rules", json!({})).await;
    let fields = page[1]["updateComponents"]["components"]
        .as_array()
        .unwrap();
    assert!(
        fields
            .iter()
            .any(|f| f["id"] == "product" && f["input"] == "text")
    );
    shop.do_it(
        "sales.set_price_rule",
        json!({"product":"PAPER","sequence":10,"basis":"fixed","amount":"9"}),
    )
    .await;
}

#[tokio::test]
async fn year_turn_tiles_keep_first_balances_and_sales() {
    use xlarge_platform::account_figures::evaluate_tile;
    let s = Shop::open("accounting").await;
    for (day, mark, debit, credit, amount) in [
        ("2026-01-01", "initial", "100", "500", "50"),
        ("2026-06-01", "ordinary", "100", "600", "10"),
        ("2026-12-31", "closing", "600", "100", "10"),
        ("2026-12-31", "closing", "500", "100", "50"),
        ("2027-01-01", "opening", "100", "500", "60"),
    ] {
        s.do_it("accounting.add_simple_entry",json!({"day":day,"description":"Books","yearEnd":mark,"debitAccount":debit,"creditAccount":credit,"amount":amount})).await;
    }
    let ctx = s.owner().await;
    for (code, year, expected) in [("100", 2026, 6000), ("600", 2026, -1000), ("100", 2027, 0)] {
        let formula = format!(r#"BALANCE("{code}", "{year}-01-01", "{year}-12-31")"#);
        assert_eq!(evaluate_tile(&ctx, &formula).await.unwrap(), expected);
    }
}
