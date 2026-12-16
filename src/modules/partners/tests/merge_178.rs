//! Duplicate partners (spec 178, B50): a pair found by name, tax number or
//! e-mail, merged into the older partner once, with its files moved.

use rust_decimal::Decimal;
use xlarge_module_partners::actions;
use xlarge_module_partners::depth;
use xlarge_module_partners::merge;
use xlarge_module_partners::model::{Kind, NewPartner, NewPartnerBank, NewPlace};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::page::Page;

async fn ready() -> Result<(Handle, TenantId)> {
    let db = Db::in_memory().await?;
    let tenant = TenantId::parse("acme")?;
    let handle = db.tenant(&tenant).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    actions::migrate(&handle).await?;
    Ok((handle, tenant))
}

async fn partner(
    handle: &Handle,
    name: &str,
    tax: Option<&str>,
    email: Option<&str>,
) -> Result<xlarge_module_partners::model::Partner> {
    actions::create(
        handle,
        NewPartner {
            name: name.into(),
            kind: Kind::Customer,
            tax_number: tax.map(str::to_string),
            email: email.map(str::to_string),
            ..NewPartner::default()
        },
    )
    .await
}

#[tokio::test]
async fn a_duplicate_is_found_by_its_name_tax_number_or_e_mail() -> Result<()> {
    let (handle, _) = ready().await?;
    let old = partner(
        &handle,
        "Acme Kimya",
        Some("1234567890"),
        Some("info@acme.example"),
    )
    .await?;
    // A tax number is unique, so the same number is never stored twice; the
    // name and the e-mail are what a workspace can still enter twice.
    let new = partner(&handle, "  acme kimya ", None, Some("INFO@acme.example")).await?;
    let other = partner(&handle, "Another", None, Some("hello@other.example")).await?;

    let found = merge::duplicates(&handle, &Page::default()).await?.rows;
    let pair = found
        .iter()
        .find(|row| {
            (row.one == old.id && row.other == new.id) || (row.one == new.id && row.other == old.id)
        })
        .expect("the duplicate");
    assert!(pair.name);
    assert!(!pair.tax_number);
    assert!(pair.email);
    assert!(
        !found
            .iter()
            .any(|row| row.one == other.id || row.other == other.id)
    );

    // An archived partner is not proposed again.
    actions::archive(&handle, &new.id, new.version).await?;
    let found = merge::duplicates(&handle, &Page::default()).await?.rows;
    assert!(
        !found
            .iter()
            .any(|row| row.one == new.id || row.other == new.id)
    );
    Ok(())
}

/// A page compares the partners on that page. A pair written after the first
/// page is not in it, and the cursor says there is more.
#[tokio::test]
async fn duplicates_are_a_page_of_partners_not_the_whole_book() -> Result<()> {
    let (handle, _) = ready().await?;
    partner(&handle, "Only One", None, None).await?;
    partner(&handle, "Only Two", None, None).await?;
    partner(&handle, "Twin Co", None, Some("twin@example.com")).await?;
    partner(&handle, "Twin Co", None, Some("twin@example.com")).await?;
    let first = merge::duplicates(
        &handle,
        &Page {
            cursor: None,
            limit: Some(2),
            query: None,
        },
    )
    .await?;
    assert!(
        first
            .rows
            .iter()
            .all(|row| row.one_name != "Twin Co" && row.other_name != "Twin Co"),
        "the pair is past the first page"
    );
    let cursor = first.next_cursor.expect("the book did not end");
    let second = merge::duplicates(
        &handle,
        &Page {
            cursor: Some(cursor),
            limit: Some(2),
            query: None,
        },
    )
    .await?;
    assert!(
        second
            .rows
            .iter()
            .any(|row| row.one_name == "Twin Co" && row.other_name == "Twin Co"),
        "the next page holds the pair"
    );
    Ok(())
}

