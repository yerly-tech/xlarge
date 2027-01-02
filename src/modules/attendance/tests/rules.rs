//! Every rule this module promises (spec 112), with a test that tries to
//! break it.

use rust_decimal::Decimal;
use std::str::FromStr;
use xlarge_module_attendance::model::{
    Asking, At, Correcting, Granting, HandingOver, Line, LineFilter, NewShift, Putting, Refusing,
    SettingsChange, Shortening, Week,
};
use xlarge_module_attendance::{actions, clock, leave, roster};
use xlarge_platform::approval;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::delegation;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_attendance::migrate(&handle).await?;
    // The registry's entitlement check is part of what an approval does; the
    // direct calls below do not ask it, but the one test that goes through the
    // registry does.
    xlarge_platform::entitlement::grant(db, key, "attendance", Some("for a test".into()), None)
        .await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

fn decimal(text: &str) -> Decimal {
    Decimal::from_str(text).expect("a number")
}

fn asking(kind: &str, from: &str, to: &str) -> Asking {
    Asking {
        kind: kind.into(),
        from: from.into(),
        to: to.into(),
        unit: None,
        from_time: None,
        to_time: None,
        half_first: None,
        half_last: None,
        note: None,
        delegate: None,
    }
}

/// An approval step of another module, so a leave's delegation has something
/// to decide: one policy, an owner, and work that writes one row.
const APPROVALS: &str = "DEFINE TABLE posted SCHEMALESS;
     CREATE approval_policy SET subject = 'stock.adjustment', transition = NONE,
         from_amount = 0dec, steps = ['owner'];";

static EFFECTS: [approval::EffectDef; 1] = [approval::EffectDef {
    action: "stock.post_adjustment",
    subject: "stock.adjustment",
    summary: "Post the adjustment that was approved",
    body: "CREATE posted SET what = $input.move, by = $decider;",
    stopped: "",
}];

async fn approvals_ready(db: &Db, handle: &Handle) -> Result<()> {
    xlarge_platform::entitlement::grant(db, "acme", "stock", Some("for a test".into()), None)
        .await?;
    handle
        .conn()
        .query(APPROVALS)
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(())
}

/// A request waiting on its first step, asked by somebody who is neither the
/// lender nor the delegate.
async fn asked_step(ctx: &Ctx, about: &str) -> Result<String> {
    let request = approval::ask(
        ctx,
        approval::Asking {
            subject: "stock.adjustment",
            transition: None,
            about: Some(about),
            amount: Some(Decimal::from(5000)),
            action: "stock.post_adjustment",
            input: serde_json::json!({ "move": about }),
        },
    )
    .await?;
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM approval_step
             WHERE request = type::record('approval_request', $request)",
        )
        .bind(("request", request))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let steps: Vec<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(steps[0].clone())
}

fn at_leave(row: &xlarge_module_attendance::model::Leave) -> At {
    At {
        id: row.row.id.clone(),
        version: row.row.version,
    }
}

/// One delegation row as stored, including the instants a person's screen
/// does not show.
async fn delegation_row(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let mut response = handle
        .conn()
        .query(
            "SELECT lender.email AS lender, delegate.email AS delegate,
                    starts_on, ends_on, reason, ended_at,
                    <string> starts_at AS starts_at, <string> ends_at AS ends_at
             FROM type::record('approval_delegation', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let row: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    row.ok_or_else(|| xlarge_platform::error::AppError::not_found("approvals.no_such_delegation"))
}

fn instant(row: &serde_json::Value, field: &str) -> chrono::DateTime<chrono::Utc> {
    row[field]
        .as_str()
        .unwrap_or_default()
        .parse()
        .expect("an instant")
}

#[tokio::test]
async fn a_working_day_wider_than_u32_is_refused_not_wrapped() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    for day in [u64::from(u32::MAX) + 1, u64::MAX] {
        let refused = leave::set_settings(
            &handle,
            SettingsChange {
                working_days: Some(serde_json::json!(day)),
                holidays: None,
            },
        )
        .await
        .expect_err("a day wider than u32");
        assert_eq!(refused.code, "attendance.bad_working_days");
    }
    Ok(())
}

// invariant 477
// invariant 528
// invariant 556
#[tokio::test]
async fn leave_is_counted_on_working_days_decided_once_and_never_overlaps() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    // Friday the 16th to Monday the 19th: two working days.
    let asked = leave::ask(&ada, asking("annual", "2027-04-16", "2027-04-19")).await?;
    assert_eq!(asked.row.days, decimal("2"));
    let mine = leave::mine(&ada).await?;
    assert_eq!(mine.rows.len(), 1, "one's own requests");
    assert_eq!(asked.row.state, "asked", "asked when new");
    let refused = leave::ask(&ada, asking("other", "2027-04-19", "2027-04-20"))
        .await
        .expect_err("overlaps");
    assert_eq!(refused.code, "attendance.overlaps");
    let at = |leave: &xlarge_module_attendance::model::Leave| At {
        id: leave.row.id.clone(),
        version: leave.row.version,
    };
    let approved = leave::approve(&manager, at(&asked)).await?;
    assert_eq!(approved.row.state, "approved");
    assert_eq!(approved.row.decided_by.as_deref(), Some("mia@example.com"));
    assert!(approved.row.decided_at.is_some(), "who and when");
    let again = leave::approve(&manager, at(&approved))
        .await
        .expect_err("once");
    assert_eq!(again.code, "attendance.decided");
    let refused = leave::refuse(
        &manager,
        Refusing {
            id: approved.row.id.clone(),
            version: approved.row.version,
            reason: "No".into(),
        },
    )
    .await
    .expect_err("decided already");
    assert_eq!(refused.code, "attendance.decided");
    // The database says the same of a decision that went round the code.
    let Err(refused) = handle
        .guarded(format!(
            "UPDATE leave_request:`{}` SET state = 'refused', version += 1",
            approved.row.id
        ))
        .run()
        .await
    else {
        panic!("decided twice");
    };
    assert_eq!(refused.code, "attendance.decided");

    // Half days, and the owner's holidays.
    leave::set_settings(
        &handle,
        SettingsChange {
            working_days: None,
            holidays: Some("2027-05-19".into()),
        },
    )
    .await?;
    let halves = leave::ask(
        &ada,
        Asking {
            half_first: Some(true),
            ..asking("annual", "2027-05-17", "2027-05-20")
        },
    )
    .await?;
    assert_eq!(
        halves.row.days,
        decimal("2.5"),
        "Mon half, Tue, Wed a holiday, Thu"
    );
    let withdrawn = leave::withdraw(&ada, at(&halves)).await?;
    assert_eq!(withdrawn.row.state, "withdrawn");
    let none = leave::ask(&ada, asking("annual", "2027-05-22", "2027-05-23"))
        .await
        .expect_err("a weekend");
    assert_eq!(none.code, "attendance.no_working_day");

    // The balance: granted less approved annual days of the year.
    let balance = leave::set_balance(
        &manager,
        Granting {
            person: "ada@example.com".into(),
            year: 2027,
            days: decimal("14"),
        },
    )
    .await?;
    assert_eq!(
        (balance.granted, balance.taken, balance.left),
        (decimal("14"), decimal("2"), decimal("12"))
    );
    Ok(())
}

/// A leave may name the person who decides its approvals while it runs (spec
/// 167): another person of this workspace who can sign in, never oneself,
/// never a person who is not there, and only by somebody who may lend.
#[tokio::test]
async fn a_leave_names_a_delegate_who_can_sign_in() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    signed_in(&db, &handle, "acme", "zoe@example.com", Role::Operator).await?;
    handle
        .guarded("UPDATE app_user SET state = 'disabled' WHERE email = 'zoe@example.com'")
        .run()
        .await?;

    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-06-14", "2027-06-15")
        },
    )
    .await?;
    assert_eq!(asked.row.delegate.as_deref(), Some("ben@example.com"));
    assert_eq!(asked.row.delegation, None, "the approval writes the row");

    let oneself = leave::ask(
        &ada,
        Asking {
            delegate: Some("ada@example.com".into()),
            ..asking("annual", "2027-06-14", "2027-06-15")
        },
    )
    .await
    .expect_err("oneself");
    assert_eq!(oneself.code, "approvals.lend_to_oneself");
    let nobody = leave::ask(
        &ada,
        Asking {
            delegate: Some("nobody@example.com".into()),
            ..asking("annual", "2027-06-14", "2027-06-15")
        },
    )
    .await
    .expect_err("not there");
    assert_eq!(nobody.code, "approvals.no_such_person");

    // The picker offers the people who can still sign in, and not the person
    // asking.
    let candidates = delegation::candidates(&ada, Page::default()).await?;
    let emails: Vec<&str> = candidates
        .rows
        .iter()
        .map(|candidate| candidate.email.as_str())
        .collect();
    assert!(emails.contains(&"ben@example.com"));
    assert!(!emails.contains(&"ada@example.com"));
    assert!(!emails.contains(&"zoe@example.com"), "disabled");

    // A staff member given the leave form may ask, but may not name a delegate:
    // lending approval authority is the approving roles' habit (spec 025).
    identity::create_user(
        &handle,
        NewUser {
            email: "sam@example.com".into(),
            name: "Sam".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    handle
        .guarded("UPDATE app_user SET added = ['attendance.write'] WHERE email = 'sam@example.com'")
        .run()
        .await?;
    let grant = identity::sign_in(&handle, "sam@example.com", "a long enough password").await?;
    let sam = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let refused = leave::ask(
        &sam,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-07-05", "2027-07-06")
        },
    )
    .await
    .expect_err("may not lend");
    assert_eq!(refused.code, "approvals.not_allowed_to_lend");
    let plain = leave::ask(&sam, asking("annual", "2027-07-05", "2027-07-06")).await?;
    assert_eq!(plain.row.delegate, None);
    Ok(())
}

