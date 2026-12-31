use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};

use super::{TILL_FIELDS, stale};
use crate::model::{NewTill, Till, TillChange};

// ─────────────────────────────── tills ───────────────────────────────

pub async fn till(handle: &Handle, id: &str) -> Result<Till> {
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "SELECT {TILL_FIELDS} FROM type::record('pos_till', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Till> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("pos.no_such_till"))
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Purpose {
    Session,
    Sale,
}

impl Purpose {
    fn needs_open(self) -> bool {
        matches!(self, Self::Sale)
    }

    pub(super) fn check_session(self, is_open: bool) -> Result<()> {
        if self.needs_open() != is_open {
            let code = if self.needs_open() {
                "pos.no_open_session"
            } else {
                "pos.session_open"
            };
            return Err(AppError::new(code).on_field("till"));
        }
        Ok(())
    }
}

pub async fn tills(handle: &Handle, page: Page) -> Result<Listing<Till>> {
    tills_for(handle, page, None).await
}

pub(crate) async fn tills_for(
    handle: &Handle,
    page: Page,
    purpose: Option<Purpose>,
) -> Result<Listing<Till>> {
    let mut filter: Vec<&'static str> = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    let mut binds = page.query_binds();
    if let Some(purpose) = purpose {
        // open_key is the schema's unique till link while a session is open.
        // Both tables are read on the same company session.
        filter.push("active = true AND (id IN (SELECT VALUE open_key FROM pos_session WHERE open_key != NONE)) = $needs_open");
        binds.push(("needs_open", serde_json::json!(purpose.needs_open())));
    }
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "pos_till",
            fields: TILL_FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Till| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

/// A till over a shelf: an internal place stock keeps for the till's company.
pub async fn add_till(handle: &Handle, input: NewTill) -> Result<Till> {
    let company = company::write_company(handle, None)?;
    let shelf = xlarge_module_stock::published::shelf_in_company(handle, &input.shelf, &company)
        .await?
        .ok_or_else(|| AppError::not_found("pos.no_such_shelf").on_field("shelf"))?;
    let limit = input.discount_limit.unwrap_or(Decimal::ZERO);
    if !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&limit) {
        return Err(AppError::new("pos.bad_discount_limit").on_field("discount_limit"));
    }
    let percent = input.discount_percent.unwrap_or(Decimal::ZERO);
    if !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&percent) {
        return Err(AppError::new("pos.bad_discount").on_field("discount_percent"));
    }
    let product = discount_product_of(handle, input.discount_product.as_deref()).await?;
    let template = sms_template_of(input.sms_template.as_deref())?;
    let id = ids::new_id();
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM pos_till WHERE name_key = fn::fold_key($name)) > 0 {
                 THROW '{\"code\":\"pos.till_taken\",\"field\":\"name\"}'
             };
             CREATE type::record('pos_till', $id) SET name = $name, shelf = $shelf,
                 discount_limit = <decimal>$limit,
                 discount_percent = <decimal>$percent,
                 discount_product = IF $set_product THEN type::record('product', $product) ELSE NONE END,
                 sms_template = IF $set_template THEN $template ELSE NONE END,
                 company = type::record('company', $company);
             CREATE type::record('pos_display', $id) SET till = type::record('pos_till', $id);",
        )
        .bind("id", &id)
        .bind("name", input.name.trim())
        .bind("shelf", shelf)
        .bind("limit", limit.to_string())
        .bind("percent", percent.to_string())
        .bind("set_product", product.is_some())
        .bind("product", product.unwrap_or_default())
        .bind("set_template", template.is_some())
        .bind("template", template.unwrap_or_default())
        .bind("company", &company)
        .run()
        .await?;
    till(handle, &id).await
}

