use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{Centre, CentreChange, NewCentre};

use super::CENTRE_FIELDS;

// ─────────────────────────── work centres ────────────────────────────

pub async fn centres(handle: &Handle, page: Page) -> Result<Listing<Centre>> {
    let mut filter: Vec<&'static str> = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(name) CONTAINS fn::fold_key($query))");
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "mfg_centre",
            fields: CENTRE_FIELDS,
            order_by: "code",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        {
            let mut binds = page.query_binds();
            company::extend_binds(handle, &mut binds);
            binds
        },
        |row: &Centre| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

pub async fn centre(handle: &Handle, id: &str) -> Result<Centre> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {CENTRE_FIELDS} FROM type::record('mfg_centre', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Centre> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("manufacturing.no_such_centre"))
}

pub(super) async fn centre_by_code(handle: &Handle, code: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!("SELECT VALUE record::id(id) FROM mfg_centre WHERE code_key = fn::fold_key($code) {READ_AND} ORDER BY id LIMIT 1"))
        .bind(("code", code.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("manufacturing.no_such_centre").on_field("centre"))
}

pub async fn add_centre(handle: &Handle, input: NewCentre) -> Result<Centre> {
    let company_id = company::write_company(handle, None)?;
    if input.rate < Decimal::ZERO {
        return Err(AppError::new("manufacturing.bad_rate").on_field("rate"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "IF array::len(SELECT VALUE id FROM mfg_centre WHERE code_key = fn::fold_key($code)
                 AND company = type::record('company', $company)) > 0 {
                 THROW '{\"code\":\"manufacturing.centre_taken\",\"field\":\"code\"}'
             };
             CREATE type::record('mfg_centre', $id) SET company = type::record('company', $company),
                 code = $code, name = $name,
                 rate = <decimal>$rate, minutes_a_day = $minutes ?? NONE;",
        )
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("code", input.code.trim())
        .bind("name", input.name.trim())
        .bind("rate", input.rate.to_string())
        .bind("minutes", input.minutes_a_day)
        .run()
        .await?;
    centre(handle, &id).await
}

pub async fn update_centre(handle: &Handle, change: CentreChange) -> Result<Centre> {
    let before = centre(handle, &change.id).await?;
    company::write_company(handle, Some(&before.company))?;
    if change.rate.is_some_and(|rate| rate < Decimal::ZERO) {
        return Err(AppError::new("manufacturing.bad_rate").on_field("rate"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('mfg_centre', $id) SET
                 name = $name ?? name,
                 rate = IF $rate THEN <decimal>$rate ELSE rate END,
                 minutes_a_day = $minutes ?? minutes_a_day,
                 active = $active ?? active,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("name", tidy(change.name))
        .bind("rate", change.rate.map(|rate| rate.to_string()))
        .bind("minutes", change.minutes_a_day)
        .bind("active", change.active)
        .run()
        .await?;
    centre(handle, &change.id).await
}
