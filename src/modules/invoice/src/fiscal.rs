//! Fiscal positions (spec 178): which taxes and which accounts a partner takes.
//!
//! A partner that names a position uses that one. Otherwise a position for
//! the partner's country applies, and otherwise — when the country is not
//! TR — the export position. The export position is sown: selling rates
//! become the zero rate and the line keeps exemption 301. A name or a map
//! the workspace already set is left as it is; only a missing row is added.
//!
//! Account codes are stored here and read by the ledger when it posts. This
//! module does not check that the account exists: the posting run does, and
//! names the account when it does not.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::{ids, import};

use crate::model::Invoice;

/// The position a workspace starts with. A partner abroad takes it unless
/// they, or their country, name another.
pub const EXPORT: &str = "export";

/// Exemption 301 is the one an export line already kept (spec 020). The
/// position fills it in; a workspace may name another three-digit code.
const EXPORT_EXEMPTION: &str = "301";

/// Selling rates the export position sends to the zero rate, when the
/// workspace has not mapped that rate itself.
const EXPORT_RATES: [&str; 4] = ["KDV20", "KDV10", "KDV1", "KDV0"];

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TaxMap {
    pub from_code: String,
    pub to_code: String,
    pub to_rate: Decimal,
    pub exemption_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AccountMap {
    pub from_account: String,
    pub to_account: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub id: String,
    pub name: String,
    pub country: Option<String>,
    pub abroad: bool,
    pub exemption_code: Option<String>,
    pub archived: bool,
    pub version: i64,
    pub taxes: Vec<TaxMap>,
    pub accounts: Vec<AccountMap>,
}

/// One row of the list, without its maps.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PositionRow {
    pub id: String,
    pub name: String,
    pub country: Option<String>,
    pub abroad: bool,
    pub exemption_code: Option<String>,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PositionInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: Option<i64>,
    pub name: String,
    /// Missing leaves the country as it was. Present and empty clears it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub country: Option<Option<String>>,
    #[serde(default)]
    pub abroad: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub exemption_code: Option<Option<String>>,
    #[serde(default)]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxMapInput {
    pub position: String,
    pub from_code: String,
    pub to_code: String,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub exemption_code: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMapInput {
    pub position: String,
    pub from_account: String,
    pub to_account: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Header {
    id: String,
    name: String,
    country: Option<String>,
    abroad: bool,
    exemption_code: Option<String>,
    archived: bool,
    version: i64,
}

const HEADER: &str =
    "record::id(id) AS id, name, country, abroad, exemption_code, archived, version";

/// The export position, and any of its rate maps the workspace does not
/// have yet. A position already there keeps its name, its country and its
/// maps.
pub async fn ensure(handle: &Handle) -> Result<()> {
    handle
        .guarded(
            "LET $there = (SELECT VALUE id FROM type::record('fiscal_position', $id));
             IF array::len($there) = 0 {
                 CREATE type::record('fiscal_position', $id) SET
                     name = $name, abroad = true, exemption_code = $exemption,
                     archived = false, version = 1;
             };
             FOR $from IN $rates {
                 LET $mapped = (SELECT VALUE id FROM fiscal_position_tax
                     WHERE position = type::record('fiscal_position', $id) AND from_code = $from);
                 IF array::len($mapped) = 0 {
                     CREATE fiscal_position_tax SET
                         position = type::record('fiscal_position', $id),
                         from_code = $from, to_code = 'KDV0', to_rate = 0dec,
                         exemption_code = $exemption;
                 };
             };",
        )
        .bind("id", EXPORT.to_string())
        .bind("name", "Export".to_string())
        .bind("exemption", EXPORT_EXEMPTION.to_string())
        .bind(
            "rates",
            EXPORT_RATES
                .iter()
                .map(|code| code.to_string())
                .collect::<Vec<_>>(),
        )
        .run()
        .await?;
    Ok(())
}

/// The position a document takes: the partner's own, else one for `country`,
/// else the export position when `country` is not TR.
pub async fn for_document(
    handle: &Handle,
    partner: &str,
    country: &str,
) -> Result<Option<Position>> {
    ensure(handle).await?;
    let named = crate::identity::partner_fiscal(handle, partner).await?;
    if let Some(id) = named.fiscal_position.as_deref()
        && let Some(found) = load(handle, id).await?
        && !found.archived
    {
        return Ok(Some(found));
    }
    for_country(handle, country).await
}

/// The position of a partner that names none: its country's, else the export
/// position abroad.
async fn for_country(handle: &Handle, country: &str) -> Result<Option<Position>> {
    if let Some(found) = live_for_country(handle, country).await? {
        return Ok(Some(found));
    }
    if country != "TR"
        && let Some(found) = load(handle, EXPORT).await?
        && !found.archived
    {
        return Ok(Some(found));
    }
    Ok(None)
}

/// Where a profile's account goes for this partner. Empty when no position
/// applies. The ledger substitutes these codes as it posts.
pub async fn account_maps(handle: &Handle, partner: &str) -> Result<Vec<(String, String)>> {
    // A delivery or a stocktake names no partner. There is nothing to map,
    // and an empty id is not a record the database can look up.
    if partner.trim().is_empty() {
        return Ok(Vec::new());
    }
    let fiscal = crate::identity::partner_fiscal(handle, partner).await?;
    let Some(position) = for_document(handle, partner, &fiscal.country).await? else {
        return Ok(Vec::new());
    };
    Ok(position
        .accounts
        .into_iter()
        .map(|row| (row.from_account, row.to_account))
        .collect())
}

/// The rate and the exemption a new line keeps, after the position.
pub async fn map_rate(
    handle: &Handle,
    partner: &str,
    country: &str,
    code: &str,
) -> Result<(xlarge_module_tax::published::RateRef, Option<String>)> {
    let vat = sale_rate(handle, code).await?;
    let Some(position) = for_document(handle, partner, country).await? else {
        return Ok((vat, None));
    };
    apply_position(handle, &position, vat).await
}

/// The rate [`map_rate`] gives each code, in order, the position read once.
/// `buyer` is a partner and its country. None is a partner not written yet: it
/// names no position, and it starts in TR.
pub(crate) async fn map_rates(
    handle: &Handle,
    buyer: Option<(&str, &str)>,
    codes: &[&str],
) -> Result<Vec<xlarge_module_tax::published::RateRef>> {
    let position = match buyer {
        Some((partner, country)) => for_document(handle, partner, country).await?,
        None => for_country(handle, "TR").await?,
    };
    let mut rates = Vec::with_capacity(codes.len());
    for code in codes {
        let vat = sale_rate(handle, code).await?;
        rates.push(match &position {
            Some(position) => apply_position(handle, position, vat).await?.0,
            None => vat,
        });
    }
    Ok(rates)
}

/// Why an advance without VAT has none, from the position its customer has. Its
/// rate is the one the money was paid at, so nothing else of the position is
/// taken: the price was agreed on the order.
pub(crate) async fn exempt_advance(handle: &Handle, invoice: &mut Invoice) -> Result<()> {
    let without =
        |line: &crate::model::Line| line.vat.is_zero() && line.row.exemption_code.is_none();
    if !invoice.lines.iter().any(without) {
        return Ok(());
    }
    let position =
        for_document(handle, &invoice.row.partner, &invoice.row.customer_country).await?;
    let Some(position) = position else {
        return Ok(());
    };
    for line in invoice.lines.iter_mut().filter(|line| without(line)) {
        line.row.exemption_code = position
            .taxes
            .iter()
            .filter(|map| map.to_code == line.row.vat_code)
            .find_map(|map| map.exemption_code.clone())
            .filter(|code| code != "555")
            .or_else(|| reason_of(&position));
    }
    Ok(())
}

/// Rewrite a sale draft's lines to the position. A return is left as it was
/// written. A line that withholds cannot also take an exemption.
pub async fn apply_draft(handle: &Handle, invoice: &Invoice) -> Result<()> {
    if invoice.row.kind != "sale" || invoice.row.state != "draft" {
        return Ok(());
    }
    let Some(position) =
        for_document(handle, &invoice.row.partner, &invoice.row.customer_country).await?
    else {
        return Ok(());
    };
    let mut lines = Vec::new();
    for line in &invoice.lines {
        let (dest, mut exemption) = apply_position(
            handle,
            &position,
            sale_rate(handle, &line.row.vat_code).await?,
        )
        .await?;
        // A line this position already moved is at the rate it moves to. It
        // has no map of its own there, and keeps the exemption it was given.
        let moved = !position
            .taxes
            .iter()
            .any(|map| map.from_code == line.row.vat_code)
            && position.taxes.iter().any(|map| {
                map.to_code == line.row.vat_code
                    && map
                        .exemption_code
                        .as_ref()
                        .or(position.exemption_code.as_ref())
                        == line.row.exemption_code.as_ref()
            });
        if moved {
            exemption = line.row.exemption_code.clone();
        }
        // A free sample or a full discount: a rate whose VAT comes to nought
        // on the whole invoice says why, as a zero rate does.
        if exemption.is_none()
            && dest.code == line.row.vat_code
            && comes_to_no_vat(invoice, &line.row.vat_code)
        {
            exemption = reason_of(&position);
        }
        if line.row.withholding_code.is_some() && exemption.is_some() {
            return Err(
                AppError::new("invoice.withholding_and_exemption").on_field("withholdingCode")
            );
        }
        if line.row.withholding_code.is_some() {
            continue;
        }
        let (set_formula, formula) = crate::invoices::formula_column(dest.formula.clone());
        if dest.code == line.row.vat_code
            && dest.rate == line.row.vat_rate
            && exemption == line.row.exemption_code
            && dest.declaration_tag == line.row.declaration_tag
            && dest.formula == line.row.vat_formula
        {
            continue;
        }
        lines.push(serde_json::json!({
            "id": line.row.id,
            "vat_code": dest.code,
            "vat_rate": dest.rate.to_string(),
            "exemption": exemption,
            "set_tag": dest.declaration_tag.is_some(),
            "declaration_tag": dest.declaration_tag.clone().unwrap_or_default(),
            "set_formula": set_formula,
            "vat_formula": formula,
        }));
    }
    if lines.is_empty() {
        return Ok(());
    }
    handle
        .guarded(
            "FOR $line IN $lines {
                 UPDATE type::record('invoice_line', $line.id) SET
                     vat_code = $line.vat_code,
                     vat_rate = type::decimal($line.vat_rate),
                     exemption_code = $line.exemption ?? NONE,
                     declaration_tag = IF $line.set_tag THEN $line.declaration_tag ELSE NONE END,
                     vat_formula = IF $line.set_formula THEN $line.vat_formula ELSE NONE END;
             };",
        )
        .bind("lines", lines)
        .run()
        .await?;
    Ok(())
}

pub(crate) async fn positions(handle: &Handle) -> Result<Vec<PositionRow>> {
    ensure(handle).await?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {HEADER} FROM fiscal_position ORDER BY name"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<PositionRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows)
}

pub(crate) fn available(archived: bool) -> bool {
    !archived
}

pub async fn list(handle: &Handle, page: &Page) -> Result<Listing<PositionRow>> {
    let rows = positions(handle).await?;
    let wanted = page.searched().map(import::fold);
    let rows = rows
        .into_iter()
        .filter(|row| {
            wanted.as_deref().is_none_or(|wanted| {
                import::fold(&row.name).contains(wanted)
                    || row
                        .country
                        .as_deref()
                        .is_some_and(|country| import::fold(country).contains(wanted))
            })
        })
        .collect();
    Ok(Listing::of_all(rows, page))
}

pub async fn get(handle: &Handle, id: &str) -> Result<Position> {
    ensure(handle).await?;
    load(handle, id)
        .await?
        .ok_or_else(|| AppError::not_found("invoice.no_such_fiscal_position").on_field("id"))
}

pub async fn save(handle: &Handle, input: PositionInput) -> Result<Position> {
    ensure(handle).await?;
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::new("field.required").on_field("name"));
    }
    if name.chars().count() > 80 {
        return Err(AppError::new("invoice.name_too_long").on_field("name"));
    }
    let country = match &input.country {
        None => None,
        Some(value) => Some(country_code(value.as_deref())?),
    };
    let exemption = match &input.exemption_code {
        None => None,
        Some(value) => Some(exemption_code(value.as_deref())?),
    };
    match input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        None => {
            let abroad = input.abroad.unwrap_or(false);
            let country = country.flatten();
            let exemption = exemption.flatten();
            one_way(abroad, country.as_deref())?;
            let id = ids::new_id();
            alone(handle, &id, abroad, country.as_deref()).await?;
            handle
                .guarded(
                    "CREATE type::record('fiscal_position', $id) SET
                         name = $name, country = $country ?? NONE, abroad = $abroad,
                         exemption_code = $exemption ?? NONE, archived = $archived, version = 1;",
                )
                .bind("id", id.clone())
                .bind("name", name.to_string())
                .bind("country", country)
                .bind("abroad", abroad)
                .bind("exemption", exemption)
                .bind("archived", input.archived.unwrap_or(false))
                .run()
                .await?;
            get(handle, &id).await
        }
        Some(id) => {
            let before = get(handle, id).await?;
            let version = input.version.unwrap_or(before.version);
            if version != before.version {
                return Err(AppError::conflict("invoice.stale").on_field("version"));
            }
            let abroad = input.abroad.unwrap_or(before.abroad);
            let country = match country {
                None => before.country.clone(),
                Some(value) => value,
            };
            let exemption = match exemption {
                None => before.exemption_code.clone(),
                Some(value) => value,
            };
            let archived = input.archived.unwrap_or(before.archived);
            one_way(abroad, country.as_deref())?;
            if !archived {
                alone(handle, &before.id, abroad, country.as_deref()).await?;
            }
            handle
                .guarded(
                    "UPDATE type::record('fiscal_position', $id) SET
                         name = $name, country = $country ?? NONE, abroad = $abroad,
                         exemption_code = $exemption ?? NONE, archived = $archived,
                         version = version + 1;",
                )
                .bind("id", before.id.clone())
                .bind("name", name.to_string())
                .bind("country", country)
                .bind("abroad", abroad)
                .bind("exemption", exemption)
                .bind("archived", archived)
                .run()
                .await?;
            get(handle, &before.id).await
        }
    }
}

