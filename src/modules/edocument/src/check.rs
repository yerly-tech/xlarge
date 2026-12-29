//! A check of the UBL-TR 1.2 file `invoice` already writes (spec 184).
//!
//! This module does not number an invoice again and it does not write
//! `invoice`'s tables. It reads the file: the profile, the type, the parties'
//! amounts, and the lines of an incoming one. A file this product writes is
//! also held to GIB's own rules (`rules`); an incoming one is somebody
//! else's, already passed by the integrator, and is only read.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use serde::Serialize;
use std::str::FromStr;

use xlarge_platform::error::{AppError, Result};

use crate::company::TaxNumber;

/// Profiles the invoice file writes.
const PROFILES: [&str; 5] = [
    "TEMELFATURA",
    "TICARIFATURA",
    "KAMU",
    "IHRACAT",
    "EARSIVFATURA",
];

/// Types the invoice file writes.
const TYPES: [&str; 6] = [
    "SATIS",
    "IADE",
    "TEVKIFAT",
    "TEVKIFATIADE",
    "ISTISNA",
    "IHRACKAYITLI",
];

/// What a check of a file answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    pub customization: String,
    pub profile: String,
    pub type_code: String,
    pub number: String,
    pub uuid: String,
    pub day: String,
}

/// One line read off an incoming file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingLine {
    pub position: i64,
    pub name: String,
    pub qty: Decimal,
    pub net_kurus: i64,
    pub vat_kurus: i64,
}

/// An incoming file, as a draft can keep it. The bytes are not part of this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    pub header: Checked,
    pub supplier_name: String,
    pub supplier_tax: Option<String>,
    pub currency: String,
    pub places: u32,
    pub net_kurus: i64,
    pub vat_kurus: i64,
    pub lines: Vec<IncomingLine>,
}

/// Check the file. A profile or a type the invoice file does not write is
/// refused, and so is a file that breaks one of GIB's rules, with what is
/// missing named. The day is not compared with today: a check is of the file.
pub fn check(xml: &str) -> Result<Checked> {
    let checked = header(xml)?;
    crate::rules::keeps(xml)?;
    Ok(checked)
}

/// Read an incoming file into the parts a draft keeps. A day after `today`
/// is refused. A file with no line is refused.
pub fn read_incoming(xml: &str, today: NaiveDate) -> Result<Incoming> {
    let header = header(xml)?;
    let day = NaiveDate::parse_from_str(&header.day, "%Y-%m-%d")
        .map_err(|_| AppError::new("edocument.bad_day").on_field("day"))?;
    if day > today {
        return Err(AppError::new("edocument.bad_day").on_field("day"));
    }
    let supplier = between(
        xml,
        "<cac:AccountingSupplierParty>",
        "</cac:AccountingSupplierParty>",
    )
    .ok_or_else(|| AppError::new("edocument.bad_file"))?;
    // A company has its name; a person may have the two names and no other, and
    // the next `Name` in the party is the country's.
    let supplier_name = between(supplier, "<cac:PartyName>", "</cac:PartyName>")
        .and_then(|name| first_text(name, "Name"))
        .or_else(|| {
            let person = between(supplier, "<cac:Person>", "</cac:Person>")?;
            Some(format!(
                "{} {}",
                first_text(person, "FirstName")?,
                first_text(person, "FamilyName")?
            ))
        })
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| AppError::new("edocument.bad_file").on_field("supplierName"))?;
    let supplier_tax = first_text(supplier, "ID").filter(|tax| !tax.is_empty());
    let before_lines = slice_before(xml, "<cac:InvoiceLine").unwrap_or(xml);
    let (currency, net_text) = tagged(before_lines, "TaxExclusiveAmount")
        .ok_or_else(|| AppError::new("edocument.bad_money").on_field("net"))?;
    let places = xlarge_module_currency::published::iso_places(&currency);
    let (_, vat_text) = tagged(before_lines, "TaxAmount")
        .ok_or_else(|| AppError::new("edocument.bad_money").on_field("vat"))?;
    let net_kurus = minor(&net_text, places)
        .map_err(|_| AppError::new("edocument.bad_money").on_field("net"))?;
    let vat_kurus = minor(&vat_text, places)
        .map_err(|_| AppError::new("edocument.bad_money").on_field("vat"))?;
    let lines = lines_of(xml, places)?;
    if lines.is_empty() {
        return Err(AppError::new("edocument.bad_file").on_field("lines"));
    }
    Ok(Incoming {
        header,
        supplier_name,
        supplier_tax,
        currency,
        places,
        net_kurus,
        vat_kurus,
        lines,
    })
}