/// The delegate is chosen when asking and never changed in place: before the
/// approval a new delegate is a withdrawal and a new request, and after it an
/// owner ends the delegation and lends by hand (spec 167, decision 4).
#[tokio::test]
async fn a_delegate_is_chosen_when_asking_and_never_changed_in_place() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "cleo@example.com".into(),
            name: "Cleo".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    let cleo = identity::get_user(&handle, "cleo@example.com").await?.id;

    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-06-14", "2027-06-15")
        },
    )
    .await?;
    let changed = |handle: &Handle, id: String, to: String| {
        let handle = handle.clone();
        async move {
            handle
                .guarded(
                    "UPDATE type::record('leave_request', $id) SET
                         delegate = type::record('app_user', $to)",
                )
                .bind("id", id)
                .bind("to", to)
                .run()
                .await
        }
    };
    let refused = changed(&handle, asked.row.id.clone(), cleo.clone())
        .await
        .map(|_| ())
        .expect_err("the delegate is read only");
    assert_eq!(refused.code, "db.readonly");

    // Approved, still not editable; the decided route is a withdrawal and a
    // new request, or an owner ending the delegation.
    let approved = leave::approve(&manager, at_leave(&asked)).await?;
    let refused = changed(&handle, approved.row.id.clone(), cleo.clone())
        .await
        .map(|_| ())
        .expect_err("the delegate is read only");
    assert_eq!(refused.code, "db.readonly");
    let withdrawn = leave::withdraw(&ada, at_leave(&approved)).await?;
    assert_eq!(withdrawn.row.state, "withdrawn");
    let again = leave::ask(
        &ada,
        Asking {
            delegate: Some("cleo@example.com".into()),
            ..asking("annual", "2027-06-21", "2027-06-22")
        },
    )
    .await?;
    assert_eq!(again.row.delegate.as_deref(), Some("cleo@example.com"));
    Ok(())
}

/// Approving a leave with a delegate writes exactly one of spec 025's rows,
/// with the leave's lender, delegate, days and instants; one without writes
/// none (spec 167).
#[tokio::test]
async fn a_leave_with_a_delegate_writes_one_delegation() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;

    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-04-16", "2027-04-19")
        },
    )
    .await?;
    let approved = leave::approve(&manager, at_leave(&asked)).await?;
    let id = approved
        .row
        .delegation
        .clone()
        .expect("the approval wrote one");
    assert_eq!(approved.row.delegate.as_deref(), Some("ben@example.com"));

    let mut response = handle
        .conn()
        .query(
            "SELECT lender.email AS lender, delegate.email AS delegate,
                    starts_on, ends_on, reason,
                    <string> starts_at AS starts_at, <string> ends_at AS ends_at
             FROM type::record('approval_delegation', $id)",
        )
        .bind(("id", id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let row: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let row = row.expect("the delegation");
    assert_eq!(row["lender"], "ada@example.com");
    assert_eq!(row["delegate"], "ben@example.com");
    assert_eq!(row["starts_on"], "2027-04-16");
    assert_eq!(row["ends_on"], "2027-04-19");
    assert_eq!(row["reason"], "Leave, 2027-04-16 to 2027-04-19");
    // Istanbul is three hours ahead: the first instant of the 16th, and of the
    // day after the 19th.
    let starts_at: chrono::DateTime<chrono::Utc> = row["starts_at"]
        .as_str()
        .unwrap_or_default()
        .parse()
        .expect("an instant");
    let ends_at: chrono::DateTime<chrono::Utc> = row["ends_at"]
        .as_str()
        .unwrap_or_default()
        .parse()
        .expect("an instant");
    assert_eq!(starts_at.to_string(), "2027-04-15 21:00:00 UTC".to_string());
    assert_eq!(ends_at.to_string(), "2027-04-19 21:00:00 UTC".to_string());
    let listed = delegation::list(&manager, Page::default()).await?;
    assert!(listed.rows.iter().any(|row| row.id == id));

    // A leave asked without one writes none.
    let plain = leave::ask(&ada, asking("annual", "2027-04-26", "2027-04-27")).await?;
    let approved = leave::approve(&manager, at_leave(&plain)).await?;
    assert_eq!(approved.row.delegation, None);
    assert_eq!(
        delegation::list(&manager, Page::default())
            .await?
            .rows
            .len(),
        1
    );
    Ok(())
}

/// A leave approved after its days are over writes the row, and it never
/// runs; a delegate who is gone by approval leaves the leave approved with no
/// delegation, and the answer says so (spec 167).
#[tokio::test]
async fn a_late_or_gone_delegate_leaves_the_leave_usable() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;

    let late = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2020-01-06", "2020-01-07")
        },
    )
    .await?;
    let approved = leave::approve(&manager, at_leave(&late)).await?;
    assert_eq!(approved.row.state, "approved");
    assert!(!approved.delegate_gone, "the delegate is still here");
    let written = delegation::get(
        &handle,
        approved.row.delegation.as_deref().expect("a late row"),
    )
    .await?;
    assert!(!written.running, "days gone by, so it never runs");

    // The delegate is deleted between the ask and the approval.
    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-08-02", "2027-08-03")
        },
    )
    .await?;
    let ben = identity::get_user(&handle, "ben@example.com").await?;
    identity::delete_account(&handle, &ben.id).await?;
    let approved = leave::approve(&manager, at_leave(&asked)).await?;
    assert_eq!(approved.row.state, "approved");
    assert_eq!(approved.row.delegation, None);
    assert!(approved.delegate_gone, "the answer says why");
    assert!(
        approved.lends_nothing,
        "and the screen that nothing is lent"
    );
    assert_eq!(
        delegation::list(&manager, Page::default())
            .await?
            .rows
            .len(),
        1,
        "only the late one"
    );
    Ok(())
}

/// The leave's approval is one chain entry carrying the leave before and
/// after, and the delegation's id in the after (spec 167).
#[tokio::test]
async fn a_leave_carries_its_delegation_in_the_chain() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;

    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-04-16", "2027-04-19")
        },
    )
    .await?;
    let answer = registry
        .call(
            &manager,
            "attendance.approve",
            serde_json::json!({ "id": asked.row.id, "version": asked.row.version }),
        )
        .await?;
    let delegation_id = answer["delegation"].as_str().expect("the id");

    let mut response = handle
        .conn()
        .query(
            "SELECT before, after FROM audit WHERE action = 'attendance.approve'
             ORDER BY seq DESC LIMIT 1",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let entry: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let entry = entry.expect("the entry");
    assert_eq!(entry["before"]["delegate"], "ben@example.com");
    assert_eq!(entry["before"]["state"], "asked");
    assert_eq!(entry["after"]["delegation"], delegation_id);
    assert_eq!(entry["after"]["state"], "approved");
    Ok(())
}

