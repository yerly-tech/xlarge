//! A product feed for published shop listings that carry a price (spec 179, gap B22).
//!
//! The price is the listing's own, in the workspace's currency at its places.
//! A listing with no price is left out. A draft is left out. The
//! product page does not show this price. When the workspace counts stock,
//! availability is that product's on hand. Otherwise a priced listing is
//! offered, and the feed does not ask the stock tables.

use rust_decimal::Decimal;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::model::ShopListing;
use crate::shop;
use crate::tender::Tender;

struct Offered {
    item: ShopListing,
    availability: String,
}

/// Google Merchant XML for the priced, published listings.
///
/// `counted` is true when the workspace has stock. Only then is on hand read.
pub async fn xml(handle: &Handle, origin: &str, counted: bool, tender: &Tender) -> Result<String> {
    Ok(xml_of(&priced(handle, counted).await?, origin, tender))
}

/// The same rows as CSV. The header is the feed's own names.
pub async fn csv(handle: &Handle, origin: &str, counted: bool, tender: &Tender) -> Result<String> {
    Ok(csv_of(&priced(handle, counted).await?, origin, tender))
}

fn xml_of(items: &[Offered], origin: &str, tender: &Tender) -> String {
    let mut body = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <rss version=\"2.0\" xmlns:g=\"http://base.google.com/ns/1.0\">\n\
         <channel>\n",
    );
    for offered in items {
        let item = &offered.item;
        let Some(price) = item.price_kurus else {
            continue;
        };
        body.push_str("<item>");
        tag(&mut body, "g:id", &item.sku);
        tag(&mut body, "g:title", &item.name);
        tag(&mut body, "g:description", describe(item));
        tag(&mut body, "g:link", &link(origin, &item.slug));
        if let Some(image) = image_of(origin, item) {
            tag(&mut body, "g:image_link", &image);
        }
        tag(&mut body, "g:availability", &offered.availability);
        tag(&mut body, "g:price", &tender.text(price));
        body.push_str("</item>\n");
    }
    body.push_str("</channel>\n</rss>\n");
    body
}

fn csv_of(items: &[Offered], origin: &str, tender: &Tender) -> String {
    let mut body = String::from("id,title,description,link,image_link,availability,price\n");
    for offered in items {
        let item = &offered.item;
        let Some(price) = item.price_kurus else {
            continue;
        };
        let image = image_of(origin, item).unwrap_or_default();
        body.push_str(&row(&[
            &item.sku,
            &item.name,
            describe(item),
            &link(origin, &item.slug),
            &image,
            &offered.availability,
            &tender.text(price),
        ]));
        body.push('\n');
    }
    body
}

async fn priced(handle: &Handle, counted: bool) -> Result<Vec<Offered>> {
    let rows = shop::catalogue(handle).await?;
    let mut out = Vec::new();
    for item in rows {
        if item.price_kurus.is_none() {
            continue;
        }
        let availability = if counted {
            let qty = xlarge_module_stock::published::on_hand(handle, &item.product).await?;
            if qty > Decimal::ZERO {
                "in_stock"
            } else {
                "out_of_stock"
            }
        } else {
            "in_stock"
        };
        out.push(Offered {
            item,
            availability: availability.to_string(),
        });
    }
    Ok(out)
}

fn describe(item: &ShopListing) -> &str {
    item.description.as_deref().unwrap_or(item.name.as_str())
}

fn link(origin: &str, slug: &str) -> String {
    format!("{}/shop/{slug}", origin.trim_end_matches('/'))
}

fn image_of(origin: &str, item: &ShopListing) -> Option<String> {
    let src = item.images.iter().find(|src| {
        let src = src.trim();
        src.starts_with("https://") || src.starts_with("http://") || src.starts_with('/')
    })?;
    if src.starts_with('/') {
        Some(format!("{}{src}", origin.trim_end_matches('/')))
    } else {
        Some(src.clone())
    }
}

fn tag(body: &mut String, name: &str, value: &str) {
    body.push('<');
    body.push_str(name);
    body.push('>');
    body.push_str(&escape(value));
    body.push_str("</");
    body.push_str(name);
    body.push('>');
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn row(cells: &[&str]) -> String {
    cells
        .iter()
        .map(|cell| {
            if cell.contains([',', '"', '\n']) {
                format!("\"{}\"", cell.replace('"', "\"\""))
            } else {
                (*cell).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}