pub async fn change_till(handle: &Handle, change: TillChange) -> Result<Till> {
    if let Some(limit) = change.discount_limit
        && !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&limit)
    {
        return Err(AppError::new("pos.bad_discount_limit").on_field("discount_limit"));
    }
    if let Some(percent) = change.discount_percent
        && !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&percent)
    {
        return Err(AppError::new("pos.bad_discount").on_field("discount_percent"));
    }
    let (set_product, clear_product, product) =
        named_or_cleared(change.discount_product.as_deref());
    if set_product {
        discount_product_of(handle, Some(&product)).await?;
    }
    let (set_template, clear_template, template) =
        match sms_template_of(change.sms_template.as_deref())? {
            Some(text) => (true, false, text),
            None if change
                .sms_template
                .as_deref()
                .is_some_and(|text| text.trim().is_empty()) =>
            {
                (false, true, String::new())
            }
            None => (false, false, String::new()),
        };
    let version = match change.version {
        Some(version) => version,
        None => till(handle, &change.id).await?.version,
    };
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "UPDATE type::record('pos_till', $id) SET
                 name = IF $set_name THEN $name ELSE name END,
                 active = IF $set_active THEN $active ELSE active END,
                 discount_limit = IF $set_limit THEN <decimal>$limit ELSE discount_limit END,
                 discount_percent = IF $set_percent THEN <decimal>$percent ELSE discount_percent END,
                 discount_product = IF $clear_product THEN NONE
                     ELSE IF $set_product THEN type::record('product', $product)
                     ELSE discount_product END,
                 sms_template = IF $clear_template THEN NONE
                     ELSE IF $set_template THEN $template
                     ELSE sms_template END,
                 version = version + 1
             WHERE version = $version{READ_AND} RETURN {TILL_FIELDS}"
        ))
        .bind(("id", change.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("version", version))
        .bind(("set_name", change.name.is_some()))
        .bind(("name", change.name.unwrap_or_default().trim().to_string()))
        .bind(("set_active", change.active.is_some()))
        .bind(("active", change.active.unwrap_or(true)))
        .bind(("set_limit", change.discount_limit.is_some()))
        .bind((
            "limit",
            change.discount_limit.unwrap_or(Decimal::ZERO).to_string(),
        ))
        .bind(("set_percent", change.discount_percent.is_some()))
        .bind((
            "percent",
            change
                .discount_percent
                .unwrap_or(Decimal::ZERO)
                .to_string(),
        ))
        .bind(("set_product", set_product))
        .bind(("clear_product", clear_product))
        .bind(("product", product))
        .bind(("set_template", set_template))
        .bind(("clear_template", clear_template))
        .bind(("template", template))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Till> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| stale(&change.id))
}

/// A product id, or nothing. An empty string clears a stored product.
fn named_or_cleared(value: Option<&str>) -> (bool, bool, String) {
    match value.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => (true, false, bare_id(text)),
        None if value.is_some() => (false, true, String::new()),
        None => (false, false, String::new()),
    }
}

fn bare_id(id: &str) -> String {
    id.rsplit_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or(id)
        .trim()
        .to_string()
}

/// The discount product, when the till names one. A missing product is refused.
async fn discount_product_of(handle: &Handle, id: Option<&str>) -> Result<Option<String>> {
    let Some(id) = id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let id = bare_id(id);
    let found = xlarge_module_products::published::by_id(handle, &id).await?;
    if found.is_none() {
        return Err(AppError::not_found("pos.no_discount_product").on_field("discount_product"));
    }
    Ok(Some(id))
}

const SMS_PLACEHOLDERS: [&str; 4] = ["code", "amount", "currency", "till"];

/// The till's SMS, trimmed. Empty is none. A placeholder outside the four, or
/// a text longer than one short message, is refused.
fn sms_template_of(value: Option<&str>) -> Result<Option<String>> {
    let Some(text) = value.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > 500 {
        return Err(AppError::new("pos.bad_sms_template").on_field("sms_template"));
    }
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        let inside = &after[..close];
        if !inside.is_empty() && inside.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
            if !SMS_PLACEHOLDERS.contains(&inside) {
                return Err(AppError::new("pos.bad_sms_template")
                    .with("placeholder", inside.to_string())
                    .on_field("sms_template"));
            }
            rest = &after[close + 1..];
        } else {
            rest = after;
        }
    }
    Ok(Some(text.to_string()))
}
