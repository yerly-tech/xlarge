//! A customer's quotes in the portal and their decision (spec 018), through a
//! real portal session, with a test for each thing that must not happen: a
//! draft shown, another customer's quote found, a decision without the code,
//! a code guessed, used twice, re-requested inside its lock or its cooldown,
//! or sent more than three times an hour.

use rust_decimal::Decimal;
use xlarge_module_customer_portal::{actions, quotes};
use xlarge_module_sales::model::{At, NewLine, NewQuote};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant};

struct World {
    db: Db,
    handle: Handle,
    staff: Ctx,
    /// A customer with an address on file, and one without.
    written: String,
    silent: String,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_customer_portal::migrate(&handle).await?;
    for module in [
        "partners",
        "lab_samples",
        "lab_reports",
        "sales",
        "customer_portal",
    ] {
        entitlement::grant(&db, "acme", module, None, None).await?;
    }
    identity::create_user(
        &handle,
        NewUser {
            email: "clerk@example.com".into(),
            name: "A clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "clerk@example.com", "a long enough password").await?;
    let staff = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let mut customers = Vec::new();
    for partner in [
        serde_json::json!({ "name": "Deniz Su", "kind": "customer", "email": "deniz@example.com",
            "firstName": "Deniz", "familyName": "Su" }),
        serde_json::json!({ "name": "Quiet Foods", "kind": "customer", "taxNumber": "1234567890" }),
    ] {
        customers.push(
            xlarge_module_partners::actions::create(
                &handle,
                serde_json::from_value(partner).expect("a partner"),
            )
            .await?
            .id,
        );
    }
    handle
        .conn()
        .query(
            "CREATE product:visit SET sku = 'VISIT', name = 'Sampling visit',
                 unit = (SELECT VALUE id FROM uom WHERE code = 'PCS')[0];
             CREATE list_price:product_visit SET product = product:visit,
                 price = 800dec, vat = 'KDV20';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let silent = customers.pop().expect("silent");
    let written = customers.pop().expect("written");
    Ok(World {
        db,
        handle,
        staff,
        written,
        silent,
    })
}

/// A quote for a customer, sent unless `draft`.
async fn a_quote(world: &World, partner: &str, draft: bool) -> Result<String> {
    a_quote_by(world, &world.staff, partner, draft).await
}

/// The same, written by somebody in another company (spec 189).
async fn a_quote_by(world: &World, staff: &Ctx, partner: &str, draft: bool) -> Result<String> {
    let quote = xlarge_module_sales::actions::create(
        staff,
        NewQuote {
            partner: partner.into(),
            currency: None,
            valid_until: Some("2099-12-31".into()),
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    xlarge_module_sales::actions::add_line(
        staff,
        NewLine {
            id: quote.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: Decimal::ONE,
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
        },
    )
    .await?;
    if !draft {
        let now = xlarge_module_sales::actions::get(&world.handle, &quote.row.id).await?;
        xlarge_module_sales::actions::send(
            staff,
            At {
                id: now.row.id.clone(),
                version: now.row.version,
            },
        )
        .await?;
    }
    Ok(quote.row.id)
}

/// The customer's browser, following the link the laboratory issued them.
async fn following(world: &World, partner: &str) -> Result<Ctx> {
    let issued = actions::issue(
        &world.staff,
        serde_json::from_value(serde_json::json!({ "partner": partner })).expect("a partner"),
    )
    .await?;
    let opened = actions::open(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "link": issued.secret_link })).expect("a link"),
    )
    .await?;
    let token = opened.session["token"]
        .as_str()
        .expect("a session")
        .to_string();
    Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await
}

fn about(quote: &str) -> quotes::AboutQuote {
    quotes::AboutQuote {
        quote: Some(quote.into()),
    }
}

fn deciding(quote: &str, decision: &str, code: &str) -> quotes::Deciding {
    quotes::Deciding {
        quote: quote.into(),
        decision: decision.into(),
        one_time_code: code.into(),
        add: Vec::new(),
    }
}

/// Moves every code of a link back by `minutes`, as time would.
async fn later(world: &World, minutes: i64) -> Result<()> {
    world
        .handle
        .conn()
        .query("UPDATE portal_code SET requested_at = requested_at - <duration> $by")
        .bind(("by", format!("{minutes}m")))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// A customer sees their quotes that left draft and nothing else: no draft,
/// and another customer's quote is not found (sales holds the rule, 858; this
/// is it through a real portal session).
#[tokio::test]
async fn a_customer_sees_their_sent_quotes_and_no_draft() -> Result<()> {
    let world = ready().await?;
    let sent = a_quote(&world, &world.written, false).await?;
    let draft = a_quote(&world, &world.written, true).await?;
    let theirs = a_quote(&world, &world.silent, false).await?;
    let customer = following(&world, &world.written).await?;
    let listed: Vec<String> = quotes::quotes(&customer)
        .await?
        .rows
        .into_iter()
        .map(|quote| quote.quote.id)
        .collect();
    assert_eq!(listed, vec![sent.clone()]);
    for hidden in [&draft, &theirs] {
        let refused = quotes::quote(&customer, about(hidden))
            .await
            .expect_err("a draft or another customer's quote was shown");
        assert_eq!(refused.code, "sales.no_such_quote");
    }
    let shown = quotes::quote(&customer, about(&sent)).await?;
    assert!(shown.decidable && !shown.ask_the_laboratory);
    Ok(())
}

/// A portal link belongs to one company: the customer sees the quotes sent to
/// their partner by the company that issued the link, not another company
/// quote (security review 2026-11-27).
#[tokio::test]
async fn a_customer_reads_only_the_issuing_company_quotes() -> Result<()> {
    let world = ready().await?;
    let first = a_quote(&world, &world.written, false).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let ada = identity::create_user(
        &world.handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &ada.id).await?;
    let grant =
        identity::sign_in(&world.handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let second = a_quote_by(&world, &south, &world.written, false).await?;

    // The person in the first company cannot open the other company quote,
    // and neither can the customer link issued in the first company.
    let hidden = xlarge_module_sales::actions::get(world.staff.handle(), &second).await;
    assert_eq!(
        hidden
            .expect_err("a person read another company's quote")
            .code,
        "sales.quote_not_found"
    );
    let customer = following(&world, &world.written).await?;
    let listed: Vec<String> = quotes::quotes(&customer)
        .await?
        .rows
        .into_iter()
        .map(|quote| quote.quote.id)
        .collect();
    assert!(
        listed.contains(&first),
        "{listed:?} has no first-company quote"
    );
    assert!(
        !listed.contains(&second),
        "{listed:?} has a second-company quote"
    );
    let hidden = quotes::quote(&customer, about(&second))
        .await
        .expect_err("the portal read another company quote");
    assert_eq!(hidden.code, "sales.no_such_quote");
    let shown = quotes::quote(&customer, about(&first)).await?;
    assert!(shown.decidable);
    Ok(())
}

/// The code goes to the address on file; a wrong one is refused with the
/// tries left; the right one decides the quote, once, and the decision names
/// the link and the address. The same code decides nothing else.
// invariant 859
#[tokio::test]
async fn a_quote_is_decided_with_the_code_mailed_for_it_once() -> Result<()> {
    let world = ready().await?;
    let first = a_quote(&world, &world.written, false).await?;
    let second = a_quote(&world, &world.written, false).await?;
    let customer = following(&world, &world.written).await?;
    let refused = quotes::decide(&customer, deciding(&first, "accept", "000000"))
        .await
        .expect_err("a decision with no code asked for");
    assert_eq!(refused.code, "customer_portal.code_expired");

    let (sent, code) = quotes::request_code(&customer, about(&first)).await?;
    assert_eq!(sent.sent_to, "d***@example.com");
    let wrong = if code == "111111" { "222222" } else { "111111" };
    let refused = quotes::decide(&customer, deciding(&first, "accept", wrong))
        .await
        .expect_err("a wrong code");
    assert_eq!(refused.code, "customer_portal.wrong_code");
    assert_eq!(refused.params.get("left").map(String::as_str), Some("4"));

    let decided = quotes::decide(&customer, deciding(&first, "accept", &code)).await?;
    assert_eq!(decided.quote.state, "accepted");
    assert_eq!(decided.email, "deniz@example.com");
    assert!(!decided.link.is_empty());
    let kept = xlarge_module_sales::actions::get(&world.handle, &first).await?;
    assert_eq!(
        kept.row.decided_by.as_deref(),
        Some("portal: deniz@example.com")
    );

    let refused = quotes::decide(&customer, deciding(&first, "reject", &code))
        .await
        .expect_err("decided twice");
    assert_eq!(refused.code, "customer_portal.code_expired");
    let refused = quotes::decide(&customer, deciding(&second, "accept", &code))
        .await
        .expect_err("one quote's code decided another");
    assert_eq!(refused.code, "customer_portal.code_expired");
    // And the database will not touch a spent code, whoever asks.
    let touched = world
        .handle
        .conn()
        .query("UPDATE portal_code SET tries = tries + 1 WHERE used_at != NONE")
        .await
        .and_then(|mut response| response.take::<Vec<serde_json::Value>>(0));
    assert!(touched.is_err(), "a used code was changed");
    Ok(())
}

/// Five wrong tries: the fifth answers locked, the right code is refused after
/// it, and no new code is sent inside the lock.
// invariant 860
// invariant 861
#[tokio::test]
async fn five_wrong_tries_lock_the_link() -> Result<()> {
    let world = ready().await?;
    let quote = a_quote(&world, &world.written, false).await?;
    let customer = following(&world, &world.written).await?;
    let (_, code) = quotes::request_code(&customer, about(&quote)).await?;
    let wrong = if code == "111111" { "222222" } else { "111111" };
    for attempt in 1..=5 {
        let refused = quotes::decide(&customer, deciding(&quote, "accept", wrong))
            .await
            .expect_err("a wrong code");
        let expected = if attempt == 5 {
            "customer_portal.code_locked"
        } else {
            "customer_portal.wrong_code"
        };
        assert_eq!(refused.code, expected, "attempt {attempt}");
    }
    let refused = quotes::decide(&customer, deciding(&quote, "accept", &code))
        .await
        .expect_err("the right code after the lock");
    assert_eq!(refused.code, "customer_portal.code_locked");
    later(&world, 1).await?;
    let refused = quotes::request_code(&customer, about(&quote))
        .await
        .expect_err("a new code inside the lock");
    assert_eq!(refused.code, "customer_portal.code_locked");
    Ok(())
}

/// Two wrong codes at once both count. A write of the number each one read
/// would leave the counter at one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_wrong_codes_at_once_both_count() -> Result<()> {
    for round in 0..8 {
        let world = ready().await?;
        let customer = following(&world, &world.written).await?;
        let quote = a_quote(&world, &world.written, false).await?;
        let (_, code) = quotes::request_code(&customer, about(&quote)).await?;
        let wrong = if code == "111111" { "222222" } else { "111111" };
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let ctx = customer.clone();
            let asked = deciding(&quote, "accept", wrong);
            tasks.push(tokio::spawn(async move {
                quotes::decide(&ctx, asked)
                    .await
                    .map(|_| ())
                    .map_err(|err| err.code)
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(task.await.expect("a try panicked"));
        }
        assert!(
            outcomes
                .iter()
                .all(|one| one.as_ref().err().map(String::as_str)
                    == Some("customer_portal.wrong_code")),
            "round {round}: {outcomes:?}"
        );
        let row: Option<serde_json::Value> = world
            .handle
            .conn()
            .query("SELECT tries FROM portal_code WHERE quote = $quote ORDER BY id LIMIT 1")
            .bind(("quote", quote.clone()))
            .await?
            .take(0)?;
        let tries = row
            .as_ref()
            .and_then(|row| row.get("tries"))
            .and_then(|n| n.as_i64());
        assert_eq!(tries, Some(2), "round {round}: {row:?}");
    }
    Ok(())
}

/// Two requests at the same moment used to both see the hour still open and
/// both send. The cap is one row both of them write, so one is sent and the
/// other waits (872).
#[tokio::test]
async fn two_code_requests_at_once_send_one() -> Result<()> {
    let world = ready().await?;
    let quote = a_quote(&world, &world.written, false).await?;
    let customer = following(&world, &world.written).await?;
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let ctx = customer.clone();
        let asked = about(&quote);
        tasks.push(tokio::spawn(async move {
            quotes::request_code(&ctx, asked)
                .await
                .map(|_| ())
                .map_err(|err| err.code)
        }));
    }
    let mut outcomes = Vec::new();
    for task in tasks {
        outcomes.push(task.await.expect("a request panicked"));
    }
    let sent = outcomes.iter().filter(|one| one.is_ok()).count();
    let waiting = outcomes
        .iter()
        .filter(|one| {
            one.as_ref().err().map(String::as_str) == Some("customer_portal.code_cooldown")
        })
        .count();
    assert_eq!(sent, 1, "{outcomes:?}");
    assert_eq!(waiting, 1, "{outcomes:?}");
    let codes: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM portal_code WHERE quote = $quote")
        .bind(("quote", quote))
        .await?
        .take(0)?;
    assert_eq!(codes.len(), 1, "{codes:?}");
    Ok(())
}

/// The address a code was mailed to goes when the customer is erased. The
/// field is theirs (`[[personal]]`), and the statement erasure runs can clear
/// it.
#[tokio::test]
async fn erasure_clears_the_address_a_code_was_mailed_to() -> Result<()> {
    let world = ready().await?;
    let quote = a_quote(&world, &world.written, false).await?;
    let customer = following(&world, &world.written).await?;
    quotes::request_code(&customer, about(&quote)).await?;
    let before: Option<String> = world
        .handle
        .conn()
        .query("SELECT VALUE email FROM portal_code WHERE quote = $quote ORDER BY id LIMIT 1")
        .bind(("quote", quote.clone()))
        .await?
        .take(0)?;
    let before = before.expect("the mailed address");
    assert!(before.contains('@'), "{before}");
    world
        .handle
        .conn()
        .query(
            "UPDATE portal_code SET email = 'Erased #1'
             WHERE partner = type::record('partner', $partner)",
        )
        .bind(("partner", world.written.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let after: Option<String> = world
        .handle
        .conn()
        .query("SELECT VALUE email FROM portal_code WHERE quote = $quote ORDER BY id LIMIT 1")
        .bind(("quote", quote))
        .await?
        .take(0)?;
    assert_eq!(after.as_deref(), Some("Erased #1"));
    Ok(())
}

/// A new code waits half a minute after the last, and a link is sent at most
/// three an hour.
// invariant 872
#[tokio::test]
async fn codes_are_not_sent_too_often() -> Result<()> {
    let world = ready().await?;
    let quote = a_quote(&world, &world.written, false).await?;
    let customer = following(&world, &world.written).await?;
    quotes::request_code(&customer, about(&quote)).await?;
    let refused = quotes::request_code(&customer, about(&quote))
        .await
        .expect_err("a second code at once");
    assert_eq!(refused.code, "customer_portal.code_cooldown");
    for _ in 0..2 {
        later(&world, 1).await?;
        quotes::request_code(&customer, about(&quote)).await?;
    }
    later(&world, 1).await?;
    let refused = quotes::request_code(&customer, about(&quote))
        .await
        .expect_err("a fourth code in the hour");
    assert_eq!(refused.code, "customer_portal.too_many_codes");
    later(&world, 60).await?;
    quotes::request_code(&customer, about(&quote)).await?;
    Ok(())
}

/// A customer with no address on file sees the quote and is asked to call the
/// laboratory; no code is sent anywhere.
#[tokio::test]
async fn a_customer_with_no_address_asks_the_laboratory() -> Result<()> {
    let world = ready().await?;
    let quote = a_quote(&world, &world.silent, false).await?;
    let customer = following(&world, &world.silent).await?;
    let shown = quotes::quote(&customer, about(&quote)).await?;
    assert!(shown.ask_the_laboratory && !shown.decidable);
    let refused = quotes::request_code(&customer, about(&quote))
        .await
        .expect_err("a code with nowhere to go");
    assert_eq!(refused.code, "customer_portal.ask_the_laboratory");
    Ok(())
}

/// A customer sees their own issued invoices beside their quotes: not a draft,
/// not a cancelled one, not another customer's (spec 020).
#[tokio::test]
async fn a_customer_sees_their_issued_invoices_and_nobody_else_s() -> Result<()> {
    use xlarge_module_invoice::invoices;
    use xlarge_module_invoice::model::{At as InvoiceAt, Issuing, NewInvoice};
    let world = ready().await?;
    xlarge_module_invoice::migrate(&world.handle).await?;
    xlarge_module_invoice::extend(&world.handle).await?;
    xlarge_module_invoice::identity::set(
        &world.staff,
        serde_json::from_value(
            serde_json::json!({ "legalName": "Acme", "taxNumber": "1234567890" }),
        )
        .expect("an identity"),
    )
    .await?;
    let write = |partner: String| {
        let staff = world.staff.clone();
        async move {
            let draft = invoices::create(
                &staff,
                NewInvoice {
                    partner,
                    currency: None,
                    payment_days: Some(30),
                    note: None,
                },
            )
            .await?;
            invoices::add_line(
                &staff,
                serde_json::from_value(serde_json::json!({
                    "id": draft.row.id, "product": "VISIT", "qty": "1",
                    "unitPrice": "800", "vatCode": "KDV20",
                }))
                .expect("a line"),
            )
            .await?;
            invoices::get(staff.handle(), &draft.row.id).await
        }
    };
    let issue = |draft: xlarge_module_invoice::model::Invoice| {
        let staff = world.staff.clone();
        async move {
            invoices::issue(
                &staff,
                Issuing {
                    id: draft.row.id.clone(),
                    version: draft.row.version,
                    rate: None,
                },
            )
            .await
        }
    };
    let mine = issue(write(world.written.clone()).await?).await?;
    let gone = issue(write(world.written.clone()).await?).await?;
    invoices::cancel(
        &world.staff,
        InvoiceAt {
            id: gone.row.id.clone(),
            version: gone.row.version,
        },
    )
    .await?;
    write(world.written.clone()).await?;
    issue(write(world.silent.clone()).await?).await?;

    let customer = following(&world, &world.written).await?;
    let listed = xlarge_module_customer_portal::invoices::invoices(&customer).await?;
    let ids: Vec<&str> = listed.rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, [mine.row.id.as_str()]);
    assert_eq!(listed.rows[0].gross, Decimal::from(960));
    assert_eq!(
        listed.rows[0].open,
        Decimal::from(960),
        "nothing paid yet (spec 026)"
    );
    assert_eq!(listed.rows[0].payment_state, "open");
    assert_eq!(listed.rows[0].number, mine.row.number);
    let staff_side = xlarge_module_customer_portal::invoices::invoices(&world.staff)
        .await
        .expect_err("not a portal session");
    assert_eq!(staff_side.code, "portal.only_for_a_customer");
    Ok(())
}

/// One code pressed twice at once decides the quote once. The press the
/// unique `portal_code_use` row refused is told the code is spent, as a
/// second press after the first is (invariant 859). It used to go on to the
/// decision, which the quote's own state then refused with another answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_code_pressed_twice_at_once_decides_once() -> Result<()> {
    for round in 0..10 {
        // A world each round: a link asks for one code every thirty seconds.
        let world = ready().await?;
        let customer = following(&world, &world.written).await?;
        let quote = a_quote(&world, &world.written, false).await?;
        let (_, code) = quotes::request_code(&customer, about(&quote)).await?;
        let mut tasks = Vec::new();
        for decision in ["accept", "reject"] {
            let ctx = customer.clone();
            let asked = deciding(&quote, decision, &code);
            tasks.push(tokio::spawn(async move {
                quotes::decide(&ctx, asked).await.map(|_| ())
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(
                task.await
                    .expect("a press panicked")
                    .map_err(|err| err.code),
            );
        }
        outcomes.sort();
        assert_eq!(outcomes[0], Ok(()), "round {round}: {outcomes:?}");
        assert_eq!(
            outcomes[1],
            Err("customer_portal.code_expired".to_string()),
            "round {round}"
        );
        // The database kept one spend row for the code, whichever press won.
        let uses: Option<i64> = world
            .handle
            .conn()
            .query(
                "RETURN count(SELECT id FROM portal_code_use
                     WHERE code IN (SELECT VALUE id FROM portal_code WHERE quote = $quote))",
            )
            .bind(("quote", quote.clone()))
            .await?
            .take(0)?;
        assert_eq!(uses, Some(1), "round {round}");
    }
    Ok(())
}

/// The same second press, made after the first has finished rather than at
/// once: the first decision closed the quote, and the second is still told its
/// code is spent, not that the quote is not open (859).
#[tokio::test]
async fn a_second_press_after_the_first_is_told_the_code_is_spent() -> Result<()> {
    let world = ready().await?;
    let customer = following(&world, &world.written).await?;
    let quote = a_quote(&world, &world.written, false).await?;
    let (_, code) = quotes::request_code(&customer, about(&quote)).await?;
    let first = quotes::decide(&customer, deciding(&quote, "accept", &code)).await?;
    assert_eq!(first.quote.state, "accepted");
    let second = quotes::decide(&customer, deciding(&quote, "reject", &code))
        .await
        .expect_err("a second press after the first");
    assert_eq!(second.code, "customer_portal.code_expired");
    let kept = xlarge_module_sales::actions::get(&world.handle, &quote).await?;
    assert_eq!(kept.row.state, "accepted", "the first answer stands");
    // A code this quote never spent keeps the answer of the quote state.
    let other = if code == "111111" { "222222" } else { "111111" };
    let refused = quotes::decide(&customer, deciding(&quote, "reject", other))
        .await
        .expect_err("a code the closed quote never spent");
    assert_eq!(refused.code, "customer_portal.quote_not_open");
    Ok(())
}

/// `portal_code_of_link` ranges `requested_ns`. A code on a whole millisecond
/// is not after a bound 200µs later; one 500µs after that millisecond is
/// (ADR 0043). The cooldown and the hourly cap use this comparison.
#[tokio::test]
async fn a_code_on_a_whole_millisecond_is_outside_a_later_bound() -> Result<()> {
    use chrono::{DateTime, Duration, Utc};
    let world = ready().await?;
    let issued = actions::issue(
        &world.staff,
        xlarge_module_customer_portal::model::ForPartner {
            partner: world.written.clone(),
        },
    )
    .await?;
    let whole = "2026-01-01T00:00:05.120Z"
        .parse::<DateTime<Utc>>()
        .expect("a millisecond");
    let bound = whole + Duration::microseconds(200);
    let later = whole + Duration::microseconds(500);
    let stamp = |at: DateTime<Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    let hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    world
        .handle
        .conn()
        .query(
            "CREATE portal_code:whole SET link = type::record('portal_link', $link),
                 quote = 'q', email = 'deniz@example.com', code_hash = $hash,
                 requested_at = <datetime> $whole, expires_at = <datetime> $exp;
             CREATE portal_code:later SET link = type::record('portal_link', $link),
                 quote = 'q', email = 'deniz@example.com',
                 code_hash = 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
                 requested_at = <datetime> $later, expires_at = <datetime> $exp;",
        )
        .bind(("link", issued.link.clone()))
        .bind(("hash", hash))
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .bind(("exp", stamp(whole + Duration::minutes(10))))
        .await?
        .check()?;
    let after: Option<i64> = world
        .handle
        .conn()
        .query(
            "RETURN count(SELECT id FROM portal_code
                          WHERE link = type::record('portal_link', $link)
                            AND requested_ns > time::nano(<datetime> $bound))",
        )
        .bind(("link", issued.link.clone()))
        .bind(("bound", stamp(bound)))
        .await?
        .take(0)?;
    assert_eq!(after, Some(1));
    Ok(())
}