/// The numbers a file gives for its buyer: a tax or an identity number, a
/// VAT number, an electronic address. Each is of the country the buyer's
/// address names, where it names one.
pub(crate) fn buyer_numbers(xml: &str) -> Vec<TaxNumber> {
    let Some(buyer) = between(
        xml,
        "<cac:AccountingCustomerParty>",
        "</cac:AccountingCustomerParty>",
    ) else {
        return Vec::new();
    };
    let country = between(buyer, "<cac:Country>", "</cac:Country>")
        .and_then(|country| first_text(country, "IdentificationCode"));
    let mut numbers = Vec::new();
    for tag in ["<cbc:ID", "<cbc:CompanyID", "<cbc:EndpointID"] {
        for rest in buyer.split(tag).skip(1) {
            if let Some((_, text)) = rest.split_once('>')
                && rest.starts_with(['>', ' '])
            {
                let (tag, _) = rest.split_once('>').unwrap_or_default();
                // The tax authority's two kinds of number say their own country.
                let turkish = tag.contains("\"VKN\"") || tag.contains("\"TCKN\"");
                numbers.push(TaxNumber::new(
                    text.split('<').next().unwrap_or(""),
                    if turkish {
                        Some("TR")
                    } else {
                        country.as_deref()
                    },
                ));
            }
        }
    }
    numbers
}

fn header(xml: &str) -> Result<Checked> {
    let head = slice_before(xml, "<cac:AccountingSupplierParty>")
        .ok_or_else(|| AppError::new("edocument.bad_file"))?;
    let customization = required(head, "CustomizationID")?;
    if !matches!(customization.as_str(), "TR1.2" | "TR1.2.1") {
        return Err(AppError::new("edocument.bad_file").on_field("customization"));
    }
    let profile = required(head, "ProfileID")?;
    if !PROFILES.contains(&profile.as_str()) {
        return Err(AppError::new("edocument.bad_profile").on_field("profile"));
    }
    let type_code = required(head, "InvoiceTypeCode")?;
    if !TYPES.contains(&type_code.as_str()) {
        return Err(AppError::new("edocument.bad_type").on_field("type"));
    }
    let number = required(head, "ID")?;
    let uuid = required(head, "UUID")?;
    let day = required(head, "IssueDate")?;
    if NaiveDate::parse_from_str(&day, "%Y-%m-%d").is_err() {
        return Err(AppError::new("edocument.bad_day").on_field("day"));
    }
    Ok(Checked {
        customization,
        profile,
        type_code,
        number,
        uuid,
        day,
    })
}

fn required(xml: &str, tag: &str) -> Result<String> {
    first_text(xml, tag)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .ok_or_else(|| AppError::new("edocument.bad_file").on_field(tag))
}

