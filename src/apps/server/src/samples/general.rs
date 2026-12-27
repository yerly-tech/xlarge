//! The general kind of business in a convincing working day: customers, suppliers,
//! products with prices, a deal, stock, quotes, three months of invoices with
//! payments, a week of appointments, activities and approvals. Every row is
//! written through the actions of the product, in the language of the visitor.

use std::collections::BTreeMap;
use std::str::FromStr;

use chrono::{Duration, NaiveDate};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Opened, Role};
use xlarge_platform::money::Rounding;
use xlarge_platform::registry::Registry;

use super::{Age, apply_age, in_language};

const TRADE: &str = include_str!("../../samples/general_trade.toml");
const COLLEAGUE_EMAIL: &str = "manager.demo@example.com";

struct Day<'a> {
    registry: &'a Registry,
    language: &'a str,
    today: NaiveDate,
    written: usize,
}

impl Day<'_> {
    async fn call(&mut self, ctx: &Ctx, action: &str, input: Value) -> Result<Value> {
        if !ctx.may_use(action) {
            return Err(AppError::new("entitlement.not_enabled").with("action", action));
        }
        let answer = Box::pin(self.registry.call(ctx, action, input)).await?;
        self.written += 1;
        Ok(answer)
    }

    async fn age(
        &mut self,
        owner: &Ctx,
        table: &str,
        id: &str,
        fields: &[(&str, &str)],
    ) -> Result<()> {
        let mut set = toml::Table::new();
        for (field, value) in fields {
            set.insert(
                (*field).to_string(),
                toml::Value::String((*value).to_string()),
            );
        }
        let age = Age {
            table: table.to_string(),
            module: None,
            ids: toml::Value::String(id.to_string()),
            set,
        };
        self.written += apply_age(owner, &age, self.today, &BTreeMap::new()).await?;
        Ok(())
    }
}

struct Product {
    sku: String,
    id: String,
    price: Decimal,
    price_text: String,
}

fn field<'a>(row: &'a toml::Value, name: &str) -> Option<&'a toml::Value> {
    match row {
        toml::Value::Table(table) => table.get(name),
        _ => None,
    }
}

fn rows<'a>(data: &'a toml::Value, key: &str) -> &'a [toml::Value] {
    match field(data, key) {
        Some(toml::Value::Array(items)) => items.as_slice(),
        _ => &[],
    }
}

fn say(value: Option<&toml::Value>, language: &str) -> String {
    match value {
        Some(value) => match in_language(value, language) {
            Value::String(text) => text,
            _ => String::new(),
        },
        None => String::new(),
    }
}

fn say_field(row: &toml::Value, name: &str, language: &str) -> String {
    say(field(row, name), language)
}

fn id_of(value: &Value) -> Result<String> {
    value
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AppError::internal("demo.sample_record_missing"))
}

fn version_of(value: &Value) -> Result<i64> {
    value
        .get("version")
        .and_then(Value::as_i64)
        .ok_or_else(|| AppError::internal("demo.sample_record_missing"))
}

fn money(amount: Decimal) -> String {
    let mut rounded = Rounding::HalfUp.apply(amount, 2);
    rounded.rescale(2);
    rounded.to_string()
}