/// While the leave runs, its delegate decides a step their own role does not
/// reach at the lender's tier, never above it, never their own request, and
/// the step and the chain name both (spec 167).
#[tokio::test]
async fn a_leave_delegation_decides_at_the_lenders_tier_and_no_further() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    approvals_ready(&db, &handle).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ola = signed_in(&db, &handle, "acme", "ola@example.com", Role::Owner).await?;
    let _pat = signed_in(&db, &handle, "acme", "pat@example.com", Role::Owner).await?;
    let ann = signed_in(&db, &handle, "acme", "ann@example.com", Role::Operator).await?;
    let dan = signed_in(&db, &handle, "acme", "dan@example.com", Role::Manager).await?;
    let cleo = signed_in(&db, &handle, "acme", "cleo@example.com", Role::Staff).await?;
    let mut registry = Registry::new();
    registry.add(approval::definitions(&EFFECTS))?;
    // The instants the database reads are the wall clock's; a leave covering
    // today is what a running delegation is.
    let today = ola.today().date;
    let day = |offset: u64| {
        (today + chrono::Days::new(offset))
            .format("%Y-%m-%d")
            .to_string()
    };

    // An owner lends to a manager for their leave; the manager decides an
    // owner's step their own role does not reach.
    let own = leave::ask(
        &ola,
        Asking {
            delegate: Some("dan@example.com".into()),
            ..asking("annual", &day(0), &day(3))
        },
    )
    .await?;
    leave::approve(&mia, at_leave(&own)).await?;
    let over = asked_step(&ann, "stock_move:one").await?;
    let inbox =
        approval::inbox_page(&handle, dan.principal().user.as_str(), &Page::default()).await?;
    assert!(inbox.rows.iter().any(|row| row.id == over));
    registry
        .call(
            &dan,
            "approvals.decide",
            serde_json::json!({ "step": over, "decision": "approved" }),
        )
        .await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT decided_by.email AS decider, on_behalf_of.email AS lender
             FROM type::record('approval_step', $step)",
        )
        .bind(("step", over))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let named: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let named = named.expect("the step");
    assert_eq!(named["decider"], "dan@example.com");
    assert_eq!(named["lender"], "ola@example.com");
    let mut response = handle
        .conn()
        .query(
            "SELECT actor, after FROM audit WHERE action = 'approvals.decide'
             ORDER BY seq DESC LIMIT 1",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let entry: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let entry = entry.expect("the entry");
    // The chain is named by account alone (spec 029), so the delegate is the
    // actor's id and the lender is the address the step carries.
    assert_eq!(entry["actor"], dan.principal().user.as_str());
    assert_eq!(entry["after"]["onBehalfOf"], "ola@example.com");
    assert_eq!(entry["after"]["onBehalfOf"], "ola@example.com");

    // Never above the lender's tier: a manager's authority to a clerk does not
    // reach an owner's step.
    let smaller = leave::ask(
        &mia,
        Asking {
            delegate: Some("cleo@example.com".into()),
            ..asking("annual", &day(0), &day(7))
        },
    )
    .await?;
    leave::approve(&ola, at_leave(&smaller)).await?;
    let above = asked_step(&ann, "stock_move:two").await?;
    // The registry would refuse a staff member the approvals gate before the
    // step is read; the rule under test is the step's own.
    let refused = approval::decide(&cleo, &EFFECTS, &above, "approved")
        .await
        .expect_err("above the lender");
    assert_eq!(refused.code, "approvals.not_senior_enough");

    // Never one's own request, lent authority or not.
    let theirs = asked_step(&dan, "stock_move:three").await?;
    let refused = registry
        .call(
            &dan,
            "approvals.decide",
            serde_json::json!({ "step": theirs, "decision": "approved" }),
        )
        .await
        .expect_err("one's own request");
    assert_eq!(refused.code, "approvals.asker_cannot_decide");
    Ok(())
}

/// A step decided while the leave's delegation ran stands; one still waiting
/// when it ends is no longer the delegate's, and ended early it gives nothing
/// (spec 167).
#[tokio::test]
async fn a_leave_delegation_ends_with_the_leave() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    approvals_ready(&db, &handle).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ola = signed_in(&db, &handle, "acme", "ola@example.com", Role::Owner).await?;
    let _pat = signed_in(&db, &handle, "acme", "pat@example.com", Role::Owner).await?;
    let ann = signed_in(&db, &handle, "acme", "ann@example.com", Role::Operator).await?;
    let dan = signed_in(&db, &handle, "acme", "dan@example.com", Role::Manager).await?;
    let today = ola.today().date;
    // A range that has already gone by, and one that covers today: the days
    // counted are working days, but the delegation's instants are the calendar
    // range, so a weekend inside is inside the authority.
    let late_from = (today - chrono::Days::new(10))
        .format("%Y-%m-%d")
        .to_string();
    let late_to = (today - chrono::Days::new(4))
        .format("%Y-%m-%d")
        .to_string();
    let from = (today - chrono::Days::new(3))
        .format("%Y-%m-%d")
        .to_string();
    let to = (today + chrono::Days::new(3))
        .format("%Y-%m-%d")
        .to_string();

    // A leave whose last day has already gone leaves no delegation running:
    // a step waiting then is not the delegate's, and a decision is refused.
    let late = leave::ask(
        &ola,
        Asking {
            delegate: Some("dan@example.com".into()),
            ..asking("annual", &late_from, &late_to)
        },
    )
    .await?;
    leave::approve(&mia, at_leave(&late)).await?;
    let after = asked_step(&ann, "stock_move:after").await?;
    let inbox =
        approval::inbox_page(&handle, dan.principal().user.as_str(), &Page::default()).await?;
    assert!(!inbox.rows.iter().any(|row| row.id == after));
    let refused = approval::decide(&dan, &EFFECTS, &after, "approved")
        .await
        .expect_err("the leave has ended");
    assert_eq!(refused.code, "approvals.not_senior_enough");

    // A leave covering today runs, so the delegate decides; what it decided
    // while it ran stands.
    let own = leave::ask(
        &ola,
        Asking {
            delegate: Some("dan@example.com".into()),
            ..asking("annual", &from, &to)
        },
    )
    .await?;
    let approved = leave::approve(&mia, at_leave(&own)).await?;
    let id = approved
        .row
        .delegation
        .clone()
        .expect("the leave's delegation");
    let during = asked_step(&ann, "stock_move:during").await?;
    let inbox =
        approval::inbox_page(&handle, dan.principal().user.as_str(), &Page::default()).await?;
    assert!(inbox.rows.iter().any(|row| row.id == during));
    approval::decide(&dan, &EFFECTS, &during, "approved").await?;

    let mut response = handle
        .conn()
        .query("SELECT VALUE decision FROM type::record('approval_step', $step)")
        .bind(("step", during))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let decided: Option<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(decided.as_deref(), Some("approved"));

    // Ended early, it gives nothing either, and the leave stays approved.
    let early = asked_step(&ann, "stock_move:early").await?;
    let ended = delegation::end(&ola, &id).await?;
    assert!(!ended.running);
    let refused = approval::decide(&dan, &EFFECTS, &early, "approved")
        .await
        .expect_err("ended early");
    assert_eq!(refused.code, "approvals.not_senior_enough");
    let still = leave::leave(&ola, &own.row.id).await?;
    assert_eq!(still.row.state, "approved");
    Ok(())
}

/// Withdrawing an approved leave before it starts ends its delegation at that
/// moment, in the same transaction, and the delegation is kept (spec 167).
#[tokio::test]
async fn withdrawing_a_leave_ends_its_delegation() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    let today = ada.today().date;
    let from = (today + chrono::Days::new(10))
        .format("%Y-%m-%d")
        .to_string();
    let to = (today + chrono::Days::new(14))
        .format("%Y-%m-%d")
        .to_string();

    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", &from, &to)
        },
    )
    .await?;
    let approved = leave::approve(&manager, at_leave(&asked)).await?;
    let id = approved
        .row
        .delegation
        .clone()
        .expect("the leave's delegation");
    let withdrawn = leave::withdraw(&ada, at_leave(&approved)).await?;
    assert_eq!(withdrawn.row.state, "withdrawn");
    assert_eq!(withdrawn.row.delegation.as_deref(), Some(id.as_str()));

    let ended = delegation::get(&handle, &id).await?;
    assert!(ended.ended_at.is_some(), "ended at the withdrawal");
    let mut response = handle
        .conn()
        .query("SELECT ended_by.email AS by FROM type::record('approval_delegation', $id)")
        .bind(("id", id))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let row: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(row.expect("the row")["by"], "ada@example.com");
    assert_eq!(
        delegation::list(&manager, Page::default())
            .await?
            .rows
            .len(),
        1,
        "kept, not deleted"
    );
    Ok(())
}

