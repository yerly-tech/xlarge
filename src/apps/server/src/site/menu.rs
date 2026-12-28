//! The QR table menu and the counter kiosk, with the scripts they load.

use super::*;

use std::net::SocketAddr;

use axum::extract::ConnectInfo;

/// A table's QR menu, open to anybody who has the token (spec 178, A52): the
/// products with their prices, and a form that sends one line to the table.
pub(super) async fn menu_page(
    State(api): State<Api>,
    Path(token): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(&headers);
    };
    let language = language_of(&headers);
    let caller = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|Extension(ConnectInfo(at))| at),
    )
    .await;
    if !menu_allowed(
        menu_key(tenant.0.as_str(), &token, &caller),
        api.db.clock().now().timestamp(),
    )
    .await
    {
        return menu_limited(language);
    }
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(&headers);
    };
    let Ok(Some(menu)) = xlarge_module_pos::published::menu(&handle, &token).await else {
        return missing_page(&headers);
    };
    let say = |code: &str| {
        xlarge_platform::i18n::say_from(xlarge_module_pos::dictionary, language, code, &[])
    };
    let mut items = String::new();
    for item in &menu.items {
        items.push_str(&format!(
            "<li><form method=\"post\" action=\"/menu/{token}\">\
             <input type=\"hidden\" name=\"sku\" value=\"{sku}\">\
             <strong>{name}</strong> {price} \
             <input name=\"qty\" type=\"number\" min=\"1\" step=\"1\" value=\"1\" \
             aria-label=\"{qty}\"> \
             <button type=\"submit\">{order}</button></form></li>",
            token = escape(&token),
            sku = escape(&item.sku),
            name = escape(&item.name),
            price = escape(&item.price.to_string()),
            qty = escape(&say("pos.menu.qty")),
            order = escape(&say("pos.menu.order")),
        ));
    }
    let body = if items.is_empty() {
        format!("<p>{}</p>", escape(&say("pos.menu.no_items")))
    } else {
        format!("<ul>{items}</ul>")
    };
    let html = format!(
        "<!doctype html><html lang=\"{language}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title></head><body><main><h1>{table}</h1>\
         <p>{intro}</p>{body}</main></body></html>",
        title = escape(&say("pos.menu.title")),
        table = escape(&menu.table_name),
        intro = escape(&say("pos.menu.intro")),
    );
    document(StatusCode::OK, HTML, html)
}

/// How many times one caller may open one table's menu, or order from it, in
/// a minute. A QR is in a room anybody can walk into, so the door counts
/// them, not a session. The page and the order share one count.
pub(super) const MENU_PER_MINUTE: u32 = 20;

/// Tenant, table token, caller. One table's minute does not spend another's.
fn menu_key(tenant: &str, token: &str, caller: &str) -> String {
    format!("{tenant}:{token}:{caller}")
}

fn menu_limited(language: &str) -> Response {
    let text = xlarge_platform::i18n::say_from(
        xlarge_module_pos::dictionary,
        language,
        "pos.menu.limited",
        &[],
    );
    document(
        StatusCode::TOO_MANY_REQUESTS,
        HTML,
        format!(
            "<!doctype html><html><body><p>{}</p></body></html>",
            escape(&text)
        ),
    )
}

/// Past this many tables and callers counted at once, the count is cut back.
pub(super) const MOST_MENU_ASKS: usize = 10_000;

/// How many tables and callers the count holds now.
#[cfg(test)]
pub(super) async fn menu_asks_held() -> usize {
    MENU_ASKS
        .get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
        .lock()
        .await
        .len()
}

static MENU_ASKS: std::sync::OnceLock<tokio::sync::Mutex<HashMap<String, (i64, u32)>>> =
    std::sync::OnceLock::new();

pub(super) async fn menu_allowed(key: String, now: i64) -> bool {
    let asks = MENU_ASKS.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()));
    let mut counts = asks.lock().await;
    let minute = now.div_euclid(60);
    if !counts.contains_key(&key) && counts.len() >= MOST_MENU_ASKS {
        // A minute gone by has nothing left to count. Within one minute a
        // flood of made-up tables can still fill it: then one entry goes,
        // which forgets at most twenty asks, while the site's own guard
        // holds that caller to its minute.
        counts.retain(|_, (at, _)| *at == minute);
        if counts.len() >= MOST_MENU_ASKS
            && let Some(gone) = counts.keys().next().cloned()
        {
            counts.remove(&gone);
        }
    }
    let entry = counts.entry(key).or_insert((minute, 0));
    if entry.0 != minute {
        *entry = (minute, 0);
    }
    entry.1 = entry.1.saturating_add(1);
    entry.1 <= MENU_PER_MINUTE
}

