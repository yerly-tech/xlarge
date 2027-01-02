//! Wires the ledger into the account-figures port a dashboard tile asks
//! (ADR 0050). The call lives in this file so `modules.rs` still names each
//! module once.
//!
//! The books keep decimal amounts. The tile is answered in whole minor units
//! of the workspace's currency. An exact account
//! code beats a prefix, so a group is every code that starts with the text
//! and is not itself an account. No such code is unknown, never zero. An
//! account that did not move answers zero.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use xlarge_module_accounting::ledger;
use xlarge_module_accounting::model::AccountFilter;
use xlarge_module_accounting::statements::{self, Range};
use xlarge_platform::account_figures::{AccountFigures, Ask};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

struct FromTheLedger;

impl AccountFigures for FromTheLedger {
    fn figure<'a>(
        &'a self,
        ctx: &'a Ctx,
        asked: &'a Ask,
    ) -> Pin<Box<dyn Future<Output = Result<i64>> + Send + 'a>> {
        Box::pin(async move { of_ledger(ctx, asked).await })
    }
}

static LEDGER: FromTheLedger = FromTheLedger;

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_platform::account_figures::wire(&LEDGER);
}

async fn of_ledger(ctx: &Ctx, asked: &Ask) -> Result<i64> {
    if !ctx.workspace_keeps_records("accounting").await? {
        return Err(AppError::new("figures.not_wired"));
    }
    let codes = chart_codes(ctx).await?;
    let matched = named(&codes, &asked.account)?;
    let sums = statements::statement_sums(
        ctx,
        Range {
            from: Some(asked.from.clone()),
            to: Some(asked.to.clone()),
            ..Range::default()
        },
    )
    .await?;
    let mut sum = Decimal::ZERO;
    for (account, (debit, credit)) in sums {
        if account.is_empty() {
            continue;
        }
        let code = account.to_ascii_uppercase();
        if !matched.iter().any(|one| one == &code) {
            continue;
        }
        let part = match asked.function.as_str() {
            "DEBIT" => debit,
            "CREDIT" => credit,
            "BALANCE" => debit - credit,
            _ => {
                return Err(AppError::new("formula.bad_call").with("name", asked.function.clone()));
            }
        };
        sum = xlarge_platform::formula::add(sum, part)?;
    }
    let places =
        xlarge_platform::money::base_places(ctx, xlarge_module_currency::published::places_of)
            .await?;
    minor_of(sum, places)
}

/// Five hundred pages of twenty is ten thousand accounts (spec 176).
const CHART_PAGES: usize = 500;
const CHART_PAGE: u32 = 20;

/// Pages the chart. Twenty at a time, so a page read inside this call holds a
/// permit and still leaves room for the next one: asking for a page that takes
/// the whole allowance waits for itself (spec 176).
async fn chart_codes(ctx: &Ctx) -> Result<Vec<String>> {
    read_codes(ctx, CHART_PAGES).await
}

async fn read_codes(ctx: &Ctx, pages: usize) -> Result<Vec<String>> {
    let mut codes = Vec::new();
    let mut cursor = None;
    for _ in 0..pages {
        let page = Page {
            cursor,
            limit: Some(CHART_PAGE),
            query: None,
        };
        let listing = ledger::accounts(
            ctx.handle(),
            page,
            AccountFilter {
                show: Some("all".to_string()),
            },
        )
        .await?;
        for row in listing.rows {
            codes.push(row.code);
        }
        match listing.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(codes),
        }
    }
    match cursor {
        Some(_) => {
            Err(AppError::new("figures.chart_capped")
                .with("cap", CHART_PAGES * CHART_PAGE as usize))
        }
        None => Ok(codes),
    }
}

/// Exact code, compared without case, wins over a prefix. An empty name
/// matches nothing.
fn named(codes: &[String], account: &str) -> Result<Vec<String>> {
    let key = account.trim().to_ascii_uppercase();
    if key.is_empty() {
        return Err(AppError::new("figures.bad_account").on_field("account"));
    }
    let upper: Vec<String> = codes
        .iter()
        .map(|code| code.trim().to_ascii_uppercase())
        .filter(|code| !code.is_empty())
        .collect();
    if upper.iter().any(|code| code == &key) {
        return Ok(vec![key]);
    }
    let group: Vec<String> = upper
        .into_iter()
        .filter(|code| code.starts_with(&key))
        .collect();
    if group.is_empty() {
        return Err(AppError::new("figures.no_such_account").with("account", key));
    }
    Ok(group)
}

