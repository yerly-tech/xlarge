//! The cards and codes a customer carries, and their history.

use super::{CARD_FIELDS, CODE_FIELDS, EWALLET, GIFT_CARD, HISTORY_FIELDS, bare, program};
use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::model::{
    Card, CardFilter, Code, CodeFilter, Filter, HistoryRow, NewCard, NewCode, TopUp,
};

pub async fn cards(handle: &Handle, page: Page, filter: CardFilter) -> Result<Listing<Card>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(program) = filter.program.filter(|id| !id.trim().is_empty()) {
        conditions.push("program = type::record('loyalty_program', $program)");
        binds.push((
            "program",
            serde_json::Value::String(bare(&program).to_string()),
        ));
    }
    if let Some(partner) = filter.partner.filter(|id| !id.trim().is_empty()) {
        conditions.push("partner = type::record('partner', $partner)");
        binds.push((
            "partner",
            serde_json::Value::String(bare(&partner).to_string()),
        ));
    }
    if !filter.include_inactive {
        conditions.push("active = true");
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(partner.name ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "loyalty_card",
            fields: CARD_FIELDS,
            order_by: "code",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Card| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

pub async fn card(handle: &Handle, id: &str) -> Result<Card> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {CARD_FIELDS} FROM type::record('loyalty_card', $id)
             WHERE {READ_IN}"
        ))
        .bind(("id", bare(id).to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Card> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("loyalty.no_such_card").on_field("card"))
}

pub async fn card_by_code(handle: &Handle, code: &str) -> Result<Card> {
    let current = handle.company_scope().current;
    card_in_company(handle, code, current.as_deref()).await
}

pub(super) async fn card_in_company(
    handle: &Handle,
    code: &str,
    company_id: Option<&str>,
) -> Result<Card> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {CARD_FIELDS} FROM loyalty_card
             WHERE code = $code
               AND ($company = '' OR record::id(company ?? type::record('company', 'the')) = $company)
               {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("code", code.trim().to_uppercase()))
        .bind(("company", company_id.unwrap_or_default().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Card> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("loyalty.no_such_card").on_field("code"))
}

pub async fn issue_card(handle: &Handle, input: NewCard, by: Option<&str>) -> Result<Card> {
    let program = program(handle, &input.program).await?;
    let company_id = company::write_company(handle, Some(&program.company))?;
    let (open, companies) = company::bound(handle);
    let kind = input
        .kind
        .as_deref()
        .map(|k| k.trim().to_lowercase())
        .unwrap_or_else(|| program.kind.clone());
    if !["points", GIFT_CARD, EWALLET].contains(&program.kind.as_str()) {
        return Err(AppError::new("loyalty.bad_card_kind").on_field("program"));
    }
    if kind != program.kind {
        return Err(AppError::new("loyalty.bad_card_kind").on_field("kind"));
    }
    let points = input.points.unwrap_or(0);
    let balance = input.balance_kurus.unwrap_or(0);
    if points < 0 || balance < 0 {
        return Err(AppError::new("loyalty.bad_balance").on_field("balance_kurus"));
    }
    let id = ids::new_id();
    let partner = input.partner.as_deref().map(bare).map(str::to_string);
    handle
        .guarded(format!(
            "UPSERT type::record('loyalty_present_gate', 'the') SET touched = (touched ?? 0) + 1;
             LET $text = string::uppercase(string::trim($code));
             IF array::len(SELECT VALUE id FROM loyalty_card
                   WHERE code = $text AND company = type::record('company', $company)
                     {READ_AND}) > 0
                OR array::len(SELECT VALUE id FROM loyalty_code
                   WHERE code = $text AND company = type::record('company', $company)
                     {READ_AND}) > 0 {{
                 THROW '{{\"code\":\"loyalty.card_taken\",\"field\":\"code\"}}'
             }};
             CREATE type::record('loyalty_card', $id) SET
                 company = type::record('company', $company),
                 code = $code, program = type::record('loyalty_program', $program),
                 kind = $kind, points = $points, balance_kurus = $balance,
                 partner = IF $partner = '' THEN NONE
                     ELSE type::record('partner', $partner) END;
             CREATE loyalty_history SET
                 company = type::record('company', $company),
                 program = type::record('loyalty_program', $program),
                 card = type::record('loyalty_card', $id), kind = 'issue',
                 points = $points, amount_kurus = $balance,
                 by = IF $by = '' THEN NONE
                     ELSE type::record('app_user', $by) END;",
        ))
        .bind("id", id.clone())
        .bind("company", company_id)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("code", input.code.trim().to_string())
        .bind("program", program.id)
        .bind("kind", kind)
        .bind("points", points)
        .bind("balance", balance)
        .bind("partner", partner.unwrap_or_default())
        .bind("by", by.unwrap_or_default().to_string())
        .run()
        .await?;
    card(handle, &id).await
}

pub async fn top_up(handle: &Handle, input: TopUp, by: Option<&str>) -> Result<Card> {
    let now = card(handle, &input.id).await?;
    let program = program(handle, &now.program).await?;
    let company_id = company::write_company(handle, Some(&program.company))?;
    if !matches!(now.kind.as_str(), GIFT_CARD | EWALLET) {
        return Err(AppError::new("loyalty.not_a_balance_card").on_field("id"));
    }
    let amount = input.amount_kurus;
    if amount <= 0 {
        return Err(AppError::new("loyalty.bad_amount").on_field("amount_kurus"));
    }
    handle
        .guarded(
            "LET $raised = (UPDATE type::record('loyalty_card', $id) SET
                 balance_kurus = balance_kurus + $amount, version = version + 1
             WHERE version = $version AND active = true RETURN VALUE id);
             IF array::len($raised) = 0 {
                 THROW '{\"code\":\"loyalty.stale\",\"field\":\"version\"}'
             };
             CREATE loyalty_history SET
                 company = type::record('company', $company),
                 program = (SELECT VALUE program FROM type::record('loyalty_card', $id))[0],
                 card = type::record('loyalty_card', $id), kind = 'top_up',
                 amount_kurus = $amount,
                 by = IF $by = '' THEN NONE
                     ELSE type::record('app_user', $by) END;",
        )
        .bind("id", now.id)
        .bind("company", company_id)
        .bind("version", input.version)
        .bind("amount", amount)
        .bind("by", by.unwrap_or_default().to_string())
        .run()
        .await?;
    card(handle, &input.id).await
}

