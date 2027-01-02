//! Submit the fields offered by the screen, with numbers as typed.
use super::terms::{call, counted, done};
use crate::walk_helpers::*;
use serde_json::{Value, json};

fn components(screen: &Value) -> &[Value] {
    screen[1]["updateComponents"]["components"]
        .as_array()
        .expect("components")
}
fn model(screen: &Value) -> &Value {
    &screen[2]["updateDataModel"]["value"]
}
fn path(binding: &Value) -> &str {
    binding
        .as_str()
        .or_else(|| binding["@path"].as_str())
        .expect("a binding")
}
fn offered<'a>(screen: &'a Value, action: &str) -> Vec<&'a Value> {
    components(screen)
        .iter()
        .filter(|c| {
            let set =
                |binding: &Value| model(screen).pointer(path(binding)) == Some(&Value::Bool(true));
            (c["submit"] == action || c["action"] == action)
                && c.get("when").is_none_or(set)
                && !c.get("unless").is_some_and(set)
        })
        .collect()
}

pub(crate) const GOODS_DAY: &str = "2026-10-01";

pub(crate) async fn order_to_ship(server: &Fixture, owner: &str, carrier: bool) -> Value {
    let act = async |name: &str, input| done(server, owner, name, input).await;
    let sku = if carrier {
        "WITH-CARRIER"
    } else {
        "NO-CARRIER"
    };
    let customer = act(
        "partners.create",
        json!({"name":"Delivery customer","kind":"customer"}),
    )
    .await;
    act(
        "products.create",
        json!({"sku":sku,"name":"Box","unit":"KG"}),
    )
    .await;
    act(
        "stock.receive",
        json!({"sku":sku,"qty":"1","from":"SUPPLIER","to":"STOCK","movedOn":GOODS_DAY}),
    )
    .await;
    if carrier {
        let service = act(
            "products.create",
            json!({"sku":"FREIGHT-SVC","name":"Freight","kind":"service","unit":"KG"}),
        )
        .await;
        act(
            "sales.set_price",
            json!({"id":format!("product:{}",service["id"].as_str().unwrap()),"price":"10","vat":"KDV20"}),
        )
        .await;
        act(
            "stock.save_carrier",
            json!({"code":"BOXCO","name":"Courier","product":"FREIGHT-SVC"}),
        )
        .await;
    }
    let order = act("sales.create_order", json!({"partner":customer["id"]})).await;
    let id = &order["id"];
    act(
        "sales.add_order_line",
        json!({"id":id,"product":sku,"qty":"1","unitPrice":"20","vatCode":"KDV20"}),
    )
    .await;
    if carrier {
        act("stock.charge_shipping", json!({"id":id,"carrier":"BOXCO"})).await;
    }
    let now = act("sales.order", json!({"id":id})).await;
    act(
        "sales.confirm_order",
        json!({"id":id,"version":now["version"]}),
    )
    .await;
    id.clone()
}

/// A stocktake difference that waits for a yes, and the row that opens its card
/// for the owner: among their own requests where they asked for it, among those
/// they may decide where somebody else did. The workspace asks a manager about
/// one (`ensure_default_policy`).
pub(crate) async fn request_that_waits(server: &Fixture, owner: &str, own: bool) -> Value {
    let act = async |name: &str, input| done(server, owner, name, input).await;
    let (sku, list) = if own {
        ("OWN-COUNT", "approvals.mine")
    } else {
        ("COLLEAGUE-COUNT", "approvals.inbox")
    };
    act(
        "products.create",
        json!({"sku":sku,"name":"Counted","unit":"KG"}),
    )
    .await;
    let manager = server.joins(Role::Manager).await;
    let asker = if own { owner } else { &manager };
    let asked = done(
        server,
        asker,
        "stock.ask_to_adjust",
        json!({"sku":sku,"from":"COUNT","to":"STOCK","qty":"2"}),
    )
    .await;
    let rows = act(list, json!({})).await;
    let row = rows["rows"]
        .as_array()
        .expect("requests")
        .iter()
        .find(|row| row["request"] == asked["request"])
        .unwrap_or_else(|| panic!("{list} leaves out {asked}: {rows}"));
    assert_eq!(row["state"], "pending", "{row}");
    row["id"].clone()
}

