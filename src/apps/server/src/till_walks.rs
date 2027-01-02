//! Till walks. A sale rung up offline, sent by two clients. A browser may have a tab with
//! an older client open beside a newer one, and each sends what it has queued:
//! the older one without a retry key, in a batch of its own, the newer one with
//! one. Both keep the sale's own key, and the till's queue rests on the door
//! booking that key once, whoever comes first and whoever waits.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::entitlement;
use xlarge_platform::error::Result;
use xlarge_platform::identity::Role;

use crate::agent_walks::said_of;
use crate::walk_helpers::{Fixture, ready};

struct Till {
    server: Fixture,
    owner: String,
    manager: String,
    till: String,
}

impl Till {
    async fn open() -> Self {
        Self::open_at(None).await
    }

    async fn open_at(when: Option<&str>) -> Self {
        let server = ready().await;
        entitlement::grant(&server.db, server.tenant.as_str(), "pos", None, None)
            .await
            .expect("granted");
        let owner = server.owner().await;
        let manager = server.joins(Role::Manager).await;
        let mut desk = Self {
            server,
            owner,
            manager,
            till: String::new(),
        };
        let paper = json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" });
        let paper = desk.call("products.create", paper).await;
        let id = format!("product:{}", paper["id"].as_str().expect("an id"));
        let price = json!({ "id": id, "price": "100", "vat": "KDV20" });
        desk.call("sales.set_price", price).await;
        let goods = json!({ "sku": "PAPER", "from": "SUPPLIER", "to": "STOCK", "qty": "90", "value": "3600" });
        desk.call("stock.receive", goods).await;
        let till = json!({ "name": "Front counter", "shelf": "STOCK" });
        let till = desk.call("pos.add_till", till).await;
        desk.till = till["id"].as_str().expect("an id").to_string();
        if let Some(at) = when {
            desk.server
                .db
                .set_clock(xlarge_platform::clock::Clock::fixed(at).expect("opening"));
        }
        let session = json!({ "till": desk.till, "openingCash": "0" });
        desk.call("pos.open_session", session).await;
        desk
    }

    async fn call(&self, action: &str, input: Value) -> Value {
        let (status, _, answer) = said_of(&self.server, &self.owner, action, &input, None).await;
        assert_eq!(status, 200, "{action}: {answer}");
        answer
    }

    /// Send the sales with these keys: the status, and what became of it.
    async fn send(&self, keys: &[&str], batch: Option<&str>) -> (u16, Option<String>) {
        let sales: Vec<Value> = keys
            .iter()
            .map(|key| {
                json!({ "key": key, "localCode": format!("L-{key}"), "cash": "120",
                        "lines": [{ "product": "PAPER", "qty": "1" }] })
            })
            .collect();
        let input = json!({ "till": self.till, "sales": sales });
        let action = "pos.flush_offline";
        let (status, [_, outcome], _) =
            said_of(&self.server, &self.owner, action, &input, batch).await;
        (status, outcome)
    }

    /// The same sale from a client: the older one has it in a batch with
    /// another sale and sends no key of the batch's.
    async fn sends(&self, client: &str, sale: &str) -> (u16, Option<String>) {
        match client {
            "older" => self.send(&[&format!("{sale}-other"), sale], None).await,
            _ => self.send(&[sale], Some(&format!("batch-{sale}"))).await,
        }
    }

    /// How many sales are booked under this key's code.
    async fn booked(&self, key: &str) -> usize {
        let handle = self
            .server
            .db
            .tenant(&self.server.tenant)
            .await
            .expect("a handle");
        let mut found = handle
            .conn()
            .query("SELECT VALUE state FROM pos_sale WHERE local_code = $code")
            .bind(("code", format!("L-{key}")))
            .await
            .expect("asked");
        let states: Vec<String> = found.take(0).expect("states");
        assert!(
            states.iter().all(|state| state == "completed"),
            "{states:?}"
        );
        states.len()
    }

    async fn gated(&self) {
        let tier = json!({ "subject": "action:pos.flush_offline", "firstStep": "manager" });
        self.call("approvals.add_policy", tier).await;
    }

