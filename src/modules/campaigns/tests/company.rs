//! Campaign people, identities and sending stay behind the company wall (spec 199).

use xlarge_module_campaigns::model::{
    Adding, Change, Consenting, ListAdding, NewCampaign, NewList, NewSegment, Scheduling,
    SettingsChange, TrialStart,
};
use xlarge_module_campaigns::sms::{self, NewSmsCampaign, SmsAt, SmsNumbers};
use xlarge_module_campaigns::{mailing, sending, trial};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::outgoing::Limits;
use xlarge_platform::tenant;

const PERSONAL_TABLES: &[&str] = &[
    "campaign_recipient",
    "contact_consent",
    "mailing_list_member",
    "campaign_bounce",
    "address_bounce",
    "sms_campaign_recipient",
    "iys_evidence",
];

const TABLES: &[&str] = &[
    "campaign",
    "campaign_recipient",
    "campaign_day",
    "contact_consent",
    "campaign_return",
    "campaigns_settings",
    "campaign_trial",
    "mailing_list",
    "mailing_list_member",
    "mailing_segment",
    "campaign_link",
    "campaign_bounce",
    "address_bounce",
    "sms_campaign",
    "sms_campaign_recipient",
    "iys_evidence",
];

struct World {
    handle: Handle,
    a: Ctx,
    b: Ctx,
    multi: Ctx,
    user: String,
}

struct Filled {
    campaign: String,
    list: String,
    sms: String,
}

async fn person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    open_again(db, handle, email).await
}

async fn open_again(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["campaigns", "partners", "crm"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_crm::migrate(&handle).await?;
    xlarge_module_crm::seed(&handle).await?;
    xlarge_module_campaigns::migrate(&handle).await?;

    let owner = person(&db, &handle, "owner@example.com").await?;
    let user = owner.principal().user.clone();
    let session = owner.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "the").await?;
    let multi = open_again(&db, &handle, "owner@example.com").await?;
    person(&db, &handle, "a@example.com").await?;
    person(&db, &handle, "b@example.com").await?;
    let a_user = identity::get_user(&handle, "a@example.com").await?.id;
    let b_user = identity::get_user(&handle, "b@example.com").await?.id;
    identity::add_company_member(&handle, "the", &a_user).await?;
    identity::add_company_member(&handle, "south", &b_user).await?;
    let a = open_again(&db, &handle, "a@example.com").await?;
    let b = open_again(&db, &handle, "b@example.com").await?;
    Ok(World {
        handle,
        a,
        b,
        multi,
        user,
    })
}

fn campaign(title: &str) -> NewCampaign {
    NewCampaign {
        title: title.into(),
        subject: "Subject".into(),
        body: "A tracked <a href=\"https://example.com/b\">link</a>.".into(),
        cost: None,
        purpose: "Customer campaign".into(),
        retention_until: "2027-01-01T00:00".into(),
    }
}

async fn consent(ctx: &Ctx, address: &str, how: &str) -> Result<()> {
    sending::record_consent(
        ctx,
        Consenting {
            address: address.into(),
            partner: None,
            given_on: "2026-11-01".into(),
            how: how.into(),
        },
    )
    .await?;
    Ok(())
}

