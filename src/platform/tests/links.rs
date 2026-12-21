//! A short link counts its opens and stores nothing of who opened it (spec 178).

use std::path::Path;

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::identity;
use xlarge_platform::links::{self, NewLink};
use xlarge_platform::page::Page;

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok(handle)
}

fn link(url: &str, title: Option<&str>) -> NewLink {
    NewLink {
        url: url.into(),
        title: title.map(str::to_string),
        source: None,
        medium: None,
        campaign: None,
    }
}

#[tokio::test]
async fn two_opens_count_as_two_and_an_unknown_code_counts_nothing() -> Result<()> {
    let handle = ready().await?;
    let made = links::create(&handle, link("https://example.com/a", Some("Offer"))).await?;
    assert_eq!(made.clicks, 0);
    assert_eq!(made.code.len(), 8);
    assert_eq!(made.title.as_deref(), Some("Offer"));

    assert_eq!(
        links::open(&handle, &made.code).await?.as_deref(),
        Some("https://example.com/a")
    );
    assert_eq!(
        links::open(&handle, &made.code.to_ascii_uppercase())
            .await?
            .as_deref(),
        Some("https://example.com/a")
    );
    assert_eq!(links::open(&handle, "no-such").await?, None);

    let listed = links::list(&handle, &Page::default()).await?;
    assert_eq!(listed.rows.len(), 1);
    assert_eq!(listed.rows[0].clicks, 2);
    Ok(())
}

#[tokio::test]
async fn a_link_must_be_a_web_address() -> Result<()> {
    let handle = ready().await?;
    for bad in [
        "javascript:alert(1)",
        "notaurl",
        "file:///etc/passwd",
        "https://user:secret@example.com/a",
        "",
        "https://",
    ] {
        let err = links::create(&handle, link(bad, None))
            .await
            .expect_err(bad);
        assert_eq!(err.code, "links.not_a_web_address", "{bad}");
        assert_eq!(err.field.as_deref(), Some("url"));
    }
    let kept = links::create(&handle, link("http://example.com/a?b=1", Some("   "))).await?;
    assert!(kept.title.is_none());
    assert_eq!(
        links::open(&handle, &kept.code).await?.as_deref(),
        Some("http://example.com/a?b=1")
    );
    Ok(())
}

#[tokio::test]
async fn a_campaign_link_opens_with_its_source_and_still_counts() -> Result<()> {
    let handle = ready().await?;
    let made = links::create(
        &handle,
        NewLink {
            url: "https://example.com/a?b=1#offer".into(),
            title: None,
            source: Some("newsletter".into()),
            medium: Some("e mail".into()),
            campaign: Some("spring".into()),
        },
    )
    .await?;
    assert_eq!(
        links::open(&handle, &made.code).await?.as_deref(),
        Some(
            "https://example.com/a?b=1&utm_source=newsletter&utm_medium=e%20mail&utm_campaign=spring#offer"
        )
    );
    let listed = links::list(&handle, &Page::default()).await?;
    assert_eq!(listed.rows[0].clicks, 1);
    assert_eq!(listed.rows[0].source.as_deref(), Some("newsletter"));
    Ok(())
}

#[test]
fn the_table_keeps_a_count_and_no_visitor() {
    let schema = identity::SCHEMA;
    let start = schema
        .find("DEFINE TABLE OVERWRITE short_link")
        .expect("short_link");
    let rest = &schema[start..];
    let end = rest
        .find("\n-- recompute")
        .expect("the table sits above recompute");
    let table = rest[..end].to_ascii_lowercase();
    assert!(table.contains("permissions for select full"), "{table}");
    assert!(table.contains("clicks"));
    assert!(!table.contains("define field overwrite ip"));
    for word in ["peer", "visitor", "user_agent", "remote_addr", "forwarded"] {
        assert!(!table.contains(word), "{word} in {table}");
    }
}

