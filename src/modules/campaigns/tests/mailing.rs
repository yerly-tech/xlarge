//! Mailing lists, saved segments, opens, clicks and bounces (spec 178, B43).
//! A list and a segment choose only contacts whose consent stands; an open and
//! a click count once a recipient; a hard bounce marks the address and a soft
//! one counts.

use xlarge_module_campaigns::mailing;
use xlarge_module_campaigns::model::{
    Adding, Consenting, ListAdding, NewCampaign, NewList, NewSegment, Scheduling, SettingsChange,
};
use xlarge_module_campaigns::sending;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::outgoing::Limits;

async fn workspace(db: &Db, timezone: &str) -> Result<Handle> {
    xlarge_platform::tenant::create(
        db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some(timezone.into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["campaigns", "partners", "crm"] {
        xlarge_platform::entitlement::grant(db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_crm::migrate(&handle).await?;
    xlarge_module_crm::seed(&handle).await?;
    xlarge_module_campaigns::migrate(&handle).await?;
    Ok(handle)
}

async fn owner(db: &Db, handle: &Handle) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: "olga@example.com".into(),
            name: "Olga".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, "olga@example.com", "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn consented(owner: &Ctx, addresses: &[&str]) -> Result<()> {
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

async fn ready() -> Result<(Db, Handle, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db, "UTC").await?;
    let owner = owner(&db, &handle).await?;
    consented(&owner, &["a@example.com", "b@example.com", "c@example.com"]).await?;
    Ok((db, handle, owner))
}

fn refused(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

/// A list holds what was added to it; adding it to a campaign takes only the
/// addresses whose consent stands, not one typed without consent.
#[tokio::test]
async fn a_list_and_a_segment_choose_only_the_contacts_who_agreed() -> Result<()> {
    let (_db, _handle, owner) = ready().await?;
    let list = mailing::create_list(
        owner.handle(),
        NewList {
            name: "VIP".into(),
            description: Some("The people who asked".into()),
        },
    )
    .await?;
    let with_members = mailing::add_list_members(
        owner.handle(),
        ListAdding {
            list: list.id.clone(),
            kind: None,
            city: None,
            addresses: Some("a@example.com\nb@example.com\nd@example.com".into()),
        },
    )
    .await?;
    assert_eq!(with_members.members, 3);
    let all = mailing::lists(owner.handle(), None).await?;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].members, 3);

    let campaign = sending::create(
        &owner,
        NewCampaign {
            title: "Autumn".into(),
            subject: "Subject".into(),
            body: "Dear friend.".into(),
            cost: None,
            purpose: "Customer campaign".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let added = sending::add_recipients(
        &owner,
        Adding {
            id: campaign.row.id.clone(),
            kind: None,
            city: None,
            addresses: None,
            list: Some(list.id.clone()),
            segment: None,
        },
    )
    .await?;
    let addresses: Vec<String> = added
        .recipients
        .iter()
        .filter_map(|one| one.address.clone())
        .collect();
    assert_eq!(addresses, vec!["a@example.com", "b@example.com"]);

    let segment = mailing::create_segment(
        owner.handle(),
        NewSegment {
            name: "The b's".into(),
            list: Some(list.id.clone()),
            kind: None,
            city: None,
            query: Some("b@".into()),
        },
    )
    .await?;
    let segments = mailing::segments(&owner, None).await?;
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].members, 1);

    let second = sending::create(
        &owner,
        NewCampaign {
            title: "Winter".into(),
            subject: "Subject".into(),
            body: "Dear friend.".into(),
            cost: None,
            purpose: "Customer campaign".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let from_segment = sending::add_recipients(
        &owner,
        Adding {
            id: second.row.id.clone(),
            kind: None,
            city: None,
            addresses: None,
            list: None,
            segment: Some(segment.id.clone()),
        },
    )
    .await?;
    assert_eq!(
        from_segment
            .recipients
            .iter()
            .filter_map(|one| one.address.clone())
            .collect::<Vec<_>>(),
        vec!["b@example.com"]
    );
    Ok(())
}

async fn drafted(owner: &Ctx, addresses: &str) -> Result<(String, i64)> {
    let made = sending::create(
        owner,
        NewCampaign {
            title: "Spring".into(),
            subject: "Subject".into(),
            body: "Hello <a href=\"https://example.com/offer\">offer</a>.".into(),
            cost: None,
            purpose: "Customer campaign".into(),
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
    Ok((made.row.id, added.row.version))
}

async fn body_of(handle: &Handle) -> Result<String> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE body FROM mail WHERE kind = 'campaign' ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let bodies: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(bodies.into_iter().next().unwrap_or_default())
}

fn token_in(body: &str) -> String {
    body.split("/mail/open?t=")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("an open pixel")
        .to_string()
}

fn click_in(body: &str) -> (String, String) {
    let query = body
        .split("/mail/click?")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a tracked link");
    let mut parts = query.split('&');
    let token = parts
        .next()
        .and_then(|part| part.strip_prefix("t="))
        .expect("a token");
    let digest = parts
        .next()
        .and_then(|part| part.strip_prefix("l="))
        .expect("a link digest");
    (token.to_string(), digest.to_string())
}

#[tokio::test]
async fn an_open_and_a_click_count_once_and_are_reported() -> Result<()> {
    let (_db, handle, owner) = ready().await?;
    let (id, version) = drafted(&owner, "a@example.com").await?;
    sending::schedule(
        &owner,
        Scheduling {
            id: id.clone(),
            version,
            send_at: "2026-10-15T09:00".into(),
        },
    )
    .await?;
    sending::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            sending_on: true,
        },
    )
    .await?;
    let sent = sending::send_due(&owner, Limits::default(), 25).await?;
    assert_eq!(sent.queued, 1);

    let body = body_of(&handle).await?;
    assert!(body.contains("/mail/open?t="), "{body}");
    assert!(body.contains("/mail/click?t="), "{body}");
    assert!(
        !body.contains("href=\"https://example.com/offer\""),
        "{body}"
    );
    let token = token_in(&body);
    let (click_token, digest) = click_in(&body);
    assert_eq!(click_token, token);

    assert!(sending::opened(&handle, &token).await?);
    assert!(!sending::opened(&handle, &token).await?);
    assert_eq!(
        sending::clicked(&handle, &token, &digest).await?,
        Some("https://example.com/offer".into())
    );
    assert_eq!(
        sending::clicked(&handle, &token, &digest).await?,
        Some("https://example.com/offer".into())
    );
    let shown = sending::campaign(&owner, &id).await?;
    assert_eq!(shown.opened, 1);
    assert_eq!(shown.clicked, 1);
    assert_eq!(shown.queued, 1);
    assert_eq!(shown.open_rate, Some(rust_decimal::Decimal::ONE));
    assert_eq!(shown.click_rate, Some(rust_decimal::Decimal::ONE));
    Ok(())
}

#[tokio::test]
async fn a_hard_bounce_marks_the_address_and_a_soft_one_counts() -> Result<()> {
    let (_db, handle, owner) = ready().await?;
    let (id, version) = drafted(&owner, "a@example.com\nb@example.com").await?;
    sending::schedule(
        &owner,
        Scheduling {
            id: id.clone(),
            version,
            send_at: "2026-10-15T09:00".into(),
        },
    )
    .await?;
    sending::set_settings(
        &owner,
        SettingsChange {
            id: None,
            version: 0,
            sending_on: true,
        },
    )
    .await?;
    sending::send_due(&owner, Limits::default(), 25).await?;

    assert!(
        mailing::record_bounce(
            owner.handle(),
            Some(&id),
            "a@example.com",
            true,
            Some("550 no such user"),
            "2026-10-16",
        )
        .await?
    );
    assert!(
        !mailing::record_bounce(
            owner.handle(),
            Some(&id),
            "a@example.com",
            true,
            Some("550 no such user"),
            "2026-10-16",
        )
        .await?
    );
    assert!(mailing::hard_bounced(&handle, "a@example.com").await?);
    assert!(
        mailing::record_bounce(
            owner.handle(),
            Some(&id),
            "b@example.com",
            false,
            Some("450 mailbox full"),
            "2026-10-16",
        )
        .await?
    );
    assert!(!mailing::hard_bounced(&handle, "b@example.com").await?);

    let shown = sending::campaign(&owner, &id).await?;
    assert_eq!(shown.hard_bounced, 1);
    assert_eq!(shown.soft_bounced, 1);
    assert_eq!(shown.bounced, 2);
    Ok(())
}

/// A list cannot be changed at a version somebody else already moved.
#[tokio::test]
async fn a_list_write_at_a_moved_version_is_refused() -> Result<()> {
    let (_db, _handle, owner) = ready().await?;
    let list = mailing::create_list(
        owner.handle(),
        NewList {
            name: "News".into(),
            description: None,
        },
    )
    .await?;
    refused(
        mailing::update_list(
            owner.handle(),
            xlarge_module_campaigns::model::ListChange {
                id: list.id,
                version: list.version + 1,
                name: Some("Later".into()),
                description: None,
            },
        )
        .await,
        "campaigns.stale",
    );
    Ok(())
}

#[tokio::test]
async fn segments_count_consent_given_after_local_midnight() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-12-31T21:05:00Z").expect("an instant"));
    let handle = workspace(&db, "Europe/Istanbul").await?;
    let owner = owner(&db, &handle).await?;
    sending::record_consent(
        &owner,
        Consenting {
            address: "new@example.com".into(),
            partner: None,
            given_on: "2027-01-01".into(),
            how: "Order form".into(),
        },
    )
    .await?;
    mailing::create_segment(
        owner.handle(),
        NewSegment {
            name: "New".into(),
            list: None,
            kind: None,
            city: None,
            query: Some("new@".into()),
        },
    )
    .await?;
    let segments = mailing::segments(&owner, None).await?;
    assert_eq!(segments[0].members, 1);

    // Replay the same read before midnight. The consent is still in the future.
    db.set_clock(Clock::fixed("2026-12-31T20:30:00Z").expect("an instant"));
    let earlier = mailing::segments(&owner, None).await?;
    assert_eq!(earlier[0].members, 0);
    Ok(())
}
