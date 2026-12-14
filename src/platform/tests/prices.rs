//! A price list in minor units, and the plan it replaces (spec 146, spec 171).
//!
//! The cap, the thirty free days, the free app and grandfathering until
//! `paid_until` are decided by `quote`, which never uses a float. A quarter
//! is 2.5 months and a year is 9, rounded up to a whole major unit. The
//! migration copies what a plan meant and does not touch an entitlement.

use std::collections::{BTreeMap, BTreeSet};

use xlarge_platform::db::Db;
use xlarge_platform::entitlement;
use xlarge_platform::error::Result;
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::prices::{
    self, AppFact, Billing, Currency, Known, LineDraft, ListDraft, PriceLine, PriceList, TurnedOn,
};
use xlarge_platform::tenant;

fn known() -> Known {
    let mut apps: BTreeSet<String> = ["sales", "quality", "accreditation", "fresh", "freebie"]
        .into_iter()
        .map(str::to_string)
        .collect();
    for n in 0..10 {
        apps.insert(format!("a{n}"));
    }
    Known {
        apps,
        bundles: ["laboratory_standard", "laboratory_pro"]
            .into_iter()
            .map(str::to_string)
            .collect(),
    }
}

fn line(app: &str, usd: i64, lira: i64, eur: i64, outside: bool) -> PriceLine {
    PriceLine {
        version: 1,
        app: Some(app.into()),
        bundle: None,
        usd,
        lira,
        eur,
        outside_cap: outside,
    }
}

fn bundle(name: &str, usd: i64, outside: bool) -> PriceLine {
    PriceLine {
        version: 1,
        app: None,
        bundle: Some(name.into()),
        usd,
        lira: usd,
        eur: usd,
        outside_cap: outside,
    }
}

fn priced(version: i64, state: &str, lines: Vec<PriceLine>) -> PriceList {
    PriceList {
        version,
        state: state.into(),
        currency_source: "USD".into(),
        cap_usd: 4_900,
        cap_lira: 249_000,
        cap_eur: 4_500,
        published_at: None,
        published_by: None,
        proposed_by: "agent".into(),
        sources: None,
        note: None,
        lines,
    }
}

fn billing(apps: &[&str]) -> Billing {
    Billing {
        apps: apps.iter().map(|app| (*app).to_string()).collect(),
        bundles: Vec::new(),
        free_app: None,
        period: "month".into(),
        paid_until: Some("2026-12-31".into()),
        price_version: Some(1),
        country: None,
        currency: Some("USD".into()),
        grandfathered: false,
    }
}

/// The try form's figures are the published month of the ticked apps, and
/// the month of that set after the cap (spec 173). A price is not an input.
#[test]
fn the_try_form_shows_the_published_month_after_the_cap() {
    let mut lines = vec![
        line("sales", 700, 34_900, 650, false),
        line("pos", 700, 34_900, 650, false),
        line("accreditation", 5_900, 299_000, 5_500, true),
    ];
    for n in 0..8 {
        lines.push(line(&format!("a{n}"), 700, 34_900, 650, false));
    }
    let list = priced(1, "published", lines);
    let two = prices::shown_month(
        &list,
        Currency::Usd,
        &["sales".into(), "pos".into(), "sales".into()],
    )
    .expect("two apps");
    assert_eq!(two.currency, "USD");
    assert_eq!(two.monthly, 1_400, "a repeated app counts once");
    assert_eq!(
        two.lines
            .iter()
            .map(|row| (row.app.as_deref(), row.amount))
            .collect::<Vec<_>>(),
        vec![(Some("sales"), 700), (Some("pos"), 700)]
    );

    let lira = prices::shown_month(&list, Currency::Lira, &["sales".into()]).expect("lira");
    assert_eq!(lira.currency, "TRY");
    assert_eq!(lira.monthly, 34_900);
    assert_eq!(lira.lines[0].amount, 34_900);

    let mut many: Vec<String> = (0..8).map(|n| format!("a{n}")).collect();
    many.push("accreditation".into());
    let capped = prices::shown_month(&list, Currency::Usd, &many).expect("capped");
    assert_eq!(capped.ordinary_before_cap, 5_600);
    assert_eq!(capped.ordinary, 4_900);
    assert_eq!(capped.outside, 5_900);
    assert_eq!(capped.monthly, 10_800);
    let accreditation = capped
        .lines
        .iter()
        .find(|row| row.app.as_deref() == Some("accreditation"))
        .expect("accreditation");
    assert!(accreditation.outside_cap);
    assert_eq!(accreditation.amount, 5_900);
}

