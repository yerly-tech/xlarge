//! A delivery note's file (spec 163).
//!
//! The note is written once and is not edited to make the file. The file's
//! UUID is the note's own id, so writing it twice gives the same file. Its
//! number is a series on the fiscal identity: three letters, the year and
//! nine digits, the shape an invoice already uses. The letters start as
//! `EIR`. The note keeps its `IRS-` number, and the PDF stays the PDF.
//!
//! The dated UBL-TR despatch package is not in this repository. These names
//! are this product's. The file is not an authority e-despatch, and no authority
//! element name is guessed. The seller is the fiscal identity that is
//! stored. A workspace without that identity, or a field nobody has set,
//! is left empty: the tenant's name and the customer's name are not put
//! in its place. A note with no lines is refused.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::series;

use crate::delivery::{self, Delivery};

/// The series the file's number is counted from. The letters are not the
/// prefix: they are read from the fiscal identity when the number is taken,
/// the way an invoice's are.
const SERIES: &str = "stock.delivery_file";

/// What the file prints of the seller. Empty where nothing is stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct StoredSeller {
    legal_name: String,
    tax_number: String,
    tax_office: String,
    address: String,
    city: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ById {
    id: String,
}

/// The note's id as a UUID: the ULID's 128 bits, grouped 8-4-4-4-12.
pub fn uuid_of(id: &str) -> String {
    let bits = ulid::Ulid::from_string(id).map(|ulid| ulid.0).unwrap_or(0);
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn tag(name: &str, value: &str) -> String {
    format!("<{name}>{}</{name}>", esc(value))
}

/// The seller that is stored, or an empty one. The workspace's display name
/// is not a seller, and neither is the customer.
async fn stored_seller(ctx: &Ctx) -> Result<StoredSeller> {
    if !ctx.workspace_has("invoice") {
        return Ok(StoredSeller::default());
    }
    let found = xlarge_module_invoice::published::seller(ctx.handle()).await?;
    Ok(StoredSeller {
        legal_name: found.legal_name.unwrap_or_default(),
        tax_number: found.tax_number.unwrap_or_default(),
        tax_office: found.tax_office.unwrap_or_default(),
        address: found.address.unwrap_or_default(),
        city: found.city.unwrap_or_default(),
    })
}

/// The three letters, or `EIR` where the fiscal identity is not on.
async fn letters_of(ctx: &Ctx) -> Result<String> {
    if !ctx.workspace_has("invoice") {
        return Ok("EIR".into());
    }
    xlarge_module_invoice::published::despatch_letters(ctx.handle()).await
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure_fixed(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: String::new(),
            padding: 9,
            reset: series::Reset::Yearly,
            show_period: false,
        },
    )
    .await
    .map(|_| ())
}

async fn number_of(ctx: &Ctx, id: &str, shipped_on: &str) -> Result<String> {
    let handle = ctx.handle();
    let letters = letters_of(ctx).await?;
    the_series(handle).await?;
    let period = shipped_on
        .get(..4)
        .ok_or_else(|| AppError::internal("stock.despatch_number"))?
        .to_owned();
    let take = series::taking(SERIES, &period, "sequence")?;
    // One writer at a time, and the read is inside the same transaction as
    // the take: a second download finds the number the first one stored and
    // takes none.
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, SERIES, &period, async {
        handle
            .conn()
            .query("SELECT VALUE number FROM stock_despatch_file")
            .await?
            .check()
    })
    .await?;
    let mut committed = handle
        .guarded(format!(
            "LET $had = (SELECT VALUE number FROM type::record('stock_despatch_file', $id))[0];
             IF $had = NONE {{
                 {take}
                 LET $made = $letters + $year + $sequence;
                 CREATE type::record('stock_despatch_file', $id) SET
                     delivery = type::record('stock_delivery', $id),
                     number = $made;
             }};
             RETURN (SELECT VALUE number FROM type::record('stock_despatch_file', $id))[0];"
        ))
        .bind("id", id.to_string())
        .bind("letters", letters)
        .bind("year", period)
        .run()
        .await?;
    committed
        .answer::<Option<String>>()?
        .ok_or_else(|| AppError::internal("stock.despatch_number"))
}

/// The file, from the note and the stored seller. The same note and the same
/// seller give the same bytes, because the number is stored the first time.
fn document(note: &Delivery, seller: &StoredSeller, number: &str) -> String {
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    x += r#"<delivery-note xmlns="urn:yerly:xlarge:delivery-note:1">"#;
    x += &tag("uuid", &uuid_of(&note.id));
    x += &tag("number", number);
    x += &tag("code", &note.code);
    x += &tag("shipped-on", &note.shipped_on);
    x += "<seller>";
    x += &tag("legal-name", &seller.legal_name);
    x += &tag("tax-number", &seller.tax_number);
    x += &tag("tax-office", &seller.tax_office);
    x += &tag("address", &seller.address);
    x += &tag("city", &seller.city);
    x += "</seller>";
    x += "<customer>";
    x += &tag("name", &note.partner_name);
    x += "</customer><lines>";
    for line in &note.lines {
        x += "<line>";
        x += &format!("<position>{}</position>", line.position);
        x += &tag("description", &line.description);
        x += &tag("sku", &line.sku);
        x += &tag("batch", line.lot.as_deref().unwrap_or(""));
        x += &tag("place", &line.place);
        x += &format!("<qty>{}</qty>", line.qty.normalize());
        x += &tag("unit", line.unit.as_deref().unwrap_or(""));
        x += "</line>";
    }
    x += "</lines></delivery-note>";
    x
}

/// The download: the note's lines, and the file the export route hands over.
pub async fn download(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let note = delivery::delivery(ctx.handle(), id).await?;
    if note.lines.is_empty() {
        return Err(AppError::new("stock.despatch_needs_lines").on_field("lines"));
    }
    let seller = stored_seller(ctx).await?;
    let number = number_of(ctx, &note.id, &note.shipped_on).await?;
    let xml = document(&note, &seller, &number);
    Ok(serde_json::json!({
        "rows": note.lines,
        "printed": { "xml": xml, "filename": format!("{number}.xml") },
    }))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![ActionDef {
        name: "stock.delivery_file",
        permission: "stock.read",
        kind: ActionKind::Read,
        confirm: false,
        script_safe: false,
        summary: "A delivery note as its file: the note's id, the fiscal series, the stored seller",
        personal: &[],
        handler: |ctx, input| {
            Box::pin(async move {
                let at: ById = xlarge_platform::wire::read(input)?;
                download(&ctx, &at.id).await
            })
        },
    }]
}