pub async fn map_tax(handle: &Handle, input: TaxMapInput) -> Result<Position> {
    ensure(handle).await?;
    let position = get(handle, input.position.trim()).await?;
    let from = sale_rate_for_field(handle, &input.from_code, "fromCode").await?;
    let to = sale_rate_for_field(handle, &input.to_code, "toCode").await?;
    let exemption = match &input.exemption_code {
        None => position
            .taxes
            .iter()
            .find(|row| row.from_code == from.code)
            .and_then(|row| row.exemption_code.clone())
            .or(position.exemption_code.clone()),
        Some(value) => exemption_code(value.as_deref())?,
    };
    handle
        .guarded(
            "LET $position = type::record('fiscal_position', $position);
             LET $there = (SELECT VALUE id FROM fiscal_position_tax
                 WHERE position = $position AND from_code = $from);
             IF array::len($there) = 0 {
                 CREATE fiscal_position_tax SET position = $position, from_code = $from,
                     to_code = $to, to_rate = type::decimal($rate),
                     exemption_code = $exemption ?? NONE;
             } ELSE {
                 UPDATE fiscal_position_tax SET to_code = $to, to_rate = type::decimal($rate),
                     exemption_code = $exemption ?? NONE
                     WHERE position = $position AND from_code = $from;
             };",
        )
        .bind("position", position.id.clone())
        .bind("from", from.code)
        .bind("to", to.code)
        .bind("rate", to.rate.to_string())
        .bind("exemption", exemption)
        .run()
        .await?;
    get(handle, &position.id).await
}

