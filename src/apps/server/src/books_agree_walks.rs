//! Reconcile a workspace after a repeatable sequence of ordinary actions.
//! Each seed shuffles business operations with their prerequisites kept together.
//! The captured trace includes the seed, the plan and each action and refusal.
use crate::walk_helpers::{Ctx, Registry, Role, ready};
use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};
use rust_decimal::{Decimal as D, RoundingStrategy};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn money(x: D) -> D {
    x.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

fn d(v: &Value) -> D {
    v.as_str().expect("decimal").parse().expect("number")
}

fn s(v: &Value) -> &str {
    v.as_str().expect("text")
}

fn rows(v: &Value) -> &[Value] {
    v.as_array().expect("rows")
}

fn at(v: &Value) -> Value {
    json!({"id": v["id"], "version": v["version"]})
}

struct Year {
    server: crate::walk_helpers::Fixture,
    reg: Registry,
    owner: Ctx,
    manager: Ctx,
    token: String,
    supplier: Value,
    bill: Value,
    production: Value,
    kit_postings: Vec<String>,
    notes: Vec<Value>,
    after_credit: Vec<Value>,
    session: Value,
    day: Value,
    reversed: Vec<Vec<String>>,
    cancelled: Vec<String>,
    advance: Option<(D, D)>,
    orders: Vec<Value>,
}

impl Year {
    async fn act(&self, action: &str, input: Value) -> Value {
        // A refused prerequisite leaves no document for dependent actions.
        if input.get("id") == Some(&Value::Null) {
            return Value::Null;
        }
        eprintln!("{action} {input}");
        let r = self.reg.call(&self.owner, action, input).await;
        match r {
            Ok(v) => v,
            Err(err) => {
                eprintln!("{action} refused {err:?}");
                assert!(err.status < 500);
                Value::Null
            }
        }
    }

    async fn required(&self, action: &str, input: Value) -> Value {
        let v = self.act(action, input).await;
        assert!(!v.is_null(), "{action}");
        v
    }

    async fn list(&self, name: &str, mut input: Value) -> Vec<Value> {
        let mut all = vec![];
        loop {
            let page = self.required(name, input.clone()).await;
            all.extend_from_slice(rows(&page["rows"]));
            if page["nextCursor"].is_null() {
                return all;
            }
            input["cursor"] = page["nextCursor"].clone();
        }
    }

    async fn start() -> Self {
        let server = ready().await;
        let owner = server.owner().await;
        let manager = server.joins(Role::Manager).await;
        let open = async |token: &str| {
            Ctx::open(&server.db, &server.files, server.tenant.as_str(), token)
                .await
                .unwrap()
        };
        let mut y = Self {
            reg: crate::modules::registry().unwrap(),
            owner: open(&owner).await,
            manager: open(&manager).await,
            token: owner,
            server,
            supplier: Value::Null,
            bill: Value::Null,
            production: Value::Null,
            kit_postings: vec![],
            notes: vec![],
            after_credit: vec![],
            session: Value::Null,
            day: Value::Null,
            reversed: vec![],
            cancelled: vec![],
            advance: None,
            orders: vec![],
        };
        y.required(
            "invoice.set_identity",
            json!({"legalName": "Acme", "taxNumber": "1234567890"}),
        )
        .await;
        y.required(
            "tax.create",
            json!({
                "code": "TEST20",
                "rate": "20",
                "side": "sale",
                "name": "Tagged",
                "declarationTag": "Output"
            }),
        )
        .await;
        for sku in ["RAW", "KIT"] {
            let p = y
                .required(
                    "products.create",
                    json!({"sku": sku, "unit": "KG", "name": sku}),
                )
                .await;
            if sku == "KIT" {
                y.required(
                    "products.update",
                    json!({"id": p["id"], "version": p["version"], "invoicePolicy": "delivered"}),
                )
                .await;
            }
            y.required(
                "sales.set_price",
                json!({"id": format!("product:{}", s(&p["id"])), "price": "100", "vat": "TEST20"}),
            )
            .await;
        }
        y.supplier = y.partner("Mill", "supplier").await;
        y.day = y.required("stock.value_total", json!({})).await["day"].clone();
        y.required(
            "bank.add_account",
            json!({
                "name": "Main",
                "bank": "Bank",
                "iban": "TR420001000000000000000001",
                "ledgerAccount": "102"
            }),
        )
        .await;
        y.required(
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
        y
    }

    async fn partner(&self, name: &str, kind: &str) -> Value {
        let tax = match name {
            "Mill" => "2222222224",
            "USD" => "1234567890",
            "TRY" => "0010000009",
            _ => "1111111114",
        };
        self.required(
            "partners.create",
            json!({
                "name": name, "kind": kind, "city": "Ankara", "address": "Main", "taxNumber": tax
            }),
        )
        .await["id"]
            .clone()
    }

    async fn approve(&self) {
        let inbox = self
            .reg
            .call(&self.manager, "approvals.inbox", json!({}))
            .await
            .unwrap();
        for step in rows(&inbox["rows"]) {
            let input = json!({"step": step["id"], "decision": "approved"});
            eprintln!("approvals.decide {input}");
            if let Err(err) = self
                .reg
                .call(&self.manager, "approvals.decide", input)
                .await
            {
                eprintln!("refused {err:?}");
                assert!(err.status < 500);
            }
        }
    }

    async fn buy(&mut self, net: D, first: D) {
        let o = self
            .act("purchase.create_order", json!({"partner": self.supplier}))
            .await;
        let l = self
            .act(
                "purchase.add_line",
                json!({
                    "id": o["id"],
                    "product": "RAW",
                    "qty": "20",
                    "unitPrice": "10",
                    "vatCode": "KDV20A"
                }),
            )
            .await;
        if o.is_null() {
            return;
        }
        let o = self
            .required("purchase.order", json!({"id": o["id"]}))
            .await;
        self.act("purchase.submit", at(&o)).await;
        self.approve().await;
        for qty in [first, D::from(20) - first] {
            self.act(
                "purchase.receive",
                json!({"id": l["id"], "qty": qty, "place": "STOCK"}),
            )
            .await;
        }
        self.bill = self
            .act(
                "purchase.enter_invoice",
                json!({
                    "id": o["id"],
                    "number": "ABC2026000000123",
                    "day": self.day,
                    "net": net,
                    "vat": net/D::from(5)
                }),
            )
            .await["id"]
            .clone();
        for item in self.list("stock.value", json!({})).await {
            check_value(&item);
        }
        let receipts = self.list("purchase.receipts", json!({})).await;
        let Some(receipt) = receipts.first() else {
            return;
        };
        let back = self
            .act(
                "purchase.return_to_supplier",
                json!({
                    "receipt": receipt["id"],
                    "qty": "2",
                    "supplierInvoiceNumber": "ABC2026000000123",
                    "supplierInvoiceDate": self.day,
                    "reason": "Damage"
                }),
            )
            .await;
        let draft = self
            .act("invoice.invoice", json!({"id": back["invoice"]}))
            .await;
        self.act("invoice.issue", at(&draft)).await;
    }

    async fn pay_supplier(&mut self, void: bool) {
        let paid = self
            .act(
                "purchase.record_payment",
                json!({
                    "id": self.bill,
                    "amount": "17.35",
                    "method": "transfer",
                    "paidOn": self.day
                }),
            )
            .await;
        if void && !paid.is_null() {
            let voided = self
                .act(
                    "purchase.void_payment",
                    json!({
                        "id": paid["id"], "version": paid["version"], "voidReason": "Duplicate"
                    }),
                )
                .await;
            if voided["live"] == false {
                self.reversed
                    .push(vec![format!("supplier_payment:{}", s(&paid["id"]))]);
            }
        }
    }

    async fn policy(&self, included: bool) {
        self.required(
            "invoice.set_tax_policy",
            json!({"priceIncluded": included, "rounding": if included { "total" } else { "line" }}),
        )
        .await;
    }

    async fn sell(&mut self, partner: &Value, qty: D, price: D) -> Value {
        self.policy(false).await;
        let o = self
            .act(
                "sales.create_order",
                json!({"partner": partner, "currency": "USD"}),
            )
            .await;
        let l = self
            .act(
                "sales.add_order_line",
                json!({
                    "id": o["id"],
                    "product": "RAW",
                    "qty": qty,
                    "unitPrice": price,
                    "discount": "7.25",
                    "vatCode": "TEST20"
                }),
            )
            .await;
        let o = self.act("sales.confirm_order", at(&o)).await;
        self.act(
            "stock.ship_line",
            json!({"line": l["id"], "qty": "0.375", "from": "STOCK"}),
        )
        .await;
        let draft = self
            .act("invoice.from_order", json!({"salesOrder": o["id"]}))
            .await;
        let mut input = at(&draft);
        input["rate"] = json!("41.5");
        let inv = self.act("invoice.issue", input).await;

        self.act("invoice.from_order", json!({"salesOrder": o["id"]}))
            .await;
        self.act("sales.cancel_order", at(&o)).await;
        if !inv.is_null() {
            self.orders.push(o);
        }
        inv
    }

    async fn invoice(
        &self,
        partner: &Value,
        currency: &str,
        qty: D,
        price: D,
        included: bool,
    ) -> Value {
        self.policy(included).await;
        let draft = self
            .act(
                "invoice.create",
                json!({"partner": partner, "currency": currency}),
            )
            .await;
        for (q, p) in [(qty, price), (D::new(125, 3), D::new(483, 2))] {
            self.act(
                "invoice.add_line",
                json!({
                    "id": draft["id"],
                    "description": "Service",
                    "qty": q,
                    "unitPrice": p,
                    "vatCode": "TEST20",
                    "discount": "5"
                }),
            )
            .await;
        }
        if draft.is_null() {
            return Value::Null;
        }
        let draft = self
            .required("invoice.invoice", json!({"id": draft["id"]}))
            .await;
        let mut input = at(&draft);
        if currency == "EUR" {
            input["rate"] = json!("45.25");
        }
        self.act("invoice.issue", input).await
    }

    async fn credit(&mut self, inv: &Value, full: bool) {
        if !inv["issued"].as_bool().unwrap_or(false) {
            return;
        }
        let lines = if full {
            rows(&inv["lines"])
                .iter()
                .map(|l| json!({"position": l["position"], "net": l["net"]}))
                .collect()
        } else {
            vec![json!({"position": 1, "net": "2.07"})]
        };
        let note = self
            .act(
                "invoice.credit_note",
                json!({"id": inv["id"], "lines": lines}),
            )
            .await;
        if !note.is_null() {
            if full {
                self.reversed.push(vec![
                    format!("invoice:{}", s(&inv["id"])),
                    format!("note:{}", s(&note["id"])),
                ]);
            }
            self.notes.push(note);
        }
    }

    async fn collect(&mut self, inv: &Value) {
        if inv.is_null() {
            return;
        }
        let rate = if inv["currency"] == "USD" {
            "42.75"
        } else {
            "44.50"
        };
        self.act(
            "currency.set_rate",
            json!({"currency": inv["currency"], "rate": rate}),
        )
        .await;
        for amount in ["3.33", "1.13", "999"] {
            let p = self
                .act(
                    "invoice.record_payment",
                    json!({
                        "id": inv["id"], "paidOn": self.day, "method": "cash", "amount": amount
                    }),
                )
                .await;
            if !p.is_null() && self.notes.iter().any(|n| n["invoice"] == inv["id"]) {
                self.after_credit.push(p["id"].clone());
            }
        }
    }

    async fn refund(&mut self, inv: &Value, full: bool) {
        let link = self
            .act(
                "payment.open_link",
                json!({"provider": "transfer", "documentKind": "invoice", "documentId": inv["id"]}),
            )
            .await;
        if !link.is_null() {
            let paid = self.act("payment.confirm", json!({"id": link["id"]})).await;
            if paid["state"] == "done" {
                let amount = if full {
                    paid["amountKurus"].clone()
                } else {
                    json!(127)
                };
                let given = self
                    .act(
                        "payment.refund",
                        json!({"id": paid["id"], "amountKurus": amount}),
                    )
                    .await;
                if !given.is_null() {
                    let now = self
                        .required("invoice.invoice", json!({"id": inv["id"]}))
                        .await;
                    let net = given["amountKurus"].as_i64().unwrap()
                        - given["refundedKurus"].as_i64().unwrap();
                    assert_eq!(d(&now["paid"]), D::new(net, 2));
                    if net == 0 {
                        self.fully_refunded(&now["payments"][0]).await;
                    }
                }
            }
        }
    }

    async fn cancel(&mut self, partner: &Value) {
        let inv = self
            .invoice(partner, "TRY", D::ONE, D::from(10), false)
            .await;
        if inv.is_null() {
            return;
        }
        let p = self
            .act(
                "invoice.record_payment",
                json!({"id": inv["id"], "paidOn": self.day, "method": "cash", "amount": "5"}),
            )
            .await;
        self.post().await;
        let voided = self
            .act(
                "invoice.void_payment",
                json!({"id": p["id"], "version": p["version"], "voidReason": "Duplicate"}),
            )
            .await;
        if !voided.is_null() {
            self.cancelled.push(format!("payment:{}#1", s(&p["id"])));
        }
        let now = self
            .required("invoice.invoice", json!({"id": inv["id"]}))
            .await;
        if !self.act("invoice.cancel", at(&now)).await.is_null() {
            self.cancelled.push(format!("invoice:{}#1", s(&inv["id"])));
        }
    }

    async fn count(&self, delta: D) {
        let opened = self
            .act("stock.open_count", json!({"place": "STOCK"}))
            .await;
        if opened.is_null() {
            return;
        }
        let Some(line) = rows(&opened["lines"]).iter().find(|l| l["sku"] == "RAW") else {
            return;
        };
        self.act(
            "stock.count_line",
            json!({
                "id": opened["id"],
                "sku": "RAW",
                "place": "STOCK",
                "counted": d(&line["expected"])+delta
            }),
        )
        .await;
        self.act("stock.close_count", json!({"id": opened["id"]}))
            .await;
        self.approve().await;
    }

    async fn make(&mut self) {
        let b = self
            .act(
                "manufacturing.add_bill",
                json!({"product": "KIT", "name": "Blend", "yields": "2"}),
            )
            .await;
        let b = self
            .act(
                "manufacturing.add_part",
                json!({"id": b["id"], "version": b["version"], "product": "RAW", "qty": "1.250"}),
            )
            .await;
        self.act(
            "manufacturing.add_centre",
            json!({"code": "MIX", "name": "Mixer", "rate": "60"}),
        )
        .await;
        let b = self
            .act(
                "manufacturing.add_step",
                json!({
                    "id": b["id"],
                    "version": b["version"],
                    "name": "Mix",
                    "centre": "MIX",
                    "minutes": "5"
                }),
            )
            .await;
        let mut o = self
            .act(
                "manufacturing.make",
                json!({"bill": b["id"], "qty": "2", "shelf": "STOCK"}),
            )
            .await;
        for a in [
            "manufacturing.confirm",
            "manufacturing.start",
            "manufacturing.complete",
        ] {
            o = self.act(a, at(&o)).await;
        }
        if o["done"] == true {
            self.production = o["id"].clone();
            self.kit_postings
                .push(format!("mfg_order:{}#1", s(&self.production)));
        }
    }

    async fn deliver_kits(&mut self, partner: &Value) {
        if self.production.is_null() {
            return;
        }
        self.policy(false).await;
        let order = self
            .act("sales.create_order", json!({"partner": partner}))
            .await;
        let line = self
            .act(
                "sales.add_order_line",
                json!({
                    "id": order["id"],
                    "product": "KIT",
                    "qty": "2",
                    "unitPrice": "20",
                    "vatCode": "TEST20"
                }),
            )
            .await;
        let order = self.act("sales.confirm_order", at(&order)).await;
        let mut pieces = 0;
        for _ in 0..2 {
            let sent = self
                .act(
                    "stock.ship_line",
                    json!({"line": line["id"], "qty": "1", "from": "STOCK"}),
                )
                .await;
            if sent.is_null() {
                continue;
            }
            self.kit_postings
                .push(format!("delivery:{}#1", s(&sent["id"])));
            let draft = self
                .act("invoice.from_order", json!({"salesOrder": order["id"]}))
                .await;
            if draft.is_null() {
                continue;
            }
            let part = self.act("invoice.issue", at(&draft)).await;
            if !part.is_null() {
                assert_eq!(d(&part["lines"][0]["qty"]), D::ONE);
                assert_eq!(d(&part["gross"]) * D::TWO, d(&order["gross"]));
                pieces += 1;
            }
        }
        if pieces == 2 {
            self.orders.push(order);
        }
    }

    async fn till(&mut self) {
        let t = self
            .act(
                "pos.add_till",
                json!({"name": "Front", "shelf": "STOCK", "discountLimit": "15"}),
            )
            .await;
        let z = self
            .act(
                "pos.open_session",
                json!({"till": t["id"], "openingCash": "0"}),
            )
            .await;
        if z.is_null() {
            return;
        }
        self.session = z["id"].clone();
        for reverse in [true, false] {
            let sale = self.act("pos.open_sale", json!({"till": t["id"]})).await;
            let sale = self
                .act(
                    "pos.add_line",
                    json!({
                        "id": sale["id"],
                        "version": sale["version"],
                        "product": "RAW",
                        "qty": "1.125"
                    }),
                )
                .await;
            if sale.is_null() {
                continue;
            }
            self.act(
                "pos.discount",
                json!({
                    "id": sale["id"],
                    "version": sale["version"],
                    "scope": "receipt",
                    "percent": "5"
                }),
            )
            .await;
            let sale = self.required("pos.sale", json!({"id": sale["id"]})).await;
            let done = self
                .act(
                    "pos.complete",
                    json!({
                        "id": sale["id"],
                        "version": sale["version"],
                        "cash": "200",
                        "card": "40",
                        "transfer": "15"
                    }),
                )
                .await;
            if reverse {
                self.act(
                    "pos.reverse",
                    json!({"id": done["id"], "version": done["version"], "reason": "Returned"}),
                )
                .await;
            }
        }
        let z = self
            .required("pos.session", json!({"id": self.session}))
            .await;
        self.act(
            "pos.close_session",
            json!({"id": self.session, "version": z["version"], "countedCash": z["cash"]}),
        )
        .await;
    }

    async fn fully_refunded(&mut self, payment: &Value) {
        let key = format!("payment:{}", s(&payment["id"]));
        let documents = xlarge_module_invoice::published::to_post(&self.owner, "UTC")
            .await
            .unwrap();
        let refund = documents
            .into_iter()
            .find(|item| {
                item.document.starts_with("refund:") && item.debit_of.as_ref() == Some(&key)
            })
            .expect("refund of this payment");
        self.reversed.push(vec![key, refund.document]);
    }

    async fn advance(&mut self, partner: &Value, case: AdvanceCase) {
        self.policy(false).await;
        let q = self
            .required(
                "sales.create_quote",
                json!({"partner": partner, "prepaymentPercent": 30}),
            )
            .await;
        self.required(
            "sales.add_line",
            json!({
                "id": q["id"],
                "description": "Service",
                "qty": "1",
                "unitPrice": "100",
                "vatCode": "TEST20"
            }),
        )
        .await;
        let q = self.required("sales.quote", json!({"id": q["id"]})).await;
        let sent = self.required("sales.send", at(&q)).await;
        let accepted = self.required("sales.accept", at(&sent)).await;
        let order = &accepted["orders"][0]["id"];
        assert!(!order.is_null());
        let confirm = || self.required("payment.confirm", json!({"id": order}));
        if matches!(case, AdvanceCase::Manual) {
            // A person sees the issued invoice while confirmation is interrupted.
            assert!(
                xlarge_platform::db::stopped_after(
                    |sql| sql.contains("$required_payment")
                        && !sql.contains("CREATE type::record('invoice_down_payment'"),
                    confirm(),
                )
                .await
                .is_none()
            );
            let down = self.advance_invoice(order).await;
            self.required(
                "invoice.record_payment",
                json!({
                    "id": down["id"], "paidOn": self.day, "method": "transfer", "amount": "36"
                }),
            )
            .await;
        }
        let taken = confirm().await;
        assert_eq!(taken["state"], "done");
        assert_eq!(confirm().await, taken);
        assert!(taken["unrecorded"].is_null());
        let gross = taken["amountKurus"].as_i64().unwrap();
        assert_eq!(gross, 3600);
        let down = self.advance_invoice(order).await;
        assert_eq!(d(&down["paid"]), D::new(gross, 2));
        assert_eq!(rows(&down["payments"]).len(), 1);
        assert_eq!(down["payments"][0]["method"], "transfer");
        assert_eq!(down["payable"], false);
        if matches!(case, AdvanceCase::Manual) {
            // The receipt entered during the interruption is the same transfer.
            let pending = self.required("sales.order", json!({"id": order})).await;
            assert_eq!(pending["state"], "draft");
            self.required(
                "payment.resolve_advance",
                json!({"id": taken["id"], "same": true}),
            )
            .await;
            let settled = self.advance_invoice(order).await;
            assert_eq!(rows(&settled["payments"]).len(), 1);
            assert_eq!(d(&settled["paid"]), D::new(gross, 2));
        }
        let draft = self
            .required("invoice.from_order", json!({"salesOrder": order}))
            .await;
        let issued = self.required("invoice.issue", at(&draft)).await;
        assert_eq!(d(&issued["gross"]), D::from(84));
        self.orders
            .push(self.required("sales.order", json!({"id": order})).await);
        let back = match case {
            AdvanceCase::PartialRefund => 127,
            AdvanceCase::FullRefund => gross,
            AdvanceCase::Paid | AdvanceCase::Manual => 0,
        };
        if back > 0 {
            let given = self
                .required(
                    "payment.refund",
                    json!({"id":taken["id"],"amountKurus":back}),
                )
                .await;
            assert_eq!(given["refundedKurus"], back);
            if back == gross {
                self.fully_refunded(&down["payments"][0]).await;
            }
        }
        self.advance = Some((D::new(gross, 2), D::new(gross - back, 2)));
    }

    async fn advance_invoice(&self, order: &Value) -> Value {
        for summary in self.list("invoice.invoices", json!({})).await {
            let bill = self
                .required("invoice.invoice", json!({"id":summary["id"]}))
                .await;
            if bill["salesOrder"] == *order && bill["kind"] == "down_payment" {
                return bill;
            }
        }
        panic!("no advance invoice for {order}");
    }

    async fn post(&self) {
        self.required("events.drain", json!({})).await;
        let p = self.required("accounting.post", json!({})).await;
        for refused in rows(&p["refused"]) {
            eprintln!("posting refused {refused}");
        }
    }

    async fn ledger(&self, ledger: &str) -> Books {
        let ask = json!({"ledger": ledger});
        let entries = self.list("accounting.entries", ask.clone()).await;
        let mut sums = BTreeMap::<String, (D, D)>::new();
        let mut books = Books::default();
        let mut cancelled = self.cancelled.clone();
        for entry in &entries {
            let lines = rows(&entry["lines"]);
            assert!(!lines.is_empty());
            let debit = sum(lines, "debit");
            assert_eq!(debit, sum(lines, "credit"), "{entry}");
            assert_eq!(debit, d(&entry["debit"]));
            assert_eq!(debit, d(&entry["credit"]));
            if let Some(id) = entry["reverses"].as_str() {
                // Both ledgers use the VUK entry id in the posting key.
                let original = entries
                    .iter()
                    .find(|e| {
                        e["number"] == id
                            && entry["posting"]
                                == format!(
                                    "reversal:{}",
                                    e["base"].as_str().unwrap_or_else(|| s(&e["id"]))
                                )
                    })
                    .expect("original");
                zero([original, entry]);
                cancelled.retain(|key| original["posting"] != *key);
            }
            for line in lines {
                let (a, b) = sums.entry(s(&line["account"]).to_owned()).or_default();
                *a += d(&line["debit"]);
                *b += d(&line["credit"]);
                if line["account"] == "153"
                    && self.kit_postings.iter().any(|p| entry["posting"] == *p)
                {
                    books.kit_change += balance(line);
                }
                if let Some(partner) = line["partner"].as_str() {
                    *books
                        .partners
                        .entry((partner.to_owned(), s(&line["account"]).to_owned()))
                        .or_default() += balance(line);
                }
            }
        }
        assert!(
            cancelled.is_empty(),
            "missing reversals in {ledger}: {cancelled:?}"
        );
        for prefixes in &self.reversed {
            zero(entries.iter().filter(|e| {
                e["posting"]
                    .as_str()
                    .is_some_and(|p| prefixes.iter().any(|head| p.starts_with(head)))
            }));
        }
        let trial = self.required("accounting.trial_balance", ask.clone()).await;
        let group = self
            .required("accounting.consolidated_trial_balance", ask)
            .await;
        assert_eq!(d(&trial["debit"]), d(&trial["credit"]));
        assert_eq!(d(&trial["debit"]), sum(&entries, "debit"));
        assert_eq!(rows(&group["companies"]).len(), 2);
        for r in rows(&trial["rows"]) {
            let code = s(&r["code"]);
            let same = rows(&group["rows"])
                .iter()
                .find(|g| g["code"] == code)
                .expect("group row");
            let columns = rows(&same["columns"]);
            for key in ["debit", "credit"] {
                assert_eq!(d(&r[key]), sum(columns, key));
            }
            assert_eq!(d(&r["balance"]), balance(r));
            assert_eq!(columns.len(), 2);
            if r["kind"] == "total" {
                for c in columns {
                    assert_eq!(balance(c), D::ZERO, "{c}");
                }
            } else {
                assert_eq!(
                    sums.remove(code),
                    Some((d(&r["debit"]), d(&r["credit"]))),
                    "{code}"
                );
                for c in columns {
                    books.account(s(&c["company"]), code, balance(c));
                }
            }
        }
        assert!(sums.is_empty());
        books
    }

    async fn stock(&mut self, docs: &[Value], books: &mut Books) {
        let moves = self.list("stock.moves", json!({})).await;
        for back in self
            .list("pos.sales", json!({}))
            .await
            .into_iter()
            .filter(|sale| sale["state"] == "reversed")
        {
            let mut keys = vec![format!("pos_sale:{}:", s(&back["id"]))];
            keys.extend(
                moves
                    .iter()
                    .filter(|m| m["location"] == "STOCK" && m["reference"] == back["code"])
                    .map(|m| format!("stock_move:{}", s(&m["id"]))),
            );
            self.reversed.push(keys);
        }
        let held = self.list("stock.on_hand", json!({})).await;
        let worth = self.list("stock.value", json!({})).await;
        let total = self.required("stock.value_total", json!({})).await;
        assert_eq!(sum(&worth, "value"), d(&total["value"]));
        for sku in ["RAW", "KIT"] {
            let mut qty = D::ZERO;
            for place in ["STOCK", "BIN"] {
                let amount = |items: &[Value]| {
                    items
                        .iter()
                        .filter(|l| l["sku"] == sku && l["location"] == place)
                        .map(|l| d(&l["qty"]))
                        .sum::<D>()
                };
                assert_eq!(amount(&held), amount(&moves), "{sku} at {place}");
                qty += amount(&held);
            }
            let cost = self.required("stock.cost", json!({"sku": sku})).await;
            assert_eq!(qty, d(&cost["onHandQty"]));
            let value = d(&cost["onHandValue"]);
            if qty.is_zero() {
                assert!(value.is_zero());
                assert!(!worth.iter().any(|i| i["sku"] == sku));
            } else {
                let item = worth.iter().find(|l| l["sku"] == sku).expect("valuation");
                assert_eq!(qty, d(&item["qty"]));
                assert_eq!(value, d(&item["value"]));
                check_value(item);
            }
            // Materials change product within 153. Only conversion and kit
            // deliveries change the account. The rest of 153 belongs to RAW.
            if sku == "KIT" && !self.production.is_null() {
                let made = self
                    .required("manufacturing.order", json!({"id": self.production}))
                    .await;
                let materials = d(&made["materials"]);
                let made_value = materials + d(&made["conversion"]);
                assert_eq!(value, made_value * qty / d(&made["produced"]));
                books.kit_change = value - materials;
            }
            books.account("the", "153", value);
        }
        // Purchase returns leave at receipt cost. In TRY the ledger credits
        // the issued return's net at the supplier's billed price.
        for back in self.list("purchase.returns", json!({})).await {
            let invoice = docs
                .iter()
                .find(|inv| inv["id"] == back["invoice"])
                .expect("issued return");
            books.account("the", "153", d(&back["value"]) - d(&invoice["net"]));
        }
    }

    async fn invoices(&self, expected: &mut Books) -> Vec<Value> {
        let mut docs = vec![];
        let mut tags = BTreeMap::<(String, String), (D, D)>::new();
        // One partner per company and currency lets the single-currency
        // journal distinguish all the foreign balances in this walk.
        let mut open = self
            .list("invoice.receivables", json!({"show": "all"}))
            .await;
        for summary in self.list("invoice.invoices", json!({})).await {
            let inv = self
                .required("invoice.invoice", json!({"id": summary["id"]}))
                .await;
            invoice_totals(&inv);
            if inv["state"] != "issued" {
                continue;
            }
            let (company, rate, cash) = match s(&inv["currency"]) {
                "TRY" => ("the", D::ONE, D::ONE),
                "USD" => ("the", D::new(415, 1), D::new(4275, 2)),
                "EUR" => ("north", D::new(4525, 2), D::new(445, 1)),
                _ => unreachable!(),
            };
            for l in rows(&inv["lines"]) {
                if let Some(tag) = l["declarationTag"].as_str() {
                    let (base, vat) = tags
                        .entry((tag.to_owned(), s(&inv["currency"]).to_owned()))
                        .or_default();
                    *base += d(&l["net"]);
                    *vat += d(&l["vat"]);
                }
            }
            expected.account(company, "391", -money(d(&inv["vat"]) * rate));
            if inv["kind"] != "return" {
                let pos = open
                    .iter()
                    .position(|r| r["id"] == inv["id"])
                    .expect("receivable");
                let r = open.swap_remove(pos);
                for key in ["partner", "currency", "open", "credit", "gross", "paid"] {
                    assert_eq!(inv[key], r[key], "{key} on {}", inv["number"]);
                }
                let gross = d(&inv["gross"]);
                let base = money(gross * rate);
                let mut settled = D::ZERO;
                for p in rows(&inv["payments"]).iter().filter(|p| p["live"] == true) {
                    let held = d(&p["held"]);
                    // Ordinary instalments round the exchange difference on its
                    // own. After a price credit the receipt converts on its own.
                    let amount = if rate == D::ONE || self.after_credit.contains(&p["id"]) {
                        money(held * cash)
                    } else {
                        money(base * (settled + held) / gross) - money(base * settled / gross)
                            + money(held * (cash - rate))
                    };
                    settled += held;
                    expected.account(
                        company,
                        if p["method"] == "cash" { "100" } else { "102" },
                        amount,
                    );
                }
                assert_eq!(d(&inv["paid"]), settled);
                for n in self.notes.iter().filter(|n| n["invoice"] == inv["id"]) {
                    expected.account(company, "391", money(d(&n["vat"]) * rate));
                    settled += d(&n["gross"]);
                }
                assert_eq!(gross - settled, d(&inv["open"]) - d(&inv["credit"]));
                // Settlements take a cumulative share of the rounded base gross.
                let left = if settled >= gross {
                    -money((settled - gross) * rate)
                } else {
                    base - money(base * settled / gross)
                };
                expected.partner(company, "120", &inv["partner"], left);
            }
            docs.push(inv);
        }
        assert!(open.is_empty());
        for o in &self.orders {
            let parts: Vec<_> = docs.iter().filter(|i| i["salesOrder"] == o["id"]).collect();
            if o["prepaymentState"] == "paid" {
                assert_eq!(parts.len(), 2);
                let down = parts
                    .iter()
                    .find(|i| i["kind"] == "down_payment")
                    .expect("advance invoice");
                assert_eq!(Some((d(&down["gross"]), d(&down["paid"]))), self.advance);
            }
            for key in ["net", "vat", "gross"] {
                assert_eq!(
                    parts.iter().map(|i| d(&i[key])).sum::<D>(),
                    d(&o[key]),
                    "order {key}"
                );
            }
        }
        // The declaration report includes tagged issued lines in their own
        // currency. Price notes affect the ledger separately.
        let report = self.required("invoice.tax_by_tag", json!({})).await;
        for r in rows(&report) {
            assert_eq!(
                tags.remove(&(s(&r["tag"]).to_owned(), s(&r["currency"]).to_owned())),
                Some((d(&r["base"]), d(&r["vat"])))
            );
        }
        assert!(tags.is_empty());
        docs
    }

    async fn check(&mut self) {
        self.post().await;
        let mut expected = Books::default();
        let docs = self.invoices(&mut expected).await;
        if !self.bill.is_null() {
            let bill = self
                .required("purchase.supplier_invoice", json!({"id": self.bill}))
                .await;
            expected.partner(
                "the",
                "320",
                &self.supplier,
                d(&bill["credit"]) - d(&bill["open"]),
            );
            expected.account("the", "191", d(&bill["vat"]));
            for payment in rows(&bill["payments"]).iter().filter(|p| p["live"] == true) {
                expected.account("the", "102", -d(&payment["amount"]));
            }
        }
        if !self.session.is_null() {
            let till = self
                .required("pos.session", json!({"id": self.session}))
                .await;
            for (code, key) in [("100", "cash"), ("108", "card"), ("102", "transfer")] {
                expected.account("the", code, d(&till[key]));
            }
            expected.account("the", "391", -d(&till["vat"]));
        }
        self.stock(&docs, &mut expected).await;
        let actual = self.ledger("VUK").await;
        assert_eq!(actual, self.ledger("TFRS_IFRS").await);
        for ((id, _), left) in &expected.partners {
            let statement = self
                .required("accounting.partner_statement", json!({"id": id}))
                .await;
            assert_eq!(d(&statement["closing"]), *left, "partner {id}");
        }
        assert_eq!(actual.partners, expected.partners);
        assert_eq!(
            actual.kit_change, expected.kit_change,
            "kit postings on 153"
        );
        for company in ["the", "north"] {
            for code in ["100", "102", "108", "120", "153", "191", "320", "391"] {
                let key = (company.to_owned(), code.to_owned());
                assert_eq!(
                    actual.accounts.get(&key).copied().unwrap_or_default(),
                    expected.accounts.get(&key).copied().unwrap_or_default(),
                    "{company} {code}"
                );
            }
        }
    }

    async fn switch(&mut self, company: &str) {
        use crate::multi_company_walks::call;
        eprintln!("shell.set_company {company}");
        call(
            &self.server,
            &self.token,
            "shell.set_company",
            json!({"company": company}),
        )
        .await;
        self.owner = Ctx::open(
            &self.server.db,
            &self.server.files,
            self.server.tenant.as_str(),
            &self.token,
        )
        .await
        .unwrap();
    }
}

fn check_value(item: &Value) {
    assert_eq!(
        money(d(&item["qty"]) * d(&item["average"])),
        money(d(&item["value"])),
        "{item}"
    );
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Deliver,
    Pay,
    More,
    Less,
    Move,
    Scrap,
    Make,
    Till,
    Advance,
    Cancel,
    Refund,
    FullCredit,
    PartCredit,
    Collect,
    Post,
}

#[derive(Debug, Clone, Copy)]
enum AdvanceCase {
    Paid,
    PartialRefund,
    FullRefund,
    Manual,
}

async fn sequence(seed: u64, advance: AdvanceCase) {
    eprintln!("seed {seed}, advance {advance:?}");
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::from_seed(RngAlgorithm::ChaCha, &seed.to_le_bytes().repeat(4)),
    );
    let mut draw = |range: std::ops::Range<i64>| range.new_tree(&mut runner).unwrap().current();
    let qty = D::new(draw(1000..4000), 3);
    let price = D::new(draw(1800..3600), 2);
    let first = D::new(draw(4000..15000), 3);
    // Two of twenty units go back at receipt cost. Keep the remaining
    // unit cost a multiple of ten so a thousandth costs whole cents.
    let net = D::from(20 + 180 * draw(1..4));
    let mut y = Year::start().await;
    y.buy(net, first).await;
    let usd = y.partner("USD", "customer").await;
    let local = y.partner("TRY", "customer").await;
    let sale = y.sell(&usd, qty, price).await;
    use Step::*;
    let mut steps = [
        Deliver, Pay, More, Less, Move, Scrap, Make, Till, Advance, Cancel, Refund, FullCredit,
        PartCredit, Collect, Post,
    ];
    steps.sort_by_cached_key(|_| draw(0..100000));
    eprintln!("{steps:?}");
    for step in steps {
        match step {
            Deliver => {
                y.act("stock.ship_order", json!({"order": sale["salesOrder"]}))
                    .await;
            }
            Pay => y.pay_supplier(draw(0..2) == 0).await,
            More => y.count(D::new(draw(1..999), 3)).await,
            Less => y.count(-D::new(draw(1..999), 3)).await,
            Move => {
                y.act(
                    "stock.add_location",
                    json!({"code": "BIN", "name": "Bin", "kind": "internal"}),
                )
                .await;
                y.act(
                    "stock.transfer",
                    json!({"sku": "RAW", "from": "STOCK", "to": "BIN", "qty": "1.25"}),
                )
                .await;
            }
            Scrap => {
                y.act(
                    "stock.scrap",
                    json!({"sku": "RAW", "from": "STOCK", "to": "SCRAP", "qty": "0.500"}),
                )
                .await;
            }
            Make => {
                y.make().await;
                if seed.is_multiple_of(2) {
                    y.deliver_kits(&local).await;
                }
            }
            Till => y.till().await,
            Advance => y.advance(&local, advance).await,
            Cancel => y.cancel(&local).await,
            Refund => {
                let inv = y.invoice(&local, "TRY", qty, price, true).await;
                y.refund(&inv, draw(0..2) == 0).await;
            }
            FullCredit => {
                let inv = y.invoice(&local, "TRY", qty, price, false).await;
                y.credit(&inv, true).await;
            }
            PartCredit => y.credit(&sale, false).await,
            Collect => y.collect(&sale).await,
            Post => y.post().await,
        }
    }
    y.required(
        "identity.add_company",
        json!({"id": "north", "name": "North"}),
    )
    .await;
    y.switch("north").await;
    let euro = y.partner("EUR", "customer").await;
    let inv = y.invoice(&euro, "EUR", qty, price, true).await;
    y.collect(&inv).await;
    let month = &s(&y.day)[..7];
    y.act("accounting.close_period", json!({"id": month})).await;
    y.act(
        "accounting.reopen_period",
        json!({"id": month, "reopenReason": "Final entries"}),
    )
    .await;
    y.switch("the").await;
    y.check().await;
}

#[tokio::test]
async fn books_agree() {
    // 8 sells all the kits and voids the supplier payment.
    for seed in (0..24).step_by(4) {
        sequence(seed, AdvanceCase::Paid).await;
    }
}

#[tokio::test]
async fn books_agree_after_a_partial_advance_refund() {
    // 21 keeps the kits, changes the supplier's price and credits the sale after collection.
    for seed in (1..24).step_by(4) {
        sequence(seed, AdvanceCase::PartialRefund).await;
    }
}

#[tokio::test]
async fn books_agree_after_a_full_advance_refund() {
    for seed in (2..24).step_by(4) {
        sequence(seed, AdvanceCase::FullRefund).await;
    }
}

#[tokio::test]
async fn books_agree_after_a_manual_advance_payment() {
    for seed in (3..24).step_by(4) {
        sequence(seed, AdvanceCase::Manual).await;
    }
}

fn sum(items: &[Value], field: &str) -> D {
    items.iter().map(|r| d(&r[field])).sum()
}

fn balance(row: &Value) -> D {
    d(&row["debit"]) - d(&row["credit"])
}

fn zero<'a>(entries: impl IntoIterator<Item = &'a Value>) {
    let mut net = BTreeMap::<&str, D>::new();
    for entry in entries {
        for line in rows(&entry["lines"]) {
            *net.entry(s(&line["account"])).or_default() += balance(line);
        }
    }
    assert!(!net.is_empty() && net.values().all(D::is_zero), "{net:?}");
}
#[derive(Default, Debug, PartialEq)]
struct Books {
    kit_change: D,
    accounts: BTreeMap<(String, String), D>,
    partners: BTreeMap<(String, String), D>,
}
impl Books {
    fn account(&mut self, company: &str, code: &str, amount: D) {
        *self
            .accounts
            .entry((company.to_owned(), code.to_owned()))
            .or_default() += amount;
    }
    fn partner(&mut self, company: &str, code: &str, id: &Value, amount: D) {
        self.account(company, code, amount);
        *self
            .partners
            .entry((s(id).to_owned(), code.to_owned()))
            .or_default() += amount;
    }
}