#[test]
fn the_cap_binds_ordinary_apps_and_a_new_app_is_free_for_thirty_days() {
    let mut lines = Vec::new();
    for n in 0..10 {
        lines.push(line(&format!("a{n}"), 700, 34_900, 650, false));
    }
    lines.push(line("freebie", 700, 34_900, 650, false));
    lines.push(line("fresh", 700, 34_900, 650, false));
    lines.push(line("accreditation", 5_900, 299_000, 5_500, true));
    let list = priced(1, "published", lines);
    let names: Vec<String> = (0..10)
        .map(|n| format!("a{n}"))
        .chain(
            ["freebie", "fresh", "accreditation"]
                .into_iter()
                .map(str::to_string),
        )
        .collect();
    let mut bill = billing(&[]);
    bill.apps = names;
    bill.free_app = Some("freebie".into());
    let turned = vec![TurnedOn {
        app: "fresh".into(),
        since: "2026-01-01".into(),
    }];
    let covered = BTreeMap::new();
    let quoted = prices::quote(
        std::slice::from_ref(&list),
        &bill,
        &turned,
        "2026-01-30",
        30,
        &covered,
    )
    .expect("a quote");
    assert_eq!(quoted.ordinary_before_cap, 7_000);
    assert_eq!(quoted.ordinary, 4_900);
    assert_eq!(quoted.outside, 5_900);
    assert_eq!(quoted.monthly, 10_800);
    assert_eq!(quoted.currency, "USD");
    assert!(
        quoted
            .lines
            .iter()
            .any(|row| row.kind == "free" && row.amount == 0)
    );
    assert!(
        quoted
            .lines
            .iter()
            .any(|row| row.kind == "trial" && row.app.as_deref() == Some("fresh"))
    );
    assert!(
        quoted
            .lines
            .iter()
            .all(|row| row.kind != "priced" || row.amount == 700 || row.amount == 5_900)
    );

    let due = prices::quote(
        std::slice::from_ref(&list),
        &bill,
        &turned,
        "2026-01-31",
        30,
        &covered,
    )
    .expect("due");
    assert_eq!(
        due.ordinary_before_cap, 7_700,
        "the thirty days end the day before"
    );
    assert_eq!(due.ordinary, 4_900);

    // turkish-on-purpose: the country name as written is what of_country matches
    bill.country = Some("Türkiye".into());
    bill.currency = None;
    let lira = prices::quote(
        std::slice::from_ref(&list),
        &bill,
        &[],
        "2026-06-01",
        30,
        &covered,
    )
    .expect("lira");
    assert_eq!(lira.currency, "TRY");
    assert_eq!(lira.cap, 249_000);
    assert_eq!(lira.outside, 299_000);
}

