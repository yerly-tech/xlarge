use rust_decimal::Decimal;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use super::{
    SALE_FIELDS, SESSION_FIELDS, at_places, currency, document_company, open_session_of, stale,
    till, till_company, totals_with,
};
use crate::model::{
    Cashier, Closing, NewSession, PinSet, SaleRow, Session, SessionRow, Signing, ZMethod, ZRate,
    ZReport, ZRow,
};

// ───────────────────────── the till's session (A46) ─────────────────────────

const Z_FIELDS: &str = "record::id(id) AS id, record::id(session_id) AS session, \
     record::id(till) AS till, till.name AS till_name, \
     record::id(closed_by) AS closed_by, closed_by.name AS closed_by_name, closed_at, receipts, first_code, last_code, \
     opening_cash, expected_cash, counted_cash, difference, net, vat, gross, currency, \
     methods, rates";

pub async fn session_row(handle: &Handle, id: &str) -> Result<SessionRow> {
    // The company session may not read the person's name, so this projection
    // stays on the editor connection and the predicate is the wall (spec 189).
    let _wall = handle.company_read();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {SESSION_FIELDS} FROM type::record('pos_session', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<SessionRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("pos.no_such_session"))
}

struct Figures {
    receipts: i64,
    first_code: Option<String>,
    last_code: Option<String>,
    methods: Vec<ZMethod>,
    rates: Vec<ZRate>,
    net: Decimal,
    vat: Decimal,
    gross: Decimal,
    cash: Decimal,
    card: Decimal,
    transfer: Decimal,
}

/// What a set of completed sales comes to, by payment method and by VAT rate.
fn figures(rows: &[SaleRow], places: u32, refunded_cash: Option<Decimal>) -> Figures {
    let (mut net, mut vat, mut cash, mut card, mut transfer, mut tips) = (
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
    );
    let mut rates: Vec<ZRate> = Vec::new();
    let mut codes: Vec<String> = Vec::new();
    for row in rows {
        let (views, row_net, row_vat) = totals_with(
            &row.lines,
            row.discount.unwrap_or(Decimal::ZERO),
            row.loyalty_discount,
            places,
        );
        net += row_net;
        vat += row_vat;
        tips += row.tip;
        for view in &views {
            match rates.iter_mut().find(|rate| rate.rate == view.line.rate) {
                Some(rate) => {
                    rate.net += view.net;
                    rate.vat += view.tax;
                }
                None => rates.push(ZRate {
                    rate: view.line.rate,
                    net: view.net,
                    vat: view.tax,
                }),
            }
        }
        let taken_cash = row.cash.unwrap_or(Decimal::ZERO) - row.change.unwrap_or(Decimal::ZERO);
        cash += taken_cash;
        card += row.card.unwrap_or(Decimal::ZERO);
        transfer += row.transfer.unwrap_or(Decimal::ZERO);
        if let Some(code) = row.code.clone() {
            codes.push(code);
        }
    }
    // A reversal in the same session already removed its sale from rows.
    // Only refunds of closed-session supplements are paid out separately.
    cash -= refunded_cash.unwrap_or_default();
    codes.sort();
    let mut methods = vec![ZMethod {
        method: "cash".into(),
        amount: at_places(cash, places),
    }];
    if !card.is_zero() {
        methods.push(ZMethod {
            method: "card".into(),
            amount: at_places(card, places),
        });
    }
    if !transfer.is_zero() {
        methods.push(ZMethod {
            method: "transfer".into(),
            amount: at_places(transfer, places),
        });
    }
    for rate in &mut rates {
        rate.net = at_places(rate.net, places);
        rate.vat = at_places(rate.vat, places);
    }
    Figures {
        receipts: i64::try_from(rows.len()).unwrap_or(i64::MAX),
        first_code: codes.first().cloned(),
        last_code: codes.last().cloned(),
        methods,
        rates,
        net: at_places(net, places),
        vat: at_places(vat, places),
        gross: at_places(net + vat + tips, places),
        cash: at_places(cash, places),
        card: at_places(card, places),
        transfer: at_places(transfer, places),
    }
}

