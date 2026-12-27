//! The partner record as it crosses the wire.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// serde names the fields for the wire, `SurrealValue` for the database. The
/// two differ on purpose: JSON is camel case, a column is not.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Partner {
    pub id: String,
    pub code: String,
    pub name: String,
    /// Stored as text so the schema's ASSERT is the only list of valid values;
    /// a Rust enum here would be a second list to keep in step.
    pub kind: String,
    pub tax_number: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// The postal address, and its city. The split fields below are the same
    /// address written in parts; both stay, so an older document still names
    /// the line it was given.
    pub address: Option<String>,
    pub city: Option<String>,
    pub street: Option<String>,
    pub street_number: Option<String>,
    pub unit: Option<String>,
    pub zip: Option<String>,
    /// ISO 3166-1 alpha-2, capitals.
    pub country: Option<String>,
    pub province: Option<String>,
    /// The district of the city. An e-invoice and a despatch advice name it
    /// for both parties.
    #[serde(default)]
    pub district: Option<String>,
    /// A person's first and family name, apart, which the tax authority's
    /// file asks for when the tax number is a person's. `name` stays as
    /// every screen shows it.
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub family_name: Option<String>,
    /// GS1 GLN, thirteen digits.
    pub gln: Option<String>,
    /// XRechnung buyer reference (BT-10), checked by its digits.
    #[serde(default)]
    pub leitweg_id: Option<String>,
    /// One Peppol electronic address. Both are set, or neither is.
    #[serde(default)]
    pub endpoint_scheme: Option<String>,
    #[serde(default)]
    pub endpoint_id: Option<String>,
    /// Degrees from the geocoding port (spec 192); none until somebody asks.
    pub latitude: Option<Decimal>,
    pub longitude: Option<Decimal>,
    /// The company this contact or address belongs to. A company has none.
    pub parent: Option<String>,
    /// `company`, `contact`, `invoice` or `delivery`. Not named `place`:
    /// that word is an address the evaluation treats as a person's own.
    pub relation: String,
    /// The company's default address. False on a company, and on every
    /// address until one is chosen (spec 178, B14).
    #[serde(default)]
    pub preferred: bool,
    /// The daily job may post this partner's future drafts on their day
    /// (spec 196). Off until somebody turns it on.
    #[serde(default)]
    pub auto_post: bool,
    /// Tag ids, in the order they were set.
    pub tags: Vec<String>,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Customer,
    Supplier,
    Both,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Customer => "customer",
            Kind::Supplier => "supplier",
            Kind::Both => "both",
        }
    }
}

/// What a caller may set when creating a partner. Deliberately not the same
/// type as `Partner`: a client cannot set an id, a version or the archive flag.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPartner {
    pub code: Option<String>,
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: Kind,
    pub tax_number: Option<String>,
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub street: Option<String>,
    #[serde(default)]
    pub street_number: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub zip: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub province: Option<String>,
    #[serde(default)]
    pub district: Option<String>,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub family_name: Option<String>,
    #[serde(default)]
    pub gln: Option<String>,
    #[serde(default)]
    pub leitweg_id: Option<String>,
    #[serde(default)]
    pub endpoint_scheme: Option<String>,
    #[serde(default)]
    pub endpoint_id: Option<String>,
    #[serde(default)]
    pub latitude: Option<Decimal>,
    #[serde(default)]
    pub longitude: Option<Decimal>,
    /// Set together with `relation` when this row is a contact or an address
    /// under a company. A company leaves both empty.
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub relation: Option<String>,
}

fn default_kind() -> Kind {
    Kind::Customer
}

/// An update carries the version it read, so two people editing the same record
/// cannot overwrite each other in silence.
///
/// Every field is read through `wire::mentioned`, so "the caller did not
/// mention this" and "the caller wants this emptied" are different answers. The
/// two that can be emptied are one `Option` deeper for that reason; a name and
/// a kind cannot be emptied at all, because the schema says a partner has both.
///
/// | The caller sent | `email` is | What happens |
/// |---|---|---|
/// | nothing | `None` | the stored address is kept |
/// | `null` | `Some(None)` | it is cleared, because they said so |
/// | `""` | `Some(Some(""))` | it is cleared, by `tidy` in the action |
/// | `"a@b.example"` | `Some(Some(..))` | it is replaced |
///
/// The last two columns of the middle rows agree and the middle one does not,
/// and the difference matters to whoever copies this table. `wire::mentioned`
/// reports an empty string as a value that was sent — its own test is called
/// `an_empty_string_is_not_a_cleared_field` — and it is `wire::tidy`, a
/// different step in `actions.rs`, that decides a blank box means "empty this".
/// This table said `Some(None)` for `""`, so the next module that branched on
/// `Some(None)` to mean "cleared" would have stored `Some(Some(""))` as a
/// value: a column with two ways to be empty, which is the failure `tidy`
/// exists to prevent.
///
/// Before this, `{"email": null}` returned 200 with the old address still on
/// the record and told the caller nothing — the previous system's silent
/// erasure (`docs/invariants.md` 505) with the sign flipped.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerEdit {
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub kind: Option<Kind>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub tax_number: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub email: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub phone: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub address: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub city: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub street: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub street_number: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub unit: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub zip: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub country: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub province: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub district: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub first_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub family_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub gln: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub leitweg_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub endpoint_scheme: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub endpoint_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub latitude: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub longitude: Option<Option<Decimal>>,
}

impl Default for NewPartner {
    fn default() -> Self {
        Self {
            code: None,
            name: String::new(),
            kind: Kind::Customer,
            tax_number: None,
            email: None,
            phone: None,
            address: None,
            city: None,
            street: None,
            street_number: None,
            unit: None,
            zip: None,
            country: None,
            province: None,
            district: None,
            first_name: None,
            family_name: None,
            gln: None,
            leitweg_id: None,
            endpoint_scheme: None,
            endpoint_id: None,
            latitude: None,
            longitude: None,
            parent: None,
            relation: None,
        }
    }
}

/// A tag a partner can carry (spec 178). Archived, never deleted.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PartnerTag {
    pub id: String,
    pub name: String,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPartnerTag {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerTagChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub archived: Option<bool>,
}

/// The tags one partner should carry, replacing the set it had.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerTagSet {
    pub id: String,
    pub version: i64,
    pub tags: Vec<String>,
}

/// A contact, or an invoice or delivery address, under a company.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPlace {
    pub parent: String,
    /// `contact`, `invoice` or `delivery`.
    pub place: String,
    pub name: String,
    #[serde(default)]
    pub street: Option<String>,
    #[serde(default)]
    pub street_number: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub zip: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub province: Option<String>,
    #[serde(default)]
    pub gln: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
}

/// A bank account of a partner. The IBAN is checked; nothing here posts.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PartnerBank {
    pub id: String,
    pub partner: String,
    pub iban: Option<String>,
    pub holder: Option<String>,
    #[serde(default)]
    pub bic: Option<String>,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPartnerBank {
    pub partner: String,
    pub iban: String,
    #[serde(default)]
    pub holder: Option<String>,
    #[serde(default)]
    pub bic: Option<String>,
}
