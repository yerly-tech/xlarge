//! A website lead is offered by place, then a person may name the reseller,
//! and the reseller accepts or declines it (spec 178).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};

use serde_json::json;
use xlarge_module_dealers::leads::{LeadBook, WebsiteLead};
use xlarge_module_dealers::model::NewDealer;
use xlarge_module_dealers::places::{PartnerPlace, PlaceBook};
use xlarge_module_dealers::{assign, cards, leads, places};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    owner: Ctx,
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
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
    xlarge_module_dealers::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    xlarge_platform::entitlement::grant(&db, "acme", "crm", None, None).await?;
    let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    install();
    Ok(World { handle, owner })
}

async fn reseller(
    world: &World,
    country: &str,
    city: &str,
    province: &str,
    tier: &str,
) -> Result<String> {
    let partner = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({
            "name": format!("Reseller {country} {city} {tier}"),
            "kind": "customer",
            "country": country,
            "city": city,
            "province": province,
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    Ok(cards::mark(
        &world.owner,
        NewDealer {
            partner,
            tier: Some(tier.into()),
            territory: None,
            credit_limit: None,
            note: None,
            listed: false,
        },
    )
    .await?
    .id)
}

fn fresh() -> String {
    let id = xlarge_platform::ids::new_id();
    open(&id, "A website ask");
    id
}

fn offer<'a>(
    world: &'a World,
    lead: &'a str,
    country: &'a str,
    city: &'a str,
    province: &'a str,
) -> impl Future<Output = Result<xlarge_module_dealers::model::Assignment>> + 'a {
    assign::by_place(
        &world.owner,
        lead,
        Some(country.into()),
        Some(city.into()),
        Some(province.into()),
    )
}

static LEADS: Mutex<BTreeMap<String, (bool, String)>> = Mutex::new(BTreeMap::new());

struct Book;

impl LeadBook for Book {
    fn read<'a>(
        &'a self,
        handle: &'a Handle,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<WebsiteLead>>> + Send + 'a>> {
        let _ = handle;
        let id = id.to_string();
        Box::pin(async move {
            let map = LEADS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Ok(map.get(&id).map(|(open, title)| WebsiteLead {
                id: id.clone(),
                open: *open,
                title: title.clone(),
            }))
        })
    }

    fn open_among<'a>(
        &'a self,
        handle: &'a Handle,
        ids: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>>> + Send + 'a>> {
        let _ = handle;
        let ids = ids.to_vec();
        Box::pin(async move {
            let map = LEADS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Ok(ids
                .into_iter()
                .filter(|id| map.get(id).is_some_and(|(open, _)| *open))
                .collect())
        })
    }
}

impl PlaceBook for Book {
    fn of<'a>(
        &'a self,
        handle: &'a Handle,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<PartnerPlace>>> + Send + 'a>> {
        Box::pin(async move {
            match xlarge_module_partners::actions::get(handle, id).await {
                Ok(partner) => Ok(Some(PartnerPlace {
                    country: partner.country.unwrap_or_default(),
                    city: partner.city.unwrap_or_default(),
                    province: partner.province.unwrap_or_default(),
                })),
                Err(err) if err.code == "partners.not_found" => Ok(None),
                Err(err) => Err(err),
            }
        })
    }
}

fn install() {
    static BOOK: Book = Book;
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        leads::wire(&BOOK);
        places::wire(&BOOK);
    });
}

fn open(id: &str, title: &str) {
    LEADS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(id.to_string(), (true, title.to_string()));
}

fn shut(id: &str) {
    if let Some(row) = LEADS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_mut(id)
    {
        row.0 = false;
    }
}

fn spot(
    id: &str,
    country: &str,
    city: &str,
    province: &str,
    level: i64,
    load: i64,
) -> assign::Spot {
    assign::Spot {
        id: id.into(),
        country: country.into(),
        city: city.into(),
        province: province.into(),
        level,
        load,
    }
}

fn place(country: &str, city: &str, province: &str) -> assign::Place {
    assign::Place {
        country: country.into(),
        city: city.into(),
        province: province.into(),
    }
}