pub async fn map_account(handle: &Handle, input: AccountMapInput) -> Result<Position> {
    ensure(handle).await?;
    let position = get(handle, input.position.trim()).await?;
    let from = account_code(&input.from_account, "fromAccount")?;
    let to = account_code(&input.to_account, "toAccount")?;
    handle
        .guarded(
            "LET $position = type::record('fiscal_position', $position);
             LET $there = (SELECT VALUE id FROM fiscal_position_account
                 WHERE position = $position AND from_account = $from);
             IF array::len($there) = 0 {
                 CREATE fiscal_position_account SET position = $position,
                     from_account = $from, to_account = $to;
             } ELSE {
                 UPDATE fiscal_position_account SET to_account = $to
                     WHERE position = $position AND from_account = $from;
             };",
        )
        .bind("position", position.id.clone())
        .bind("from", from)
        .bind("to", to)
        .run()
        .await?;
    get(handle, &position.id).await
}

/// The id of a position a partner may be given. Archived is the same as missing.
pub(crate) async fn known(handle: &Handle, id: &str) -> Result<String> {
    ensure(handle).await?;
    let found = load(handle, id).await?.ok_or_else(|| {
        AppError::not_found("invoice.no_such_fiscal_position").on_field("fiscalPosition")
    })?;
    if !available(found.archived) {
        return Err(
            AppError::not_found("invoice.no_such_fiscal_position").on_field("fiscalPosition")
        );
    }
    Ok(found.id)
}

