//! Stock pictures (spec 192, group D): the search carries the query and the
//! attribution fields, and choosing one copies its bytes into this
//! workspace's files. Nothing the document keeps points at the library.

use std::future::Future;
use std::pin::Pin;
use std::sync::LazyLock;

use xlarge_module_documents::content::{self, Choosing, Picture, Wanted};
use xlarge_platform::error::{AppError, Result};

/// A 1×1 PNG: the smallest thing `files::attach` calls a picture.
const BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

struct Fake;

static FAKE: Fake = Fake;

impl content::Search for Fake {
    fn search<'a>(
        &'a self,
        text: &'a str,
        _limit: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Picture>>> + Send + 'a>> {
        Box::pin(async move {
            if text.contains("nothing") {
                return Ok(Vec::new());
            }
            Ok(vec![picture()])
        })
    }

    fn photo<'a>(
        &'a self,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Picture>> + Send + 'a>> {
        Box::pin(async move {
            if id == "abc123" {
                Ok(picture())
            } else {
                Err(AppError::new("documents.stock_not_found"))
            }
        })
    }

    fn download<'a>(
        &'a self,
        _picture: &'a Picture,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>>> + Send + 'a>> {
        Box::pin(async move { Ok(BYTES.to_vec()) })
    }
}

fn picture() -> Picture {
    Picture {
        id: "abc123".into(),
        description: "A red chair".into(),
        author: "Ada Lens".into(),
        author_url: "https://unsplash.example/@ada".into(),
        source_url: "https://unsplash.example/photos/abc123".into(),
        preview_url: "https://images.example/abc123-small.jpg".into(),
        download_url: "https://images.example/abc123.jpg".into(),
        width: 4000,
        height: 3000,
        licence: "Unsplash License".into(),
    }
}

static WIRED: LazyLock<()> = LazyLock::new(|| content::wire(&FAKE));

#[tokio::test]
async fn a_search_carries_its_query_and_the_attribution() -> Result<()> {
    LazyLock::force(&WIRED);
    let found = content::find(&Wanted {
        query: Some("red chair".into()),
        limit: Some(5),
    })
    .await?;
    assert!(!found.missing_key);
    assert_eq!(found.pictures.len(), 1);
    assert_eq!(found.pictures[0].author, "Ada Lens");
    assert_eq!(found.pictures[0].licence, "Unsplash License");
    let world = crate::rules::ready().await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_documents::actions::definitions())?;
    for (query, wanted) in [("red chair", 1), ("nothing", 0)] {
        let answer = registry
            .call(
                &world.owner,
                "documents.stock_images",
                serde_json::json!({"query": query}),
            )
            .await?;
        assert_eq!(
            answer["rows"].as_array().map(Vec::len),
            Some(wanted),
            "{query}"
        );
    }
    let status = registry
        .call(
            &world.owner,
            "documents.stock_images",
            serde_json::json!({"statusOnly": true}),
        )
        .await?;
    assert_eq!(status["missingKey"], false);
    assert!(status.get("rows").is_none());
    Ok(())
}

#[tokio::test]
async fn choosing_copies_the_bytes_and_keeps_the_credits() -> Result<()> {
    LazyLock::force(&WIRED);
    let world = crate::rules::ready().await?;
    let document = content::choose(
        &world.owner,
        Choosing {
            id: "abc123".into(),
            title: None,
        },
    )
    .await?;
    assert_eq!(document.row.title, "A red chair");
    assert!(document.has_file, "the picture is a document's file");
    let note = document.row.note.as_deref().unwrap_or_default();
    assert!(note.contains("Ada Lens"), "{note}");
    assert!(note.contains("Unsplash License"), "{note}");
    assert_ne!(
        document.row.reference.as_deref(),
        Some(document.row.file.as_deref().unwrap_or_default()),
        "the reference is the library's page, not the file"
    );
    let file = document.row.file.clone().expect("a file");
    let (attachment, bytes) =
        xlarge_platform::files::read(&world.handle, &world.store, &file).await?;
    assert_eq!(bytes, BYTES);
    assert_eq!(attachment.content_type, "image/png");
    Ok(())
}

#[tokio::test]
async fn an_unknown_picture_is_refused_before_any_copy() -> Result<()> {
    LazyLock::force(&WIRED);
    let world = crate::rules::ready().await?;
    assert_eq!(
        content::choose(
            &world.owner,
            Choosing {
                id: "gone".into(),
                title: None,
            },
        )
        .await
        .expect_err("not found")
        .code,
        "documents.stock_not_found"
    );
    Ok(())
}