#[test]
fn place_ranks_country_then_city_or_province_then_level_then_load() {
    let spots = [
        spot("a", "TR", "Ankara", "", 4, 0),
        spot("b", "TR", "İzmir", "Ege", 1, 5),
        spot("c", "DE", "Berlin", "", 4, 0),
        spot("d", "TR", "Izmir", "", 1, 0),
        spot("e", "TR", "Bursa", "", 2, 1),
        spot("f", "TR", "Bursa", "", 2, 1),
    ];
    let city = place("tr", "izmir", "");
    assert_eq!(assign::choose(&city, &spots, &[]).as_deref(), Some("d"));
    let province = place("TR", "", "ege");
    assert_eq!(assign::choose(&province, &spots, &[]).as_deref(), Some("b"));
    let declined = vec!["d".into()];
    assert_eq!(
        assign::choose(&city, &spots, &declined).as_deref(),
        Some("b")
    );
    assert_eq!(
        assign::choose(&place("TR", "", ""), &spots, &[]).as_deref(),
        Some("a")
    );
    assert_eq!(
        assign::choose(&place("de", "x", ""), &spots, &[]).as_deref(),
        Some("c")
    );
    assert_eq!(assign::choose(&place("FR", "", ""), &spots, &[]), None);
    assert_eq!(assign::choose(&place("TUR", "", ""), &spots, &[]), None);
    // Same city, tier and load: the smaller id.
    assert_eq!(
        assign::choose(&place("TR", "Bursa", ""), &spots, &[]).as_deref(),
        Some("e")
    );
    assert_eq!(assign::level_of("platinum"), 4);
    assert_eq!(assign::level_of("no-such-tier"), 1);
}

#[tokio::test]
async fn a_lead_is_offered_by_country_then_city_then_level_and_load() -> Result<()> {
    let world = ready().await?;
    let izmir = reseller(&world, "TR", "İzmir", "Ege", "standard").await?;
    let ankara = reseller(&world, "TR", "Ankara", "Ankara", "platinum").await?;
    let berlin = reseller(&world, "DE", "Berlin", "Berlin", "platinum").await?;
    let lead = fresh();
    let first = offer(&world, &lead, "tr", "izmir", "").await?;
    assert_eq!(
        first.dealer, izmir,
        "the city beats a higher tier elsewhere"
    );
    assert_eq!(first.how, "place");
    assert_eq!(first.state, "offered");
    assert_eq!(first.version, 1);
    let again = offer(&world, &lead, "tr", "izmir", "").await?;
    assert_eq!(again.version, 1, "an open offer is left as it stands");
    assert_ne!(first.dealer, berlin);
    assert_ne!(first.dealer, ankara);

    let second = fresh();
    let to_ankara = offer(&world, &second, "TR", "", "ankara").await?;
    assert_eq!(to_ankara.dealer, ankara, "the province names its reseller");

    let third = fresh();
    let by_level = offer(&world, &third, "TR", "", "").await?;
    assert_eq!(
        by_level.dealer, ankara,
        "with no city, the higher tier wins"
    );

    shut(&lead);
    shut(&second);
    shut(&third);
    let lighter = reseller(&world, "TR", "Izmir", "Ege", "standard").await?;
    let kept = fresh();
    assert_eq!(offer(&world, &kept, "TR", "İzmir", "").await?.dealer, izmir);
    shut(&kept);
    let back = fresh();
    assert_eq!(
        offer(&world, &back, "TR", "izmir", "").await?.dealer,
        izmir,
        "a lead that is no longer open does not add to the load"
    );
    let busy = fresh();
    assert_eq!(
        offer(&world, &busy, "TR", "izmir", "").await?.dealer,
        lighter,
        "the reseller with fewer open leads is offered the next one"
    );
    Ok(())
}

/// Two first offers of a lead that has no row yet, and both have seen that
/// before either writes. One creates it. The other is `dealers.stale`, not
/// a database error and not a second row.
#[tokio::test]
async fn two_first_offers_of_one_lead_leave_one_row() -> Result<()> {
    let world = ready().await?;
    let _dealer = reseller(&world, "TR", "İzmir", "Ege", "gold").await?;
    let lead = fresh();
    assign::overlap_for_test(Some(&lead));
    let (left, right) = tokio::join!(
        offer(&world, &lead, "TR", "Izmir", ""),
        offer(&world, &lead, "TR", "Izmir", ""),
    );
    assign::overlap_for_test(None);
    let mut won = 0;
    for result in [left, right] {
        match result {
            Ok(row) => {
                won += 1;
                assert_eq!(row.id, lead);
                assert_eq!(row.state, "offered");
            }
            Err(err) => assert_eq!(code(&err), "dealers.stale", "{err:?}"),
        }
    }
    assert_eq!(won, 1, "one offer creates the row");
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE version FROM dealer_lead")
        .await?;
    let versions: Vec<i64> = response.take(0)?;
    assert_eq!(versions, [1], "one row is left, as it was created");
    Ok(())
}