/// Shortening an approved leave before its last day ends the live delegation
/// and writes a replacement for the shorter range, both kept and the leave
/// pointing at the new one (spec 167).
#[tokio::test]
async fn shortening_a_leave_shortens_its_delegation() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    let today = ada.today().date;
    let from = (today + chrono::Days::new(10))
        .format("%Y-%m-%d")
        .to_string();
    let was_to = (today + chrono::Days::new(17))
        .format("%Y-%m-%d")
        .to_string();
    let to = (today + chrono::Days::new(14))
        .format("%Y-%m-%d")
        .to_string();

    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", &from, &was_to)
        },
    )
    .await?;
    let approved = leave::approve(&manager, at_leave(&asked)).await?;
    let was = approved
        .row
        .delegation
        .clone()
        .expect("the leave's delegation");
    let shortened = leave::shorten(
        &ada,
        Shortening {
            id: approved.row.id.clone(),
            version: approved.row.version,
            to: to.clone(),
        },
    )
    .await?;
    let now = shortened.row.delegation.clone().expect("a replacement");
    assert_ne!(now, was, "a new row, the old one kept");
    assert_eq!(shortened.row.to_day, to);
    assert!(shortened.row.days < approved.row.days);

    let old = delegation::get(&handle, &was).await?;
    assert!(old.ended_at.is_some(), "the live row ends");
    let fresh = delegation::get(&handle, &now).await?;
    assert_eq!(fresh.starts_on, from);
    assert_eq!(fresh.ends_on, to);
    assert_eq!(fresh.reason, format!("Leave, {from} to {to}"));
    assert_eq!(
        delegation::list(&manager, Page::default())
            .await?
            .rows
            .len(),
        2,
        "both rows are kept"
    );

    // Only its person shortens it, only earlier, and the database refuses a
    // last day that goes the other way however it is written.
    let refused = leave::shorten(
        &manager,
        Shortening {
            id: shortened.row.id.clone(),
            version: shortened.row.version,
            to: to.clone(),
        },
    )
    .await
    .expect_err("not the person");
    assert_eq!(refused.code, "attendance.not_yours");
    let refused = leave::shorten(
        &ada,
        Shortening {
            id: shortened.row.id.clone(),
            version: shortened.row.version,
            to: was_to.clone(),
        },
    )
    .await
    .expect_err("not shorter");
    assert_eq!(refused.code, "attendance.not_shorter");
    let Err(refused) = handle
        .guarded(format!(
            "UPDATE leave_request:`{}` SET to_day = '{}', days = days + 1dec, version += 1",
            shortened.row.id, was_to
        ))
        .run()
        .await
    else {
        panic!("the last day moves earlier only");
    };
    assert_eq!(refused.code, "attendance.not_shorter");
    Ok(())
}

/// A half-first or half-last leave's delegation starts or ends at noon in the
/// workspace's zone, a weekend inside is inside the range, and a later change
/// of zone moves neither a stored row nor the zone a new approval reads
/// (spec 167).
#[tokio::test]
async fn a_leave_delegation_follows_the_workspaces_day() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;

    // Istanbul is UTC+3 in June. Monday to Wednesday, half the first day.
    let half_first = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            half_first: Some(true),
            ..asking("annual", "2027-06-14", "2027-06-16")
        },
    )
    .await?;
    let approved = leave::approve(&manager, at_leave(&half_first)).await?;
    let row = delegation_row(&handle, approved.row.delegation.as_deref().expect("a row")).await?;
    assert_eq!(
        instant(&row, "starts_at").to_string(),
        "2027-06-14 09:00:00 UTC"
    );
    assert_eq!(
        instant(&row, "ends_at").to_string(),
        "2027-06-16 21:00:00 UTC"
    );

    // Half the last day: it ends at noon on the Wednesday.
    let half_last = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            half_last: Some(true),
            ..asking("annual", "2027-06-21", "2027-06-23")
        },
    )
    .await?;
    let approved = leave::approve(&manager, at_leave(&half_last)).await?;
    let row = delegation_row(&handle, approved.row.delegation.as_deref().expect("a row")).await?;
    assert_eq!(
        instant(&row, "starts_at").to_string(),
        "2027-06-20 21:00:00 UTC"
    );
    assert_eq!(
        instant(&row, "ends_at").to_string(),
        "2027-06-23 09:00:00 UTC"
    );

    // Friday to Monday: the balance counts two working days, the authority
    // covers the calendar range.
    let weekend = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-06-25", "2027-06-28")
        },
    )
    .await?;
    assert_eq!(weekend.row.days, decimal("2"));
    let approved = leave::approve(&manager, at_leave(&weekend)).await?;
    let id = approved.row.delegation.clone().expect("a row");
    let row = delegation_row(&handle, &id).await?;
    assert_eq!(row["starts_on"], "2027-06-25");
    assert_eq!(row["ends_on"], "2027-06-28");
    assert_eq!(
        instant(&row, "starts_at").to_string(),
        "2027-06-24 21:00:00 UTC"
    );
    assert_eq!(
        instant(&row, "ends_at").to_string(),
        "2027-06-28 21:00:00 UTC"
    );

    // The workspace moves to Berlin (UTC+2 in June). What is stored does not
    // move; a leave approved after is computed in the zone it has now.
    db.platform()
        .await?
        .conn()
        .query("UPDATE tenant SET timezone = 'Europe/Berlin', version = version + 1 WHERE key = 'acme'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let unchanged = delegation_row(&handle, &id).await?;
    assert_eq!(
        instant(&unchanged, "starts_at").to_string(),
        "2027-06-24 21:00:00 UTC"
    );
    let after = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-07-05", "2027-07-06")
        },
    )
    .await?;
    let berlin = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let approved = leave::approve(&berlin, at_leave(&after)).await?;
    let row = delegation_row(&handle, approved.row.delegation.as_deref().expect("a row")).await?;
    assert_eq!(
        instant(&row, "starts_at").to_string(),
        "2027-07-04 22:00:00 UTC",
        "midnight in Berlin, not Istanbul"
    );
    Ok(())
}

/// A takeout of a workspace with an approved leave carries the leave, its
/// delegate and the same delegation into a restored workspace (spec 167).
#[tokio::test]
async fn a_takeout_carries_a_leaves_delegation() -> Result<()> {
    let db = Db::in_memory().await?;
    let store = Store::in_memory();
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    let asked = leave::ask(
        &ada,
        Asking {
            delegate: Some("ben@example.com".into()),
            ..asking("annual", "2027-04-16", "2027-04-19")
        },
    )
    .await?;
    let approved = leave::approve(&manager, at_leave(&asked)).await?;
    let id = approved.row.delegation.clone().expect("a row");

    let takeout = tenant::export(&db, &store, "acme").await?;
    tenant::import(&db, &store, "acme_copy", "Acme (copy)", &takeout).await?;
    let restored = db.tenant(&TenantId::parse("acme_copy")?).await?;

    let mut response = restored
        .conn()
        .query(
            "SELECT record::id(id) AS id, person.email AS person,
                    delegate.email AS delegate, record::id(delegation) AS delegation,
                    to_day
             FROM leave_request",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["person"], "ada@example.com");
    assert_eq!(rows[0]["delegate"], "ben@example.com");
    assert_eq!(rows[0]["delegation"], id);
    let mut response = restored
        .conn()
        .query(
            "SELECT lender.email AS lender, delegate.email AS delegate, reason
             FROM type::record('approval_delegation', $id)",
        )
        .bind(("id", id))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let row: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let row = row.expect("the restored delegation");
    assert_eq!(row["lender"], "ada@example.com");
    assert_eq!(row["delegate"], "ben@example.com");
    assert_eq!(row["reason"], "Leave, 2027-04-16 to 2027-04-19");
    Ok(())
}

/// A sick note stays out of the delegation's reason and out of every chain
/// entry the leave makes (spec 167).
#[tokio::test]
async fn a_sick_note_never_reaches_the_delegation() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let note = "a private diagnosis";
    // Monday to Friday in June; Wednesday is the shorter last day.
    let from = "2027-06-14".to_string();
    let to = "2027-06-18".to_string();
    let shorter = "2027-06-16".to_string();

    let asked = leave::ask(
        &ada,
        Asking {
            note: Some(note.into()),
            delegate: Some("ben@example.com".into()),
            ..asking("sick", &from, &to)
        },
    )
    .await?;
    let answer = registry
        .call(
            &manager,
            "attendance.approve",
            serde_json::json!({ "id": asked.row.id, "version": asked.row.version }),
        )
        .await?;
    let id = answer["delegation"].as_str().expect("a delegation");
    let row = delegation_row(&handle, id).await?;
    assert_eq!(row["reason"], format!("Leave, {from} to {to}"));
    assert!(!row["reason"].as_str().unwrap_or_default().contains(note));

    let answer = registry
        .call(
            &ada,
            "attendance.shorten",
            serde_json::json!({
                "id": asked.row.id, "version": answer["version"], "to": shorter
            }),
        )
        .await?;
    let replacement = answer["delegation"].as_str().expect("a replacement");
    let row = delegation_row(&handle, replacement).await?;
    assert_eq!(row["reason"], format!("Leave, {from} to {shorter}"));

    registry
        .call(
            &ada,
            "attendance.withdraw",
            serde_json::json!({ "id": asked.row.id, "version": answer["version"] }),
        )
        .await?;

    for action in [
        "attendance.approve",
        "attendance.shorten",
        "attendance.withdraw",
    ] {
        let mut response = handle
            .conn()
            .query(
                "SELECT before, after FROM audit WHERE action = $action ORDER BY seq DESC LIMIT 1",
            )
            .bind(("action", action))
            .await
            .map_err(xlarge_platform::error::AppError::from)?;
        let entry: Option<serde_json::Value> = response
            .take(0)
            .map_err(xlarge_platform::error::AppError::from)?;
        let entry = entry.expect("the entry");
        assert!(
            !entry.to_string().contains(note),
            "{action} carries the sick note"
        );
    }
    Ok(())
}

