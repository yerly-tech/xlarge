use std::collections::HashMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::ToPost;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use crate::ledger::{self, Draft, DraftLine};

use super::defaults::{OWN_ACCOUNT, OWN_CONTRA};
use super::journal_of;
use super::profiles::{Profile, profiles};
use super::standing::{loss, standing, times_posted};

/// What one run did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ran {
    pub posted: usize,
    pub reversed: usize,
    /// Documents waiting for an open posting or reversal day.
    pub waiting: usize,
    pub refused: Vec<Refused>,
}

/// A document not posted, and why: a profile naming an account the chart has
/// not, or has archived.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refused {
    pub document: String,
    pub reference: String,
    pub code: String,
    pub account: String,
}

/// Every document the ledger posts: what invoice issued, was paid and came
/// back, and what goods cost and were worth as they moved (spec 079).
pub(crate) async fn documents(ctx: &Ctx) -> Result<Vec<ToPost>> {
    let mut documents =
        xlarge_module_invoice::published::to_post(ctx.handle(), ctx.timezone()).await?;
    documents.extend(crate::intake::to_post(ctx).await?);
    Ok(documents)
}

#[derive(Deserialize, SurrealValue)]
struct Chart {
    id: String,
    code: String,
    kind: String,
    archived: bool,
}