#[tokio::test]
async fn a_reseller_answers_and_a_person_can_name_another() -> Result<()> {
    let world = ready().await?;
    let first = reseller(&world, "TR", "İzmir", "Ege", "standard").await?;
    let second = reseller(&world, "TR", "İzmir", "Ege", "standard").await?;
    let foreign = reseller(&world, "DE", "Berlin", "Berlin", "gold").await?;
    let lead = fresh();
    let offered = offer(&world, &lead, "TR", "Izmir", "").await?;
    assert_eq!(offered.dealer, first);
    let moved = assign::answer(&world.owner, &first, &lead, offered.version, false).await?;
    assert_eq!(moved.dealer, second);
    assert_eq!(moved.state, "offered");
    assert_eq!(moved.how, "place");
    let nobody = assign::answer(&world.owner, &second, &lead, moved.version, false).await?;
    assert_eq!(nobody.state, "declined");
    assert_eq!(nobody.dealer, second);
    let refused = offer(&world, &lead, "TR", "Izmir", "").await;
    assert_eq!(
        code(&refused.expect_err("nobody left")),
        "dealers.no_reseller"
    );

    let named = fresh();
    let auto = offer(&world, &named, "TR", "Izmir", "").await?;
    assert_eq!(auto.dealer, first);
    let accepted = assign::answer(&world.owner, &first, &named, auto.version, true).await?;
    assert_eq!(accepted.state, "accepted");
    let again = offer(&world, &named, "TR", "Izmir", "").await?;
    assert_eq!(again.dealer, first, "an accepted offer stays");
    let over = assign::manual(
        &world.owner,
        &named,
        &second,
        Some("TR".into()),
        Some("İzmir".into()),
        None,
    )
    .await?;
    assert_eq!(over.dealer, second);
    assert_eq!(over.how, "manual");
    assert_eq!(over.state, "offered");
    let stayed = offer(&world, &named, "TR", "Izmir", "").await?;
    assert_eq!(
        stayed.dealer, second,
        "place does not take a named offer back"
    );
    assert_eq!(stayed.version, over.version);

    let stolen = assign::answer(&world.owner, &foreign, &named, stayed.version, true).await;
    assert_eq!(code(&stolen.expect_err("not theirs")), "dealers.not_yours");
    let taken = assign::answer(&world.owner, &second, &named, stayed.version, true).await?;
    let late = assign::answer(&world.owner, &second, &named, taken.version, false).await;
    assert_eq!(
        code(&late.expect_err("already accepted")),
        "dealers.lead_answered"
    );

    let stale_lead = fresh();
    let shown = offer(&world, &stale_lead, "TR", "Izmir", "").await?;
    let stale = assign::answer(&world.owner, &shown.dealer, &stale_lead, 99, true).await;
    assert_eq!(code(&stale.expect_err("old version")), "dealers.stale");

    let listed = assign::offers(&world.owner, &second).await?;
    assert!(
        listed
            .iter()
            .any(|one| one.id == named && one.state == "accepted")
    );
    let page = assign::portal_page("en", "session-token", &listed);
    assert!(page.contains("Accepted"));
    assert!(page.contains("A website ask"));
    assert!(
        !page.contains("value=\"accept\""),
        "an accepted offer has no answer buttons"
    );
    let empty = assign::portal_page("tr", "tok", &[]);
    assert!(empty.contains("Bekleyen bir şey yok."));
    assert!(empty.contains("lang=\"tr\""));
    let german = assign::portal_page("de", "tok", &[]);
    assert!(german.contains("Nichts wartet."));
    Ok(())
}

#[tokio::test]
async fn a_closed_lead_and_a_bad_place_are_refused() -> Result<()> {
    let world = ready().await?;
    let _ = reseller(&world, "TR", "İzmir", "Ege", "standard").await?;
    let missing = xlarge_platform::ids::new_id();
    let closed = assign::by_place(&world.owner, &missing, Some("TR".into()), None, None).await;
    assert_eq!(code(&closed.expect_err("no lead")), "dealers.no_lead");

    let lead = fresh();
    shut(&lead);
    let shut_lead = offer(&world, &lead, "TR", "Izmir", "").await;
    assert_eq!(code(&shut_lead.expect_err("closed")), "dealers.no_lead");

    let bad = fresh();
    let country = assign::by_place(&world.owner, &bad, Some("TUR".into()), None, None)
        .await
        .expect_err("three letters");
    assert_eq!(code(&country), "dealers.bad_place");
    assert_eq!(country.field.as_deref(), Some("country"));

    let long = fresh();
    let city = "x".repeat(81);
    let too_long = assign::by_place(&world.owner, &long, Some("TR".into()), Some(city), None).await;
    assert_eq!(code(&too_long.expect_err("long city")), "dealers.too_long");

    let open_lead = fresh();
    let stranger = assign::manual(
        &world.owner,
        &open_lead,
        &xlarge_platform::ids::new_id(),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(code(&stranger.expect_err("no dealer")), "dealers.not_found");

    let shown = assign::Offer {
        id: "lead1".into(),
        title: "A <b>lead".into(),
        state: "offered".into(),
        version: 3,
    };
    let page = assign::portal_page("en", "tok&en", &[shown]);
    assert!(page.contains("Accept"));
    assert!(page.contains("Decline"));
    assert!(page.contains("A &lt;b&gt;lead"));
    assert!(page.contains("tok&amp;en"));
    assert!(page.contains("value=\"3\""));
    assert!(!page.contains("<b>lead"));
    Ok(())
}