async fn apply_position(
    handle: &Handle,
    position: &Position,
    vat: xlarge_module_tax::published::RateRef,
) -> Result<(xlarge_module_tax::published::RateRef, Option<String>)> {
    if let Some(map) = position.taxes.iter().find(|row| row.from_code == vat.code) {
        let dest = sale_rate(handle, &map.to_code).await?;
        let exemption = map
            .exemption_code
            .clone()
            .or(position.exemption_code.clone());
        return Ok((dest, exemption));
    }
    if position.abroad {
        let exemption = position
            .exemption_code
            .clone()
            .or(Some(EXPORT_EXEMPTION.to_string()));
        if vat.rate.is_zero() {
            return Ok((vat, exemption));
        }
        return Ok((sale_rate(handle, "KDV0").await?, exemption));
    }
    // A line already at zero is moved nowhere, and still has to say why.
    let exemption = if vat.rate.is_zero() {
        reason_of(position)
    } else {
        None
    };
    Ok((vat, exemption))
}

/// Whether none of the lines of one rate is charged any VAT. An advance that
/// takes back all that was charged is not that: its lines have VAT.
fn comes_to_no_vat(invoice: &Invoice, code: &str) -> bool {
    invoice
        .lines
        .iter()
        .filter(|line| line.row.vat_code == code)
        .all(|line| line.vat.is_zero())
}