#[test]
fn the_public_opener_is_not_given_the_connection() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/server/src/short_link.rs");
    let source =
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    for word in ["ConnectInfo", "SocketAddr", "client_header", "x-forwarded"] {
        assert!(!source.contains(word), "{word} is named in the opener");
    }
}

fn page_of(limit: u32, cursor: Option<String>) -> Page {
    Page {
        cursor,
        limit: Some(limit),
        query: None,
    }
}

#[tokio::test]
async fn the_list_reaches_a_row_past_five_hundred() -> Result<()> {
    let handle = ready().await?;
    let mut made = Vec::new();
    for n in 0..502 {
        let url = format!("https://example.com/{n}");
        made.push(links::create(&handle, link(&url, None)).await?.id);
    }
    let mut seen = Vec::new();
    let mut cursor = None;
    // 502 rows at 200 a page end on the third page; ten is a ceiling, not a guess.
    for _ in 0..10 {
        let listed = links::list(&handle, &page_of(200, cursor)).await?;
        seen.extend(listed.rows.into_iter().map(|row| row.id));
        cursor = listed.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none(), "the list still had a next page after ten");
    assert_eq!(seen.len(), 502, "every link is on some page");
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 502, "no link is on two pages");
    for id in &made {
        assert!(seen.contains(id), "{id} was never listed");
    }
    Ok(())
}

#[tokio::test]
async fn a_link_made_between_two_pages_does_not_repeat_a_row() -> Result<()> {
    let handle = ready().await?;
    for n in 0..5 {
        let url = format!("https://example.com/{n}");
        links::create(&handle, link(&url, None)).await?;
    }
    let first = links::list(&handle, &page_of(2, None)).await?;
    assert_eq!(first.rows.len(), 2);
    links::create(&handle, link("https://example.com/new", None)).await?;
    let second = links::list(&handle, &page_of(2, first.next_cursor.clone())).await?;
    let third = links::list(&handle, &page_of(2, second.next_cursor.clone())).await?;
    let mut ids: Vec<String> = first
        .rows
        .iter()
        .chain(&second.rows)
        .chain(&third.rows)
        .map(|row| row.id.clone())
        .collect();
    assert_eq!(ids.len(), 5, "the five that existed, each once");
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 5, "no row repeats");
    assert!(third.next_cursor.is_none());
    Ok(())
}

#[tokio::test]
async fn a_search_finds_by_code_address_or_title_and_skips_a_link_without_a_title() -> Result<()> {
    let handle = ready().await?;
    links::create(&handle, link("https://example.com/plain", None)).await?;
    links::create(&handle, link("https://example.com/b", Some("Spring Offer"))).await?;
    let page = Page {
        query: Some("spring".into()),
        limit: Some(10),
        cursor: None,
    };
    assert_eq!(links::list(&handle, &page).await?.rows.len(), 1);
    let page = Page {
        query: Some("example.com/plain".into()),
        limit: Some(10),
        cursor: None,
    };
    assert_eq!(links::list(&handle, &page).await?.rows.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_small_link_search_pages_in_created_at_and_id_order() -> Result<()> {
    let handle = ready().await?;
    handle
        .conn()
        .query(
            "CREATE short_link:a SET code = 'aaaaaaaa', url = 'https://example.com/a',
                 created_at = d'2026-01-02T00:00:00Z';
             CREATE short_link:b SET code = 'bbbbbbbb', url = 'https://example.com/b',
                 created_at = d'2026-01-02T00:00:00Z';
             CREATE short_link:c SET code = 'cccccccc', url = 'https://example.com/c',
                 created_at = d'2026-01-01T00:00:00Z';",
        )
        .await?
        .check()?;

    let mut page = Page {
        query: Some("example.com".into()),
        limit: Some(1),
        cursor: None,
    };
    for expected in ["bbbbbbbb", "aaaaaaaa", "cccccccc"] {
        let listed = links::list(&handle, &page).await?;
        assert_eq!(listed.rows.len(), 1);
        assert_eq!(listed.rows[0].code, expected);
        page.cursor = listed.next_cursor;
    }
    assert!(page.cursor.is_none());
    Ok(())
}