pub(super) async fn menu_order(
    State(api): State<Api>,
    Path(token): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(&headers);
    };
    let language = language_of(&headers);
    let say = |code: &str| {
        xlarge_platform::i18n::say_from(xlarge_module_pos::dictionary, language, code, &[])
    };
    let caller = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|Extension(ConnectInfo(at))| at),
    )
    .await;
    if !menu_allowed(
        menu_key(tenant.0.as_str(), &token, &caller),
        api.db.clock().now().timestamp(),
    )
    .await
    {
        return menu_limited(language);
    }
    let Some(sku) = fields.get("sku").map(|text| text.trim().to_string()) else {
        return missing_page(&headers);
    };
    let qty = fields
        .get("qty")
        .and_then(|text| text.trim().parse::<rust_decimal::Decimal>().ok())
        .unwrap_or(rust_decimal::Decimal::ONE);
    let course = fields
        .get("course")
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    let note = fields
        .get("note")
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(&headers);
    };
    let asked = xlarge_module_pos::model::GuestOrderInput {
        lines: vec![xlarge_module_pos::model::GuestLine { sku, qty, course }],
        note,
    };
    match xlarge_module_pos::published::guest_order(&handle, &token, asked).await {
        Ok(_) => document(
            StatusCode::OK,
            HTML,
            format!(
                "<!doctype html><html lang=\"{language}\"><head><meta charset=\"utf-8\">\
                 <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
                 <title>{title}</title></head><body><main><h1>{sent}</h1>\
                 <p>{waiting}</p><p><a href=\"/menu/{token}\">{again}</a></p></main></body></html>",
                title = escape(&say("pos.menu.title")),
                sent = escape(&say("pos.menu.sent")),
                waiting = escape(&say("pos.menu.waiting")),
                token = escape(&token),
                again = escape(&say("pos.menu.again")),
            ),
        ),
        Err(_) => document(
            StatusCode::BAD_REQUEST,
            HTML,
            format!(
                "<!doctype html><html lang=\"{language}\"><body><main>\
                 <h1>{refused}</h1><p><a href=\"/menu/{token}\">{again}</a></p>\
                 </main></body></html>",
                refused = escape(&say("pos.menu.refused")),
                token = escape(&token),
                again = escape(&say("pos.menu.again")),
            ),
        ),
    }
}

/// The counter kiosk (spec 178, pos_self_order). Idle until somebody starts,
/// then the menu, eat-in or take-away, and a pay link or pay at the counter.
/// Ninety seconds with nobody touching it returns to the idle page.
pub(super) async fn kiosk_page(
    State(api): State<Api>,
    Path(token): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(&headers);
    };
    let language = language_of(&headers);
    let caller = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|Extension(ConnectInfo(at))| at),
    )
    .await;
    if !menu_allowed(
        kiosk_key(tenant.0.as_str(), &token, &caller),
        api.db.clock().now().timestamp(),
    )
    .await
    {
        return kiosk_limited(language);
    }
    let Ok(handle) = for_a_visitor(&api.db, &tenant.0).await else {
        return missing_page(&headers);
    };
    let Ok(Some(menu)) = xlarge_module_pos::published::kiosk_menu(&handle, &token).await else {
        return missing_page(&headers);
    };
    let say = |code: &str| kiosk_say(language, code);
    let mut items = String::new();
    for (at, item) in menu.items.iter().enumerate() {
        items.push_str(&format!(
            "<li><strong>{name}</strong> {price} \
             <input type=\"hidden\" name=\"sku_{at}\" value=\"{sku}\">\
             <input name=\"qty_{at}\" type=\"number\" min=\"0\" step=\"1\" value=\"0\" \
             data-sku=\"{sku}\" aria-label=\"{qty}\"></li>",
            name = escape(&item.name),
            price = escape(&item.price.to_string()),
            sku = escape(&item.sku),
            at = at,
            qty = escape(&say("pos.kiosk.qty")),
        ));
    }
    let ordering = if items.is_empty() {
        format!("<p>{}</p>", escape(&say("pos.kiosk.no_items")))
    } else {
        format!(
            "<form id=\"kiosk-form\" method=\"post\" action=\"/kiosk/{token}\">\
             <input type=\"hidden\" name=\"basket\" id=\"kiosk-basket\" value=\"\">\
             <ul>{items}</ul>\
             <fieldset><legend>{service}</legend>\
             <label><input type=\"radio\" name=\"service\" value=\"eat_in\"> {eat_in}</label>\
             <label><input type=\"radio\" name=\"service\" value=\"take_away\"> {take_away}</label>\
             </fieldset>\
             <fieldset><legend>{pay}</legend>\
             <label><input type=\"radio\" name=\"pay\" value=\"link\"> {by_link}</label>\
             <label><input type=\"radio\" name=\"pay\" value=\"counter\"> {at_counter}</label>\
             </fieldset>\
             <button type=\"submit\">{order}</button></form>",
            token = escape(&token),
            items = items,
            service = escape(&say("pos.field.service")),
            eat_in = escape(&say("pos.kiosk.eat_in")),
            take_away = escape(&say("pos.kiosk.take_away")),
            pay = escape(&say("pos.field.kiosk_pay")),
            by_link = escape(&say("pos.kiosk.pay_link")),
            at_counter = escape(&say("pos.kiosk.pay_counter")),
            order = escape(&say("pos.kiosk.order")),
        )
    };
    let body = format!(
        "<section id=\"kiosk-idle\"><h1>{title}</h1><p>{idle}</p>\
         <button type=\"button\" id=\"kiosk-start\">{start}</button></section>\
         <section id=\"kiosk-order\" hidden><h1>{till}</h1><p>{intro}</p>{ordering}</section>",
        title = escape(&say("pos.kiosk.title")),
        idle = escape(&say("pos.kiosk.idle")),
        start = escape(&say("pos.kiosk.start")),
        till = escape(&menu.till_name),
        intro = escape(&say("pos.kiosk.intro")),
    );
    document(
        StatusCode::OK,
        HTML,
        kiosk_document(language, &token, &say("pos.kiosk.title"), &body),
    )
}

