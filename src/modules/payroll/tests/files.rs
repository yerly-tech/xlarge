//! The rate files the product offers, against what is published: Turkey's 2026
//! as the institution's circular and the ministry's list say it, Turkey's 2027
//! with the figures published so far and no other, and what a workspace that
//! accepted an older version of a file sees and may take.

use rust_decimal::Decimal;
use xlarge_module_payroll::model::{
    Accepting, Loaded, Loading, NewCard, Parameter, ParameterFilter,
};
use xlarge_module_payroll::{cards, rates};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;

use crate::rules::{
    World, a_card, a_rate, a_run, accept_the_year, closed, d, refused_with, worked, world,
};

async fn load(ctx: &Ctx, file: &str) -> Result<Loaded> {
    rates::load(ctx, Loading { file: file.into() }).await
}

async fn rows_of(ctx: &Ctx, year: &str, key: &str) -> Result<Vec<Parameter>> {
    rates::list(
        ctx,
        ParameterFilter {
            year: Some(year.into()),
            key: Some(key.into()),
            show: None,
        },
    )
    .await
}

#[tokio::test]
async fn turkey_s_2026_file_says_what_the_circular_and_the_ministry_say() -> Result<()> {
    let world = world().await?;
    load(&world.owner, "tr-2026").await?;
    // The institution's circular 2026/2: 158 a day, until law 7577 made it
    // 300 on 17 April 2026.
    let meal = rows_of(&world.owner, "2026", "meal_sgk_exempt_daily").await?;
    let meal: Vec<_> = meal
        .iter()
        .map(|one| (one.row.first_day.as_str(), one.row.value))
        .collect();
    assert_eq!(meal, [("2026-01-01", d("158")), ("2026-04-17", d("300"))]);
    // Both severance ceilings stand on the ministry's own list.
    let severance = rows_of(&world.owner, "2026", "severance_ceiling").await?;
    let severance: Vec<_> = severance
        .iter()
        .map(|one| (one.row.first_day.as_str(), one.row.value, one.row.secondary))
        .collect();
    assert_eq!(
        severance,
        [
            ("2026-01-01", d("64948.77"), false),
            ("2026-07-01", d("73729.87"), false)
        ]
    );
    Ok(())
}

/// A workspace that accepted the figure version 1 of the file gave.
async fn with_the_old_meal(world: &World) -> Result<String> {
    let old = a_rate(
        &world.owner,
        "meal_sgk_exempt_daily",
        "253.23",
        "2026-01-01",
        Some("2026-04-16"),
    )
    .await?;
    load(&world.owner, "tr-2026").await?;
    accept_the_year(&world.owner).await?;
    Ok(old)
}

async fn the_meal(ctx: &Ctx) -> Result<Vec<(String, Option<String>, Decimal, bool)>> {
    Ok(rows_of(ctx, "2026", "meal_sgk_exempt_daily")
        .await?
        .into_iter()
        .map(|one| {
            (
                one.row.first_day,
                one.row.last_day,
                one.row.value,
                one.accepted,
            )
        })
        .collect())
}

