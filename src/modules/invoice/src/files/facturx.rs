use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Identity, Invoice};

use super::Kind;
use super::shared::{money, text};
use super::written;

/// A Factur-X PDF/A-3b with `factur-x.xml` attached and the Factur-X XMP block.
pub async fn facturx_pdf(handle: &Handle, invoice: &Invoice, seller: &Identity) -> Result<Vec<u8>> {
    let xml = written(handle, invoice, seller, Kind::FacturX).await?;
    let (year, month, day) = ymd(invoice)?;
    let seller_name = text(seller.legal_name.as_deref().unwrap_or(""));
    let author = if seller_name.is_empty() {
        "Invoice".to_string()
    } else {
        seller_name
    };
    let number = invoice.row.number.as_deref().unwrap_or("");
    let buyer = invoice.row.customer_name.clone();
    let payable = money(invoice.gross - invoice.withheld);
    let title = format!("Invoice {number}");
    let bytes = typeset(&Sheet {
        xml: &xml,
        title: &title,
        seller: &author,
        buyer: &buyer,
        number,
        total: &payable,
        year,
        month,
        day,
    })?;
    facturx_xmp(bytes)
}

fn ymd(invoice: &Invoice) -> Result<(i32, u8, u8)> {
    let text = invoice
        .row
        .issued_on
        .as_deref()
        .unwrap_or(invoice.row.written_on.as_str());
    let mut parts = text.split('-');
    let year = parts.next().and_then(|part| part.parse().ok());
    let month = parts.next().and_then(|part| part.parse().ok());
    let day = parts.next().and_then(|part| part.parse().ok());
    match (year, month, day) {
        (Some(year), Some(month), Some(day)) => Ok((year, month, day)),
        _ => Err(AppError::internal("invoice.facturx_failed")),
    }
}

const TEMPLATE: &str = include_str!("../../templates/facturx.typ");

/// The human page that carries the attached Factur-X file.
struct Sheet<'a> {
    xml: &'a str,
    title: &'a str,
    seller: &'a str,
    buyer: &'a str,
    number: &'a str,
    total: &'a str,
    year: i32,
    month: u8,
    day: u8,
}

fn typeset(sheet: &Sheet<'_>) -> Result<Vec<u8>> {
    use typst::foundations::{Dict, Value};
    use typst_as_lib::TypstEngine;

    let mut input = Dict::new();
    input.insert("title".into(), Value::Str(sheet.title.into()));
    input.insert("seller".into(), Value::Str(sheet.seller.into()));
    input.insert("buyer".into(), Value::Str(sheet.buyer.into()));
    input.insert("number".into(), Value::Str(sheet.number.into()));
    input.insert("total".into(), Value::Str(sheet.total.into()));
    input.insert(
        "xml".into(),
        Value::Bytes(typst::foundations::Bytes::new(
            sheet.xml.as_bytes().to_vec(),
        )),
    );
    input.insert("year".into(), Value::Int(i64::from(sheet.year)));
    input.insert("month".into(), Value::Int(i64::from(sheet.month)));
    input.insert("day".into(), Value::Int(i64::from(sheet.day)));
    let engine = TypstEngine::builder()
        .main_file(TEMPLATE)
        .fonts(xlarge_platform::fonts::typst())
        .build();
    let document = engine.compile_with_input(input).output.map_err(|err| {
        tracing::error!(error = ?err, "the factur-x page could not be typeset");
        AppError::internal("invoice.facturx_failed")
    })?;
    let when =
        typst::foundations::Datetime::from_ymd_hms(sheet.year, sheet.month, sheet.day, 0, 0, 0)
            .ok_or_else(|| AppError::internal("invoice.facturx_failed"))?;
    let standards =
        typst_pdf::PdfStandards::new(&[typst_pdf::PdfStandard::A_3b]).map_err(|err| {
            tracing::error!(error = ?err, "pdf/a-3b was refused");
            AppError::internal("invoice.facturx_failed")
        })?;
    let options = typst_pdf::PdfOptions {
        standards,
        timestamp: Some(typst_pdf::Timestamp::new_utc(when)),
        ..typst_pdf::PdfOptions::default()
    };
    typst_pdf::pdf(&document, &options).map_err(|err| {
        tracing::error!(error = ?err, "the factur-x page could not be written");
        AppError::internal("invoice.facturx_failed")
    })
}

/// The Factur-X extension, inserted into the PDF/A metadata typst already wrote.
const FACTURX_XMP: &str = r#"<rdf:Description rdf:about="" xmlns:fx="urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#"><fx:DocumentType>INVOICE</fx:DocumentType><fx:DocumentFileName>factur-x.xml</fx:DocumentFileName><fx:Version>1.0</fx:Version><fx:ConformanceLevel>EN 16931</fx:ConformanceLevel></rdf:Description>"#;

fn facturx_xmp(pdf: Vec<u8>) -> Result<Vec<u8>> {
    let mut doc = lopdf::Document::load_mem(&pdf).map_err(|err| {
        tracing::error!(error = ?err, "the factur-x pdf could not be opened");
        AppError::internal("invoice.facturx_failed")
    })?;
    let ids: Vec<_> = doc.objects.keys().copied().collect();
    let mut done = false;
    for id in ids {
        let plain = {
            let Ok(stream) = doc.get_object(id).and_then(lopdf::Object::as_stream) else {
                continue;
            };
            let Ok(plain) = stream.get_plain_content() else {
                continue;
            };
            plain
        };
        if !plain
            .windows(b"pdfaid".len())
            .any(|window| window == b"pdfaid")
        {
            continue;
        }
        let Some(at) = plain
            .windows(b"</rdf:RDF>".len())
            .position(|window| window == b"</rdf:RDF>")
        else {
            continue;
        };
        let mut next = Vec::with_capacity(plain.len() + FACTURX_XMP.len());
        next.extend_from_slice(&plain[..at]);
        next.extend_from_slice(FACTURX_XMP.as_bytes());
        next.extend_from_slice(&plain[at..]);
        doc.get_object_mut(id)
            .and_then(lopdf::Object::as_stream_mut)
            .map_err(|_| AppError::internal("invoice.facturx_failed"))?
            .set_plain_content(next);
        done = true;
        break;
    }
    if !done {
        tracing::error!("the factur-x pdf has no pdf/a metadata");
        return Err(AppError::internal("invoice.facturx_failed"));
    }
    let mut out = Vec::new();
    doc.save_to(&mut out).map_err(|err| {
        tracing::error!(error = ?err, "the factur-x pdf could not be saved");
        AppError::internal("invoice.facturx_failed")
    })?;
    Ok(out)
}