/// The position's own reason for a line without VAT. 555 is none: it goes on a
/// line that has VAT.
fn reason_of(position: &Position) -> Option<String> {
    position.exemption_code.clone().filter(|code| code != "555")
}

async fn load(handle: &Handle, id: &str) -> Result<Option<Position>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {HEADER} FROM type::record('fiscal_position', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let header: Option<Header> = response.take(0).map_err(AppError::from)?;
    let Some(header) = header else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(
            "SELECT from_code, to_code, to_rate, exemption_code FROM fiscal_position_tax
                 WHERE position = type::record('fiscal_position', $id) ORDER BY from_code;
             SELECT from_account, to_account FROM fiscal_position_account
                 WHERE position = type::record('fiscal_position', $id) ORDER BY from_account;",
        )
        .bind(("id", header.id.clone()))
        .await
        .map_err(AppError::from)?;
    let taxes: Vec<TaxMap> = response.take(0).map_err(AppError::from)?;
    let accounts: Vec<AccountMap> = response.take(1).map_err(AppError::from)?;
    Ok(Some(Position {
        id: header.id,
        name: header.name,
        country: header.country,
        abroad: header.abroad,
        exemption_code: header.exemption_code,
        archived: header.archived,
        version: header.version,
        taxes,
        accounts,
    }))
}

