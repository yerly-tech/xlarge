//! Places through a port this module owns (spec 192, ADR 0050).
//!
//! A partner's address is turned into coordinates, and a half-typed address
//! into a short list of places, by one implementation. The first adapter is
//! Nominatim (OpenStreetMap); a test wires a fake and opens no socket. The
//! public Nominatim endpoint is used only when an operator names it; a
//! self-hosted one is the same adapter with another base.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

/// One place an address named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub display_name: String,
    pub latitude: Decimal,
    pub longitude: Decimal,
}

/// Look one address up, or suggest places for a partial one.
pub trait Geocoder: Send + Sync {
    fn lookup<'a>(
        &'a self,
        query: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Place>>> + Send + 'a>>;
    fn suggest<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Place>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Geocoder> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire(port: &'static dyn Geocoder) {
    let _ = PORT.set(port);
}

/// The wired port, or Nominatim when an operator named a base. With nothing
/// named, the public host is not called.
pub fn geocoder() -> Box<dyn Geocoder> {
    match PORT.get().copied() {
        Some(port) => Box::new(Ref(port)),
        None => match base_from_environment() {
            Some(base) => Box::new(Nominatim::at(egress::current(), base)),
            None => Box::new(Unconfigured),
        },
    }
}

/// No base was named. A lookup answers `partners.geocode_refused` and opens
/// no socket.
struct Unconfigured;

impl Geocoder for Unconfigured {
    fn lookup<'a>(
        &'a self,
        _query: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Place>>> + Send + 'a>> {
        Box::pin(async { Err(AppError::new("partners.geocode_refused")) })
    }

    fn suggest<'a>(
        &'a self,
        _query: &'a str,
        _limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Place>>> + Send + 'a>> {
        Box::pin(async { Err(AppError::new("partners.geocode_refused")) })
    }
}

struct Ref(&'static dyn Geocoder);

impl Geocoder for Ref {
    fn lookup<'a>(
        &'a self,
        query: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Place>>> + Send + 'a>> {
        self.0.lookup(query)
    }

    fn suggest<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Place>>> + Send + 'a>> {
        self.0.suggest(query, limit)
    }
}

/// An operator names this workspace's Nominatim base. Unset means no geocoder.
pub const BASE: &str = "XLARGE_NOMINATIM";
/// The public Nominatim host. It is not a fallback: a workspace calls it only
/// when `XLARGE_NOMINATIM` is set to it. Tests pass it to a stand-in.
pub const DEFAULT_BASE: &str = "https://nominatim.openstreetmap.org";

/// Nominatim's search endpoint.
pub struct Nominatim {
    base: String,
    egress: Egress,
}

impl Nominatim {
    pub fn new() -> Self {
        Self::at(
            egress::current(),
            base_from_environment().unwrap_or_default(),
        )
    }

    pub fn at(egress: Egress, base: impl Into<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            egress,
        }
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Place>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 10);
        let url = format!(
            "{}/search?q={}&format=jsonv2&limit={limit}&addressdetails=0",
            self.base,
            encode(query)
        );
        let answer = self
            .egress
            .call(
                "GET",
                &url,
                vec![
                    ("accept".into(), "application/json".into()),
                    // A generic name: this product never sends a person's own.
                    ("user-agent".into(), "xlarge-erp".into()),
                ],
                Vec::new(),
            )
            .await?;
        if !(200..300).contains(&answer.status) {
            return Err(
                AppError::new("partners.geocode_refused").with("status", answer.status.to_string())
            );
        }
        let found: Vec<Found> = serde_json::from_slice(&answer.body)
            .map_err(|_| AppError::new("partners.geocode_bad_answer"))?;
        found
            .into_iter()
            .map(|one| {
                Ok(Place {
                    display_name: one.display_name,
                    latitude: one
                        .latitude
                        .parse()
                        .map_err(|_| AppError::new("partners.geocode_bad_answer"))?,
                    longitude: one
                        .longitude
                        .parse()
                        .map_err(|_| AppError::new("partners.geocode_bad_answer"))?,
                })
            })
            .collect()
    }
}

impl Default for Nominatim {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct Found {
    display_name: String,
    #[serde(rename = "lat")]
    latitude: String,
    #[serde(rename = "lon")]
    longitude: String,
}

impl Geocoder for Nominatim {
    fn lookup<'a>(
        &'a self,
        query: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Place>>> + Send + 'a>> {
        Box::pin(async move { Ok(self.search(query, 1).await?.into_iter().next()) })
    }

    fn suggest<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Place>>> + Send + 'a>> {
        Box::pin(async move { self.search(query, limit).await })
    }
}

pub fn base_from_environment() -> Option<String> {
    std::env::var(BASE)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

// ───────────────────────────── the product's use of the port ─────────────────────────────

/// Where the map page's tiles come from. A setting, because a workspace may
/// run its own tile server; the test reads it and loads no tile.
pub const TILES: &str = "XLARGE_MAP_TILES";
pub const DEFAULT_TILES: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";

pub fn tiles_url() -> String {
    std::env::var(TILES)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_TILES.to_string())
}

