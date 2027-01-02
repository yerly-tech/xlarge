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
use super::standing::{loss, standing, times_posted, wanted};

/// What one run did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ran {
    pub posted: usize,
    pub reversed: usize,
    /// Documents never posted whose day falls into a closed month, and
    /// changes to posted ones while the run's own month is closed.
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

async fn debit_account(ctx: &Ctx, doc: &ToPost, source: &str) -> Result<Option<String>> {
    for candidate in std::iter::once(source).chain(doc.other_debits.iter().map(String::as_str)) {
        let Some(entry) = standing(ctx.handle(), candidate).await? else {
            continue;
        };
        if let Some(line) = entry.lines.iter().find(|line| {
            if doc.settlement_fx {
                line.partner.as_ref() == Some(&doc.partner)
            } else {
                line.debit > Decimal::ZERO
            }
        }) {
            return Ok(Some(
                ledger::account(ctx.handle(), &line.account).await?.code,
            ));
        }
    }

    Ok(None)
}

/// Every document the ledger posts: what invoice issued, was paid and came
/// back, and what goods cost and were worth as they moved (spec 079).
pub(crate) async fn documents(
    ctx: &Ctx,
    profiles: &HashMap<String, Profile>,
) -> Result<Vec<ToPost>> {
    let mut documents = xlarge_module_invoice::published::to_post(ctx, ctx.timezone()).await?;
    // Resolve before posting anything, including a cancellation that will
    // reverse its invoice. A principal first posted in this run uses the
    // same profile snapshot as its refunds and exchange differences.
    let mut debits = HashMap::new();
    for doc in &documents {
        let Some(source) = &doc.debit_of else {
            continue;
        };
        if debits.contains_key(source) {
            continue;
        }
        let code = debit_account(ctx, doc, source).await?;
        debits.insert(source.clone(), code);
    }
    let defaults: HashMap<_, _> = documents
        .iter()
        .filter_map(|doc| {
            let line = profiles.get(&doc.profile)?.lines.iter().find(|line| {
                line.side == "debit" && matches!(line.amount.as_str(), "gross" | "owed")
            })?;
            Some((doc.document.clone(), line.account.clone()))
        })
        .collect();
    for doc in &mut documents {
        if let Some(source) = &doc.debit_of {
            doc.account = debits[source].clone();
            if doc.account.is_none() {
                doc.account = defaults.get(source).cloned();
                doc.debit_of = None;
            }
        }
    }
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
    let profiles: HashMap<String, Profile> = profiles(handle)
        .await?
        .into_iter()
        .map(|found| (found.id.clone(), found))
        .collect();
    let mut documents = documents(ctx, &profiles).await?;
    // Several notes can carry the claim. Let them post or reverse first.
    documents.sort_by_key(|doc| !doc.other_debits.is_empty());
    let mut drafter = Drafter::new(handle).await?;
    let sides = drafter.sides();
    let places = crate::intake::places(ctx).await?;
    crate::budget::keep_places(ctx).await?;
    let mut ran = Ran::default();
    for mut document in documents {
        if !document.other_debits.is_empty()
            && let Some(source) = &document.debit_of
            && let Some(account) = debit_account(ctx, &document, source).await?
        {
            document.account = Some(account);
        }
        let standing = standing(handle, &document.document).await?;
        // A share below nought is posted too, as a correction, and so is a
        // gross of nought whose other parts are not: only a document that is
        // nought in every part posts nothing.
        let wanted = wanted(&document);
        if let Some(posted) = &standing {
            if wanted
                && drafter
                    .still_says(handle, posted, &document, &profiles)
                    .await?
            {
                continue;
            }
            // Undone, or its amount moved: what stands is changed on the
            // run's day, whatever day the document has or was undone on, and
            // only when the reversal and its replacement can both be written.
            if ledger::closed(handle, &today[..7]).await? {
                ran.waiting += 1;
                continue;
            }
            if !wanted {
                ledger::reverse_entry(handle, by, &posted.id, &today, None).await?;
                ran.reversed += 1;
                continue;
            }
        } else if !wanted {
            continue;
        }
        let n = times_posted(handle, &document.document).await? + 1;
        // Posted before: a change, on the run's day, also where an earlier
        // build reversed it and wrote no replacement because the document's
        // own month was closed. Never posted: on its own day, which waits
        // while its month is closed (2026-10-03).
        let day = if n > 1 {
            today.clone()
        } else {
            document.day.clone()
        };
        if ledger::closed(handle, &day[..7]).await? {
            ran.waiting += 1;
            continue;
        }
        let Some(profile) = profiles.get(&document.profile) else {
            ran.refused.push(Refused {
                document: document.document.clone(),
                reference: document.reference.clone(),
                code: "accounting.no_such_profile".into(),
                account: document.profile.clone(),
            });
            continue;
        };
        let mut lines = match drafter.draft(handle, &document, profile).await? {
            Ok(lines) => lines,
            Err(refusal) => {
                ran.refused.push(refusal);
                continue;
            }
        };
        crate::analytic::carry(
            handle,
            &document.document,
            document.company.as_deref(),
            places,
            &sides,
            &mut lines,
        )
        .await?;
        let draft = Draft {
            year_end: None,
            day,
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
        let written = match &standing {
            Some(posted) => ledger::replace_entry(handle, by, &posted.id, &today, draft).await,
            None => ledger::write(handle, by, draft).await,
        };
        match written {
            Ok(_) => {
                ran.posted += 1;
                ran.reversed += usize::from(standing.is_some());
            }
            // Another run wrote it between this one's reading and its write.
            Err(err)
                if says_another_run_wrote(&err.code, standing.is_some())
                    && crate::posting::standing(handle, &document.document)
                        .await?
                        .is_some() => {}
            Err(err) => return Err(err),
        }
    }
    Ok(ran)
}

/// Whether a refused write can mean that another run wrote the document first.
/// A run that `replaces` an entry may read it before the other run commits, and
/// is then told the entry is already reversed. The caller still asks whether an
/// entry stands: one somebody reversed by hand meanwhile has no replacement,
/// and that refusal is passed on.
fn says_another_run_wrote(code: &str, replaces: bool) -> bool {
    code == "db.duplicate" || (replaces && code == "accounting.already_reversed")
}

/// The chart, and each partner's fiscal-position account maps asked once, that
/// a run drafts a document's lines from.
pub(crate) struct Drafter {
    chart: HashMap<String, Chart>,
    maps: HashMap<String, HashMap<String, String>>,
}

impl Drafter {
    pub(crate) async fn new(handle: &xlarge_platform::db::Handle) -> Result<Self> {
        let mut response = handle
            .conn()
            .query("SELECT record::id(id) AS id, code, kind, archived FROM account")
            .await
            .map_err(AppError::from)?;
        let rows: Vec<Chart> = response.take(0).map_err(AppError::from)?;
        Ok(Self {
            chart: rows
                .into_iter()
                .map(|account| (account.code.clone(), account))
                .collect(),
            maps: HashMap::new(),
        })
    }

    fn sides(&self) -> Vec<crate::analytic::LedgerSide> {
        self.chart
            .values()
            .map(|account| crate::analytic::LedgerSide {
                id: account.id.clone(),
                code: account.code.clone(),
                kind: account.kind.clone(),
            })
            .collect()
    }

    /// The lines a document posts by its profile, or why it is not posted.
    /// An amount below nought is a correction: the same amount, above
    /// nought, on the other side, so the VAT and the withholding keep their
    /// own sides and the entry still balances.
    pub(crate) async fn draft(
        &mut self,
        handle: &xlarge_platform::db::Handle,
        document: &ToPost,
        profile: &Profile,
    ) -> Result<std::result::Result<Vec<DraftLine>, Refused>> {
        // A fiscal position replaces the profile's accounts for this partner
        // (spec 178). The profile stays what the document is; only the code changes.
        if !self.maps.contains_key(&document.partner) {
            let found = xlarge_module_invoice::published::account_maps(handle, &document.partner)
                .await?
                .into_iter()
                .collect::<HashMap<_, _>>();
            self.maps.insert(document.partner.clone(), found);
        }
        let account_maps = &self.maps[&document.partner];
        let refused = |code: &str, account: String| Refused {
            document: document.document.clone(),
            reference: document.reference.clone(),
            code: code.into(),
            account,
        };
        let mut lines = Vec::new();
        for line in &profile.lines {
            let amount = match line.amount.as_str() {
                "net" => document.net,
                "vat" => document.vat,
                "other" => document.other,
                "remainder" => document.net - document.other,
                "gain" => (document.net - document.other).max(Decimal::ZERO),
                "loss" => loss(document),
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
                return Ok(Err(refused(
                    "accounting.withholding_account_missing",
                    String::new(),
                )));
            }
            // `*` is the document's own account: an expense's category's,
            // or the bank it was paid from (spec 113).
            let code = match line.account.as_str() {
                OWN_ACCOUNT => document.account.clone().unwrap_or_default(),
                OWN_CONTRA => document.contra.clone().unwrap_or_default(),
                _ => line.account.clone(),
            };
            // A standing entry already includes its fiscal-position mapping.
            let code = if document.debit_of.is_some()
                && (line.account == OWN_ACCOUNT
                    || document.profile.starts_with("payment.")
                        && line.side == "debit"
                        && line.amount == "gross")
            {
                document.account.clone().unwrap_or_default()
            } else {
                account_maps.get(&code).cloned().unwrap_or(code)
            };
            match self.chart.get(&code) {
                Some(account) if !account.archived => {
                    let on_debit = (line.side == "debit") != amount.is_sign_negative();
                    let amount = amount.abs();
                    lines.push(DraftLine {
                        account: account.id.clone(),
                        partner: (line.partner
                            || line.account == OWN_ACCOUNT && document.settlement_fx)
                            .then(|| document.partner.clone())
                            // Freight has no supplier field. Keep the payable
                            // without constructing a partner from an empty id.
                            .filter(|id| {
                                !id.is_empty()
                                    || document.profile
                                        != xlarge_platform::books::kind::RECEIPT_STOCK
                            }),
                        debit: if on_debit { amount } else { Decimal::ZERO },
                        credit: if on_debit { Decimal::ZERO } else { amount },
                        note: None,
                        analytic: Vec::new(),
                    });
                }
                found => {
                    let code_of = if found.is_some() {
                        "accounting.account_archived"
                    } else {
                        "accounting.profile_account_missing"
                    };
                    return Ok(Err(refused(code_of, code.clone())));
                }
            }
        }
        Ok(Ok(lines))
    }

    /// Whether the entry that stands still says what the document comes to:
    /// its amount, signed. A document below nought is right when the entry's
    /// debits are what its correction debits; and no account the entry and
    /// the document both name has moved to the other side, so a gain that
    /// became a loss of the same amount is posted again. A document whose
    /// lines cannot be drafted now is held to its amount alone.
    pub(crate) async fn still_says(
        &mut self,
        handle: &xlarge_platform::db::Handle,
        posted: &super::Posted,
        document: &ToPost,
        profiles: &HashMap<String, Profile>,
    ) -> Result<bool> {
        let drafted = match profiles.get(&document.profile) {
            Some(profile) => self.draft(handle, document, profile).await?.ok(),
            None => None,
        };
        // Older runs could put a settlement difference on withholding.
        if document.settlement_fx
            && let Some(lines) = &drafted
            && lines.iter().any(|line| {
                line.partner.is_some()
                    && !posted
                        .lines
                        .iter()
                        .any(|old| old.account == line.account && old.partner == line.partner)
            })
        {
            return Ok(false);
        }
        Ok(posted.says(document, drafted.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::says_another_run_wrote;

    #[test]
    fn a_run_that_lost_the_race_knows_it_from_the_refusal() {
        for (code, replaces, lost) in [
            ("db.duplicate", false, true),
            ("db.duplicate", true, true),
            ("accounting.already_reversed", true, true),
            // A first posting reverses nothing, so this is not its race.
            ("accounting.already_reversed", false, false),
            ("accounting.period_closed", true, false),
            ("db.conflict", true, false),
        ] {
            assert_eq!(says_another_run_wrote(code, replaces), lost, "{code}");
        }
    }
}