fn kiosk_key(tenant: &str, token: &str, caller: &str) -> String {
    format!("kiosk:{}", menu_key(tenant, token, caller))
}

fn kiosk_say(language: &str, code: &str) -> String {
    xlarge_platform::i18n::say_from(xlarge_module_pos::dictionary, language, code, &[])
}

fn kiosk_limited(language: &str) -> Response {
    document(
        StatusCode::TOO_MANY_REQUESTS,
        HTML,
        format!(
            "<!doctype html><html><body><p>{}</p></body></html>",
            escape(&kiosk_say(language, "pos.kiosk.limited"))
        ),
    )
}

/// The page shell. `data-idle` is how long, in seconds, with nobody touching
/// the screen before it returns to the idle page.
pub(super) fn kiosk_document(language: &str, token: &str, title: &str, body: &str) -> String {
    let home = format!("/kiosk/{}", escape(token));
    format!(
        "<!doctype html><html lang=\"{language}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title></head>\
         <body data-idle=\"{seconds}\" data-home=\"{home}\"><main>{body}</main>\
         <script src=\"/kiosk/script.js\"></script></body></html>",
        title = escape(title),
        seconds = xlarge_module_pos::published::KIOSK_IDLE_SECONDS,
    )
}

/// A script a page of this router loads from its own origin.
fn script_file(body: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            (
                axum::http::header::CONTENT_TYPE,
                "text/javascript; charset=utf-8",
            ),
            (axum::http::header::CACHE_CONTROL, "public, max-age=300"),
        ],
        body,
    )
        .into_response()
}

/// The kiosk's idle timer and basket, which its page loads (S-03).
pub(super) async fn kiosk_script() -> Response {
    script_file(KIOSK_SCRIPT)
}

/// The block editor's live preview and drag, which its page loads (S-03).
pub(super) async fn editor_script() -> Response {
    script_file(xlarge_module_website::editor::PREVIEW_JS)
}

pub(super) const KIOSK_SCRIPT: &str = r#"(function () {
  var root = document.body;
  var seconds = Number(root.getAttribute("data-idle")) || 90;
  var home = root.getAttribute("data-home") || location.pathname;
  var timer;
  function arm() {
    clearTimeout(timer);
    timer = setTimeout(function () { location.assign(home); }, seconds * 1000);
  }
  ["pointerdown", "keydown", "input"].forEach(function (name) {
    document.addEventListener(name, arm);
  });
  var start = document.getElementById("kiosk-start");
  if (start) {
    start.addEventListener("click", function () {
      var idle = document.getElementById("kiosk-idle");
      var order = document.getElementById("kiosk-order");
      if (idle) idle.hidden = true;
      if (order) order.hidden = false;
      arm();
    });
  }
  var form = document.getElementById("kiosk-form");
  if (form) {
    form.addEventListener("submit", function () {
      var parts = [];
      document.querySelectorAll("[data-sku]").forEach(function (input) {
        var qty = (input.value || "").trim();
        var sku = input.getAttribute("data-sku");
        if (sku && qty && qty !== "0") parts.push(sku + "*" + qty);
      });
      var basket = document.getElementById("kiosk-basket");
      if (basket) basket.value = parts.join(",");
    });
  }
  arm();
})();"#;

