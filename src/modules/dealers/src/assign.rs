//! Offering a website lead to a reseller (spec 178, `website_crm_partner_assign`).
//!
//! A new lead is offered by place. The country has to match. Among those
//! resellers, one in the lead's city or province comes before one that only
//! shares the country. The higher tier comes next (platinum, gold, silver,
//! standard), and the fewer open leads after that. A tie takes the smaller
//! id, so the same place always names the same reseller.
//!
//! A person can name a reseller instead. The reseller accepts or declines
//! the offer in the portal. A decline is remembered, and the next reseller
//! for that place is offered the lead.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use serde::Serialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Handle, TEST_BUDGET};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::i18n::{fold_key, say_from};
use xlarge_platform::identity::Principal;

use crate::cards;
use crate::leads::{self, WebsiteLead};
use crate::model::Assignment;
use crate::places;

const MOST: usize = 500;
const MOST_TEXT: usize = 80;

const FIELDS: &str = "record::id(id) AS id, record::id(dealer) AS dealer, \
     country, city, province, how, state, declined, version";

/// Where the lead is. An empty country is not a place, so nobody is offered
/// it until a person names a reseller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub country: String,
    pub city: String,
    pub province: String,
}

/// One reseller the offer may land on. `city` and `province` are the
/// partner's, as stored. `level` is the tier. `load` is how many open
/// website leads this reseller already holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub id: String,
    pub country: String,
    pub city: String,
    pub province: String,
    pub level: i64,
    pub load: i64,
}