async fn fill(ctx: &Ctx, title: &str) -> Result<Filled> {
    sending::set_settings(
        ctx,
        SettingsChange {
            id: None,
            version: 0,
            sending_on: true,
        },
    )
    .await?;
    consent(ctx, "shared@example.com", title).await?;
    let list = mailing::create_list(
        ctx.handle(),
        NewList {
            name: title.into(),
            description: Some("Private addresses".into()),
        },
    )
    .await?;
    mailing::add_list_members(
        ctx.handle(),
        ListAdding {
            list: list.id.clone(),
            kind: None,
            city: None,
            addresses: Some("shared@example.com".into()),
        },
    )
    .await?;
    mailing::create_segment(
        ctx.handle(),
        NewSegment {
            name: title.into(),
            list: Some(list.id.clone()),
            kind: None,
            city: None,
            query: Some("shared".into()),
        },
    )
    .await?;
    let made = sending::create(ctx, campaign(title)).await?;
    sending::add_recipients(
        ctx,
        Adding {
            id: made.row.id.clone(),
            kind: None,
            city: None,
            addresses: Some("shared@example.com".into()),
            list: None,
            segment: None,
        },
    )
    .await?;
    let trial_campaign = sending::create(ctx, campaign(&format!("{title} trial"))).await?;
    trial::start(
        ctx,
        TrialStart {
            id: trial_campaign.row.id,
            subject_b: "Other subject".into(),
            sample: 2,
            wait_hours: 1,
        },
    )
    .await?;
    let sms = sms::create(
        ctx,
        NewSmsCampaign {
            title: title.into(),
            body: "Private SMS".into(),
            purpose: "Customer campaign".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    sms::add_recipients(
        ctx,
        SmsNumbers {
            id: sms.row.id.clone(),
            version: sms.row.version,
            phones: vec!["+905550000000".into()],
            iys_consent: true,
            name: Some("Private number".into()),
        },
    )
    .await?;
    Ok(Filled {
        campaign: made.row.id,
        list: list.id,
        sms: sms.row.id,
    })
}

async fn schedule(ctx: &Ctx, id: &str) -> Result<()> {
    let row = sending::row(ctx.handle(), id).await?;
    sending::schedule(
        ctx,
        Scheduling {
            id: id.into(),
            version: row.version,
            send_at: "2026-11-20T08:00".into(),
        },
    )
    .await?;
    Ok(())
}

async fn add_return(handle: &Handle, company: &str, campaign: &str) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE campaign_return SET company = type::record('company', $company),
                 campaign = type::record('campaign', $campaign), kind = 'lead', ref = $ref",
        )
        .bind(("company", company.to_string()))
        .bind(("campaign", campaign.to_string()))
        .bind(("ref", format!("{company}-lead")))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

fn token_in(body: &str) -> String {
    let after = body
        .split("/mail/unsubscribe?t=")
        .nth(1)
        .expect("a withdrawal link");
    after
        .split(['\n', '\r', '"', '&'])
        .next()
        .expect("a token")
        .to_string()
}

#[tokio::test]
async fn one_company_cannot_read_change_spend_or_reference_anothers_campaigns() -> Result<()> {
    let world = ready().await?;
    let a = fill(&world.a, "A campaign").await?;
    let b = fill(&world.b, "B campaign").await?;
    consent(&world.a, "a-second@example.com", "A second").await?;
    sending::add_recipients(
        &world.a,
        Adding {
            id: a.campaign.clone(),
            kind: None,
            city: None,
            addresses: Some("a-second@example.com".into()),
            list: None,
            segment: None,
        },
    )
    .await?;
    schedule(&world.a, &a.campaign).await?;
    schedule(&world.b, &b.campaign).await?;

    let sent = sending::send_due(
        &world.multi,
        Limits {
            per_hour: None,
            per_month: None,
            per_day: Some(4),
        },
        25,
    )
    .await?;
    assert_eq!(sent.queued, 2, "one full company does not stop the other");
    let mut counters = world
        .handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(company) AS company, queued FROM campaign_day",
        )
        .await
        .map_err(AppError::from)?;
    let counters: Vec<serde_json::Value> = counters.take(0).map_err(AppError::from)?;
    assert_eq!(counters.len(), 2);
    assert!(counters.iter().all(|row| row["queued"].as_i64() == Some(1)));
    assert!(counters.iter().any(|row| row["company"] == "the"));
    assert!(counters.iter().any(|row| row["company"] == "south"));

    sending::note_bounce(
        &world.a,
        Some(&a.campaign),
        "bounce@example.com",
        true,
        None,
    )
    .await?;
    sending::note_bounce(
        &world.b,
        Some(&b.campaign),
        "bounce@example.com",
        false,
        None,
    )
    .await?;
    assert!(mailing::hard_bounced(world.a.handle(), "bounce@example.com").await?);
    assert!(!mailing::hard_bounced(world.b.handle(), "bounce@example.com").await?);
    add_return(&world.handle, "the", &a.campaign).await?;
    add_return(&world.handle, "south", &b.campaign).await?;

    let a_campaigns = sending::campaigns(world.a.handle(), Default::default()).await?;
    assert_eq!(a_campaigns.rows.len(), 2);
    assert!(a_campaigns.rows.iter().all(|row| row.company == "the"));
    assert_eq!(
        sending::campaigns(world.multi.handle(), Default::default())
            .await?
            .rows
            .len(),
        4
    );
    assert!(sending::campaign(&world.a, &b.campaign).await.is_err());
    assert!(sending::row(world.a.handle(), &b.campaign).await.is_err());
    assert_eq!(
        sending::campaign(&world.multi, &b.campaign)
            .await?
            .row
            .company,
        "south"
    );
    assert_eq!(sending::campaign(&world.a, &a.campaign).await?.brought, 1);
    assert_eq!(sending::campaign(&world.b, &b.campaign).await?.brought, 1);

    let b_row = sending::row(world.b.handle(), &b.campaign).await?;
    assert!(
        sending::update(
            &world.a,
            Change {
                id: b.campaign.clone(),
                version: b_row.version,
                title: Some("Stolen".into()),
                subject: None,
                body: None,
                cost: None,
            }
        )
        .await
        .is_err()
    );
    assert!(
        sending::add_recipients(
            &world.a,
            Adding {
                id: b.campaign.clone(),
                kind: None,
                city: None,
                addresses: Some("stolen@example.com".into()),
                list: None,
                segment: None,
            }
        )
        .await
        .is_err()
    );
    assert!(
        mailing::update_list(
            world.a.handle(),
            xlarge_module_campaigns::model::ListChange {
                id: b.list.clone(),
                version: 2,
                name: Some("Stolen".into()),
                description: None,
            }
        )
        .await
        .is_err()
    );
    assert!(
        mailing::create_segment(
            world.a.handle(),
            NewSegment {
                name: "Crossed".into(),
                list: Some(b.list.clone()),
                kind: None,
                city: None,
                query: None,
            }
        )
        .await
        .is_err()
    );
    assert_eq!(mailing::lists(world.a.handle(), None).await?.len(), 1);
    assert_eq!(mailing::lists(world.multi.handle(), None).await?.len(), 2);
    assert!(sms::campaign(world.a.handle(), &b.sms).await.is_err());
    assert!(
        sms::send(
            &world.a,
            SmsAt {
                id: b.sms.clone(),
                version: 2
            }
        )
        .await
        .is_err()
    );
    assert_eq!(sms::campaigns(world.a.handle()).await?.len(), 1);
    assert_eq!(sms::campaigns(world.multi.handle()).await?.len(), 2);

    let a_consents = sending::consents(world.a.handle(), Default::default()).await?;
    assert_eq!(a_consents.rows.len(), 2);
    assert!(a_consents.rows.iter().all(|row| row.company == "the"));
    let b_consents = sending::consents(world.b.handle(), Default::default()).await?;
    assert_eq!(b_consents.rows.len(), 1);
    assert_eq!(b_consents.rows[0].how, "B campaign");
    assert_eq!(
        sending::consents(world.multi.handle(), Default::default())
            .await?
            .rows
            .len(),
        3
    );

    let mut mail = world
        .handle
        .conn()
        .query("SELECT VALUE body FROM mail WHERE about = $about ORDER BY id LIMIT 1")
        .bind(("about", format!("campaign:south:{}", b.campaign)))
        .await
        .map_err(AppError::from)?;
    let bodies: Vec<String> = mail.take(0).map_err(AppError::from)?;
    let token = token_in(&bodies[0]);
    let link = identity::digest_of("https://example.com/b");
    assert!(!sending::opened(world.a.handle(), &token).await?);
    assert!(
        sending::clicked(world.a.handle(), &token, &link)
            .await?
            .is_none()
    );
    assert!(!sending::withdraw_by_token(world.a.handle(), &token, "2026-11-20").await?);
    assert!(sending::opened(world.multi.handle(), &token).await?);
    assert_eq!(
        sending::clicked(world.multi.handle(), &token, &link)
            .await?
            .as_deref(),
        Some("https://example.com/b")
    );
    assert!(sending::withdraw_by_token(world.multi.handle(), &token, "2026-11-20").await?);
    let b_consent = sending::consents(world.b.handle(), Default::default()).await?;
    assert_eq!(
        b_consent.rows[0].withdrawn_on.as_deref(),
        Some("2026-11-20")
    );
    let a_consent = sending::consents(world.a.handle(), Default::default()).await?;
    assert!(a_consent.rows.iter().all(|row| row.withdrawn_on.is_none()));

    let reading = world.a.handle().company_read();
    let mut hidden = reading
        .conn()
        .query("SELECT VALUE address FROM campaign_recipient")
        .await
        .map_err(AppError::from)?;
    let hidden: Vec<String> = hidden.take(0).map_err(AppError::from)?;
    assert!(
        hidden.is_empty(),
        "recipient addresses stay at PERMISSIONS NONE"
    );
    for table in PERSONAL_TABLES {
        let mut denied = reading
            .conn()
            .query(format!("SELECT * FROM {table}"))
            .await
            .map_err(AppError::from)?;
        let rows: Vec<serde_json::Value> = denied.take(0).map_err(AppError::from)?;
        assert!(rows.is_empty(), "a raw record session reads no {table}");
        let field = if matches!(*table, "sms_campaign_recipient" | "iys_evidence") {
            "phone"
        } else {
            "address"
        };
        let alert =
            xlarge_platform::surql::reaches_no_secret(&format!("SELECT {field} FROM {table}"));
        assert!(alert.is_err(), "an alert rule reads no {table}");
    }
    for table in TABLES {
        if PERSONAL_TABLES.contains(table) {
            continue;
        }
        let mut response = reading
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) FROM {table}"
            ))
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert!(!companies.is_empty(), "{table}");
        assert!(companies.iter().all(|company| company == "the"), "{table}");
    }
    reading
        .conn()
        .query("UPDATE type::record('campaign', $id) SET title = 'Stolen', version = version + 1")
        .bind(("id", b.campaign.clone()))
        .await
        .ok();
    reading
        .conn()
        .query("DELETE type::record('campaign', $id)")
        .bind(("id", b.campaign.clone()))
        .await
        .ok();
    let mut raw_create = reading
        .conn()
        .query(
            "CREATE campaign_recipient SET company = company:south,
                 campaign = type::record('campaign', $campaign), address = 'stolen@example.com'",
        )
        .bind(("campaign", a.campaign.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let created: Vec<serde_json::Value> = raw_create.take(0).map_err(AppError::from)?;
    assert!(created.is_empty());
    assert_eq!(
        sending::row(world.b.handle(), &b.campaign).await?.subject,
        "Subject"
    );
    Ok(())
}

#[tokio::test]
async fn old_campaign_rows_migrate_to_the_first_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT IF EXISTS campaign_has_a_finite_purpose ON TABLE campaign;
             REMOVE EVENT IF EXISTS sms_campaign_has_a_finite_purpose ON TABLE sms_campaign;
             REMOVE FIELD IF EXISTS company ON campaign;
             REMOVE FIELD IF EXISTS company ON campaign_recipient;
             REMOVE FIELD IF EXISTS company ON campaign_day;
             REMOVE FIELD IF EXISTS company ON contact_consent;
             REMOVE FIELD IF EXISTS company ON campaign_return;
             REMOVE FIELD IF EXISTS company ON campaigns_settings;
             REMOVE FIELD IF EXISTS company ON campaign_trial;
             REMOVE FIELD IF EXISTS company ON mailing_list;
             REMOVE FIELD IF EXISTS company ON mailing_list_member;
             REMOVE FIELD IF EXISTS company ON mailing_segment;
             REMOVE FIELD IF EXISTS company ON campaign_link;
             REMOVE FIELD IF EXISTS company ON campaign_bounce;
             REMOVE FIELD IF EXISTS company ON address_bounce;
             REMOVE FIELD IF EXISTS company ON sms_campaign;
             REMOVE FIELD IF EXISTS company ON sms_campaign_recipient;
             REMOVE FIELD IF EXISTS company ON iys_evidence;
             CREATE campaign:old SET title = 'Old', subject = 'Old', body = 'Old',
                 created_by = type::record('app_user', $by);
             CREATE campaign_recipient:old SET campaign = campaign:old, address = 'old@example.com';
             CREATE campaign_day:old SET queued = 1;
             CREATE contact_consent:old SET address = 'old@example.com', given_on = '2026-11-01', how = 'Old';
             CREATE campaign_return:old SET campaign = campaign:old, kind = 'lead', ref = 'old';
             CREATE campaigns_settings:the SET sending_on = false;
             CREATE campaign_trial:old SET campaign = campaign:old, subject_b = 'Other', sample = 2, wait_hours = 1;
             CREATE mailing_list:old SET name = 'Old';
             CREATE mailing_list_member:old SET list = mailing_list:old, address = 'old@example.com';
             CREATE mailing_segment:old SET name = 'Old', list = mailing_list:old;
             CREATE campaign_link:old SET campaign = campaign:old,
                 digest = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', url = 'https://example.com';
             CREATE campaign_bounce:old SET campaign = campaign:old, address = 'old@example.com', kind = 'soft';
             CREATE address_bounce:old SET address = 'old@example.com', last_on = '2026-11-20';
             CREATE sms_campaign:old SET title = 'Old', body = 'Old';
             CREATE sms_campaign_recipient:old SET campaign = sms_campaign:old, phone = '+905550000000';
             CREATE iys_evidence:old SET phone = '+905550000000',
                 phone_hash = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                 registry_ref = 'OLD-1', status = 'refused', checked_at = time::now();
             UPDATE _schema_version:campaigns SET fingerprint = NONE;",
        )
        .bind(("by", world.user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_campaigns::migrate(&world.handle).await?;
    for table in TABLES {
        let mut response = world
            .handle
            .conn()
            .query(format!("SELECT VALUE record::id(company) FROM {table}"))
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert_eq!(companies, vec!["the"], "{table}");
    }
    assert_eq!(sending::row(world.a.handle(), "old").await?.company, "the");
    assert!(sending::row(world.b.handle(), "old").await.is_err());
    assert_eq!(
        sms::campaign(world.a.handle(), "old").await?.row.company,
        "the"
    );
    let mut migrated = world
        .handle
        .conn()
        .query("SELECT VALUE address_hash FROM contact_consent:old")
        .await
        .map_err(AppError::from)?;
    let hashes: Vec<String> = migrated.take(0).map_err(AppError::from)?;
    assert_eq!(
        hashes,
        vec![xlarge_platform::identity::digest_of("old@example.com")]
    );
    Ok(())
}