    /// The steps a manager has to decide.
    async fn inbox(&self) -> Vec<String> {
        let action = "approvals.inbox";
        let (_, _, inbox) = said_of(&self.server, &self.manager, action, &json!({}), None).await;
        let rows = inbox["rows"].as_array().expect("rows");
        rows.iter()
            .map(|row| row["id"].as_str().expect("a step").to_string())
            .collect()
    }

    async fn decide(&self, step: &str, decision: &str) {
        let action = "approvals.decide";
        let input = json!({ "step": step, "decision": decision, "reason": "So" });
        let (status, _, answer) = said_of(&self.server, &self.manager, action, &input, None).await;
        assert_eq!(status, 200, "{answer}");
    }
}

fn done(said: &str) -> (u16, Option<String>) {
    (200, Some(said.to_string()))
}

const ORDERS: [[&str; 2]; 2] = [["older", "newer"], ["newer", "older"]];

#[tokio::test]
async fn a_sale_two_clients_send_is_booked_once() {
    let desk = Till::open().await;
    for order in ORDERS {
        let sale = format!("free-{}", order[0]);
        for client in order {
            assert_eq!(desk.sends(client, &sale).await, done("done"), "{order:?}");
            assert_eq!(desk.booked(&sale).await, 1, "{client} of {order:?}");
        }
        // The newer one asks again, as after an answer it never heard.
        assert_eq!(desk.sends("newer", &sale).await, done("done; repeat"));
        assert_eq!(desk.booked(&sale).await, 1);
        assert_eq!(desk.booked(&format!("{sale}-other")).await, 1);
    }
    // At the same moment one may be told that the sale is on its way. That is
    // an error, so its client keeps the sale and sends it again.
    for round in 0..4 {
        let sale = format!("at-once-{round}");
        tokio::join!(desk.sends("older", &sale), desk.sends("newer", &sale));
        assert_eq!(desk.booked(&sale).await, 1);
        assert_eq!(desk.sends("older", &sale).await.0, 200);
        assert_eq!(desk.sends("newer", &sale).await.0, 200);
        assert_eq!(desk.booked(&sale).await, 1);
        assert_eq!(desk.booked(&format!("{sale}-other")).await, 1);
    }
    // One was booked before the other had to wait.
    for [first, _] in ORDERS {
        let sale = format!("before-{first}");
        assert_eq!(desk.sends(first, &sale).await, done("done"));
    }
    desk.gated().await;
    for [first, second] in ORDERS {
        let sale = format!("before-{first}");
        assert_eq!(desk.sends(second, &sale).await, done("waiting"));
        for step in desk.inbox().await {
            desk.decide(&step, "approved").await;
        }
        assert_eq!(desk.booked(&sale).await, 1, "{first}, then {second}");
    }
}

/// Both wait, and each is decided for itself: whichever is approved first books
/// the sale, and the other finds it booked. One that is refused takes nothing
/// from the one that is approved.
#[tokio::test]
async fn a_sale_two_clients_wait_with_is_booked_once() {
    let desk = Till::open().await;
    desk.gated().await;
    let (yes, no) = ("approved", "rejected");
    for order in ORDERS {
        for decisions in [[yes, yes], [no, yes], [yes, no]] {
            for last_first in [false, true] {
                let sale = format!("{}-{}-{last_first}", order[0], decisions.join("-"));
                let mut steps: Vec<String> = Vec::new();
                for client in order {
                    let sent = desk.sends(client, &sale).await;
                    assert_eq!(sent, done("waiting"), "{sale}");
                    let inbox = desk.inbox().await.into_iter();
                    let new: Vec<_> = inbox.filter(|step| !steps.contains(step)).collect();
                    steps.extend(new);
                }
                assert_eq!(steps.len(), 2, "{sale}");
                assert_eq!(desk.booked(&sale).await, 0, "{sale}");
                let mut each: Vec<_> = steps.iter().zip(decisions).collect();
                if last_first {
                    each.reverse();
                }
                for (step, decision) in each {
                    desk.decide(step, decision).await;
                }
                assert_eq!(desk.booked(&sale).await, 1, "{sale}");
                let newer = usize::from(order[1] == "newer");
                let became = if decisions[newer] == yes {
                    "approved"
                } else {
                    "refused"
                };
                let again = desk.sends("newer", &sale).await;
                assert_eq!(again, done(&format!("{became}; repeat")), "{sale}");
                assert_eq!(desk.booked(&sale).await, 1, "{sale}");
            }
        }
    }
}

