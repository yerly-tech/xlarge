use super::*;

pub(super) async fn waiting_order() -> (Fixture, String, Ctx) {
    let s = ready().await;
    s.sells().await;
    let o = s.owner().await;
    provider(
        &s,
        &o,
        json!({"kind":"paytr","storeNumber":fake::STORE,
        "apiKey":fake::KEY,"merchantSalt":fake::SALT}),
    )
    .await;
    let id = an_order_with_a_prepayment(&s, &o).await;
    engine::begin_keyed(
        &machine(&s).await,
        "paytr",
        "order",
        &id,
        3600,
        "TRY",
        "ORDER1",
    )
    .await
    .unwrap();
    read_only(&s, "invoice", true).await;
    engine::paytr_told(&machine(&s).await, &fake::paid("ORDER1", 3600))
        .await
        .unwrap();
    read_only(&s, "invoice", false).await;
    let c = machine(&s).await;
    (s, o, c)
}

#[tokio::test]
async fn a_closed_session_refuses_an_ordinary_sale_before_handover() {
    let (s, o) = selling().await;
    let (a, first) = a_sale(&s, &o).await;
    use xlarge_module_pos::counter;
    let c = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    let guard = xlarge_platform::series::hold(c.handle()).await;
    let sale = counter::complete(
        &c,
        serde_json::from_value(json!({
        "id":a["id"],"version":a["version"],"cash":"120"}))
        .unwrap(),
    );
    let close = async {
        tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, async {
            while counted(&s, "SELECT id FROM number_series WHERE key = 'pos.sale'").await == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let z = counter::close_session(
            &c,
            serde_json::from_value(json!({
            "id":first["id"],"version":first["version"],
            "countedCash":"0"}))
            .unwrap(),
        )
        .await
        .unwrap();
        drop(guard);
        z
    };
    let (sold, z) = tokio::join!(sale, close);
    let second = opened(&s, &o, &a["till"]).await;
    let next = report(&closed(&s, &o, &second).await);
    assert_eq!(
        sold.expect_err("the session closed").code,
        "pos.session_closed"
    );
    assert_eq!(z.z.receipts, 0);
    assert_eq!(next["receipts"], 0);
    nothing_handed_over(&s).await;
}

async fn nothing_handed_over(s: &Fixture) {
    for query in [
        "SELECT id FROM stock_move WHERE qty < 0 AND location.code = 'STOCK'",
        "SELECT id FROM _outbox WHERE name = 'books.entry_due' AND string::starts_with(payload.kind, 'counter.')",
        "SELECT id FROM _outbox WHERE name = 'pos.sale_completed'",
    ] {
        assert_eq!(counted(s, query).await, 0, "{query}");
    }
}

#[tokio::test]
async fn an_older_counter_sale_does_not_hand_over_its_goods_twice() {
    use xlarge_module_stock::published::{Selling, sell};
    let (s, o) = selling().await;
    let (sale, _) = a_sale(&s, &o).await;
    rows(
        &s,
        "UPDATE pos_sale SET state = 'completing', code = 'SAT-OLD',
        cash = 120dec, card = 0dec, transfer = 0dec, change = 0dec, version += 1 RETURN NONE",
    )
    .await;
    let c = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    sell(
        c.handle(),
        &c.principal().user,
        Selling {
            sku: "PAPER".into(),
            lot: None,
            shelf: "STOCK".into(),
            qty: 1.into(),
            reference: "SAT-OLD".into(),
        },
        &c.today().to_string(),
    )
    .await
    .unwrap();
    done(&s, &o, "pos.open_sale", json!({"till":sale["till"]})).await;
    let moves = "SELECT id FROM stock_move WHERE qty < 0 AND location.code = 'STOCK'";
    assert_eq!(counted(&s, moves).await, 1);
    let now = done(&s, &o, "pos.sale", json!({"id":sale["id"]})).await;
    assert_eq!(now["state"], "completing");
    assert_eq!(now["resumable"], false);
    let ask = json!({"id":now["id"],"version":now["version"],"cash":"120"});
    let (_, refusal) = call(&s, &o, "pos.complete", ask).await;
    assert_eq!(refusal["code"], "pos.not_a_draft");
}

#[tokio::test]
async fn an_older_paid_sale_with_an_open_link_is_left_for_a_person() {
    let (s, o) = selling().await;
    let (sale, first) = a_sale(&s, &o).await;
    done(&s, &o, "pos.open_pay_link", json!({"id":sale["id"]})).await;
    rows(
        &s,
        "UPDATE payment_transaction SET state = 'done', version += 1 RETURN NONE",
    )
    .await;
    rows(
        &s,
        "UPDATE pos_sale SET state = 'completing', code = 'SAT-OLD',
        cash = 0dec, card = 120dec, transfer = 0dec, change = 0dec, version += 1 RETURN NONE",
    )
    .await;
    closed(&s, &o, &first).await;
    opened(&s, &o, &sale["till"]).await;
    let now = done(&s, &o, "pos.sale", json!({"id":sale["id"]})).await;
    assert_eq!(now["state"], "completing");
    assert_eq!(now["resumable"], false);
    let ask = json!({"id":now["id"],"version":now["version"]});
    let (_, refusal) = call(&s, &o, "pos.settle_pay", ask).await;
    assert_eq!(refusal["code"], "pos.not_a_draft");
    nothing_handed_over(&s).await;
}

#[tokio::test]
async fn a_numbered_offline_sale_from_a_closed_session_gives_its_key_back() {
    use xlarge_module_pos::{model::OfflineQueue, offline};
    let (s, o) = selling().await;
    let (sale, first) = a_sale(&s, &o).await;
    let c = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    c.handle()
        .guarded(
            "UPDATE type::record('pos_sale', $id) SET state = 'completing',
             code = 'SAT-OLD', cash = 120dec, version += 1;
         CREATE pos_offline_key SET key = 'queued', local_code = 'Q1',
             till = type::record('pos_till', $till), sale = type::record('pos_sale', $id);",
        )
        .bind("id", &sale["id"])
        .bind("till", &sale["till"])
        .run()
        .await
        .unwrap();
    closed(&s, &o, &first).await;
    let second = opened(&s, &o, &sale["till"]).await;
    let queue: OfflineQueue = serde_json::from_value(json!({
        "till": sale["till"], "sales": [{"key":"queued","localCode":"Q1",
        "lines":[{"product":"PAPER","qty":"1"}],"cash":"120"}]
    }))
    .unwrap();
    let refused = offline::flush(&c, queue.clone()).await.unwrap_err();
    assert_eq!(refused.code, "pos.session_closed");
    nothing_handed_over(&s).await;
    assert_eq!(counted(&s, "SELECT id FROM pos_offline_key").await, 0);
    for repeated in [false, true] {
        let sent = offline::flush(&c, queue.clone()).await.unwrap();
        assert_eq!(sent.sales[0].repeated, repeated);
    }
    assert_eq!(report(&closed(&s, &o, &second).await)["receipts"], 1);
}

#[tokio::test]
async fn a_numbered_paid_link_can_finish_between_sessions_without_a_second_charge() {
    let (s, o) = selling().await;
    let (sale, first) = a_sale(&s, &o).await;
    done(&s, &o, "pos.open_pay_link", json!({"id": sale["id"]})).await;
    closed(&s, &o, &first).await;
    // The server stopped between numbering and handing over the goods.
    let c = machine(&s).await;
    c.handle()
        .guarded(
            "UPDATE payment_transaction SET state = 'done', version += 1;
         UPDATE pos_pay_link SET state = 'paid';
         UPDATE type::record('pos_sale', $id) SET state = 'completing',
             code = 'SAT-LINK', card = 120dec, version += 1;",
        )
        .bind("id", &sale["id"])
        .run()
        .await
        .unwrap();
    let waiting = done(&s, &o, "pos.sale", json!({"id":sale["id"]})).await;
    assert_eq!(waiting["payOpen"], true);
    assert!(waiting["payQr"].is_null());
    let paid = done(
        &s,
        &o,
        "pos.settle_pay",
        json!({
            "id":sale["id"], "version":waiting["version"]
        }),
    )
    .await;
    assert_eq!(paid["state"], "completed");
    assert_eq!(counted(&s, "SELECT id FROM payment_transaction").await, 1);
    for expected in [1, 0] {
        let next = opened(&s, &o, &sale["till"]).await;
        assert_eq!(report(&closed(&s, &o, &next).await)["receipts"], expected);
    }
}

#[tokio::test]
async fn a_return_before_handover_stops_a_numbered_link_sale() {
    let (s, o) = selling().await;
    let (sale, _) = a_sale(&s, &o).await;
    done(&s, &o, "pos.open_pay_link", json!({"id": sale["id"]})).await;
    machine(&s)
        .await
        .handle()
        .guarded(
            "UPDATE payment_transaction SET state = 'done',
                 unrecorded = 'payment.paytr_given_back', version += 1;
             UPDATE pos_pay_link SET state = 'paid';
             UPDATE type::record('pos_sale', $id) SET state = 'completing',
                 code = 'SAT-RETURN', card = 120dec, atomic_handover = true, version += 1;",
        )
        .bind("id", &sale["id"])
        .run()
        .await
        .unwrap();
    let waiting = done(&s, &o, "pos.sale", json!({"id":sale["id"]})).await;
    let (_, refusal) = call(
        &s,
        &o,
        "pos.settle_pay",
        json!({"id":sale["id"], "version":waiting["version"]}),
    )
    .await;
    assert_eq!(refusal["code"], "payment.cannot_move", "{refusal}");
    nothing_handed_over(&s).await;
}

#[tokio::test]
async fn a_person_can_stop_a_prepayment_while_it_is_being_drafted() {
    let (s, o, c) = waiting_order().await;
    let owner = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    let guard = xlarge_platform::series::hold(c.handle()).await;
    let human = async {
        while counted(&s, "SELECT id FROM invoice WHERE state='draft'").await == 0 {
            tokio::task::yield_now().await;
        }
        engine::dealt_with(&owner, "ORDER1").await.unwrap();
        drop(guard);
    };
    let (r, h) = tokio::join!(
        engine::paytr_ask(&c),
        tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, human)
    );
    h.unwrap();
    r.unwrap();
    assert_eq!(counted(&s, "SELECT id FROM invoice_down_payment").await, 0);
    assert_eq!(
        counted(&s, "SELECT id FROM invoice WHERE state='draft'").await,
        0
    );
    assert_eq!(
        counted(&s, "SELECT id FROM invoice WHERE state='issued'").await,
        0
    );
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM payment_transaction WHERE dealt_at != NONE AND unrecorded != NONE"
        )
        .await,
        1
    );
    assert_eq!(
        counted(&s, "SELECT id FROM sales_order WHERE state='confirmed'").await,
        0
    );
}