/// What the portal lists for one reseller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// The lead's id, which is also the assignment's.
    pub id: String,
    pub title: String,
    pub state: String,
    pub version: i64,
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct Stored {
    id: String,
    dealer: String,
    country: Option<String>,
    city: Option<String>,
    province: Option<String>,
    how: String,
    state: String,
    #[serde(default)]
    declined: Vec<String>,
    version: i64,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct CandidateRow {
    id: String,
    tier: String,
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct LoadRow {
    id: String,
    dealer: String,
}

/// Platinum is the highest tier, standard the lowest. Anything else stands
/// with standard, so an unknown word never outranks a real tier.
pub fn level_of(tier: &str) -> i64 {
    match tier {
        "platinum" => 4,
        "gold" => 3,
        "silver" => 2,
        _ => 1,
    }
}

/// The reseller the place names, or nothing when the country matches nobody
/// who has not already declined.
pub fn choose(place: &Place, spots: &[Spot], declined: &[String]) -> Option<String> {
    let country = place.country.trim().to_ascii_uppercase();
    if country.len() != 2 {
        return None;
    }
    let city = fold_key(place.city.trim());
    let province = fold_key(place.province.trim());
    let skipped: BTreeSet<&str> = declined.iter().map(String::as_str).collect();
    let mut fitting: Vec<&Spot> = spots
        .iter()
        .filter(|spot| {
            spot.country.trim().eq_ignore_ascii_case(&country)
                && !skipped.contains(spot.id.as_str())
        })
        .collect();
    if fitting.is_empty() {
        return None;
    }
    let rank = |spot: &Spot| -> i64 {
        let same_city = !city.is_empty() && fold_key(spot.city.trim()) == city;
        let same_province = !province.is_empty() && fold_key(spot.province.trim()) == province;
        if same_city || same_province { 0 } else { 1 }
    };
    fitting.sort_by(|one, other| {
        rank(one)
            .cmp(&rank(other))
            .then(other.level.cmp(&one.level))
            .then(one.load.cmp(&other.load))
            .then(one.id.cmp(&other.id))
    });
    Some(fitting[0].id.clone())
}

/// Offer `lead` to the reseller its place names. An offer already open is
/// returned as it stands.
pub async fn by_place(
    ctx: &Ctx,
    lead: &str,
    country: Option<String>,
    city: Option<String>,
    province: Option<String>,
) -> Result<Assignment> {
    let handle = ctx.handle();
    let lead = lead_id(lead)?;
    let place = place_of(country, city, province)?;
    let _ = open_lead(ctx, &lead).await?;
    if let Some(row) = stored(handle, &lead).await?
        && matches!(row.state.as_str(), "offered" | "accepted")
    {
        return Ok(public(&row));
    }
    let declined = stored(handle, &lead)
        .await?
        .map(|row| row.declined)
        .unwrap_or_default();
    let Some(dealer) = choose(&place, &spots(ctx).await?, &declined) else {
        return Err(AppError::new("dealers.no_reseller").on_field("country"));
    };
    write_offer(handle, &lead, &dealer, &place, "place", &declined).await
}

/// Offer `lead` to this reseller, whatever the place says. An accepted
/// offer moves to the named reseller and is offered again.
pub async fn manual(
    ctx: &Ctx,
    lead: &str,
    dealer: &str,
    country: Option<String>,
    city: Option<String>,
    province: Option<String>,
) -> Result<Assignment> {
    let handle = ctx.handle();
    let lead = lead_id(lead)?;
    let dealer = lead_id(dealer).map_err(|err| err.on_field("dealer"))?;
    let place = place_of(country, city, province)?;
    let _ = open_lead(ctx, &lead).await?;
    active_reseller(handle, &dealer).await?;
    let declined = stored(handle, &lead)
        .await?
        .map(|row| row.declined)
        .unwrap_or_default();
    write_offer(handle, &lead, &dealer, &place, "manual", &declined).await
}

/// The reseller accepts or declines the offer they were shown, at that
/// version. A decline offers the lead to the next reseller for its place.
pub async fn answer(
    ctx: &Ctx,
    reseller: &str,
    lead: &str,
    version: i64,
    accept: bool,
) -> Result<Assignment> {
    let handle = ctx.handle();
    let lead = lead_id(lead)?;
    let reseller = lead_id(reseller).map_err(|err| err.on_field("dealer"))?;
    let Some(row) = stored(handle, &lead).await? else {
        return Err(AppError::not_found("dealers.not_found"));
    };
    if row.dealer != reseller {
        return Err(AppError::forbidden("dealers.not_yours").on_field("dealer"));
    }
    if row.state != "offered" {
        return Err(AppError::new("dealers.lead_answered").on_field("state"));
    }
    if row.version != version {
        return Err(AppError::new("dealers.stale").on_field("version"));
    }
    if accept {
        return update_state(handle, &lead, version, "accepted", &row.declined, None).await;
    }
    let mut declined = row.declined.clone();
    if !declined.iter().any(|one| one == &reseller) {
        declined.push(reseller);
    }
    let place = Place {
        country: row.country.clone().unwrap_or_default(),
        city: row.city.clone().unwrap_or_default(),
        province: row.province.clone().unwrap_or_default(),
    };
    let still_open = ctx.workspace_has("crm")
        && leads::read(ctx, &lead)
            .await?
            .is_some_and(|found| found.open);
    let next = if still_open {
        choose(&place, &spots(ctx).await?, &declined)
    } else {
        None
    };
    update_state(
        handle,
        &lead,
        version,
        "declined",
        &declined,
        next.as_deref(),
    )
    .await
}

/// The assignment of one lead, or `dealers.not_found`.
pub async fn of_lead(handle: &Handle, lead: &str) -> Result<Assignment> {
    let lead = lead_id(lead)?;
    stored(handle, &lead)
        .await?
        .map(|row| public(&row))
        .ok_or_else(|| AppError::not_found("dealers.not_found"))
}

/// Offers this reseller has not declined: offered, and the ones they accepted.
pub async fn offers(ctx: &Ctx, reseller: &str) -> Result<Vec<Offer>> {
    let handle = ctx.handle();
    let reseller = lead_id(reseller).map_err(|err| err.on_field("dealer"))?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM dealer_lead
             WHERE dealer = type::record('dealer', $dealer)
               AND state IN ['offered', 'accepted']
             ORDER BY id
             LIMIT {MOST}"
        ))
        .bind(("dealer", reseller))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Stored> = response.take(0).map_err(AppError::from)?;
    let mut listed = Vec::with_capacity(rows.len());
    for row in rows {
        let title = leads::read(ctx, &row.id)
            .await?
            .map(|lead| lead.title)
            .unwrap_or_default();
        listed.push(Offer {
            id: row.id,
            title,
            state: row.state,
            version: row.version,
        });
    }
    Ok(listed)
}

