//! Wires the two ports dealers owns (ADR 0050).
//!
//! A website lead lives in CRM, and a reseller's country and province live on
//! the partner. Dealers does not depend on CRM. It asks partners only whether
//! a reseller is still in use, and reads the place through this port. This
//! host answers each port once, when it mounts the modules, and a second
//! answer is ignored.

use std::future::Future;
use std::pin::Pin;

use xlarge_module_dealers::leads::{LeadBook, WebsiteLead};
use xlarge_module_dealers::places::{PartnerPlace, PlaceBook};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

struct CrmLeads;

fn text(row: &serde_json::Value, field: &str) -> Option<String> {
    match row.get(field)? {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn website_of(id: &str, row: serde_json::Value) -> Option<WebsiteLead> {
    if text(&row, "source").as_deref() != Some("website") {
        return None;
    }
    let merged = text(&row, "merged_into").is_some_and(|into| !into.is_empty());
    Some(WebsiteLead {
        id: id.to_string(),
        open: text(&row, "state").as_deref() == Some("active") && !merged,
        title: text(&row, "title").unwrap_or_default(),
    })
}

impl LeadBook for CrmLeads {
    fn read<'a>(
        &'a self,
        handle: &'a Handle,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<WebsiteLead>>> + Send + 'a>> {
        Box::pin(async move {
            let mut response = handle
                .conn()
                .query(
                    "SELECT source, state, merged_into, title
                     FROM type::record('crm_lead', $id)",
                )
                .bind(("id", id.to_string()))
                .await
                .map_err(AppError::from)?;
            let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
            Ok(row.and_then(|row| website_of(id, row)))
        })
    }

    fn open_among<'a>(
        &'a self,
        handle: &'a Handle,
        ids: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>>> + Send + 'a>> {
        let ids = ids.to_vec();
        Box::pin(async move {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let mut response = handle
                .conn()
                .query(
                    "LET $leads = $ids.map(|$one| type::record('crm_lead', $one));
                     SELECT record::id(id) AS id FROM crm_lead
                     WHERE id IN $leads
                       AND source = 'website'
                       AND state = 'active'
                       AND merged_into = NONE
                     ORDER BY id LIMIT 500",
                )
                .bind(("ids", ids))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
            let rows: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
            Ok(rows
                .into_iter()
                .filter_map(|row| text(&row, "id"))
                .collect())
        })
    }
}

struct PartnerPlaces;

impl PlaceBook for PartnerPlaces {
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

static CRM: CrmLeads = CrmLeads;
static PLACES: PartnerPlaces = PartnerPlaces;

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_dealers::leads::wire(&CRM);
    xlarge_module_dealers::places::wire(&PLACES);
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use xlarge_module_crm::model::NewLead;
    use xlarge_module_dealers::model::NewDealer;
    use xlarge_platform::clock::Clock;
    use xlarge_platform::context::Ctx;
    use xlarge_platform::db::{Db, TenantId};
    use xlarge_platform::files::Store;
    use xlarge_platform::identity::{self, NewUser, Role};
    use xlarge_platform::tenant;

    #[test]
    fn the_host_wires_crm_into_dealers() {
        super::wire();
        assert!(xlarge_module_dealers::leads::is_wired());
    }

    #[tokio::test]
    async fn a_website_lead_is_read_and_a_manual_one_is_not() {
        super::wire();
        let db = Db::in_memory()
            .await
            .expect("a database")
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
        .await
        .expect("a tenant");
        let handle = db
            .tenant(&TenantId::parse("acme").expect("acme"))
            .await
            .expect("a handle");
        identity::migrate(&handle).await.expect("identity");
        xlarge_module_partners::migrate(&handle)
            .await
            .expect("partners");
        xlarge_module_crm::migrate(&handle).await.expect("crm");
        xlarge_module_dealers::migrate(&handle)
            .await
            .expect("dealers");
        xlarge_module_crm::seed(&handle).await.expect("stages");
        identity::create_user(
            &handle,
            NewUser {
                email: "owner@example.com".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("an owner");
        let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password")
            .await
            .expect("a session");
        for module in ["partners", "crm"] {
            xlarge_platform::entitlement::grant(&db, "acme", module, None, None)
                .await
                .expect("crm with partners");
        }
        let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token)
            .await
            .expect("a context");
        let partner = xlarge_module_partners::actions::create(
            &handle,
            serde_json::from_value(json!({
                "name": "Aegean Supply",
                "kind": "customer",
                "country": "TR",
                "city": "İzmir",
                "province": "Ege"
            }))
            .expect("a partner"),
        )
        .await
        .expect("created")
        .id;
        let dealer = xlarge_module_dealers::cards::mark(
            &owner,
            NewDealer {
                partner,
                tier: Some("gold".into()),
                territory: None,
                credit_limit: None,
                note: None,
                listed: false,
            },
        )
        .await
        .expect("a dealer")
        .id;
        let website = xlarge_module_crm::pipeline::create(
            &owner,
            NewLead {
                title: "A website ask".into(),
                company: None,
                contact: None,
                email: Some("visitor@example.com".into()),
                phone: None,
                source: Some("website".into()),
                salesperson: None,
                worth: None,
                likelihood: None,
                priority: None,
                referred_by: None,
                closes_on: None,
                note: None,
                partner: None,
                stage: None,
            },
        )
        .await
        .expect("a lead");
        let manual = xlarge_module_crm::pipeline::create(
            &owner,
            NewLead {
                title: "A phone call".into(),
                company: None,
                contact: None,
                email: None,
                phone: None,
                source: Some("phone".into()),
                salesperson: None,
                worth: None,
                likelihood: None,
                priority: None,
                referred_by: None,
                closes_on: None,
                note: None,
                partner: None,
                stage: None,
            },
        )
        .await
        .expect("a manual lead");
        let read = xlarge_module_dealers::leads::read(&owner, &website.id)
            .await
            .expect("read");
        let read = read.expect("a website lead");
        assert!(read.open);
        assert_eq!(read.title, "A website ask");
        assert!(
            xlarge_module_dealers::leads::read(&owner, &manual.id)
                .await
                .expect("read")
                .is_none()
        );
        let open = xlarge_module_dealers::leads::open_among(
            &owner,
            &[website.id.clone(), manual.id.clone()],
        )
        .await
        .expect("open");
        assert_eq!(open, vec![website.id.clone()]);
        let offered = xlarge_module_dealers::assign::by_place(
            &owner,
            &website.id,
            Some("TR".into()),
            Some("izmir".into()),
            None,
        )
        .await
        .expect("offered");
        assert_eq!(offered.dealer, dealer);
        assert_eq!(offered.how, "place");
    }
}