// The hold is process-wide. Run each walk in its own copy of the test binary.
fn alone() -> bool {
    const CHILD: &str = "XLARGE_TILL_WALK";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let thread = std::thread::current();
    let walk = thread.name().expect("test name");
    let ran = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", walk])
        .env(CHILD, "1")
        .output()
        .expect("isolated walk");
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    false
}

#[tokio::test]
async fn a_completed_sale_earns_points_across_a_hold() {
    if !alone() {
        return;
    }
    let desk = Till::open().await;
    let customer = desk
        .call(
            "partners.create",
            json!({"name":"Deniz", "kind":"customer"}),
        )
        .await;
    let program = json!({"code":"PTS", "name":"Points", "kind":"points", "pointsPerKurus":"0.01"});
    let program = desk.call("loyalty.add_program", program).await;
    let card = json!({"code":"CARD", "program":program["id"], "partner":customer["id"]});
    desk.call("loyalty.issue_card", card).await;
    let sale = desk
        .call(
            "pos.open_sale",
            json!({"till":desk.till, "partner":customer["id"]}),
        )
        .await;
    let line = json!({"id":sale["id"], "version":sale["version"], "product":"PAPER", "qty":"2"});
    let sale = desk.call("pos.add_line", line).await;
    let pay = json!({"id":sale["id"], "version":sale["version"], "cash":"240"});
    desk.call("pos.complete", pay).await;
    entitlement::hold_back("pos", true);
    let drained = desk.call("events.drain", json!({})).await;
    assert_eq!(drained["failed"], 0);
    entitlement::hold_back("pos", false);
    let card = desk
        .call("loyalty.card_by_code", json!({"code":"CARD"}))
        .await;
    assert_eq!(card["points"], 240);
}

async fn bill(server: &Fixture, app: &str) -> Result<()> {
    let ctx = Ctx::system(&server.db, &server.files, "acme")
        .await?
        .acting_for("console", "7")?;
    let input = json!({"apps":[app], "role":"owner"});
    crate::modules::registry()?
        .call(&ctx, "workspace.set_billing", input)
        .await?;
    Ok(())
}

async fn add_till(server: &Fixture) -> Result<Value> {
    let ctx = Ctx::system(&server.db, &server.files, "acme").await?;
    let till = json!({"name":"New counter", "shelf":"STOCK"});
    crate::modules::registry()?
        .call(&ctx, "pos.add_till", till)
        .await
}

#[tokio::test]
async fn a_cancelled_till_is_not_writable_after_a_hold() -> Result<()> {
    if !alone() {
        return Ok(());
    }
    let server = ready().await;
    bill(&server, "pos").await?;
    entitlement::hold_back("pos", true);
    bill(&server, "stock").await?;
    entitlement::hold_back("pos", false);
    let refused = add_till(&server).await.expect_err("only stock is billed");
    assert_eq!(refused.code, "entitlement.not_enabled");
    Ok(())
}

#[tokio::test]
async fn a_till_billed_after_grace_is_available_after_a_hold() -> Result<()> {
    if !alone() {
        return Ok(());
    }
    let server = ready().await;
    let db = &server.db;
    db.set_clock(xlarge_platform::clock::Clock::fixed("2026-12-01T09:00:00Z").expect("day"));
    let handle = db.tenant_as_server(&server.tenant).await?;
    crate::workspace::begin_on_trial(db, &handle, "acme", None, &["pos".into()], "en").await?;
    db.advance_days(31);
    crate::trial::pass(db, &server.files).await?;
    let ctx = Ctx::system(db, &server.files, "acme").await?;
    crate::modules::registry()?
        .call(&ctx, "workspace.keep_app", json!({"id":"sales"}))
        .await?;
    db.advance_days(91);
    crate::trial::pass(db, &server.files).await?;
    assert!(!entitlement::live(db, "acme").await?.contains("pos"));
    entitlement::hold_back("pos", true);
    bill(&server, "pos").await?;
    entitlement::hold_back("pos", false);
    add_till(&server).await?;
    Ok(())
}