/// The portal customer, who is the reseller when the partner is a dealer.
pub fn portal_reseller(principal: &Principal) -> Result<String> {
    let Some(subject) = principal.portal.as_deref() else {
        return Err(AppError::forbidden("portal.only_for_a_customer"));
    };
    lead_id(subject).map_err(|err| err.on_field("dealer"))
}

/// The portal page: each open offer, and a button to accept or decline it.
pub fn portal_page(language: &str, session: &str, offers: &[Offer]) -> String {
    let language = match language {
        "tr" | "de" => language,
        _ => "en",
    };
    let title = word(language, "dealers.lead.title");
    let empty = word(language, "dealers.lead.empty");
    let accept = word(language, "dealers.lead.accept");
    let decline = word(language, "dealers.lead.decline");
    let mut body = String::new();
    if offers.is_empty() {
        body.push_str(&format!("<p>{empty}</p>"));
    }
    for offer in offers {
        let state = word(language, &format!("dealers.lead.{}", offer.state));
        let heading = if offer.title.is_empty() {
            offer.id.clone()
        } else {
            offer.title.clone()
        };
        body.push_str(&format!(
            "<article><h2>{}</h2><p>{}</p>",
            escape(&heading),
            escape(&state)
        ));
        if offer.state == "offered" {
            body.push_str(&format!(
                "<form method=\"post\" action=\"/portal/leads\">\
                 <input type=\"hidden\" name=\"session\" value=\"{}\">\
                 <input type=\"hidden\" name=\"lead\" value=\"{}\">\
                 <input type=\"hidden\" name=\"version\" value=\"{}\">\
                 <button type=\"submit\" name=\"intent\" value=\"accept\">{accept}</button>\
                 <button type=\"submit\" name=\"intent\" value=\"decline\">{decline}</button>\
                 </form>",
                escape(session),
                escape(&offer.id),
                offer.version,
            ));
        }
        body.push_str("</article>");
    }
    format!(
        "<!doctype html><html lang=\"{language}\"><head><meta charset=\"utf-8\">\
         <title>{title}</title></head><body><h1>{title}</h1>{body}</body></html>"
    )
}