/// One run: everything to post posted once, everything undone reversed.
pub async fn run(ctx: &Ctx) -> Result<Ran> {
    let handle = ctx.handle();
    let by = "posting";
    let today = ctx.today().to_string();
    crate::intake::collect_pending(ctx).await?;
    let documents = documents(ctx).await?;
    let profiles: HashMap<String, Profile> = profiles(handle)
        .await?
        .into_iter()
        .map(|found| (found.id.clone(), found))
        .collect();
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, code, kind, archived FROM account")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Chart> = response.take(0).map_err(AppError::from)?;
    let chart: HashMap<String, Chart> = rows
        .into_iter()
        .map(|account| (account.code.clone(), account))
        .collect();
    let sides: Vec<crate::analytic::LedgerSide> = chart
        .values()
        .map(|account| crate::analytic::LedgerSide {
            id: account.id.clone(),
            code: account.code.clone(),
            kind: account.kind.clone(),
        })
        .collect();
    let places = crate::intake::places(ctx).await?;
    let mut ran = Ran::default();
    // The invoice module emits each payment before its FX difference. Keep
    // the day of a successful correction, including one from an earlier run
    // if posting the difference failed after the payment was corrected.
    let mut payment_corrections = HashMap::new();
    for document in documents {
        let standing = standing(handle, &document.document).await?;
        let wanted = document.live && document.gross > Decimal::ZERO;
        if let Some(posted) = &standing {
            if wanted && posted.says(&document) {
                if posted.day != document.day
                    && let Some(id) = document.document.strip_prefix("payment:")
                {
                    payment_corrections.insert(id.to_string(), posted.day.clone());
                }
                continue;
            }
            let day = if wanted {
                &today
            } else {
                document.undone_on.as_ref().unwrap_or(&today)
            };
            if ledger::closed(handle, &day[..7]).await? {
                ran.waiting += 1;
                continue;
            }
            if !wanted {
                ledger::reverse_entry(handle, by, &posted.id, day, None).await?;
                ran.reversed += 1;
                continue;
            }
        } else if !wanted {
            continue;
        }
        let day = if !ledger::closed(handle, &document.day[..7]).await? {
            &document.day
        } else if standing.is_some() {
            &today
        } else if let Some(day) = document
            .document
            .strip_prefix("fx:")
            .and_then(|id| payment_corrections.get(id))
            && !ledger::closed(handle, &day[..7]).await?
        {
            day
        } else {
            ran.waiting += 1;
            continue;
        };
        let Some(profile) = profiles.get(&document.profile) else {
            ran.refused.push(Refused {
                document: document.document.clone(),
                reference: document.reference.clone(),
                code: "accounting.no_such_profile".into(),
                account: document.profile.clone(),
            });
            continue;
        };
        let mut lines = Vec::new();
        let mut refusal = None;
        // A fiscal position replaces the profile's accounts for this partner
        // (spec 178). The profile stays what the document is; only the code changes.
        let account_maps =
            xlarge_module_invoice::published::account_maps(handle, &document.partner)
                .await?
                .into_iter()
                .collect::<HashMap<_, _>>();
        for line in &profile.lines {
            let amount = match line.amount.as_str() {
                "net" => document.net,
                "vat" => document.vat,
                "other" => document.other,
                "remainder" => document.net - document.other,
                "gain" => (document.net - document.other).max(Decimal::ZERO),
                "loss" => loss(&document),
                "owed" => document.gross - document.withheld,
                "withheld" => document.withheld,
                // A provider's fee is not an amount of this document (spec 185).
                "fee" => Decimal::ZERO,
                _ => document.gross,
            };
            if amount.is_zero() {
                continue;
            }
            // The withheld line ships with no account. A nought amount was
            // skipped above, so a document that withholds nothing still posts.
            if line.account.is_empty() && line.amount == "withheld" {
                refusal = Some(Refused {
                    document: document.document.clone(),
                    reference: document.reference.clone(),
                    code: "accounting.withholding_account_missing".into(),
                    account: String::new(),
                });
                break;
            }
            // `*` is the document's own account: an expense's category's,
            // or the bank it was paid from (spec 113).
            let code = match line.account.as_str() {
                OWN_ACCOUNT => document.account.clone().unwrap_or_default(),
                OWN_CONTRA => document.contra.clone().unwrap_or_default(),
                _ => line.account.clone(),
            };
            let code = account_maps.get(&code).cloned().unwrap_or(code);
            match chart.get(&code) {
                Some(account) if !account.archived => lines.push(DraftLine {
                    account: account.id.clone(),
                    partner: line.partner.then(|| document.partner.clone()),
                    debit: if line.side == "debit" {
                        amount
                    } else {
                        Decimal::ZERO
                    },
                    credit: if line.side == "credit" {
                        amount
                    } else {
                        Decimal::ZERO
                    },
                    note: None,
                    analytic: Vec::new(),
                }),
                found => {
                    refusal = Some(Refused {
                        document: document.document.clone(),
                        reference: document.reference.clone(),
                        code: if found.is_some() {
                            "accounting.account_archived".into()
                        } else {
                            "accounting.profile_account_missing".into()
                        },
                        account: code.clone(),
                    });
                    break;
                }
            }
        }
        if let Some(refusal) = refusal {
            ran.refused.push(refusal);
            continue;
        }
        crate::analytic::carry(handle, &document.document, places, &sides, &mut lines).await?;
        let n = times_posted(handle, &document.document).await? + 1;
        let draft = Draft {
            day: day.clone(),
            // The document's own reference. The profile id (`sale.home`) is
            // a code the profile screen names; writing the code here put
            // it on the journal as text.
            description: document.reference.clone(),
            source: "posting",
            posting: Some(format!("{}#{n}", document.document)),
            reverses: None,
            document: Some(document.document.clone()),
            journal: journal_of(&document.profile).into(),
            company: document.company.clone(),
            lines,
        };
        let written = if let Some(posted) = &standing {
            ledger::replace_entry(handle, by, &posted.id, &today, draft).await
        } else {
            ledger::write(handle, by, draft).await
        };
        match written {
            Ok(_) => {
                ran.posted += 1;
                ran.reversed += usize::from(standing.is_some());
                if day != &document.day
                    && let Some(id) = document.document.strip_prefix("payment:")
                {
                    payment_corrections.insert(id.to_string(), day.clone());
                }
            }
            Err(err)
                if err.code == "db.duplicate"
                    && crate::posting::standing(handle, &document.document)
                        .await?
                        .is_some_and(|posted| posted.says(&document)) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(ran)
}