#[tokio::test]
async fn stock_shipping_screen_asks_for_the_consignment_only_with_a_carrier() {
    let server = ready().await;
    server.db.set_clock(
        xlarge_platform::clock::Clock::fixed("2026-10-02T09:00:00Z").expect("fixed test clock"),
    );
    let owner = server.owner().await;
    let act = async |name: &str, input| done(&server, &owner, name, input).await;
    for carrier in [false, true] {
        let id = order_to_ship(&server, &owner, carrier).await;
        let screen = act("screen:sales.order", json!({"id":id})).await;
        let senders = offered(&screen, "stock.ship_order");
        assert_eq!(senders.len(), 1);
        let sender = senders[0];
        let mut input = json!({"id":id});
        assert_eq!(sender["component"], "Form");
        let children = sender["children"].as_array().unwrap();
        assert_eq!(children.len(), if carrier { 3 } else { 1 });
        for field in components(&screen)
            .iter()
            .filter(|c| children.contains(&c["id"]))
        {
            let name = field["field"].as_str().unwrap();
            if name == "movedOn" {
                assert_eq!(field["input"], "date");
                assert_ne!(field["checks"], json!(["required"]));
                input[name] = json!(GOODS_DAY);
            } else {
                assert!(carrier);
                assert_eq!(field["checks"], json!(["required"]));
                input[name] = json!(match name {
                    "weightKg" => "1.5",
                    "parcels" => "2",
                    _ => panic!("{field}"),
                });
            }
        }
        assert_eq!(input["movedOn"], GOODS_DAY);
        let note = act("stock.ship_order", input).await;
        assert_eq!(note["shippedOn"], GOODS_DAY);
        if carrier {
            assert_eq!(note["weightKg"], "1.5");
            assert_eq!(note["parcels"], 2);
            assert_eq!(note["carrier"], "BOXCO");
        }
    }
}