#[tokio::test]
async fn a_cafe_and_its_copy_keep_the_till_grant_during_a_hold() -> Result<()> {
    use xlarge_platform::{db::Db, files::Store, tenant};
    if !alone() {
        return Ok(());
    }
    entitlement::hold_back("pos", true);
    let db = Db::in_memory().await?;
    let files = Store::in_memory();
    let input = tenant::NewTenant {
        key: "cafe".into(),
        name: "Cafe".into(),
        timezone: None,
        base_currency: None,
        state: None,
    };
    crate::provision_as(&db, input, Some("cafe"), None).await?;
    let grants = entitlement::list(&db, "cafe").await?;
    for module in ["pos", "stock", "sales"] {
        assert!(grants.iter().any(|r| r.module == module && r.is_live()));
    }
    let until = "2099-01-01T00:00:00Z".parse().expect("term");
    for (key, end) in [
        ("limited", until),
        ("revoked", until),
        ("ended", chrono::DateTime::UNIX_EPOCH),
    ] {
        entitlement::grant(&db, "cafe", "pos", Some("till trial".into()), Some(end)).await?;
        entitlement::mark_read_only(&db.platform().await?, "cafe", &["pos".into()]).await?;
        if key == "revoked" {
            entitlement::revoke(&db, "cafe", "pos").await?;
        }
        let dump = tenant::export(&db, &files, "cafe").await?;
        let (_, skipped) = crate::restore(&db, &files, key, "Copy", &dump, "move").await?;
        assert_eq!(skipped.contains(&"pos".to_string()), key == "ended");
        let rows = entitlement::list(&db, key).await?;
        let till = rows.iter().find(|r| r.module == "pos").expect("till");
        assert_eq!(till.is_live(), key == "limited");
        assert_eq!(till.note.as_deref(), Some("till trial"));
        assert_eq!(till.until, Some(end));
        assert!(till.read_only);
        assert!(!entitlement::live(&db, key).await?.contains("pos"));
    }
    entitlement::hold_back("pos", false);
    assert!(entitlement::live(&db, "limited").await?.contains("pos"));
    Ok(())
}

#[tokio::test]
async fn review_approval_keeps_the_arrival_clock() -> Result<()> {
    use xlarge_platform::clock::Clock;
    let desk = Till::open_at(Some("2026-12-31T18:00:00Z")).await;
    desk.gated().await;
    let db = &desk.server.db;
    db.set_clock(Clock::fixed("2026-12-31T22:00:00Z").expect("arrival"));
    desk.call(
        "pos.flush_offline",
        json!({"till":desk.till,"tillNow":"2027-01-07T22:00:00Z",
        "sales":[{"key":"wait","localCode":"L-wait","cash":"120","soldAt":"2027-01-07T20:00:00Z",
        "lines":[{"product":"PAPER","qty":"1"}]}]}),
    )
    .await;
    db.set_clock(Clock::fixed("2027-01-02T10:00:00Z").expect("decision"));
    desk.decide(&desk.inbox().await[0], "approved").await;
    let rows: Vec<Value> = db
        .tenant(&desk.server.tenant)
        .await?
        .conn()
        .query(
            "SELECT completed_on, time::format(completed_at, '%H:%M') AS moment, code
                FROM pos_sale WHERE local_code = 'L-wait'",
        )
        .await?
        .take(0)?;
    assert_eq!(rows[0]["completed_on"], "2026-12-31");
    assert_eq!(rows[0]["moment"], "20:00");
    assert_eq!(rows[0]["code"], "SAT-2026-0001");
    Ok(())
}