#[tokio::test]
async fn overlapping_passes_leave_one_issued_invoice_and_no_draft() {
    let (s, _, c) = waiting_order().await;
    let d = machine(&s).await;
    let (a, b) = tokio::join!(engine::paytr_ask(&c), engine::paytr_ask(&d));
    a.unwrap();
    b.unwrap();
    engine::paytr_ask(&c).await.unwrap();
    let invoices = rows(&s, "SELECT state FROM invoice").await;
    let payments = rows(&s, "SELECT state, unrecorded FROM payment_transaction").await;
    assert_eq!(invoices, [json!({"state":"issued"})], "{payments:?}");
    assert_eq!(payments.len(), 1);
    assert!(payments[0]["unrecorded"].is_null());
}

#[tokio::test]
async fn a_confirmed_prepayment_leaves_the_outstanding_list() {
    let (s, _, c) = waiting_order().await;
    let id = rows(&s, "SELECT document_id FROM payment_transaction").await[0]["document_id"]
        .as_str()
        .unwrap()
        .to_string();
    xlarge_module_invoice::published::issue_down_payment(&c, &id, "ORDER1", 3600)
        .await
        .unwrap();
    xlarge_module_sales::published::settle_prepayment(&c, &id)
        .await
        .unwrap();
    assert!(!engine::look_at(&c).await.unwrap().is_empty());
    engine::paytr_ask(&c).await.unwrap();
    assert!(engine::look_at(&c).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_notice_cannot_reopen_a_payment_a_person_resolved() {
    let (s, o, c) = waiting_order().await;
    done(&s, &o, "payment.dealt_with", json!({"order":"ORDER1"})).await;
    engine::paytr_ask(&c).await.unwrap();
    assert_eq!(counted(&s, "SELECT id FROM invoice").await, 0);
    engine::paytr_told(&c, &fake::paid("ORDER1", 3600))
        .await
        .unwrap();
    assert_eq!(counted(&s, "SELECT id FROM invoice").await, 0);
}

#[tokio::test]
async fn a_paytr_page_needs_a_writable_shop() {
    let (s, o) = selling().await;
    provider(
        &s,
        &o,
        json!({"kind":"paytr","storeNumber":fake::STORE,
        "apiKey":fake::KEY,"merchantSalt":fake::SALT}),
    )
    .await;
    a_code(&s, &o).await;
    let c = machine(&s).await;
    let front = shop_front(&c).await;
    let a = a_cart(&c, &front, None).await;
    let coded = a_cart(&c, &front, Some("WELCOME10")).await;
    let p = cart::pay(&c, &a, paying("paytr")).await.unwrap();
    let with_code = cart::pay(&c, &coded, paying("paytr")).await.unwrap();
    let f = fake::Fake::new();
    let b = engine::Buyer {
        name: "Ada Test".into(),
        email: "ada@example.test".into(),
        address: "Paper Street 7".into(),
        phone: "05550001122".into(),
        ip: "203.0.113.77".into(),
    };
    let start = async |link: &str| {
        xlarge_platform::egress::stand_in_for_this_task(
            f.egress(),
            engine::pay_start(
                &machine(&s).await,
                link,
                &b,
                "Paper",
                "https://acme.example.test/pay/back",
                "en",
            ),
        )
        .await
    };
    for (module, link) in [
        ("payment", &p.link),
        ("website", &p.link),
        ("loyalty", &with_code.link),
    ] {
        read_only(&s, module, true).await;
        let refused = start(link).await.unwrap_err();
        assert_eq!(refused.code, "entitlement.read_only");
        assert_eq!(refused.params["module"], module);
        assert!(f.opened().is_empty());
        assert_eq!(counted(&s, "SELECT id FROM payment_try").await, 0);
        if module != "loyalty" {
            read_only(&s, module, false).await;
        }
    }
    start(&p.link).await.unwrap();
    engine::paytr_told(&machine(&s).await, &fake::paid(&f.opened()[0], 4000))
        .await
        .unwrap();
    assert_eq!(cart::finish_paid(&machine(&s).await).await.unwrap(), 1);
    assert_eq!(cart::finish_paid(&machine(&s).await).await.unwrap(), 0);
    assert_eq!(
        counted(&s, "SELECT id FROM shop_order WHERE provider='paytr'").await,
        1
    );
}

#[tokio::test]
async fn a_return_reported_during_payment_prevents_the_order() {
    use xlarge_platform::egress::stand_in_for_this_task as fake_call;
    let (s, o) = selling().await;
    provider(
        &s,
        &o,
        json!({"kind":"paytr","storeNumber":fake::STORE,
        "apiKey":fake::KEY,"merchantSalt":fake::SALT}),
    )
    .await;
    let c = machine(&s).await;
    let a = a_cart(&c, &shop_front(&c).await, None).await;
    let p = cart::pay(&c, &a, paying("paytr")).await.unwrap();
    let f = fake::Fake::new();
    let b = engine::Buyer {
        name: "Ada Test".into(),
        email: "ada@example.test".into(),
        address: "Paper Street 7".into(),
        phone: "05550001122".into(),
        ip: "203.0.113.77".into(),
    };
    fake_call(
        f.egress(),
        engine::pay_start(
            &c,
            &p.link,
            &b,
            "Paper",
            "https://acme.example.test/pay/back",
            "en",
        ),
    )
    .await
    .unwrap();
    let order = f.opened()[0].clone();
    read_only(&s, "website", true).await;
    let owner = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    let heard = machine(&s).await;
    let key = order.clone();
    f.answers_after(async move {
        engine::paytr_told(&heard, &fake::paid(&key, 4000))
            .await
            .unwrap();
    });
    f.knows(&order,r#"{"status":"success","payment_amount":"40","payment_total":"40","currency":"TL","test_mode":"1","returns":[{"return_amount":"40"}]}"#);
    fake_call(f.egress(), engine::paytr_ask(&owner))
        .await
        .unwrap();
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM payment_transaction
         WHERE unrecorded='payment.paytr_given_back'"
        )
        .await,
        1
    );
    engine::dealt_with(&owner, &order).await.unwrap();
    read_only(&s, "website", false).await;
    cart::finish_paid(&machine(&s).await).await.unwrap();
    assert_eq!(counted(&s, "SELECT id FROM shop_order").await, 0);
}

#[tokio::test]
async fn a_resolved_return_is_skipped_by_the_cart_pass() {
    let (s, o) = selling().await;
    provider(
        &s,
        &o,
        json!({"kind":"paytr","storeNumber":fake::STORE,
        "apiKey":fake::KEY,"merchantSalt":fake::SALT}),
    )
    .await;
    let c = machine(&s).await;
    let a = a_cart(&c, &shop_front(&c).await, None).await;
    let p = cart::pay(&c, &a, paying("paytr")).await.unwrap();
    read_only(&s, "website", true).await;
    engine::paytr_told(&machine(&s).await, &fake::paid(&p.payment, 4000))
        .await
        .unwrap();
    rows(
        &s,
        "UPDATE payment_transaction SET
        unrecorded='payment.paytr_given_back',version+=1 RETURN NONE",
    )
    .await;
    read_only(&s, "website", false).await;
    let c = machine(&s).await;
    assert_eq!(cart::finish_paid(&c).await.unwrap(), 0);
    done(&s, &o, "payment.dealt_with", json!({"order":p.payment})).await;
    assert_eq!(cart::finish_paid(&c).await.unwrap(), 0);
    assert_eq!(
        cart::settle(&c, &a).await.unwrap_err().code,
        "website.cart.not_paid"
    );
    // Pressed again, the customer is sent to the shop and not asked to pay.
    assert_eq!(
        cart::pay(&c, &a, paying("paytr")).await.unwrap_err().code,
        "website.cart.payment_unavailable"
    );
    assert_eq!(counted(&s, "SELECT id FROM payment_transaction").await, 1);
    assert_eq!(counted(&s, "SELECT id FROM shop_order").await, 0);
}

pub(crate) async fn tickets_on(s: &Fixture, o: &str) -> (String, String, String) {
    use xlarge_module_company_events::{agenda, booths, exhibit, model::*, tickets};
    entitlement::grant(&s.db, "acme", "company_events", None, None)
        .await
        .unwrap();
    let c = Ctx::open(&s.db, &s.files, "acme", o).await.unwrap();
    let e = agenda::create(
        &c,
        NewEvent {
            title: "Fair".into(),
            starts_at: Some("2028-06-01T09:30".into()),
            ends_at: Some("2028-06-01T11:30".into()),
            day: None,
            place: None,
            note: None,
            audience: None,
            department: None,
            team: None,
            event_type: None,
        },
    )
    .await
    .unwrap()
    .row
    .id;
    let ticket = tickets::create_ticket_type(
        &c,
        &e,
        NewTicketType {
            name: "Seat".into(),
            price_kurus: 1500,
            seat_limit: 5,
            sale_from: None,
            sale_until: None,
        },
    )
    .await
    .unwrap();
    let k = exhibit::add_booth(
        &c,
        NewBooth {
            id: e.clone(),
            name: "Shell".into(),
            price_kurus: 5000,
            count: 1,
        },
    )
    .await
    .unwrap();
    let b = booths::add_spot(
        &c,
        NewBoothSpot {
            id: e.clone(),
            booth_type: k.id,
            name: "A1".into(),
        },
    )
    .await
    .unwrap();
    (e, ticket.id, b.id)
}

/// The release job also reads seats held by older ticket forms.
async fn earlier_seat(ctx: &Ctx, event: &str, ticket: String, provider: &str) {
    use xlarge_module_company_events::{model::Registering, tickets};
    use xlarge_module_website::tickets as page;
    let registration = Registering {
        ticket,
        name: "Ada".into(),
        email: "ada@example.com".into(),
    };
    let refused = page::submit(
        ctx,
        event,
        page::SignUp {
            ticket: registration.ticket.clone(),
            name: registration.name.clone(),
            email: registration.email.clone(),
        },
        page::PayAsk {
            provider: provider.into(),
            payer: None,
            callback: None,
        },
    )
    .await
    .expect_err("the ticket form needs a way to finish this payment");
    assert_eq!(refused.code, "website.event.no_payment");
    let seat = tickets::register(ctx.handle(), registration).await.unwrap();
    let payment = engine::begin(ctx, provider, "event", &seat.id, 1500, "TRY")
        .await
        .unwrap();
    tickets::remember_payment(ctx.handle(), &seat.id, &payment.id)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unreleased_seat_does_not_hold_up_paid_carts() {
    let (s, o) = selling().await;
    provider(
        &s,
        &o,
        json!({"kind":"iyzico","apiKey":"key",
        "secret":"secret"}),
    )
    .await;
    a_code(&s, &o).await;
    let (e, t, _) = tickets_on(&s, &o).await;
    let c = machine(&s).await;
    earlier_seat(&c, &e, t, "iyzico").await;
    rows(
        &s,
        "UPDATE event_registration SET hold_from=time::now()-1h RETURN NONE",
    )
    .await;
    let front = shop_front(&c).await;
    for coupon in [None, Some("WELCOME10")] {
        let cart = a_cart(&c, &front, coupon).await;
        cart::pay(&c, &cart, paying("iyzico")).await.unwrap();
    }
    read_only(&s, "website", true).await;
    rows(
        &s,
        "UPDATE payment_transaction SET state='done',version+=1
         WHERE document_kind='cart' RETURN NONE",
    )
    .await;
    read_only(&s, "website", false).await;
    read_only(&s, "company_events", true).await;
    read_only(&s, "loyalty", true).await;
    let c = machine(&s).await;
    let reg = crate::modules::registry().unwrap();
    for _ in 0..2 {
        let r = reg.call(&c, "website.release_event_seats", json!({})).await;
        assert_eq!(r.unwrap_err().params["module"], "company_events");
    }
    // Both kinds refused work, but the plain order got through.
    assert_eq!(counted(&s, "SELECT id FROM shop_order").await, 1);
    read_only(&s, "company_events", false).await;
    let r = reg
        .call(&machine(&s).await, "website.release_event_seats", json!({}))
        .await;
    assert_eq!(r.unwrap_err().params["module"], "loyalty");
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM event_registration WHERE state = 'cancelled'"
        )
        .await,
        1
    );
    read_only(&s, "loyalty", false).await;
    reg.call(&machine(&s).await, "website.release_event_seats", json!({}))
        .await
        .unwrap();
    assert_eq!(counted(&s, "SELECT id FROM shop_order").await, 2);
}