#[tokio::test]
async fn purchase_offer_screen_prices_further_products_in_request_order() {
    let server = ready().await;
    let owner = server.owner().await;
    let act = async |name: &str, input| done(&server, &owner, name, input).await;
    let supplier = act(
        "partners.create",
        json!({"name":"Workshop","kind":"supplier"}),
    )
    .await;
    for (sku, name) in [("T", "Tin"), ("Z", "Zinc"), ("A", "Aluminium")] {
        act(
            "products.create",
            json!({"sku":sku,"name":name,"unit":"KG"}),
        )
        .await;
    }
    for extra in [false, true] {
        let mut rfq = act("purchase.add_rfq", json!({"product":"T","qty":"2"})).await;
        if extra {
            for sku in ["Z", "A"] {
                rfq = act(
                    "purchase.add_rfq_line",
                    json!({"id":rfq["id"],"version":rfq["version"],"product":sku,"qty":"1"}),
                )
                .await;
            }
        }
        act(
            "purchase.open_rfq",
            json!({"id":rfq["id"],"version":rfq["version"]}),
        )
        .await;
        let screen = act("screen:purchase.rfq", json!({"id":rfq["id"]})).await;
        let form = offered(&screen, "purchase.add_quote")[0];
        let boxes = model(&screen)
            .pointer(path(&form["boxes"]))
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(form["boxesField"], "linePrices");
        let mut input = json!({"id":rfq["id"],"partner":supplier["id"],"unitPrice":"8"});
        let prices: Vec<_> = boxes
            .iter()
            .map(|b| {
                assert_eq!(b["input"], "decimal");
                assert_eq!(b["checks"], json!([]));
                match b["label"].as_str().unwrap() {
                    "Zinc" => "3.25",
                    "Aluminium" => "0",
                    _ => panic!("{b}"),
                }
            })
            .collect();
        assert_eq!(prices.len(), if extra { 2 } else { 0 });
        input[form["boxesField"].as_str().unwrap()] = json!(prices);
        let quote = act("purchase.add_quote", input).await;
        assert_eq!(
            quote["linePrices"],
            if extra {
                json!(["3.25", "0"])
            } else {
                json!([])
            }
        );
        if extra {
            let partial = act(
                "purchase.add_quote",
                json!({
                    "id":rfq["id"], "partner":supplier["id"],
                    "unitPrice":null, "linePrices":[null,"0"], "discount":"10"
                }),
            )
            .await;
            assert_eq!(partial["linePrices"], json!([null, "0"]));
            assert_eq!(partial["cheapest"], false);
            assert_eq!(partial["discount"], "10");
            for sku in ["T", "Z", "A"] {
                act(
                    "purchase.set_supplier_price",
                    json!({"product":sku,"partner":supplier["id"],"unitPrice":"15","minQty":"1"}),
                )
                .await;
            }
            act("purchase.award", json!({"id":partial["id"]})).await;
            let screen = act("screen:purchase.rfq", json!({"id":rfq["id"]})).await;
            let orders = offered(&screen, "purchase.order_from_rfq");
            assert_eq!(orders.len(), 1);
            assert_eq!(orders[0]["component"], "Form");
            let picker = components(&screen)
                .iter()
                .find(|c| c["field"] == "vatCode")
                .unwrap();
            assert_eq!(picker["checks"], json!(["required"]));
            assert!(picker.get("default").is_none());
            let order = act(
                "purchase.order_from_rfq",
                json!({"id":rfq["id"],"vatCode":"KDV20A"}),
            )
            .await;
            assert_eq!(order["lines"][0]["vatCode"], "KDV20A");
            assert_eq!(order["lines"][0]["listPriceUsed"], true);
            assert_eq!(order["lines"][1]["unitPrice"], "15");
            assert_eq!(order["lines"][2]["unitPrice"], "0");
        }
    }
}