fn word(language: &str, code: &str) -> String {
    say_from(crate::dictionary, language, code, &[])
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn public(row: &Stored) -> Assignment {
    Assignment {
        id: row.id.clone(),
        dealer: row.dealer.clone(),
        how: row.how.clone(),
        state: row.state.clone(),
        version: row.version,
    }
}

/// Tests set this so two first offers of one lead have both seen no row
/// before either creates one. Production leaves it off.
static OVERLAP: AtomicBool = AtomicBool::new(false);

/// The lead whose first offers meet, and how many of them have seen no row.
static MEETING: Mutex<Option<(String, usize)>> = Mutex::new(None);

fn meeting() -> MutexGuard<'static, Option<(String, usize)>> {
    MEETING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Make the next two first offers of `lead` meet before they create the row,
/// or stop that with none. Offers of any other lead never wait.
pub fn overlap_for_test(lead: Option<&str>) {
    *meeting() = lead.map(|lead| (lead.to_string(), 0));
    OVERLAP.store(lead.is_some(), Ordering::SeqCst);
}

/// Wait until the other first offer of `lead` has seen no row either. A
/// caller left alone goes on when the budget is spent.
async fn overlap(lead: &str) {
    if !OVERLAP.load(Ordering::SeqCst) {
        return;
    }
    match meeting().as_mut() {
        Some((at, seen)) if at == lead => *seen += 1,
        _ => return,
    }
    let until = Instant::now() + TEST_BUDGET;
    std::future::poll_fn(|cx| {
        let alone = matches!(&*meeting(), Some((at, seen)) if at == lead && *seen < 2);
        if alone && Instant::now() < until {
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
}

async fn write_offer(
    handle: &Handle,
    lead: &str,
    dealer: &str,
    place: &Place,
    how: &str,
    declined: &[String],
) -> Result<Assignment> {
    let country = some_text(&place.country);
    let city = some_text(&place.city);
    let province = some_text(&place.province);
    if stored(handle, lead).await?.is_none() {
        overlap(lead).await;
        // One statement: create only while the row is still absent. A second
        // first offer finds it, or loses the record id, and is stale.
        let created = handle
            .guarded(
                "IF record::exists(type::record('dealer_lead', $id)) {
                     THROW '{\"code\":\"dealers.stale\",\"field\":\"version\"}'
                 };
                 CREATE type::record('dealer_lead', $id) SET
                     dealer = type::record('dealer', $dealer),
                     country = $country ?? NONE, city = $city ?? NONE,
                     province = $province ?? NONE, how = $how, state = 'offered',
                     declined = $declined, version = 1;",
            )
            .bind("id", lead.to_string())
            .bind("dealer", dealer.to_string())
            .bind("country", country)
            .bind("city", city)
            .bind("province", province)
            .bind("how", how.to_string())
            .bind("declined", declined.to_vec())
            .run()
            .await;
        if let Err(err) = created {
            if err.code == "db.duplicate" || err.code == "db.conflict" {
                return Err(AppError::new("dealers.stale").on_field("version"));
            }
            return Err(err);
        }
        return of_lead(handle, lead).await;
    }
    let version = stored(handle, lead)
        .await?
        .map(|row| row.version)
        .unwrap_or(1);
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('dealer_lead', $id) SET
                 dealer = type::record('dealer', $dealer),
                 country = $country ?? NONE, city = $city ?? NONE,
                 province = $province ?? NONE, how = $how, state = 'offered',
                 declined = $declined, version = version + 1
                 WHERE version = $version RETURN AFTER);
             IF array::len($moved) = 0 {
                 THROW '{\"code\":\"dealers.stale\",\"field\":\"version\"}'
             };",
        )
        .bind("id", lead.to_string())
        .bind("dealer", dealer.to_string())
        .bind("country", country)
        .bind("city", city)
        .bind("province", province)
        .bind("how", how.to_string())
        .bind("declined", declined.to_vec())
        .bind("version", version)
        .run()
        .await?;
    of_lead(handle, lead).await
}

async fn update_state(
    handle: &Handle,
    lead: &str,
    version: i64,
    state: &str,
    declined: &[String],
    next: Option<&str>,
) -> Result<Assignment> {
    // Two literals, not one string chosen at runtime: a query body has to be
    // the code's own words, so a caller's text cannot ride along as `USE DB`.
    if let Some(next) = next {
        handle
            .guarded(
                "LET $moved = (UPDATE type::record('dealer_lead', $id) SET
                     dealer = type::record('dealer', $next), how = 'place', state = 'offered',
                     declined = $declined, version = version + 1
                     WHERE version = $version AND state = 'offered' RETURN AFTER);
                 IF array::len($moved) = 0 {
                     THROW '{\"code\":\"dealers.stale\",\"field\":\"version\"}'
                 };",
            )
            .bind("id", lead.to_string())
            .bind("declined", declined.to_vec())
            .bind("version", version)
            .bind("next", next.to_string())
            .run()
            .await?;
    } else {
        handle
            .guarded(
                "LET $moved = (UPDATE type::record('dealer_lead', $id) SET
                     state = $state,
                     declined = $declined, version = version + 1
                     WHERE version = $version AND state = 'offered' RETURN AFTER);
                 IF array::len($moved) = 0 {
                     THROW '{\"code\":\"dealers.stale\",\"field\":\"version\"}'
                 };",
            )
            .bind("id", lead.to_string())
            .bind("state", state.to_string())
            .bind("declined", declined.to_vec())
            .bind("version", version)
            .run()
            .await?;
    }
    of_lead(handle, lead).await
}