/// The leave form offers the delegate picker only to somebody who may lend,
/// and the leave's own screens say who and until when; the delegations screen
/// shows the row like any other (spec 167).
#[tokio::test]
async fn the_leave_form_names_a_delegate_and_says_who() -> Result<()> {
    let surface = |name: &str| {
        xlarge_module_attendance::SURFACES
            .iter()
            .find(|(surface, _)| *surface == name)
            .map(|(_, text)| xlarge_catalog::SurfaceDef::parse(text).expect("parses"))
            .expect("a screen this module ships")
    };
    let leave_screen = surface("attendance.leave");
    let field = leave_screen
        .components
        .iter()
        .find(|component| component.id == "delegate")
        .expect("the delegate picker");
    assert_eq!(field.parent.as_deref(), Some("ask"));
    assert_eq!(
        field.properties.get("input").and_then(|v| v.as_str()),
        Some("record")
    );
    assert_eq!(
        field.properties.get("from").and_then(|v| v.as_str()),
        Some("approvals.candidates")
    );
    assert_eq!(
        field.properties.get("show").and_then(|v| v.as_str()),
        Some("email")
    );
    assert_eq!(
        field.properties.get("value").and_then(|v| v.as_str()),
        Some("email")
    );
    assert_eq!(
        field.properties.get("when").and_then(|v| v.as_str()),
        Some("/leave/mayDelegate"),
        "only a person who may lend sees it"
    );
    assert!(
        field.properties.get("checks").is_none(),
        "the delegate is optional"
    );
    let line = leave_screen
        .components
        .iter()
        .find(|component| component.id == "delegate_ends")
        .expect("the line that it ends with the leave");
    assert_eq!(
        line.properties.get("code").and_then(|v| v.as_str()),
        Some("attendance.text.delegation_ends_with_it")
    );

    // The list and the request's own screen name the delegate and the day.
    let columns = |screen: &xlarge_catalog::SurfaceDef, table: &str| -> Vec<String> {
        screen
            .components
            .iter()
            .find(|component| component.id == table)
            .and_then(|component| component.properties.get("columns"))
            .and_then(|columns| columns.as_array())
            .map(|columns| {
                columns
                    .iter()
                    .filter_map(|column| {
                        column
                            .get("field")
                            .and_then(|value| value.as_str())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    assert!(
        columns(&leave_screen, "table")
            .iter()
            .any(|field| field == "delegate")
    );
    let requests = surface("attendance.requests");
    assert!(
        columns(&requests, "table")
            .iter()
            .any(|field| field == "delegate")
    );
    let request = surface("attendance.request");
    let rows = request
        .components
        .iter()
        .find(|component| component.id == "card")
        .and_then(|component| component.properties.get("rows"))
        .and_then(|rows| rows.as_array())
        .expect("the request's detail rows");
    assert!(
        rows.iter()
            .any(|row| { row.get("field").and_then(|value| value.as_str()) == Some("delegate") })
    );

    // The screen's own answer: an approving role may, a staff member may not.
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let sam = signed_in(&db, &handle, "acme", "sam@example.com", Role::Staff).await?;
    assert!(leave::mine(&ada).await?.may_delegate);
    assert!(!leave::mine(&sam).await?.may_delegate);
    Ok(())
}

/// An owner ends a leave's delegation early: the leave stays approved, the
/// delegate can no longer decide, and a manual delegation for the same days
/// still can (spec 167).
#[tokio::test]
async fn ending_a_leave_delegation_leaves_the_leave_and_other_lent_authority() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    approvals_ready(&db, &handle).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ola = signed_in(&db, &handle, "acme", "ola@example.com", Role::Owner).await?;
    let _pat = signed_in(&db, &handle, "acme", "pat@example.com", Role::Owner).await?;
    let ann = signed_in(&db, &handle, "acme", "ann@example.com", Role::Operator).await?;
    let dan = signed_in(&db, &handle, "acme", "dan@example.com", Role::Manager).await?;
    let cleo = signed_in(&db, &handle, "acme", "cleo@example.com", Role::Manager).await?;
    let today = ola.today().date;
    let from = (today - chrono::Days::new(3))
        .format("%Y-%m-%d")
        .to_string();
    let to = (today + chrono::Days::new(3))
        .format("%Y-%m-%d")
        .to_string();

    let leave = leave::ask(
        &ola,
        Asking {
            delegate: Some("dan@example.com".into()),
            ..asking("annual", &from, &to)
        },
    )
    .await?;
    let approved = leave::approve(&mia, at_leave(&leave)).await?;
    let leave_delegation = approved.row.delegation.clone().expect("the leave's row");
    let manual = delegation::lend(
        &ola,
        delegation::Lending {
            delegate: "cleo@example.com".into(),
            starts_on: from.clone(),
            ends_on: to.clone(),
            reason: "A standing delegation".into(),
        },
    )
    .await?;

    let ended = delegation::end(&ola, &leave_delegation).await?;
    assert!(!ended.running);
    assert!(
        delegation::get(&handle, &leave_delegation)
            .await?
            .ended_at
            .is_some()
    );
    let still = leave::leave(&ola, &leave.row.id).await?;
    assert_eq!(still.row.state, "approved");
    assert_eq!(
        still.row.delegation.as_deref(),
        Some(leave_delegation.as_str()),
        "the leave still names the row it wrote"
    );
    let listed = delegation::list(&mia, Page::default()).await?;
    assert!(
        listed
            .rows
            .iter()
            .any(|row| row.id == leave_delegation && !row.running)
    );
    assert!(
        listed
            .rows
            .iter()
            .any(|row| row.id == manual.id && row.running),
        "the hand-lent one is not touched"
    );

    let step = asked_step(&ann, "stock_move:ending").await?;
    let refused = approval::decide(&dan, &EFFECTS, &step, "approved")
        .await
        .expect_err("the leave's delegation has ended");
    assert_eq!(refused.code, "approvals.not_senior_enough");

    let manual_step = asked_step(&ann, "stock_move:manual").await?;
    approval::decide(&cleo, &EFFECTS, &manual_step, "approved").await?;
    let mut response = handle
        .conn()
        .query("SELECT on_behalf_of.email AS lender FROM type::record('approval_step', $step)")
        .bind(("step", manual_step))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let named: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(named.expect("the step")["lender"], "ola@example.com");
    Ok(())
}

// invariant 482
#[tokio::test]
async fn who_is_on_leave_today_and_off_the_day_s_roster() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    let today = ada.today().date;
    let tomorrow = (today + chrono::Days::new(1))
        .format("%Y-%m-%d")
        .to_string();
    let today = today.format("%Y-%m-%d").to_string();
    leave::set_settings(
        &handle,
        SettingsChange {
            working_days: Some(serde_json::json!("1,2,3,4,5,6,7")),
            holidays: None,
        },
    )
    .await?;
    let ada_leave = leave::ask(&ada, asking("sick", &today, &tomorrow)).await?;
    let ben_leave = leave::ask(&ben, asking("annual", &tomorrow, &tomorrow)).await?;
    for asked in [&ada_leave, &ben_leave] {
        leave::approve(
            &manager,
            At {
                id: asked.row.id.clone(),
                version: asked.row.version,
            },
        )
        .await?;
    }
    let on = leave::on_leave_today(&manager).await?;
    let names: Vec<&str> = on.iter().map(|row| row.email.as_str()).collect();
    assert_eq!(names, ["ada@example.com"], "tomorrow's is not today's");

    roster::add_shift(
        &manager,
        NewShift {
            name: "Day".into(),
            starts: "08:00".into(),
            ends: "16:00".into(),
        },
    )
    .await?;
    roster::put_on(
        &manager,
        Putting {
            person: "ada@example.com".into(),
            day: today.clone(),
            shift: "Day".into(),
        },
    )
    .await?;
    let week = roster::roster(
        &manager,
        Week {
            day: Some(today.clone()),
        },
    )
    .await?;
    assert_eq!(
        week["items"][0]["onLeave"], true,
        "on the roster, and on leave"
    );
    Ok(())
}

#[tokio::test]
async fn a_week_s_roster_one_shift_a_day_and_a_handover_acknowledged_once() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let night_worker = signed_in(&db, &handle, "acme", "nil@example.com", Role::Operator).await?;
    let people = ["ada", "ben", "cem", "dan", "eva"];
    for name in people {
        signed_in(
            &db,
            &handle,
            "acme",
            &format!("{name}@example.com"),
            Role::Operator,
        )
        .await?;
    }
    let day = roster::add_shift(
        &manager,
        NewShift {
            name: "Day".into(),
            starts: "08:00".into(),
            ends: "16:00".into(),
        },
    )
    .await?;
    let night = roster::add_shift(
        &manager,
        NewShift {
            name: "Night".into(),
            starts: "22:00".into(),
            ends: "06:00".into(),
        },
    )
    .await?;
    assert!(
        !day.overnight && night.overnight,
        "the night ends the next day"
    );
    let taken = roster::add_shift(
        &manager,
        NewShift {
            name: "night".into(),
            starts: "21:00".into(),
            ends: "05:00".into(),
        },
    )
    .await
    .expect_err("one of a name");
    assert_eq!(taken.code, "attendance.shift_taken");
    // Monday 2027-03-01 to Friday: three on days, two on nights.
    for (at, name) in people.iter().enumerate() {
        for weekday in 1..=5 {
            roster::put_on(
                &manager,
                Putting {
                    person: format!("{name}@example.com"),
                    day: format!("2027-03-0{weekday}"),
                    shift: if at < 3 {
                        "Day".into()
                    } else {
                        night.id.clone()
                    },
                },
            )
            .await?;
        }
    }
    // One shift a person a day: putting one on again moves them.
    let week = roster::put_on(
        &manager,
        Putting {
            person: "ada@example.com".into(),
            day: "2027-03-01".into(),
            shift: "Night".into(),
        },
    )
    .await?;
    let rows = week["items"].as_array().expect("rows");
    assert_eq!(rows.len(), 25);
    let ada_monday: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|row| row["email"] == "ada@example.com" && row["day"] == "2027-03-01")
        .collect();
    assert_eq!(ada_monday.len(), 1);
    assert_eq!(ada_monday[0]["shiftName"], "Night");
    let ada = identity::get_user(&handle, "ada@example.com").await?;
    let planned = roster::planned_minutes(
        &handle,
        &ada.id,
        chrono::NaiveDate::from_ymd_opt(2027, 3, 1).expect("a day"),
    )
    .await?;
    assert_eq!(
        planned,
        5 * 8 * 60,
        "a night is eight hours across midnight"
    );

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/roster.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    assert_eq!(
        screen.query.as_ref().expect("week").about.as_deref(),
        Some("day")
    );
    assert_eq!(control("choose_week")["submit"], "screen:attendance.roster");
    assert_eq!(control("week_day")["field"], "day");
    let action = |name: &str| {
        actions::definitions()
            .into_iter()
            .find(|a| a.name == name)
            .expect("action")
    };
    let read = action("attendance.roster");
    let remove = control("take_off");
    let field = control("assignment");
    for (day, count) in [("2027-03-10", 0), ("2027-03-04", 25)] {
        let data = serde_json::json!({"roster":(read.handler)(manager.clone(),serde_json::json!({"day":day})).await?});
        let choices = data
            .pointer(field["options_at"].as_str().expect("choices"))
            .and_then(|a| a.as_array())
            .expect("assignments");
        assert_eq!(choices.len(), count);
        assert_eq!(
            data.pointer(remove["when"].as_str().expect("visibility"))
                .is_some(),
            count != 0
        );
        if count > 0 {
            let pick = choices
                .iter()
                .find(|c| c["id"] == ada_monday[0]["id"])
                .expect("Monday");
            let sent = serde_json::json!({"day":day,(field["field"].as_str().expect("field")):pick[field["value"].as_str().expect("assignment")]});
            let mut invalid = sent.clone();
            invalid["extra"] = true.into();
            assert!(
                (action("attendance.take_off").handler)(manager.clone(), invalid)
                    .await
                    .is_err()
            );
            let after =
                (action(remove["submit"].as_str().expect("remove")).handler)(manager.clone(), sent)
                    .await?;
            let kept = after["items"].as_array().expect("remaining shifts");
            assert_eq!(kept.len(), 24);
            assert!(kept.iter().all(|row| row["id"] != pick["id"]));
        }
    }
    let handed = roster::hand_over(
        &manager,
        HandingOver {
            shift: "Day".into(),
            note: "Oven 2 runs hot; watch it".into(),
        },
    )
    .await?;
    let own = roster::acknowledge(&manager, &handed[0].id)
        .await
        .expect_err("not one's own");
    assert_eq!(own.code, "attendance.own_handover");
    let read = roster::acknowledge(&night_worker, &handed[0].id).await?;
    assert_eq!(read[0].acknowledged_by.as_deref(), Some("nil@example.com"));
    let again = roster::acknowledge(&night_worker, &handed[0].id)
        .await
        .expect_err("once");
    assert_eq!(again.code, "attendance.acknowledged");
    Ok(())
}

fn line(kind: &str, at: &str) -> Line {
    Line {
        id: format!("{kind}{at}"),
        person: "p".into(),
        email: "p@example.com".into(),
        kind: kind.into(),
        at: chrono::DateTime::parse_from_rfc3339(at)
            .expect("a moment")
            .into(),
        day: "2027-03-01".into(),
        by: None,
        corrects: None,
        reason: None,
        corrected: false,
    }
}

#[test]
fn a_day_s_worked_minutes_are_in_to_out_less_breaks() {
    let lines = [
        line("in", "2027-03-01T08:00:00Z"),
        line("break", "2027-03-01T12:00:00Z"),
        line("back", "2027-03-01T12:30:00Z"),
        line("out", "2027-03-01T17:00:00Z"),
    ];
    let end = chrono::DateTime::parse_from_rfc3339("2027-03-01T23:00:00Z")
        .expect("a moment")
        .into();
    assert_eq!(clock::worked(&lines, end), 4 * 60 + 270);
    let mut wrong = lines.to_vec();
    wrong[3].corrected = true;
    wrong.push(line("out", "2027-03-01T16:00:00Z"));
    assert_eq!(
        clock::worked(&wrong, end),
        4 * 60 + 210,
        "the line put right counts for nothing"
    );
}

// invariant 529
// invariant 549
#[tokio::test]
async fn one_clock_in_is_open_at_most_and_a_correction_keeps_both_lines() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    // Out with nothing open writes nothing.
    let nothing = clock::stamp(&ada, "out").await?;
    assert!(nothing.lines.is_empty());
    let clocked = clock::stamp(&ada, "in").await?;
    assert_eq!(clocked.now, "in");
    let twice = clock::stamp(&ada, "in").await.expect_err("one open");
    assert_eq!(twice.code, "attendance.clocked_in_already");
    let on_break = clock::stamp(&ada, "break").await?;
    assert_eq!(on_break.now, "on_break");
    let refused = clock::stamp(&ada, "break")
        .await
        .expect_err("on one already");
    assert_eq!(refused.code, "attendance.not_now");
    clock::stamp(&ada, "back").await?;
    let out = clock::stamp(&ada, "out").await?;
    assert_eq!(out.now, "out");
    assert_eq!(out.lines.len(), 4);
    // A new day's clock-in after the out is allowed.
    assert!(out.may_clock_in);

    // A manager puts the clock-in right: a new line naming it, both kept.
    let first = out.lines[0].clone();
    let at = (first.at - chrono::Duration::minutes(15))
        .with_timezone(&chrono::Utc)
        .to_rfc3339();
    let lines = clock::correct(
        &manager,
        Correcting {
            person: "ada@example.com".into(),
            kind: "in".into(),
            at: at.clone(),
            reason: "Badge reader was down".into(),
            corrects: Some(first.id.clone()),
        },
    )
    .await?;
    assert_eq!(lines.len(), 5, "both kept");
    assert!(
        lines
            .iter()
            .any(|line| line.id == first.id && line.corrected)
    );
    assert!(
        lines
            .iter()
            .any(|line| line.corrects.as_deref() == Some(first.id.as_str()))
    );
    let again = clock::correct(
        &manager,
        Correcting {
            person: "ada@example.com".into(),
            kind: "in".into(),
            at,
            reason: "Again".into(),
            corrects: Some(first.id.clone()),
        },
    )
    .await
    .expect_err("once");
    assert_eq!(again.code, "attendance.corrected_already");
    let Err(refused) = handle
        .guarded(format!("DELETE clock_line:`{}`", first.id))
        .run()
        .await
    else {
        panic!("a line deleted");
    };
    assert_eq!(refused.code, "attendance.line_is_kept");
    let all = clock::lines(&manager, LineFilter::default()).await?;
    assert_eq!(all.len(), 5);
    Ok(())
}