// ───────────────────────────── codes ─────────────────────────────

pub async fn codes(handle: &Handle, page: Page, filter: CodeFilter) -> Result<Listing<Code>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(program) = filter.program.filter(|id| !id.trim().is_empty()) {
        conditions.push("program = type::record('loyalty_program', $program)");
        binds.push((
            "program",
            serde_json::Value::String(bare(&program).to_string()),
        ));
    }
    if !filter.include_inactive {
        conditions.push("active = true");
    }
    if !filter.include_used {
        conditions.push("used_on = NONE");
    }
    if page.searched().is_some() {
        conditions.push("fn::fold_key(code) CONTAINS fn::fold_key($query)");
    }
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "loyalty_code",
            fields: CODE_FIELDS,
            order_by: "code",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Code| Cursor::at(row.code.clone(), row.id.clone()),
    )
    .await
}

pub async fn code(handle: &Handle, id: &str) -> Result<Code> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {CODE_FIELDS} FROM type::record('loyalty_code', $id)
             WHERE {READ_IN}"
        ))
        .bind(("id", bare(id).to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Code> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("loyalty.no_such_code").on_field("code"))
}

pub async fn code_by_text(handle: &Handle, text: &str) -> Result<Code> {
    let current = handle.company_scope().current;
    code_in_company(handle, text, current.as_deref()).await
}

pub(super) async fn code_in_company(
    handle: &Handle,
    text: &str,
    company_id: Option<&str>,
) -> Result<Code> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {CODE_FIELDS} FROM loyalty_code
             WHERE code = $code
               AND ($company = '' OR record::id(company ?? type::record('company', 'the')) = $company)
               {READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("code", text.trim().to_uppercase()))
        .bind(("company", company_id.unwrap_or_default().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Code> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("loyalty.no_such_code").on_field("code"))
}

pub async fn issue_code(handle: &Handle, input: NewCode) -> Result<Code> {
    let program = program(handle, &input.program).await?;
    let company_id = company::write_company(handle, Some(&program.company))?;
    let (open, companies) = company::bound(handle);
    let percent = match input.percent {
        Some(percent) if !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&percent) => {
            return Err(AppError::new("loyalty.bad_percent").on_field("percent"));
        }
        other => other,
    };
    let id = ids::new_id();
    handle
        .guarded(format!(
            "UPSERT type::record('loyalty_present_gate', 'the') SET touched = (touched ?? 0) + 1;
             LET $text = string::uppercase(string::trim($code));
             IF array::len(SELECT VALUE id FROM loyalty_card
                   WHERE code = $text AND company = type::record('company', $company)
                     {READ_AND}) > 0
                OR array::len(SELECT VALUE id FROM loyalty_code
                   WHERE code = $text AND company = type::record('company', $company)
                     {READ_AND}) > 0 {{
                 THROW '{{\"code\":\"loyalty.code_taken\",\"field\":\"code\"}}'
             }};
             CREATE type::record('loyalty_code', $id) SET
                 company = type::record('company', $company),
                 code = $code, program = type::record('loyalty_program', $program),
                 percent = IF $has_percent THEN <decimal>$percent ELSE NONE END,
                 single_use = $single,
                 partner = IF $has_partner THEN type::record('partner', $partner) ELSE NONE END;",
        ))
        .bind("id", id.clone())
        .bind("company", company_id)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("code", input.code.trim().to_string())
        .bind("program", program.id)
        .bind("has_percent", percent.is_some())
        .bind(
            "percent",
            percent
                .map(|p| p.to_string())
                .unwrap_or_else(|| "0".to_string()),
        )
        .bind("single", input.single_use)
        .bind("has_partner", input.partner.is_some())
        .bind(
            "partner",
            input
                .partner
                .as_deref()
                .map(bare)
                .unwrap_or_default()
                .to_string(),
        )
        .run()
        .await?;
    code(handle, &id).await
}

// ───────────────────────────── history ─────────────────────────────

pub async fn history(handle: &Handle, page: Page, filter: Filter) -> Result<Listing<HistoryRow>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(card) = filter.card.or(filter.id).filter(|id| !id.trim().is_empty()) {
        conditions.push("card = type::record('loyalty_card', $card)");
        binds.push(("card", serde_json::Value::String(bare(&card).to_string())));
    }
    if let Some(code) = filter.code.filter(|id| !id.trim().is_empty()) {
        conditions.push("code = type::record('loyalty_code', $code)");
        binds.push(("code", serde_json::Value::String(bare(&code).to_string())));
    }
    if let Some(program) = filter.program.filter(|id| !id.trim().is_empty()) {
        conditions.push("program = type::record('loyalty_program', $program)");
        binds.push((
            "program",
            serde_json::Value::String(bare(&program).to_string()),
        ));
    }
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "loyalty_history",
            fields: HISTORY_FIELDS,
            order_by: "at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &HistoryRow| Cursor::at(row.at.to_rfc3339(), row.id.clone()),
    )
    .await
}
