//! Duplicate partners and joining two into one (spec 178, B50).
//!
//! The same customer entered twice is found by name, tax number or e-mail,
//! folded the way the database folds a key. A merge keeps the older partner
//! and fills what it left empty from the other. The other is archived with the
//! kept one named on it, so every picker hides it already, and a second merge
//! is refused. What this module holds for it moves once; the platform's files
//! about it move with it.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// What one partner carries that two duplicates are compared on.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Candidate {
    id: String,
    code: String,
    name: String,
    tax_number: Option<String>,
    email: Option<String>,
    created_at: DateTime<Utc>,
}

const CANDIDATES: &str = "record::id(id) AS id, code, name, tax_number, email, created_at";

/// Two partners that look like one, and why.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Duplicate {
    pub one: String,
    pub other: String,
    pub one_name: String,
    pub other_name: String,
    pub one_code: String,
    pub other_code: String,
    pub name: bool,
    pub tax_number: bool,
    pub email: bool,
}

/// Pairs of live partners that share a name, a tax number or an e-mail, among
/// one page of partners. A pair appears once, with every reason it was found.
/// The cursor is the partner page, so the next call compares the next partners.
pub async fn duplicates(
    handle: &Handle,
    page: &xlarge_platform::page::Page,
) -> Result<xlarge_platform::page::Listing<Duplicate>> {
    let people = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "partner",
            fields: CANDIDATES,
            order_by: "created_at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: false,
            filter: &["archived = false", "merged_into = NONE"],
        },
        page,
        Vec::new(),
        |row: &Candidate| {
            xlarge_platform::page::Cursor::at(row.created_at.to_rfc3339(), row.id.clone())
        },
    )
    .await?;
    let next_cursor = people.next_cursor;
    let people = people.rows;
    let mut out = Vec::new();
    for (at, left) in people.iter().enumerate() {
        for right in people.iter().skip(at + 1) {
            let name = folded(&left.name) == folded(&right.name);
            let tax_number = same(&left.tax_number, &right.tax_number);
            let email = same(&left.email, &right.email);
            if name || tax_number || email {
                out.push(Duplicate {
                    one: left.id.clone(),
                    other: right.id.clone(),
                    one_name: left.name.clone(),
                    other_name: right.name.clone(),
                    one_code: left.code.clone(),
                    other_code: right.code.clone(),
                    name,
                    tax_number,
                    email,
                });
            }
        }
    }
    Ok(xlarge_platform::page::Listing {
        rows: out,
        next_cursor,
    })
}

fn folded(text: &str) -> String {
    xlarge_platform::i18n::fold_key(text.trim())
}

fn same(one: &Option<String>, other: &Option<String>) -> bool {
    match (one.as_deref(), other.as_deref()) {
        (Some(one), Some(other)) => {
            let (one, other) = (one.trim(), other.trim());
            !one.is_empty() && !other.is_empty() && folded(one) == folded(other)
        }
        _ => false,
    }
}

/// The older partner, or the lower id when they were written at one instant.
fn kept_first(left: &Card, right: &Card) -> bool {
    if left.created_at != right.created_at {
        left.created_at < right.created_at
    } else {
        left.id <= right.id
    }
}

/// A partner as a merge reads it: every field the kept one may take.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Card {
    id: String,
    code: String,
    name: String,
    tax_number: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    address: Option<String>,
    city: Option<String>,
    street: Option<String>,
    street_number: Option<String>,
    unit: Option<String>,
    zip: Option<String>,
    country: Option<String>,
    province: Option<String>,
    district: Option<String>,
    first_name: Option<String>,
    family_name: Option<String>,
    gln: Option<String>,
    leitweg_id: Option<String>,
    endpoint_scheme: Option<String>,
    endpoint_id: Option<String>,
    latitude: Option<Decimal>,
    longitude: Option<Decimal>,
    auto_post: bool,
    created_at: DateTime<Utc>,
    archived: bool,
    merged_into: Option<String>,
}

const CARD: &str = "record::id(id) AS id, code, name, tax_number, email, phone, \
     address, city, street, street_number, unit, zip, country, province, district, \
     first_name, family_name, gln, \
     leitweg_id, endpoint_scheme, endpoint_id, latitude, longitude, auto_post, created_at, \
     archived, IF merged_into = NONE THEN NONE ELSE record::id(merged_into) END AS merged_into";

async fn card(handle: &Handle, id: &str) -> Result<Card> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CARD} FROM ONLY type::record('partner', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Card> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("partners.no_such_partner").on_field("id"))
}

/// What a merge did.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Merged {
    pub kept: String,
    pub merged: String,
    /// Files whose `about` moved from the merged partner to the kept one.
    pub documents: i64,
    /// The merged partner's bank accounts that moved to the kept one: only
    /// when the kept one had no live account of its own.
    pub banks_moved: Vec<String>,
    /// The merged partner's bank accounts that stayed on it, archived with
    /// it: the kept one's live accounts are the ones paid.
    /// A person adds one to the kept partner if it is right.
    pub banks_left: Vec<String>,
}