/// The sales a session's report counts: its own, and the ones of the same till
/// that were completed after their own session had closed and since the till
/// last closed one. Those were paid by a link and finished late
/// (`completion::complete_paid`); each is in the first report after it, and a
/// session that has closed takes no more of them.
async fn completed_of(handle: &Handle, session: &str) -> Result<Vec<SaleRow>> {
    let _wall = handle.company_read();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "LET $here = type::record('pos_session', $session_id);
             LET $till = (SELECT VALUE till FROM $here WHERE state = 'open')[0];
             LET $last = (SELECT VALUE closed_at FROM pos_session
                 WHERE till = $till AND state = 'closed' AND id != $here
                 ORDER BY closed_at DESC LIMIT 1)[0];
             SELECT {SALE_FIELDS} FROM pos_sale
             WHERE state = 'completed'
                   AND (till_session = $here
                        OR ($till != NONE AND till = $till AND $last != NONE AND completed_at > $last
                            AND till_session.state = 'closed'
                            AND till_session.closed_at < completed_at
                            AND id IN (SELECT VALUE sale FROM pos_pay_link WHERE state = 'paid'))){READ_AND}"
        ))
        .bind(("session_id", session.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(3).map_err(AppError::from)
}

async fn z_of(handle: &Handle, session: &str) -> Result<Option<ZRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {Z_FIELDS} FROM pos_z
             WHERE session_id = type::record('pos_session', $session_id) LIMIT 1"
        ))
        .bind(("session_id", session.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ZRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// Supplements are computed from completed receipts, never added to the
/// signed figures or carried into another drawer.
async fn supplement(
    handle: &Handle,
    session: &str,
    places: u32,
) -> Result<(Option<Decimal>, Option<Decimal>)> {
    let (open, companies) = company::bound(handle);
    let rows: Vec<SaleRow> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {SALE_FIELDS} FROM pos_sale
             WHERE till_session = type::record('pos_session', $session_id)
               AND state IN ['completed', 'reversed'] AND after_count = true {READ_AND}"
        ))
        .bind(("session_id", session.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(0)?;
    if rows.is_empty() {
        return Ok((None, None));
    }
    let totals = figures(&rows, places, None);
    Ok((Some(totals.gross), Some(totals.cash)))
}

/// A session, with what it has taken so far, or the figures its Z report kept.
pub async fn session(ctx: &Ctx, id: &str) -> Result<Session> {
    let row = session_row(ctx.handle(), id).await?;
    let (currency, places) = currency(ctx).await?;
    if let Some(z) = z_of(ctx.handle(), id).await? {
        let amount = |name: &str| {
            z.methods
                .iter()
                .find(|method| method.method == name)
                .map_or(Decimal::ZERO, |method| method.amount)
        };
        let open = row.state == "open";
        let (late_gross, late_cash) = supplement(ctx.handle(), id, places).await?;
        return Ok(Session {
            corrected_difference: late_cash.map(|cash| z.difference - cash),
            late_gross,
            late_cash,
            open,
            row: SessionRow {
                receipts: Some(z.receipts),
                first_code: z.first_code.clone(),
                last_code: z.last_code.clone(),
                ..row
            },
            net: z.net,
            vat: z.vat,
            gross: z.gross,
            cash: amount("cash"),
            card: amount("card"),
            transfer: amount("transfer"),
            currency: z.currency,
        });
    }
    let rows = completed_of(ctx.handle(), id).await?;
    let figures = figures(&rows, places, row.refunded_cash);
    let open = row.state == "open";
    Ok(Session {
        late_gross: None,
        late_cash: None,
        corrected_difference: None,
        open,
        row: SessionRow {
            receipts: Some(figures.receipts),
            first_code: figures.first_code,
            last_code: figures.last_code,
            ..row
        },
        net: figures.net,
        vat: figures.vat,
        gross: figures.gross,
        cash: figures.cash,
        card: figures.card,
        transfer: figures.transfer,
        currency,
    })
}

/// Whether this person has a PIN on file.
async fn pin_enrolled(handle: &Handle, user: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("RETURN count(SELECT id FROM pos_cashier WHERE user = type::record('app_user', $user)) > 0")
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    Ok(response
        .take::<Option<bool>>(0)
        .map_err(AppError::from)?
        .unwrap_or(false))
}

/// Check a cashier's PIN: five wrong tries lock it for fifteen minutes (spec
/// 178, A50). The hash never leaves the database, and a wrong answer is
/// counted before it is answered (the counter is written inside the same
/// transaction, so a refusal does not undo its own count).
pub async fn verify_pin(handle: &Handle, user: &str, pin: &str) -> Result<()> {
    let mut counted = handle
        .guarded(
            "UPDATE pos_cashier SET failed_attempts = 0, locked_until = NONE
                 WHERE user = type::record('app_user', $user)
                     AND locked_until != NONE AND locked_until <= time::now();
             LET $row = (SELECT failed_attempts, locked_until, pin_hash FROM pos_cashier
                 WHERE user = type::record('app_user', $user))[0];
             IF $row = NONE OR $row.pin_hash = NONE {
                 RETURN 'none';
             };
             IF $row.locked_until != NONE AND $row.locked_until > time::now() {
                 RETURN 'locked';
             };
             IF crypto::argon2::compare($row.pin_hash, $pin) {
                 UPDATE pos_cashier SET failed_attempts = 0, locked_until = NONE
                     WHERE user = type::record('app_user', $user);
                 RETURN 'ok';
             };
             UPDATE pos_cashier SET failed_attempts = failed_attempts + 1
                 WHERE user = type::record('app_user', $user);
             LET $locked = (UPDATE pos_cashier SET locked_until = time::now() + 15m
                 WHERE user = type::record('app_user', $user)
                     AND failed_attempts >= 5 AND locked_until = NONE
                 RETURN VALUE id);
             RETURN IF array::len($locked) > 0 THEN 'locked_now' ELSE 'wrong' END;",
        )
        .bind("user", user.to_string())
        .bind("pin", pin.to_string())
        .run_block()
        .await?;
    let outcome: Option<String> = counted.answer()?;
    match outcome.as_deref() {
        Some("ok") => Ok(()),
        Some("none") => Err(AppError::new("pos.no_pin").on_field("pin")),
        Some("locked" | "locked_now") => Err(AppError::new("pos.pin_locked").on_field("pin")),
        _ => Err(AppError::new("pos.pin_wrong").on_field("pin")),
    }
}

/// A PIN where one is enrolled; nothing where the person has none, so a
/// workspace that never turned cashier PINs on still sells.
async fn verify_pin_if_enrolled(handle: &Handle, user: &str, pin: Option<&str>) -> Result<()> {
    if !pin_enrolled(handle, user).await? {
        return Ok(());
    }
    let pin = pin.ok_or_else(|| AppError::new("pos.pin_needed").on_field("pin"))?;
    verify_pin(handle, user, pin).await
}

/// Set or replace a cashier's PIN: four to six digits, kept as an argon2 hash.
pub async fn enroll_cashier(ctx: &Ctx, input: PinSet) -> Result<Cashier> {
    let handle = ctx.handle();
    let user = input
        .user
        .clone()
        .unwrap_or_else(|| ctx.principal().user.clone());
    let pin = input.pin.trim();
    if pin.len() < 4 || pin.len() > 6 || !pin.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::new("pos.bad_pin").on_field("pin"));
    }
    if xlarge_platform::identity::get_by_id(handle, &user)
        .await
        .is_err()
    {
        return Err(AppError::not_found("pos.no_such_person").on_field("user"));
    }
    handle
        .guarded(
            "LET $existing = (SELECT VALUE id FROM pos_cashier
                 WHERE user = type::record('app_user', $user))[0];
             IF $existing = NONE {
                 CREATE pos_cashier SET user = type::record('app_user', $user),
                     pin_hash = crypto::argon2::generate($pin);
             } ELSE {
                 UPDATE pos_cashier SET pin_hash = crypto::argon2::generate($pin),
                     failed_attempts = 0, locked_until = NONE, set_at = time::now()
                 WHERE user = type::record('app_user', $user);
             };",
        )
        .bind("user", user.clone())
        .bind("pin", pin.to_string())
        .run()
        .await?;
    cashier(handle, &user)
        .await?
        .ok_or_else(|| AppError::internal("pos.pin_not_written"))
}