/// Sold on 30 November and sent two days later. The manager answers in
/// January, when December is closed: neither the day of the sale nor the day
/// it came in is free, so all of it is written on the day of the answer. The
/// reason is the sale's own, a month after it closed.
#[tokio::test]
async fn a_late_approval_past_a_closed_month_writes_the_sale_on_one_day() -> Result<()> {
    use xlarge_platform::clock::Clock;
    let desk = Till::open_at(Some("2026-11-30T08:00:00Z")).await;
    desk.gated().await;
    let db = &desk.server.db;
    db.set_clock(Clock::fixed("2026-12-02T10:00:00Z").expect("arrival"));
    desk.call(
        "pos.flush_offline",
        json!({"till":desk.till,"tillNow":"2026-12-02T10:00:00Z",
        "sales":[{"key":"wait","localCode":"L-wait","cash":"120","soldAt":"2026-11-30T10:00:00Z",
        "lines":[{"product":"PAPER","qty":"1"}]}]}),
    )
    .await;
    db.set_clock(Clock::fixed("2027-01-05T10:00:00Z").expect("decision"));
    let handle = db.tenant(&desk.server.tenant).await?;
    handle
        .conn()
        .query("CREATE type::record('fiscal_period', '2026-12') SET state = 'closed'")
        .await?
        .check()?;
    desk.decide(&desk.inbox().await[0], "approved").await;
    let mut found = handle
        .conn()
        .query(
            "SELECT completed_on, date_reason, code FROM pos_sale WHERE local_code = 'L-wait';
             SELECT VALUE moved_on FROM stock_move WHERE reason = 'issue';
             SELECT VALUE payload.day FROM _outbox WHERE payload.reference = 'SAT-2027-0001';",
        )
        .await?;
    let sales: Vec<Value> = found.take(0)?;
    assert_eq!(
        sales,
        [
            json!({ "completed_on": "2027-01-05", "date_reason": "closed_later", "code": "SAT-2027-0001" })
        ]
    );
    let moved: Vec<String> = found.take(1)?;
    let booked: Vec<String> = found.take(2)?;
    assert_eq!((moved.len(), booked.len()), (2, 2));
    assert!(moved.iter().chain(&booked).all(|day| day == "2027-01-05"));
    Ok(())
}

/// Ink that costs 10 and sells for 20, and the walk of its shelf through the
/// doors people use: receipt, stocktake, till and ledger.
struct Ink {
    desk: Till,
    /// What the supplier was paid. Goods entered by hand are not told to the
    /// books, so it is added to what the stock account holds.
    paid: rust_decimal::Decimal,
    session: Value,
}

impl Ink {
    async fn open(qty: &str, paid: &str) -> Self {
        let desk = Till::open().await;
        let ink = json!({ "sku": "INK", "name": "Ink", "unit": "PCS" });
        let ink = desk.call("products.create", ink).await;
        let id = format!("product:{}", ink["id"].as_str().expect("an id"));
        let price = json!({ "id": id, "price": "20", "vat": "KDV0" });
        desk.call("sales.set_price", price).await;
        let goods =
            json!({ "sku": "INK", "from": "SUPPLIER", "to": "STOCK", "qty": qty, "value": paid });
        desk.call("stock.receive", goods).await;
        let session = json!({ "id": desk.till });
        let session = desk.call("pos.current_session", session).await["id"].clone();
        let paid = paid.parse().expect("an amount");
        Self {
            desk,
            paid,
            session,
        }
    }

    /// Sold without a connection three hours ago, and sent now.
    async fn late(&self, qty: &str) {
        let now = chrono::Utc::now();
        let sold = now - chrono::Duration::hours(3);
        let sale = json!({ "key": "ink", "localCode": "L-ink", "cash": "60", "soldAt": sold,
            "lines": [{ "product": "INK", "qty": qty }] });
        let queue = json!({ "till": self.desk.till, "tillNow": now, "sales": [sale] });
        self.desk.call("pos.flush_offline", queue).await;
    }

    async fn sold(&self, qty: &str, cash: &str) {
        let sale = json!({ "till": self.desk.till });
        let sale = self.desk.call("pos.open_sale", sale).await;
        let line =
            json!({ "id": sale["id"], "version": sale["version"], "product": "INK", "qty": qty });
        let sale = self.desk.call("pos.add_line", line).await;
        let paying = json!({ "id": sale["id"], "version": sale["version"], "cash": cash });
        self.desk.call("pos.complete", paying).await;
    }

    async fn counted(&self, qty: &str) {
        let count = json!({ "place": "STOCK" });
        let count = self.desk.call("stock.open_count", count).await;
        let line = json!({ "id": count["id"], "sku": "INK", "place": "STOCK", "counted": qty });
        self.desk.call("stock.count_line", line).await;
        let closing = json!({ "id": count["id"] });
        self.desk.call("stock.close_count", closing).await;
        for step in self.desk.inbox().await {
            self.desk.decide(&step, "approved").await;
        }
    }