#[tokio::test]
async fn returned_payments_never_confirm_seats_or_booths() {
    use xlarge_module_company_events::{booths, model::BookAsk};
    use xlarge_module_website::tickets;
    let (s, o) = selling().await;
    provider(
        &s,
        &o,
        json!({"kind":"paytr","storeNumber":fake::STORE,
        "apiKey":fake::KEY,"merchantSalt":fake::SALT}),
    )
    .await;
    let (e, t, b) = tickets_on(&s, &o).await;
    let c = machine(&s).await;
    earlier_seat(&c, &e, t, "paytr").await;
    booths::book(
        &c,
        &b,
        BookAsk {
            name: "Ada".into(),
            email: "ada@example.com".into(),
            provider: "paytr".into(),
            payer: None,
            callback: None,
        },
    )
    .await
    .unwrap();
    read_only(&s, "company_events", true).await;
    rows(
        &s,
        "UPDATE payment_transaction SET state='done',
         unrecorded='payment.paytr_given_back',version+=1 RETURN NONE",
    )
    .await;
    for p in rows(&s, "SELECT record::id(id) AS id FROM payment_transaction").await {
        done(&s, &o, "payment.dealt_with", json!({"order":p["id"]})).await;
    }
    read_only(&s, "company_events", false).await;
    let c = machine(&s).await;
    let cutoff = c.now() + chrono::Duration::days(1);
    tickets::release_before(&c, cutoff).await.unwrap();
    booths::release_before(&c, cutoff).await.unwrap();
    let n = counted(
        &s,
        "SELECT id FROM event_registration WHERE state='confirmed'",
    )
    .await;
    let m = counted(
        &s,
        "SELECT id FROM event_booth_booking WHERE state='booked'",
    )
    .await;
    assert_eq!((n, m), (0, 0));
}