async fn cashier(handle: &Handle, user: &str) -> Result<Option<Cashier>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(user) AS user, user.name AS name, user.email AS email,
                 locked_until FROM pos_cashier
             WHERE user = type::record('app_user', $user)",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Cashier> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The cashiers with a PIN, never the hash.
pub async fn cashiers(ctx: &Ctx) -> Result<Vec<Cashier>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(user) AS user, user.name AS name, user.email AS email,
                 locked_until FROM pos_cashier ORDER BY email",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Sign in to a till with a PIN (spec 178, A50): the person the session is
/// already acting as, checked against the till's PIN.
pub async fn sign_in(ctx: &Ctx, signing: Signing) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let till = till(handle, &signing.till).await?;
    if !till.active {
        return Err(AppError::new("pos.till_closed").on_field("till"));
    }
    let user = ctx.principal().user.clone();
    if !pin_enrolled(handle, &user).await? {
        return Err(AppError::new("pos.no_pin").on_field("pin"));
    }
    verify_pin(handle, &user, &signing.pin).await?;
    let session = open_session_of(handle, &till.id).await?;
    Ok(serde_json::json!({
        "user": user,
        "till": till.id,
        "tillName": till.name,
        "session": session.map(|row| row.id),
    }))
}

/// Open a till's session, with the cash counted into its drawer. One open
/// session per till.
pub async fn open_session(ctx: &Ctx, input: NewSession) -> Result<Session> {
    let handle = ctx.handle();
    let till = till(handle, &input.till).await?;
    if !till.active {
        return Err(AppError::new("pos.till_closed").on_field("till"));
    }
    // A person with a PIN on file signs in with it (spec 178, A50).
    verify_pin_if_enrolled(handle, &ctx.principal().user, input.pin.as_deref()).await?;
    super::Purpose::Session.check_session(open_session_of(handle, &till.id).await?.is_some())?;
    let opening = input.opening_cash.unwrap_or(Decimal::ZERO);
    if opening < Decimal::ZERO {
        return Err(AppError::new("pos.bad_opening_cash").on_field("opening_cash"));
    }
    super::completion::resume_at(ctx, &till.id).await?;
    let id = ids::new_id();
    let company = company::write_company(handle, Some(&till_company(handle, &till.id).await?))?;
    let created = handle
        .guarded(
            "CREATE type::record('pos_session', $id) SET
                 till = type::record('pos_till', $till),
                 company = type::record('company', $company),
                 opened_at = type::datetime($opened), opened_by = type::record('app_user', $by),
                 cashier = type::record('app_user', $by),
                 opening_cash = <decimal>$opening;",
        )
        .bind("id", &id)
        .bind("till", &till.id)
        .bind("company", &company)
        .bind("by", ctx.principal().user.clone())
        .bind("opening", opening.to_string())
        .bind("opened", ctx.now())
        .run()
        .await;
    if let Err(err) = created {
        if err.code == "db.duplicate" {
            return Err(AppError::new("pos.session_open").on_field("till"));
        }
        return Err(err);
    }
    session(ctx, &id).await
}