fn invoice_totals(inv: &Value) {
    let lines = rows(&inv["lines"]);
    for l in lines {
        assert_eq!(d(&l["net"]) + d(&l["vat"]), d(&l["gross"]), "{l}");
    }
    for field in ["net", "vat", "gross"] {
        let n = sum(lines, field);
        assert_eq!(n, d(&inv[field]), "{field}");
        assert_eq!(money(n), n);
    }
    assert_eq!(sum(rows(&inv["vatByRate"]), "vat"), d(&inv["vat"]));
}

#[tokio::test]
async fn year_turn_tax_tags_ignore_the_journal_close() {
    let y = Year::start().await;
    y.server
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T09:00:00Z").expect("fixed"));
    let partner = y.partner("TRY", "customer").await;
    let invoice = y
        .invoice(&partner, "TRY", D::ONE, D::from(100), false)
        .await;
    assert!(!invoice.is_null());
    let before = y.required("invoice.tax_by_tag", json!({})).await;
    assert!(d(&rows(&before)[0]["vat"]) > D::ZERO);
    y.required("accounting.add_simple_entry",json!({"day":"2026-12-31","description":"Close VAT","debitAccount":"391","creditAccount":"500","amount":"10","yearEnd":"closing"})).await;
    assert_eq!(y.required("invoice.tax_by_tag", json!({})).await, before);
}