#[tokio::test]
async fn a_merge_keeps_the_older_partner_and_moves_its_files_once() -> Result<()> {
    let (handle, tenant) = ready().await?;
    let old = partner(&handle, "Acme Kimya", Some("1234567890"), None).await?;
    let new = partner(&handle, "ACME KIMYA", None, Some("info@acme.example")).await?;
    assert!(old.id < new.id, "the first partner's id is lower");

    // A contact and a bank account are documents this module holds. They move
    // with the file, once.
    let contact = depth::add_place(
        &handle,
        NewPlace {
            parent: new.id.clone(),
            place: "contact".into(),
            name: "Ayse Kaya".into(),
            ..NewPlace::default()
        },
    )
    .await?;
    let bank = depth::add_bank(
        &handle,
        NewPartnerBank {
            partner: new.id.clone(),
            iban: "TR33 0006 1005 1978 6457 8413 26".into(),
            holder: None,
            bic: None,
        },
    )
    .await?;

    let store = Store::in_memory();
    let file = files::attach(
        &handle,
        &store,
        &tenant,
        "somebody",
        NewAttachment {
            name: "contract.pdf",
            content_type: "application/pdf",
            bytes: b"an agreement".to_vec(),
            about: Some(format!("partner:{}", new.id)),
            retention: Retention::Ordinary,
        },
    )
    .await?;

    let by = xlarge_platform::ids::new_id();
    let merged = merge::merge(&handle, &by, &new.id, &old.id).await?;
    assert_eq!(merged.kept, old.id);
    assert_eq!(merged.merged, new.id);
    assert_eq!(merged.documents, 1);
    // The kept partner had no account, so the other's moved, and it says so.
    assert_eq!(merged.banks_moved, vec![bank.id.clone()]);
    assert!(merged.banks_left.is_empty());

    // The kept card took the e-mail the empty one did not have, and the tax
    // number it already had stayed.
    let kept = actions::get(&handle, &old.id).await?;
    assert_eq!(kept.tax_number.as_deref(), Some("1234567890"));
    assert_eq!(kept.email.as_deref(), Some("info@acme.example"));
    // The other is archived and names the kept one.
    let gone = actions::get(&handle, &new.id).await?;
    assert!(gone.archived);
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(merged_into) FROM ONLY type::record('partner', $id)")
        .bind(("id", new.id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let named: Option<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(named.as_deref(), Some(old.id.as_str()));

    // Its file moved once, and the merge row remembers it.
    let moved = files::get(&handle, &file.id).await?;
    assert_eq!(
        moved.about.as_deref(),
        Some(format!("partner:{}", old.id).as_str())
    );
    let mut response = handle
        .conn()
        .query("SELECT VALUE documents FROM partner_merge ORDER BY id LIMIT 1")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let documents: Vec<i64> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(documents, vec![1]);
    let moved_people = depth::places(&handle, &old.id).await?;
    assert!(moved_people.iter().any(|row| row.id == contact.id));
    let moved_banks = depth::banks(&handle, &old.id).await?;
    assert_eq!(moved_banks.len(), 1);
    assert_eq!(moved_banks[0].id, bank.id);
    assert!(depth::places(&handle, &new.id).await?.is_empty());
    assert!(depth::banks(&handle, &new.id).await?.is_empty());

    // The same pair again is refused, and nothing moves a second time.
    let again = merge::merge(&handle, &by, &new.id, &old.id)
        .await
        .expect_err("already merged");
    assert_eq!(again.code, "partners.merged_already");
    let after = files::get(&handle, &file.id).await?;
    assert_eq!(after.about, moved.about);
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM partner_merge")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<String> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(rows.len(), 1);
    Ok(())
}

/// What the older partner left empty is filled from the one that is archived:
/// Leitweg, the electronic address, the map pin and the posting opt-in.
#[tokio::test]
async fn a_merge_carries_the_identity_the_older_partner_left_empty() -> Result<()> {
    let (handle, _) = ready().await?;
    let older = partner(&handle, "Older Co", None, None).await?;
    let newer = actions::create(
        &handle,
        NewPartner {
            name: "Newer Co".into(),
            kind: Kind::Customer,
            email: Some("newer@example.com".into()),
            leitweg_id: Some("04011000-12345-03".into()),
            endpoint_scheme: Some("0204".into()),
            endpoint_id: Some("04011000-12345-03".into()),
            latitude: Some(Decimal::new(399, 1)),
            longitude: Some(Decimal::new(328, 1)),
            ..NewPartner::default()
        },
    )
    .await?;
    let opted = actions::set_auto_post(&handle, &newer.id, newer.version, true).await?;
    assert!(opted.auto_post);
    let by = xlarge_platform::ids::new_id();
    let merged = merge::merge(&handle, &by, &newer.id, &older.id).await?;
    assert_eq!(merged.kept, older.id);
    let kept = actions::get(&handle, &older.id).await?;
    assert_eq!(kept.leitweg_id.as_deref(), Some("04011000-12345-03"));
    assert_eq!(kept.endpoint_scheme.as_deref(), Some("0204"));
    assert_eq!(kept.endpoint_id.as_deref(), Some("04011000-12345-03"));
    assert_eq!(kept.latitude, Some(Decimal::new(399, 1)));
    assert_eq!(kept.longitude, Some(Decimal::new(328, 1)));
    assert!(kept.auto_post);
    Ok(())
}
