//! A done iyzico payment confirms the ticket or the booth (spec 188).
//!
//! The notice is the payment action. This module's after hook reads that
//! answer. Calling the engine directly would skip the hook.

use std::sync::LazyLock;

use xlarge_module_company_events::agenda;
use xlarge_module_company_events::booths;
use xlarge_module_company_events::exhibit;
use xlarge_module_company_events::model::{
    BookAsk, NewBooth, NewBoothSpot, NewEvent, NewTicketType, Registering,
};
use xlarge_module_company_events::tickets;
use xlarge_module_payment::engine::{self, Payer};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::port::Door;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::Egress;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::iyzico::fake::Fake;
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant;

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

const CALLBACK: &str = "https://pay.example.test/events/back";

struct StandIn {
    egress: Egress,
}

impl Door for StandIn {
    fn egress(&self) -> Egress {
        self.egress.clone()
    }
}

fn payer_of(buyer: xlarge_platform::iyzico::Buyer) -> Payer {
    Payer {
        id: buyer.id,
        name: buyer.name,
        surname: buyer.surname,
        email: buyer.email,
        identity_number: buyer.identity_number,
        address: buyer.address,
        city: buyer.city,
        country: buyer.country,
        zip: buyer.zip,
        ip: buyer.ip,
    }
}

async fn workspace(db: &Db) -> Result<(Handle, Ctx)> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: Some("TRY".into()),
            state: None,
        },
    )
    .await?;
    for module in [
        "company_events",
        "teams",
        "employees",
        "departments",
        "payment",
    ] {
        xlarge_platform::entitlement::grant(db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_teams::migrate(&handle).await?;
    xlarge_module_company_events::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "ada@example.com".into(),
            name: "Ada".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "ada@example.com", "a long enough password").await?;
    let owner = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((handle, owner))
}

fn meeting() -> NewEvent {
    NewEvent {
        title: "Open day".into(),
        starts_at: Some("2027-06-01T09:30".into()),
        ends_at: Some("2027-06-01T17:00".into()),
        day: None,
        place: Some("Hall".into()),
        note: None,
        audience: None,
        department: None,
        team: None,
        event_type: None,
    }
}

async fn signed(
    registry: &Registry,
    owner: &Ctx,
    fake: &Fake,
    attempt: &str,
    payment_id: &str,
) -> Result<()> {
    let header = fake.webhook_header("CHECKOUT_FORM_AUTH", payment_id, attempt, "SUCCESS");
    registry
        .call(
            owner,
            "payment.iyzico_webhook",
            serde_json::json!({
                "signature": header,
                "eventType": "CHECKOUT_FORM_AUTH",
                "paymentId": payment_id,
                "token": fake.token_for(attempt),
                "conversationId": attempt,
                "status": "SUCCESS",
            }),
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_done_iyzico_payment_confirms_the_ticket_and_the_booth() -> Result<()> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let fake = Fake::new("acme-key", "acme-secret")?;
    let door: &'static StandIn = Box::leak(Box::new(StandIn {
        egress: fake.egress(),
    }));
    xlarge_module_payment::port::wire(door);
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db).await?;
    settings::save(
        &owner,
        Save {
            kind: "iyzico".into(),
            enabled: true,
            live: false,
            api_key: Some("acme-key".into()),
            secret: Some("acme-secret".into()),
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_payment::actions::definitions())?;
    registry.add_hooks(xlarge_module_company_events::hooks::definitions())?;

    let event = agenda::create(&owner, meeting()).await?;
    let seat = tickets::create_ticket_type(
        &owner,
        &event.row.id,
        NewTicketType {
            name: "Seat".into(),
            price_kurus: 15_000,
            seat_limit: 2,
            sale_from: None,
            sale_until: None,
        },
    )
    .await?;
    let registration = tickets::register(
        &handle,
        Registering {
            ticket: seat.id,
            name: "Ada".into(),
            email: "ada@example.com".into(),
        },
    )
    .await?;
    assert_eq!(registration.state, "pending_payment");
    let attempt = engine::begin(
        &owner,
        "iyzico",
        "event",
        &registration.id,
        registration.price_kurus,
        "TRY",
    )
    .await?;
    tickets::remember_payment(&handle, &registration.id, &attempt.id).await?;
    let page = engine::checkout(&owner, &attempt.id, payer_of(Fake::buyer()), CALLBACK).await?;
    assert!(page.url.contains("tok-"));
    signed(&registry, &owner, &fake, &attempt.id, "pay-ticket").await?;
    assert_eq!(
        tickets::registration(&handle, &registration.id)
            .await?
            .state,
        "confirmed"
    );

    let kind = exhibit::add_booth(
        &owner,
        NewBooth {
            id: event.row.id.clone(),
            name: "Island".into(),
            price_kurus: 150_000,
            count: 2,
        },
    )
    .await?;
    let spot = booths::add_spot(
        &owner,
        NewBoothSpot {
            id: event.row.id.clone(),
            booth_type: kind.id.clone(),
            name: "B1".into(),
        },
    )
    .await?;
    let missing = booths::book(
        &owner,
        &spot.id,
        BookAsk {
            name: "Bea".into(),
            email: "bea@example.com".into(),
            provider: "iyzico".into(),
            payer: None,
            callback: Some(CALLBACK.into()),
        },
    )
    .await
    .expect_err("a card payment names the buyer");
    assert_eq!(missing.code, "company_events.booths.payer_needed");
    let held = booths::book(
        &owner,
        &spot.id,
        BookAsk {
            name: "Bea".into(),
            email: "bea@example.com".into(),
            provider: "iyzico".into(),
            payer: Some(payer_of(Fake::buyer())),
            callback: Some(CALLBACK.into()),
        },
    )
    .await?;
    assert_eq!(held.state, "pending_payment");
    let payment = held.payment.expect("the attempt");
    assert!(held.page_url.as_deref().unwrap_or("").contains("tok-"));
    let opened = xlarge_module_payment::published::opened(&owner, &payment).await?;
    assert_eq!(opened.document_kind, "event_booth");
    signed(&registry, &owner, &fake, &payment, "pay-booth").await?;
    let booked = booths::spots(&handle, &event.row.id)
        .await?
        .into_iter()
        .find(|one| one.id == spot.id)
        .expect("the booth");
    assert_eq!(booked.state, "booked");

    let old = booths::add_spot(
        &owner,
        NewBoothSpot {
            id: event.row.id.clone(),
            booth_type: kind.id,
            name: "B2".into(),
        },
    )
    .await?;
    let legacy = booths::claim(&handle, &old.id, "Cem", "cem@example.com").await?;
    let old_attempt = engine::begin(
        &owner,
        "iyzico",
        "event",
        &legacy.id,
        legacy.price_kurus,
        "TRY",
    )
    .await?;
    engine::checkout(&owner, &old_attempt.id, payer_of(Fake::buyer()), CALLBACK).await?;
    signed(&registry, &owner, &fake, &old_attempt.id, "pay-legacy").await?;
    let moved = booths::spots(&handle, &event.row.id)
        .await?
        .into_iter()
        .find(|one| one.id == old.id)
        .expect("the older booth");
    assert_eq!(
        moved.state, "booked",
        "a booth still paid as event is confirmed"
    );
    Ok(())
}
