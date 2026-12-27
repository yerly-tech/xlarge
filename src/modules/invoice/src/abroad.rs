//! What a sale to a customer abroad is, to the tax authority.
//!
//! Goods leave through customs, and their invoice takes the export scenario:
//! it is addressed to the customs administration and names the delivery terms,
//! how the goods travel and each line's customs code.
//!
//! A service does not pass customs. The authority's own questions and answers
//! on its general communique 509 say so (question 6): the invoice of a service
//! sold abroad is an e-Archive one, and to a buyer in a free zone who is an
//! e-invoice user a basic or a commercial one of type ISTISNA, never the
//! export scenario. Its exemption is 302, the export of a service, where goods
//! take 301 (UBL-TR code lists 1.44, the full exemptions). An advance is the
//! same: nothing has passed customs when it is paid. Its answers on export
//! invoices keep the export scenario to goods with a customs declaration, and
//! put an invoice with goods and a service on it with the goods.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Invoice;

/// The exemption of goods sold abroad.
pub(crate) const GOODS: &str = "301";
/// The exemption of a service sold abroad.
pub(crate) const SERVICE: &str = "302";

/// The number a customer abroad has on an invoice that names it in the place
/// of a Turkish tax number: ten twos, as the authority's guides give it.
pub(crate) const NO_TURKISH_NUMBER: &str = "2222222222";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sold {
    Goods,
    Service,
    Advance,
}

impl Sold {
    /// As the invoice keeps it (`sold_abroad`).
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Goods => "goods",
            Self::Service => "service",
            Self::Advance => "advance",
        }
    }

    /// The exemption a line keeps. One a person named stays; the export
    /// position's own is the goods', and a service has another.
    pub(crate) fn exemption(self, named: Option<String>) -> String {
        match (self, named) {
            (Self::Service, None) => SERVICE.into(),
            (Self::Service, Some(code)) if code == GOODS => SERVICE.into(),
            (_, Some(code)) => code,
            (_, None) => GOODS.into(),
        }
    }
}

/// What this invoice sells abroad. None at home, and for a return.
///
/// A line's product says whether it is goods. A line with no product is what
/// the rest of the draft says it is: goods when the draft names how they are
/// delivered, a service when its exemption is a service's. When nothing says,
/// it is asked, because the two take different files and different numbers.
pub(crate) async fn sold(handle: &Handle, invoice: &Invoice) -> Result<Option<Sold>> {
    let row = &invoice.row;
    if row.customer_country == "TR" || row.kind == "return" {
        return Ok(None);
    }
    if row.kind == "down_payment" {
        return Ok(Some(Sold::Advance));
    }
    let mut unsaid = None;
    for line in &invoice.lines {
        if line.row.line_kind != "product" {
            continue;
        }
        let product = match &line.row.product {
            Some(sku) => xlarge_module_products::published::by_sku(handle, sku).await?,
            None => None,
        };
        match product {
            Some(product) => {
                let kind = xlarge_module_products::published::kind_of(handle, &product.id).await?;
                if kind.as_deref() != Some("service") {
                    return Ok(Some(Sold::Goods));
                }
            }
            None if line.row.exemption_code.as_deref() == Some(SERVICE) => {}
            None => unsaid = unsaid.or(Some(&line.row.description)),
        }
    }
    let Some(line) = unsaid else {
        return Ok(Some(Sold::Service));
    };
    if row.incoterm.is_some() || row.transport_mode.is_some() {
        return Ok(Some(Sold::Goods));
    }
    Err(AppError::new("invoice.file_needs_goods_or_service")
        .with("line", line)
        .on_field("lines"))
}