fn kiosk_lines(fields: &HashMap<String, String>) -> Vec<xlarge_module_pos::model::GuestLine> {
    let mut lines = Vec::new();
    if let Some(basket) = fields.get("basket") {
        for part in basket.split(',') {
            let Some((sku, qty)) = part.trim().split_once('*') else {
                continue;
            };
            let sku = sku.trim();
            if sku.is_empty() {
                continue;
            }
            let Ok(qty) = qty.trim().parse::<rust_decimal::Decimal>() else {
                continue;
            };
            if qty <= rust_decimal::Decimal::ZERO {
                continue;
            }
            lines.push(xlarge_module_pos::model::GuestLine {
                sku: sku.to_string(),
                qty,
                course: None,
            });
        }
    }
    if !lines.is_empty() {
        return lines;
    }
    for at in 0..80 {
        let Some(sku) = fields
            .get(&format!("sku_{at}"))
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        let Some(qty) = fields
            .get(&format!("qty_{at}"))
            .and_then(|text| text.trim().parse::<rust_decimal::Decimal>().ok())
            .filter(|qty| *qty > rust_decimal::Decimal::ZERO)
        else {
            continue;
        };
        lines.push(xlarge_module_pos::model::GuestLine {
            sku,
            qty,
            course: None,
        });
    }
    lines
}

pub(super) async fn kiosk_submit(
    State(api): State<Api>,
    Path(token): Path<String>,
    headers: HeaderMap,
    tenant: Option<Extension<TenantId>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let Some(tenant) = tenant else {
        return missing_page(&headers);
    };
    let language = language_of(&headers);
    let say = |code: &str| kiosk_say(language, code);
    let caller = xlarge_door::http::caller(
        api.client_header.as_ref(),
        &headers,
        peer.map(|Extension(ConnectInfo(at))| at),
    )
    .await;
    if !menu_allowed(
        kiosk_key(tenant.0.as_str(), &token, &caller),
        api.db.clock().now().timestamp(),
    )
    .await
    {
        return kiosk_limited(language);
    }
    let Ok(ctx) =
        xlarge_platform::context::Ctx::system(&api.db, &api.files, tenant.0.as_str()).await
    else {
        return missing_page(&headers);
    };
    let asked = xlarge_module_pos::model::KioskAsk {
        lines: kiosk_lines(&fields),
        note: fields
            .get("note")
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty()),
        service: fields
            .get("service")
            .map(|text| text.trim().to_string())
            .unwrap_or_default(),
        pay: fields
            .get("pay")
            .map(|text| text.trim().to_string())
            .unwrap_or_default(),
    };
    match xlarge_module_pos::published::kiosk_order(&ctx, &token, asked).await {
        Ok(ticket) => {
            let number = ticket.order.order_number.clone().unwrap_or_default();
            let paying = if ticket.qr.starts_with("<svg") && !ticket.qr.contains("<script") {
                format!("<p>{}</p>{}", escape(&say("pos.kiosk.scan")), ticket.qr)
            } else if ticket.order.pay_how.as_deref() == Some("counter") {
                format!("<p>{}</p>", escape(&say("pos.kiosk.pay_at")))
            } else {
                String::new()
            };
            let body = format!(
                "<h1>{sent}</h1><p data-order=\"{number}\">{number}</p>\
                 <p>{waiting}</p>{paying}\
                 <p><a href=\"/kiosk/{token}\">{again}</a></p>",
                sent = escape(&say("pos.kiosk.sent")),
                number = escape(&number),
                waiting = escape(&say("pos.kiosk.waiting")),
                paying = paying,
                token = escape(&token),
                again = escape(&say("pos.kiosk.again")),
            );
            document(
                StatusCode::OK,
                HTML,
                kiosk_document(language, &token, &say("pos.kiosk.title"), &body),
            )
        }
        Err(err) => {
            let code = if err.code.starts_with("pos.") {
                err.code.as_str()
            } else {
                "pos.kiosk.refused"
            };
            let body = format!(
                "<h1>{refused}</h1><p><a href=\"/kiosk/{token}\">{again}</a></p>",
                refused = escape(&say(code)),
                token = escape(&token),
                again = escape(&say("pos.kiosk.again")),
            );
            document(
                StatusCode::BAD_REQUEST,
                HTML,
                kiosk_document(language, &token, &say("pos.kiosk.title"), &body),
            )
        }
    }
}
