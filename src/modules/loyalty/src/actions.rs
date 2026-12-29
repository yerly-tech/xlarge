//! The loyalty programs, their cards and codes, and the two ways a customer
//! meets them: a document is discounted, or a card earns points.

use rust_decimal::Decimal;
use xlarge_platform::error::{AppError, Result};

use xlarge_module_sales::published::minor_of;

pub const PROGRAM_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, code, name, kind, active, \
     points_per_kurus, percent, buy_qty, get_qty, \
     IF product = NONE THEN NONE ELSE record::id(product) END AS product, version";

const RULE_FIELDS: &str = "record::id(id) AS id, record::id(program) AS program, \
     program.name AS program_name, name, kind, min_spend_kurus, points, percent, active, version";

const REWARD_FIELDS: &str = "record::id(id) AS id, record::id(program) AS program, \
     program.name AS program_name, name, kind, points_cost, percent, amount_kurus, \
     IF product = NONE THEN NONE ELSE record::id(product) END AS product, active, version";

const CARD_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, code, record::id(program) AS program, \
     program.name AS program_name, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     kind, active, points, balance_kurus, version";

const CODE_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, code, record::id(program) AS program, \
     program.name AS program_name, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     percent, single_use, used_on, active, version";

const HISTORY_FIELDS: &str = "record::id(id) AS id, record::id(program) AS program, \
     program.name AS program_name, \
     IF card = NONE THEN NONE ELSE record::id(card) END AS card, \
     IF card = NONE THEN NONE ELSE card.code END AS card_code, \
     IF code = NONE THEN NONE ELSE record::id(code) END AS code, \
     IF code = NONE THEN NONE ELSE code.code END AS code_text, \
     kind, points, amount_kurus, document_kind, document, at, \
     IF by = NONE THEN NONE ELSE record::id(by) END AS by";

const GIFT_CARD: &str = "gift_card";
const EWALLET: &str = "ewallet";
const POINTS: &str = "points";

fn stale(id: &str) -> AppError {
    AppError::new("loyalty.stale")
        .with("id", id)
        .on_field("version")
}

/// A percent of a whole-minor-unit amount, half up, as whole minor units.
fn percent_of_minor(minor: i64, percent: Decimal) -> Result<i64> {
    let raw = Decimal::from(minor)
        .checked_mul(percent)
        .and_then(|amount| amount.checked_div(Decimal::ONE_HUNDRED))
        .ok_or_else(|| AppError::new("sales.amount_too_large"))?;
    minor_of(raw, 0)
}

fn bare(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn kind_ok(kind: &str) -> bool {
    ["points", "buy_x_get_y", "discount", GIFT_CARD, EWALLET].contains(&kind)
}

mod cards;
mod document;
mod doors;
mod programs;

pub use cards::{
    card, card_by_code, cards, code, code_by_text, codes, history, issue_card, issue_code, top_up,
};
pub(crate) use document::document_company;
pub use document::{apply, earn, redeem_reward, reward};
pub use doors::{SUBJECTS, definitions, seed};
pub use programs::{
    add_program, add_reward, add_rule, change_program, program, programs, rewards, rules,
};

use xlarge_platform::registry::WriteCompany;
use xlarge_platform::wire::read;

pub const WRITE_COMPANIES: &[WriteCompany] = &[
    for_program("loyalty.add_rule"),
    for_program("loyalty.add_reward"),
    for_program("loyalty.issue_card"),
    for_program("loyalty.issue_code"),
    for_document("loyalty.apply"),
    for_document("loyalty.earn"),
    WriteCompany {
        action: "loyalty.redeem_reward",
        fields: &["card", "id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let id: String = read(if input["id"].is_null() {
                    input["card"].clone()
                } else {
                    input["id"].clone()
                })?;
                Ok(Some(card(ctx.handle(), &id).await?.company))
            })
        },
    },
];

const fn for_program(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["program"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let id: String = read(input["program"].clone())?;
                Ok(Some(program(ctx.handle(), &id).await?.company))
            })
        },
    }
}

const fn for_document(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["documentKind", "document"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let kind: String = read(input["documentKind"].clone())?;
                let document: String = read(input["document"].clone())?;
                document_company(ctx, &kind.trim().to_lowercase(), &document)
                    .await?
                    .map(Some)
                    .ok_or_else(|| {
                        AppError::not_found("loyalty.no_such_document").on_field("document")
                    })
            })
        },
    }
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[],
        current: &["loyalty.add_program"],
    };