#[test]
fn a_quarter_is_two_and_a_half_months_and_a_year_is_nine() {
    assert_eq!(prices::prepaid(34_900, prices::QUARTER_TENTHS), 87_300);
    assert_eq!(prices::prepaid(34_900, prices::YEAR_TENTHS), 314_100);
    assert_eq!(prices::prepaid(700, prices::QUARTER_TENTHS), 1_800);
    assert_eq!(prices::prepaid(700, prices::YEAR_TENTHS), 6_300);
    assert_eq!(prices::prepaid(249_000, prices::QUARTER_TENTHS), 622_500);
    assert_eq!(prices::prepaid(2_999_000, prices::YEAR_TENTHS), 26_991_000);
    assert_eq!(prices::prepaid(0, prices::QUARTER_TENTHS), 0);
    assert_eq!(prices::prepaid(1, prices::QUARTER_TENTHS), 100);

    let mut list = priced(
        1,
        "published",
        vec![line("sales", 34_900, 34_900, 34_900, false)],
    );
    list.cap_usd = 249_000;
    list.cap_lira = 249_000;
    list.cap_eur = 249_000;
    let mut bill = billing(&["sales"]);
    bill.paid_until = None;
    let covered = BTreeMap::new();
    let month = prices::quote(
        std::slice::from_ref(&list),
        &bill,
        &[],
        "2026-04-01",
        30,
        &covered,
    )
    .expect("month");
    assert_eq!(month.monthly, 34_900);
    assert_eq!(month.period_total, 34_900);

    bill.period = "quarter".into();
    let quarter = prices::quote(
        std::slice::from_ref(&list),
        &bill,
        &[],
        "2026-04-01",
        30,
        &covered,
    )
    .expect("quarter");
    assert_eq!(quarter.monthly, 34_900);
    assert_eq!(quarter.period_total, 87_300);

    bill.period = "year".into();
    let year = prices::quote(
        std::slice::from_ref(&list),
        &bill,
        &[],
        "2026-04-01",
        30,
        &covered,
    )
    .expect("year");
    assert_eq!(year.period_total, 314_100);

    let mut note = list.clone();
    note.note = Some("a campaign that must not change a price".into());
    note.proposed_by = "someone-else".into();
    note.sources = Some("elsewhere".into());
    let same = prices::quote(
        std::slice::from_ref(&note),
        &bill,
        &[],
        "2026-04-01",
        30,
        &covered,
    )
    .expect("same");
    assert_eq!(same.monthly, year.monthly);
    assert_eq!(same.period_total, year.period_total);

    let mut two = priced(
        1,
        "published",
        vec![
            line("sales", 34_900, 34_900, 34_900, false),
            line("stock", 34_900, 34_900, 34_900, false),
        ],
    );
    two.cap_usd = 249_000;
    two.cap_lira = 249_000;
    two.cap_eur = 249_000;
    bill.apps = vec!["sales".into(), "stock".into()];
    bill.period = "quarter".into();
    let both = prices::quote(
        std::slice::from_ref(&two),
        &bill,
        &[],
        "2026-04-01",
        30,
        &covered,
    )
    .expect("both");
    assert_eq!(both.monthly, 69_800);
    assert_eq!(
        both.period_total,
        prices::prepaid(69_800, prices::QUARTER_TENTHS)
    );

    let mut many = two.clone();
    many.cap_usd = 49_000;
    many.cap_lira = 49_000;
    many.cap_eur = 49_000;
    let capped = prices::quote(
        std::slice::from_ref(&many),
        &bill,
        &[],
        "2026-04-01",
        30,
        &covered,
    )
    .expect("capped");
    assert_eq!(capped.ordinary, 49_000);
    assert_eq!(capped.monthly, 49_000);
    assert_eq!(
        capped.period_total,
        prices::prepaid(49_000, prices::QUARTER_TENTHS),
        "the cap binds the month before the period"
    );
}