/// The two partners a merge reads, the kept one first.
async fn pair(handle: &Handle, id: &str, other: &str) -> Result<(Card, Card)> {
    if id.trim() == other.trim() {
        return Err(AppError::new("partners.merge_same").on_field("other"));
    }
    let left = card(handle, id).await?;
    let right = card(handle, other).await?;
    Ok(if kept_first(&left, &right) {
        (left, right)
    } else {
        (right, left)
    })
}

/// Which of the two a merge keeps, whichever order they are named in: the
/// partner its entry in the chain is about.
pub async fn kept_of(handle: &Handle, id: &str, other: &str) -> Result<String> {
    Ok(pair(handle, id, other).await?.0.id)
}

/// Whether the two can still be joined: neither is archived nor joined
/// already.
fn joinable(kept: &Card, gone: &Card) -> Result<()> {
    for partner in [kept, gone] {
        if partner.merged_into.is_some() {
            return Err(AppError::new("partners.merged_already")
                .with("id", &partner.id)
                .on_field("other"));
        }
        if partner.archived {
            return Err(AppError::new("partners.merge_archived")
                .with("id", &partner.id)
                .on_field("other"));
        }
    }
    Ok(())
}

/// What a person decides about on the card of a merge: the two partners in the
/// order they were named, and which of them stays. Duplicates often share a
/// name, so each is its name and its code.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub one: String,
    pub other: String,
    pub kept: String,
}

impl Decision {
    fn on(id: &str, kept: &Card, gone: &Card) -> Self {
        let called = |partner: &Card| format!("{} ({})", partner.name, partner.code);
        let (one, other) = if kept.id == id.trim() {
            (kept, gone)
        } else {
            (gone, kept)
        };
        Self {
            one: called(one),
            other: called(other),
            kept: called(kept),
        }
    }
}

/// The card of a merge, refused as the merge would be.
pub async fn decision(handle: &Handle, id: &str, other: &str) -> Result<Decision> {
    let (kept, gone) = pair(handle, id, other).await?;
    joinable(&kept, &gone)?;
    Ok(Decision::on(id, &kept, &gone))
}

