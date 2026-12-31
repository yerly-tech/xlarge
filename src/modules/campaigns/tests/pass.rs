//! One sending pass is 500 recipients. A campaign with more still waiting
//! stays `sending` until a later pass has nobody left.

use xlarge_module_campaigns::model::{Adding, NewCampaign, Scheduling, SettingsChange};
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

#[tokio::test]
async fn a_campaign_past_five_hundred_stays_sending_until_nobody_is_waiting() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-15T10:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let olga = owner(&db, &handle).await?;
    let made = sending::create(
        &olga,
        NewCampaign {
            title: "Autumn".into(),
            subject: "Our new prices".into(),
            body: "Dear customer, our new prices.".into(),
            cost: None,
            purpose: "Customer campaign".into(),
            retention_until: "2027-01-01T00:00".into(),
        },
    )
    .await?;
    let addresses = (1..=501)
        .map(|n| format!("p{n}@example.com"))
        .collect::<Vec<_>>()
        .join("\n");
    let added = sending::add_recipients(
        &olga,
        Adding {
            id: made.row.id.clone(),
            kind: None,
            city: None,
            addresses: Some(addresses),
            list: None,
            segment: None,
        },
    )
    .await?;
    sending::schedule(
        &olga,
        Scheduling {
            id: made.row.id.clone(),
            version: added.row.version,
            send_at: "2026-10-15T09:00".into(),
        },
    )
    .await?;
    sending::set_settings(
        &olga,
        SettingsChange {
            id: None,
            version: 0,
            sending_on: true,
        },
    )
    .await?;
    sending::send_due(&olga, Limits::default(), 25).await?;
    let mid = sending::campaign(&olga, &made.row.id).await?;
    assert_eq!(mid.row.state, "sending");
    assert_eq!(mid.waiting, 1);
    sending::send_due(&olga, Limits::default(), 25).await?;
    let done = sending::campaign(&olga, &made.row.id).await?;
    assert_eq!(done.row.state, "sent");
    assert_eq!(done.waiting, 0);
    Ok(())
}

/// An open past the 2000 rows the screen lists is still an open. The count
/// is the table's, not that page's.
#[tokio::test]
async fn an_open_past_the_listed_recipients_is_still_counted() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let olga = owner(&db, &handle).await?;
    let made = sending::create(
        &olga,
        NewCampaign {
            title: "Autumn".into(),
            subject: "Our new prices".into(),
            body: "Dear customer, our new prices.".into(),
            cost: None,
            purpose: "Customer campaign".into(),
            retention_until: crate::a_day_to_come(),
        },
    )
    .await?;
    let addresses = (0..=2000)
        .map(|n| format!("n{n:04}@example.com"))
        .collect::<Vec<_>>()
        .join("\n");
    sending::add_recipients(
        &olga,
        Adding {
            id: made.row.id.clone(),
            kind: None,
            city: None,
            addresses: Some(addresses),
            list: None,
            segment: None,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "UPDATE campaign_recipient SET opened_at = time::now(), clicked_at = time::now()
             WHERE address = 'n2000@example.com'",
        )
        .await?;
    let shown = sending::campaign(&olga, &made.row.id).await?;
    assert_eq!(shown.waiting, 2001);
    assert_eq!(shown.opened, 1);
    assert_eq!(shown.clicked, 1);
    Ok(())
}

/// The consent screen stops at 2000 and says there is no next page. The
/// address after that has to be readable.
#[tokio::test]
async fn a_consent_past_two_thousand_is_on_the_next_page() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    handle
        .conn()
        .query(
            "FOR $n IN 0..=2000 {
                 CREATE contact_consent SET
                     address = string::concat('c', <string> $n, '@example.com'),
                     given_on = '2026-10-01',
                     how = 'Ticked on the order form';
             };",
        )
        .await?;
    let first =
        sending::consents(&handle, xlarge_module_campaigns::model::Filter::default()).await?;
    assert_eq!(first.rows.len(), 2000);
    let cursor = first
        .next_cursor
        .clone()
        .expect("the consent after two thousand is on the next page");
    let second = sending::consents(
        &handle,
        xlarge_module_campaigns::model::Filter {
            cursor: Some(cursor),
            ..xlarge_module_campaigns::model::Filter::default()
        },
    )
    .await?;
    assert_eq!(second.rows.len(), 1);
    assert!(second.next_cursor.is_none());
    let seen: std::collections::BTreeSet<_> = first
        .rows
        .iter()
        .filter_map(|row| row.address.clone())
        .collect();
    let last = second.rows[0].address.clone().expect("an address");
    assert!(!seen.contains(&last));
    Ok(())
}