async fn live_for_country(handle: &Handle, country: &str) -> Result<Option<Position>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM fiscal_position
                 WHERE country = $country AND archived = false ORDER BY id LIMIT 1",
        )
        .bind(("country", country.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    match ids.into_iter().next() {
        Some(id) => load(handle, &id).await,
        None => Ok(None),
    }
}

async fn alone(handle: &Handle, id: &str, abroad: bool, country: Option<&str>) -> Result<()> {
    if abroad {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM fiscal_position
                     WHERE abroad = true AND archived = false AND record::id(id) != $id ORDER BY id LIMIT 1",
            )
            .bind(("id", id.to_string()))
            .await
            .map_err(AppError::from)?;
        let taken: Vec<String> = response.take(0).map_err(AppError::from)?;
        if !taken.is_empty() {
            return Err(AppError::conflict("invoice.fiscal_abroad_taken").on_field("abroad"));
        }
    }
    if let Some(country) = country {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM fiscal_position
                     WHERE country = $country AND archived = false AND record::id(id) != $id
                     ORDER BY id LIMIT 1",
            )
            .bind(("id", id.to_string()))
            .bind(("country", country.to_string()))
            .await
            .map_err(AppError::from)?;
        let taken: Vec<String> = response.take(0).map_err(AppError::from)?;
        if !taken.is_empty() {
            return Err(AppError::conflict("invoice.fiscal_country_taken").on_field("country"));
        }
    }
    Ok(())
}

fn one_way(abroad: bool, country: Option<&str>) -> Result<()> {
    if abroad && country.is_some() {
        Err(AppError::new("invoice.fiscal_not_both").on_field("country"))
    } else {
        Ok(())
    }
}

fn country_code(value: Option<&str>) -> Result<Option<String>> {
    match value.map(str::trim).filter(|text| !text.is_empty()) {
        None => Ok(None),
        Some(code) => {
            let code = code.to_ascii_uppercase();
            if code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase()) {
                Ok(Some(code))
            } else {
                Err(AppError::new("invoice.not_a_country").on_field("country"))
            }
        }
    }
}

fn exemption_code(value: Option<&str>) -> Result<Option<String>> {
    match value.map(str::trim).filter(|text| !text.is_empty()) {
        None => Ok(None),
        Some(code) if code.len() == 3 && code.chars().all(|c| c.is_ascii_digit()) => {
            Ok(Some(code.to_string()))
        }
        Some(_) => Err(AppError::new("invoice.not_an_exemption").on_field("exemptionCode")),
    }
}

fn account_code(value: &str, field: &'static str) -> Result<String> {
    let code = value.trim();
    let mut parts = code.split('.');
    let head = parts.next().unwrap_or("");
    let shaped = head.len() == 3
        && head.chars().all(|c| c.is_ascii_digit())
        && parts.all(|part| {
            (1..=6).contains(&part.len())
                && part
                    .chars()
                    .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
        });
    if shaped {
        Ok(code.to_string())
    } else {
        Err(AppError::new("invoice.not_an_account_code").on_field(field))
    }
}

async fn sale_rate(handle: &Handle, code: &str) -> Result<xlarge_module_tax::published::RateRef> {
    sale_rate_for_field(handle, code, "vatCode").await
}

async fn sale_rate_for_field(
    handle: &Handle,
    code: &str,
    field: &str,
) -> Result<xlarge_module_tax::published::RateRef> {
    let rate = xlarge_module_tax::published::by_code(handle, code.trim())
        .await?
        .ok_or_else(|| {
            AppError::not_found("invoice.no_such_vat")
                .with("vat", code.trim())
                .on_field(field)
        })?;
    if rate.side != "sale" || rate.archived {
        return Err(AppError::new("invoice.vat_not_for_selling")
            .with("vat", &rate.code)
            .on_field(field));
    }
    Ok(rate)
}
