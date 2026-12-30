//! What this module publishes (spec 028): bank accounts, statement lines and
//! their matching, and the cheque portfolio.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef, WriteCompany};
use xlarge_platform::wire::read;

use crate::model::{
    AccountChange, At, BulkMatching, ById, ChequeMove, ChequeSettingsChange, LineFilter, Matching,
    NewAccount, NewCheque, NewIntercompanyPayment, NewLine, NewRule, PrintPrenumbered, RuleChange,
    StatementFile, VoidLeaf,
};
use crate::{banking, cheques, intercompany, reconcile, statement};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "bank.add_account",
        kind: "bank_account",
        id: "id",
    },
    SubjectDef {
        action: "bank.change_account",
        kind: "bank_account",
        id: "id",
    },
    SubjectDef {
        action: "bank.change_cheque_settings",
        kind: "bank_account",
        id: "id",
    },
    SubjectDef {
        action: "bank.add_line",
        kind: "bank_line",
        id: "id",
    },
    SubjectDef {
        action: "bank.add_reconcile_rule",
        kind: "bank_reconcile_rule",
        id: "id",
    },
    SubjectDef {
        action: "bank.update_reconcile_rule",
        kind: "bank_reconcile_rule",
        id: "id",
    },
    SubjectDef {
        action: "bank.confirm_rule",
        kind: "bank_reconciliation",
        id: "id",
    },
    SubjectDef {
        action: "bank.confirm",
        kind: "bank_line",
        id: "id",
    },
    SubjectDef {
        action: "bank.undo",
        kind: "bank_line",
        id: "id",
    },
    SubjectDef {
        action: "bank.confirm_suggestion",
        kind: "bank_line",
        id: "id",
    },
    SubjectDef {
        action: "bank.ignore",
        kind: "bank_line",
        id: "id",
    },
    SubjectDef {
        action: "bank.reopen",
        kind: "bank_line",
        id: "id",
    },
    SubjectDef {
        action: "bank.add_cheque",
        kind: "cheque",
        id: "id",
    },
    SubjectDef {
        action: "bank.move_cheque",
        kind: "cheque",
        id: "id",
    },
    SubjectDef {
        action: "bank.print_prenumbered",
        kind: "bank_account",
        id: "id",
    },
    SubjectDef {
        action: "bank.void_cheque_leaf",
        kind: "bank_account",
        id: "id",
    },
    SubjectDef {
        action: "bank.pay_intercompany",
        kind: "intercompany_payment",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "bank.accounts",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The company's bank accounts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&banking::accounts(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "bank.account",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One bank account",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&banking::account(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "bank.add_account",
            permission: "bank.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A bank account: its IBAN checked, its currency the lira unless given, its ledger account",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAccount = read(input)?;
                    out(&banking::add_account(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.change_account",
            permission: "bank.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A bank account's name, bank or ledger changed, or the account archived",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: AccountChange = read(input)?;
                    out(&banking::change_account(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.change_cheque_settings",
            permission: "bank.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A bank account's prenumbered cheque book and leaf layout",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ChequeSettingsChange = read(input)?;
                    out(&banking::change_cheque_settings(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.lines",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of statement lines, the latest first; the open ones unless asked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: LineFilter = read(input)?;
                    out(&banking::lines(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "bank.line",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One statement line",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let line = banking::line(ctx.handle(), &at.id).await?;
                    let mut value = out(&line)?;
                    value["paymentVoided"] = banking::payment_voided(&ctx, &line).await?.into();
                    Ok(value)
                })
            },
        },
        ActionDef {
            name: "bank.add_line",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A statement line, once: by the bank's id, or by its day, amount, description and balance",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLine = read(input)?;
                    out(&banking::add_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.import_statement",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Statement lines from a CSV, CAMT.053 or MT940 file, onto one account",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: StatementFile = read(input)?;
                    let loaded =
                        statement::import(&ctx, &input.account, &input.format, &input.text).await?;
                    let mut answer = out(&loaded)?;
                    // Shown to the person who loaded it: a line left out as
                    // known is never left out without a word.
                    answer["said"] = serde_json::json!({
                        "code": "bank.statement_loaded",
                        "params": {
                            "added": loaded.added.to_string(),
                            "skipped": loaded.skipped.to_string(),
                        },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "bank.reconcile_rules",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Reconciliation rules: a description or an amount points at an account and a partner",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = reconcile::list(ctx.handle()).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "bank.add_reconcile_rule",
            permission: "bank.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A reconciliation rule: description, amount, or both, to a ledger account and a partner",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRule = read(input)?;
                    out(&reconcile::add(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.update_reconcile_rule",
            permission: "bank.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A reconciliation rule changed, or archived",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: RuleChange = read(input)?;
                    out(&reconcile::update(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.rule_proposals",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The reconciliation rules an open line fits",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let rows = reconcile::proposals(&ctx, &at.id).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "bank.confirm_rule",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A reconciliation proposal confirmed: the account and partner recorded, nothing posted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&reconcile::confirm(&ctx, &at.id, at.version).await?)
                })
            },
        },
        ActionDef {
            name: "bank.summary",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "How many statement lines are open, matched and ignored",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&banking::summary(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "bank.suggestions",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The open invoices an incoming line may pay, scored",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let rows = banking::suggestions(&ctx, &at.id).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "bank.suggestion",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One suggestion: a line and the invoice it may pay",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&banking::proposed(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "bank.confirm_suggestion",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A suggestion confirmed: the line matched to its invoice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    let (line, invoice) = at.id.split_once('#').ok_or_else(|| {
                        AppError::not_found("bank.no_such_suggestion").on_field("id")
                    })?;
                    out(&banking::confirm(
                        &ctx,
                        Matching {
                            id: line.to_string(),
                            version: at.version,
                            invoice: invoice.to_string(),
                        },
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "bank.confirm",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A line matched to an invoice: the payment recorded on it, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Matching = read(input)?;
                    out(&banking::confirm(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.undo",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A match undone: its payment voided, the line open again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&banking::undo(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "bank.ignore",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A line set aside: nothing posted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&banking::ignore(&ctx, at, true).await?)
                })
            },
        },
        ActionDef {
            name: "bank.reopen",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A line set aside opened again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&banking::ignore(&ctx, at, false).await?)
                })
            },
        },
        ActionDef {
            name: "bank.match_all",
            permission: "bank.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Every open incoming line matched to its best suggestion at or above a score",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: BulkMatching = read(input)?;
                    let min_score = input.min_score;
                    let done = banking::match_all(&ctx, input).await?;
                    let mut answer = out(&done)?;
                    answer["minScore"] = serde_json::json!(min_score);
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "bank.cheques",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of cheques; those still to settle unless asked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: LineFilter = read(input)?;
                    out(&cheques::list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "bank.cheque",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One cheque",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let cheque = cheques::get(ctx.handle(), &at.id).await?;
                    let mut card = out(&cheque)?;
                    card["destinations"] =
                        out(&cheques::destinations(ctx.handle(), &cheque.state).await?)?;
                    Ok(card)
                })
            },
        },
        ActionDef {
            name: "bank.add_cheque",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A cheque received or issued: its first state from its kind",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCheque = read(input)?;
                    out(&cheques::add(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "bank.move_cheque",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A cheque moved along its ways, from the state it was seen in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ChequeMove = read(input)?;
                    let to = input.to.clone();
                    let mut answer = out(&cheques::move_to(&ctx, input).await?)?;
                    answer["to"] = serde_json::json!(to);
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "bank.cheque_sheet",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A cheque as a printed leaf",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input.clone())?;
                    let language = input.get("language").and_then(|language| language.as_str());
                    cheques::sheet(ctx.handle(), &at.id, language).await
                })
            },
        },
        ActionDef {
            name: "bank.cheque_leaves",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every printed or void leaf in one bank account's cheque book",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input.clone())?;
                    let language = input.get("language").and_then(|language| language.as_str());
                    let rows = cheques::leaves(ctx.handle(), &at.id, language).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "bank.print_prenumbered",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Print unnumbered issued cheques on the next prenumbered leaves, in order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PrintPrenumbered = read(input)?;
                    cheques::print_prenumbered(&ctx, input).await
                })
            },
        },
        ActionDef {
            name: "bank.void_cheque_leaf",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Keep a prenumbered cheque leaf, marked void and never reused",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: VoidLeaf = read(input)?;
                    cheques::void_leaf(&ctx, input).await
                })
            },
        },
        ActionDef {
            name: "bank.cheque_totals",
            permission: "bank.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each kind and state's count and total of cheques",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = cheques::totals(ctx.handle()).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "bank.cheques_due",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Tell the owner and the accountant of cheques due in the coming week",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let told = cheques::due_notice(&ctx).await?;
                    let answer = serde_json::json!({ "due": told });
                    if told == 0 {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
                })
            },
        },
        ActionDef {
            name: "bank.pay_intercompany",
            permission: "bank.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Pay another company's supplier invoice from this company's bank, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewIntercompanyPayment = read(input)?;
                    out(&intercompany::pay(&ctx, input).await?)
                })
            },
        },
    ]
}

/// A statement can name the account as the person knows it. An
/// intercompany payment uses the paying bank account's id.
pub const WRITE_COMPANIES: &[WriteCompany] = &[
    statement_company("bank.add_line"),
    statement_company("bank.import_statement"),
    WriteCompany {
        action: "bank.pay_intercompany",
        fields: &["account"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let account: String = read(input["account"].clone())?;
                Ok(Some(banking::account(handle, &account).await?.company))
            })
        },
    },
    WriteCompany {
        action: "bank.add_cheque",
        fields: &["account", "bank"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let account = banking::tidy(read(input["account"].clone())?);
                let bank: String = read(input["bank"].clone())?;
                Ok(cheques::linked_account(handle, account, bank.trim())
                    .await?
                    .map(|row| row.company))
            })
        },
    },
];

const fn statement_company(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["account"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let account: String = read(input["account"].clone())?;
                Ok(Some(
                    banking::account_named(handle, &account).await?.company,
                ))
            })
        },
    }
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[],
        current: &[
            "bank.add_account",
            "bank.add_reconcile_rule",
            "bank.cheques_due",
            "bank.match_all",
        ],
    };
