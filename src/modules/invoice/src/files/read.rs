/// The commercial fields a reader pulls back out of a file.
#[derive(Debug, PartialEq, Eq)]
pub struct ReadBack {
    pub number: String,
    pub currency: String,
    pub payable: String,
    pub seller: String,
    pub buyer: String,
    pub marker: String,
}

/// The Factur-X PDF, opened back up.
#[derive(Debug)]
pub struct FacturXFile {
    pub xml: String,
    pub relationship: String,
    pub xmp: String,
}

/// UBL read back: the invoice number, the currency, what is payable, the
/// two parties, and the customization.
pub fn read_ubl(xml: &str) -> Option<ReadBack> {
    let supplier = section(
        xml,
        "<cac:AccountingSupplierParty>",
        "</cac:AccountingSupplierParty>",
    )?;
    let customer = section(
        xml,
        "<cac:AccountingCustomerParty>",
        "</cac:AccountingCustomerParty>",
    )?;
    Some(ReadBack {
        number: tag(xml, "cbc:ID")?,
        currency: tag(xml, "cbc:DocumentCurrencyCode")?,
        payable: tag(xml, "cbc:PayableAmount")?,
        seller: tag(supplier, "cbc:RegistrationName")?,
        buyer: tag(customer, "cbc:RegistrationName")?,
        marker: tag(xml, "cbc:CustomizationID")?,
    })
}

/// CII read back, the same fields. The guideline is the marker.
pub fn read_cii(xml: &str) -> Option<ReadBack> {
    let document = section(xml, "<rsm:ExchangedDocument>", "</rsm:ExchangedDocument>")?;
    let agreement = section(
        xml,
        "<ram:ApplicableHeaderTradeAgreement>",
        "</ram:ApplicableHeaderTradeAgreement>",
    )?;
    let seller = section(
        agreement,
        "<ram:SellerTradeParty>",
        "</ram:SellerTradeParty>",
    )?;
    let buyer = section(agreement, "<ram:BuyerTradeParty>", "</ram:BuyerTradeParty>")?;
    Some(ReadBack {
        number: tag(document, "ram:ID")?,
        currency: tag(xml, "ram:InvoiceCurrencyCode")?,
        payable: tag(xml, "ram:DuePayableAmount")?,
        seller: tag(seller, "ram:Name")?,
        buyer: tag(buyer, "ram:Name")?,
        marker: tag(xml, "ram:ID")?,
    })
}

/// The attached `factur-x.xml`, its relationship, and the XMP metadata.
pub fn read_facturx(pdf: &[u8]) -> Option<FacturXFile> {
    let doc = lopdf::Document::load_mem(pdf).ok()?;
    let mut found: Option<(String, String)> = None;
    for object in doc.objects.values() {
        let Ok(dict) = object.as_dict() else { continue };
        let Some(name) = dict
            .get(b"UF")
            .or_else(|_| dict.get(b"F"))
            .ok()
            .and_then(pdf_text)
        else {
            continue;
        };
        if name != "factur-x.xml" {
            continue;
        }
        let relationship = dict
            .get(b"AFRelationship")
            .ok()
            .and_then(|value| value.as_name().ok())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .unwrap_or_default();
        let Some(id) = dict
            .get(b"EF")
            .ok()
            .and_then(|value| value.as_dict().ok())
            .and_then(|ef| ef.get(b"F").or_else(|_| ef.get(b"UF")).ok())
            .and_then(|value| value.as_reference().ok())
        else {
            continue;
        };
        let Some(bytes) = doc
            .get_object(id)
            .ok()
            .and_then(|value| value.as_stream().ok())
            .and_then(|stream| stream.get_plain_content().ok())
        else {
            continue;
        };
        let Ok(xml) = String::from_utf8(bytes) else {
            continue;
        };
        found = Some((xml, relationship));
        break;
    }
    let (xml, relationship) = found?;
    Some(FacturXFile {
        xml,
        relationship,
        xmp: xmp_of(&doc),
    })
}

fn section<'a>(xml: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = xml.split_once(start)?.1;
    Some(rest.split_once(end)?.0)
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}");
    let rest = xml.split_once(&open)?.1;
    let (head, body) = rest.split_once('>')?;
    if head.ends_with('/') {
        return Some(String::new());
    }
    let close = format!("</{name}>");
    Some(unescape(body.split_once(&close)?.0))
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';') else {
            out.push_str(rest);
            return out;
        };
        out.push_str(match &rest[..=end] {
            "&amp;" => "&",
            "&lt;" => "<",
            "&gt;" => ">",
            "&quot;" => "\"",
            "&apos;" => "'",
            other => other,
        });
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn pdf_text(object: &lopdf::Object) -> Option<String> {
    let bytes = object.as_str().ok()?;
    Some(
        if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
            let (pairs, _) = bytes[2..].as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
            String::from_utf16_lossy(&units)
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        },
    )
}

fn xmp_of(doc: &lopdf::Document) -> String {
    let mut out = String::new();
    for object in doc.objects.values() {
        let Ok(stream) = object.as_stream() else {
            continue;
        };
        let Ok(bytes) = stream.get_plain_content() else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        if text.contains("rdf:RDF") || text.contains("pdfaid") {
            out.push_str(&text);
        }
    }
    out
}
