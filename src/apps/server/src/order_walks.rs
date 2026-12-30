//! A sales order through the product's own doors (spec 015): held, shipped
//! and printed, or given back. It lived among the laboratory's walks until
//! the laboratory left the server (spec 207 step 2.4).
#![cfg(test)]

use crate::walk_helpers::*;

/// A sales order through the door (spec 015): confirming it holds stock
/// by stock's after-hook, shipping writes a note that prints as a PDF, and
/// cancelling it then is refused by stock's guard; a second order
/// cancelled before shipping gives back what it held.
#[tokio::test]
async fn a_confirmed_sales_order_screen_changes_after_shipping_and_invoicing() {
    let server = ready().await;
    let owner = server.owner().await;
    let call = |action: &str, context: serde_json::Value| {
        let body = serde_json::json!({ "surfaceId": "", "action": action, "context": context });
        let server = &server;
        let owner = owner.clone();
        async move { server.post(body, Some(&owner)).await }
    };
    let (status, partner) = call(
        "partners.create",
        serde_json::json!({ "name": "Deniz Su", "kind": "customer" }),
    )
    .await;
    assert_eq!(status, 200, "{partner}");
    let (status, made) = call(
        "products.create",
        serde_json::json!({ "sku": "KIT-1", "name": "Calibration kit", "unit": "KG" }),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let (status, received) = call(
        "stock.receive",
        serde_json::json!({ "sku": "KIT-1", "from": "SUPPLIER", "to": "STOCK", "qty": "5" }),
    )
    .await;
    assert_eq!(status, 200, "{received}");

    let order_of = async |qty: &str| {
        let (status, order) = call(
            "sales.create_order",
            serde_json::json!({ "partner": partner["id"] }),
        )
        .await;
        assert_eq!(status, 200, "{order}");
        let (status, line) = call(
            "sales.add_order_line",
            serde_json::json!({ "id": order["id"], "product": "KIT-1", "qty": qty,
                                "unitPrice": "10", "vatCode": "KDV20" }),
        )
        .await;
        assert_eq!(status, 200, "{line}");
        let (status, confirmed) = call(
            "sales.confirm_order",
            serde_json::json!({ "id": order["id"], "version": order["version"] }),
        )
        .await;
        assert_eq!(status, 200, "{confirmed}");
        confirmed
    };

    let first = order_of("2").await;
    let check = async |action: &str, id: &serde_json::Value, expected: &[(&str, bool)]| {
        let (status, screen) = call(action, serde_json::json!({"id":id})).await;
        assert_eq!(status, 200, "{screen}");
        let components = screen[1]["updateComponents"]["components"]
            .as_array()
            .expect("components");
        let data = &screen[2]["updateDataModel"]["value"];
        for &(name, visible) in expected {
            let component = components
                .iter()
                .find(|c| c["id"] == name)
                .expect("control");
            let key = if component.get("unless").is_some() {
                "unless"
            } else {
                "when"
            };
            let path = component[key]["@path"].as_str().expect("visibility");
            assert_eq!(
                data.pointer(path).and_then(|v| v.as_bool()),
                Some(visible != (key == "unless")),
                "{name} at {path}"
            );
        }
    };
    let line = &first["lines"][0]["id"];
    check("screen:sales.order", &first["id"], &[("cancel", true)]).await;
    check(
        "screen:sales.order_line",
        line,
        &[("vat_on_confirmed", true), ("as_sent", false)],
    )
    .await;
    let (status, held) = call(
        "stock.order_delivery",
        serde_json::json!({ "order": first["id"] }),
    )
    .await;
    assert_eq!(status, 200, "{held}");
    assert_eq!(held["lines"][0]["reserved"], "2", "{held}");

    let (status, note) = call(
        "stock.ship_order",
        serde_json::json!({ "order": first["id"] }),
    )
    .await;
    assert_eq!(status, 200, "{note}");
    let pdf = server
        .bytes(
            &format!(
                "/api/v1/export/stock.delivery_sheet?shape=pdf&language=de&about={}",
                note["id"].as_str().expect("a note")
            ),
            &owner,
        )
        .await;
    assert_eq!(&pdf[..5], b"%PDF-", "the delivery note was not printed");

    let (status, _) = call("sales.order", serde_json::json!({ "id": first["id"] })).await;
    assert_eq!(status, 200);
    let (_, now) = call("sales.order", serde_json::json!({ "id": first["id"] })).await;
    let (status, refused) = call(
        "sales.cancel_order",
        serde_json::json!({ "id": first["id"], "version": now["version"] }),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "stock.order_has_shipped", "{refused}");
    check(
        "screen:sales.order",
        &first["id"],
        &[("cancel", false), ("add_product", true)],
    )
    .await;
    let (status, draft) = call(
        "invoice.from_order",
        serde_json::json!({"salesOrder":first["id"]}),
    )
    .await;
    assert_eq!(status, 200, "{draft}");
    check(
        "screen:sales.order",
        &first["id"],
        &[
            ("add_product", false),
            ("add_text", false),
            ("add_matrix", false),
        ],
    )
    .await;
    check(
        "screen:sales.order_line",
        line,
        &[("vat_on_confirmed", false), ("as_sent", true)],
    )
    .await;

    let second = order_of("3").await;
    let (status, cancelled) = call(
        "sales.cancel_order",
        serde_json::json!({ "id": second["id"], "version": second["version"] }),
    )
    .await;
    assert_eq!(status, 200, "{cancelled}");
    let (_, back) = call(
        "stock.order_delivery",
        serde_json::json!({ "order": second["id"] }),
    )
    .await;
    assert_eq!(back["lines"][0]["reserved"], "0", "{back}");
}

/// Sales does not need invoicing: where it is off, its tables are not there
/// to ask, and a confirmed order still opens.
#[tokio::test]
async fn a_confirmed_order_opens_where_invoicing_is_off() {
    let modules = [
        "sales", "stock", "partners", "products", "uom", "tax", "currency",
    ]
    .map(String::from);
    let server = ready_with_modules(None, Some(&modules)).await;
    let owner = server.owner().await;
    let call = |action: &str, context: serde_json::Value| {
        let body = serde_json::json!({ "surfaceId": "", "action": action, "context": context });
        let server = &server;
        let owner = owner.clone();
        async move { server.post(body, Some(&owner)).await }
    };
    let (status, partner) = call(
        "partners.create",
        serde_json::json!({ "name": "Deniz Su", "kind": "customer" }),
    )
    .await;
    assert_eq!(status, 200, "{partner}");
    let (status, order) = call(
        "sales.create_order",
        serde_json::json!({ "partner": partner["id"] }),
    )
    .await;
    assert_eq!(status, 200, "{order}");
    let (status, line) = call(
        "sales.add_order_line",
        serde_json::json!({ "id": order["id"], "description": "A day's visit", "qty": "1",
                            "unitPrice": "10", "vatCode": "KDV20" }),
    )
    .await;
    assert_eq!(status, 200, "{line}");
    let (status, confirmed) = call(
        "sales.confirm_order",
        serde_json::json!({ "id": order["id"], "version": order["version"] }),
    )
    .await;
    assert_eq!(status, 200, "{confirmed}");
    let (status, read) = call("sales.order", serde_json::json!({ "id": order["id"] })).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["cancellable"], true, "{read}");
    assert_eq!(read["takesLines"], true, "{read}");
    let (status, one) = call(
        "sales.order_line",
        serde_json::json!({ "id": read["lines"][0]["id"] }),
    )
    .await;
    assert_eq!(status, 200, "{one}");
    assert_eq!(one["vatEditable"], true, "{one}");
}