async fn spots(ctx: &Ctx) -> Result<Vec<Spot>> {
    let handle = ctx.handle();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, tier
             FROM dealer WHERE active = true
             ORDER BY id LIMIT {MOST}"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<CandidateRow> = response.take(0).map_err(AppError::from)?;
    let loads = loads(ctx).await?;
    let mut spots = Vec::new();
    for row in rows {
        if !xlarge_module_partners::published::in_use(handle, &row.id).await? {
            continue;
        }
        // Country and province are not published through a link. An unwired
        // port, or a missing partner, leaves the place empty and this
        // reseller matches no lead.
        let place = places::of(handle, &row.id)
            .await?
            .unwrap_or(places::PartnerPlace {
                country: String::new(),
                city: String::new(),
                province: String::new(),
            });
        spots.push(Spot {
            id: row.id.clone(),
            country: place.country,
            city: place.city,
            province: place.province,
            level: level_of(&row.tier),
            load: loads.get(&row.id).copied().unwrap_or(0),
        });
    }
    Ok(spots)
}

async fn loads(ctx: &Ctx) -> Result<BTreeMap<String, i64>> {
    let handle = ctx.handle();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(dealer) AS dealer
             FROM dealer_lead WHERE state IN ['offered', 'accepted']
             ORDER BY id LIMIT {MOST}"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<LoadRow> = response.take(0).map_err(AppError::from)?;
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let open: BTreeSet<String> = leads::open_among(ctx, &ids).await?.into_iter().collect();
    let mut loads = BTreeMap::new();
    for row in rows {
        if open.contains(&row.id) {
            *loads.entry(row.dealer).or_default() += 1;
        }
    }
    Ok(loads)
}

async fn stored(handle: &Handle, lead: &str) -> Result<Option<Stored>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('dealer_lead', $id)"
        ))
        .bind(("id", lead.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Stored> = response.take(0).map_err(AppError::from)?;
    Ok(row)
}

async fn open_lead(ctx: &Ctx, lead: &str) -> Result<WebsiteLead> {
    match leads::read(ctx, lead).await? {
        Some(lead) if ctx.workspace_has("crm") && lead.open => Ok(lead),
        _ => Err(AppError::new("dealers.no_lead").on_field("lead")),
    }
}

async fn active_reseller(handle: &Handle, dealer: &str) -> Result<()> {
    let card = cards::get(handle, dealer).await?;
    if !card.active || !xlarge_module_partners::published::in_use(handle, dealer).await? {
        return Err(AppError::not_found("dealers.not_found").on_field("dealer"));
    }
    Ok(())
}

fn place_of(
    country: Option<String>,
    city: Option<String>,
    province: Option<String>,
) -> Result<Place> {
    let country = country.unwrap_or_default().trim().to_ascii_uppercase();
    if !country.is_empty()
        && (country.len() != 2 || !country.chars().all(|c| c.is_ascii_alphabetic()))
    {
        return Err(AppError::new("dealers.bad_place").on_field("country"));
    }
    Ok(Place {
        country,
        city: limited(city, "city")?,
        province: limited(province, "province")?,
    })
}

fn limited(text: Option<String>, field: &str) -> Result<String> {
    let text = text.unwrap_or_default().trim().to_string();
    if text.chars().count() > MOST_TEXT {
        return Err(AppError::new("dealers.too_long").on_field(field));
    }
    Ok(text)
}

fn some_text(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn lead_id(id: &str) -> Result<String> {
    let id = id.trim();
    if id.is_empty()
        || id.len() > MOST_TEXT
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(AppError::new("dealers.no_lead").on_field("lead"));
    }
    Ok(id.to_string())
}
