//! What another module may ask of the ledger (contract rule 10): whether an
//! account is in the chart and in use, for a bank account that names the one
//! its money sits in (spec 028), and the name and kind a load must not
//! rewrite (spec 164). An opening entry is one balanced journal entry.

use rust_decimal::Decimal;

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

/// Purchase implements this so the daily job can enter a held bill without
/// accounting depending on purchase (spec 196, ADR 0050).
pub use crate::autopost::DueBills;

/// The chart has the account and it is not archived.
pub async fn account_in_use(handle: &Handle, code: &str) -> Result<bool> {
    Ok(crate::ledger::by_code(handle, code)
        .await?
        .is_some_and(|account| !account.archived))
}

/// An account another module may look at and must not rename: its name and
/// its kind, or nothing when the code is not in the chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRef {
    pub name: String,
    pub kind: String,
}

/// The account a code names, folded the way the chart stores a code.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<AccountRef>> {
    Ok(crate::ledger::by_code(handle, code)
        .await?
        .map(|account| AccountRef {
            name: account.name,
            kind: account.kind,
        }))
}

/// Add an account the chart does not have yet (spec 164). The ledger refuses
/// a code it already holds and a code that is not the chart's shape, and it
/// does not rename an account that is already there.
pub async fn add_account(
    ctx: &xlarge_platform::context::Ctx,
    code: &str,
    name: &str,
    kind: &str,
) -> Result<String> {
    let made = crate::ledger::add_account(
        ctx,
        crate::model::NewAccount {
            code: code.to_string(),
            name: name.to_string(),
            kind: kind.to_string(),
        },
    )
    .await?;
    Ok(made.id)
}

/// Whether a month is closed. A payment dated in it is refused (spec 142).
/// The caller asks `Ctx::workspace_has("accounting")` first.
pub async fn month_is_closed(handle: &Handle, period: &str) -> Result<bool> {
    crate::ledger::closed(handle, period).await
}

/// One line of an opening entry. The account is a code. The partner is an id.
pub struct OpeningLine {
    pub account: String,
    pub partner: Option<String>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub note: Option<String>,
}

/// One balanced journal entry, source `manual`. A closed month is refused
/// and the entry is not written (spec 164).
pub async fn add_entry(
    ctx: &Ctx,
    day: &str,
    description: &str,
    lines: Vec<OpeningLine>,
) -> Result<String> {
    add_entry_posted(ctx, day, description, lines, None).await
}

/// What [`add_entry_once`] found or wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Once {
    /// This call wrote the entry.
    Written(String),
    /// The key already names an entry with the same lines.
    Same(String),
    /// The key already names an entry whose lines differ; nothing was written.
    Differs(String),
}

/// The same balanced entry, written once under `posting`: a key the caller
/// made from what it loads, such as one company's opening day. The ledger
/// keeps one entry per key, so a second call, at the same moment or after a
/// stop between the write and the caller's own record of it, writes nothing
/// and answers the entry the first one wrote. A closed month is refused as
/// [`add_entry`] refuses it.
pub async fn add_entry_once(
    ctx: &Ctx,
    posting: &str,
    day: &str,
    description: &str,
    lines: Vec<OpeningLine>,
) -> Result<Once> {
    let asked = line_marks(&lines);
    if let Some(entry) = crate::ledger::posted_under(ctx.handle(), posting).await? {
        return compared(ctx, entry, &asked).await;
    }
    match add_entry_posted(ctx, day, description, lines, Some(posting.to_string())).await {
        Ok(made) => Ok(Once::Written(made)),
        // The other call won the key: its entry is this one, if the lines agree.
        Err(err) => match crate::ledger::posted_under(ctx.handle(), posting).await? {
            Some(entry) => compared(ctx, entry, &asked).await,
            None => Err(err),
        },
    }
}

/// The entry already posted under `posting`, if any. A caller whose key
/// changed looks under its earlier key before [`add_entry_once`] posts under
/// the new one: the ledger never changes an entry, its key included.
pub async fn posted_under(handle: &Handle, posting: &str) -> Result<Option<String>> {
    crate::ledger::posted_under(handle, posting).await
}

/// A line as the ledger keeps it: account code, partner, debit, credit, note.
type LineMark = (String, Option<String>, Decimal, Decimal, Option<String>);

fn line_mark(
    account: &str,
    partner: Option<&str>,
    debit: Decimal,
    credit: Decimal,
    note: Option<&str>,
) -> LineMark {
    let text = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    (
        account.trim().to_ascii_uppercase(),
        text(partner),
        debit.normalize(),
        credit.normalize(),
        text(note),
    )
}

fn line_marks(lines: &[OpeningLine]) -> Vec<LineMark> {
    let mut marks: Vec<LineMark> = lines
        .iter()
        .map(|line| {
            line_mark(
                &line.account,
                line.partner.as_deref(),
                line.debit.max(Decimal::ZERO),
                line.credit.max(Decimal::ZERO),
                line.note.as_deref(),
            )
        })
        .collect();
    marks.sort();
    marks
}