    /// The sales the ledger check says were counted after, and what the list on
    /// hand says of the ink.
    async fn count_again(&self) -> (Vec<Value>, Value) {
        let found = self.desk.call("accounting.findings", json!({})).await;
        let found = found["rows"].as_array().expect("findings").iter();
        let found = found.filter(|row| row["kind"] == "counted_after");
        let levels = self.desk.call("stock.levels", json!({})).await;
        let levels = levels.as_array().expect("levels").clone();
        let ink = levels.iter().find(|row| row["sku"] == "INK");
        (found.cloned().collect(), ink.expect("ink")["state"].clone())
    }

    /// The stock account, the stock list, the cash account and the drawer.
    async fn stands(&self) -> [String; 4] {
        self.desk.call("events.drain", json!({})).await;
        self.desk.call("accounting.post", json!({})).await;
        let trial = self.desk.call("accounting.trial_balance", json!({})).await;
        let number = |value: &Value| -> rust_decimal::Decimal {
            value.as_str().expect("a number").parse().expect("a number")
        };
        let account = |code: &str| {
            let rows = trial["rows"].as_array().expect("rows");
            let row = rows.iter().find(|row| row["code"] == code);
            row.map_or(rust_decimal::Decimal::ZERO, |row| number(&row["balance"]))
        };
        let cost = self.desk.call("stock.cost", json!({ "sku": "INK" })).await;
        let worth = self.desk.call("stock.value", json!({})).await;
        let worth = worth["rows"].as_array().expect("rows").clone();
        let listed = worth.iter().find(|row| row["sku"] == "INK");
        let listed = listed.map_or(rust_decimal::Decimal::ZERO, |row| number(&row["value"]));
        assert_eq!(listed, number(&cost["onHandValue"]));
        let session = json!({ "id": self.session });
        let session = self.desk.call("pos.session", session).await;
        [
            account("153") + self.paid,
            listed,
            account("100"),
            number(&session["cash"]),
        ]
        .map(|amount| amount.normalize().to_string())
    }
}

/// One on the shelf and three sold without a connection. The count finds four
/// and they sell out at the till. Account and list agree all the way.
#[tokio::test]
async fn a_short_shelf_is_counted_and_sold_out_at_the_till() {
    let ink = Ink::open("1", "10").await;
    assert_eq!(ink.stands().await, ["10", "10", "0", "0"]);
    ink.late("3").await;
    assert_eq!(ink.stands().await, ["-20", "-20", "60", "60"]);
    ink.counted("4").await;
    assert_eq!(ink.stands().await, ["40", "40", "60", "60"]);
    ink.sold("4", "80").await;
    assert_eq!(ink.stands().await, ["0", "0", "140", "140"]);
}

/// Five on the shelf, three sold without a connection, and the count finds the
/// two that are left before the sale arrives. The sale is recorded as it is,
/// so its goods leave twice, and nothing is put back by itself: the ledger
/// check names the sale, and the list on hand the product, until the shelf is
/// counted again.
#[tokio::test]
async fn a_count_between_a_sale_and_its_arrival_is_asked_for_again() {
    let ink = Ink::open("5", "50").await;
    assert_eq!(ink.stands().await, ["50", "50", "0", "0"]);
    ink.counted("2").await;
    assert_eq!(ink.stands().await, ["20", "20", "0", "0"]);
    assert_eq!(ink.count_again().await, (vec![], json!("none")));
    ink.late("3").await;
    assert_eq!(ink.stands().await, ["-10", "-10", "60", "60"]);
    let (found, level) = ink.count_again().await;
    assert_eq!(level, "recount");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["severity"], "error");
    let named = found[0]["reference"].as_str().expect("a reference");
    let sale = named.strip_suffix(" · INK · STOCK").expect(named);
    assert!(sale.starts_with("SAT-"), "{named}");
    ink.counted("2").await;
    assert_eq!(ink.count_again().await, (vec![], json!("none")));
    assert_eq!(ink.stands().await, ["20", "20", "60", "60"]);
}
