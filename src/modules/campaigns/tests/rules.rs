//! Every rule this module promises (spec 123), with a test that tries to break
//! it: a campaign queued once at its time to those whose consent stands, the
//! rest skipped with why; nothing while sending is off; no more than its
//! share of the day, the rest waiting; a withdrawal through the mail's link
//! skipped by the next campaign; what it brought read, never kept; and one
//! workspace's never another's.

use xlarge_module_campaigns::model::{
    Adding, Attributing, Change, Consenting, Filter, NewCampaign, Scheduling, SettingsChange,
};
use xlarge_module_campaigns::sending;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::outgoing::Limits;
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["campaigns", "partners", "crm", "communication"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_crm::migrate(&handle).await?;
    xlarge_module_crm::seed(&handle).await?;
    xlarge_module_communication::migrate(&handle).await?;
    xlarge_module_campaigns::migrate(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn at(db: &Db, handle: &Handle, instant: &str, email: &str) -> Result<Ctx> {
    let later = db
        .clone()
        .with_clock(Clock::fixed(instant).expect("an instant"));
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(&later, &Store::in_memory(), "acme", &grant.token).await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

async fn erase(
    handle: &Handle,
    catalog: &xlarge_platform::erasure::Catalog,
    table: &str,
    id: &str,
) -> Result<()> {
    handle
        .guarded(catalog.erase_one())
        .bind("t", serde_json::json!({ "table": table, "id": id }))
        .bind("label", "Erased #1")
        .run()
        .await
        .map(|_| ())
}

async fn stored(handle: &Handle, table: &str, id: &str) -> Result<serde_json::Value> {
    let mut response = handle
        .conn()
        .query("SELECT * FROM ONLY type::record($table, $id)")
        .bind(("table", table.to_string()))
        .bind(("id", id.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let row: Option<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(row.unwrap_or(serde_json::Value::Null))
}

async fn consents(owner: &Ctx, addresses: &[&str]) -> Result<()> {
    for address in addresses {
        sending::record_consent(
            owner,
            Consenting {
                address: (*address).into(),
                partner: None,
                given_on: "2026-10-01".into(),
                how: "Ticked on the order form".into(),
            },
        )
        .await?;
    }
    Ok(())
}

async fn a_campaign(owner: &Ctx, addresses: &str, send_at: &str) -> Result<String> {
    let made = sending::create(
        owner,
        NewCampaign {
            title: "Autumn".into(),
            subject: "Our new prices".into(),
            body: "Dear customer, our new prices.".into(),
            cost: Some("100".parse().expect("a decimal")),
            purpose: "Product news for consenting customers".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let added = sending::add_recipients(
        owner,
        Adding {
            id: made.row.id.clone(),
            kind: None,
            city: None,
            addresses: Some(addresses.into()),
            list: None,
            segment: None,
        },
    )
    .await?;
    sending::schedule(
        owner,
        Scheduling {
            id: made.row.id.clone(),
            version: added.row.version,
            send_at: send_at.into(),
        },
    )
    .await?;
    Ok(made.row.id)
}

async fn sending_on(owner: &Ctx) -> Result<()> {
    sending::set_settings(
        owner,
        SettingsChange {
            id: None,
            version: 0,
            sending_on: true,
        },
    )
    .await
    .map(|_| ())
}

async fn mail_bodies(handle: &Handle) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE body FROM mail WHERE kind = 'campaign'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

#[tokio::test]
async fn a_campaign_goes_once_at_its_time_to_those_who_consented() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    consents(&owner, &["a@example.com", "b@example.com", "c@example.com"]).await?;
    let id = a_campaign(
        &owner,
        "a@example.com\nB@example.com, c@example.com\nd@example.com; e@example.com\na@example.com",
        "2026-10-15T09:00",
    )
    .await?;
    let shown = sending::campaign(&owner, &id).await?;
    assert_eq!(shown.recipients.len(), 5, "each address once");
    // Off until the owner says, whatever the hour; a manager may not turn it on.
    let tomorrow = at(&db, &handle, "2026-10-15T10:00:00Z", "olga@example.com").await?;
    assert_eq!(
        sending::send_due(&tomorrow, Limits::default(), 25)
            .await?
            .queued,
        0
    );
    refused_with(
        sending::set_settings(
            &mia,
            SettingsChange {
                id: None,
                version: 0,
                sending_on: true,
            },
        )
        .await,
        "campaigns.owner_sets_this",
    );
    sending_on(&owner).await?;
    // Before its time, nothing.
    assert_eq!(
        sending::send_due(&owner, Limits::default(), 25)
            .await?
            .started,
        0
    );
    // At its time: three queued, two skipped for want of consent; once.
    let sent = sending::send_due(&tomorrow, Limits::default(), 25).await?;
    assert_eq!(
        (sent.started, sent.queued, sent.skipped, sent.finished),
        (1, 3, 2, 1)
    );
    let again = sending::send_due(&tomorrow, Limits::default(), 25).await?;
    assert_eq!((again.started, again.queued), (0, 0));
    // invariant 979: sent once; a second pass finds nothing to start.
    let done = sending::campaign(&owner, &id).await?;
    assert_eq!(
        (done.row.state.as_str(), done.queued, done.skipped),
        ("sent", 3, 2)
    );
    // invariant 906, 907, 908: once it has gone, its words and its recipients
    // are as they were sent; there is no taking a recipient away at all.
    refused_with(
        sending::update(
            &owner,
            Change {
                id: id.clone(),
                version: done.row.version,
                title: Some("Changed".into()),
                subject: None,
                body: None,
                cost: None,
            },
        )
        .await,
        "campaigns.not_a_draft",
    );
    refused_with(
        sending::add_recipients(
            &owner,
            Adding {
                id: id.clone(),
                kind: None,
                city: None,
                list: None,
                segment: None,
                addresses: Some("late@example.com".into()),
            },
        )
        .await,
        "campaigns.not_a_draft",
    );
    assert_eq!(sending::campaign(&owner, &id).await?.recipients.len(), 5);
    assert!(
        done.recipients
            .iter()
            .filter(|one| one.state == "skipped")
            .all(|one| one.reason.as_deref() == Some("no_consent"))
    );
    let bodies = mail_bodies(&handle).await?;
    assert_eq!(bodies.len(), 3);
    assert!(
        bodies
            .iter()
            .all(|body| body.contains("/mail/unsubscribe?t=")),
        "{bodies:?}"
    );

    // The link in a's mail records the withdrawal; the next campaign skips a.
    let token = bodies
        .iter()
        .find_map(|body| body.split("/mail/unsubscribe?t=").nth(1))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a token")
        .to_string();
    assert!(sending::withdraw_by_token(&handle, &token, "2026-10-15").await?);
    assert!(!sending::withdraw_by_token(&handle, "nothing", "2026-10-15").await?);
    let withdrawn: Vec<_> = sending::consents(&handle, Filter::default())
        .await?
        .rows
        .into_iter()
        .filter(|one| one.withdrawn_on.is_some())
        .collect();
    assert_eq!(withdrawn.len(), 1);
    let gone = withdrawn[0].address.clone().expect("an address");
    let next = a_campaign(
        &owner,
        "a@example.com\nb@example.com\nc@example.com",
        "2026-10-16T09:00",
    )
    .await?;
    let later = at(&db, &handle, "2026-10-16T10:00:00Z", "olga@example.com").await?;
    let sent = sending::send_due(&later, Limits::default(), 25).await?;
    assert_eq!((sent.queued, sent.skipped), (2, 1));
    let shown = sending::campaign(&owner, &next).await?;
    let skipped = shown
        .recipients
        .iter()
        .find(|one| one.state == "skipped")
        .expect("one skipped");
    assert_eq!(
        (skipped.address.as_deref(), skipped.reason.as_deref()),
        (Some(gone.as_str()), Some("withdrawn"))
    );
    Ok(())
}

#[tokio::test]
async fn a_campaign_takes_no_more_than_its_share_of_the_day() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let all = [
        "a@example.com",
        "b@example.com",
        "c@example.com",
        "d@example.com",
        "e@example.com",
    ];
    consents(&owner, &all).await?;
    sending_on(&owner).await?;
    let id = a_campaign(&owner, &all.join("\n"), "2026-10-14T08:00").await?;
    // Eight a day for the server, a quarter of it for campaigns: two today.
    let limits = Limits {
        per_day: Some(8),
        ..Limits::default()
    };
    assert_eq!(sending::send_due(&owner, limits, 25).await?.queued, 2);
    assert_eq!(sending::send_due(&owner, limits, 25).await?.queued, 0);
    let today = sending::campaign(&owner, &id).await?;
    assert_eq!(
        (today.row.state.as_str(), today.queued, today.waiting),
        ("sending", 2, 3)
    );
    // Tomorrow two more, the day after the last.
    let tomorrow = at(&db, &handle, "2026-10-15T09:00:00Z", "olga@example.com").await?;
    assert_eq!(sending::send_due(&tomorrow, limits, 25).await?.queued, 2);
    let day_after = at(&db, &handle, "2026-10-16T09:00:00Z", "olga@example.com").await?;
    let last = sending::send_due(&day_after, limits, 25).await?;
    assert_eq!((last.queued, last.finished), (1, 1));
    Ok(())
}

#[tokio::test]
async fn what_a_campaign_brought_is_read_never_kept() -> Result<()> {
    // invariant 339: the return is the leads' worth as it stands against the
    // cost, read each time; a lead's worth changed changes it.
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let id = a_campaign(&owner, "a@example.com", "2030-01-01T09:00").await?;
    let lead = xlarge_module_crm::pipeline::create(
        &owner,
        serde_json::from_value(serde_json::json!({ "title": "Delta Labs", "worth": "300" }))
            .expect("a lead"),
    )
    .await?;
    let brought = sending::attribute(
        &owner,
        Attributing {
            id: id.clone(),
            kind: "lead".into(),
            r#ref: lead.id.clone(),
        },
    )
    .await?;
    assert_eq!(
        brought.roi,
        Some("2".parse().expect("a decimal")),
        "(300 - 100) / 100"
    );
    xlarge_module_crm::pipeline::update(
        &owner,
        serde_json::from_value(
            serde_json::json!({ "id": lead.id, "version": lead.version, "worth": "500" }),
        )
        .expect("a change"),
    )
    .await?;
    let now = sending::campaign(&owner, &id).await?;
    assert_eq!(
        (now.value, now.roi),
        (
            "500".parse().expect("a decimal"),
            Some("4".parse().expect("a decimal"))
        )
    );
    // A lead is brought by one campaign at most.
    let other = a_campaign(&owner, "b@example.com", "2030-01-01T09:00").await?;
    refused_with(
        sending::attribute(
            &owner,
            Attributing {
                id: other,
                kind: "lead".into(),
                r#ref: lead.id.clone(),
            },
        )
        .await,
        "campaigns.brought_already",
    );
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_campaigns_are_another_s_never() -> Result<()> {
    // invariant 358, 1007 (and 1014): another workspace reads no campaign, no
    // return and no consent of this one's, and adds no recipient to it.
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    consents(&owner, &["a@example.com"]).await?;
    let id = a_campaign(&owner, "a@example.com", "2030-01-01T09:00").await?;
    let other = workspace(&db, "globex").await?;
    let stranger = signed_in(&db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        sending::campaign(&stranger, &id).await,
        "campaigns.no_such_campaign",
    );
    refused_with(
        sending::add_recipients(
            &stranger,
            Adding {
                id: id.clone(),
                kind: None,
                city: None,
                list: None,
                segment: None,
                addresses: Some("x@example.com".into()),
            },
        )
        .await,
        "campaigns.no_such_campaign",
    );
    assert_eq!(sending::campaign(&owner, &id).await?.recipients.len(), 1);
    assert!(
        sending::campaigns(&other, Filter::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        sending::consents(&other, Filter::default())
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn iys_evidence_is_current_once_and_an_older_answer_cannot_replace_it() -> Result<()> {
    use xlarge_module_campaigns::iys::{self, Checking, Importing};

    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "owner@acme.com", Role::Owner).await?;
    let fake = iys::Fake::new();
    let checking = Checking {
        phone: "+905551112233".into(),
    };
    let (left, right) = tokio::join!(
        iys::check_using(
            &owner,
            Checking {
                phone: checking.phone.clone()
            },
            &fake
        ),
        iys::check_using(&owner, checking, &fake)
    );
    assert!(left.is_ok() && right.is_ok(), "{left:?} {right:?}");
    let rows = iys::evidence(&owner).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].refusal(owner.now()), None);
    assert!(rows[0].registry_ref.starts_with("FAKE-"));

    for (phone, status, checked_at, valid_until, refusal) in [
        (
            "+905551112244",
            "refused",
            "2026-11-20T08:00",
            None,
            Some("refused"),
        ),
        (
            "+905551112255",
            "withdrawn",
            "2026-11-20T08:00",
            Some(""),
            Some("withdrawn"),
        ),
        (
            "+905551112266",
            "approved",
            "2026-11-18T08:00",
            Some("2026-11-19T08:00"),
            Some("stale_evidence"),
        ),
    ] {
        let stored = iys::import_using(
            &owner,
            Importing {
                phone: phone.into(),
                registry_ref: format!("IYS-{phone}"),
                status: status.into(),
                checked_at: checked_at.into(),
                valid_until: valid_until.map(str::to_string),
            },
            &fake,
        )
        .await?;
        assert_eq!(stored.refusal(owner.now()), refusal);
    }

    iys::import_using(
        &owner,
        Importing {
            phone: "+905551112233".into(),
            registry_ref: "OLDER".into(),
            status: "refused".into(),
            checked_at: "2026-11-19T08:00".into(),
            valid_until: None,
        },
        &fake,
    )
    .await?;
    let rows = iys::evidence(&owner).await?;
    assert_eq!(rows.len(), 4);
    let current = rows
        .iter()
        .find(|one| one.phone.as_deref() == Some("+905551112233"))
        .expect("the approved number");
    assert!(current.registry_ref.starts_with("FAKE-"));
    assert_eq!(current.status, "approved");

    fake.script_checks([iys::Reply::MissingKey]);
    let missing = iys::check_using(
        &owner,
        Checking {
            phone: "+905551112277".into(),
        },
        &fake,
    )
    .await;
    assert_eq!(
        missing.expect_err("missing key").code,
        "campaigns.iys_missing_key"
    );
    assert_eq!(iys::evidence(&owner).await?.len(), 4);
    Ok(())
}

// ───────────────────────────── SMS campaigns (spec 192) ─────────────────────────────

use std::sync::LazyLock;
use xlarge_module_campaigns::iys;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::sms;
use xlarge_platform::sms::fake::{Asked, Fake};

static SMS_KEY: LazyLock<Key> = LazyLock::new(Key::generate);
static SMS_FAKE: LazyLock<Fake> = LazyLock::new(Fake::new);
static IYS_FAKE: LazyLock<iys::Fake> = LazyLock::new(iys::Fake::new);
/// The stand-in is one for the process. The SMS tests take this in turn.
static SMS_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn current_iys(ctx: &Ctx, phones: &[&str]) -> Result<()> {
    let _ = iys::wire(&*IYS_FAKE);
    for phone in phones {
        iys::check_using(
            ctx,
            iys::Checking {
                phone: (*phone).into(),
            },
            &*IYS_FAKE,
        )
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_sms_campaign_sends_only_consented_numbers_and_honours_opt_out() -> Result<()> {
    let _turn = SMS_TURN.lock().await;
    second_step::serve(second_step::Served {
        key: || Some(&*SMS_KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let _ = sms::stand_in(&*SMS_FAKE);
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let owner = signed_in(&db, &handle, "acme", "owner@acme.com", Role::Owner).await?;
    xlarge_module_communication::sms::set_settings(
        &owner,
        xlarge_module_communication::sms::Setting {
            open: true,
            provider: "netgsm".into(),
            sender: Some("ACME".into()),
            key: Some("user\npass".into()),
            version: None,
        },
    )
    .await?;
    xlarge_module_communication::sms::opt_out(
        &owner,
        xlarge_module_communication::sms::OptingOut {
            phone: "0555 111 22 44".into(),
            reason: Some("asked".into()),
        },
    )
    .await?;
    let made = xlarge_module_campaigns::sms::create(
        &owner,
        xlarge_module_campaigns::sms::NewSmsCampaign {
            title: "Autumn".into(),
            body: "Our new prices are here.".into(),
            purpose: "Product news for consenting customers".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let made = xlarge_module_campaigns::sms::add_recipients(
        &owner,
        xlarge_module_campaigns::sms::SmsNumbers {
            id: made.row.id.clone(),
            version: made.row.version,
            phones: vec![
                "0555 111 22 33".into(),
                "0555 111 22 55".into(),
                "0555 111 22 44".into(),
            ],
            iys_consent: true,
            name: None,
        },
    )
    .await?;
    // The middle number still has the old caller-written flag, but no evidence.
    current_iys(&owner, &["+905551112233", "+905551112244"]).await?;
    let before = SMS_FAKE.calls();
    SMS_FAKE.script([Ok("S-1".to_string())]);
    let sent = xlarge_module_campaigns::sms::send(
        &owner,
        xlarge_module_campaigns::sms::SmsAt {
            id: made.row.id.clone(),
            version: made.row.version,
        },
    )
    .await?;
    assert_eq!(sent.sent, 1);
    assert_eq!(sent.skipped, 2);
    assert_eq!(SMS_FAKE.calls(), before + 1);
    match SMS_FAKE.asked().last().expect("a send") {
        Asked::Send(message) => assert_eq!(message.to, "+905551112233"),
        other => panic!("expected one send, got {other:?}"),
    }
    let reasons: Vec<String> = sent
        .recipients
        .iter()
        .filter_map(|one| one.reason.clone())
        .collect();
    assert!(reasons.contains(&"no_evidence".to_string()), "{reasons:?}");
    assert!(reasons.contains(&"opted_out".to_string()), "{reasons:?}");
    Ok(())
}

/// Two sends that both see the number waiting must deliver it once. The claim
/// is `WHERE state = 'waiting'`, before the provider is called.
#[tokio::test]
async fn two_sms_sends_at_once_deliver_the_number_once() -> Result<()> {
    send_one_number(false).await
}

#[tokio::test]
async fn an_sms_whose_charge_lost_its_reply_is_not_shown_as_sent() -> Result<()> {
    send_one_number(true).await
}

async fn send_one_number(lose_charge: bool) -> Result<()> {
    let _turn = SMS_TURN.lock().await;
    second_step::serve(second_step::Served {
        key: || Some(&*SMS_KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let _ = sms::stand_in(&*SMS_FAKE);
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let owner = signed_in(&db, &handle, "acme", "owner@acme.com", Role::Owner).await?;
    xlarge_module_communication::sms::set_settings(
        &owner,
        xlarge_module_communication::sms::Setting {
            open: true,
            provider: "netgsm".into(),
            sender: Some("ACME".into()),
            key: Some("user\npass".into()),
            version: None,
        },
    )
    .await?;
    let made = xlarge_module_campaigns::sms::create(
        &owner,
        xlarge_module_campaigns::sms::NewSmsCampaign {
            title: "Autumn".into(),
            body: "Our new prices are here.".into(),
            purpose: "Product news for consenting customers".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let made = xlarge_module_campaigns::sms::add_recipients(
        &owner,
        xlarge_module_campaigns::sms::SmsNumbers {
            id: made.row.id.clone(),
            version: made.row.version,
            phones: vec!["0555 111 22 33".into()],
            iys_consent: true,
            name: None,
        },
    )
    .await?;
    current_iys(&owner, &["+905551112233", "+905551112266"]).await?;
    let before = SMS_FAKE.calls();
    let asked = xlarge_module_campaigns::sms::SmsAt {
        id: made.row.id.clone(),
        version: made.row.version,
    };
    if lose_charge {
        let result = xlarge_platform::db::reply_lost(
            |body| body.contains("CREATE credit_entry"),
            xlarge_module_campaigns::sms::send(&owner, asked.clone()),
        )
        .await;
        refused_with(result, "db.outcome_unknown");
        let _ = xlarge_module_campaigns::sms::send(&owner, asked).await;
        let held = xlarge_module_campaigns::sms::campaign(&handle, &made.row.id).await?;
        assert_eq!(SMS_FAKE.calls(), before);
        assert_eq!(held.sent, 0);
        // The campaign is over, and its one number says what is not known.
        assert_eq!(held.row.state, "sent");
        assert_eq!(held.recipients[0].state, "unconfirmed");
        assert_eq!(
            xlarge_module_partners::credits::wallet(&handle).await?.left,
            99
        );
        return Ok(());
    }
    SMS_FAKE.script([Ok("S-1".to_string())]);
    let (left, right) = tokio::join!(
        xlarge_module_campaigns::sms::send(&owner, asked.clone()),
        xlarge_module_campaigns::sms::send(&owner, asked),
    );
    assert!(
        left.is_ok() || right.is_ok(),
        "one send delivers: {left:?} {right:?}"
    );
    assert_eq!(SMS_FAKE.calls(), before + 1, "the provider is called once");

    // The provider refuses. The number was claimed, so it has to wait again
    // and a later send can deliver it.
    let again = xlarge_module_campaigns::sms::create(
        &owner,
        xlarge_module_campaigns::sms::NewSmsCampaign {
            title: "Winter".into(),
            body: "Our new prices are here.".into(),
            purpose: "Product news for consenting customers".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let again = xlarge_module_campaigns::sms::add_recipients(
        &owner,
        xlarge_module_campaigns::sms::SmsNumbers {
            id: again.row.id.clone(),
            version: again.row.version,
            phones: vec!["0555 111 22 66".into()],
            iys_consent: true,
            name: None,
        },
    )
    .await?;
    SMS_FAKE.script([Err(xlarge_platform::error::AppError::new(
        "communication.sms_down",
    ))]);
    let refused = xlarge_module_campaigns::sms::send(
        &owner,
        xlarge_module_campaigns::sms::SmsAt {
            id: again.row.id.clone(),
            version: again.row.version,
        },
    )
    .await;
    assert!(refused.is_err(), "the provider refused");
    let held = xlarge_module_campaigns::sms::campaign(&handle, &again.row.id).await?;
    assert_eq!(held.row.state, "draft");
    assert_eq!(held.recipients[0].state, "waiting");
    SMS_FAKE.script([Ok("S-3".to_string())]);
    let delivered = xlarge_module_campaigns::sms::send(
        &owner,
        xlarge_module_campaigns::sms::SmsAt {
            id: again.row.id.clone(),
            version: held.row.version,
        },
    )
    .await?;
    assert_eq!(delivered.sent, 1);

    // The message goes, and the reply to the note of it is lost. Nobody knows
    // that it went, so the number is not written to again.
    let lost = xlarge_module_campaigns::sms::create(
        &owner,
        xlarge_module_campaigns::sms::NewSmsCampaign {
            title: "Spring".into(),
            body: "Our new prices are here.".into(),
            purpose: "Product news for consenting customers".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let lost = xlarge_module_campaigns::sms::add_recipients(
        &owner,
        xlarge_module_campaigns::sms::SmsNumbers {
            id: lost.row.id.clone(),
            version: lost.row.version,
            phones: vec!["0555 111 22 33".into()],
            iys_consent: true,
            name: None,
        },
    )
    .await?;
    SMS_FAKE.script([Ok("S-4".to_string()), Ok("S-5".to_string())]);
    let before = SMS_FAKE.calls();
    let unsure = xlarge_platform::db::reply_lost(
        |body| body.contains("CREATE sms_message"),
        xlarge_module_campaigns::sms::send(
            &owner,
            xlarge_module_campaigns::sms::SmsAt {
                id: lost.row.id.clone(),
                version: lost.row.version,
            },
        ),
    )
    .await;
    refused_with(unsure, "db.outcome_unknown");
    let held = xlarge_module_campaigns::sms::campaign(&handle, &lost.row.id).await?;
    let _ = xlarge_module_campaigns::sms::send(
        &owner,
        xlarge_module_campaigns::sms::SmsAt {
            id: lost.row.id.clone(),
            version: held.row.version,
        },
    )
    .await;
    assert_eq!(
        SMS_FAKE.calls(),
        before + 1,
        "the number was written to twice"
    );
    Ok(())
}

#[tokio::test]
async fn an_sms_without_a_registry_or_evidence_never_reaches_the_provider() -> Result<()> {
    let _turn = SMS_TURN.lock().await;
    second_step::serve(second_step::Served {
        key: || Some(&*SMS_KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let _ = sms::stand_in(&*SMS_FAKE);
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let owner = signed_in(&db, &handle, "acme", "owner@acme.com", Role::Owner).await?;
    xlarge_module_communication::sms::set_settings(
        &owner,
        xlarge_module_communication::sms::Setting {
            open: true,
            provider: "netgsm".into(),
            sender: Some("ACME".into()),
            key: Some("user\npass".into()),
            version: None,
        },
    )
    .await?;
    let made = xlarge_module_campaigns::sms::create(
        &owner,
        xlarge_module_campaigns::sms::NewSmsCampaign {
            title: "No proof".into(),
            body: "This must not go.".into(),
            purpose: "Product news for consenting customers".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let made = xlarge_module_campaigns::sms::add_recipients(
        &owner,
        xlarge_module_campaigns::sms::SmsNumbers {
            id: made.row.id.clone(),
            version: made.row.version,
            phones: vec![
                "0555 111 22 33".into(),
                "0555 111 22 44".into(),
                "0555 111 22 55".into(),
                "0555 111 22 66".into(),
            ],
            iys_consent: true,
            name: None,
        },
    )
    .await?;
    let asked = xlarge_module_campaigns::sms::SmsAt {
        id: made.row.id.clone(),
        version: made.row.version,
    };
    let before = SMS_FAKE.calls();
    let without_registry =
        xlarge_module_campaigns::sms::send_using(&owner, asked.clone(), None).await;
    assert_eq!(
        without_registry.expect_err("no registry").code,
        "campaigns.iys_not_configured"
    );
    assert_eq!(SMS_FAKE.calls(), before);
    let held = xlarge_module_campaigns::sms::campaign(&handle, &made.row.id).await?;
    assert!(held.recipients.iter().all(|one| one.state == "waiting"));
    for (phone, status, valid_until) in [
        ("+905551112244", "refused", None),
        ("+905551112255", "withdrawn", None),
        ("+905551112266", "approved", Some("2026-11-21T08:00")),
    ] {
        iys::import_using(
            &owner,
            iys::Importing {
                phone: phone.into(),
                registry_ref: format!("IYS-{phone}"),
                status: status.into(),
                checked_at: "2026-11-20T08:00".into(),
                valid_until: valid_until.map(str::to_string),
            },
            &*IYS_FAKE,
        )
        .await?;
    }

    let sent = xlarge_module_campaigns::sms::send_using(&owner, asked, Some(&*IYS_FAKE)).await?;
    assert_eq!(sent.sent, 0);
    assert_eq!(sent.skipped, 4);
    let reasons: Vec<&str> = sent
        .recipients
        .iter()
        .filter_map(|one| one.reason.as_deref())
        .collect();
    for reason in ["no_evidence", "refused", "withdrawn", "stale_evidence"] {
        assert!(reasons.contains(&reason), "{reasons:?}");
    }
    assert_eq!(SMS_FAKE.calls(), before, "the old boolean was not proof");
    Ok(())
}

#[tokio::test]
async fn campaign_erasure_leaves_aggregates_and_only_digest_consent_evidence() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "owner@acme.com", Role::Owner).await?;
    consents(&owner, &["ada@example.com"]).await?;
    let made = sending::create(
        &owner,
        NewCampaign {
            title: "Private".into(),
            subject: "Private".into(),
            body: "Private".into(),
            cost: None,
            purpose: "Customer news".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    sending::add_recipients(
        &owner,
        Adding {
            id: made.row.id.clone(),
            kind: None,
            city: None,
            addresses: Some("ada@example.com".into()),
            list: None,
            segment: None,
        },
    )
    .await?;
    let list = xlarge_module_campaigns::mailing::create_list(
        &handle,
        xlarge_module_campaigns::model::NewList {
            name: "Private".into(),
            description: None,
        },
    )
    .await?;
    xlarge_module_campaigns::mailing::add_list_members(
        &handle,
        xlarge_module_campaigns::model::ListAdding {
            list: list.id.clone(),
            kind: None,
            city: None,
            addresses: Some("ada@example.com".into()),
        },
    )
    .await?;
    xlarge_module_campaigns::mailing::record_bounce(
        &handle,
        Some(&made.row.id),
        "ada@example.com",
        true,
        Some("Mailbox refused it"),
        "2026-11-20",
    )
    .await?;
    let sms = xlarge_module_campaigns::sms::create(
        &owner,
        xlarge_module_campaigns::sms::NewSmsCampaign {
            title: "Private".into(),
            body: "Private".into(),
            purpose: "Customer news".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    xlarge_module_campaigns::sms::add_recipients(
        &owner,
        xlarge_module_campaigns::sms::SmsNumbers {
            id: sms.row.id.clone(),
            version: sms.row.version,
            phones: vec!["+905550000000".into()],
            iys_consent: true,
            name: Some("Ada".into()),
        },
    )
    .await?;
    let registry = xlarge_module_campaigns::iys::Fake::new();
    xlarge_module_campaigns::iys::import_using(
        &owner,
        xlarge_module_campaigns::iys::Importing {
            phone: "+905550000000".into(),
            registry_ref: "IYS-PRIVATE-1".into(),
            status: "approved".into(),
            checked_at: "2026-11-20T08:00".into(),
            valid_until: Some("2027-01-01T00:00".into()),
        },
        &registry,
    )
    .await?;
    handle
        .conn()
        .query(
            "UPDATE campaign_recipient SET token_hash = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                 variant = 'a', opened_at = time::now();
             UPDATE contact_consent SET partner = type::record('partner', 'ada'), version = version + 1;
             UPDATE mailing_list_member SET partner = type::record('partner', 'ada');",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;

    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM campaign_recipient;
             SELECT VALUE record::id(id) FROM contact_consent;
             SELECT VALUE record::id(id) FROM mailing_list_member;
             SELECT VALUE record::id(id) FROM campaign_bounce;
             SELECT VALUE record::id(id) FROM address_bounce;
             SELECT VALUE record::id(id) FROM sms_campaign_recipient;
             SELECT VALUE record::id(id) FROM iys_evidence;",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let mut ids = Vec::new();
    for index in 0..7 {
        let rows: Vec<String> = found
            .take(index)
            .map_err(xlarge_platform::error::AppError::from)?;
        ids.push(rows[0].clone());
    }
    let manifest = xlarge_module_campaigns::manifest()?;
    let partners = xlarge_module_partners::manifest()?;
    let catalog = xlarge_platform::erasure::Catalog::read(&[
        xlarge_platform::erasure::Source {
            manifest: &manifest,
            schema: vec![xlarge_module_campaigns::SCHEMA],
        },
        xlarge_platform::erasure::Source {
            manifest: &partners,
            schema: vec![xlarge_module_partners::SCHEMA],
        },
    ])
    .expect("the campaign privacy catalog");
    for (table, id) in [
        "campaign_recipient",
        "contact_consent",
        "mailing_list_member",
        "campaign_bounce",
        "address_bounce",
        "sms_campaign_recipient",
        "iys_evidence",
    ]
    .into_iter()
    .zip(&ids)
    {
        erase(&handle, &catalog, table, id).await?;
        erase(&handle, &catalog, table, id).await?;
    }

    let recipient = stored(&handle, "campaign_recipient", &ids[0]).await?;
    for field in ["address", "name", "partner", "token_hash", "variant"] {
        assert!(recipient[field].is_null(), "recipient {field}: {recipient}");
    }
    assert!(
        recipient["opened_at"].is_string(),
        "the open count survives"
    );
    let consent = stored(&handle, "contact_consent", &ids[1]).await?;
    assert!(consent["address"].is_null());
    assert!(consent["partner"].is_null());
    assert!(consent["withdrawn_on"].is_string());
    assert_eq!(
        consent["address_hash"],
        xlarge_platform::identity::digest_of("ada@example.com")
    );
    assert_eq!(consent["how"], "Ticked on the order form");
    for (table, id) in [
        ("mailing_list_member", &ids[2]),
        ("campaign_bounce", &ids[3]),
        ("address_bounce", &ids[4]),
    ] {
        let row = stored(&handle, table, id).await?;
        assert!(row["address"].is_null(), "{table}: {row}");
        assert!(row["partner"].is_null() || table != "mailing_list_member");
    }
    let number = stored(&handle, "sms_campaign_recipient", &ids[5]).await?;
    assert!(number["phone"].is_null());
    assert!(number["name"].is_null());
    let registry = stored(&handle, "iys_evidence", &ids[6]).await?;
    assert!(registry["phone"].is_null());
    assert_eq!(registry["registry_ref"], "IYS-PRIVATE-1");
    assert_eq!(registry["status"], "withdrawn");
    assert!(registry["withdrawn_at"].is_string());
    assert_eq!(
        registry["phone_hash"],
        xlarge_platform::identity::digest_of("+905550000000")
    );
    let aggregate = sending::campaign(&owner, &made.row.id).await?;
    assert_eq!(aggregate.recipients.len(), 1);
    assert_eq!(aggregate.opened, 1);
    assert_eq!(aggregate.hard_bounced, 1);
    assert_eq!(
        xlarge_module_campaigns::mailing::lists(&handle, None).await?[0].members,
        1
    );
    assert_eq!(
        xlarge_module_campaigns::sms::campaign(&handle, &sms.row.id)
            .await?
            .recipients
            .len(),
        1
    );
    let withdrawal_day = consent["withdrawn_on"].as_str().expect("a withdrawal day");
    let send_at = format!("{withdrawal_day}T08:00:00Z");
    let later = at(&db, &handle, &send_at, "owner@acme.com").await?;
    let blocked = a_campaign(&later, "ada@example.com", "2026-11-20T08:00").await?;
    sending_on(&later).await?;
    sending::send_due(&later, Limits::default(), 25).await?;
    let blocked = sending::campaign(&later, &blocked).await?;
    assert_eq!(blocked.recipients[0].reason.as_deref(), Some("withdrawn"));

    consents(&owner, &["ada@example.com"]).await?;
    let restored = stored(&handle, "contact_consent", &ids[1]).await?;
    assert_eq!(restored["address"], "ada@example.com");
    assert!(restored["withdrawn_on"].is_null());
    erase(&handle, &catalog, "contact_consent", &ids[1]).await?;
    let evidence = stored(&handle, "contact_consent", &ids[1]).await?;
    assert!(evidence["address"].is_null(), "{evidence}");
    assert!(evidence["withdrawn_on"].is_string(), "{evidence}");
    let withdrawn = chrono::NaiveDate::parse_from_str(
        evidence["withdrawn_on"].as_str().expect("a withdrawal day"),
        "%Y-%m-%d",
    )
    .expect("a withdrawal day");
    let later_day = withdrawn
        .checked_add_months(chrono::Months::new(36))
        .expect("three years later")
        + chrono::Duration::days(2);
    let later_instant = format!("{later_day}T09:00:00Z");
    let later = at(&db, &handle, &later_instant, "owner@acme.com").await?;
    let swept = xlarge_module_campaigns::privacy::sweep(&later).await?;
    assert!(stored(&handle, "contact_consent", &ids[1]).await?.is_null());
    assert!(stored(&handle, "iys_evidence", &ids[6]).await?.is_null());
    assert_eq!(swept.consent_evidence, 2);
    Ok(())
}

#[tokio::test]
async fn campaign_retention_expires_personal_content_and_stops_sends() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "owner@acme.com", Role::Owner).await?;
    for table in ["campaign", "sms_campaign"] {
        let statement = if table == "campaign" {
            "CREATE campaign SET title = 'Incomplete', subject = 'Incomplete', body = 'Incomplete', created_by = type::record('app_user', $by)"
        } else {
            "CREATE sms_campaign SET title = 'Incomplete', body = 'Incomplete'"
        };
        let refused = handle
            .conn()
            .query(statement)
            .bind(("by", owner.actor().to_string()))
            .await
            .and_then(|answer| answer.check())
            .map_err(xlarge_platform::error::AppError::from);
        refused_with(refused, "campaigns.retention_required");
    }
    consents(&owner, &["ada@example.com"]).await?;
    let made = sending::create(
        &owner,
        NewCampaign {
            title: "Short lived".into(),
            subject: "Short lived".into(),
            body: "Short lived".into(),
            cost: None,
            purpose: "Customer news".into(),
            retention_until: "2026-11-21T09:00".into(),
        },
    )
    .await?;
    assert_eq!(made.row.readers, "campaigns.read");
    let added = sending::add_recipients(
        &owner,
        Adding {
            id: made.row.id.clone(),
            kind: None,
            city: None,
            addresses: Some("ada@example.com".into()),
            list: None,
            segment: None,
        },
    )
    .await?;
    sending::schedule(
        &owner,
        Scheduling {
            id: made.row.id.clone(),
            version: added.row.version,
            send_at: "2026-11-20T10:00".into(),
        },
    )
    .await?;
    sending_on(&owner).await?;
    xlarge_module_campaigns::mailing::record_bounce(
        &handle,
        Some(&made.row.id),
        "ada@example.com",
        false,
        Some("Temporary refusal"),
        "2026-11-20",
    )
    .await?;
    let sms = xlarge_module_campaigns::sms::create(
        &owner,
        xlarge_module_campaigns::sms::NewSmsCampaign {
            title: "Short lived".into(),
            body: "Short lived".into(),
            purpose: "Customer news".into(),
            retention_until: "2026-11-21T09:00".into(),
        },
    )
    .await?;
    let sms_added = xlarge_module_campaigns::sms::add_recipients(
        &owner,
        xlarge_module_campaigns::sms::SmsNumbers {
            id: sms.row.id.clone(),
            version: sms.row.version,
            phones: vec!["+905550000000".into()],
            iys_consent: true,
            name: Some("Ada".into()),
        },
    )
    .await?;
    let later = at(&db, &handle, "2026-11-22T09:00:00Z", "owner@acme.com").await?;
    let due = sending::send_due(&later, Limits::default(), 25).await?;
    assert_eq!(due.started, 0, "an expired campaign does not start");
    refused_with(
        xlarge_module_campaigns::sms::send(
            &later,
            xlarge_module_campaigns::sms::SmsAt {
                id: sms.row.id.clone(),
                version: sms_added.row.version,
            },
        )
        .await,
        "campaigns.expired",
    );
    let swept = xlarge_module_campaigns::privacy::sweep(&later).await?;
    assert_eq!(swept.recipients, 1);
    assert_eq!(swept.bounces, 1);
    assert_eq!(swept.sms_recipients, 1);

    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM campaign_recipient;
             SELECT VALUE record::id(id) FROM campaign_bounce;
             SELECT VALUE record::id(id) FROM sms_campaign_recipient;",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let recipient: Vec<String> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let bounce: Vec<String> = found
        .take(1)
        .map_err(xlarge_platform::error::AppError::from)?;
    let number: Vec<String> = found
        .take(2)
        .map_err(xlarge_platform::error::AppError::from)?;
    let recipient = stored(&handle, "campaign_recipient", &recipient[0]).await?;
    assert!(recipient["address"].is_null());
    assert!(recipient["name"].is_null());
    assert!(recipient["partner"].is_null());
    assert!(recipient["token_hash"].is_null());
    assert!(recipient["variant"].is_null());
    assert_eq!(recipient["state"], "skipped", "the aggregate row remains");
    let bounce = stored(&handle, "campaign_bounce", &bounce[0]).await?;
    assert!(bounce["address"].is_null());
    assert!(bounce["why"].is_null());
    assert_eq!(bounce["kind"], "soft");
    let number = stored(&handle, "sms_campaign_recipient", &number[0]).await?;
    assert!(number["phone"].is_null());
    assert!(number["name"].is_null());
    assert_eq!(number["iys_consent"], false);
    assert_eq!(
        xlarge_module_campaigns::privacy::sweep(&later).await?,
        xlarge_module_campaigns::privacy::Swept::default(),
        "a repeat changes nothing"
    );
    Ok(())
}