#[test]
fn a_bought_version_holds_until_paid_until_and_no_version_charges_nothing() {
    let mut retired = priced(1, "retired", vec![line("sales", 700, 700, 700, false)]);
    retired.lines[0].version = 1;
    let mut published = priced(2, "published", vec![line("sales", 900, 900, 900, false)]);
    published.lines[0].version = 2;
    let lists = [retired, published];
    let mut bill = billing(&["sales"]);
    bill.paid_until = Some("2026-06-01".into());
    let covered = BTreeMap::new();
    let held = prices::quote(&lists, &bill, &[], "2026-06-01", 30, &covered).expect("held");
    assert_eq!(held.version, Some(1));
    assert_eq!(held.monthly, 700);
    let moved = prices::quote(&lists, &bill, &[], "2026-06-02", 30, &covered).expect("moved");
    assert_eq!(moved.version, Some(2));
    assert_eq!(moved.monthly, 900);

    bill.paid_until = None;
    let open = prices::quote(&lists, &bill, &[], "2027-01-01", 30, &covered).expect("open");
    assert_eq!(open.version, Some(1));
    assert_eq!(open.monthly, 700);

    bill.price_version = None;
    bill.grandfathered = true;
    let free = prices::quote(&lists, &bill, &[], "2026-06-02", 30, &covered).expect("free");
    assert_eq!(free.version, None);
    assert_eq!(free.monthly, 0);
    assert_eq!(free.period_total, 0);

    bill.price_version = Some(9);
    bill.paid_until = Some("2026-12-31".into());
    let missing =
        prices::quote(&lists, &bill, &[], "2026-06-01", 30, &covered).expect_err("missing");
    assert_eq!(missing.code, "price.no_such_version");

    let mut covered_apps = BTreeMap::new();
    covered_apps.insert(
        "laboratory_pro".into(),
        ["accreditation"].into_iter().map(str::to_string).collect(),
    );
    let mut bundled = priced(
        2,
        "published",
        vec![
            line("sales", 700, 700, 700, false),
            line("accreditation", 5_900, 5_900, 5_900, true),
            bundle("laboratory_pro", 60_000, true),
        ],
    );
    for line in &mut bundled.lines {
        line.version = 2;
    }
    bill.price_version = Some(2);
    bill.apps = vec!["sales".into(), "accreditation".into()];
    bill.bundles = vec!["laboratory_pro".into()];
    bill.grandfathered = false;
    let once = prices::quote(
        std::slice::from_ref(&bundled),
        &bill,
        &[],
        "2026-06-01",
        30,
        &covered_apps,
    )
    .expect("once");
    assert_eq!(once.ordinary, 700);
    assert_eq!(once.outside, 60_000);
    assert!(
        once.lines
            .iter()
            .all(|row| row.app.as_deref() != Some("accreditation"))
    );
}

#[test]
fn the_billing_country_picks_the_currency() {
    // turkish-on-purpose: the country name as written is what of_country matches
    assert_eq!(Currency::of_country("Türkiye").code(), "TRY");
    assert_eq!(Currency::of_country("Turkey").code(), "TRY");
    assert_eq!(Currency::of_country("tr").code(), "TRY");
    assert_eq!(Currency::of_country("DE").code(), "EUR");
    assert_eq!(Currency::of_country("eu").code(), "EUR");
    assert_eq!(Currency::of_country("GB").code(), "USD");
    assert_eq!(Currency::of_country("").code(), "USD");
    assert_eq!(Currency::of_country("US").code(), "USD");
}

#[tokio::test]
async fn a_draft_is_published_once_and_the_history_names_who() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let platform = db.platform().await?;
    let names = known();

    let refused = prices::save_draft(
        &platform,
        ListDraft {
            currency_source: "USD".into(),
            cap_usd: 4_900,
            cap_lira: 249_000,
            cap_eur: 4_500,
            proposed_by: "agent".into(),
            sources: None,
            note: None,
            lines: vec![LineDraft {
                app: Some("sales".into()),
                bundle: Some("laboratory_pro".into()),
                usd: 700,
                lira: 700,
                eur: 700,
                outside_cap: false,
            }],
        },
        &names,
        "agent",
    )
    .await
    .expect_err("both");
    assert_eq!(refused.code, "price.line_names_one");
    let unknown = prices::accept_line(Some("erp"), None, &names).expect_err("erp");
    assert_eq!(unknown.code, "price.unknown_app");
    let neither = prices::accept_line(None, None, &names).expect_err("neither");
    assert_eq!(neither.code, "price.line_names_one");
    assert!(prices::accept_line(Some("sales"), None, &names).is_ok());
    assert!(prices::accept_line(None, Some("laboratory_pro"), &names).is_ok());

    let draft = ListDraft {
        currency_source: "usd".into(),
        cap_usd: 4_900,
        cap_lira: 249_000,
        cap_eur: 4_500,
        proposed_by: "agent".into(),
        sources: Some(
            "the opening price list: one app free, each other app per month, under a monthly cap"
                .into(),
        ),
        note: None,
        lines: vec![
            LineDraft {
                app: Some("sales".into()),
                bundle: None,
                usd: 700,
                lira: 34_900,
                eur: 650,
                outside_cap: false,
            },
            LineDraft {
                app: None,
                bundle: Some("laboratory_pro".into()),
                usd: 60_000,
                lira: 2_999_000,
                eur: 54_900,
                outside_cap: true,
            },
        ],
    };
    let saved = prices::save_draft(&platform, draft, &names, "agent").await?;
    assert_eq!(saved.version, 1);
    assert_eq!(saved.state, "draft");
    assert_eq!(saved.lines.len(), 2);
    let negative = prices::save_draft(
        &platform,
        ListDraft {
            currency_source: "USD".into(),
            cap_usd: -1,
            cap_lira: 0,
            cap_eur: 0,
            proposed_by: "agent".into(),
            sources: None,
            note: None,
            lines: Vec::new(),
        },
        &names,
        "agent",
    )
    .await
    .expect_err("negative");
    assert_eq!(negative.code, "price.bad_amount");

    let published = prices::publish(&platform, 1, "owner").await?;
    assert_eq!(published.state, "published");
    assert_eq!(published.published_by.as_deref(), Some("owner"));
    let again = prices::publish(&platform, 1, "owner")
        .await
        .expect_err("twice");
    assert_eq!(again.code, "price.not_draft");
    let rows = prices::history(&platform, 1).await?;
    assert!(
        rows.iter()
            .any(|row| row.who == "agent" && row.before.is_none())
    );
    assert!(
        rows.iter()
            .any(|row| row.who == "owner" && row.before.is_some())
    );
    assert!(prices::published(&platform).await?.is_some());
    Ok(())
}