fn address_of(partner: &crate::model::Partner) -> String {
    let mut parts: Vec<String> = Vec::new();
    for part in [
        partner.street.clone(),
        partner.street_number.clone(),
        partner.address.clone(),
        partner.city.clone(),
        partner.province.clone(),
        partner.country.clone(),
    ]
    .into_iter()
    .flatten()
    {
        let part = part.trim().to_string();
        if !part.is_empty() {
            parts.push(part);
        }
    }
    parts.join(", ")
}

/// Fill one partner's coordinates from its address. Nothing is written when
/// the port found no place.
pub async fn geocode(
    handle: &xlarge_platform::db::Handle,
    id: &str,
    version: i64,
) -> Result<crate::model::Partner> {
    let partner = crate::actions::get(handle, id).await?;
    if partner.version != version {
        return Err(AppError::new("partners.stale").on_field("version"));
    }
    let query = address_of(&partner);
    if query.is_empty() {
        return Err(AppError::new("partners.needs_an_address").on_field("address"));
    }
    let Some(place) = geocoder().lookup(&query).await? else {
        return Err(AppError::new("partners.no_such_place").with("address", query));
    };
    crate::actions::update(
        handle,
        id,
        crate::model::PartnerEdit {
            version,
            latitude: Some(Some(place.latitude)),
            longitude: Some(Some(place.longitude)),
            ..Default::default()
        },
    )
    .await
}

/// A partial address, as the partner form offers it.
pub async fn suggest(query: &str, limit: usize) -> Result<Vec<Place>> {
    let query = query.trim();
    if query.len() < 3 {
        return Ok(Vec::new());
    }
    geocoder().suggest(query, limit).await
}

/// The partners that have a place, and the tile address the page uses.
pub async fn map(handle: &xlarge_platform::db::Handle) -> Result<serde_json::Value> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, address, city, province, country,
                 latitude, longitude
             FROM partner
             WHERE archived = false AND latitude != NONE AND longitude != NONE
             ORDER BY name LIMIT 2000;",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let count = rows.len();
    Ok(serde_json::json!({
        "items": rows,
        "tilesUrl": tiles_url(),
        "count": count,
    }))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Geocoding {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Suggestion {
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// What the suggestion box shows: a label and the coordinates the same port
/// would fill.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggested {
    pub display_name: String,
    pub latitude: Decimal,
    pub longitude: Decimal,
}

impl From<Place> for Suggested {
    fn from(place: Place) -> Self {
        Self {
            display_name: place.display_name,
            latitude: place.latitude,
            longitude: place.longitude,
        }
    }
}

pub async fn suggestions(asked: Suggestion) -> Result<Vec<Suggested>> {
    let limit = asked.limit.unwrap_or(5);
    Ok(suggest(&asked.query, limit)
        .await?
        .into_iter()
        .map(Suggested::from)
        .collect())
}

/// A map page's data. The tiles address is read here so a screen never writes
/// one down.
pub async fn page(handle: &xlarge_platform::db::Handle) -> Result<Value> {
    map(handle).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer, Deliver, Outgoing, Resolve};

    #[tokio::test]
    async fn nominatim_reads_a_place_from_a_fake_server() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::<Outgoing>::new()));
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let captured = seen.clone();
        let send: Deliver = Arc::new(move |outgoing| {
            captured.lock().expect("seen").push(outgoing);
            Box::pin(async {
                Ok(Answer {
                    status: 200,
                    body: "[{\"display_name\":\"Atatürk Bulvarı 1, Ankara\",\"lat\":\"39.9208\",\"lon\":\"32.8541\"}]"
                        .as_bytes()
                        .to_vec(),
                })
            })
        });
        let port = Nominatim::at(Egress::stand_in(resolve, send), DEFAULT_BASE);
        let place = port
            .lookup("Atatürk Bulvarı 1 Ankara")
            .await?
            .expect("a place");
        assert_eq!(place.display_name, "Atatürk Bulvarı 1, Ankara");
        assert_eq!(place.latitude.to_string(), "39.9208");
        let calls = seen.lock().expect("seen");
        assert!(
            calls[0]
                .url
                .contains("q=Atat%C3%BCrk+Bulvar%C4%B1+1+Ankara")
        );
        assert_eq!(calls[0].method, "GET");
        Ok(())
    }

    /// The module comment says the public host is used only when an operator
    /// names it. An unset `XLARGE_NOMINATIM` must not fall back to that host.
    #[tokio::test]
    async fn an_unnamed_base_is_not_the_public_host() {
        let named = std::env::var(BASE)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if named.is_some() {
            return;
        }
        assert!(base_from_environment().is_none());
        let refused = geocoder()
            .lookup("Ankara")
            .await
            .expect_err("not configured");
        assert_eq!(refused.code, "partners.geocode_refused");
    }

    #[tokio::test]
    async fn a_missing_answer_is_no_place() -> Result<()> {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let send: Deliver = Arc::new(|_| {
            Box::pin(async {
                Ok(Answer {
                    status: 200,
                    body: b"[]".to_vec(),
                })
            })
        });
        let port = Nominatim::at(Egress::stand_in(resolve, send), DEFAULT_BASE);
        assert!(port.lookup("nowhere").await?.is_none());
        Ok(())
    }
}