/// The old row stays until a person takes the file's: both are shown, on the
/// list, on the row and in what loading answers.
#[tokio::test]
async fn an_accepted_row_the_file_corrects_shows_both_and_takes_the_right_one() -> Result<()> {
    let world = world().await?;
    let old = with_the_old_meal(&world).await?;
    let again = load(&world.owner, "tr-2026").await?;
    assert_eq!(again.written, 0);
    assert_eq!(again.differs.len(), 1);
    assert_eq!(again.differs[0].key, "meal_sgk_exempt_daily");
    assert_eq!(
        (again.differs[0].value, again.differs[0].file_value),
        (d("253.23"), d("158"))
    );
    let differing = rates::list(
        &world.owner,
        ParameterFilter {
            year: Some("2026".into()),
            key: None,
            show: Some("differs".into()),
        },
    )
    .await?;
    assert_eq!(differing.len(), 1);
    assert_eq!(differing[0].row.id, old);
    assert_eq!(differing[0].file_value, Some(d("158")));
    assert!(differing[0].may_take);

    // An accepted row's place is the owner's to give.
    let manager = world.as_("manager@acme.test").await?;
    assert!(!rates::get(&manager, &old).await?.may_take);
    refused_with(rates::take(&manager, &old).await, "payroll.owner_accepts");

    let taken = rates::take(&world.owner, &old).await?;
    assert_eq!(taken.row.value, d("158"));
    assert_eq!(taken.row.file.as_deref(), Some("tr-2026@2"));
    assert!(!taken.accepted && !taken.file_differs && !taken.may_take);
    let whole = (
        "2026-01-01".to_string(),
        Some("2026-04-16".to_string()),
        d("158"),
        false,
    );
    assert_eq!(the_meal(&world.owner).await?[0], whole);
    // It waits like every other row; then there is nothing more to take.
    a_card(&world.owner, &world.ayse, "2025-06-01", "40000").await?;
    let run = a_run(&world.owner, "2026-01").await?;
    refused_with(worked(&world.owner, &run).await, "payroll.not_accepted");
    accept_the_year(&world.owner).await?;
    assert_eq!(worked(&world.owner, &run).await?.people, 1);
    refused_with(
        rates::take(&world.owner, &taken.row.id).await,
        "payroll.nothing_to_take",
    );
    Ok(())
}

/// A closed month keeps the rate it was worked out on: the file's value
/// takes the days after it, and none once every month of them is closed.
#[tokio::test]
async fn a_closed_month_keeps_the_rate_it_was_worked_out_on() -> Result<()> {
    let world = world().await?;
    let old = with_the_old_meal(&world).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "40000").await?;
    closed(&world.owner, "2026-01").await?;
    rates::take(&world.owner, &old).await?;
    let january = (
        "2026-01-01".to_string(),
        Some("2026-01-31".to_string()),
        d("253.23"),
        true,
    );
    assert_eq!(
        the_meal(&world.owner).await?[..2],
        [
            january.clone(),
            (
                "2026-02-01".to_string(),
                Some("2026-04-16".to_string()),
                d("158"),
                false
            )
        ]
    );
    // January's row still says what the file says, and is not to be taken.
    let kept = rows_of(&world.owner, "2026", "meal_sgk_exempt_daily").await?;
    assert_eq!(kept[0].file_value, Some(d("158")));
    assert!(!kept[0].may_take);
    refused_with(
        rates::take(&world.owner, &kept[0].row.id).await,
        "payroll.rate_used",
    );
    assert_eq!(the_meal(&world.owner).await?[0], january);
    Ok(())
}

/// Decision 12145 (Official Gazette 24.12.2026) keeps the manufacturers' five
/// points until the end of 2027; the Minimum Wage Commission's decision
/// (25.12.2026) sets 1432.20 a day.
#[tokio::test]
async fn turkey_s_2027_file_holds_what_is_published() -> Result<()> {
    let world = world().await?;
    load(&world.owner, "tr-2027").await?;
    let points = rows_of(&world.owner, "2027", "treasury_discount_manufacturing_rate").await?;
    assert_eq!(points.len(), 1);
    assert_eq!(points[0].row.value, d("0.05"));
    assert_eq!(points[0].row.last_day.as_deref(), Some("2027-12-31"));
    let wage = rows_of(&world.owner, "2027", "min_wage_monthly").await?;
    assert_eq!(wage[0].row.value, d("42966"));
    Ok(())
}

async fn accept_2027(ctx: &Ctx) -> Result<()> {
    rates::accept(
        ctx,
        Accepting {
            from: "2027-01-01".into(),
            until: "2027-12-31".into(),
        },
    )
    .await?;
    Ok(())
}