async fn clock_lines(handle: &Handle) -> Result<i64> {
    let found: Vec<i64> = handle
        .conn()
        .query("RETURN array::len(SELECT VALUE id FROM clock_line)")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(found.into_iter().next().unwrap_or(0))
}

#[tokio::test]
async fn a_clock_in_older_than_thirty_six_hours_is_still_open() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-06-15T12:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let person = ada.actor().to_string();
    handle
        .conn()
        .query(
            "CREATE clock_line SET person = type::record('app_user', $person),
                 kind = 'in', at = <datetime>'2026-06-13T00:00:00Z', day = '2026-06-13',
                 by = type::record('app_user', $person);",
        )
        .bind(("person", person))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let twice = clock::stamp(&ada, "in")
        .await
        .expect_err("the old line is still open");
    assert_eq!(twice.code, "attendance.clocked_in_already");
    let before = clock_lines(&handle).await?;
    let out = clock::stamp(&ada, "out").await?;
    assert_eq!(out.now, "out");
    let after = clock_lines(&handle).await?;
    assert_eq!(after, before + 1, "the out is written");
    let again = clock::stamp(&ada, "in").await?;
    assert_eq!(again.now, "in");
    Ok(())
}

/// A shift and a leave hour are a clock hour, the same pattern a resource
/// calendar already keeps. `25:00` and `24:00` match the old `[0-2][0-9]`
/// assert and are not hours the door can parse.
#[tokio::test]
async fn an_hour_past_the_day_is_not_a_shift_or_a_leave() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "hours").await?;
    let ada = signed_in(&db, &handle, "hours", "ada@example.com", Role::Operator).await?;
    let bad_shift = handle
        .conn()
        .query("CREATE shift SET name = 'Too late', starts = '25:00', ends = '06:00'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check();
    assert!(bad_shift.is_err(), "25:00 is not an hour of a day");
    let midnight = handle
        .conn()
        .query("CREATE shift SET name = 'Twenty four', starts = '24:00', ends = '06:00'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check();
    assert!(midnight.is_err(), "24:00 is not an hour of a day");
    handle
        .conn()
        .query("CREATE shift SET name = 'Night', starts = '22:00', ends = '06:00'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    handle
        .conn()
        .query("CREATE shift SET name = 'Day', starts = '09:30', ends = '23:59'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let bad_leave = handle
        .conn()
        .query(
            "CREATE leave_request SET person = type::record('app_user', $person),
                 kind = 'annual', from_day = '2026-11-16', to_day = '2026-11-16',
                 days = 1dec, state = 'asked', from_time = '25:30', to_time = '18:00'",
        )
        .bind(("person", ada.actor().to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check();
    assert!(bad_leave.is_err(), "25:30 is not an hour of a day");
    handle
        .conn()
        .query(
            "CREATE leave_request SET person = type::record('app_user', $person),
                 kind = 'annual', from_day = '2026-11-17', to_day = '2026-11-17',
                 days = 1dec, state = 'asked', from_time = '09:00', to_time = '12:30'",
        )
        .bind(("person", ada.actor().to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(())
}

// invariant 546
// invariant 1005
// invariant 1006
#[tokio::test]
async fn another_workspace_sees_none_of_these_records() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    leave::ask(&ada, asking("annual", "2027-04-16", "2027-04-19")).await?;
    clock::stamp(&ada, "in").await?;
    roster::add_shift(
        &manager,
        NewShift {
            name: "Day".into(),
            starts: "08:00".into(),
            ends: "16:00".into(),
        },
    )
    .await?;
    roster::put_on(
        &manager,
        Putting {
            person: "ada@example.com".into(),
            day: "2027-03-01".into(),
            shift: "Day".into(),
        },
    )
    .await?;
    let handed = roster::hand_over(
        &manager,
        HandingOver {
            shift: "Day".into(),
            note: "All quiet".into(),
        },
    )
    .await?;
    let elsewhere = workspace(&db, "globex").await?;
    let theirs = signed_in(&db, &elsewhere, "globex", "gus@example.com", Role::Manager).await?;
    assert!(
        leave::requests(&elsewhere, None, None, None)
            .await?
            .is_empty()
    );
    assert!(
        clock::lines(&theirs, LineFilter::default())
            .await?
            .is_empty()
    );
    let week = roster::roster(
        &theirs,
        Week {
            day: Some("2027-03-01".into()),
        },
    )
    .await?;
    assert_eq!(week["items"], serde_json::json!([]));
    assert!(roster::handovers(&elsewhere).await?.is_empty());
    let refused = roster::acknowledge(&theirs, &handed[0].id)
        .await
        .expect_err("not theirs");
    assert_eq!(refused.code, "attendance.no_such_handover");
    Ok(())
}

/// `lines_between` and the week's list both range `clock_line_of`. A line on
/// a whole second, and one 500µs later, are both inside; a line on a whole
/// millisecond just before a fractional bound is not (ADR 0043).
#[tokio::test]
async fn a_line_on_a_whole_millisecond_stays_in_its_range() -> Result<()> {
    use chrono::{DateTime, Duration, Utc};
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let person = ada.actor().to_string();
    let now = "2026-01-08T09:00:00Z"
        .parse::<DateTime<Utc>>()
        .expect("a moment");
    db.set_clock(xlarge_platform::clock::Clock::fixed(&now.to_rfc3339()).expect("a clock"));
    let start = ada.today().starts_at();
    assert_eq!(
        start.timestamp_subsec_nanos(),
        0,
        "a local midnight is a whole second"
    );
    let stamp = |at: DateTime<Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    handle
        .conn()
        .query(
            "CREATE clock_line:on_midnight SET person = type::record('app_user', $person),
                 kind = 'in', at = <datetime> $start, day = '2026-01-08',
                 by = type::record('app_user', $person);
             CREATE clock_line:just_after SET person = type::record('app_user', $person),
                 kind = 'break', at = <datetime> $after, day = '2026-01-08',
                 by = type::record('app_user', $person);
             CREATE clock_line:yesterday SET person = type::record('app_user', $person),
                 kind = 'out', at = <datetime> $before, day = '2026-01-07',
                 by = type::record('app_user', $person);",
        )
        .bind(("person", person))
        .bind(("start", stamp(start)))
        .bind(("after", stamp(start + Duration::microseconds(500))))
        .bind(("before", stamp(start - Duration::hours(1))))
        .await?
        .check()?;
    let clock = clock::clock(&ada).await?;
    let mut ids: Vec<&str> = clock.lines.iter().map(|line| line.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec!["just_after", "on_midnight"]);

    let (whole, bound, later) = {
        let whole = "2026-01-01T00:00:05.120Z"
            .parse::<DateTime<Utc>>()
            .expect("a millisecond");
        (
            whole,
            whole + Duration::microseconds(200),
            whole + Duration::microseconds(500),
        )
    };
    handle
        .conn()
        .query(
            "CREATE clock_line:whole SET person = type::record('app_user', $person),
                 kind = 'in', at = <datetime> $whole, day = '2026-01-01',
                 by = type::record('app_user', $person);
             CREATE clock_line:later SET person = type::record('app_user', $person),
                 kind = 'out', at = <datetime> $later, day = '2026-01-01',
                 by = type::record('app_user', $person);",
        )
        .bind(("person", ada.actor().to_string()))
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .await?
        .check()?;
    db.set_clock(
        xlarge_platform::clock::Clock::fixed(&stamp(bound + Duration::days(7))).expect("a clock"),
    );
    let listed = clock::lines(
        &ada,
        LineFilter {
            person: Some("ada@example.com".into()),
            query: None,
        },
    )
    .await?;
    let ids: Vec<&str> = listed.iter().map(|line| line.id.as_str()).collect();
    assert!(ids.contains(&"later"), "{ids:?}");
    assert!(
        !ids.contains(&"whole"),
        "the whole millisecond is before the bound: {ids:?}"
    );
    Ok(())
}

/// Approval authority a leave lends ends as authority lent by hand does: with
/// the password somebody else gave, when its person is given a higher role,
/// whether the leave was approved before that or after it. One asked in a
/// session of the person's own stays.
#[tokio::test]
async fn what_a_leave_lends_ends_with_a_password_somebody_else_gave() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let _ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    let with_ben = || Asking {
        delegate: Some("ben@example.com".into()),
        ..asking("annual", "2027-06-14", "2027-06-18")
    };
    let ended = async |leave: &xlarge_module_attendance::model::Leave| -> Result<bool> {
        let id = leave.row.delegation.as_deref().expect("a delegation");
        Ok(delegation::get(&handle, id).await?.ended_at.is_some())
    };
    let open = async |token: &str| Ctx::open(&db, &Store::in_memory(), "acme", token).await;

    for (email, given, late) in [
        ("ada@example.com", true, false),
        ("cem@example.com", true, true),
        ("eda@example.com", false, false),
        ("fay@example.com", false, true),
    ] {
        let mut person = signed_in(&db, &handle, "acme", email, Role::Operator).await?;
        if given {
            let password = "a password from mia";
            registry
                .call(
                    &manager,
                    "identity.set_password",
                    serde_json::json!({ "email": email, "password": password }),
                )
                .await?;
            person = open(&identity::sign_in(&handle, email, password).await?.token).await?;
        }
        let asked = leave::ask(&person, with_ben()).await?;
        let approved = if late {
            identity::set_role(&handle, email, Role::Owner).await?;
            leave::approve(&manager, at_leave(&asked)).await?
        } else {
            let approved = leave::approve(&manager, at_leave(&asked)).await?;
            assert!(!ended(&approved).await?, "{email}: it is theirs until then");
            identity::set_role(&handle, email, Role::Owner).await?;
            approved
        };
        assert_eq!(ended(&approved).await?, given, "{email}");

        // A shorter leave does not start again what has ended.
        let code = identity::request_code(&handle, email)
            .await?
            .expect("a code");
        let again = identity::sign_in_with_code(&handle, email, &code.code).await?;
        let shorter = leave::shorten(
            &open(&again.token).await?,
            Shortening {
                id: approved.row.id.clone(),
                version: approved.row.version,
                to: "2027-06-16".into(),
            },
        )
        .await?;
        assert_ne!(shorter.row.delegation, approved.row.delegation);
        assert_eq!(ended(&shorter).await?, given, "{email}, shorter");
    }
    Ok(())
}

#[tokio::test]
async fn late_documents_split_annual_leave_at_midnight() -> Result<()> {
    let db = Db::in_memory().await?.with_clock(
        xlarge_platform::clock::Clock::fixed("2026-12-31T21:15:00Z").expect("midnight"),
    );
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    leave::set_settings(
        &handle,
        SettingsChange {
            working_days: None,
            holidays: Some("2027-01-01".into()),
        },
    )
    .await?;
    let asked = leave::ask(
        &ada,
        Asking {
            half_first: Some(true),
            ..asking("annual", "2026-12-31", "2027-01-04")
        },
    )
    .await?;
    leave::approve(&manager, at_leave(&asked)).await?;
    assert_eq!(asked.row.days, decimal("1.5"));
    assert_eq!(
        leave::balance(&handle, ada.actor(), 2026).await?.taken,
        decimal("0.5")
    );
    assert_eq!(leave::mine(&ada).await?.balance.taken, decimal("1"));
    Ok(())
}

#[tokio::test]
async fn year_end_carries_the_unused_grant_once_until_a_manual_reset() -> Result<()> {
    use xlarge_module_attendance::{
        entitlement::{Entitlement, entitlement},
        published,
    };
    let db = Db::in_memory()
        .await?
        .with_clock(xlarge_platform::clock::Clock::fixed("2027-01-02T09:00:00Z").unwrap());
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let Entitlement::Due { grant } = entitlement(
        "2025-11-01".parse().unwrap(),
        Some("1990-05-01".parse().unwrap()),
        "2026-11-01".parse().unwrap(),
    )
    .unwrap() else {
        panic!("anniversary")
    };
    published::write_annual_leave(
        &handle,
        ada.actor(),
        &grant,
        published::GrantSource::Daily,
        None,
    )
    .await?;
    let asked = leave::ask(&ada, asking("annual", "2026-12-31", "2027-01-01")).await?;
    leave::approve(&manager, at_leave(&asked)).await?;
    for _ in 0..2 {
        let b = leave::mine(&ada).await?.balance;
        assert_eq!(
            (b.granted, b.taken, b.left),
            (decimal("13"), decimal("1"), decimal("12"))
        );
    }
    let mut next = grant;
    next.service.anniversary = "2027-11-01".parse().unwrap();
    next.service.completed_years = 2;
    published::write_annual_leave(
        &handle,
        ada.actor(),
        &next,
        published::GrantSource::Daily,
        None,
    )
    .await?;
    assert_eq!(
        leave::balance(&handle, ada.actor(), 2027).await?.left,
        decimal("26")
    );
    published::correct_annual_leave(
        &handle,
        &format!("{}:2027-11-01", ada.actor()),
        4,
        "Correction",
        manager.actor(),
    )
    .await?;
    assert_eq!(
        leave::balance(&handle, ada.actor(), 2027).await?.left,
        decimal("16")
    );
    let allocations =
        xlarge_module_attendance::leave_types::allocations(&ada, None, Some(2027)).await?;
    assert_eq!(allocations[0].carried, Some(decimal("13")));
    assert_eq!(allocations[0].days, decimal("4"));
    // Retyping the exact corrected grant must still replace carryover.
    leave::set_balance(
        &manager,
        Granting {
            person: "ada@example.com".into(),
            year: 2027,
            days: decimal("4"),
        },
    )
    .await?;
    assert_eq!(leave::mine(&ada).await?.balance.left, decimal("3"));
    assert_eq!(
        leave::balance(&handle, ada.actor(), 2028).await?.left,
        decimal("3")
    );
    leave::set_balance(
        &manager,
        Granting {
            person: "ada@example.com".into(),
            year: 2027,
            days: decimal("0"),
        },
    )
    .await?;
    assert_eq!(
        leave::balance(&handle, ada.actor(), 2028).await?.left,
        decimal("-1")
    );
    Ok(())
}

#[tokio::test]
async fn year_end_leave_names_only_the_missing_year() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(xlarge_platform::clock::Clock::fixed("2026-12-01T09:00:00Z").unwrap());
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    leave::set_settings(
        &handle,
        SettingsChange {
            working_days: None,
            holidays: Some("2026-01-01".into()),
        },
    )
    .await?;
    let asked = leave::ask(&ada, asking("annual", "2026-12-31", "2027-01-01")).await?;
    assert_eq!(asked.row.days, decimal("2"));
    assert_eq!(serde_json::json!(asked)["missingHolidayYears"], "2027");
    assert_eq!(
        leave::mine(&ada).await?.missing_holiday_years.as_deref(),
        Some("2027")
    );
    Ok(())
}

#[tokio::test]
async fn year_end_unknown_old_total_is_preserved_and_flagged() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2027-12-02T09:00:00Z").unwrap());
    let handle = workspace(&db, "acme").await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    use xlarge_module_attendance::published::*;
    let Entitlement::Due { grant } = entitlement(
        "2026-11-01".parse().unwrap(),
        Some("1990-01-01".parse().unwrap()),
        "2027-11-01".parse().unwrap(),
    )
    .unwrap() else {
        panic!("due")
    };
    write_annual_leave(&handle, ada.actor(), &grant, GrantSource::Daily, None).await?;
    handle.guarded("CREATE type::record('leave_balance',[$id,2026]) SET person=type::record('app_user',$id), year=2026,days=10dec;
 UPDATE type::record('leave_balance',[$id,2027]) SET manual=NONE;").bind("id",ada.actor()).run().await?;
    let b = leave::mine(&ada).await?.balance;
    assert_eq!(b.granted, decimal("14"));
    assert_eq!(serde_json::json!(b)["checkCarry"], true);
    Ok(())
}

#[tokio::test]
async fn explicit_term_no_grant_is_not_a_debt() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2027-12-02T09:00:00Z").unwrap());
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let asked = leave::ask(&ada, asking("annual", "2026-12-01", "2026-12-04")).await?;
    leave::approve(&manager, at_leave(&asked)).await?;
    use xlarge_module_attendance::published::*;
    let Entitlement::Due { grant } = entitlement(
        "2026-11-01".parse().unwrap(),
        Some("1990-01-01".parse().unwrap()),
        "2027-11-01".parse().unwrap(),
    )
    .unwrap() else {
        panic!("due")
    };
    write_annual_leave(&handle, ada.actor(), &grant, GrantSource::Daily, None).await?;
    let b = leave::mine(&ada).await?.balance;
    assert_eq!(b.left, decimal("14"));
    assert!(b.check_carry);
    Ok(())
}