async fn compared(ctx: &Ctx, entry: String, asked: &[LineMark]) -> Result<Once> {
    let found = crate::ledger::entry(ctx.handle(), &entry).await?;
    let mut kept: Vec<LineMark> = found
        .lines
        .iter()
        .map(|line| {
            line_mark(
                &line.account,
                line.partner.as_deref(),
                line.debit,
                line.credit,
                line.note.as_deref(),
            )
        })
        .collect();
    kept.sort();
    Ok(if kept == asked {
        Once::Same(entry)
    } else {
        Once::Differs(entry)
    })
}

async fn add_entry_posted(
    ctx: &Ctx,
    day: &str,
    description: &str,
    lines: Vec<OpeningLine>,
    posting: Option<String>,
) -> Result<String> {
    let made = crate::ledger::add_entry_posted(
        ctx,
        crate::model::NewEntry {
            year_end: None,
            day: Some(day.to_string()),
            description: description.to_string(),
            lines: lines
                .into_iter()
                .map(|line| crate::model::NewLine {
                    account: line.account,
                    partner: line.partner,
                    debit: (line.debit > Decimal::ZERO).then_some(line.debit),
                    credit: (line.credit > Decimal::ZERO).then_some(line.credit),
                    note: line.note,
                })
                .collect(),
        },
        posting,
    )
    .await?;
    Ok(made.id)
}

/// The chart template this build ships, and how many accounts it holds.
/// A country package loads it through this door (spec 186) and does not
/// keep a second copy of the accounts.
pub use crate::chart::{LEN, Loaded, TEMPLATE};

/// Add every account of the template that the workspace does not have.
/// A code already there keeps its name and its kind.
pub async fn load_chart(handle: &Handle, template: &str) -> Result<Loaded> {
    crate::chart::load(handle, template).await
}

/// Post a provider's fee on the profile the workspace named (spec 185).
///
/// Only lines whose amount word is `fee` are used, each for `fee`. No account
/// number is chosen here. There is nothing to post — `Ok(None)`, not an error
/// — when the profile is missing, it names no fee line, a fee line has no
/// account, a side is not debit or credit, or the fee lines do not balance.
/// The document posting run does not treat `fee` as an amount of the document.
pub async fn post_fee(
    ctx: &Ctx,
    profile: &str,
    day: &str,
    description: &str,
    fee: Decimal,
) -> Result<Option<String>> {
    post_fee_under(ctx, profile, day, description, fee, None).await
}

/// The same fee, posted once under `posting`: a key the caller made from
/// what was paid, such as one settlement. The ledger keeps one entry per
/// key, so a second call, at the same moment or after a stop in the middle,
/// writes nothing and answers the entry the first one wrote.
pub async fn post_fee_once(
    ctx: &Ctx,
    posting: &str,
    profile: &str,
    day: &str,
    description: &str,
    fee: Decimal,
) -> Result<Option<String>> {
    if let Some(entry) = crate::ledger::posted_under(ctx.handle(), posting).await? {
        return Ok(Some(entry));
    }
    match post_fee_under(ctx, profile, day, description, fee, Some(posting)).await {
        Ok(made) => Ok(made),
        // The other call won the key: its entry is this fee's.
        Err(err) => match crate::ledger::posted_under(ctx.handle(), posting).await? {
            Some(entry) => Ok(Some(entry)),
            None => Err(err),
        },
    }
}

async fn post_fee_under(
    ctx: &Ctx,
    profile: &str,
    day: &str,
    description: &str,
    fee: Decimal,
    posting: Option<&str>,
) -> Result<Option<String>> {
    if fee <= Decimal::ZERO {
        return Ok(None);
    }
    let found = match crate::posting::profile(ctx.handle(), profile).await {
        Ok(found) => found,
        Err(err) if err.code == "accounting.no_such_profile" => return Ok(None),
        Err(err) => return Err(err),
    };
    let lines: Vec<_> = found
        .lines
        .iter()
        .filter(|line| line.amount == "fee")
        .collect();
    if lines.is_empty() || lines.iter().any(|line| line.account.trim().is_empty()) {
        return Ok(None);
    }
    let mut debits = Decimal::ZERO;
    let mut credits = Decimal::ZERO;
    let mut opening = Vec::new();
    for line in lines {
        match line.side.as_str() {
            "debit" => {
                debits += fee;
                opening.push(OpeningLine {
                    account: line.account.clone(),
                    partner: None,
                    debit: fee,
                    credit: Decimal::ZERO,
                    note: None,
                });
            }
            "credit" => {
                credits += fee;
                opening.push(OpeningLine {
                    account: line.account.clone(),
                    partner: None,
                    debit: Decimal::ZERO,
                    credit: fee,
                    note: None,
                });
            }
            _ => return Ok(None),
        }
    }
    if debits != credits {
        return Ok(None);
    }
    Ok(Some(
        add_entry_posted(ctx, day, description, opening, posting.map(str::to_string)).await?,
    ))
}
