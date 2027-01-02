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
use crate::xml::{self, Element, unescape};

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
    /// What the file says was taken off the line. `net_kurus` is what is left
    /// after it.
    pub discount_kurus: i64,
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
    let root = xml::root(xml).ok_or_else(|| AppError::new("edocument.bad_file"))?;
    let checked = header(root)?;
    crate::rules::keeps(xml)?;
    Ok(checked)
}

/// Read an incoming file into the parts a draft keeps. A day after `today`
/// is refused. A file with no line is refused.
pub fn read_incoming(xml: &str, today: NaiveDate) -> Result<Incoming> {
    let root = xml::root(xml).ok_or_else(|| AppError::new("edocument.bad_file"))?;
    let header = header(root)?;
    let day = NaiveDate::parse_from_str(&header.day, "%Y-%m-%d")
        .map_err(|_| AppError::new("edocument.bad_day").on_field("day"))?;
    if day > today {
        return Err(AppError::new("edocument.bad_day").on_field("day"));
    }
    let supplier = root
        .first("AccountingSupplierParty/Party")
        .ok_or_else(|| AppError::new("edocument.bad_file"))?;
    // A company has its name; a person may have the two names and no other.
    let supplier_name = supplier
        .said("PartyName/Name")
        .or_else(|| {
            let person = supplier.first("Person")?;
            Some(format!(
                "{} {}",
                person.said("FirstName")?,
                person.said("FamilyName")?
            ))
        })
        .ok_or_else(|| AppError::new("edocument.bad_file").on_field("supplierName"))?;
    // A party may give its register and its branch numbers beside its tax
    // number, in any order.
    let numbers = supplier.all("PartyIdentification/ID");
    let supplier_tax = numbers
        .iter()
        .find(|id| matches!(id.attribute("schemeID"), Some("VKN" | "TCKN")))
        .or_else(|| numbers.first())
        .map(|id| id.text())
        .filter(|tax| !tax.is_empty());
    let net = root
        .first("LegalMonetaryTotal/TaxExclusiveAmount")
        .ok_or_else(|| AppError::new("edocument.bad_money").on_field("net"))?;
    let currency = net
        .attribute("currencyID")
        .filter(|code| !code.is_empty())
        .unwrap_or("TRY")
        .to_string();
    let places = xlarge_module_currency::published::iso_places(&currency);
    let vat = root
        .first("TaxTotal/TaxAmount")
        .ok_or_else(|| AppError::new("edocument.bad_money").on_field("vat"))?;
    let net_kurus = money_of(net, places, "net")?;
    let vat_kurus = money_of(vat, places, "vat")?;
    let lines = lines_of(root, places)?;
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

fn header(head: Element<'_>) -> Result<Checked> {
    if head.first("AccountingSupplierParty").is_none() {
        return Err(AppError::new("edocument.bad_file"));
    }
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

fn required(head: Element<'_>, tag: &str) -> Result<String> {
    head.said(tag)
        .ok_or_else(|| AppError::new("edocument.bad_file").on_field(tag))
}

fn lines_of(root: Element<'_>, places: u32) -> Result<Vec<IncomingLine>> {
    let mut lines = Vec::new();
    for (index, line) in (1_i64..).zip(root.all("InvoiceLine")) {
        let position = line
            .said("ID")
            .and_then(|text| text.parse::<i64>().ok())
            .unwrap_or(index);
        // The line's taxes, its delivery and its item's origin have names too.
        let name = line
            .said("Item/Name")
            .ok_or_else(|| AppError::new("edocument.bad_file").on_field("name"))?;
        let qty = line
            .said("InvoicedQuantity")
            .and_then(|text| decimal(&text))
            .filter(|qty| !qty.is_sign_negative())
            .ok_or_else(|| AppError::new("edocument.bad_file").on_field("qty"))?;
        let net = line
            .first("LineExtensionAmount")
            .ok_or_else(|| AppError::new("edocument.bad_money").on_field("net"))?;
        let mut discount_kurus = 0_i64;
        for change in line.all("AllowanceCharge") {
            if change.said("ChargeIndicator").as_deref() == Some("false")
                && let Some(amount) = change.first("Amount")
            {
                discount_kurus = discount_kurus
                    .checked_add(money_of(amount, places, "discount")?)
                    .ok_or_else(|| AppError::new("edocument.bad_money").on_field("discount"))?;
            }
        }
        let vat_kurus = match line.first("TaxTotal/TaxAmount") {
            Some(vat) => money_of(vat, places, "vat")?,
            None => 0,
        };
        lines.push(IncomingLine {
            position,
            name,
            qty,
            discount_kurus,
            net_kurus: money_of(net, places, "net")?,
            vat_kurus,
        });
    }
    Ok(lines)
}

/// A negative amount is refused.
fn money_of(amount: Element<'_>, places: u32, field: &str) -> Result<i64> {
    Some(amount.text())
        .filter(|text| !text.starts_with('-'))
        .and_then(|text| minor(&text, places))
        .ok_or_else(|| AppError::new("edocument.bad_money").on_field(field))
}

/// An amount of a file in whole minor units of its currency. None is a text
/// that is no number, and a number larger than an amount is kept in.
pub(crate) fn minor(text: &str, places: u32) -> Option<i64> {
    decimal(text)?
        .round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero)
        .checked_mul(Decimal::from(10_i64.pow(places)))?
        .to_i64()
}

/// A number as the schema of these files writes one: digits, a point and a
/// sign. The reader of decimals would take `1_000` as well.
pub(crate) fn decimal(text: &str) -> Option<Decimal> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'+' | b'-'))
        .then(|| Decimal::from_str(text).ok())?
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