/// A trial that ended leaves invoicing to read. The customer's tax card is
/// read with it, though the list it offers is written the first time.
#[tokio::test]
async fn a_partner_s_tax_card_opens_while_invoicing_is_read_only() {
    let server = ready().await;
    let owner = server.owner().await;
    let call = |action: &str, context: serde_json::Value| {
        let body = serde_json::json!({ "surfaceId": "", "action": action, "context": context });
        let server = &server;
        let owner = owner.clone();
        async move { server.post(body, Some(&owner)).await }
    };
    let (status, partner) = call(
        "partners.create",
        serde_json::json!({ "name": "Deniz Su", "kind": "customer" }),
    )
    .await;
    assert_eq!(status, 200, "{partner}");
    xlarge_platform::entitlement::mark_read_only(
        &server.db.platform().await.expect("the platform's store"),
        "acme",
        &["invoice".into()],
    )
    .await
    .expect("read only");
    let (status, refused) = call(
        "invoice.save_fiscal_position",
        serde_json::json!({ "name": "Somewhere", "country": "DE" }),
    )
    .await;
    assert_eq!(
        refused["code"], "entitlement.read_only",
        "{status} {refused}"
    );
    let id = serde_json::json!({ "id": partner["id"] });
    let (status, card) = call("invoice.partner_fiscal", id).await;
    assert_eq!(status, 200, "{card}");
    let (status, list) = call("invoice.fiscal_positions", serde_json::json!({})).await;
    assert_eq!(status, 200, "{list}");
}