#[tokio::test]
async fn migration_keeps_entitlements_drops_seats_and_remembers_the_first_day() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let facts = [
        AppFact {
            key: "sales".into(),
            edition: "community".into(),
        },
        AppFact {
            key: "quality".into(),
            edition: "community".into(),
        },
        AppFact {
            key: "accreditation".into(),
            edition: "enterprise".into(),
        },
    ];
    plan::keep(
        &db,
        "stand",
        Draft::of("standart", Some("2027-06-01".into()), None, true),
    )
    .await?;
    plan::keep(
        &db,
        "kurum",
        Draft::of("kurumsal", Some("2027-01-01".into()), None, false),
    )
    .await?;
    plan::keep(
        &db,
        "free",
        Draft::of("ucretsiz", None, Some("sales".into()), false),
    )
    .await?;
    for tenant in ["stand", "kurum", "free"] {
        entitlement::grant(&db, tenant, "sales", Some("already".into()), None).await?;
        entitlement::grant(&db, tenant, "accreditation", Some("already".into()), None).await?;
    }
    let mut before = Vec::new();
    for tenant in ["stand", "kurum", "free"] {
        before.extend(entitlement::list(&db, tenant).await?);
    }

    assert_eq!(prices::migrate_plans(&db, &facts).await?, 3);
    assert_eq!(prices::migrate_plans(&db, &facts).await?, 0);
    let mut after = Vec::new();
    for tenant in ["stand", "kurum", "free"] {
        after.extend(entitlement::list(&db, tenant).await?);
    }
    assert_eq!(
        serde_json::to_value(&before).expect("before"),
        serde_json::to_value(&after).expect("after")
    );

    let platform = db.platform().await?;
    let stand = prices::billing_of(&platform, "stand")
        .await?
        .expect("stand");
    assert_eq!(stand.apps, ["quality", "sales"]);
    assert!(stand.bundles.is_empty());
    assert_eq!(stand.paid_until.as_deref(), Some("2027-06-01"));
    assert!(stand.grandfathered);
    assert_eq!(stand.price_version, None);
    assert_eq!(stand.period, "month");
    let kurum = prices::billing_of(&platform, "kurum")
        .await?
        .expect("kurum");
    assert_eq!(kurum.apps, ["accreditation", "quality", "sales"]);
    assert!(kurum.bundles.is_empty());
    assert_eq!(kurum.paid_until.as_deref(), Some("2027-01-01"));
    assert!(!kurum.grandfathered);
    let free = prices::billing_of(&platform, "free").await?.expect("free");
    assert!(free.apps.is_empty());
    assert_eq!(free.free_app.as_deref(), Some("sales"));

    plan::keep(
        &db,
        "stand",
        Draft::of("ucretsiz", None, Some("quality".into()), false),
    )
    .await?;
    assert_eq!(prices::migrate_plans(&db, &facts).await?, 0);
    let still = prices::billing_of(&platform, "stand")
        .await?
        .expect("still");
    assert_eq!(
        still.apps,
        ["quality", "sales"],
        "a later plan does not rewrite billing"
    );

    let refused = platform
        .conn()
        .query("UPDATE type::record('workspace_plan', 'stand') SET seats = 1")
        .await
        .and_then(|response| response.check());
    assert!(refused.is_err(), "seats are not a column");

    let first = prices::note_app(&platform, "stand", "quality", "2026-03-01").await?;
    let second = prices::note_app(&platform, "stand", "quality", "2026-04-01").await?;
    assert_eq!(first, "2026-03-01");
    assert_eq!(second, first);
    Ok(())
}

