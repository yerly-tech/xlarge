//! Company data (spec 192): a partner is filled from the registry through the
//! port, by its tax number, e-mail domain or name. A miss and a refusal are
//! different answers and neither changes the card.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use xlarge_module_partners::company_data::{self, Asked, Found};
use xlarge_module_partners::model::{Kind, NewPartner, PartnerEdit};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// Look-ups of the empty-wallet probe. A fill that cannot pay must not ask.
static EMPTY_LOOKUPS: AtomicUsize = AtomicUsize::new(0);

/// The partner a lookup bumps, so the fill's later write is stale.
static STALE_PROBE: Mutex<Option<Probe>> = Mutex::new(None);

#[derive(Clone)]
struct Probe {
    handle: Handle,
    id: String,
}

struct Fake;

static FAKE: Fake = Fake;

impl company_data::Lookup for Fake {
    fn lookup<'a>(
        &'a self,
        asked: &'a Asked,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Found>>> + Send + 'a>> {
        Box::pin(async move {
            // turkish-on-purpose: registry addresses and cities must retain their original spelling.
            match asked {
                Asked::TaxNumber(number) if number == "0010000009" => Ok(Some(Found {
                    name: "Acme Kimya".into(),
                    tax_number: Some("0010000009".into()),
                    address: Some("Atatürk Bulvarı 1".into()),
                    city: Some("Ankara".into()),
                    country: Some("TR".into()),
                })),
                Asked::Domain(domain) if domain == "acme.example" => Ok(Some(Found {
                    name: "Acme Example".into(),
                    tax_number: Some("0010000009".into()),
                    address: Some("Example Street 2".into()),
                    city: Some("İzmir".into()),
                    country: Some("TR".into()),
                })),
                Asked::Name(name) if name.contains("Refuse") => {
                    Err(AppError::new("partners.company_data_refused"))
                }
                Asked::Name(name) if name == "Probe Empty Wallet" => {
                    EMPTY_LOOKUPS.fetch_add(1, Ordering::SeqCst);
                    Ok(Some(Found {
                        name: "Probe Empty Wallet Ltd".into(),
                        ..Found::default()
                    }))
                }
                Asked::Name(name) if name == "Stale Probe" => {
                    let probe = STALE_PROBE.lock().expect("probe").clone();
                    if let Some(probe) = probe {
                        let current =
                            xlarge_module_partners::actions::get(&probe.handle, &probe.id).await?;
                        xlarge_module_partners::actions::update(
                            &probe.handle,
                            &probe.id,
                            PartnerEdit {
                                version: current.version,
                                city: Some(Some("Bumped".into())),
                                ..PartnerEdit::default()
                            },
                        )
                        .await?;
                    }
                    Ok(Some(Found {
                        name: "Should Not Land".into(),
                        ..Found::default()
                    }))
                }
                _ => Ok(None),
            }
        })
    }
}

static WIRED: LazyLock<()> = LazyLock::new(|| company_data::wire(&FAKE));

fn partner(name: &str) -> NewPartner {
    NewPartner {
        name: name.into(),
        kind: Kind::Customer,
        ..NewPartner::default()
    }
}

#[tokio::test]
async fn a_tax_number_fills_the_name_tax_number_and_address() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = crate::rules::ready().await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let before = xlarge_module_partners::actions::create(
        &handle,
        NewPartner {
            tax_number: Some("0010000009".into()),
            ..partner("A company nobody named")
        },
    )
    .await?;
    xlarge_platform::identity::set_company_partner(&handle, "the", &before.id).await?;
    let filled = company_data::fill(&handle, &before.id, before.version).await?;
    assert_eq!(filled.name, "Acme Kimya");
    let card = xlarge_module_partners::actions::get(&handle, &before.id).await?;
    assert_eq!(card.name, filled.name);
    assert_eq!(filled.tax_number.as_deref(), Some("0010000009"));
    // turkish-on-purpose: compare the returned street spelling with the registry.
    assert_eq!(filled.address.as_deref(), Some("Atatürk Bulvarı 1"));
    assert_eq!(filled.city.as_deref(), Some("Ankara"));
    assert_eq!(filled.country.as_deref(), Some("TR"));
    Ok(())
}