fn lines_of(xml: &str, places: u32) -> Result<Vec<IncomingLine>> {
    let mut rest = xml;
    let mut lines = Vec::new();
    let mut index = 0i64;
    while let Some(at) = rest.find("<cac:InvoiceLine") {
        let from = &rest[at..];
        let Some(end) = from.find("</cac:InvoiceLine>") else {
            return Err(AppError::new("edocument.bad_file").on_field("lines"));
        };
        let body = &from[..end];
        index += 1;
        let position = first_text(body, "ID")
            .and_then(|text| text.parse::<i64>().ok())
            .unwrap_or(index);
        let name = first_text(body, "Name")
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| AppError::new("edocument.bad_file").on_field("name"))?;
        let qty_text = first_text(body, "InvoicedQuantity")
            .ok_or_else(|| AppError::new("edocument.bad_file").on_field("qty"))?;
        let qty = Decimal::from_str_exact(qty_text.trim())
            .map_err(|_| AppError::new("edocument.bad_file").on_field("qty"))?;
        if qty.is_sign_negative() {
            return Err(AppError::new("edocument.bad_file").on_field("qty"));
        }
        let (_, net_text) = tagged(body, "LineExtensionAmount")
            .ok_or_else(|| AppError::new("edocument.bad_money").on_field("net"))?;
        let net_kurus = minor(&net_text, places)
            .map_err(|_| AppError::new("edocument.bad_money").on_field("net"))?;
        let vat_kurus = match tagged(body, "TaxAmount") {
            Some((_, text)) => minor(&text, places)
                .map_err(|_| AppError::new("edocument.bad_money").on_field("vat"))?,
            None => 0,
        };
        lines.push(IncomingLine {
            position,
            name,
            qty,
            net_kurus,
            vat_kurus,
        });
        rest = &from[end + "</cac:InvoiceLine>".len()..];
    }
    Ok(lines)
}

/// Whole minor units of the invoice currency. A negative amount is refused.
fn minor(text: &str, places: u32) -> std::result::Result<i64, ()> {
    let amount = Decimal::from_str(text.trim()).map_err(|_| ())?;
    if amount.is_sign_negative() {
        return Err(());
    }
    let rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    let minor = rounded
        .checked_mul(Decimal::from(10_i64.pow(places)))
        .ok_or(())?;
    minor.to_i64().ok_or(())
}

fn slice_before<'a>(xml: &'a str, marker: &str) -> Option<&'a str> {
    xml.find(marker).map(|at| &xml[..at])
}

fn between<'a>(xml: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let at = xml.find(start)?;
    let from = &xml[at + start.len()..];
    let stop = from.find(end)?;
    Some(&from[..stop])
}

fn first_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<cbc:{tag}");
    let at = xml.find(&open)?;
    let rest = &xml[at + open.len()..];
    let boundary = rest
        .chars()
        .next()
        .is_some_and(|c| c == '>' || c.is_whitespace() || c == '/');
    if !boundary {
        return None;
    }
    let gt = rest.find('>')?;
    if rest.as_bytes().get(gt.wrapping_sub(1)) == Some(&b'/') {
        return Some(String::new());
    }
    let body = &rest[gt + 1..];
    let close = format!("</cbc:{tag}>");
    let end = body.find(&close)?;
    Some(unescape(body[..end].trim()))
}

fn tagged(xml: &str, tag: &str) -> Option<(String, String)> {
    let open = format!("<cbc:{tag}");
    let at = xml.find(&open)?;
    let rest = &xml[at + open.len()..];
    let gt = rest.find('>')?;
    let head = &rest[..gt];
    let body = &rest[gt + 1..];
    let close = format!("</cbc:{tag}>");
    let end = body.find(&close)?;
    let text = unescape(body[..end].trim());
    let currency = head
        .split("currencyID=\"")
        .nth(1)
        .and_then(|after| after.split('"').next())
        .filter(|code| !code.is_empty())
        .unwrap_or("TRY")
        .to_string();
    Some((currency, text))
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let (decoded, skip) = if let Some(stripped) = after.strip_prefix("&amp;") {
            ("&", after.len() - stripped.len())
        } else if let Some(stripped) = after.strip_prefix("&lt;") {
            ("<", after.len() - stripped.len())
        } else if let Some(stripped) = after.strip_prefix("&gt;") {
            (">", after.len() - stripped.len())
        } else if let Some(stripped) = after.strip_prefix("&quot;") {
            ("\"", after.len() - stripped.len())
        } else if let Some(stripped) = after.strip_prefix("&apos;") {
            ("'", after.len() - stripped.len())
        } else {
            out.push('&');
            rest = &rest[at + 1..];
            continue;
        };
        out.push_str(decoded);
        rest = &after[skip..];
    }
    out.push_str(rest);
    out
}