#[test]
fn a_renewal_names_the_move_until_the_paid_period_ends() {
    let old = priced(1, "retired", vec![line("sales", 700, 700, 700, false)]);
    let mut published = priced(2, "published", vec![line("sales", 900, 900, 900, false)]);
    published.cap_usd = 100_000;
    published.cap_lira = 100_000;
    published.cap_eur = 100_000;
    let mut soon = billing(&["sales"]);
    soon.paid_until = Some("2026-04-15".into());
    soon.price_version = Some(1);
    let mut later = billing(&["sales"]);
    later.paid_until = Some("2026-12-31".into());
    let mut open = billing(&["sales"]);
    open.paid_until = None;
    let mut past = billing(&["sales"]);
    past.paid_until = Some("2026-03-01".into());
    let rows = vec![
        ("soon".into(), soon),
        ("later".into(), later),
        ("open".into(), open),
        ("past".into(), past),
    ];
    let lists = [old, published];
    let due = prices::moving(
        &lists,
        &rows,
        &BTreeMap::new(),
        "2026-04-01",
        30,
        30,
        &BTreeMap::new(),
    )
    .expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].tenant, "soon");
    assert_eq!(due[0].from_version, Some(1));
    assert_eq!(due[0].to_version, 2);
    assert_eq!(due[0].monthly_now, 700);
    assert_eq!(due[0].monthly_next, 900);
    assert_eq!(due[0].difference, 200);
    let negative = prices::moving(
        &lists,
        &rows,
        &BTreeMap::new(),
        "2026-04-01",
        -1,
        30,
        &BTreeMap::new(),
    )
    .expect_err("negative");
    assert_eq!(negative.code, "price.bad_days");
}

fn opening_apps() -> [AppFact; 2] {
    [
        AppFact {
            key: "sales".into(),
            edition: "community".into(),
        },
        AppFact {
            key: "accreditation".into(),
            edition: "enterprise".into(),
        },
    ]
}