#[tokio::test]
async fn an_e_mail_domain_is_asked_when_there_is_no_tax_number() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = crate::rules::ready().await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let before = xlarge_module_partners::actions::create(
        &handle,
        NewPartner {
            email: Some("buyer@acme.example".into()),
            ..partner("A company with a domain")
        },
    )
    .await?;
    let filled = company_data::fill(&handle, &before.id, before.version).await?;
    assert_eq!(filled.name, "Acme Example");
    // turkish-on-purpose: the registry city's dotted capital I must survive.
    assert_eq!(filled.city.as_deref(), Some("İzmir"));
    Ok(())
}

#[tokio::test]
async fn a_miss_changes_nothing() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = crate::rules::ready().await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let before = xlarge_module_partners::actions::create(&handle, partner("Nowhere Ltd")).await?;
    let refused = company_data::fill(&handle, &before.id, before.version).await;
    assert_eq!(
        refused.expect_err("a miss").code,
        "partners.company_not_found"
    );
    let again = xlarge_module_partners::actions::get(&handle, &before.id).await?;
    assert_eq!(again.name, before.name);
    assert_eq!(again.version, before.version);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&handle).await?.left,
        100
    );
    Ok(())
}

#[tokio::test]
async fn a_refusal_is_not_a_miss_and_changes_nothing() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = crate::rules::ready().await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let before = xlarge_module_partners::actions::create(&handle, partner("Refuse Ltd")).await?;
    let refused = company_data::fill(&handle, &before.id, before.version).await;
    assert_eq!(
        refused.expect_err("a refusal").code,
        "partners.company_data_refused"
    );
    let again = xlarge_module_partners::actions::get(&handle, &before.id).await?;
    assert_eq!(again.name, before.name);
    assert_eq!(again.version, before.version);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&handle).await?.left,
        100
    );
    Ok(())
}

/// An empty wallet is refused before the registry is asked. The partner stays
/// as it was, and the probe's look-up count does not move.
#[tokio::test]
async fn an_empty_wallet_is_refused_before_the_registry_is_asked() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = crate::rules::ready().await?;
    let before =
        xlarge_module_partners::actions::create(&handle, partner("Probe Empty Wallet")).await?;
    let seen = EMPTY_LOOKUPS.load(Ordering::SeqCst);
    let refused = company_data::fill(&handle, &before.id, before.version).await;
    assert_eq!(refused.expect_err("empty").code, "partners.credits_empty");
    assert_eq!(EMPTY_LOOKUPS.load(Ordering::SeqCst), seen);
    let again = xlarge_module_partners::actions::get(&handle, &before.id).await?;
    assert_eq!(again.name, before.name);
    assert_eq!(again.version, before.version);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&handle).await?.left,
        0
    );
    Ok(())
}

/// The version moved while the registry was answering. The charge is given
/// back, and the registry's name is not written.
#[tokio::test]
async fn a_stale_write_after_a_charge_returns_the_credits() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = crate::rules::ready().await?;
    xlarge_module_partners::credits::top_up(&handle, 100, None, None).await?;
    let before = xlarge_module_partners::actions::create(&handle, partner("Stale Probe")).await?;
    *STALE_PROBE.lock().expect("probe") = Some(Probe {
        handle: handle.clone(),
        id: before.id.clone(),
    });
    let refused = company_data::fill(&handle, &before.id, before.version).await;
    *STALE_PROBE.lock().expect("probe") = None;
    assert_eq!(refused.expect_err("stale").code, "partners.stale");
    let again = xlarge_module_partners::actions::get(&handle, &before.id).await?;
    assert_eq!(again.name, before.name);
    assert_eq!(
        xlarge_module_partners::credits::wallet(&handle).await?.left,
        100
    );
    let kinds: Vec<String> = xlarge_module_partners::credits::entries(&handle)
        .await?
        .into_iter()
        .map(|entry| entry.kind)
        .collect();
    assert!(kinds.iter().any(|kind| kind == "refund"));
    Ok(())
}

#[test]
fn an_e_mail_domain_is_the_part_after_the_at() {
    assert_eq!(
        company_data::domain_of("buyer@acme.example"),
        Some("acme.example".into())
    );
    assert_eq!(company_data::domain_of("not an address"), None);
    assert_eq!(company_data::domain_of("buyer@localhost"), None);
}