fn day_before(today: NaiveDate, days: i64) -> String {
    (today - Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

fn day_after(today: NaiveDate, days: i64) -> String {
    (today + Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

async fn colleague(owner: &Ctx, language: &str) -> Result<(Ctx, String)> {
    let user = identity::create_user(
        owner.handle(),
        NewUser {
            email: COLLEAGUE_EMAIL.to_string(),
            name: "Manager".to_string(),
            role: Role::Manager,
            password: None,
        },
    )
    .await?;
    let grant = match identity::sign_in_vouched_for(owner.handle(), &user).await? {
        Opened::Session(grant) => grant,
        Opened::Waiting(_) => return Err(AppError::internal("demo.second_step")),
    };
    let ctx = Ctx::open(
        owner.db(),
        owner.files(),
        owner.tenant().as_str(),
        &grant.token,
    )
    .await?
    .with_language(language);
    Ok((ctx, grant.token))
}

/// Sow the extended day of the general kind after its first rows and history.
pub(crate) async fn sow(
    owner: &Ctx,
    registry: &Registry,
    language: &str,
    today: NaiveDate,
    saved: &BTreeMap<String, Value>,
) -> Result<usize> {
    let data: toml::Value =
        toml::from_str(TRADE).map_err(|_| AppError::internal("demo.samples_unreadable"))?;
    let (manager, token) = colleague(owner, language).await?;
    let mut day = Day {
        registry,
        language,
        today,
        written: 0,
    };
    let result = Box::pin(sow_day(&mut day, owner, &manager, &data, saved)).await;
    identity::revoke_token(owner.handle(), &token).await?;
    result
}

async fn sow_day(
    day: &mut Day<'_>,
    owner: &Ctx,
    manager: &Ctx,
    data: &toml::Value,
    saved: &BTreeMap<String, Value>,
) -> Result<usize> {
    let language = day.language;
    let word = |name: &str| {
        field(data, "word")
            .map(|words| say_field(words, name, language))
            .unwrap_or_default()
    };

    let mut customers = Vec::new();
    for row in rows(data, "customer") {
        let made = day
            .call(
                owner,
                "partners.create",
                json!({
                    "name": say_field(row, "name", language),
                    "kind": "customer",
                    "firstName": field(row, "firstName").and_then(toml::Value::as_str),
                    "familyName": field(row, "familyName").and_then(toml::Value::as_str),
                    "email": say_field(row, "email", language),
                    "city": say_field(row, "city", language),
                    "country": "TR",
                }),
            )
            .await?;
        let id = id_of(&made)?;
        if customers.len() < 6 {
            day.call(
                owner,
                "partners.set_auto_post",
                json!({ "id": id, "version": version_of(&made)?, "autoPost": true }),
            )
            .await?;
        }
        customers.push(id);
    }

    let mut suppliers = Vec::new();
    for row in rows(data, "supplier") {
        let made = day
            .call(
                owner,
                "partners.create",
                json!({
                    "name": say_field(row, "name", language),
                    "kind": "supplier",
                    "email": say_field(row, "email", language),
                    "city": say_field(row, "city", language),
                    "country": "TR",
                }),
            )
            .await?;
        suppliers.push(id_of(&made)?);
    }

    let mut products = Vec::new();
    for (sku, price) in [
        ("URUN-1", "35.00"),
        ("URUN-2", "12.50"),
        ("URUN-3", "28.00"),
    ] {
        let found = day
            .call(owner, "products.scan", json!({ "code": sku }))
            .await?;
        let id = id_of(&found)?;
        day.call(
            owner,
            "sales.set_price",
            json!({ "id": format!("product:{id}"), "price": price, "vat": "KDV20" }),
        )
        .await?;
        products.push(Product {
            sku: sku.to_string(),
            id,
            price: Decimal::from_str(price).unwrap_or_default(),
            price_text: price.to_string(),
        });
    }
    for row in rows(data, "product") {
        let sku = say_field(row, "sku", language);
        let price_text = say_field(row, "price", language);
        let made = day
            .call(
                owner,
                "products.create",
                json!({
                    "sku": sku,
                    "name": say_field(row, "name", language),
                    "unit": "PCS",
                }),
            )
            .await?;
        let id = id_of(&made)?;
        day.call(
            owner,
            "sales.set_price",
            json!({ "id": format!("product:{id}"), "price": price_text, "vat": "KDV20" }),
        )
        .await?;
        products.push(Product {
            sku,
            id,
            price: Decimal::from_str(&price_text).unwrap_or_default(),
            price_text,
        });
    }

    if owner.may_use("crm.open_deal") {
        for (at, row) in rows(data, "deal").iter().enumerate() {
            let partner = customers
                .get(at % customers.len().max(1))
                .cloned()
                .unwrap_or_default();
            day.call(
                owner,
                "crm.open_deal",
                json!({
                    "title": say_field(row, "title", language),
                    "partner": partner,
                    "amount": say_field(row, "amount", language),
                }),
            )
            .await?;
        }
    }

    let stock_receipts: [(usize, &str); 10] = [
        (3, "12"),
        (4, "25"),
        (5, "18"),
        (6, "40"),
        (7, "15"),
        (8, "22"),
        (9, "30"),
        (10, "14"),
        (11, "20"),
        (12, "16"),
    ];
    for (at, qty) in stock_receipts {
        let Some(product) = products.get(at) else {
            continue;
        };
        let value =
            money(product.price * Decimal::from_str(qty).unwrap_or_default() * Decimal::new(6, 1));
        day.call(
            owner,
            "stock.receive",
            json!({
                "sku": product.sku,
                "from": "SUPPLIER",
                "to": "STOCK",
                "qty": qty,
                "value": value,
                "reference": word("opening_stock"),
            }),
        )
        .await?;
    }
    for (at, qty) in [(3usize, "9"), (5usize, "4")] {
        if let Some(product) = products.get(at) {
            day.call(
                owner,
                "stock.issue",
                json!({
                    "sku": product.sku,
                    "from": "STOCK",
                    "to": "PRODUCTION",
                    "qty": qty,
                    "reference": word("workshop_issue"),
                }),
            )
            .await?;
        }
    }
    if owner.may_use("stock.set_product_stock") {
        for at in [1usize, 3] {
            if let Some(product) = products.get(at) {
                day.call(
                    owner,
                    "stock.set_product_stock",
                    json!({ "id": product.id, "reorderPoint": "10" }),
                )
                .await?;
                day.call(
                    owner,
                    "stock.set_reorder_rule",
                    json!({ "sku": product.sku, "minQty": "10", "maxQty": "50" }),
                )
                .await?;
            }
        }
    }

    let quote_note = rows(data, "quote_note")
        .first()
        .map(|row| say_field(row, "text", language))
        .unwrap_or_default();
    let quote_plans = [
        (0usize, 3usize, "2", "revise"),
        (1, 4, "3", "sent"),
        (2, 5, "1", "accepted"),
        (3, 6, "4", "rejected"),
    ];
    for (customer, product_at, qty, path) in quote_plans {
        let Some(partner) = customers.get(customer % customers.len().max(1)) else {
            continue;
        };
        let Some(product) = products.get(product_at) else {
            continue;
        };
        let valid_until = day_after(day.today, 21);
        let made = day
            .call(
                owner,
                "sales.create_quote",
                json!({
                    "partner": partner,
                    "validUntil": valid_until,
                    "note": quote_note,
                }),
            )
            .await?;
        let id = id_of(&made)?;
        let version = version_of(&made)?;
        day.call(
            owner,
            "sales.add_line",
            json!({
                "id": id,
                "product": product.sku,
                "qty": qty,
                "unitPrice": product.price_text,
                "vatCode": "KDV20",
            }),
        )
        .await?;
        let sent = day
            .call(owner, "sales.send", json!({ "id": id, "version": version }))
            .await?;
        let sent_version = version_of(&sent)?;
        match path {
            "revise" => {
                day.call(
                    owner,
                    "sales.revise",
                    json!({ "id": id, "version": sent_version }),
                )
                .await?;
            }
            "accepted" => {
                day.call(
                    owner,
                    "sales.accept",
                    json!({ "id": id, "version": sent_version }),
                )
                .await?;
            }
            "rejected" => {
                day.call(
                    owner,
                    "sales.reject",
                    json!({ "id": id, "version": sent_version }),
                )
                .await?;
            }
            _ => {}
        }
    }

    struct SalePlan {
        customer: usize,
        product: usize,
        qty: &'static str,
        issued_days_ago: i64,
        due_days_ago: i64,
        payments: &'static [(&'static str, i64)],
    }
    let sale_plans = [
        SalePlan {
            customer: 0,
            product: 3,
            qty: "8",
            issued_days_ago: 96,
            due_days_ago: 66,
            payments: &[("full", 90)],
        },
        SalePlan {
            customer: 1,
            product: 4,
            qty: "12",
            issued_days_ago: 88,
            due_days_ago: 58,
            payments: &[],
        },
        SalePlan {
            customer: 2,
            product: 5,
            qty: "4",
            issued_days_ago: 45,
            due_days_ago: 15,
            payments: &[("half", 30)],
        },
        SalePlan {
            customer: 3,
            product: 6,
            qty: "10",
            issued_days_ago: 30,
            due_days_ago: 0,
            payments: &[],
        },
        SalePlan {
            customer: 4,
            product: 7,
            qty: "1",
            issued_days_ago: 12,
            due_days_ago: -18,
            payments: &[("full", 5)],
        },
        SalePlan {
            customer: 5,
            product: 8,
            qty: "20",
            issued_days_ago: 3,
            due_days_ago: 0,
            payments: &[("full", 0)],
        },
    ];
    let mut drafted: Vec<String> = Vec::new();
    for plan in &sale_plans {
        let Some(partner) = customers.get(plan.customer % customers.len().max(1)) else {
            continue;
        };
        let Some(product) = products.get(plan.product) else {
            continue;
        };
        let payment_days = plan.issued_days_ago - plan.due_days_ago;
        let made = day
            .call(
                owner,
                "invoice.create",
                json!({
                    "partner": partner,
                    "paymentDays": payment_days,
                }),
            )
            .await?;
        let id = id_of(&made)?;
        let version = version_of(&made)?;
        day.call(
            owner,
            "invoice.add_line",
            json!({
                "id": id,
                "product": product.sku,
                "qty": plan.qty,
                "unitPrice": product.price_text,
                "vatCode": "KDV20",
            }),
        )
        .await?;
        let issued = day_before(day.today, plan.issued_days_ago);
        let due = day_before(day.today, plan.due_days_ago);
        day.age(owner, "invoice", &id, &[("due_on", &due)]).await?;
        let next_version = version + 1;
        if owner.may_use("accounting.autopost") {
            day.call(
                owner,
                "invoice.set_autopost",
                json!({
                    "id": id,
                    "version": next_version,
                    "autoPost": "at_date",
                    "postOn": issued,
                }),
            )
            .await?;
        } else {
            day.call(
                owner,
                "invoice.issue",
                json!({ "id": id, "version": next_version }),
            )
            .await?;
        }
        drafted.push(id);
    }
    if owner.may_use("accounting.autopost") && !drafted.is_empty() {
        day.call(owner, "accounting.autopost", json!({})).await?;
    }
    for (plan_at, plan) in sale_plans.iter().enumerate() {
        let Some(id) = drafted.get(plan_at) else {
            continue;
        };
        let Some(product) = products.get(plan.product) else {
            continue;
        };
        let gross =
            Decimal::from_str(plan.qty).unwrap_or_default() * product.price * Decimal::new(120, 2);
        for (at, (fraction, paid_days_ago)) in plan.payments.iter().enumerate() {
            let amount = match *fraction {
                "half" => gross / Decimal::from(2),
                _ => gross,
            };
            let method = ["transfer", "card", "cash"][(plan.customer + at) % 3];
            day.call(
                owner,
                "invoice.record_payment",
                json!({
                    "id": id,
                    "paidOn": day_before(day.today, *paid_days_ago),
                    "amount": money(amount),
                    "method": method,
                    "reference": word("payment"),
                }),
            )
            .await?;
        }
    }

    struct PurchasePlan {
        supplier: usize,
        product: usize,
        qty: &'static str,
        unit_price: &'static str,
        invoice_number: &'static str,
        invoice_days_ago: i64,
        payment: (&'static str, i64),
    }
    let purchase_plans = [
        PurchasePlan {
            supplier: 0,
            product: 12,
            qty: "20",
            unit_price: "6.50",
            invoice_number: "ANA-2026-0001",
            invoice_days_ago: 95,
            payment: ("full", 90),
        },
        PurchasePlan {
            supplier: 1,
            product: 13,
            qty: "15",
            unit_price: "27.50",
            invoice_number: "MAR-2026-0002",
            invoice_days_ago: 62,
            payment: ("half", 45),
        },
        PurchasePlan {
            supplier: 2,
            product: 14,
            qty: "10",
            unit_price: "18.00",
            invoice_number: "EGE-2026-0003",
            invoice_days_ago: 8,
            payment: ("full", 0),
        },
    ];
    for plan in purchase_plans {
        let Some(supplier) = suppliers.get(plan.supplier % suppliers.len().max(1)) else {
            continue;
        };
        let Some(product) = products.get(plan.product) else {
            continue;
        };
        let order = day
            .call(
                owner,
                "purchase.create_order",
                json!({ "partner": supplier, "note": word("supplier_purchase") }),
            )
            .await?;
        let order_id = id_of(&order)?;
        let order_version = version_of(&order)?;
        let line = day
            .call(
                owner,
                "purchase.add_line",
                json!({
                    "id": order_id,
                    "product": product.sku,
                    "qty": plan.qty,
                    "unitPrice": plan.unit_price,
                    "vatCode": "KDV20A",
                }),
            )
            .await?;
        let line_id = id_of(&line)?;
        day.call(
            owner,
            "purchase.submit",
            json!({ "id": order_id, "version": order_version }),
        )
        .await?;
        let inbox = day
            .registry
            .call(manager, "approvals.inbox", json!({ "limit": 100 }))
            .await?;
        let step = inbox
            .get("rows")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter()
                    .find(|row| {
                        row.get("subject").and_then(Value::as_str) == Some("purchase.order")
                    })
                    .and_then(|row| row.get("id").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .ok_or_else(|| AppError::internal("demo.sample_record_missing"))?;
        let decided = day
            .call(
                manager,
                "approvals.decide",
                json!({ "step": step, "decision": "approved" }),
            )
            .await?;
        if decided.get("outcome").and_then(Value::as_str) != Some("approved") {
            return Err(AppError::internal("demo.sample_record_missing"));
        }
        day.call(
            owner,
            "purchase.receive",
            json!({
                "id": line_id,
                "qty": plan.qty,
                "place": "STOCK",
            }),
        )
        .await?;
        let bill = day
            .call(
                owner,
                "purchase.enter_invoice",
                json!({
                    "id": order_id,
                    "number": plan.invoice_number,
                    "day": day_before(day.today, plan.invoice_days_ago),
                }),
            )
            .await?;
        let bill_id = id_of(&bill)?;
        let gross = Decimal::from_str(plan.qty).unwrap_or_default()
            * Decimal::from_str(plan.unit_price).unwrap_or_default()
            * Decimal::new(120, 2);
        let amount = match plan.payment.0 {
            "half" => gross / Decimal::from(2),
            _ => gross,
        };
        day.call(
            owner,
            "purchase.record_payment",
            json!({
                "id": bill_id,
                "paidOn": day_before(day.today, plan.payment.1),
                "amount": money(amount),
                "method": "transfer",
                "reference": word("supplier_payment"),
            }),
        )
        .await?;
    }

    if let Some(supplier) = suppliers.get(3) {
        let Some(product) = products.get(15) else {
            return Ok(day.written);
        };
        let order = day
            .call(
                owner,
                "purchase.create_order",
                json!({ "partner": supplier, "note": word("waiting_order") }),
            )
            .await?;
        let order_id = id_of(&order)?;
        let order_version = version_of(&order)?;
        day.call(
            owner,
            "purchase.add_line",
            json!({
                "id": order_id,
                "product": product.sku,
                "qty": "30",
                "unitPrice": "40.00",
                "vatCode": "KDV20A",
            }),
        )
        .await?;
        day.call(
            owner,
            "purchase.submit",
            json!({ "id": order_id, "version": order_version }),
        )
        .await?;
    }

    if owner.may_use("stock.ask_to_adjust") {
        let reference = rows(data, "approval_reference")
            .first()
            .map(|row| say_field(row, "text", language))
            .unwrap_or_default();
        for (sku, qty) in [("YEN-001", "5"), ("URUN-2", "3")] {
            day.call(
                manager,
                "stock.ask_to_adjust",
                json!({
                    "sku": sku,
                    "from": "COUNT",
                    "to": "STOCK",
                    "qty": qty,
                    "reference": reference,
                }),
            )
            .await?;
        }
    }

    for row in rows(data, "activity") {
        day.call(
            owner,
            "activities.add_mine",
            json!({
                "type": say_field(row, "type", language),
                "summary": say_field(row, "summary", language),
                "note": say_field(row, "note", language),
                "dueOn": day.today.to_string(),
            }),
        )
        .await?;
    }

    if let Some(kind) = saved
        .get("appointment_type")
        .and_then(|value| value.get("id"))
        .and_then(Value::as_str)
    {
        let note = rows(data, "appointment_note")
            .first()
            .map(|row| say_field(row, "text", language))
            .unwrap_or_default();
        for (at, (offset, time)) in [(1i64, "11:00"), (2, "09:30"), (3, "14:00"), (4, "16:30")]
            .into_iter()
            .enumerate()
        {
            let Some(partner) = customers.get(at % customers.len().max(1)) else {
                continue;
            };
            day.call(
                owner,
                "appointment.create",
                json!({
                    "kind": kind,
                    "partner": partner,
                    "startsAt": format!("{}T{}", day_after(day.today, offset), time),
                    "note": note,
                }),
            )
            .await?;
        }
    }

    if owner.may_use("accounting.post") {
        day.call(owner, "accounting.post", json!({})).await?;
    }

    Ok(day.written)
}