fn opening_known() -> Known {
    Known {
        apps: ["sales", "accreditation"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        bundles: ["laboratory_standard", "laboratory_pro"]
            .into_iter()
            .map(str::to_string)
            .collect(),
    }
}

#[test]
fn the_opening_list_is_the_desk_s_table() {
    let list = prices::opening_list(&opening_apps());
    assert_eq!(list.proposed_by, "agent");
    assert_eq!(
        list.sources.as_deref(),
        Some("the opening price list: one app free, each other app per month, under a monthly cap")
    );
    assert_eq!(
        (list.cap_usd, list.cap_lira, list.cap_eur),
        (4_900, 249_000, 4_500)
    );
    let find = |app: &str| {
        list.lines
            .iter()
            .find(|line| line.app.as_deref() == Some(app))
            .unwrap_or_else(|| panic!("{app}"))
    };
    let sales = find("sales");
    assert_eq!(
        (sales.usd, sales.lira, sales.eur, sales.outside_cap),
        (700, 34_900, 650, false)
    );
    let accreditation = find("accreditation");
    assert_eq!(
        (
            accreditation.usd,
            accreditation.lira,
            accreditation.eur,
            accreditation.outside_cap
        ),
        (5_900, 299_000, 5_500, true)
    );
    let bundle = list
        .lines
        .iter()
        .find(|line| line.bundle.as_deref() == Some("laboratory_pro"))
        .expect("the bundle");
    assert!(bundle.app.is_none());
    assert_eq!(
        (bundle.usd, bundle.lira, bundle.eur, bundle.outside_cap),
        (60_000, 2_999_000, 54_900, true)
    );
}

async fn check_laboratory_prices(name: &str, month: i64, quarter: i64, year: i64) -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let platform = db.platform().await?;
    prices::seed_opening(&platform, &opening_apps(), &opening_known()).await?;
    let lists = prices::load_all(&platform).await?;
    let mut bill = billing(&[]);
    bill.bundles.push(name.into());
    for (period, expected) in [("month", month), ("quarter", quarter), ("year", year)] {
        bill.period = period.into();
        let quote = prices::quote(&lists, &bill, &[], "2026-06-01", 30, &BTreeMap::new())?;
        assert_eq!(quote.outside, month);
        assert_eq!(quote.period_total, expected);
        if period != "month" {
            assert_eq!(
                xlarge_platform::pay::transfer_amount(&quote, period)?,
                expected
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn laboratory_standard_keeps_the_half_dollar() -> Result<()> {
    check_laboratory_prices("laboratory_standard", 19_900, 49_750, 179_100).await
}

#[tokio::test]
async fn laboratory_pro_prices() -> Result<()> {
    check_laboratory_prices("laboratory_pro", 60_000, 150_000, 540_000).await
}

#[tokio::test]
async fn legacy_laboratory_keeps_its_version_and_rate_on_pro() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let platform = db.platform().await?;
    let mut names = opening_known();
    names.bundles = BTreeSet::from(["laboratory_all".into()]);
    let mut draft = prices::opening_list(&opening_apps());
    draft.lines.retain(|line| line.bundle.is_none());
    draft.lines.push(LineDraft {
        app: None,
        bundle: Some("laboratory_all".into()),
        usd: 58_000,
        lira: 2_999_000,
        eur: 54_900,
        outside_cap: true,
    });
    prices::save_draft(&platform, draft.clone(), &names, "test").await?;
    prices::publish(&platform, 1, "test").await?;
    prices::save_draft(&platform, draft, &names, "test").await?;
    prices::publish(&platform, 2, "test").await?;
    let mut bill = billing(&["sales"]);
    bill.bundles.push("laboratory_all".into());
    prices::keep_billing(&platform, "lab", bill.clone(), "test").await?;
    for _ in 0..2 {
        assert!(!prices::seed_opening(&platform, &opening_apps(), &opening_known()).await?);
    }
    bill.bundles = vec!["laboratory_pro".into()];
    assert_eq!(prices::billing_of(&platform, "lab").await?, Some(bill));
    let lists = prices::load_all(&platform).await?;
    assert_eq!(lists.len(), 2);
    for list in lists {
        let mut bundles: Vec<_> = list
            .lines
            .iter()
            .filter_map(|line| Some((line.bundle.as_deref()?, line.usd)))
            .collect();
        bundles.sort_unstable();
        assert_eq!(
            bundles,
            [("laboratory_pro", 58_000), ("laboratory_standard", 19_900)]
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_opening_list_is_published_only_on_an_empty_database() -> Result<()> {
    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let platform = db.platform().await?;
    let apps = opening_apps();
    let names = opening_known();
    assert!(prices::seed_opening(&platform, &apps, &names).await?);
    let published = prices::published(&platform).await?.expect("published");
    assert_eq!(published.version, 1);
    assert_eq!(published.state, "published");
    assert_eq!(published.published_by.as_deref(), Some("seed"));
    assert_eq!(published.proposed_by, "agent");
    assert!(!prices::seed_opening(&platform, &apps, &names).await?);
    assert_eq!(prices::load_all(&platform).await?.len(), 1);

    let db = Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let platform = db.platform().await?;
    prices::save_draft(&platform, prices::opening_list(&apps), &names, "agent").await?;
    assert!(!prices::seed_opening(&platform, &apps, &names).await?);
    let lists = prices::load_all(&platform).await?;
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].state, "draft");
    Ok(())
}