#[tokio::test]
async fn stock_difference_screen_checks_tracking_before_asking_and_posts_the_chosen_size() {
    let server = ready().await;
    let owner = server.owner().await;
    let act = async |name: &str, input| done(&server, &owner, name, input).await;
    let handle = server.db.tenant(&server.tenant).await.unwrap();
    xlarge_platform::approval::ensure_default_policy(&handle, "stock.adjustment", &["manager"])
        .await
        .unwrap();
    let manager = server.joins(Role::Manager).await;
    let product = act(
        "products.create",
        json!({"sku":"KIT","name":"Kit","unit":"KG"}),
    )
    .await;
    let size = act(
        "products.add_attribute",
        json!({"name":"Size","values":["M"]}),
    )
    .await;
    act(
        "products.set_attributes",
        json!({"id":product["id"],"version":product["version"],"attributes":[size["id"]]}),
    )
    .await;
    let variant = act(
        "products.add_variant",
        json!({"product":product["id"],"code":"KIT-M","values":[size["values"][0]["id"]]}),
    )
    .await;
    act("stock.keep_in_batches", json!({"sku":"KIT","batches":true})).await;
    act("stock.find_or_create_lot", json!({"sku":"KIT","code":"S1"})).await;
    let screen = act("screen:stock.adjust_form", json!({})).await;
    let action = components(&screen)
        .iter()
        .find(|c| c["component"] == "Wizard")
        .unwrap()["submit"]
        .as_str()
        .unwrap();
    let mut input = json!({"sku":"KIT","from":"COUNT","to":"STOCK","qty":"2"});
    let refused = async |input: Value, code: &str, field: &str| {
        let (status, answer) = call(&server, &manager, action, input).await;
        assert_ne!(status, 200, "{answer}");
        assert_eq!(answer["code"], code, "{answer}");
        assert_eq!(answer["field"], field);
    };
    refused(input.clone(), "stock.lot_required", "lot").await;
    for name in ["lot", "variant"] {
        let field = components(&screen)
            .iter()
            .find(|c| c["field"] == name)
            .expect("tracking field");
        let when = path(&field["when"]).replace("{sku}", "KIT");
        assert_eq!(model(&screen).pointer(&when), Some(&json!(true)));
    }
    act(
        "stock.find_or_create_lot",
        json!({"sku":"KIT","code":"OLD","expiresOn":"2001-01-01"}),
    )
    .await;
    let mut expired = input.clone();
    expired["lot"] = json!("OLD");
    expired["to"] = json!("PRODUCTION");
    refused(expired, "stock.lot_expired", "lot").await;
    let mut transit = input.clone();
    transit["lot"] = json!("S1");
    transit["to"] = json!("TRANSIT");
    refused(transit, "stock.transit_moves_only_by_a_transfer", "to").await;
    act("stock.keep_by_serial", json!({"sku":"KIT","serials":true})).await;
    refused(input.clone(), "stock.serials_needed", "lot").await;
    input["lot"] = json!("S1");
    refused(input.clone(), "stock.serial_is_one_unit", "qty").await;
    input["qty"] = json!("1");
    input["variant"] = json!("missing");
    refused(input.clone(), "stock.no_such_variant", "variant").await;
    assert_eq!(
        counted(
            &server,
            "SELECT id FROM approval_request WHERE subject = 'stock.adjustment'"
        )
        .await,
        0
    );
    input["variant"] = variant["id"].clone();
    done(&server, &manager, action, input.clone()).await;
    let inbox = act("approvals.inbox", json!({})).await;
    act(
        "approvals.decide",
        json!({"step":inbox["rows"][0]["id"],"decision":"approved"}),
    )
    .await;
    let posted = "SELECT id FROM stock_move WHERE reason = 'adjustment'
                  AND variant.code = 'KIT-M' AND lot.code = 'S1'";
    assert_eq!(counted(&server, posted).await, 2);
    refused(input.clone(), "stock.serial_on_a_shelf", "lot").await;
    input["from"] = json!("STOCK");
    input["to"] = json!("COUNT");
    input["variant"] = Value::Null;
    refused(input.clone(), "stock.lot_would_go_negative", "qty").await;
    input["variant"] = variant["id"].clone();
    done(&server, &manager, action, input).await;
}

#[tokio::test]
async fn payment_screen_offers_paytr_only_while_the_invoice_is_due() {
    use xlarge_module_payment::paytr_fake as fake;
    let server = ready().await;
    server.sells().await;
    let owner = server.owner().await;
    let act = async |name: &str, input| done(&server, &owner, name, input).await;
    act("payment.save",json!({"kind":"paytr","enabled":true,"live":false,"version":0,"storeNumber":fake::STORE,"apiKey":fake::KEY,"merchantSalt":fake::SALT})).await;
    let customer = act(
        "partners.create",
        json!({"name":"Shop","kind":"customer","firstName":"Alex","familyName":"Test"}),
    )
    .await;
    for cancel in [false, true] {
        let invoice = act("invoice.create", json!({"partner":customer["id"]})).await;
        let id = &invoice["id"];
        let check = async |due: bool| {
            let screen = act("screen:invoice.invoice", json!({"id":id})).await;
            assert_eq!(
                offered(&screen, "payment.open_paytr_link").len(),
                usize::from(due)
            );
        };
        act(
            "invoice.add_line",
            json!({"id":id,"description":"Parts","qty":"1","unitPrice":"10","vatCode":"KDV20"}),
        )
        .await;
        check(false).await;
        let now = act("invoice.invoice", json!({"id":id})).await;
        act("invoice.issue", json!({"id":id,"version":now["version"]})).await;
        check(true).await;
        if cancel {
            let now = act("invoice.invoice", json!({"id":id})).await;
            act("invoice.cancel", json!({"id":id,"version":now["version"]})).await;
        } else {
            for amount in ["2", "10"] {
                act("invoice.record_payment",json!({"id":id,"amount":amount,"method":"cash","paidOn":chrono::Utc::now().date_naive()})).await;
                check(amount == "2").await;
            }
        }
        check(false).await;
    }
}