/// Close a session with the cash counted out of the drawer: the difference is
/// posted once, and the Z report is written and kept.
///
/// Every sale moves the session's version, so the screen it is closed from is
/// often older than it. That refuses nobody: the figures are the session's own
/// when it closes, and a sale completed meanwhile has them read again.
pub async fn close_session(ctx: &Ctx, closing: Closing) -> Result<ZReport> {
    for _ in 0..5 {
        match close_as_it_is(ctx, &closing).await {
            Err(err) if err.code == "pos.stale" => {}
            answered => return answered,
        }
    }
    Err(stale(&closing.id))
}

async fn close_as_it_is(ctx: &Ctx, closing: &Closing) -> Result<ZReport> {
    let handle = ctx.handle();
    let now = session_row(handle, &closing.id).await?;
    if now.state != "open" {
        return Err(AppError::new("pos.session_closed"));
    }
    if closing.version > now.version {
        return Err(stale(&closing.id));
    }
    if closing.counted_cash < Decimal::ZERO {
        return Err(AppError::new("pos.bad_counted_cash").on_field("counted_cash"));
    }
    let (currency, places) = currency(ctx).await?;
    let rows = completed_of(handle, &closing.id).await?;
    let figures = figures(&rows, places, now.refunded_cash);
    let expected = at_places(now.opening_cash + figures.cash, places);
    let difference = at_places(closing.counted_cash - expected, places);
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let kind = if difference > Decimal::ZERO {
        books::kind::COUNTER_OVER
    } else {
        books::kind::COUNTER_SHORT
    };
    let books = books::statement();
    let methods = serde_json::to_value(&figures.methods)
        .map_err(|_| AppError::internal("action.bad_output"))?;
    let rates = serde_json::to_value(&figures.rates)
        .map_err(|_| AppError::internal("action.bad_output"))?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $closed = (UPDATE type::record('pos_session', $id) SET
                 state = 'closed', closed_at = time::now(), counted_at = type::datetime($counted_at),
                 closed_by = type::record('app_user', $by),
                 counted_cash = <decimal>$counted,
                 expected_cash = <decimal>$expected,
                 difference = <decimal>$difference,
                 receipts = $receipts,
                 first_code = IF $first = '-' THEN NONE ELSE <string>$first END,
                 last_code = IF $last = '-' THEN NONE ELSE <string>$last END,
                 version = version + 1
             WHERE version = $version AND state = 'open'{READ_AND} RETURN VALUE id);
             IF array::len($closed) = 0 {{
                 THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
             }};
             CREATE pos_z SET
                 session_id = type::record('pos_session', $id),
                 till = type::record('pos_till', $till),
                 closed_by = type::record('app_user', $by),
                 receipts = $receipts,
                 first_code = IF $first = '-' THEN NONE ELSE <string>$first END,
                 last_code = IF $last = '-' THEN NONE ELSE <string>$last END,
                 opening_cash = <decimal>$opening, expected_cash = <decimal>$expected,
                 counted_cash = <decimal>$counted, difference = <decimal>$difference,
                 net = <decimal>$net, vat = <decimal>$vat, gross = <decimal>$gross,
                 currency = $currency,
                 methods = array::map($methods, |$method| {{
                     method: $method.method, amount: type::decimal($method.amount)
                 }}),
                 rates = array::map($rates, |$rate| {{
                     rate: type::decimal($rate.rate), net: type::decimal($rate.net),
                     vat: type::decimal($rate.vat)
                 }});
             IF <decimal>$difference != 0dec {{ {books}; }};"
        ))
        .bind("id", closing.id.clone())
        .bind("counted_at", ctx.now())
        .bind("till", now.till.clone())
        .bind("by", ctx.principal().user.clone())
        .bind("version", now.version)
        .bind("counted", closing.counted_cash.to_string())
        .bind("expected", expected.to_string())
        .bind("difference", difference.to_string())
        .bind("receipts", figures.receipts)
        .bind(
            "first",
            figures.first_code.clone().unwrap_or_else(|| "-".into()),
        )
        .bind(
            "last",
            figures.last_code.clone().unwrap_or_else(|| "-".into()),
        )
        .bind("opening", now.opening_cash.to_string())
        .bind("net", figures.net.to_string())
        .bind("vat", figures.vat.to_string())
        .bind("gross", figures.gross.to_string())
        .bind("currency", currency.clone())
        .bind("methods", methods)
        .bind("rates", rates)
        .bind(
            "books_document",
            format!("pos_session:{}:difference", closing.id),
        )
        .bind("books_kind", kind)
        .bind("books_day", today.clone())
        .bind("books_reference", closing.id.clone())
        .bind("books_partner", Option::<String>::None)
        .bind("books_amount", difference.abs().to_string())
        .bind("books_vat", "0")
        .bind(
            "books_company",
            document_company(handle, "pos_session", &closing.id, "pos.no_such_session").await?,
        )
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    z_report(ctx, &closing.id).await
}

/// A closed session's Z report.
pub async fn z_report(ctx: &Ctx, session: &str) -> Result<ZReport> {
    let row = session_row(ctx.handle(), session).await?;
    let z = z_of(ctx.handle(), session)
        .await?
        .ok_or_else(|| AppError::new("pos.not_closed").on_field("id"))?;
    let (_, places) = currency(ctx).await?;
    let (late_gross, late_cash) = supplement(ctx.handle(), session, places).await?;
    Ok(ZReport {
        corrected_difference: late_cash.map(|cash| z.difference - cash),
        session: row,
        z,
        late_gross,
        late_cash,
    })
}

/// The open session of a till, as a screen reads it, or none.
pub async fn current_session(ctx: &Ctx, till: &str) -> Result<Option<Session>> {
    match open_session_of(ctx.handle(), till).await? {
        Some(row) => Ok(Some(session(ctx, &row.id).await?)),
        None => Ok(None),
    }
}