/// The ids of a partner's bank accounts, live or archived.
async fn bank_ids(handle: &Handle, partner: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM partner_bank
             WHERE partner = type::record('partner', $partner) ORDER BY id",
        )
        .bind(("partner", partner.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Join `other` into `id`, keeping the older of the two. The fields the kept
/// one left empty are filled from the other; where both say something, the
/// kept one speaks. The other is archived, with `merged_into` set, and one
/// `partner_merge` row remembers it. A second merge of either is refused.
///
/// Bank accounts follow the same rule. Where the kept partner holds a live
/// account, the other's stay on the archived partner, so a merge never makes
/// an account a payee of the kept one unseen; where it holds none, the
/// other's move to it. The answer names each account either way.
pub async fn merge(handle: &Handle, by: &str, id: &str, other: &str) -> Result<Merged> {
    let (kept, gone) = pair(handle, id, other).await?;
    joinable(&kept, &gone)?;
    // Pressed on an assistant's card: these are the two it named, and the one
    // it said stays.
    xlarge_platform::review::agree("partners.merge", &Decision::on(id, &kept, &gone))?;

    // Files move first, and move back if the database refuses the join, so a
    // failed merge does not leave them on the partner that was not kept.
    let about_gone = format!("partner:{}", gone.id);
    let about_kept = format!("partner:{}", kept.id);
    let documents = xlarge_platform::files::about(handle, &about_gone).await?;
    for file in &documents {
        xlarge_platform::files::set_about(handle, &file.id, Some(&about_kept)).await?;
    }

    let fill = |kept: &Option<String>, gone: &Option<String>| -> Option<String> {
        kept.clone().or_else(|| gone.clone())
    };
    // An electronic address is a pair. Taking the scheme from one partner and
    // the id from the other would store a pair nobody wrote.
    let (endpoint_scheme, endpoint_id) =
        if kept.endpoint_scheme.is_some() || kept.endpoint_id.is_some() {
            (kept.endpoint_scheme.clone(), kept.endpoint_id.clone())
        } else {
            (gone.endpoint_scheme.clone(), gone.endpoint_id.clone())
        };
    let (latitude, longitude) = if kept.latitude.is_some() || kept.longitude.is_some() {
        (kept.latitude, kept.longitude)
    } else {
        (gone.latitude, gone.longitude)
    };
    // Off until chosen, so a kept partner that never opted in takes the other's.
    let auto_post = kept.auto_post || gone.auto_post;
    let theirs = bank_ids(handle, &gone.id).await?;
    let written = handle
        .guarded(
            "LET $k = type::record('partner', $kept);
             LET $g = type::record('partner', $gone);
             IF $k.merged_into != NONE OR $g.merged_into != NONE
                OR $k.archived OR $g.archived {
                 THROW '{\"code\":\"partners.merged_already\",\"field\":\"other\"}'
             };
             UPDATE $k SET
                 tax_number = $tax_number ?? tax_number,
                 email = $email ?? email,
                 phone = $phone ?? phone,
                 address = $address ?? address,
                 city = $city ?? city,
                 street = $street ?? street,
                 street_number = $street_number ?? street_number,
                 unit = $unit ?? unit,
                 zip = $zip ?? zip,
                 country = $country ?? country,
                 province = $province ?? province,
                 district = $district ?? district,
                 first_name = $first_name ?? first_name,
                 family_name = $family_name ?? family_name,
                 gln = $gln ?? gln,
                 leitweg_id = $leitweg_id ?? leitweg_id,
                 endpoint_scheme = $endpoint_scheme ?? endpoint_scheme,
                 endpoint_id = $endpoint_id ?? endpoint_id,
                 latitude = IF ($latitude ?? NONE) = NONE THEN latitude ELSE <decimal> $latitude END,
                 longitude = IF ($longitude ?? NONE) = NONE THEN longitude ELSE <decimal> $longitude END,
                 auto_post = $auto_post,
                 version = version + 1;
             -- Contacts and addresses under the merged company move with it.
             UPDATE partner SET parent = $k, version = version + 1
                 WHERE parent = $g;
             -- Tags already on the kept partner stay once.
             LET $tags = SELECT VALUE tag FROM partner_tag_link WHERE partner = $g;
             FOR $tag IN $tags {
                 IF count(SELECT VALUE id FROM partner_tag_link
                          WHERE partner = $k AND tag = $tag) = 0 {
                     CREATE partner_tag_link SET partner = $k, tag = $tag;
                 };
             };
             DELETE partner_tag_link WHERE partner = $g;
             -- The kept partner's accounts speak: where
             -- it holds a live one, the other's stay on the archived partner.
             -- Where it holds none, they move, as an empty field is filled. An
             -- IBAN the kept partner already has stays where it is: two rows
             -- with one IBAN are one account.
             IF count(SELECT VALUE id FROM partner_bank
                      WHERE partner = $k AND archived = false) = 0 {
                 LET $ibans = SELECT VALUE iban FROM partner_bank WHERE partner = $k;
                 UPDATE partner_bank SET partner = $k, version = version + 1
                     WHERE partner = $g AND iban NOT IN $ibans;
             };
             UPDATE $g SET archived = true, merged_into = $k, version = version + 1;
             CREATE partner_merge SET kept = $k, merged = $g,
                 by = type::record('app_user', $by), documents = $documents;",
        )
        .bind("kept", &kept.id)
        .bind("gone", &gone.id)
        .bind("by", by.to_string())
        .bind("documents", documents.len() as i64)
        .bind("tax_number", fill(&kept.tax_number, &gone.tax_number))
        .bind("email", fill(&kept.email, &gone.email))
        .bind("phone", fill(&kept.phone, &gone.phone))
        .bind("address", fill(&kept.address, &gone.address))
        .bind("city", fill(&kept.city, &gone.city))
        .bind("street", fill(&kept.street, &gone.street))
        .bind(
            "street_number",
            fill(&kept.street_number, &gone.street_number),
        )
        .bind("unit", fill(&kept.unit, &gone.unit))
        .bind("zip", fill(&kept.zip, &gone.zip))
        .bind("country", fill(&kept.country, &gone.country))
        .bind("province", fill(&kept.province, &gone.province))
        .bind("district", fill(&kept.district, &gone.district))
        .bind("first_name", fill(&kept.first_name, &gone.first_name))
        .bind("family_name", fill(&kept.family_name, &gone.family_name))
        .bind("gln", fill(&kept.gln, &gone.gln))
        .bind("leitweg_id", fill(&kept.leitweg_id, &gone.leitweg_id))
        .bind("endpoint_scheme", endpoint_scheme)
        .bind("endpoint_id", endpoint_id)
        .bind(
            "latitude",
            latitude.map(|value| value.normalize().to_string()),
        )
        .bind(
            "longitude",
            longitude.map(|value| value.normalize().to_string()),
        )
        .bind("auto_post", auto_post)
        .run()
        .await;
    if let Err(err) = written {
        for file in &documents {
            let _ = xlarge_platform::files::set_about(
                handle,
                &file.id,
                Some(&format!("partner:{}", gone.id)),
            )
            .await;
        }
        return Err(err);
    }
    let left_behind = bank_ids(handle, &gone.id).await?;
    let (banks_left, banks_moved) = theirs
        .into_iter()
        .partition(|bank| left_behind.contains(bank));
    Ok(Merged {
        kept: kept.id,
        merged: gone.id,
        documents: documents.len() as i64,
        banks_moved,
        banks_left,
    })
}
