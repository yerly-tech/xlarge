use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::ledger::{self, MOVED};

use super::defaults::{RATE_GAIN, RATE_LOSS, defaults};

/// One line of a profile: a side, which amount of the document, the account's
/// code, and whether it carries the document's partner.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLine {
    pub position: i64,
    pub side: String,
    pub amount: String,
    pub account: String,
    pub partner: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// `sale.home`.
    pub id: String,
    pub lines: Vec<ProfileLine>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileChange {
    /// The profile's key.
    pub id: String,
    /// The version read, when a screen has one.
    #[serde(default)]
    pub version: Option<i64>,
    /// Which line, from one.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
    /// The account's code.
    pub account: String,
}

/// Sown once: a profile already there is left as the owner set it.
pub async fn seed(handle: &Handle) -> Result<usize> {
    let mut added = 0;
    for (key, lines) in defaults() {
        let mut response = handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM type::record('posting_profile', $key)")
            .bind(("key", key.to_string()))
            .await
            .map_err(AppError::from)?;
        let there: Option<String> = response.take(0).map_err(AppError::from)?;
        if there.is_some() {
            continue;
        }
        let lines: Vec<serde_json::Value> = lines
            .into_iter()
            .map(|(side, amount, account, partner)| {
                serde_json::json!({ "side": side, "amount": amount, "account": account, "partner": partner })
            })
            .collect();
        handle
            .guarded("CREATE type::record('posting_profile', $key) SET lines = $lines;")
            .bind("key", key.to_string())
            .bind("lines", lines)
            .run()
            .await?;
        added += 1;
    }
    // A workspace that already had these profiles keeps the account the
    // owner named on the partner line, and gains the withheld line with no
    // account. A profile that already has that line is left as it is.
    ensure_withholding_lines(handle).await?;
    ensure_return_rate_lines(handle).await?;
    Ok(added)
}

/// The profiles a sale, price note or return posts by. Each gains one withheld line.
const WITHHOLDING_PROFILES: [&str; 9] = [
    "sale.home",
    "sale.abroad",
    "credit.price",
    "credit.price.abroad",
    "debit.note",
    "debit.note.abroad",
    "return.invoice",
    "return.slip",
    "return.supplier",
];

/// Append the empty withheld line on the partner side. Older profiles
/// may still call the partner amount `gross` instead of `owed`. One partner line, so the
/// counts the balance rule checks stay as they were.
async fn ensure_withholding_lines(handle: &Handle) -> Result<()> {
    for key in WITHHOLDING_PROFILES {
        let found = match profile(handle, key).await {
            Ok(found) => found,
            Err(_) => continue,
        };
        if found.lines.iter().any(|line| line.amount == "withheld") {
            continue;
        }
        let partners: Vec<&ProfileLine> = found
            .lines
            .iter()
            .filter(|line| line.partner && matches!(line.amount.as_str(), "gross" | "owed"))
            .collect();
        let Some(partner) = partners.first().filter(|_| partners.len() == 1) else {
            continue;
        };
        let side = partner.side.clone();
        let mut lines: Vec<serde_json::Value> = found
            .lines
            .iter()
            .map(|line| {
                let amount = if line.partner && line.amount == "gross" {
                    "owed"
                } else {
                    line.amount.as_str()
                };
                serde_json::json!({
                    "side": line.side,
                    "amount": amount,
                    "account": line.account,
                    "partner": line.partner,
                })
            })
            .collect();
        lines.push(serde_json::json!({
            "side": side,
            "amount": "withheld",
            "account": "",
            "partner": false,
        }));
        rewrite_lines(handle, &found, lines).await?;
    }
    Ok(())
}

/// Where the supplier return still credits its stock account with the IADE's
/// whole net, name that amount `other`, what the goods took off the stock,
/// and add the lines of the rate's gain and loss. The accounts the owner named
/// stay, and so does every line's number.
async fn ensure_return_rate_lines(handle: &Handle) -> Result<()> {
    let found = profile(handle, "return.supplier").await?;
    let has = |amount: &str| found.lines.iter().any(|line| line.amount == amount);
    if has("gain") || has("loss") || !has("net") {
        return Ok(());
    }
    let mut lines: Vec<serde_json::Value> = found
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "side": line.side,
                "amount": if line.amount == "net" { "other" } else { line.amount.as_str() },
                "account": line.account,
                "partner": line.partner,
            })
        })
        .collect();
    for (side, amount, account) in [("credit", "gain", RATE_GAIN), ("debit", "loss", RATE_LOSS)] {
        lines.push(serde_json::json!({
            "side": side, "amount": amount, "account": account, "partner": false,
        }));
    }
    rewrite_lines(handle, &found, lines).await
}

/// A profile's lines replaced, if nobody changed it since it was read.
async fn rewrite_lines(
    handle: &Handle,
    found: &Profile,
    lines: Vec<serde_json::Value>,
) -> Result<()> {
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('posting_profile', $key) SET
                 lines = $lines, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{MOVED}' }};"
        ))
        .bind("key", found.id.clone())
        .bind("lines", lines)
        .bind("version", found.version)
        .run()
        .await
        .map(|_| ())
}

const PROFILE_FIELDS: &str = "record::id(id) AS id, \
     array::map(lines, |$line, $at| { position: $at + 1, side: $line.side, amount: $line.amount, \
         account: $line.account, partner: $line.partner }) AS lines, version";

pub async fn profile(handle: &Handle, key: &str) -> Result<Profile> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROFILE_FIELDS} FROM type::record('posting_profile', $key)"
        ))
        .bind(("key", key.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Profile> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("accounting.no_such_profile").on_field("id"))
}

pub async fn profiles(handle: &Handle) -> Result<Vec<Profile>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROFILE_FIELDS} FROM posting_profile ORDER BY id"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One line's account changed: from then on, never for an entry already
/// written.
pub async fn update_profile(ctx: &Ctx, change: ProfileChange) -> Result<Profile> {
    let handle = ctx.handle();
    let found = profile(handle, &change.id).await?;
    if change
        .version
        .is_some_and(|version| version != found.version)
    {
        return Err(AppError::conflict("accounting.stale").on_field("version"));
    }
    let at = usize::try_from(change.position - 1)
        .ok()
        .filter(|at| *at < found.lines.len())
        .ok_or_else(|| AppError::new("accounting.no_such_line").on_field("position"))?;
    let account = ledger::by_code(handle, &change.account)
        .await?
        .ok_or_else(|| AppError::not_found("accounting.no_such_account").on_field("account"))?;
    if account.archived {
        return Err(AppError::new("accounting.account_archived")
            .with("code", &account.code)
            .on_field("account"));
    }
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('posting_profile', $key) SET
                 lines[$at].account = $account, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{MOVED}' }};"
        ))
        .bind("key", found.id.clone())
        .bind("at", at)
        .bind("account", account.code)
        .bind("version", found.version)
        .run()
        .await?;
    profile(handle, &found.id).await
}