/// What is not published is named and has no value: January 2027 does not
/// work out, and the refusal says which figure it waits for.
#[tokio::test]
async fn a_month_of_2027_waits_for_the_figures_nobody_published() -> Result<()> {
    let world = world().await?;
    load(&world.owner, "tr-2027").await?;
    accept_2027(&world.owner).await?;
    let awaited = rates::awaited(&world.owner).await?;
    for key in [
        "tax_bracket_1_upto",
        "disability_1_monthly",
        "severance_ceiling",
    ] {
        assert!(awaited.iter().any(|one| one.key == key), "{key}");
        assert!(
            rows_of(&world.owner, "2027", key).await?.is_empty(),
            "{key} has no value anywhere"
        );
    }
    a_card(&world.owner, &world.ayse, "2025-06-01", "60000").await?;
    let run = a_run(&world.owner, "2027-01").await?;
    let refused = worked(&world.owner, &run).await.expect_err("it waits");
    assert_eq!(refused.code, "payroll.rate_awaited", "{refused:?}");
    assert_eq!(
        refused.params.get("figure").map(String::as_str),
        Some("payroll.key.tax_bracket_1_upto")
    );
    assert_eq!(
        refused.params.get("day").map(String::as_str),
        Some("2027-01-01")
    );

    // The tariff typed once it is published (a test's own round figures):
    // somebody with no meal in cash works out, somebody with one waits for
    // the meal's exemption rather than being taxed as if there were none.
    for (key, value) in [
        ("tax_bracket_1_upto", "100000"),
        ("tax_bracket_1_rate", "0.10"),
        ("tax_bracket_2_upto", "200000"),
        ("tax_bracket_2_rate", "0.20"),
        ("tax_bracket_3_upto", "500000"),
        ("tax_bracket_3_rate", "0.30"),
        ("tax_bracket_4_upto", "1000000"),
        ("tax_bracket_4_rate", "0.35"),
        ("tax_bracket_5_rate", "0.40"),
    ] {
        a_rate(&world.owner, key, value, "2027-01-01", Some("2027-12-31")).await?;
    }
    accept_2027(&world.owner).await?;
    let january = worked(&world.owner, &run).await?;
    assert_eq!(january.people, 1);
    assert!(
        rates::awaited(&world.owner)
            .await?
            .iter()
            .all(|one| one.key != "tax_bracket_1_upto"),
        "a figure that is there is not awaited"
    );
    cards::create(
        &world.owner,
        NewCard {
            employee: world.ben.clone(),
            from_on: "2025-06-01".into(),
            gross: d("60000"),
            meal_daily: Some(d("100")),
            travel_daily: None,
            disability: None,
            note: None,
        },
    )
    .await?;
    let refused = worked(&world.owner, &january).await.expect_err("it waits");
    assert_eq!(refused.code, "payroll.rate_awaited", "{refused:?}");
    assert_eq!(
        refused.params.get("figure").map(String::as_str),
        Some("payroll.key.meal_tax_exempt_daily")
    );
    Ok(())
}

/// The two years load in either order: a rate with no end that 2027 brought
/// first leaves 2026 its own days.
#[tokio::test]
async fn the_files_of_two_years_load_in_either_order() -> Result<()> {
    let world = world().await?;
    let first = load(&world.owner, "tr-2027").await?;
    assert_eq!((first.written, first.left.len()), (9, 0));
    let second = load(&world.owner, "tr-2026").await?;
    assert_eq!((second.written, second.left.len()), (27, 0));
    assert!(second.differs.is_empty(), "{:?}", second.differs);
    accept_the_year(&world.owner).await?;
    a_card(&world.owner, &world.ayse, "2025-06-01", "40000").await?;
    let december = a_run(&world.owner, "2026-12").await?;
    assert_eq!(worked(&world.owner, &december).await?.people, 1);
    // 2026 first: the rates with no end are there already, the same.
    let other = crate::rules::world().await?;
    load(&other.owner, "tr-2026").await?;
    let later = load(&other.owner, "tr-2027").await?;
    assert_eq!((later.written, later.left.len()), (2, 7));
    assert!(later.differs.is_empty(), "{:?}", later.differs);
    Ok(())
}