/// A decimal amount of the books' currency as whole minor units at `places`,
/// half away from zero.
fn minor_of(amount: Decimal, places: u32) -> Result<i64> {
    let rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    10_i64
        .checked_pow(places)
        .and_then(|scale| rounded.checked_mul(Decimal::from(scale)))
        .and_then(|minor| minor.to_i64())
        .ok_or_else(|| AppError::new("formula.overflow"))
}

#[cfg(test)]
mod tests {
    use super::{CHART_PAGE, CHART_PAGES, minor_of, named, read_codes, wire};

    #[test]
    fn the_host_wires_the_ledger_into_the_tile() {
        wire();
        assert!(xlarge_platform::account_figures::is_wired());
    }

    #[test]
    fn an_exact_code_beats_a_prefix_and_lira_become_kurus() {
        let codes = vec![
            "100".to_string(),
            "100.01".to_string(),
            "101".to_string(),
            "200".to_string(),
            "10a".to_string(),
        ];
        assert_eq!(
            named(&codes, "100").expect("exact"),
            vec!["100".to_string()]
        );
        assert_eq!(
            named(&codes, "10").expect("group"),
            vec![
                "100".to_string(),
                "100.01".to_string(),
                "101".to_string(),
                "10A".to_string(),
            ]
        );
        assert_eq!(named(&codes, "10a").expect("case"), vec!["10A".to_string()]);
        assert_eq!(
            named(&codes, "").expect_err("empty").code,
            "figures.bad_account"
        );
        assert_eq!(
            named(&codes, "999").expect_err("missing").code,
            "figures.no_such_account"
        );
        let lira = |text: &str| text.parse::<rust_decimal::Decimal>().expect("a decimal");
        assert_eq!(minor_of(lira("10.10"), 2).expect("fits"), 1010);
        assert_eq!(minor_of(lira("2.555"), 2).expect("half away"), 256);
        assert_eq!(minor_of(lira("-1.50"), 2).expect("credit"), -150);
        assert_eq!(minor_of(lira("0"), 2).expect("still"), 0);
        assert_eq!(minor_of(lira("2000"), 0).expect("yen"), 2000);
        assert_eq!(minor_of(lira("1.234"), 3).expect("dinars"), 1234);
    }

    #[test]
    fn the_chart_cap_is_ten_thousand_accounts() {
        assert_eq!(CHART_PAGES * CHART_PAGE as usize, 10_000);
    }

    // turkish-on-purpose: the lira's minor unit is named in the source on purpose.
    /// One page stands in for the last of the five hundred: twenty-one accounts
    /// leave a cursor, and that cursor is a refusal that names the cap. A
    /// partial list would be a partial kuruş total.
    #[tokio::test]
    async fn a_chart_that_does_not_fit_in_the_pages_is_refused_with_the_cap() {
        use xlarge_platform::context::Ctx;
        use xlarge_platform::db::{Db, TenantId};
        use xlarge_platform::files::Store;
        use xlarge_platform::tenant::{self, NewTenant};

        let db = Db::in_memory().await.expect("a database");
        tenant::create(
            &db,
            NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await
        .expect("a tenant");
        let handle = db
            .tenant(&TenantId::parse("acme").expect("a key"))
            .await
            .expect("a handle");
        xlarge_module_accounting::migrate(&handle)
            .await
            .expect("the chart");
        let mut sql = String::new();
        for n in 0..5 {
            let code = 100 + n;
            sql.push_str(&format!(
                "CREATE account:n{code} SET code = '{code}', name = 'Account {code}', kind = 'asset';"
            ));
        }
        handle
            .conn()
            .query(&sql)
            .await
            .expect("five accounts")
            .check()
            .expect("five accounts kept");
        let ctx = Ctx::system(&db, &Store::in_memory(), "acme")
            .await
            .expect("a context");
        let fitted = read_codes(&ctx, 1).await.expect("five fit on a page");
        assert_eq!(fitted.len(), 5);

        let mut more = String::new();
        for n in 5..21 {
            let code = 100 + n;
            more.push_str(&format!(
                "CREATE account:n{code} SET code = '{code}', name = 'Account {code}', kind = 'asset';"
            ));
        }
        handle
            .conn()
            .query(&more)
            .await
            .expect("the rest of the chart")
            .check()
            .expect("the rest kept");
        let err = read_codes(&ctx, 1)
            .await
            .expect_err("a cursor after the last page");
        assert_eq!(err.code, "figures.chart_capped");
        assert_eq!(err.params.get("cap").map(String::as_str), Some("10000"));
    }
}
